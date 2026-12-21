//! Docker containers: list them, check registries for a newer image behind
//! each container's tag, and update a container safely on the user's command.
//!
//! Updating never changes the tag a container uses. It pulls the same
//! reference again and recreates the container from it:
//!
//! * Compose services run `docker compose pull <service>` and
//!   `docker compose up -d --no-deps <service>` with the project's own files.
//! * Standalone containers are rebuilt from `docker inspect`: the old
//!   container is stopped and renamed to a backup, a new one is created with
//!   the same settings, started and verified. Any failure removes the new
//!   container and puts the backup back under its original name.

mod recreate;
pub mod registry;

pub use recreate::{CreateSpec, create_spec};

use crate::{
    process::{self, find, redact},
    state::{Log, Outcome, Store, Transaction, now},
};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// How long a repository's tag list stays fresh in the cache.
const TAGS_TTL_SECONDS: i64 = 6 * 60 * 60;
const INSPECT_TIMEOUT: Duration = Duration::from_secs(60);
/// Label a container can carry to opt out of updates.
pub const SKIP_LABEL: &str = "deguenv.update";

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ImageRef {
    pub registry: String,
    pub repository: String,
    pub tag: Option<String>,
    pub digest: Option<String>,
}

impl ImageRef {
    pub fn reference(&self) -> &str {
        self.digest
            .as_deref()
            .or(self.tag.as_deref())
            .unwrap_or("latest")
    }

    pub fn tag(&self) -> &str {
        self.tag.as_deref().unwrap_or("latest")
    }

    pub fn api_base(&self) -> String {
        if self.registry == "docker.io" {
            return "https://registry-1.docker.io".into();
        }
        let host = self
            .registry
            .rsplit_once(':')
            .filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit()))
            .map_or(self.registry.as_str(), |(host, _)| host);
        // Docker itself talks plain HTTP only to loopback registries.
        if host == "localhost" || host.starts_with("127.") || host == "[::1]" {
            format!("http://{}", self.registry)
        } else {
            format!("https://{}", self.registry)
        }
    }

    /// `registry/repository:tag` with Docker Hub's defaults written out.
    pub fn key(&self) -> String {
        format!("{}/{}:{}", self.registry, self.repository, self.reference())
    }

    pub fn same_repository(&self, other: &Self) -> bool {
        self.registry == other.registry && self.repository == other.repository
    }

    /// The short form Docker prints (`nginx:1.27`, `ghcr.io/x/y:1`).
    pub fn display(&self) -> String {
        let name = match (
            self.registry.as_str(),
            self.repository.strip_prefix("library/"),
        ) {
            ("docker.io", Some(short)) => short.to_owned(),
            ("docker.io", None) => self.repository.clone(),
            (registry, _) => format!("{registry}/{}", self.repository),
        };
        match &self.digest {
            Some(digest) => format!("{name}@{digest}"),
            None => format!("{name}:{}", self.tag()),
        }
    }
}

/// Normalizes an image reference the way the Docker CLI does.
pub fn parse_reference(text: &str) -> Option<ImageRef> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return None;
    }
    let (name, digest) = match text.split_once('@') {
        Some((name, digest)) if registry::valid_digest(digest) => (name, Some(digest.to_owned())),
        Some(_) => return None,
        None => (text, None),
    };
    let slash = name.rfind('/').map_or(0, |index| index + 1);
    let (name, tag) = match name[slash..].rfind(':') {
        Some(index) => (
            &name[..slash + index],
            Some(name[slash + index + 1..].to_owned()),
        ),
        None => (name, None),
    };
    let (registry, path) = match name.split_once('/') {
        Some((first, rest))
            if first.contains('.') || first.contains(':') || first == "localhost" =>
        {
            (first.to_lowercase(), rest.to_owned())
        }
        _ => ("docker.io".to_owned(), name.to_owned()),
    };
    let registry = match registry.as_str() {
        "index.docker.io" | "registry-1.docker.io" | "registry.hub.docker.com" => {
            "docker.io".to_owned()
        }
        _ => registry,
    };
    let repository = if registry == "docker.io" && !path.contains('/') {
        format!("library/{path}")
    } else {
        path
    };
    let valid_path = !repository.is_empty()
        && repository.split('/').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
        });
    let valid_tag = tag.as_deref().is_none_or(|tag| {
        !tag.is_empty()
            && tag.len() <= 128
            && !tag.starts_with(['.', '-'])
            && tag
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    });
    (valid_path && valid_tag).then_some(ImageRef {
        registry,
        repository,
        tag,
        digest,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Compose {
    pub project: String,
    pub service: String,
    pub working_dir: Option<String>,
    pub config_files: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Check {
    /// Not checked yet.
    #[default]
    Pending,
    /// The container runs the newest image for its tag.
    Current,
    /// The registry has a newer image for the container's tag.
    Available {
        remote: String,
    },
    /// A newer image for the tag is already pulled; the container still runs
    /// the old one.
    Downloaded,
    /// The container is pinned to a digest, so its tag never moves.
    Pinned,
    /// Built or loaded locally: there is no registry image to compare with.
    Local,
    /// The container opted out with the `deguenv.update=false` label.
    Skipped,
    Failed {
        error: String,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Container {
    pub id: String,
    pub name: String,
    /// The reference the container was created from (`Config.Image`).
    pub image: String,
    /// The image ID the container runs.
    pub image_id: String,
    pub state: String,
    pub health: Option<String>,
    pub created: String,
    pub compose: Option<Compose>,
    /// Registry digests recorded for the image the container runs.
    pub digests: Vec<String>,
    /// The image ID the container's tag points to locally, when pulled.
    pub tag_image_id: Option<String>,
    /// Registry digests of the image the tag points to locally.
    pub tag_digests: Vec<String>,
    /// `org.opencontainers.image.version` of the running image.
    pub version: Option<String>,
    pub check: Check,
    /// A newer tag with the same shape (`16.2-alpine` → `16.4-alpine`).
    pub newer_tag: Option<String>,
    /// Why DeguEnv cannot update this container safely, if it cannot.
    pub blocker: Option<String>,
    #[serde(default)]
    pub checked_at: Option<String>,
}

impl Container {
    pub fn short_id(&self) -> &str {
        &self.id[..self.id.len().min(12)]
    }

    pub fn reference(&self) -> Option<ImageRef> {
        parse_reference(&self.image)
    }

    pub fn has_update(&self) -> bool {
        matches!(self.check, Check::Available { .. } | Check::Downloaded)
    }

    pub fn updatable(&self) -> bool {
        self.has_update() && self.blocker.is_none()
    }

    pub fn running(&self) -> bool {
        self.state == "running"
    }

    pub fn method(&self) -> Method {
        if self.compose.is_some() {
            Method::Compose
        } else {
            Method::Recreate
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Compose,
    Recreate,
}

/// Result of listing containers.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    pub server_version: String,
    pub containers: Vec<Container>,
}

/// Raw `docker inspect` data kept for building update plans.
#[derive(Clone, Default)]
pub struct Raw {
    pub containers: HashMap<String, Value>,
    pub images: HashMap<String, Value>,
}

fn docker(args: &[&str]) -> Vec<String> {
    std::iter::once("docker")
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect()
}

fn run(command: &[String], timeout: Duration, cancel: &AtomicBool) -> Result<process::Output> {
    process::run(command, timeout, cancel, None, |_, _| {})
}

/// Turns Docker CLI connection failures into one short, actionable message.
fn daemon_error(error: &str) -> anyhow::Error {
    let lower = error.to_lowercase();
    if lower.contains("cannot connect")
        || lower.contains("failed to connect")
        || lower.contains("error during connect")
        || lower.contains("is the docker daemon running")
        || lower.contains("docker_engine")
        || lower.contains("dockerdesktoplinuxengine")
    {
        anyhow!("Docker daemon chưa chạy. Hãy mở Docker Desktop hoặc khởi động dịch vụ Docker.")
    } else if lower.contains("permission denied") {
        anyhow!("Không có quyền truy cập Docker daemon (thêm tài khoản vào nhóm docker).")
    } else {
        anyhow!("{}", redact(error.trim()))
    }
}

/// Server version of the Docker daemon the CLI talks to.
pub fn daemon(cancel: &AtomicBool) -> Result<String> {
    if find("docker").is_none() {
        bail!("Không tìm thấy Docker CLI trong PATH.");
    }
    let output = run(
        &docker(&["version", "--format", "{{.Server.Version}}"]),
        Duration::from_secs(20),
        cancel,
    )?;
    let version = output.stdout.trim();
    if output.code == Some(0) && !version.is_empty() {
        return Ok(version.to_owned());
    }
    let detail = if output.stderr.trim().is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    Err(daemon_error(detail))
}

/// Maximum object IDs passed to a single `docker ... inspect` call so Windows
/// never hits the 32 KiB `CreateProcess` command-line limit.
const INSPECT_BATCH: usize = 64;

/// Lists every container with its image metadata. Uses batched Docker inspect
/// calls so even hundreds of containers stay fast and under command-line limits.
pub fn list(cancel: &AtomicBool) -> Result<(Inventory, Raw)> {
    let server_version = daemon(cancel)?;
    let output = run(
        &docker(&["ps", "-aq", "--no-trunc"]),
        INSPECT_TIMEOUT,
        cancel,
    )?;
    if output.code != Some(0) {
        return Err(daemon_error(&output.stderr));
    }
    let ids: Vec<&str> = output
        .stdout
        .lines()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    let mut raw = Raw::default();
    if ids.is_empty() {
        return Ok((
            Inventory {
                server_version,
                containers: Vec::new(),
            },
            raw,
        ));
    }
    let mut containers = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(INSPECT_BATCH) {
        let mut command = docker(&["container", "inspect"]);
        command.extend(chunk.iter().map(|id| (*id).to_owned()));
        containers.extend(inspect_array(&run(&command, INSPECT_TIMEOUT, cancel)?)?);
    }
    // A container can disappear between `ps` and `inspect`; keep the rest.
    let mut images: BTreeSet<String> = BTreeSet::new();
    for value in &containers {
        if let Some(id) = value.get("Image").and_then(Value::as_str) {
            images.insert(id.to_owned());
        }
        if let Some(reference) = value.pointer("/Config/Image").and_then(Value::as_str)
            && parse_reference(reference).is_some_and(|image| image.digest.is_none())
        {
            images.insert(reference.to_owned());
        }
    }
    let image_refs: Vec<String> = images.into_iter().collect();
    let mut image_values = Vec::with_capacity(image_refs.len());
    for chunk in image_refs.chunks(INSPECT_BATCH) {
        let mut command = docker(&["image", "inspect"]);
        command.extend(chunk.iter().cloned());
        // Missing references make the call exit non-zero but still print the rest.
        if let Ok(items) = inspect_array(&run(&command, INSPECT_TIMEOUT, cancel)?) {
            image_values.extend(items);
        }
    }
    let mut by_tag: HashMap<String, String> = HashMap::new();
    for image in image_values {
        let Some(id) = image.get("Id").and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        for tag in strings(image.get("RepoTags")) {
            if let Some(reference) = parse_reference(&tag) {
                by_tag.insert(reference.key(), id.clone());
            }
        }
        raw.images.insert(id, image);
    }
    let mut list = Vec::new();
    for value in containers {
        let mut container = parse_container(&value);
        let image = raw.images.get(&container.image_id);
        container.digests = repo_digests(image, container.reference().as_ref());
        container.version = image
            .and_then(|image| image.pointer("/Config/Labels/org.opencontainers.image.version"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(reference) = container.reference() {
            container.tag_image_id = by_tag.get(&reference.key()).cloned();
            container.tag_digests = repo_digests(
                container
                    .tag_image_id
                    .as_ref()
                    .and_then(|id| raw.images.get(id)),
                Some(&reference),
            );
        }
        container.blocker = blocker(&container, &value, image);
        raw.containers.insert(container.id.clone(), value);
        list.push(container);
    }
    list.sort_by(|a, b| {
        a.compose
            .as_ref()
            .map(|c| &c.project)
            .cmp(&b.compose.as_ref().map(|c| &c.project))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok((
        Inventory {
            server_version,
            containers: list,
        },
        raw,
    ))
}

fn inspect_array(output: &process::Output) -> Result<Vec<Value>> {
    match serde_json::from_str::<Value>(output.stdout.trim()) {
        Ok(Value::Array(items)) => Ok(items),
        _ if output.code != Some(0) => Err(daemon_error(&output.stderr)),
        _ => bail!("Docker trả về dữ liệu inspect không hợp lệ"),
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn repo_digests(image: Option<&Value>, reference: Option<&ImageRef>) -> Vec<String> {
    let Some(image) = image else {
        return Vec::new();
    };
    strings(image.get("RepoDigests"))
        .into_iter()
        .filter_map(|entry| {
            let (name, digest) = entry.split_once('@')?;
            let repo = parse_reference(name)?;
            reference
                .is_none_or(|reference| reference.same_repository(&repo))
                .then(|| digest.to_owned())
        })
        .collect()
}

pub fn parse_container(value: &Value) -> Container {
    let text = |pointer: &str| {
        value
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let label = |name: &str| {
        value
            .pointer("/Config/Labels")
            .and_then(|labels| labels.get(name))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let compose = label("com.docker.compose.project").and_then(|project| {
        Some(Compose {
            project,
            service: label("com.docker.compose.service")?,
            working_dir: label("com.docker.compose.project.working_dir"),
            config_files: label("com.docker.compose.project.config_files")
                .map(|files| {
                    files
                        .split(',')
                        .map(str::trim)
                        .filter(|file| !file.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
        })
    });
    let skipped = label(SKIP_LABEL)
        .is_some_and(|value| matches!(value.to_lowercase().as_str(), "false" | "0" | "no" | "off"));
    let image = text("/Config/Image");
    let check = if skipped {
        Check::Skipped
    } else if parse_reference(&image).is_some_and(|image| image.digest.is_some()) {
        Check::Pinned
    } else {
        Check::Pending
    };
    Container {
        id: text("/Id"),
        name: text("/Name").trim_start_matches('/').to_owned(),
        image,
        image_id: text("/Image"),
        state: text("/State/Status"),
        health: value
            .pointer("/State/Health/Status")
            .and_then(Value::as_str)
            .map(str::to_owned),
        created: text("/Created"),
        compose,
        check,
        ..Container::default()
    }
}

/// Why an update would not be safe, or `None` when it can go ahead.
fn blocker(container: &Container, value: &Value, image: Option<&Value>) -> Option<String> {
    let labels = value.pointer("/Config/Labels");
    let has_label = |name: &str| labels.and_then(|l| l.get(name)).is_some();
    if has_label("com.docker.swarm.service.id") {
        return Some("Container do Docker Swarm quản lý; hãy cập nhật service.".into());
    }
    if has_label("io.kubernetes.pod.name") || has_label("io.kubernetes.container.name") {
        return Some("Container do Kubernetes quản lý.".into());
    }
    if container.reference().is_none() {
        return Some("Không đọc được tên image của container.".into());
    }
    match &container.compose {
        Some(compose) => compose_blocker(compose),
        None => image
            .ok_or_else(|| "Không tìm thấy image cục bộ của container.".to_owned())
            .and_then(|image| create_spec(value, image).map(|_| ()))
            .err(),
    }
}

fn compose_blocker(compose: &Compose) -> Option<String> {
    if compose.config_files.is_empty() {
        return Some("Không biết file compose của dự án này.".into());
    }
    let base = compose.working_dir.as_deref().map(Path::new);
    let missing: Vec<&str> = compose
        .config_files
        .iter()
        .filter(|file| {
            let path = Path::new(file.as_str());
            let path = match base {
                Some(base) if path.is_relative() => base.join(path),
                _ => path.to_path_buf(),
            };
            !path.is_file()
        })
        .map(String::as_str)
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "Không tìm thấy file compose trên máy này: {}",
            redact(&missing.join(", "))
        )
    })
}

// ---------------------------------------------------------------------------
// Registry checks
// ---------------------------------------------------------------------------

type RepoTagsCache = Mutex<HashMap<String, Arc<Mutex<Option<Option<Vec<String>>>>>>>;
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Remote {
    pub digest: Option<String>,
    pub error: Option<String>,
    pub newer_tag: Option<String>,
}

pub struct Checker<'a> {
    pub store: Option<&'a Store>,
    pub refresh: bool,
    pub timeout: Duration,
    pub cancel: &'a AtomicBool,
}

impl Checker<'_> {
    /// Looks up every distinct reference used by `containers`, `workers` at a
    /// time, and reports each result through `on_result` as it arrives.
    pub fn check(
        &self,
        containers: &[Container],
        workers: usize,
        on_result: impl Fn(&str, &Remote) + Sync,
    ) -> HashMap<String, Remote> {
        let mut refs: Vec<ImageRef> = containers
            .iter()
            .filter(|c| matches!(c.check, Check::Pending | Check::Failed { .. }))
            .filter_map(Container::reference)
            .filter(|image| image.digest.is_none())
            .collect();
        refs.sort_by_key(ImageRef::key);
        refs.dedup_by_key(|image| image.key());
        if refs.is_empty() {
            return HashMap::new();
        }
        let thread_count = refs.len().min(workers.clamp(1, 8));
        let queue = Mutex::new(refs);
        let results = Mutex::new(HashMap::new());
        let repo_tags: RepoTagsCache = Mutex::new(HashMap::new());
        let registry = registry::Registry::new(self.timeout);
        let buildx = OnceFlag::default();
        thread::scope(|scope| {
            for _ in 0..thread_count {
                scope.spawn(|| {
                    loop {
                        if self.cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let Some(image) = queue.lock().ok().and_then(|mut q| q.pop()) else {
                            break;
                        };
                        let remote = self.remote(&registry, &image, &buildx, &repo_tags);
                        on_result(&image.key(), &remote);
                        if let Ok(mut results) = results.lock() {
                            results.insert(image.key(), remote);
                        }
                    }
                });
            }
        });
        results.into_inner().unwrap_or_default()
    }

    fn remote(
        &self,
        registry: &registry::Registry,
        image: &ImageRef,
        buildx: &OnceFlag,
        repo_tags: &RepoTagsCache,
    ) -> Remote {
        let fresh = |key: &str, ttl: i64| {
            self.store
                .filter(|_| !self.refresh)
                .and_then(|store| store.cache_json(key))
                .filter(|(at, _)| unix_now() - at < ttl)
                .map(|(_, value)| value)
        };
        // Digests are never cached: a HEAD request is cheap, does not count
        // against Docker Hub's pull limit, and a stale answer would hide an
        // image pushed a minute ago.
        let digest = registry.digest(image).or_else(|error| {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(anyhow!("Đã hủy"));
            }
            // The CLI knows `docker login` credentials and the system's
            // certificate store, so it can reach what we could not.
            if buildx.available(self.cancel) {
                cli_digest(image, self.timeout, self.cancel)
                    .map_err(|cli| anyhow!("{error:#}; docker buildx: {cli:#}"))
            } else {
                Err(error)
            }
        });
        // Skip advisory tag listing when cancelled or when the registry digest
        // lookup already failed (offline, rate-limited, or auth-required).
        let newer_tag = if digest.is_ok() && !self.cancel.load(Ordering::Relaxed) {
            tag_shape(image.tag()).and_then(|_| {
                let repo_key = format!("{}/{}", image.registry, image.repository);
                let repo_slot = repo_tags
                    .lock()
                    .ok()?
                    .entry(repo_key.clone())
                    .or_insert_with(|| Arc::new(Mutex::new(None)))
                    .clone();
                let mut slot = repo_slot.lock().ok()?;
                let tags = slot.get_or_insert_with(|| {
                    let tags_key = format!("docker-tags:{repo_key}");
                    fresh(&tags_key, TAGS_TTL_SECONDS)
                        .and_then(|value| serde_json::from_value(value).ok())
                        .or_else(|| {
                            let tags = registry.tags(image, self.cancel).ok()?;
                            if let Some(store) = self.store {
                                store.save_cache_json(
                                    &tags_key,
                                    unix_now(),
                                    &Value::from(tags.clone()),
                                );
                            }
                            Some(tags)
                        })
                });
                newer_tag(image.tag(), tags.as_deref()?)
            })
        } else {
            None
        };
        match digest {
            Ok(digest) => Remote {
                digest: Some(digest),
                error: None,
                newer_tag,
            },
            Err(error) => Remote {
                digest: None,
                error: Some(redact(&format!("{error:#}"))),
                newer_tag,
            },
        }
    }
}

#[derive(Default)]
struct OnceFlag(Mutex<Option<bool>>);

impl OnceFlag {
    fn available(&self, cancel: &AtomicBool) -> bool {
        let Ok(mut state) = self.0.lock() else {
            return false;
        };
        *state.get_or_insert_with(|| {
            find("docker").is_some()
                && run(
                    &docker(&["buildx", "version"]),
                    Duration::from_secs(15),
                    cancel,
                )
                .is_ok_and(|output| output.code == Some(0))
        })
    }
}

fn cli_digest(image: &ImageRef, timeout: Duration, cancel: &AtomicBool) -> Result<String> {
    let output = run(
        &docker(&[
            "buildx",
            "imagetools",
            "inspect",
            &image.display(),
            "--format",
            "{{json .Manifest}}",
        ]),
        timeout,
        cancel,
    )?;
    let text = output.checked()?;
    let value: Value = serde_json::from_str(text.trim()).context("buildx trả về JSON lỗi")?;
    value
        .get("digest")
        .and_then(Value::as_str)
        .filter(|digest| registry::valid_digest(digest))
        .map(str::to_owned)
        .context("buildx không trả về digest")
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

/// Applies a registry result to a container.
pub fn apply(container: &mut Container, remote: &Remote) {
    if matches!(
        container.check,
        Check::Pinned | Check::Skipped | Check::Local
    ) {
        return;
    }
    container.newer_tag.clone_from(&remote.newer_tag);
    container.checked_at = Some(now());
    let behind_local_tag = container
        .tag_image_id
        .as_ref()
        .is_some_and(|tag| tag != &container.image_id);
    let local = if container.tag_image_id.is_some() {
        &container.tag_digests
    } else {
        &container.digests
    };
    container.check = match &remote.digest {
        Some(digest) if !local.is_empty() && !local.contains(digest) => Check::Available {
            remote: digest.clone(),
        },
        Some(_) if behind_local_tag => Check::Downloaded,
        Some(_) if local.is_empty() && container.digests.is_empty() => Check::Local,
        Some(_) => Check::Current,
        None if behind_local_tag => Check::Downloaded,
        None => Check::Failed {
            error: remote
                .error
                .clone()
                .unwrap_or_else(|| "Không kiểm tra được registry".into()),
        },
    };
}

/// Splits a version-like tag into prefix, numbers and suffix:
/// `v1.2.3-alpine` → (`v`, [1, 2, 3], `-alpine`).
fn tag_shape(tag: &str) -> Option<(&str, Vec<u64>, &str)> {
    static SHAPE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(v?)(\d+(?:\.\d+){0,3})((?:[-_][A-Za-z][A-Za-z0-9._-]*)?)$").unwrap()
    });
    let caps = SHAPE.captures(tag)?;
    let numbers = caps
        .get(2)?
        .as_str()
        .split('.')
        .map(str::parse)
        .collect::<Result<Vec<u64>, _>>()
        .ok()?;
    // Date stamps such as `20240101` are not semantic versions.
    if numbers.first().is_some_and(|first| *first >= 1000) {
        return None;
    }
    Some((caps.get(1)?.as_str(), numbers, caps.get(3)?.as_str()))
}

/// The highest tag with the same shape as `current` that is newer than it.
pub fn newer_tag(current: &str, tags: &[String]) -> Option<String> {
    let (prefix, numbers, suffix) = tag_shape(current)?;
    tags.iter()
        .filter_map(|tag| {
            let (p, n, s) = tag_shape(tag)?;
            (p == prefix && s == suffix && n.len() == numbers.len() && n > numbers)
                .then_some((n, tag))
        })
        .max()
        .map(|(_, tag)| tag.clone())
}

// ---------------------------------------------------------------------------
// Updates
// ---------------------------------------------------------------------------

/// One update step, shown in previews and run in order.
#[derive(Clone, Debug)]
pub struct Step {
    #[allow(dead_code)]
    pub label: &'static str,
    pub command: Vec<String>,
}

/// The commands an update will run, for the confirmation preview.
pub fn plan(container: &Container, raw: &Raw) -> Result<Vec<Step>> {
    if let Some(blocker) = &container.blocker {
        bail!("{blocker}");
    }
    let reference = container
        .reference()
        .context("Không đọc được tên image của container")?;
    match &container.compose {
        Some(compose) => {
            let prefix = compose_prefix(compose)?;
            Ok(vec![
                Step {
                    label: "pull",
                    command: [prefix.as_slice(), &["pull".into(), compose.service.clone()]]
                        .concat(),
                },
                Step {
                    label: "up",
                    command: [
                        prefix.as_slice(),
                        &[
                            "up".into(),
                            "-d".into(),
                            "--no-deps".into(),
                            compose.service.clone(),
                        ],
                    ]
                    .concat(),
                },
            ])
        }
        None => {
            let value = raw
                .containers
                .get(&container.id)
                .context("Thiếu dữ liệu inspect của container")?;
            let image = raw
                .images
                .get(&container.image_id)
                .context("Thiếu dữ liệu inspect của image")?;
            let spec = create_spec(value, image).map_err(|error| anyhow!(error))?;
            let backup = backup_name(&container.name);
            let mut steps = vec![Step {
                label: "pull",
                command: docker(&["pull", &reference.display()]),
            }];
            if container.running() {
                steps.push(Step {
                    label: "stop",
                    command: docker(&[
                        "stop",
                        "-t",
                        &spec.stop_timeout.to_string(),
                        &container.name,
                    ]),
                });
            }
            steps.push(Step {
                label: "rename",
                command: docker(&["rename", &container.name, &backup]),
            });
            steps.push(Step {
                label: "create",
                command: spec.create.clone(),
            });
            steps.extend(spec.connect.iter().map(|command| Step {
                label: "network",
                command: command.clone(),
            }));
            if container.running() {
                steps.push(Step {
                    label: "start",
                    command: docker(&["start", &container.name]),
                });
            }
            steps.push(Step {
                label: "cleanup",
                command: docker(&["rm", &backup]),
            });
            Ok(steps)
        }
    }
}

/// Commands shown before an update. Demo containers get a representative
/// plan because there is no `docker inspect` data behind them.
pub fn preview(container: &Container, raw: &Raw, demo: bool) -> Result<Vec<String>, String> {
    if let Some(blocker) = &container.blocker {
        return Err(blocker.clone());
    }
    if !demo {
        return plan(container, raw)
            .map(|steps| {
                steps
                    .iter()
                    .map(|step| display_command(&step.command))
                    .collect()
            })
            .map_err(|error| redact(&format!("{error:#}")));
    }
    let name = &container.name;
    let image = container
        .reference()
        .map_or_else(|| container.image.clone(), |image| image.display());
    Ok(match &container.compose {
        Some(compose) => {
            let prefix = format!(
                "docker compose -p {} --project-directory {} -f {}",
                compose.project,
                compose.working_dir.as_deref().unwrap_or("."),
                compose.config_files.join(" -f ")
            );
            vec![
                format!("{prefix} pull {}", compose.service),
                format!("{prefix} up -d --no-deps {}", compose.service),
            ]
        }
        None => vec![
            format!("docker pull {image}"),
            format!("docker stop -t 10 {name}"),
            format!("docker rename {name} {}", backup_name(name)),
            format!(
                "docker create --name {name} --publish 443:443/tcp --restart unless-stopped {image}"
            ),
            format!("docker start {name}"),
            format!("docker rm {}", backup_name(name)),
        ],
    })
}

fn backup_name(name: &str) -> String {
    format!("{name}-deguenv-backup")
}

fn compose_prefix(compose: &Compose) -> Result<Vec<String>> {
    static COMPOSE: LazyLock<Option<Vec<String>>> = LazyLock::new(|| {
        let cancel = AtomicBool::new(false);
        if find("docker").is_some()
            && run(
                &docker(&["compose", "version"]),
                Duration::from_secs(15),
                &cancel,
            )
            .is_ok_and(|output| output.code == Some(0))
        {
            Some(docker(&["compose"]))
        } else if find("docker-compose").is_some() {
            Some(vec!["docker-compose".into()])
        } else {
            None
        }
    });
    let mut command = COMPOSE
        .clone()
        .context("Không tìm thấy Docker Compose (docker compose hoặc docker-compose)")?;
    command.extend(["-p".into(), compose.project.clone()]);
    if let Some(dir) = &compose.working_dir {
        command.extend(["--project-directory".into(), dir.clone()]);
    }
    for file in &compose.config_files {
        command.extend(["-f".into(), file.clone()]);
    }
    Ok(command)
}

/// Shows a command with environment values hidden.
pub fn display_command(command: &[String]) -> String {
    let mut hide_next = false;
    let parts: Vec<String> = command
        .iter()
        .map(|arg| {
            let shown = if hide_next {
                match arg.split_once('=') {
                    Some((key, _)) => format!("{}=•••", redact(key)),
                    None => redact(arg),
                }
            } else {
                redact(arg)
            };
            hide_next = matches!(arg.as_str(), "-e" | "--env");
            if shown.is_empty() || shown.contains(char::is_whitespace) || shown.contains('"') {
                format!("\"{}\"", shown.replace('"', "\\\""))
            } else {
                shown
            }
        })
        .collect();
    parts.join(" ")
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Updated {
    pub before: String,
    pub after: String,
    /// The update found nothing newer once it pulled.
    pub unchanged: bool,
}

#[derive(Clone, Copy)]
pub struct Updater<'a> {
    pub timeout: Duration,
    pub cancel: &'a AtomicBool,
    pub demo: bool,
    pub dry_run: bool,
}

impl Updater<'_> {
    /// Updates one container. `report(step, line)` receives progress.
    pub fn update(&self, container: &Container, report: &dyn Fn(&str, &str)) -> Result<Updated> {
        if self.demo || self.dry_run {
            return self.simulate(container, report);
        }
        if let Some(blocker) = &container.blocker {
            bail!("{blocker}");
        }
        let reference = container
            .reference()
            .context("Không đọc được tên image của container")?;
        match &container.compose {
            Some(compose) => self.compose(container, compose, report),
            None => self.recreate(container, &reference, report),
        }
    }

    fn simulate(&self, container: &Container, report: &dyn Fn(&str, &str)) -> Result<Updated> {
        let steps: &[&str] = if container.compose.is_some() {
            &["pull", "up"]
        } else if container.running() {
            &[
                "pull", "stop", "rename", "create", "start", "verify", "cleanup",
            ]
        } else {
            &["pull", "rename", "create", "cleanup"]
        };
        for step in steps {
            if self.cancel.load(Ordering::Relaxed) {
                bail!("Đã hủy");
            }
            report(
                step,
                if self.dry_run {
                    "dry-run: bỏ qua lệnh"
                } else {
                    "mô phỏng"
                },
            );
            if self.demo {
                thread::sleep(Duration::from_millis(220));
            }
        }
        Ok(Updated {
            before: short_image(&container.image_id),
            after: match &container.check {
                Check::Available { remote } => short_digest(remote),
                _ => short_image(&container.image_id),
            },
            unchanged: false,
        })
    }

    fn exec(&self, step: &str, command: &[String], report: &dyn Fn(&str, &str)) -> Result<String> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!("Đã hủy");
        }
        report(step, &format!("$ {}", display_command(command)));
        let output = process::run(command, self.timeout, self.cancel, None, |_, line| {
            let line = line.trim();
            if !line.is_empty() {
                report(step, &redact(line));
            }
        })?;
        Ok(output.checked()?.trim().to_owned())
    }

    fn inspect(&self, target: &str) -> Result<Value> {
        let output = run(
            &docker(&["container", "inspect", target]),
            INSPECT_TIMEOUT,
            self.cancel,
        )?;
        inspect_array(&output)?
            .into_iter()
            .next()
            .context("Không tìm thấy container")
    }

    fn compose(
        &self,
        container: &Container,
        compose: &Compose,
        report: &dyn Fn(&str, &str),
    ) -> Result<Updated> {
        let prefix = compose_prefix(compose)?;
        let before = container.image_id.clone();
        self.exec(
            "pull",
            &[prefix.as_slice(), &["pull".into(), compose.service.clone()]].concat(),
            report,
        )?;
        self.exec(
            "up",
            &[
                prefix.as_slice(),
                &[
                    "up".into(),
                    "-d".into(),
                    "--no-deps".into(),
                    compose.service.clone(),
                ],
            ]
            .concat(),
            report,
        )?;
        let after = self
            .inspect(&container.name)
            .or_else(|_| {
                let ps_cmd = [
                    prefix.as_slice(),
                    &["ps".into(), "-q".into(), compose.service.clone()],
                ]
                .concat();
                let out = run(&ps_cmd, INSPECT_TIMEOUT, self.cancel)?;
                let id = out
                    .checked()?
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .context("Không tìm thấy container service sau compose up")?
                    .to_owned();
                self.inspect(&id)
            })
            .ok()
            .and_then(|value| {
                value
                    .get("Image")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| before.clone());
        report("verify", "compose up hoàn tất");
        Ok(Updated {
            unchanged: after == before,
            before: short_image(&before),
            after: short_image(&after),
        })
    }

    fn recreate(
        &self,
        container: &Container,
        reference: &ImageRef,
        report: &dyn Fn(&str, &str),
    ) -> Result<Updated> {
        // Build the plan from fresh data, never from the snapshot on screen.
        let value = self.inspect(&container.id)?;
        let old_image = value
            .get("Image")
            .and_then(Value::as_str)
            .context("Container không có image ID")?
            .to_owned();
        let image = run(
            &docker(&["image", "inspect", &old_image]),
            INSPECT_TIMEOUT,
            self.cancel,
        )
        .and_then(|output| inspect_array(&output))?
        .into_iter()
        .next()
        .context("Không tìm thấy image của container")?;
        let spec = create_spec(&value, &image).map_err(|error| anyhow!(error))?;
        let name = value
            .get("Name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim_start_matches('/')
            .to_owned();
        let running = value
            .pointer("/State/Running")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let pulled_ref = reference.display();
        self.exec("pull", &docker(&["pull", &pulled_ref]), report)?;
        let new_image = run(
            &docker(&["image", "inspect", "--format", "{{.Id}}", &pulled_ref]),
            INSPECT_TIMEOUT,
            self.cancel,
        )?
        .checked()?
        .trim()
        .to_owned();
        if new_image == old_image {
            report(
                "verify",
                "Image đã là bản mới nhất; không cần tạo lại container.",
            );
            return Ok(Updated {
                before: short_image(&old_image),
                after: short_image(&new_image),
                unchanged: true,
            });
        }

        let backup = backup_name(&name);
        if run(
            &docker(&["container", "inspect", "--format", "{{.Id}}", &backup]),
            INSPECT_TIMEOUT,
            self.cancel,
        )
        .is_ok_and(|output| output.code == Some(0))
        {
            bail!(
                "Container dự phòng {backup} đã tồn tại từ lần chạy trước; hãy kiểm tra hoặc xóa nó trước khi cập nhật."
            );
        }
        if running {
            self.exec(
                "stop",
                &docker(&["stop", "-t", &spec.stop_timeout.to_string(), &name]),
                report,
            )?;
        }
        if let Err(error) = self.exec("rename", &docker(&["rename", &name, &backup]), report) {
            if running {
                let _ = self.restore_start(&name, report);
            }
            return Err(error);
        }
        let result = self.start_new(&spec, &name, running, report);
        match result {
            Ok(()) => {
                if let Err(error) = self.exec("cleanup", &docker(&["rm", &backup]), report) {
                    report(
                        "cleanup",
                        &format!("Không xóa được container dự phòng {backup}: {error:#}"),
                    );
                }
                Ok(Updated {
                    before: short_image(&old_image),
                    after: short_image(&new_image),
                    unchanged: false,
                })
            }
            Err(error) => {
                report(
                    "rollback",
                    &format!("Lỗi: {error:#}. Đang khôi phục container cũ…"),
                );
                let restored = self.rollback(&name, &backup, running, report);
                match restored {
                    Ok(()) => Err(error.context("Đã khôi phục container cũ")),
                    Err(rollback) => Err(error.context(format!(
                        "KHÔNG khôi phục được container cũ ({rollback:#}); bản dự phòng: {backup}"
                    ))),
                }
            }
        }
    }

    fn start_new(
        &self,
        spec: &CreateSpec,
        name: &str,
        running: bool,
        report: &dyn Fn(&str, &str),
    ) -> Result<()> {
        self.exec("create", &spec.create, report)?;
        for command in &spec.connect {
            self.exec("network", command, report)?;
        }
        if running {
            self.exec("start", &docker(&["start", name]), report)?;
            self.verify(name, spec.health_timeout, report)?;
        }
        Ok(())
    }

    /// Waits until the new container is up (and healthy, when it has a
    /// healthcheck) and stays up.
    fn verify(
        &self,
        name: &str,
        health_timeout: Duration,
        report: &dyn Fn(&str, &str),
    ) -> Result<()> {
        let started = Instant::now();
        let settle = Duration::from_secs(5);
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                bail!("Đã hủy");
            }
            let value = self.inspect(name)?;
            let state = |key: &str| value.pointer(&format!("/State/{key}")).cloned();
            let running = state("Running").and_then(|v| v.as_bool()).unwrap_or(false);
            let restarting = state("Restarting")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let restarts = value
                .get("RestartCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let health = value
                .pointer("/State/Health/Status")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if !running || restarting || restarts > 0 {
                let code = state("ExitCode")
                    .and_then(|v| v.as_i64())
                    .unwrap_or_default();
                let error = state("Error")
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .filter(|e| !e.is_empty())
                    .map(|e| format!(" · {}", redact(&e)))
                    .unwrap_or_default();
                bail!("Container mới không chạy ổn định (exit {code}{error})");
            }
            match health.as_deref() {
                Some("unhealthy") => bail!("Container mới báo unhealthy"),
                Some("healthy") if started.elapsed() >= Duration::from_secs(1) => {
                    report("verify", "healthy");
                    return Ok(());
                }
                Some(_) if started.elapsed() > health_timeout => {
                    bail!(
                        "Hết thời gian chờ healthcheck ({}s)",
                        health_timeout.as_secs()
                    )
                }
                None if started.elapsed() >= settle => {
                    report("verify", "Container mới đang chạy ổn định");
                    return Ok(());
                }
                _ => thread::sleep(Duration::from_millis(500)),
            }
        }
    }

    fn rollback(
        &self,
        name: &str,
        backup: &str,
        running: bool,
        report: &dyn Fn(&str, &str),
    ) -> Result<()> {
        // Rollback must run even after a cancel request.
        let never = AtomicBool::new(false);
        let rollback = Updater {
            cancel: &never,
            ..*self
        };
        let exists = |target: &str| {
            run(
                &docker(&["container", "inspect", "--format", "{{.Id}}", target]),
                INSPECT_TIMEOUT,
                &never,
            )
            .is_ok_and(|output| output.code == Some(0))
        };
        if exists(name) {
            rollback.exec("rollback", &docker(&["rm", "-f", name]), report)?;
        }
        rollback.exec("rollback", &docker(&["rename", backup, name]), report)?;
        if running {
            rollback.exec("rollback", &docker(&["start", name]), report)?;
        }
        report("rollback", "Đã khôi phục container cũ");
        Ok(())
    }

    fn restore_start(&self, name: &str, report: &dyn Fn(&str, &str)) -> Result<String> {
        let never = AtomicBool::new(false);
        let rollback = Updater {
            cancel: &never,
            ..*self
        };
        rollback.exec("rollback", &docker(&["start", name]), report)
    }
}

pub fn short_image(id: &str) -> String {
    let id = id.strip_prefix("sha256:").unwrap_or(id);
    id.chars().take(12).collect()
}

pub fn short_digest(digest: &str) -> String {
    let (algorithm, hex) = digest.split_once(':').unwrap_or(("", digest));
    let short: String = hex.chars().take(12).collect();
    if algorithm.is_empty() {
        short
    } else {
        format!("{algorithm}:{short}")
    }
}

// ---------------------------------------------------------------------------
// Demo data
// ---------------------------------------------------------------------------

pub fn demo() -> Inventory {
    let digest = |seed: char| format!("sha256:{}", seed.to_string().repeat(64));
    let compose = |project: &str, service: &str| {
        Some(Compose {
            project: project.into(),
            service: service.into(),
            working_dir: Some(format!("D:/projects/{project}")),
            config_files: vec![format!("D:/projects/{project}/compose.yaml")],
        })
    };
    let item = |name: &str, image: &str, state: &str, version: Option<&str>| Container {
        id: format!(
            "{:0<64}",
            name.bytes().map(|b| format!("{b:x}")).collect::<String>()
        ),
        name: name.into(),
        image: image.into(),
        image_id: format!("sha256:{}", crate::state::hash(name)),
        state: state.into(),
        created: "2026-11-02T08:00:00Z".into(),
        version: version.map(str::to_owned),
        ..Container::default()
    };
    let mut containers = vec![
        Container {
            compose: compose("konexforge-erp", "api"),
            check: Check::Available {
                remote: digest('9'),
            },
            ..item(
                "erp-api-1",
                "ghcr.io/konexforge/erp-api:main",
                "running",
                Some("2.14.0"),
            )
        },
        Container {
            compose: compose("konexforge-erp", "db"),
            check: Check::Current,
            newer_tag: Some("17.2-alpine".into()),
            health: Some("healthy".into()),
            ..item("erp-db-1", "postgres:16.4-alpine", "running", Some("16.4"))
        },
        Container {
            compose: compose("konexforge-erp", "cache"),
            check: Check::Available {
                remote: digest('8'),
            },
            ..item("erp-cache-1", "redis:7-alpine", "running", Some("7.4.1"))
        },
        Container {
            check: Check::Available {
                remote: digest('7'),
            },
            ..item("nginx-proxy", "nginx:1.27", "running", Some("1.27.2"))
        },
        Container {
            check: Check::Downloaded,
            ..item(
                "portainer",
                "portainer/portainer-ce:latest",
                "running",
                Some("2.24.0"),
            )
        },
        Container {
            check: Check::Pinned,
            ..item(
                "mailpit",
                "axllent/mailpit@sha256:4a3ef1e2b7f4c9d0aa11bb22cc33dd44ee55ff66778899aabbccddeeff001122",
                "running",
                None,
            )
        },
        Container {
            check: Check::Local,
            ..item("hrbo-worker", "hrbo-worker:dev", "exited", None)
        },
        Container {
            check: Check::Failed {
                error: "Registry yêu cầu đăng nhập (docker login)".into(),
            },
            ..item(
                "license-audit",
                "registry.konexforge.com/tools/license-audit:1.4",
                "exited",
                None,
            )
        },
        Container {
            check: Check::Available {
                remote: digest('6'),
            },
            blocker: Some("Container dùng --rm (tự xóa khi dừng); hãy tạo lại thủ công.".into()),
            ..item("scratch-runner", "alpine:3.21", "running", None)
        },
    ];
    for container in &mut containers {
        container.digests = vec![digest('1')];
        container.checked_at = Some(now());
    }
    Inventory {
        server_version: "29.1.3 (demo)".into(),
        containers,
    }
}

/// Collects update results into a history session, like tool updates.
pub struct Session {
    inner: crate::state::Session,
}

impl Session {
    pub fn start(log: &Log, demo: bool, dry_run: bool) -> Self {
        Self {
            inner: crate::state::Session {
                id: log.id.clone(),
                kind: "docker".into(),
                started_at: now(),
                finished_at: None,
                status: Outcome::Running,
                dry_run,
                demo,
                log_dir: log.directory.to_string_lossy().into_owned(),
                tools: Vec::new(),
            },
        }
    }

    pub fn record(&mut self, container: &Container, result: &Result<Updated>) {
        let (status, after, error) = match result {
            Ok(updated) if self.inner.dry_run => {
                (Outcome::DryRun, Some(updated.after.clone()), None)
            }
            Ok(updated) if updated.unchanged => {
                (Outcome::Unchanged, Some(updated.after.clone()), None)
            }
            Ok(updated) => (Outcome::Updated, Some(updated.after.clone()), None),
            Err(error) => {
                let text = redact(&format!("{error:#}"));
                let status = if text.contains("Đã hủy") {
                    Outcome::Cancelled
                } else {
                    Outcome::Failed
                };
                (status, None, Some(text))
            }
        };
        let finished = now();
        self.inner.tools.push(Transaction {
            id: format!("{}-{}", self.inner.id, container.short_id()),
            tool_id: format!("docker:{}", container.name),
            manager: match container.method() {
                Method::Compose => "docker compose".into(),
                Method::Recreate => "docker".into(),
            },
            resource: format!("container:{}", container.name),
            source: container.image.clone(),
            action: "update".into(),
            before: short_image(&container.image_id),
            target: match &container.check {
                Check::Available { remote } => Some(short_digest(remote)),
                _ => None,
            },
            after,
            status,
            step: if error.is_some() {
                "failed".into()
            } else {
                "done".into()
            },
            error,
            started_at: finished.clone(),
            finished_at: Some(finished),
            php: None,
        });
    }

    pub fn finish(mut self, store: &Store) -> Result<crate::state::Session> {
        let tools = &self.inner.tools;
        self.inner.status = if tools.iter().any(|t| t.status == Outcome::Failed) {
            Outcome::Failed
        } else if tools.iter().any(|t| t.status == Outcome::Cancelled) {
            Outcome::Cancelled
        } else if self.inner.dry_run {
            Outcome::DryRun
        } else if tools.iter().any(|t| t.status == Outcome::Updated) {
            Outcome::Updated
        } else {
            Outcome::Unchanged
        };
        self.inner.finished_at = Some(now());
        if !self.inner.tools.is_empty() {
            store.save(&self.inner)?;
        }
        Ok(self.inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn references_normalize_like_the_docker_cli() {
        let nginx = parse_reference("nginx").unwrap();
        assert_eq!(nginx.registry, "docker.io");
        assert_eq!(nginx.repository, "library/nginx");
        assert_eq!(nginx.tag(), "latest");
        assert_eq!(nginx.display(), "nginx:latest");
        assert_eq!(nginx.api_base(), "https://registry-1.docker.io");
        let user = parse_reference("portainer/portainer-ce:2.24").unwrap();
        assert_eq!(user.repository, "portainer/portainer-ce");
        assert_eq!(user.display(), "portainer/portainer-ce:2.24");
        let ghcr = parse_reference("ghcr.io/KonexForge/x:1.0".to_lowercase().as_str()).unwrap();
        assert_eq!(ghcr.registry, "ghcr.io");
        assert_eq!(ghcr.api_base(), "https://ghcr.io");
        let local = parse_reference("localhost:5000/team/app:v2").unwrap();
        assert_eq!(local.registry, "localhost:5000");
        assert_eq!(local.api_base(), "http://localhost:5000");
        assert_eq!(local.tag(), "v2");
        let hub = parse_reference("index.docker.io/library/redis:7").unwrap();
        assert_eq!(hub.key(), "docker.io/library/redis:7");
        let pinned = parse_reference(&format!("redis@sha256:{}", "c".repeat(64))).unwrap();
        assert!(pinned.digest.is_some());
        assert!(parse_reference("Bad/Name").is_none());
        assert!(parse_reference("a b").is_none());
        assert!(parse_reference("redis@sha256:short").is_none());
    }

    #[test]
    fn newer_tags_keep_the_tag_shape() {
        let tags: Vec<String> = [
            "16.2-alpine",
            "16.4-alpine",
            "17.1-alpine",
            "17.1",
            "16.9",
            "latest",
            "17-alpine",
            "16.10-alpine",
            "20240101",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert_eq!(
            newer_tag("16.2-alpine", &tags).as_deref(),
            Some("17.1-alpine")
        );
        assert_eq!(newer_tag("16.9", &tags).as_deref(), Some("17.1"));
        assert_eq!(newer_tag("17.1-alpine", &tags), None);
        assert_eq!(newer_tag("latest", &tags), None);
        assert_eq!(newer_tag("20231201", &tags), None);
        assert_eq!(
            newer_tag("v1.2.3", &["v1.10.0".into(), "1.11.0".into()]).as_deref(),
            Some("v1.10.0")
        );
    }

    fn inspect_fixture(labels: Value) -> Value {
        json!({
            "Id": "f".repeat(64),
            "Name": "/web",
            "Image": format!("sha256:{}", "1".repeat(64)),
            "Created": "2026-12-01T00:00:00Z",
            "State": {"Status": "running", "Running": true, "Health": {"Status": "healthy"}},
            "Config": {"Image": "nginx:1.27", "Labels": labels},
        })
    }

    #[test]
    fn containers_parse_compose_labels_and_opt_out() {
        let compose = parse_container(&inspect_fixture(json!({
            "com.docker.compose.project": "erp",
            "com.docker.compose.service": "web",
            "com.docker.compose.project.working_dir": "/srv/erp",
            "com.docker.compose.project.config_files": "/srv/erp/compose.yaml,/srv/erp/compose.prod.yaml",
        })));
        assert_eq!(compose.name, "web");
        assert_eq!(compose.health.as_deref(), Some("healthy"));
        let info = compose.compose.as_ref().unwrap();
        assert_eq!(info.config_files.len(), 2);
        assert_eq!(compose.method(), Method::Compose);
        assert!(compose_blocker(info).unwrap().contains("compose"));
        let skipped = parse_container(&inspect_fixture(json!({"deguenv.update": "false"})));
        assert_eq!(skipped.check, Check::Skipped);
        assert_eq!(skipped.method(), Method::Recreate);
    }

    #[test]
    fn registry_results_classify_containers() {
        let mut container = parse_container(&inspect_fixture(json!({})));
        let current = format!("sha256:{}", "a".repeat(64));
        let newer = format!("sha256:{}", "b".repeat(64));
        container.digests = vec![current.clone()];
        let remote = |digest: &str| Remote {
            digest: Some(digest.to_owned()),
            ..Remote::default()
        };
        let mut up_to_date = container.clone();
        apply(&mut up_to_date, &remote(&current));
        assert_eq!(up_to_date.check, Check::Current);
        let mut outdated = container.clone();
        apply(&mut outdated, &remote(&newer));
        assert!(outdated.updatable());
        // The tag already points at a newer local image the container does not run.
        let mut pulled = container.clone();
        pulled.tag_image_id = Some(format!("sha256:{}", "2".repeat(64)));
        pulled.tag_digests = vec![newer.clone()];
        apply(&mut pulled, &remote(&newer));
        assert_eq!(pulled.check, Check::Downloaded);
        let mut local = container.clone();
        local.digests.clear();
        apply(&mut local, &remote(&newer));
        assert_eq!(local.check, Check::Local);
        let mut failed = container;
        apply(
            &mut failed,
            &Remote {
                error: Some("offline".into()),
                ..Remote::default()
            },
        );
        assert!(matches!(failed.check, Check::Failed { .. }));
    }

    #[test]
    fn displayed_commands_hide_environment_values() {
        let shown = display_command(&docker(&[
            "create",
            "--env",
            "DB_PASSWORD=hunter2",
            "--name",
            "web",
            "--label",
            "a=b c",
            "nginx",
        ]));
        assert!(!shown.contains("hunter2"));
        assert!(shown.contains("--env DB_PASSWORD=•••"), "{shown}");
        assert!(shown.contains("\"a=b c\""));
    }

    #[test]
    fn demo_inventory_covers_every_state() {
        let inventory = demo();
        assert!(inventory.containers.iter().any(Container::updatable));
        assert!(inventory.containers.iter().any(|c| c.blocker.is_some()));
        assert!(
            inventory
                .containers
                .iter()
                .any(|c| c.check == Check::Pinned)
        );
        assert!(inventory.containers.iter().any(|c| c.newer_tag.is_some()));
    }
}
