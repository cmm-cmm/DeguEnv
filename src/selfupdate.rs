//! Checks for a newer DeguEnv and updates the running copy.
//!
//! How an update runs depends on how this copy was installed: package managers
//! update their own packages, `cargo install` rebuilds the release tag, and a
//! binary from GitHub Releases is replaced after its SHA-256 matches. Copies
//! DeguEnv does not own (npx, a project dependency, a source checkout) only get
//! the command to run.

use crate::{
    discovery,
    model::{Command, Config, Language, cmd},
    process::{self, redact, safe_args},
    state::{Log, Outcome, Session, Store, Transaction, now},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const NPM_REGISTRY: &str = "https://registry.npmjs.org";
/// The start-up check asks the network at most this often.
const CHECK_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const DOWNLOAD_LIMIT: u64 = 128 * 1024 * 1024;
const BINARY_LIMIT: u64 = 256 * 1024 * 1024;
const ASIDE_PREFIX: &str = ".deguenv-old-";
/// How long an update waits for another program to let go of a file. Scanning
/// a new executable normally takes an antivirus a few seconds at most.
const LOCK_WAIT: Duration = Duration::from_secs(15);
/// How often a package manager that hits a locked file is started.
const MANAGER_RUNS: usize = 3;
/// npm's servers keep serving a package's old version list for 5 minutes, each
/// package on its own clock. Until then the new `deguenv` can be visible while
/// the package with its executable is not.
const PACKAGE_WAIT: Duration = Duration::from_secs(6 * 60);
/// What npm sends to read a version list, so the answer is the one it gets.
const NPM_ACCEPT: &str = "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*";
/// What the npm launcher resolves to find the executable's package.
const MANIFEST: &str = "package.json";
const BINARY: &str = if cfg!(windows) {
    "deguenv.exe"
} else {
    "deguenv"
};

/// How this copy was installed, and so how it is updated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Channel {
    /// `npm install --global`, with the prefix that holds this copy.
    Npm {
        prefix: PathBuf,
    },
    Pnpm,
    Bun,
    Yarn,
    /// `cargo install`, with the root that holds `bin/`.
    Cargo {
        root: PathBuf,
    },
    /// A binary from GitHub Releases.
    Release,
    Manual(Manual),
}

/// Copies DeguEnv explains how to update but never changes itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Manual {
    /// Run once from a cache: the command that asks for the newest version.
    Ephemeral(&'static str),
    /// A dependency of a project: the command that adds a package.
    Project(&'static str),
    Volta,
    Mise,
    /// Built with `cargo build` in a checkout.
    Source,
    /// No release archive exists for this platform.
    NoBuild,
}

impl Channel {
    pub fn label(&self, language: Language) -> String {
        match self {
            Self::Npm { .. } => language.text("npm (toàn cục)", "npm (global)").into(),
            Self::Pnpm => language.text("pnpm (toàn cục)", "pnpm (global)").into(),
            Self::Bun => language.text("Bun (toàn cục)", "Bun (global)").into(),
            Self::Yarn => language.text("Yarn (toàn cục)", "Yarn (global)").into(),
            Self::Cargo { .. } => "cargo install".into(),
            Self::Release => language
                .text("Tải từ GitHub Releases", "GitHub Releases download")
                .into(),
            Self::Manual(Manual::Ephemeral(command)) => language
                .text(
                    &format!("Chạy tạm ({command})"),
                    &format!("One-off run ({command})"),
                )
                .into(),
            Self::Manual(Manual::Project(_)) => language
                .text("Gói trong một dự án", "Project dependency")
                .into(),
            Self::Manual(Manual::Volta) => "Volta".into(),
            Self::Manual(Manual::Mise) => "mise".into(),
            Self::Manual(Manual::Source) => {
                language.text("Tự build từ mã nguồn", "Source build").into()
            }
            Self::Manual(Manual::NoBuild) => language
                .text("Nền tảng chưa có bản dựng sẵn", "No prebuilt binary")
                .into(),
        }
    }

    /// Stable name for JSON output and History.
    pub fn id(&self) -> &'static str {
        match self {
            Self::Npm { .. } => "npm",
            Self::Pnpm => "pnpm",
            Self::Bun => "bun",
            Self::Yarn => "yarn",
            Self::Cargo { .. } => "cargo",
            Self::Release => "github-release",
            Self::Manual(_) => "manual",
        }
    }

    /// npm copies follow the npm registry, which is published a little after
    /// the GitHub Release; everything else follows GitHub.
    fn uses_npm(&self) -> bool {
        matches!(
            self,
            Self::Npm { .. }
                | Self::Pnpm
                | Self::Bun
                | Self::Yarn
                | Self::Manual(
                    Manual::Ephemeral(_) | Manual::Project(_) | Manual::Volta | Manual::Mise
                )
        )
    }

    /// Global installs that DeguEnv updates through npm's registry.
    fn runs_npm_packages(&self) -> bool {
        matches!(self, Self::Npm { .. } | Self::Pnpm | Self::Bun | Self::Yarn)
    }

    /// The commands an update to `version` runs, or the ones to run by hand.
    fn commands(&self, version: &str) -> Vec<Command> {
        let package = format!("deguenv@{version}");
        match self {
            Self::Npm { prefix } => vec![cmd(&[
                "npm",
                "install",
                "--global",
                "--prefix",
                &prefix.to_string_lossy(),
                "--prefer-online",
                &package,
            ])],
            Self::Pnpm => vec![cmd(&["pnpm", "add", "--global", &package])],
            Self::Bun => vec![cmd(&["bun", "add", "--global", &package])],
            Self::Yarn => vec![cmd(&["yarn", "global", "add", &package])],
            Self::Cargo { root } => vec![cmd(&[
                "cargo",
                "install",
                "--locked",
                "--git",
                REPOSITORY,
                "--tag",
                &format!("v{version}"),
                "--root",
                &root.to_string_lossy(),
                "deguenv",
            ])],
            Self::Release => Vec::new(),
            Self::Manual(Manual::Ephemeral(command)) => {
                vec![command.split(' ').map(str::to_owned).collect()]
            }
            Self::Manual(Manual::Project(command)) => vec![
                command
                    .split(' ')
                    .map(str::to_owned)
                    .chain([package])
                    .collect(),
            ],
            Self::Manual(Manual::Volta) => vec![cmd(&["volta", "install", &package])],
            Self::Manual(Manual::Mise) => vec![cmd(&["mise", "upgrade", "npm:deguenv"])],
            Self::Manual(Manual::Source) => vec![
                cmd(&["git", "pull"]),
                cmd(&["cargo", "build", "--release", "--locked"]),
            ],
            Self::Manual(Manual::NoBuild) => vec![cmd(&[
                "cargo",
                "install",
                "--locked",
                "--git",
                REPOSITORY,
                "--tag",
                &format!("v{version}"),
            ])],
        }
    }
}

/// This running copy of DeguEnv.
#[derive(Debug, Clone)]
pub struct Install {
    pub exe: PathBuf,
    pub channel: Channel,
}

impl Install {
    pub fn detect() -> Result<Self> {
        let exe = env::current_exe().context("Không xác định được file DeguEnv đang chạy")?;
        // Windows canonical paths start with `\\?\`, which package managers
        // reject; Node already hands over the real path there.
        let exe = if cfg!(windows) {
            exe
        } else {
            fs::canonicalize(&exe).unwrap_or(exe)
        };
        Ok(Self {
            channel: channel_of(&exe),
            exe,
        })
    }

    pub fn demo() -> Self {
        let prefix = PathBuf::from(if cfg!(windows) {
            r"C:\Users\demo\AppData\Roaming\npm"
        } else {
            "/home/demo/.local"
        });
        Self {
            exe: prefix.join(BINARY),
            channel: Channel::Npm { prefix },
        }
    }

    /// What an update to `version` does, one line per step.
    pub fn steps(&self, version: &str, language: Language) -> Vec<String> {
        if self.channel == Channel::Release {
            return vec![
                format!(
                    "{} {}",
                    language.text("Tải", "Download"),
                    asset_name(version).unwrap_or_default()
                ),
                language
                    .text(
                        "Đối chiếu SHA-256 với SHA256SUMS của bản phát hành",
                        "Compare its SHA-256 with the release's SHA256SUMS",
                    )
                    .into(),
                format!(
                    "{} {}",
                    language.text("Thay file", "Replace"),
                    self.exe.display()
                ),
            ];
        }
        self.channel
            .commands(version)
            .iter()
            .map(|command| format!("$ {}", display(command)))
            .collect()
    }

    /// Why DeguEnv cannot run the update itself, if it cannot.
    pub fn blocker(&self, language: Language) -> Option<String> {
        let folder = match &self.channel {
            Channel::Manual(Manual::Ephemeral(_)) => {
                return Some(
                    language
                        .text(
                            "Bản này chạy tạm từ cache. Lần sau hãy chạy lệnh dưới đây để lấy bản mới nhất.",
                            "This copy runs from a cache. Next time, run the command below to get the newest version.",
                        )
                        .into(),
                );
            }
            Channel::Manual(Manual::Project(_)) => {
                return Some(
                    language
                        .text(
                            "Bản này là gói của một dự án. Hãy chạy lệnh dưới đây trong thư mục dự án đó.",
                            "This copy belongs to a project. Run the command below in that project's folder.",
                        )
                        .into(),
                );
            }
            Channel::Manual(Manual::NoBuild) => {
                return Some(
                    language
                        .text(
                            "Chưa có bản dựng sẵn cho nền tảng này. Hãy build bản mới bằng lệnh dưới đây.",
                            "There is no prebuilt binary for this platform. Build the new version with the command below.",
                        )
                        .into(),
                );
            }
            Channel::Manual(Manual::Source) => {
                return Some(
                    language
                        .text(
                            "Bản này được build từ mã nguồn. Hãy lấy mã mới rồi build lại trong thư mục mã nguồn.",
                            "This copy was built from source. Pull the new code and build it again in the source folder.",
                        )
                        .into(),
                );
            }
            Channel::Manual(Manual::Volta | Manual::Mise) => {
                let manager = self.channel.label(language);
                return Some(match language {
                    Language::Vi => {
                        format!("Bản này do {manager} quản lý. Hãy cập nhật bằng lệnh dưới đây.")
                    }
                    Language::En => {
                        format!("{manager} manages this copy. Update it with the command below.")
                    }
                });
            }
            Channel::Npm { prefix } => npm_modules(prefix),
            Channel::Release | Channel::Cargo { .. } => self.folder().to_path_buf(),
            Channel::Pnpm | Channel::Bun | Channel::Yarn => return None,
        };
        (!writable(&folder)).then(|| {
            format!(
                "{} {}. {}",
                language.text("Không có quyền ghi vào", "No permission to write to"),
                folder.display(),
                if cfg!(windows) {
                    language.text(
                        "Hãy mở terminal bằng quyền Administrator rồi chạy deguenv --self-update --yes.",
                        "Open a terminal as Administrator and run deguenv --self-update --yes.",
                    )
                } else {
                    language.text(
                        "Hãy chạy lại bằng sudo: sudo deguenv --self-update --yes.",
                        "Run it again with sudo: sudo deguenv --self-update --yes.",
                    )
                }
            )
        })
    }

    fn folder(&self) -> &Path {
        self.exe.parent().unwrap_or(Path::new("."))
    }

    /// The npm package with this executable, such as
    /// `@cmm_cmm/deguenv-win32-x64`: its folder holds `bin/`.
    fn platform_package(&self) -> Option<String> {
        let name = self.exe.ancestors().nth(2)?.file_name()?.to_str()?;
        name.starts_with("deguenv-")
            .then(|| format!("@cmm_cmm/{name}"))
    }

    /// Where a locked Windows executable waits until the next start. A package
    /// manager replaces its own folder, so its copy waits above `node_modules`.
    fn aside_folder(&self) -> PathBuf {
        let mut folder = PathBuf::new();
        for part in self.exe.components() {
            if part.as_os_str().eq_ignore_ascii_case("node_modules") {
                return folder;
            }
            folder.push(part);
        }
        self.folder().to_path_buf()
    }

    /// Removes executables an earlier Windows update had to leave behind.
    pub fn clean(&self) {
        if !cfg!(windows) {
            return;
        }
        for entry in fs::read_dir(self.aside_folder())
            .into_iter()
            .flatten()
            .flatten()
        {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(ASIDE_PREFIX)
            {
                // Still locked while that DeguEnv runs; a later start retries.
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn npm_modules(prefix: &Path) -> PathBuf {
    if cfg!(windows) {
        prefix.join("node_modules")
    } else {
        prefix.join("lib").join("node_modules")
    }
}

fn channel_of(exe: &Path) -> Channel {
    let text = exe.to_string_lossy().replace('\\', "/");
    if let Some(channel) = package_channel(&text, cfg!(windows)) {
        return match channel {
            // npm nests packages in a project too when told to.
            Channel::Npm { prefix } if prefix.join("package.json").is_file() => {
                Channel::Manual(Manual::Project("npm install"))
            }
            channel => channel,
        };
    }
    if let Some(root) = exe.parent().and_then(Path::parent)
        && discovery::cargo_installed(root, "deguenv")
    {
        return Channel::Cargo { root: root.into() };
    }
    let checkout = exe.ancestors().any(|folder| {
        folder.file_name().is_some_and(|name| name == "target")
            && folder
                .parent()
                .is_some_and(|root| root.join("Cargo.toml").is_file())
    });
    if checkout {
        Channel::Manual(Manual::Source)
    } else if asset_name(CURRENT).is_none() {
        Channel::Manual(Manual::NoBuild)
    } else {
        Channel::Release
    }
}

/// The channel of a binary inside `node_modules`, from its path with `/`.
fn package_channel(path: &str, windows: bool) -> Option<Channel> {
    let (_, package) = path.rsplit_once("/node_modules/")?;
    if !package.starts_with("@cmm_cmm/deguenv-") {
        return None;
    }
    let lower = path.to_lowercase();
    let manual = |manual| Some(Channel::Manual(manual));
    if lower.contains("/_npx/") {
        return manual(Manual::Ephemeral("npx deguenv@latest"));
    }
    if lower.contains("/bunx-") {
        return manual(Manual::Ephemeral("bunx deguenv@latest"));
    }
    if lower.contains("/pnpm/dlx/") {
        return manual(Manual::Ephemeral("pnpm dlx deguenv@latest"));
    }
    if lower.contains("/.volta/") || lower.contains("/volta/tools/image/") {
        return manual(Manual::Volta);
    }
    if lower.contains("/mise/installs/") {
        return manual(Manual::Mise);
    }
    // pnpm 11 and later link global packages from the shared store.
    if lower.contains("/links/@cmm_cmm/") {
        return Some(Channel::Pnpm);
    }
    if lower.contains("/.pnpm/") {
        return if lower.contains("/global/") {
            Some(Channel::Pnpm)
        } else {
            manual(Manual::Project("pnpm add"))
        };
    }
    if lower.contains("/install/global/node_modules/") {
        return Some(Channel::Bun);
    }
    if lower.contains("/yarn/") && lower.contains("/global/node_modules/") {
        return Some(Channel::Yarn);
    }
    // npm keeps a global package's dependencies inside the package itself.
    if let Some((prefix, _)) = path.split_once("/node_modules/deguenv/node_modules/") {
        let prefix = if windows {
            Some(prefix)
        } else {
            prefix.strip_suffix("/lib")
        };
        if let Some(prefix) = prefix {
            return Some(Channel::Npm {
                prefix: if windows {
                    prefix.replace('/', "\\").into()
                } else {
                    prefix.into()
                },
            });
        }
    }
    manual(Manual::Project("npm install"))
}

/// The release archive for this platform, or `None` when there is none.
fn asset_name(version: &str) -> Option<String> {
    let platform = if cfg!(all(windows, target_arch = "x86_64")) {
        "windows-x86_64.zip"
    } else if cfg!(all(
        target_os = "linux",
        target_env = "gnu",
        target_arch = "x86_64"
    )) {
        "linux-x86_64.tar.gz"
    } else if cfg!(all(
        target_os = "linux",
        target_env = "gnu",
        target_arch = "aarch64"
    )) {
        "linux-aarch64.tar.gz"
    } else {
        return None;
    };
    Some(format!("deguenv-v{version}-{platform}"))
}

pub fn display(command: &[String]) -> String {
    safe_args(command)
        .iter()
        .map(|arg| {
            if arg.contains(' ') {
                format!("\"{arg}\"")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn release_url(version: &str) -> String {
    format!("{REPOSITORY}/releases/tag/v{version}")
}

/// Whether `latest` is newer than this running version.
pub fn newer(latest: &str) -> bool {
    match (
        semver::Version::parse(latest),
        semver::Version::parse(CURRENT),
    ) {
        (Ok(latest), Ok(current)) => latest > current,
        _ => false,
    }
}

fn writable(folder: &Path) -> bool {
    tempfile::Builder::new()
        .prefix(".deguenv-probe-")
        .tempfile_in(folder)
        .is_ok()
}

/// Test builds may point at a local server; release builds never can.
fn releases_base() -> String {
    #[cfg(debug_assertions)]
    if let Ok(base) = env::var("DEGUENV_TEST_RELEASES") {
        return base;
    }
    format!("{REPOSITORY}/releases")
}

/// Test builds may shorten the wait for npm; release builds never do.
fn package_wait() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(seconds) = env::var("DEGUENV_TEST_PACKAGE_WAIT")
        .ok()
        .and_then(|value| value.parse().ok())
    {
        return Duration::from_secs(seconds);
    }
    PACKAGE_WAIT
}

/// The registry npm is set to use, when it can be asked directly.
fn npm_registry() -> String {
    ["npm_config_registry", "NPM_CONFIG_REGISTRY"]
        .iter()
        .find_map(|name| env::var(name).ok())
        .map(|url| url.trim_end_matches('/').to_owned())
        .filter(|url| {
            !url.contains('@')
                && (url.starts_with("https://")
                    || cfg!(debug_assertions) && url.starts_with("http://127.0.0.1:"))
        })
        .unwrap_or_else(|| NPM_REGISTRY.into())
}

#[derive(Debug, Clone)]
pub struct Event {
    pub step: &'static str,
    pub text: String,
    pub percent: Option<u16>,
}

pub struct Updater<'a> {
    pub install: &'a Install,
    pub config: &'a Config,
    pub store: &'a Store,
    pub language: Language,
    pub cancel: &'a AtomicBool,
    pub demo: bool,
}

impl Updater<'_> {
    fn text<'t>(&self, vietnamese: &'t str, english: &'t str) -> &'t str {
        self.language.text(vietnamese, english)
    }

    fn cancelled(&self) -> Result<()> {
        ensure!(
            !self.cancel.load(Ordering::Relaxed),
            "{}",
            self.text("Đã hủy", "Cancelled")
        );
        Ok(())
    }

    fn agent(&self, base: &str, timeout: Duration, redirects: u32) -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .timeout_connect(Some(Duration::from_secs(8)))
            .max_redirects(redirects)
            .https_only(!base.starts_with("http://127.0.0.1:"))
            .user_agent(concat!("deguenv/", env!("CARGO_PKG_VERSION")))
            .tls_config(process::tls())
            .build()
            .new_agent()
    }

    /// The newest published version. `live` skips the saved answer.
    pub fn latest(&self, live: bool) -> Result<String> {
        if self.demo {
            thread::sleep(Duration::from_millis(400));
            let mut next = semver::Version::parse(CURRENT)?;
            next.minor += 1;
            next.patch = 0;
            return Ok(next.to_string());
        }
        let npm = self.install.channel.uses_npm();
        let key = if npm {
            "self-update:npm"
        } else {
            "self-update:github"
        };
        if !live
            && self.config.cache_ttl_seconds > 0
            && let Some((fetched_at, value)) = self.store.cache_json(key)
            && (0..CHECK_TTL.as_secs() as i64)
                .contains(&(chrono::Utc::now().timestamp() - fetched_at))
            && let Some(version) = value.as_str()
        {
            return Ok(version.to_owned());
        }
        let version = if npm {
            self.latest_on_npm()?
        } else {
            self.latest_on_github()?
        };
        self.store.save_cache_json(
            key,
            chrono::Utc::now().timestamp(),
            &serde_json::Value::String(version.clone()),
        );
        Ok(version)
    }

    fn latest_on_npm(&self) -> Result<String> {
        let registry = npm_registry();
        let direct = (|| -> Result<String> {
            let value: serde_json::Value = self
                .agent(&registry, Duration::from_secs(15), 3)
                .get(format!("{registry}/deguenv/latest"))
                .header("Accept", "application/json")
                .call()?
                .body_mut()
                .with_config()
                .limit(1024 * 1024)
                .read_json()?;
            valid_version(value.get("version").and_then(serde_json::Value::as_str))
        })();
        // npm knows about private registries, sign-ins and proxies from .npmrc.
        direct.or_else(|error| {
            if process::find("npm").is_none() {
                return Err(error);
            }
            let output = process::run(
                &cmd(&["npm", "view", "deguenv", "dist-tags.latest", "--json"]),
                Duration::from_secs(20),
                self.cancel,
                None,
                |_, _| {},
            )?;
            valid_version(Some(output.checked()?.trim().trim_matches('"')))
        })
    }

    /// `releases/latest` redirects to the newest stable tag, without the
    /// request limits of the GitHub API.
    fn latest_on_github(&self) -> Result<String> {
        let base = releases_base();
        let response = self
            .agent(&base, Duration::from_secs(15), 0)
            .get(format!("{base}/latest"))
            .call()?;
        let tag = response
            .headers()
            .get("Location")
            .and_then(|value| value.to_str().ok())
            .and_then(|url| url.rsplit_once("/tag/v"))
            .map(|(_, tag)| tag);
        valid_version(tag)
    }

    /// Installs `version` over the running copy and records it in History.
    pub fn run(&self, version: &str, log: &Log, report: &dyn Fn(Event)) -> Result<Session> {
        let started_at = now();
        let report = |event: Event| {
            let event = Event {
                text: redact(&event.text),
                ..event
            };
            let _ = log.entry("deguenv", event.step, &event.text);
            report(event);
        };
        let result = if self.demo {
            self.simulate(version, &report)
        } else {
            self.install(version, &report)
        };
        let (status, error) = match &result {
            Ok(()) => (Outcome::Updated, None),
            Err(error) => (
                if self.cancel.load(Ordering::Relaxed) {
                    Outcome::Cancelled
                } else {
                    Outcome::Failed
                },
                Some(redact(&format!("{error:#}"))),
            ),
        };
        if let Some(error) = &error {
            let _ = log.entry("deguenv", "error", error);
        }
        let finished_at = Some(now());
        let session = Session {
            id: log.id.clone(),
            kind: "self-update".into(),
            started_at: started_at.clone(),
            finished_at: finished_at.clone(),
            status,
            dry_run: false,
            demo: self.demo,
            log_dir: log.directory.to_string_lossy().into_owned(),
            tools: vec![Transaction {
                id: format!("{}-self", log.id),
                tool_id: "deguenv".into(),
                manager: self.install.channel.id().into(),
                resource: "self-update".into(),
                source: self.install.exe.to_string_lossy().into_owned(),
                action: "update".into(),
                before: CURRENT.into(),
                target: Some(version.into()),
                after: result.is_ok().then(|| version.to_owned()),
                status,
                step: if result.is_ok() { "done" } else { "failed" }.into(),
                error,
                started_at,
                finished_at,
                php: None,
            }],
        };
        self.store.save(&session)?;
        log.summary(&session)?;
        Ok(session)
    }

    fn simulate(&self, version: &str, report: &dyn Fn(Event)) -> Result<()> {
        for line in self.install.steps(version, self.language) {
            self.cancelled()?;
            say(report, "install", &line);
            thread::sleep(Duration::from_millis(600));
        }
        say(
            report,
            "verify",
            self.text("Xác minh phiên bản mô phỏng", "Simulated verification"),
        );
        thread::sleep(Duration::from_millis(400));
        self.cancelled()
    }

    fn install(&self, version: &str, report: &dyn Fn(Event)) -> Result<()> {
        valid_version(Some(version))?;
        if let Some(blocker) = self.install.blocker(self.language) {
            bail!("{blocker}");
        }
        if self.install.channel.runs_npm_packages() {
            self.wait_for_packages(version, report)?;
        }
        let busy = self.text(
            "Một phiên DeguEnv khác đang cập nhật. Hãy thử lại sau.",
            "Another DeguEnv session is updating. Try again later.",
        );
        let _lock = self.store.lock("self-update")?.context(busy.to_owned())?;
        // Tool updates through the same package manager hold this lock.
        let _manager = match self.install.channel.id() {
            id @ ("npm" | "pnpm" | "cargo") => Some(self.store.lock(id)?.context(busy.to_owned())?),
            _ => None,
        };
        self.install.clean();
        if self.install.channel == Channel::Release {
            self.replace_binary(version, report)
        } else {
            self.run_manager(version, report)
        }
    }

    /// Package managers skip an optional package they cannot find, so an update
    /// that starts too early installs a DeguEnv without its executable.
    fn wait_for_packages(&self, version: &str, report: &dyn Fn(Event)) -> Result<()> {
        let Some(platform) = self.install.platform_package() else {
            return Ok(());
        };
        let start = Instant::now();
        let mut told = false;
        for package in [platform.as_str(), "deguenv"] {
            // When nobody can tell, the check after the install decides.
            while !self.published(package, version).unwrap_or(true) {
                self.cancelled()?;
                let left = package_wait().saturating_sub(start.elapsed());
                if left.is_zero() {
                    bail!(
                        "{}",
                        match self.language {
                            Language::Vi => format!(
                                "npm chưa có đủ gói của DeguEnv {version}. Bản đang cài được giữ nguyên. Hãy cập nhật lại sau ít phút"
                            ),
                            Language::En => format!(
                                "npm does not have every package of DeguEnv {version} yet. The installed version was kept. Update again in a few minutes"
                            ),
                        }
                    );
                }
                if !told {
                    told = true;
                    say(
                        report,
                        "prepare",
                        &match self.language {
                            Language::Vi => format!(
                                "DeguEnv {version} vừa phát hành và npm chưa có đủ gói. DeguEnv đang chờ, thường không quá 5 phút."
                            ),
                            Language::En => format!(
                                "DeguEnv {version} was just released and npm does not have every package yet. Waiting, normally up to 5 minutes."
                            ),
                        },
                    );
                }
                let pause = Instant::now();
                while pause.elapsed() < left.min(Duration::from_secs(10)) {
                    self.cancelled()?;
                    thread::sleep(Duration::from_millis(100));
                }
            }
        }
        Ok(())
    }

    /// Whether the registry already lists `version` of `package`.
    fn published(&self, package: &str, version: &str) -> Result<bool> {
        let registry = npm_registry();
        let direct = (|| -> Result<bool> {
            let list: serde_json::Value = self
                .agent(&registry, Duration::from_secs(15), 3)
                .get(format!("{registry}/{}", package.replace('/', "%2f")))
                .header("Accept", NPM_ACCEPT)
                .call()?
                .body_mut()
                .with_config()
                .limit(16 * 1024 * 1024)
                .read_json()?;
            let versions = list.get("versions").context("versions")?;
            Ok(versions.get(version).is_some())
        })();
        direct.or_else(|error| {
            if process::find("npm").is_none() {
                return Err(error);
            }
            let output = process::run(
                &cmd(&[
                    "npm",
                    "view",
                    &format!("{package}@{version}"),
                    "version",
                    "--json",
                    "--prefer-online",
                ]),
                Duration::from_secs(20),
                self.cancel,
                None,
                |_, _| {},
            )?;
            match output.checked() {
                Ok(found) => Ok(found.contains(version)),
                Err(error) if format!("{error:#}").contains("E404") => Ok(false),
                Err(error) => Err(error),
            }
        })
    }

    fn run_manager(&self, version: &str, report: &dyn Fn(Event)) -> Result<()> {
        if matches!(self.install.channel, Channel::Cargo { .. }) {
            say(
                report,
                "prepare",
                self.text(
                    "Cargo sẽ build lại từ mã nguồn, có thể mất vài phút.",
                    "Cargo rebuilds from source, which can take a few minutes.",
                ),
            );
        }
        let saved = self.save(report)?;
        self.unlock_exe(report)?;
        if let Err(error) = self.run_commands(version, report) {
            self.restore(saved.path(), report)?;
            return Err(error);
        }
        say(report, "verify", self.text("Xác minh", "Verifying"));
        let found = match self.installed(version) {
            Err(error) if self.install.channel.runs_npm_packages() => {
                return Err(self.reinstall(saved.path(), error, report));
            }
            found => found?,
        };
        ensure!(
            found == version,
            "{} {found}.",
            self.text(
                "Lệnh cập nhật đã chạy xong nhưng DeguEnv vẫn báo phiên bản",
                "The update command finished, but DeguEnv still reports version",
            )
        );
        Ok(())
    }

    /// The version that runs from now on, or why none does.
    fn installed(&self, version: &str) -> Result<String> {
        process::invalidate_path_cache();
        let own = self.reported(&self.install.exe);
        if matches!(&own, Ok(found) if found == version) {
            return own;
        }
        let Some(launcher) = process::find("deguenv") else {
            return own;
        };
        let on_path = self.reported(&launcher);
        // pnpm puts every version in its own folder, so only the command
        // knows. Elsewhere the command can be another copy of DeguEnv.
        if self.install.channel == Channel::Pnpm
            || matches!(&on_path, Ok(found) if found == version)
        {
            on_path
        } else {
            own
        }
    }

    /// Goes back to the running version after an install that left no working
    /// DeguEnv. Asking for the new version again does not help: Bun considers
    /// it installed. Always returns the error to show.
    fn reinstall(
        &self,
        saved: &Path,
        error: anyhow::Error,
        report: &dyn Fn(Event),
    ) -> anyhow::Error {
        say(
            report,
            "install",
            self.text(
                "Bản mới thiếu file chạy, đang cài lại bản cũ",
                "The new version has no executable, installing the old one again",
            ),
        );
        let back = self
            .run_commands(CURRENT, report)
            .and_then(|()| self.installed(CURRENT))
            .or_else(|_| {
                self.restore(saved, report)?;
                self.installed(CURRENT)
            });
        say(report, "verify", &format!("{error:#}"));
        anyhow::Error::msg(match (back, self.language) {
            (Ok(_), Language::Vi) => format!(
                "Bản mới không chạy được, có thể vì npm chưa có đủ gói. DeguEnv đã trở lại bản {CURRENT}. Hãy cập nhật lại sau ít phút"
            ),
            (Ok(_), Language::En) => format!(
                "The new version did not run, possibly because npm does not have every package yet. DeguEnv went back to {CURRENT}. Update again in a few minutes"
            ),
            (Err(_), language) => format!(
                "{}: {}",
                language.text(
                    "Bản mới không chạy được và DeguEnv không cài lại được bản cũ. Hãy chạy lệnh",
                    "The new version does not run and DeguEnv could not install the old one again. Run",
                ),
                self.install
                    .channel
                    .commands(CURRENT)
                    .iter()
                    .map(|command| display(command))
                    .collect::<Vec<_>>()
                    .join(" && ")
            ),
        })
    }

    /// Copies the executable, and the manifest its npm launcher looks for, to
    /// a folder that lasts until the update ends.
    fn save(&self, report: &dyn Fn(Event)) -> Result<tempfile::TempDir> {
        let saved = tempfile::tempdir()?;
        let (exe, copy) = (&self.install.exe, saved.path().join(BINARY));
        self.patiently(report, exe, true, || fs::copy(exe, &copy))
            .map_err(|error| self.not_replaced(error))?;
        if let Some(manifest) = self.manifest()
            && manifest.is_file()
        {
            fs::copy(manifest, saved.path().join(MANIFEST))?;
        }
        Ok(saved)
    }

    /// Puts back what an update removed from [`Self::save`]'s files.
    fn restore(&self, saved: &Path, report: &dyn Fn(Event)) -> Result<()> {
        let files = [
            (Some(self.install.exe.clone()), BINARY),
            (self.manifest(), MANIFEST),
        ];
        for (target, name) in files {
            let copy = saved.join(name);
            let Some(target) = target.filter(|target| copy.is_file() && !target.exists()) else {
                continue;
            };
            if let Some(folder) = target.parent() {
                fs::create_dir_all(folder)?;
            }
            self.patiently(report, &target, false, || fs::copy(&copy, &target))
                .with_context(|| {
                    format!(
                        "{} {}",
                        self.text("Không khôi phục được", "Could not restore"),
                        target.display()
                    )
                })?;
        }
        Ok(())
    }

    fn manifest(&self) -> Option<PathBuf> {
        self.install
            .channel
            .runs_npm_packages()
            .then(|| self.install.exe.ancestors().nth(2))
            .flatten()
            .map(|package| package.join(MANIFEST))
    }

    /// Runs the package manager's install of `version`.
    fn run_commands(&self, version: &str, report: &dyn Fn(Event)) -> Result<()> {
        static NEVER: AtomicBool = AtomicBool::new(false);
        let cargo = matches!(self.install.channel, Channel::Cargo { .. });
        // An empty folder keeps a project's .npmrc or workspace out of it.
        let folder = tempfile::tempdir()?;
        for command in self.install.channel.commands(version) {
            say(report, "install", &format!("$ {}", display(&command)));
            let command = match discovery::windows_npm_cli(false) {
                Some((node, cli)) if command[0] == "npm" => [
                    node.to_string_lossy().into_owned(),
                    cli.to_string_lossy().into_owned(),
                ]
                .into_iter()
                .chain(command.into_iter().skip(1))
                .collect(),
                _ => command,
            };
            let mut runs = 0;
            loop {
                runs += 1;
                // The file is missing while a broken install is repaired.
                let free = !cfg!(windows)
                    || !self.install.exe.exists()
                    || self
                        .patiently(report, &self.install.exe, true, || {
                            open_alone(&self.install.exe)
                        })
                        .is_ok();
                // Going back to the old version finishes even when cancelled.
                if version != CURRENT {
                    self.cancelled()?;
                }
                let result = process::run(
                    &command,
                    Duration::from_secs(self.config.timeout_seconds.max(if cargo {
                        3600
                    } else {
                        60
                    })),
                    // Stopping a package manager halfway can leave no DeguEnv at
                    // all; cargo only touches the binary once the build is done.
                    if cargo { self.cancel } else { &NEVER },
                    Some(folder.path()),
                    |_, line| {
                        if !line.trim().is_empty() {
                            say(report, "install", line);
                        }
                    },
                )
                .and_then(|output| output.checked().map(|_| ()));
                let Err(error) = result else {
                    break;
                };
                if !cfg!(windows) || !names_a_lock(&format!("{error:#}")) {
                    return Err(error);
                }
                // Another cargo run would build everything again.
                if cargo || !free || runs == MANAGER_RUNS {
                    return Err(error.context(self.locked()));
                }
                say(report, "install", self.waiting());
            }
        }
        Ok(())
    }

    /// Windows locks a running executable, so a package manager cannot replace
    /// its folder. Renaming the file is allowed: move it out and leave an
    /// unlocked copy, so a failed update still leaves a working DeguEnv.
    fn unlock_exe(&self, report: &dyn Fn(Event)) -> Result<()> {
        if !cfg!(windows) {
            return Ok(());
        }
        let exe = &self.install.exe;
        // The copy is complete before the installed file moves at all.
        let staging = tempfile::Builder::new()
            .prefix(".deguenv-update-")
            .tempdir_in(self.install.aside_folder())?;
        let copy = staging.path().join(BINARY);
        self.patiently(report, exe, true, || fs::copy(exe, &copy))
            .map_err(|error| self.not_replaced(error))?;
        self.swap(&copy, &self.aside(), report)
    }

    /// Puts `fresh` in place of the executable and keeps the old file at
    /// `aside`. When it fails, the old file is back where it was.
    fn swap(&self, fresh: &Path, aside: &Path, report: &dyn Fn(Event)) -> Result<()> {
        let exe = &self.install.exe;
        if !cfg!(windows) {
            // Renaming over the old file never leaves a moment without DeguEnv.
            fs::copy(exe, aside)?;
            return fs::rename(fresh, exe).map_err(|error| self.not_replaced(error));
        }
        // Scanners open a new file at once. Waiting here instead of between
        // the two renames keeps DeguEnv in place meanwhile.
        let _ = self.patiently(report, fresh, true, || open_alone(fresh));
        self.cancelled()?;
        self.patiently(report, exe, true, || fs::rename(exe, aside))
            .map_err(|error| self.not_replaced(error))?;
        if let Err(error) = self.patiently(report, exe, true, || fs::rename(fresh, exe)) {
            self.put_back(aside, report)?;
            return Err(self.not_replaced(error));
        }
        Ok(())
    }

    /// Restores the executable that waits at `aside`.
    fn put_back(&self, aside: &Path, report: &dyn Fn(Event)) -> Result<()> {
        let exe = &self.install.exe;
        if let Some(folder) = exe.parent() {
            let _ = fs::create_dir_all(folder);
        }
        self.patiently(report, exe, false, || {
            fs::rename(aside, exe).or_else(|error| {
                // Windows cannot replace a file that still runs, only move it.
                if cfg!(windows) && exe.exists() {
                    fs::rename(exe, self.aside())?;
                }
                // A file that cannot be moved can often still be read.
                fs::copy(aside, exe).map(|_| ()).map_err(|_| error)
            })
        })
        .with_context(|| match self.language {
            Language::Vi => format!(
                "Không khôi phục được DeguEnv. Bản cũ vẫn còn ở {}. Hãy chép file đó về {}",
                aside.display(),
                exe.display()
            ),
            Language::En => format!(
                "Could not restore DeguEnv. The old version is still at {}. Copy it back to {}",
                aside.display(),
                exe.display()
            ),
        })
    }

    /// Repeats `attempt` while another program holds `file`, for up to
    /// [`LOCK_WAIT`].
    fn patiently<T>(
        &self,
        report: &dyn Fn(Event),
        file: &Path,
        cancellable: bool,
        mut attempt: impl FnMut() -> io::Result<T>,
    ) -> io::Result<T> {
        let start = Instant::now();
        let mut told = false;
        loop {
            match attempt() {
                Err(error)
                    if locked_by_another(&error)
                        && start.elapsed() < LOCK_WAIT
                        && !(cancellable && self.cancel.load(Ordering::Relaxed)) =>
                {
                    if !told && start.elapsed() >= Duration::from_secs(1) {
                        told = true;
                        say(
                            report,
                            "prepare",
                            &format!("{}: {}", self.waiting(), file.display()),
                        );
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                result => return result,
            }
        }
    }

    fn waiting(&self) -> &'static str {
        self.language.text(
            "File đang bị chương trình khác giữ, DeguEnv đang chờ",
            "Another program is using the file, waiting for it",
        )
    }

    fn locked(&self) -> String {
        let exe = self.install.exe.display();
        match self.language {
            Language::Vi => format!(
                "Chưa cập nhật được vì chương trình khác đang giữ file {exe}. Bản đang cài được giữ nguyên. Hãy đóng chương trình đang mở file này hoặc chờ phần mềm diệt virus quét xong, rồi cập nhật lại"
            ),
            Language::En => format!(
                "Not updated, because another program is using {exe}. The installed version was kept. Close the program that has this file open, or wait for the antivirus scan to finish, then update again"
            ),
        }
    }

    fn not_replaced(&self, error: io::Error) -> anyhow::Error {
        if let Err(cancelled) = self.cancelled() {
            return cancelled;
        }
        let message = if locked_by_another(&error) {
            self.locked()
        } else {
            format!(
                "{} {}",
                self.text("Không thay được file", "Could not replace"),
                self.install.exe.display()
            )
        };
        anyhow::Error::new(error).context(message)
    }

    fn aside(&self) -> PathBuf {
        self.install.aside_folder().join(format!(
            "{ASIDE_PREFIX}{}-{}.exe",
            std::process::id(),
            chrono::Utc::now().timestamp_millis()
        ))
    }

    fn reported(&self, exe: &Path) -> Result<String> {
        let start = Instant::now();
        let output = loop {
            match process::run_with_env(
                &cmd(&[&exe.to_string_lossy(), "--version"]),
                Duration::from_secs(30),
                &AtomicBool::new(false),
                None,
                // pnpm's launcher sets this for the running version. The new
                // launcher would find the old executable through it.
                &[("NODE_PATH", "")],
                |_, _| {},
            ) {
                // A scanner can also keep a new file from starting.
                Err(error)
                    if start.elapsed() < LOCK_WAIT
                        && error
                            .chain()
                            .filter_map(|cause| cause.downcast_ref::<io::Error>())
                            .any(locked_by_another) =>
                {
                    thread::sleep(Duration::from_millis(200));
                }
                result => break result?,
            }
        };
        let text = output.checked()?;
        text.trim()
            .strip_prefix("deguenv ")
            .map(str::to_owned)
            .with_context(|| {
                format!(
                    "{}: {}",
                    self.text("Không đọc được phiên bản", "Could not read the version"),
                    redact(text.trim())
                )
            })
    }

    fn replace_binary(&self, version: &str, report: &dyn Fn(Event)) -> Result<()> {
        let exe = &self.install.exe;
        let asset = asset_name(version).context("Không có bản dựng sẵn")?;
        let base = format!("{}/download/v{version}", releases_base());
        // Same folder, so the final rename stays on one disk.
        let staging = tempfile::Builder::new()
            .prefix(".deguenv-update-")
            .tempdir_in(self.install.folder())?;

        say(report, "download", &asset);
        let sums = self
            .agent(&base, Duration::from_secs(30), 5)
            .get(format!("{base}/SHA256SUMS"))
            .call()?
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_string()?;
        let expected = checksum(&sums, &asset).with_context(|| {
            format!(
                "{} {asset}",
                self.text("SHA256SUMS không có", "SHA256SUMS does not list")
            )
        })?;
        let archive = staging.path().join("archive");
        let actual = self.download(&base, &asset, &archive, report)?;
        ensure!(
            actual == expected,
            "{}",
            self.text(
                "SHA-256 của gói tải về không khớp. DeguEnv giữ nguyên bản đang cài.",
                "The download's SHA-256 does not match. DeguEnv kept the installed version.",
            )
        );
        say(
            report,
            "verify-hash",
            &format!("SHA-256 {} ✓", self.text("khớp", "matches")),
        );
        self.cancelled()?;

        say(report, "extract", BINARY);
        let fresh = staging.path().join(BINARY);
        extract(&archive, &fresh)?;
        fs::set_permissions(&fresh, fs::metadata(exe)?.permissions())?;
        let found = self.reported(&fresh)?;
        ensure!(
            found == version,
            "{} {found}, {} {version}",
            self.text("Gói tải về chứa phiên bản", "The download contains version"),
            self.text("cần", "expected")
        );
        self.cancelled()?;

        say(report, "activate", &exe.display().to_string());
        let aside = if cfg!(windows) {
            self.aside()
        } else {
            staging.path().join("previous")
        };
        self.swap(&fresh, &aside, report)?;
        if let Err(error) = self.reported(exe).and_then(|found| {
            ensure!(found == version, "{found} ≠ {version}");
            Ok(())
        }) {
            self.put_back(&aside, report)?;
            return Err(error).context(
                self.text(
                    "Bản mới không chạy được; đã khôi phục bản cũ",
                    "The new version did not run; the old one was restored",
                )
                .to_owned(),
            );
        }
        // On Windows the old file is this process; the next start removes it.
        let _ = fs::remove_file(&aside);
        say(report, "verify", &format!("deguenv {version} ✓"));
        Ok(())
    }

    /// Saves the archive and returns its SHA-256.
    fn download(
        &self,
        base: &str,
        asset: &str,
        path: &Path,
        report: &dyn Fn(Event),
    ) -> Result<String> {
        let timeout = Duration::from_secs(self.config.timeout_seconds.max(60));
        let mut response = self
            .agent(base, timeout, 5)
            .get(format!("{base}/{asset}"))
            .call()?;
        let total = response
            .headers()
            .get("Content-Length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        let mut reader = response.body_mut().as_reader();
        let mut file = File::create(path)?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        let mut size = 0_u64;
        let mut tick = Instant::now();
        loop {
            self.cancelled()?;
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            size += read as u64;
            ensure!(size <= DOWNLOAD_LIMIT, "{asset} > 128 MiB");
            file.write_all(&buffer[..read])?;
            digest.update(&buffer[..read]);
            if tick.elapsed() >= Duration::from_millis(200) || total == Some(size) {
                tick = Instant::now();
                let mib = |bytes: u64| bytes as f64 / 1_048_576.0;
                report(Event {
                    step: "download",
                    text: total.map_or_else(
                        || format!("{:.1} MiB", mib(size)),
                        |total| format!("{:.1} / {:.1} MiB", mib(size), mib(total)),
                    ),
                    percent: total
                        .filter(|total| *total > 0)
                        .map(|total| (100 * size / total).min(100) as u16),
                });
            }
        }
        file.sync_all()?;
        Ok(format!("{:x}", digest.finalize()))
    }
}

fn say(report: &dyn Fn(Event), step: &'static str, text: &str) {
    report(Event {
        step,
        text: text.into(),
        percent: None,
    });
}

/// Only plain semantic versions reach a command line or a URL.
fn valid_version(text: Option<&str>) -> Result<String> {
    text.and_then(|text| semver::Version::parse(text).ok())
        .map(|version| version.to_string())
        .context("Nguồn phát hành không trả về phiên bản hợp lệ")
}

fn checksum(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.split_once(char::is_whitespace)?;
        (name.trim_start().trim_start_matches('*') == asset
            && hash.len() == 64
            && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_lowercase())
    })
}

/// Copies only the DeguEnv binary out of the archive; other entries and their
/// paths are never written.
fn extract(archive: &Path, target: &Path) -> Result<()> {
    let is_binary = |path: &Path| path.strip_prefix(".").unwrap_or(path) == Path::new(BINARY);
    let write = |reader: &mut dyn Read| -> Result<()> {
        let mut output = File::create(target)?;
        let size = io::copy(&mut reader.take(BINARY_LIMIT + 1), &mut output)?;
        ensure!(
            size > 0 && size <= BINARY_LIMIT,
            "{BINARY}: {size} byte ngoài giới hạn"
        );
        output.sync_all()?;
        Ok(())
    };
    let file = File::open(archive)?;
    #[cfg(windows)]
    {
        let mut zip = zip::ZipArchive::new(file)?;
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index)?;
            if entry.is_file() && is_binary(Path::new(entry.name())) {
                return write(&mut entry);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
        for entry in tar.entries()? {
            let mut entry = entry?;
            if entry.header().entry_type().is_file() && is_binary(&entry.path()?) {
                return write(&mut entry);
            }
        }
    }
    bail!("Gói phát hành không có {BINARY}")
}

/// Whether Windows refused because another program has the file open:
/// "access denied" (5), "sharing violation" (32) or "lock violation" (33).
fn locked_by_another(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

/// The same refusals in the output of a package manager.
fn names_a_lock(output: &str) -> bool {
    [
        "EBUSY",
        "EPERM",
        "ENOTEMPTY",
        "os error 5)",
        "os error 32)",
        "used by another process",
    ]
    .iter()
    .any(|sign| output.contains(sign))
}

/// Succeeds once no other program has the file open. A folder can only be
/// renamed then, which is how npm replaces a package.
fn open_alone(path: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    options.open(path).map(drop)
}

/// `--self-update` without `--yes`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub current: &'static str,
    pub latest: String,
    pub update_available: bool,
    pub channel: &'static str,
    pub executable: PathBuf,
    /// DeguEnv can run the update itself.
    pub automatic: bool,
    pub blocker: Option<String>,
    pub steps: Vec<String>,
    pub release_notes: String,
}

impl Plan {
    pub fn new(install: &Install, latest: String, language: Language) -> Self {
        let update_available = newer(&latest);
        let blocker = update_available
            .then(|| install.blocker(language))
            .flatten();
        Self {
            current: CURRENT,
            update_available,
            channel: install.channel.id(),
            executable: install.exe.clone(),
            automatic: update_available && blocker.is_none(),
            blocker,
            steps: if update_available {
                install.steps(&latest, language)
            } else {
                Vec::new()
            },
            release_notes: release_url(&latest),
            latest,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_paths_map_to_the_manager_that_installed_them() {
        let unix = |path: &str| package_channel(path, false);
        let npm = |prefix: &str| {
            Some(Channel::Npm {
                prefix: prefix.into(),
            })
        };
        let bin = "@cmm_cmm/deguenv-linux-x64/bin/deguenv";
        assert_eq!(
            unix(&format!(
                "/home/min/.nvm/versions/node/v24.1.0/lib/node_modules/deguenv/node_modules/{bin}"
            )),
            npm("/home/min/.nvm/versions/node/v24.1.0")
        );
        assert_eq!(
            package_channel(
                "C:/Users/Min Pham/AppData/Roaming/npm/node_modules/deguenv/node_modules/@cmm_cmm/deguenv-win32-x64/bin/deguenv.exe",
                true
            ),
            npm(r"C:\Users\Min Pham\AppData\Roaming\npm")
        );
        for (path, channel) in [
            (
                "/home/min/.local/share/pnpm/global/5/.pnpm/@cmm_cmm+deguenv-linux-x64@0.3.0/node_modules/",
                Channel::Pnpm,
            ),
            (
                "/home/min/.local/share/pnpm/store/v11/links/@cmm_cmm/deguenv-linux-x64/0.3.0/abc/node_modules/",
                Channel::Pnpm,
            ),
            ("/home/min/.bun/install/global/node_modules/", Channel::Bun),
            ("/home/min/.config/yarn/global/node_modules/", Channel::Yarn),
            (
                "C:/Users/min/AppData/Local/Yarn/Data/global/node_modules/",
                Channel::Yarn,
            ),
            (
                "/home/min/.npm/_npx/1a2b/node_modules/",
                Channel::Manual(Manual::Ephemeral("npx deguenv@latest")),
            ),
            (
                "/tmp/bunx-1000-deguenv@latest/node_modules/",
                Channel::Manual(Manual::Ephemeral("bunx deguenv@latest")),
            ),
            (
                "/home/min/.cache/pnpm/dlx/1/2/node_modules/.pnpm/x/node_modules/",
                Channel::Manual(Manual::Ephemeral("pnpm dlx deguenv@latest")),
            ),
            (
                "/home/min/.volta/tools/image/packages/deguenv/lib/node_modules/deguenv/node_modules/",
                Channel::Manual(Manual::Volta),
            ),
            (
                "/home/min/.local/share/mise/installs/npm-deguenv/0.3.0/lib/node_modules/deguenv/node_modules/",
                Channel::Manual(Manual::Mise),
            ),
            (
                "/work/app/node_modules/",
                Channel::Manual(Manual::Project("npm install")),
            ),
            (
                "/work/app/node_modules/.pnpm/x/node_modules/",
                Channel::Manual(Manual::Project("pnpm add")),
            ),
        ] {
            assert_eq!(unix(&format!("{path}{bin}")), Some(channel), "{path}");
        }
        assert_eq!(unix("/usr/local/bin/deguenv"), None);
        assert_eq!(unix("/work/node_modules/other/bin/deguenv"), None);
    }

    #[test]
    fn versions_and_checksums_reject_unexpected_text() {
        assert!(newer("999.0.0") && !newer(CURRENT) && !newer("0.0.1"));
        assert!(!newer("999.0.0; rm -rf"));
        assert_eq!(valid_version(Some("1.2.3")).unwrap(), "1.2.3");
        for bad in [None, Some(""), Some("latest"), Some("1.2.3 --force")] {
            assert!(valid_version(bad).is_err());
        }
        let hash = "a".repeat(64);
        let sums = format!(
            "{}  other.zip\n{hash} *deguenv.zip\nshort  bad.zip\n",
            "b".repeat(64)
        );
        assert_eq!(checksum(&sums, "deguenv.zip"), Some(hash));
        assert_eq!(checksum(&sums, "bad.zip"), None);
        assert_eq!(checksum(&sums, "zip"), None);
    }

    #[test]
    fn a_locked_copy_waits_outside_the_package_folder() {
        let install = |exe: &str| Install {
            exe: exe.into(),
            channel: Channel::Bun,
        };
        assert_eq!(
            install("/opt/npm/lib/node_modules/deguenv/node_modules/@cmm_cmm/x/bin/deguenv")
                .aside_folder(),
            Path::new("/opt/npm/lib")
        );
        assert_eq!(
            install("/opt/tools/deguenv").aside_folder(),
            Path::new("/opt/tools")
        );
    }

    fn text_file(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    /// Runs `check` with an updater whose DeguEnv is a file in `folder`.
    fn updating(folder: &Path, check: impl FnOnce(&Updater, &Path)) {
        updating_as(Channel::Release, folder, check);
    }

    fn updating_as(channel: Channel, folder: &Path, check: impl FnOnce(&Updater, &Path)) {
        fs::create_dir_all(folder).unwrap();
        let install = Install {
            exe: folder.join(BINARY),
            channel,
        };
        let updater = Updater {
            install: &install,
            config: &Config::default(),
            store: &Store {
                data: folder.into(),
                logs: folder.into(),
                shared: folder.into(),
            },
            language: Language::En,
            cancel: &AtomicBool::new(false),
            demo: false,
        };
        check(&updater, &install.exe);
    }

    #[test]
    fn a_swap_that_fails_halfway_puts_the_old_file_back() {
        let folder = tempfile::tempdir().unwrap();
        updating(folder.path(), |updater, exe| {
            fs::write(exe, "old").unwrap();
            let missing = folder.path().join("missing");
            let aside = updater.aside();
            assert!(updater.swap(&missing, &aside, &|_| {}).is_err());
            assert_eq!(text_file(exe), "old");
        });
    }

    #[test]
    fn a_missing_or_broken_executable_is_restored() {
        let folder = tempfile::tempdir().unwrap();
        updating(folder.path(), |updater, exe| {
            let aside = folder.path().join("aside");
            for broken in [false, true] {
                fs::write(&aside, "old").unwrap();
                let _ = fs::remove_file(exe);
                if broken {
                    fs::write(exe, "broken").unwrap();
                }
                updater.put_back(&aside, &|_| {}).unwrap();
                assert_eq!(text_file(exe), "old");
            }
        });
    }

    #[test]
    fn a_package_that_lost_its_files_is_restored() {
        let folder = tempfile::tempdir().unwrap();
        let package = folder
            .path()
            .join("node_modules/@cmm_cmm/deguenv-linux-x64");
        updating_as(Channel::Bun, &package.join("bin"), |updater, exe| {
            assert_eq!(
                updater.install.platform_package().as_deref(),
                Some("@cmm_cmm/deguenv-linux-x64")
            );
            fs::write(exe, "old").unwrap();
            fs::write(package.join(MANIFEST), "{}").unwrap();
            let saved = updater.save(&|_| {}).unwrap();
            fs::remove_dir_all(&package).unwrap();
            updater.restore(saved.path(), &|_| {}).unwrap();
            assert_eq!(text_file(exe), "old");
            assert_eq!(text_file(&package.join(MANIFEST)), "{}");
        });
    }

    /// A new version that hangs still runs when the old one has to return.
    #[cfg(windows)]
    #[test]
    fn a_running_executable_makes_way_for_the_old_one() {
        let folder = tempfile::tempdir().unwrap();
        updating(folder.path(), |updater, exe| {
            let cmd = PathBuf::from(env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
            fs::copy(cmd, exe).unwrap();
            let mut running = std::process::Command::new(exe)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let aside = folder.path().join("aside");
            fs::write(&aside, "old").unwrap();
            let restored = updater.put_back(&aside, &|_| {});
            running.kill().unwrap();
            running.wait().unwrap();
            restored.unwrap();
            assert_eq!(text_file(exe), "old");
        });
    }

    #[test]
    fn package_manager_errors_about_locks_are_recognized() {
        for output in [
            "Exit Some(-4082): npm error code EBUSY",
            "EPERM: operation not permitted, rename",
            "failed to move: Access is denied. (os error 5)",
        ] {
            assert!(names_a_lock(output), "{output}");
        }
        for output in ["npm error code E404", "(os error 53)", "ETIMEDOUT"] {
            assert!(!names_a_lock(output), "{output}");
        }
    }
}
