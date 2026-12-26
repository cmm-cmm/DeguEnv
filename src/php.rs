mod archive;
mod config;

use crate::{
    model::{Config, Php, Probe, Status, Tool, cmd, compare},
    process,
    state::{Outcome, Store, Transaction, write_json},
};
use anyhow::{Context, Result, bail, ensure};
use config::Ca;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    collections::BTreeSet,
    fs::{self, File, Metadata},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
    },
    time::Duration,
};

const ROOT: &str = "https://downloads.php.net/~windows/releases/";
pub const METADATA: &str = "https://downloads.php.net/~windows/releases/releases.json";
const RECEIPT: &str = ".deguenv-php.json";
const LEGACY_RECEIPTS: [&str; 2] = [".update-manager-php.json", ".updatehub-php.json"];
/// Lists the files of the official package, so the next update can tell them
/// from the ones the user added.
const STOCK: &str = ".deguenv-php-files.json";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Build {
    pub version: String,
    pub api: String,
    pub zend_api: String,
    pub extension_build: String,
    pub zend_build: String,
    pub architecture: String,
    pub thread_safety: String,
    pub compiler: String,
    pub debug: String,
}

impl Build {
    fn branch(&self) -> &str {
        self.version
            .rsplit_once('.')
            .map_or("", |(branch, _)| branch)
    }

    fn compatible(&self, other: &Self) -> bool {
        self.branch() == other.branch()
            && self.api == other.api
            && self.zend_api == other.zend_api
            && self.extension_build == other.extension_build
            && self.zend_build == other.zend_build
            && self.architecture == other.architecture
            && self.thread_safety == other.thread_safety
            && self.compiler == other.compiler
            && self.debug == other.debug
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    pub package_version: String,
    pub url: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Runtime {
    pub directory: PathBuf,
    pub ini: PathBuf,
    pub build: Build,
    pub modules: Vec<String>,
    pub zend_modules: Vec<String>,
    pub release: Option<Release>,
    pub revision_update: bool,
    /// What an update adds to a runtime that is incomplete today.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repair: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    package_version: String,
    sha256: String,
    executable_hash: String,
    /// SHA-256 of the CA bundle DeguEnv downloaded, to keep it fresh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ca: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PhpInfo {
    version: String,
    binary: PathBuf,
    ini: Option<PathBuf>,
    scanned: Option<String>,
    extdir: PathBuf,
    modules: Vec<String>,
    zend: Vec<String>,
    /// Values from php.ini itself; `None` when the line is not there.
    cainfo: Option<String>,
    cafile: Option<String>,
    extdir_set: bool,
    /// Extensions php.ini turns on that PHP could not load.
    #[serde(skip)]
    broken: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkpoint {
    pub directory: PathBuf,
    pub ini: PathBuf,
    original: Vec<Entry>,
    replacement: Vec<Entry>,
}

struct Paths {
    directory: PathBuf,
    ini: PathBuf,
}

impl Paths {
    fn exe(&self) -> PathBuf {
        self.directory.join("php.exe")
    }

    fn ini(&self) -> PathBuf {
        self.directory.join(&self.ini)
    }
}

pub fn discover(
    tool: &mut Tool,
    profile: &Php,
    config: &Config,
    history: &[Transaction],
    cancel: &AtomicBool,
    metadata: impl FnOnce() -> Result<Value>,
) -> Result<()> {
    let path = &profile.executable;
    let build = build_at(path, cancel)?;
    tool.current.clone_from(&build.version);
    let paths = paths(profile, config.scan_timeout_seconds, cancel)?;
    let probe = probe(&paths, true, cancel)?;
    let needs = needs(&paths, &probe, profile, history);
    tool.resource = format!("php:{}", path_key(&paths.exe()));
    tool.verify = Some(Probe::Command(cmd(&[
        &paths.exe().to_string_lossy(),
        "-n",
        "--version",
    ])));
    tool.php = Some(Runtime {
        directory: paths.directory.clone(),
        ini: paths.ini(),
        build: build.clone(),
        modules: probe.modules,
        zend_modules: probe.zend,
        release: None,
        revision_update: false,
        repair: needs.repair.clone(),
    });
    let release = release_from(&metadata()?, &build)?;
    let mut executable = File::open(paths.exe())?;
    let hash = file_hash(&mut executable, cancel)?;
    let receipt = receipt(&paths.directory, &hash, &build.version);
    let revision_update = release.version == build.version
        && (needs.package
            || receipt.is_none_or(|receipt| {
                let installed =
                    package_version(&receipt.package_version).map_or(0, |(_, revision)| revision);
                let available =
                    package_version(&release.package_version).map_or(0, |(_, revision)| revision);
                installed < available
                    || installed == available
                        && !receipt.sha256.eq_ignore_ascii_case(&release.sha256)
            }));
    let policy = config.policy(&tool.id);
    tool.priority = policy.priority;
    tool.latest.clone_from(&release.version);
    let info = tool.php.as_mut().unwrap();
    info.revision_update = revision_update;
    info.release = Some(release.clone());
    let available =
        compare(&release.version, &build.version) == Some(Ordering::Greater) || revision_update;
    let repair = !available && !needs.repair.is_empty();
    tool.status = if !available && !repair {
        Status::Current
    } else if available && !policy_allows(&policy, &release) {
        Status::Held
    } else {
        Status::Outdated
    };
    tool.detail = if tool.status == Status::Held {
        format!("Chính sách PHP đang giữ gói {}.", release.package_version)
    } else {
        format!(
            "Nhánh {} · gói {}{}",
            build.branch(),
            release.package_version,
            if revision_update && needs.repair.is_empty() {
                " · cần xác minh revision"
            } else {
                ""
            }
        )
    };
    if !needs.repair.is_empty() {
        tool.detail += &format!(" · sẽ bổ sung: {}", needs.repair.join(", "));
    }
    if !needs.notes.is_empty() {
        tool.detail += &format!(" · {}", needs.notes.join(", "));
    }
    tool.selected = tool.status == Status::Outdated;
    if tool.selected {
        let (version, package) = if repair {
            (&build.version, &build.version)
        } else {
            (&release.version, &release.package_version)
        };
        tool.target = Some(version.clone());
        tool.update = Some(cmd(&[
            "deguenv:php",
            &paths.exe().to_string_lossy(),
            package,
        ]));
    }
    Ok(())
}

/// What is missing around a runtime, in words for the plan.
#[derive(Default)]
struct Needs {
    repair: Vec<String>,
    /// Problems an update cannot solve.
    notes: Vec<String>,
    /// A DLL has to come out of the official package.
    package: bool,
}

fn needs(paths: &Paths, probe: &PhpInfo, profile: &Php, history: &[Transaction]) -> Needs {
    let mut needs = Needs::default();
    let lost = config::lost(&paths.directory, history);
    let returns = |path: &Path| {
        lost.iter()
            .any(|file| path_key(file.path()) == path_key(path))
    };
    if !paths.ini().exists() {
        needs.repair.push(if returns(&paths.ini) {
            "php.ini từ bản sao lưu".into()
        } else {
            "php.ini với các extension thường dùng".into()
        });
    } else if !probe.extdir_set && !default_ext(paths, probe) {
        needs.repair.push("extension_dir".into());
    }
    let missing = missing_extensions(probe, &[], profile);
    for name in probe.broken.iter().chain(&missing) {
        let dll = config::dll(&paths.directory, name);
        let name = config::extension_name(name);
        let relative = Path::new("ext").join(format!("php_{name}.dll"));
        if returns(&relative) || dll.is_file() && !probe.broken.contains(&name) {
            needs.repair.push(format!("extension {name}"));
        } else if config::official(&name) && !dll.is_file() {
            needs.repair.push(format!("extension {name}"));
            needs.package = true;
        } else {
            needs.notes.push(format!("không nạp được extension {name}"));
        }
    }
    match config::ca(probe, &paths.directory) {
        Ca::Unset => needs.repair.push("CA cho cURL".into()),
        Ca::Missing(path) => needs.repair.push(format!("CA {}", path.display())),
        Ca::Elsewhere(path) => needs.notes.push(format!(
            "php.ini trỏ tới CA không tồn tại: {}",
            path.display()
        )),
        Ca::Ready if !paths.ini().exists() => needs.repair.push("CA cho cURL".into()),
        Ca::Ready => {}
    }
    if config::any_owned(&lost) {
        needs
            .repair
            .push("các file riêng bị bỏ lại ở lần cập nhật trước".into());
    }
    needs.repair.dedup();
    needs
}

fn receipt(directory: &Path, executable_hash: &str, version: &str) -> Option<Receipt> {
    [RECEIPT]
        .into_iter()
        .chain(LEGACY_RECEIPTS)
        .find_map(|name| {
            let file = File::open(directory.join(name)).ok()?;
            serde_json::from_reader::<_, Receipt>(file.take(16_384))
                .ok()
                .filter(|receipt| {
                    receipt
                        .executable_hash
                        .eq_ignore_ascii_case(executable_hash)
                        && package_version(&receipt.package_version)
                            .is_some_and(|(found, _)| found == version)
                })
        })
}

fn policy_allows(policy: &crate::model::Policy, release: &Release) -> bool {
    !policy
        .ignored_versions
        .iter()
        .any(|version| version == &release.version || version == &release.package_version)
        && policy.range.as_ref().is_none_or(|range| {
            node_semver::Range::parse(range)
                .ok()
                .zip(node_semver::Version::parse(&release.version).ok())
                .is_some_and(|(range, version)| range.satisfies(&version))
        })
}

fn package_version(package: &str) -> Option<(&str, u32)> {
    let (version, revision) = match package.split_once('-') {
        Some((version, revision))
            if !revision.is_empty() && revision.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            (version, revision.parse().ok()?)
        }
        None => (package, 0),
        _ => return None,
    };
    let parsed = semver::Version::parse(version).ok()?;
    (parsed.pre.is_empty() && parsed.build.is_empty()).then_some((version, revision))
}

fn release_from(metadata: &Value, build: &Build) -> Result<Release> {
    let branch = build.branch();
    let compiler = build
        .extension_build
        .rsplit_once(',')
        .context("Thiếu toolchain trong PHP ABI")?
        .1
        .to_ascii_lowercase();
    let flavor = match build.thread_safety.as_str() {
        "enabled" => "ts",
        "disabled" => "nts",
        _ => bail!("PHP chưa xác định được TS/NTS"),
    };
    let variant = format!(
        "{flavor}-{compiler}-{}",
        build.architecture.to_ascii_lowercase()
    );
    let row = &metadata[branch];
    let package = row["version"]
        .as_str()
        .context("Không có gói chính thức cùng nhánh PHP")?;
    let (version, _) = package_version(package).context("Phiên bản gói PHP không hợp lệ")?;
    ensure!(
        version
            .rsplit_once('.')
            .is_some_and(|(value, _)| value == branch),
        "Gói PHP khác nhánh"
    );
    let zip = &row[variant.as_str()]["zip"];
    let filename = zip["path"]
        .as_str()
        .with_context(|| format!("Không có gói cho cấu hình {variant}"))?;
    let sha256 = zip["sha256"]
        .as_str()
        .context("Thiếu SHA-256 của gói PHP")?;
    let release = Release {
        version: version.into(),
        package_version: package.into(),
        url: format!("{ROOT}{filename}"),
        sha256: sha256.to_ascii_lowercase(),
    };
    validate_release(&release)?;
    Ok(release)
}

fn validate_release(release: &Release) -> Result<()> {
    let filename = release
        .url
        .strip_prefix(ROOT)
        .context("Nguồn tải PHP không hợp lệ")?;
    ensure!(
        filename.ends_with(".zip")
            && filename.starts_with(&format!("php-{}-", release.package_version))
            && filename
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
            && package_version(&release.package_version)
                .is_some_and(|(version, _)| version == release.version)
            && release.sha256.len() == 64
            && release.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Metadata gói PHP không hợp lệ"
    );
    Ok(())
}

fn parse_build(info: &str) -> Result<Build> {
    let field = |name: &str| -> Result<String> {
        info.lines()
            .find_map(|line| {
                let (key, value) = line.split_once(" => ")?;
                (key == name && !value.trim().is_empty()).then(|| value.trim().to_owned())
            })
            .with_context(|| format!("Thiếu trường {name} trong PHP build"))
    };
    let build = Build {
        version: field("PHP Version")?,
        api: field("PHP API")?,
        zend_api: field("Zend Extension")?,
        extension_build: field("PHP Extension Build")?,
        zend_build: field("Zend Extension Build")?,
        architecture: field("Architecture")?,
        thread_safety: field("Thread Safety")?,
        compiler: field("Compiler")?,
        debug: field("Debug Build")?,
    };
    ensure!(
        package_version(&build.version) == Some((&*build.version, 0)),
        "PHP cần phiên bản ổn định dạng major.minor.patch"
    );
    Ok(build)
}

fn build_at(path: &Path, cancel: &AtomicBool) -> Result<Build> {
    let result = process::run(
        &cmd(&[&path.to_string_lossy(), "-n", "-i"]),
        Duration::from_secs(15),
        cancel,
        path.parent(),
        |_, _| {},
    )?;
    ensure!(
        result.code == Some(0) && result.stderr.trim().is_empty(),
        "Không đọc được PHP build: {}",
        process::redact(&result.stderr)
    );
    parse_build(&result.stdout)
}

fn probe(paths: &Paths, inherit_scan: bool, cancel: &AtomicBool) -> Result<PhpInfo> {
    const CODE: &str = r#"$c=function($k){$v=get_cfg_var($k);return is_string($v)?$v:null;};echo json_encode(["version"=>PHP_VERSION,"binary"=>PHP_BINARY,"ini"=>php_ini_loaded_file()?:null,"scanned"=>php_ini_scanned_files()?:null,"extdir"=>ini_get("extension_dir"),"modules"=>get_loaded_extensions(false),"zend"=>get_loaded_extensions(true),"cainfo"=>$c("curl.cainfo"),"cafile"=>$c("openssl.cafile"),"extdir_set"=>$c("extension_dir")!==null],JSON_THROW_ON_ERROR|JSON_INVALID_UTF8_SUBSTITUTE);"#;
    let exe = paths.exe();
    let exe_text = exe.to_string_lossy();
    let ini = paths.ini();
    let ini_text = ini.to_string_lossy();
    let has_ini = ini.exists();
    let no_scan = paths.directory.join(".deguenv-no-ini-scan");
    ensure!(
        !no_scan.exists(),
        "Đường dẫn dành cho INI cô lập đã tồn tại"
    );
    let no_scan = no_scan.to_string_lossy();
    // Xdebug prints to stderr when no debugger listens; that is not a fault.
    let mut variables = vec![("PHPRC", ""), ("XDEBUG_MODE", "off")];
    if !inherit_scan {
        variables.push(("PHP_INI_SCAN_DIR", no_scan.as_ref()));
    }
    let mut command = vec![&*exe_text];
    if has_ini {
        command.extend(["-c", &*ini_text]);
    } else {
        command.push("-n");
    }
    command.extend(["-d", "display_startup_errors=1", "-r", CODE]);
    let output = process::run_with_env(
        &cmd(&command),
        Duration::from_secs(15),
        cancel,
        Some(&paths.directory),
        &variables,
        |_, _| {},
    )?;
    let (json, broken) = startup(&output.stdout, &output.stderr)?;
    ensure!(
        output.code == Some(0),
        "PHP startup/extension lỗi: mã thoát {:?}",
        output.code
    );
    let mut info: PhpInfo = serde_json::from_str(&json)
        .context("PHP phát sinh cảnh báo hoặc probe INI không hợp lệ")?;
    info.broken = broken;
    ensure!(
        same_path(&info.binary, &exe)
            && (if has_ini {
                info.ini
                    .as_ref()
                    .is_some_and(|found| same_path(found, &ini))
            } else {
                info.ini.is_none()
            })
            && info.scanned.is_none(),
        "PHP không nạp đúng executable/INI hoặc có INI bổ sung"
    );
    if info.extdir_set {
        ensure!(
            default_ext(paths, &info),
            "extension_dir phải trỏ vào thư mục ext của runtime"
        );
    }
    Ok(info)
}

fn default_ext(paths: &Paths, info: &PhpInfo) -> bool {
    std::path::absolute(paths.directory.join(&info.extdir))
        .is_ok_and(|ext| safe_dir(&ext).is_ok() && same_path(&ext, &paths.directory.join("ext")))
}

/// Splits PHP's output into the probe's JSON and the extensions that failed to
/// load. Startup messages that leave PHP working are dropped; others are errors.
fn startup(stdout: &str, stderr: &str) -> Result<(String, BTreeSet<String>)> {
    static BROKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)(?:PHP )?Warning:\s+(?:PHP Startup: Unable to load dynamic library|Failed loading Zend extension) '([^']+)'.*? in Unknown on line \d+").unwrap()
    });
    static HARMLESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:PHP )?(?:Deprecated:\s+[^\n]*|Warning:\s+(?:PHP Startup: )?(?:Module "[^"\n]+" is|Cannot load [^\n]*) already loaded) in Unknown on line \d+"#).unwrap()
    });
    let (messages, json) = match stdout.rfind("{\"version\":") {
        Some(at) => stdout.split_at(at),
        None => (stdout, ""),
    };
    let mut broken = BTreeSet::new();
    for text in [stderr, messages] {
        for found in BROKEN.captures_iter(text) {
            broken.insert(config::extension_name(&found[1]));
        }
        let rest = BROKEN.replace_all(text, "");
        let rest = HARMLESS.replace_all(&rest, "");
        ensure!(
            rest.trim().is_empty(),
            "PHP startup/extension lỗi: {}",
            process::redact(rest.trim())
        );
    }
    Ok((json.trim().to_owned(), broken))
}

fn missing_extensions(probe: &PhpInfo, expected: &[String], profile: &Php) -> Vec<String> {
    let loaded: BTreeSet<_> = probe
        .modules
        .iter()
        .chain(&probe.zend)
        .map(|name| config::extension_name(name))
        .collect();
    expected
        .iter()
        .chain(&profile.required_extensions)
        .filter(|name| !loaded.contains(&config::extension_name(name)))
        .cloned()
        .collect()
}

fn verify_extensions(probe: &PhpInfo, expected: &[String], profile: &Php) -> Result<()> {
    let missing = missing_extensions(probe, expected, profile);
    ensure!(
        missing.is_empty(),
        "PHP thiếu extension bắt buộc: {}",
        missing.join(", ")
    );
    Ok(())
}

fn paths(profile: &Php, timeout: u64, cancel: &AtomicBool) -> Result<Paths> {
    let directory = profile_directory(profile)?;
    safe_dir(&directory)?;
    let executable = directory.join("php.exe");
    safe_file(&executable)?;
    ensure!(
        ![
            "frankenphp.exe",
            "herd.exe",
            "unins000.exe",
            "uninstall.exe",
            ".git",
            "composer.json",
            "Cargo.toml"
        ]
        .iter()
        .any(|file| directory.join(file).exists()),
        "PHP thuộc bộ cài hoặc trình quản lý khác"
    );
    let ini = if let Some(path) = &profile.ini {
        path.clone()
    } else {
        crate::discovery::php_ini(&executable, timeout, cancel)?
            .unwrap_or_else(|| directory.join("php.ini"))
    };
    if fs::symlink_metadata(&ini).is_ok() {
        safe_file(&ini).context("Cần php.ini thực bên trong thư mục PHP")?;
    }
    let ini = relative_inside(&directory, &ini)?;
    Ok(Paths { directory, ini })
}

fn profile_directory(profile: &Php) -> Result<PathBuf> {
    let exe = &profile.executable;
    ensure!(
        cfg!(windows)
            && profile.source == "portable"
            && exe.is_absolute()
            && exe
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("php.exe")),
        "Adapter dành cho PHP portable Windows đã ghim"
    );
    let directory = exe.parent().context("PHP không có thư mục runtime")?;
    ensure!(
        directory.parent().is_some() && !directory.to_string_lossy().starts_with(r"\\"),
        "PHP portable cần một thư mục riêng trên ổ đĩa cục bộ"
    );
    let protected = [
        "windows",
        "program files",
        "program files (x86)",
        "scoop",
        "chocolatey",
        ".frankenphp",
        "herd",
        "laragon",
        "xampp",
        "wamp64",
    ];
    ensure!(
        !directory.components().any(|part| protected.contains(
            &part
                .as_os_str()
                .to_string_lossy()
                .to_ascii_lowercase()
                .as_str()
        )),
        "PHP thuộc bộ cài hoặc trình quản lý khác"
    );
    safe_dir(directory.parent().unwrap())?;
    Ok(directory.to_owned())
}

pub fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_start_matches(r"\\?\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn same_path(left: &Path, right: &Path) -> bool {
    path_key(left) == path_key(right)
}

fn relative_inside(root: &Path, path: &Path) -> Result<PathBuf> {
    let prefix = format!("{}\\", path_key(root));
    ensure!(
        path_key(path).starts_with(&prefix),
        "File nằm ngoài thư mục PHP portable"
    );
    let tail = path
        .components()
        .skip(root.components().count())
        .collect::<PathBuf>();
    safe_relative(&tail.to_string_lossy())
}

fn safe_relative(value: &str) -> Result<PathBuf> {
    let mut path = PathBuf::new();
    for component in value.split(['/', '\\']) {
        let stem = component
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end_matches(' ')
            .to_ascii_lowercase();
        let reserved = ["con", "prn", "aux", "nul", "conin$", "conout$"].contains(&stem.as_str())
            || ["com", "lpt"].iter().any(|prefix| {
                stem.strip_prefix(prefix).is_some_and(|suffix| {
                    matches!(
                        suffix,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            });
        ensure!(
            !component.is_empty()
                && !component.ends_with(['.', ' '])
                && !reserved
                && !component
                    .chars()
                    .any(|ch| ch.is_control() || ":<>\"|?*".contains(ch)),
            "Đường dẫn PHP không an toàn: {value}"
        );
        path.push(component);
    }
    Ok(path)
}

fn reparse(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn safe_dir(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && !reparse(&metadata) && same_path(&path.canonicalize()?, path),
        "Thư mục PHP là link hoặc junction: {}",
        path.display()
    );
    Ok(())
}

fn safe_file(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && !reparse(&metadata) && same_path(&path.canonicalize()?, path),
        "File PHP là link hoặc nằm qua junction: {}",
        path.display()
    );
    Ok(())
}

pub fn validate_profile_options(profile: &Php) -> Result<()> {
    for extension in &profile.required_extensions {
        ensure!(
            !extension.trim().is_empty() && !extension.chars().any(char::is_control),
            "requiredExtensions cần tên extension hợp lệ"
        );
    }
    for file in &profile.extra_files {
        safe_relative(file.to_str().context("extraFiles cần đường dẫn Unicode")?)?;
    }
    Ok(())
}

fn cancel_check(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(AtomicOrdering::Relaxed), "Đã hủy");
    Ok(())
}

fn file_hash(reader: &mut impl Read, cancel: &AtomicBool) -> Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        cancel_check(cancel)?;
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn manifest(root: &Path, cancel: &AtomicBool) -> Result<Vec<Entry>> {
    safe_dir(root)?;
    let mut pending = vec![root.to_owned()];
    let mut entries = Vec::new();
    let mut size = 0;
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            cancel_check(cancel)?;
            let path = entry?.path();
            let metadata = fs::symlink_metadata(&path)?;
            ensure!(
                !reparse(&metadata),
                "Runtime chứa link hoặc junction: {}",
                path.display()
            );
            let relative = relative_inside(root, &path)?;
            let sha256 = if metadata.is_dir() {
                pending.push(path);
                None
            } else {
                ensure!(metadata.is_file(), "Runtime chứa file đặc biệt");
                size += metadata.len();
                ensure!(
                    size <= 2 * 1024 * 1024 * 1024,
                    "Runtime PHP vượt giới hạn 2 GiB"
                );
                Some(file_hash(&mut File::open(&path)?, cancel)?)
            };
            entries.push(Entry {
                path: relative,
                sha256,
            });
            ensure!(entries.len() <= 20_000, "Runtime PHP có quá nhiều mục");
        }
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    ensure!(!entries.is_empty(), "Thư mục PHP rỗng");
    Ok(entries)
}

fn replacement_at(paths: &Paths, checkpoint: &Checkpoint, cancel: &AtomicBool) -> Result<bool> {
    safe_dir(&paths.directory)?;
    let path = paths.exe();
    safe_file(&path)?;
    let signature = file_hash(&mut File::open(path)?, cancel)?;
    Ok(checkpoint.replacement.iter().any(|file| {
        file.path == Path::new("php.exe") && file.sha256.as_deref() == Some(&signature)
    }))
}

/// Points every path into `original` at `target` instead.
fn translate_ini(text: &[u8], original: &Path, target: &Path) -> Result<Vec<u8>> {
    let original = original
        .to_str()
        .context("Đường dẫn PHP không phải Unicode")?;
    let variants = [
        original.replace('\\', "\\\\"),
        original.replace('\\', "/"),
        original.into(),
    ];
    let escaped = variants
        .iter()
        .map(|path| regex::escape(path))
        .collect::<Vec<_>>()
        .join("|");
    let expression = regex::bytes::Regex::new(&format!(r#"(?i)(?:{escaped})([\\/"';\s]|$)"#))?;
    let target = ini_path(target)?;
    Ok(expression
        .replace_all(text, |matched: &regex::bytes::Captures<'_>| {
            [target.as_bytes(), &matched[1]].concat()
        })
        .into_owned())
}

fn ini_path(path: &Path) -> Result<String> {
    let text = path.to_str().context("Đường dẫn INI không phải Unicode")?;
    ensure!(
        !text.contains(['"', '\n', '\r']),
        "Đường dẫn PHP không ghi được vào INI"
    );
    Ok(text.replace('\\', "/"))
}

/// Copies the files the profile names, even ones the old package shipped.
fn copy_extra_files(profile: &Php, original: &Paths, stage: &Paths) -> Result<()> {
    for file in &profile.extra_files {
        let relative = safe_relative(&file.to_string_lossy())?;
        let source = original.directory.join(&relative);
        let target = stage.directory.join(&relative);
        ensure!(
            !target.exists() && relative != stage.ini && relative != Path::new(RECEIPT),
            "extraFiles trùng file của runtime: {}",
            file.display()
        );
        safe_file(&source)?;
        fs::create_dir_all(
            target
                .parent()
                .context("extraFiles không có thư mục đích")?,
        )?;
        fs::copy(source, target)?;
    }
    Ok(())
}

fn sidecar(directory: &Path, tag: &str, id: &str) -> Result<PathBuf> {
    ensure!(
        id.len() <= 128
            && !id.is_empty()
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
        "ID transaction PHP không hợp lệ"
    );
    Ok(directory
        .parent()
        .context("Runtime PHP không có thư mục cha")?
        .join(format!(".deguenv-php-{tag}-{id}")))
}

/// Best effort: a staging folder holds nothing but copies.
fn remove_stage(directory: &Path, id: &str) {
    if let Ok(stage) = sidecar(directory, "stage", id)
        && safe_dir(&stage).is_ok()
    {
        let _ = fs::remove_dir_all(stage);
    }
}

/// How the runtime loaded before anything was touched.
struct Previous {
    loaded: Vec<String>,
    broken: BTreeSet<String>,
}

impl Previous {
    fn check(&self, probe: &PhpInfo) -> Result<()> {
        let new: Vec<_> = probe.broken.difference(&self.broken).cloned().collect();
        ensure!(
            new.is_empty(),
            "PHP không nạp được extension: {}",
            new.join(", ")
        );
        Ok(())
    }
}

fn step(
    store: &Store,
    entry: &mut Transaction,
    name: &str,
    detail: &str,
    report: &impl Fn(&str, &str),
) -> Result<()> {
    entry.step = name.into();
    store.transaction(entry)?;
    report(name, detail);
    Ok(())
}

pub struct Update<'a> {
    pub store: &'a Store,
    pub config: &'a Config,
    pub cancel: &'a AtomicBool,
}

impl Update<'_> {
    pub fn run(
        &self,
        tool: &Tool,
        entry: &mut Transaction,
        backup_id: Option<&str>,
        report: impl Fn(&str, &str),
    ) -> Result<Outcome> {
        let result = self.replace(tool, entry, backup_id, &report);
        if result.is_err()
            && let Some(checkpoint) = &entry.php
        {
            remove_stage(&checkpoint.directory, &entry.id);
        }
        result
    }

    fn replace(
        &self,
        tool: &Tool,
        entry: &mut Transaction,
        backup_id: Option<&str>,
        report: &impl Fn(&str, &str),
    ) -> Result<Outcome> {
        let profile = self
            .config
            .php
            .as_ref()
            .filter(|php| php.enabled)
            .context("Chưa ghim profile PHP")?;
        let original = paths(profile, self.config.scan_timeout_seconds, self.cancel)?;
        ensure!(
            tool.path
                .as_ref()
                .is_some_and(|path| same_path(path, &original.exe())),
            "Profile PHP đã thay đổi; quét lại"
        );
        let before = probe(&original, true, self.cancel)?;
        ensure!(
            before.version == entry.before,
            "Phiên bản PHP đã thay đổi; quét lại"
        );
        let build = build_at(&original.exe(), self.cancel)?;
        let previous = Previous {
            loaded: before.modules.into_iter().chain(before.zend).collect(),
            broken: before.broken,
        };
        let files = manifest(&original.directory, self.cancel)?;
        entry.php = Some(Checkpoint {
            directory: original.directory.clone(),
            ini: original.ini.clone(),
            original: files,
            replacement: Vec::new(),
        });
        step(
            self.store,
            entry,
            "preflight",
            "Đã kiểm tra bản PHP hiện tại và tạo manifest SHA-256",
            report,
        )?;
        let (incoming, wanted) = match backup_id {
            Some(id) => self.prepare_rollback(profile, &original, entry, id, report)?,
            None => {
                let runtime = tool.php.as_ref().context("Thiếu thông tin PHP đã quét")?;
                ensure!(
                    runtime.build == build && same_path(&runtime.ini, &original.ini()),
                    "Build hoặc INI PHP đã thay đổi"
                );
                if entry.target.as_deref() == Some(&before.version) && !runtime.revision_update {
                    let stage =
                        self.prepare_repair(profile, &original, entry, &previous, report)?;
                    (stage, before.version)
                } else {
                    let release = runtime.release.as_ref().context("Thiếu metadata gói PHP")?;
                    validate_release(release)?;
                    ensure!(
                        entry.target.as_deref() == Some(&release.version)
                            && release
                                .version
                                .rsplit_once('.')
                                .is_some_and(|(branch, _)| branch == build.branch()),
                        "Phiên bản đích không thuộc nhánh PHP đã ghim"
                    );
                    ensure!(
                        policy_allows(&self.config.policy("php"), release),
                        "Chính sách đang giữ phiên bản PHP đích"
                    );
                    let stage = self.prepare_update(
                        profile, &original, entry, release, &build, &previous, report,
                    )?;
                    (stage, release.version.clone())
                }
            }
        };
        let checkpoint = entry.php.as_mut().unwrap();
        checkpoint.replacement = manifest(&incoming, self.cancel)?;
        ensure!(
            manifest(&original.directory, self.cancel)? == checkpoint.original,
            "Runtime hiện tại đã bị sửa trong khi chuẩn bị"
        );
        let backup = sidecar(&original.directory, "backup", &entry.id)?;
        let rejected = sidecar(&original.directory, "rejected", &entry.id)?;
        ensure!(
            !backup.exists() && !rejected.exists(),
            "Thư mục checkpoint PHP đã tồn tại"
        );
        step(
            self.store,
            entry,
            "backup",
            "Sao lưu toàn bộ runtime cũ",
            report,
        )?;
        cancel_check(self.cancel)?;
        fs::rename(&original.directory, &backup).context(
            "Không đổi tên được PHP hiện tại; hãy kiểm tra tiến trình đang sử dụng thư mục",
        )?;
        let activation = (|| -> Result<()> {
            step(
                self.store,
                entry,
                "activate",
                "Kích hoạt runtime tại đường dẫn đã ghim",
                report,
            )?;
            cancel_check(self.cancel)?;
            fs::rename(&incoming, &original.directory)
                .context("Không kích hoạt được thư mục PHP")?;
            step(
                self.store,
                entry,
                "verify",
                "Kiểm tra PHP và extension sau kích hoạt",
                report,
            )?;
            let probe = probe(&original, true, self.cancel)?;
            ensure!(
                probe.version == wanted,
                "PHP sau kích hoạt không khớp phiên bản {wanted}"
            );
            if backup_id.is_none() {
                previous.check(&probe)?;
            }
            verify_extensions(
                &probe,
                if backup_id.is_none() {
                    &previous.loaded
                } else {
                    &[]
                },
                profile,
            )?;
            entry.after = Some(probe.version);
            Ok(())
        })();
        if let Err(error) = activation {
            report(
                "rollback",
                "Kích hoạt chưa thành công; đang phục hồi runtime trước đó",
            );
            if let Err(restore_error) = restore(self.store, profile, entry) {
                entry.step = "recovery".into();
                bail!(
                    "{error:#}; chưa phục hồi được PHP: {restore_error:#}. Dùng --recover {}",
                    entry.id
                );
            }
            entry.step = "restored".into();
            return Err(error);
        }
        Ok(Outcome::Updated)
    }

    fn stage(&self, original: &Paths, entry: &Transaction) -> Result<Paths> {
        let directory = sidecar(&original.directory, "stage", &entry.id)?;
        fs::create_dir(&directory)?;
        Ok(Paths {
            directory,
            ini: original.ini.clone(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_update(
        &self,
        profile: &Php,
        original: &Paths,
        entry: &mut Transaction,
        release: &Release,
        build: &Build,
        previous: &Previous,
        report: &impl Fn(&str, &str),
    ) -> Result<PathBuf> {
        let staged = self.stage(original, entry)?;
        let mut zip = tempfile::tempfile_in(
            original
                .directory
                .parent()
                .context("Runtime không có thư mục cha")?,
        )?;
        step(
            self.store,
            entry,
            "download",
            &format!(
                "Tải gói chính thức {} và kiểm tra SHA-256",
                release.package_version
            ),
            report,
        )?;
        archive::download(release, &mut zip, self.config, self.cancel, &|message| {
            report("download", message)
        })?;
        step(
            self.store,
            entry,
            "extract",
            "Giải nén gói PHP vào thư mục staging",
            report,
        )?;
        archive::extract(&mut zip, &staged.directory, self.cancel)?;
        let candidate = build_at(&staged.exe(), self.cancel)?;
        ensure!(
            candidate.version == release.version && build.compatible(&candidate),
            "Gói PHP khác ABI, TS/NTS, kiến trúc hoặc compiler"
        );
        let hash = file_hash(&mut File::open(staged.exe())?, self.cancel)?;
        ensure!(
            !staged.ini().exists(),
            "INI trùng file có sẵn trong archive PHP"
        );
        let stock = manifest(&staged.directory, self.cancel)?;
        step(
            self.store,
            entry,
            "migrate",
            "Chuyển php.ini, DLL và các file riêng của bạn",
            report,
        )?;
        copy_extra_files(profile, original, &staged)?;
        let old_stock = File::open(original.directory.join(STOCK))
            .ok()
            .and_then(|file| {
                serde_json::from_reader::<_, Vec<Entry>>(file.take(8 * 1024 * 1024)).ok()
            });
        let files = entry.php.as_ref().map_or(&[][..], |check| &check.original);
        let carried = config::carry(
            files,
            &original.directory,
            &staged.directory,
            old_stock.as_deref(),
            self.cancel,
        )?;
        report("migrate", &format!("Đã giữ lại {carried} file của bạn"));
        let old_receipt = file_hash(&mut File::open(original.exe())?, self.cancel)
            .ok()
            .and_then(|hash| receipt(&original.directory, &hash, &entry.before));
        let (ca, _) = self.complete(
            profile,
            original,
            &staged,
            &release.version,
            previous,
            old_receipt.and_then(|receipt| receipt.ca),
            entry,
            report,
        )?;
        write_json(&staged.directory.join(STOCK), &stock)?;
        write_json(
            &staged.directory.join(RECEIPT),
            &Receipt {
                package_version: release.package_version.clone(),
                sha256: release.sha256.clone(),
                executable_hash: hash,
                ca,
            },
        )?;
        Ok(staged.directory)
    }

    /// Completes a runtime that is already on its newest version: the same
    /// files, plus what is missing. Nothing but a CA bundle is downloaded.
    fn prepare_repair(
        &self,
        profile: &Php,
        original: &Paths,
        entry: &mut Transaction,
        previous: &Previous,
        report: &impl Fn(&str, &str),
    ) -> Result<PathBuf> {
        let staged = self.stage(original, entry)?;
        step(
            self.store,
            entry,
            "migrate",
            "Chép runtime hiện tại sang thư mục staging",
            report,
        )?;
        let checkpoint = entry.php.as_ref().context("Thiếu checkpoint PHP")?;
        config::copy_all(
            &checkpoint.original,
            &original.directory,
            &staged.directory,
            self.cancel,
        )?;
        let version = entry.before.clone();
        let hash = file_hash(&mut File::open(staged.exe())?, self.cancel)?;
        let mut receipt =
            receipt(&staged.directory, &hash, &version).context("Thiếu biên nhận gói PHP")?;
        let (ca, failure) = self.complete(
            profile,
            original,
            &staged,
            &version,
            previous,
            receipt.ca.take(),
            entry,
            report,
        )?;
        let files = manifest(&staged.directory, self.cancel)?;
        if entry
            .php
            .as_ref()
            .is_some_and(|check| check.original == files)
        {
            return Err(failure.unwrap_or_else(|| {
                anyhow::anyhow!("PHP không còn thiếu gì để bổ sung; hãy quét lại")
            }));
        }
        receipt.ca = ca;
        write_json(&staged.directory.join(RECEIPT), &receipt)?;
        Ok(staged.directory)
    }

    /// Brings back lost files, then makes sure php.ini exists, its extensions
    /// load and cURL has a CA file. Lines already in php.ini are never changed.
    /// Returns the hash of a CA bundle DeguEnv owns and why one is missing.
    #[allow(clippy::too_many_arguments)]
    fn complete(
        &self,
        profile: &Php,
        original: &Paths,
        staged: &Paths,
        version: &str,
        previous: &Previous,
        owned_ca: Option<String>,
        entry: &mut Transaction,
        report: &impl Fn(&str, &str),
    ) -> Result<(Option<String>, Option<anyhow::Error>)> {
        let lost = config::lost(&original.directory, &self.store.transactions()?);
        let restored = config::restore_lost(&lost, &staged.directory, self.cancel)?;
        if restored > 0 {
            report(
                "migrate",
                &format!("Đã lấy lại {restored} file từ bản sao lưu của lần cập nhật trước"),
            );
        }
        let before = if staged.ini().exists() {
            fs::read(staged.ini())?
        } else {
            report("migrate", "Tạo php.ini với các extension thường dùng");
            config::starter(&staged.directory)?
        };
        let mut ini = before.clone();
        step(
            self.store,
            entry,
            "validate",
            "Nạp thử INI và toàn bộ extension trong staging",
            report,
        )?;
        let first = self.try_ini(original, staged, &ini)?;
        if !first.extdir_set && !default_ext(staged, &first) {
            report("migrate", "Thêm extension_dir vào php.ini");
            config::add_extension_dir(&mut ini);
        }
        for name in missing_extensions(&first, &[], profile) {
            if config::dll(&staged.directory, &name).is_file()
                && !first.broken.contains(&config::extension_name(&name))
            {
                report("migrate", &format!("Bật extension {name} trong php.ini"));
                config::add_extension(&mut ini, &name);
            }
        }
        // extension_dir may just have made cURL loadable.
        let second = if ini == before {
            first
        } else {
            self.try_ini(original, staged, &ini)?
        };
        let mut owned = owned_ca;
        let mut failure = None;
        let state = config::ca(&second, &staged.directory);
        let wanted = match &state {
            // A bundle that is already there only needs naming.
            Ca::Unset if staged.directory.join("cacert.pem").is_file() => Some("cacert.pem".into()),
            Ca::Unset => Some(PathBuf::from(config::CA_FILE)),
            Ca::Missing(path) => Some(path.clone()),
            Ca::Elsewhere(_) | Ca::Ready => None,
        };
        let managed = staged.directory.join(config::CA_FILE);
        if let Some(path) = wanted {
            let target = staged.directory.join(&path);
            if !target.exists() {
                report("migrate", "Tải bộ chứng chỉ CA của Mozilla từ curl.se");
                match archive::ca_bundle(self.config, self.cancel) {
                    Ok(bundle) => {
                        fs::create_dir_all(target.parent().context("CA không có thư mục đích")?)?;
                        fs::write(&target, &bundle)?;
                        if target == managed {
                            owned = Some(file_hash(&mut bundle.as_slice(), self.cancel)?);
                        }
                    }
                    Err(error) => {
                        // The update is still worth having; the next scan
                        // offers the CA file again.
                        cancel_check(self.cancel)?;
                        let error = error.context("Chưa thêm được CA cho cURL");
                        report("warning", &format!("{error:#}"));
                        failure = Some(error);
                    }
                }
            }
            if state == Ca::Unset && target.exists() {
                config::add_ca(&mut ini, &original.directory.join(path))?;
            }
        } else if let Some(hash) = &owned
            && let Ok(mut file) = File::open(&managed)
            && file_hash(&mut file, self.cancel)? == *hash
            && let Ok(bundle) = archive::ca_bundle(self.config, self.cancel)
        {
            drop(file);
            fs::write(&managed, &bundle)?;
            owned = Some(file_hash(&mut bundle.as_slice(), self.cancel)?);
        }
        let last = self.try_ini(original, staged, &ini)?;
        ensure!(
            last.version == version,
            "Phiên bản PHP trong staging không khớp"
        );
        previous.check(&last)?;
        verify_extensions(&last, &previous.loaded, profile)?;
        if !staged.ini().exists() || ini != before {
            let target = staged.ini();
            fs::create_dir_all(target.parent().context("INI không có thư mục đích")?)?;
            fs::write(target, ini)?;
        }
        Ok((owned, failure))
    }

    /// Loads `ini` inside the staging folder, with its paths pointing there.
    fn try_ini(&self, original: &Paths, staged: &Paths, ini: &[u8]) -> Result<PhpInfo> {
        let trial = Paths {
            directory: staged.directory.clone(),
            ini: ".deguenv-trial.ini".into(),
        };
        let content = translate_ini(ini, &original.directory, &staged.directory)?;
        fs::write(trial.ini(), content)?;
        let result = probe(&trial, false, self.cancel);
        fs::remove_file(trial.ini())?;
        result
    }

    fn prepare_rollback(
        &self,
        profile: &Php,
        original: &Paths,
        entry: &mut Transaction,
        id: &str,
        report: &impl Fn(&str, &str),
    ) -> Result<(PathBuf, String)> {
        let history = self.store.transactions()?;
        let previous = history
            .iter()
            .find(|record| {
                record.id == id
                    && record.status == Outcome::Updated
                    && record.manager == "php-portable"
                    && record.resource == entry.resource
            })
            .context("Không còn checkpoint PHP phù hợp")?;
        let saved = previous
            .php
            .as_ref()
            .context("Checkpoint PHP thiếu manifest")?;
        ensure!(
            same_path(&saved.directory, &original.directory)
                && saved.ini == original.ini
                && previous.after.as_deref() == Some(&entry.before)
                && entry.target.as_deref() == Some(&previous.before),
            "Checkpoint PHP không khớp nguồn, INI hoặc phiên bản hiện tại"
        );
        let backup = sidecar(&original.directory, "backup", id)?;
        step(
            self.store,
            entry,
            "validate",
            "Kiểm tra checksum đầy đủ của backup PHP",
            report,
        )?;
        ensure!(
            manifest(&backup, self.cancel)? == saved.original,
            "Backup PHP đã bị sửa hoặc thiếu file"
        );
        let backup_executable = backup.join("php.exe");
        safe_file(&backup_executable)?;
        let build = build_at(&backup_executable, self.cancel)?;
        ensure!(
            build.version == previous.before,
            "Phiên bản backup PHP không khớp"
        );
        validate_profile_options(profile)?;
        Ok((backup, previous.before.clone()))
    }
}

pub fn backup_id<'a>(tool: &Tool, history: &'a [Transaction]) -> Result<&'a Transaction> {
    let runtime = tool
        .php
        .as_ref()
        .context("Chưa đọc được profile PHP đang chạy")?;
    history
        .iter()
        .find(|entry| {
            entry.manager == "php-portable"
                && entry.tool_id == tool.id
                && entry.resource.eq_ignore_ascii_case(&tool.resource)
                && entry.status == Outcome::Updated
                && entry.after.as_deref() == Some(&tool.current)
                && entry.php.as_ref().is_some_and(|checkpoint| {
                    same_path(&checkpoint.directory, &runtime.directory)
                        && sidecar(&checkpoint.directory, "backup", &entry.id)
                            .is_ok_and(|path| path.is_dir())
                })
        })
        .context("Không có backup PHP đã xác minh cho runtime hiện tại")
}

pub fn demo_tool() -> Tool {
    let build = Build {
        version: "8.5.12".into(),
        api: "20250925".into(),
        zend_api: "420250925".into(),
        extension_build: "API20250925,NTS,VS17".into(),
        zend_build: "API420250925,NTS,VS17".into(),
        architecture: "x64".into(),
        thread_safety: "disabled".into(),
        compiler: "Visual C++ 2022".into(),
        debug: "no".into(),
    };
    let directory = PathBuf::from("C:/php");
    let exe = directory.join("php.exe");
    let mut tool = Tool::new("php", "PHP portable", "CLI", "php-portable");
    tool.current.clone_from(&build.version);
    tool.latest = "8.5.13".into();
    tool.target = Some(tool.latest.clone());
    tool.path = Some(exe.clone());
    tool.resource = "php:demo".into();
    tool.verify = Some(Probe::Command(cmd(&[
        &exe.to_string_lossy(),
        "-n",
        "--version",
    ])));
    tool.update = Some(cmd(&["deguenv:php", &exe.to_string_lossy(), &tool.latest]));
    tool.status = Status::Outdated;
    tool.selected = true;
    tool.detail = "Profile PHP mô phỏng · nhánh 8.5 · NTS x64".into();
    tool.php = Some(Runtime {
        ini: directory.join("php.ini"),
        directory,
        build,
        modules: vec![
            "curl".into(),
            "mbstring".into(),
            "openssl".into(),
            "pdo_mysql".into(),
        ],
        zend_modules: vec!["Zend OPcache".into()],
        release: None,
        revision_update: false,
        repair: Vec::new(),
    });
    tool
}

pub fn restore(store: &Store, profile: &Php, entry: &mut Transaction) -> Result<()> {
    let check = entry
        .php
        .as_ref()
        .context("Journal chưa có checkpoint PHP")?
        .clone();
    let directory = profile_directory(profile)?;
    ensure!(
        same_path(&check.directory, &directory),
        "Checkpoint không thuộc PHP đã ghim"
    );
    let ini = safe_relative(&check.ini.to_string_lossy())?;
    if let Some(profile_ini) = &profile.ini {
        ensure!(
            same_path(profile_ini, &directory.join(&ini)),
            "INI hiện tại không khớp checkpoint PHP"
        );
    }
    let paths = Paths { directory, ini };
    let backup = sidecar(&paths.directory, "backup", &entry.id)?;
    let rejected = sidecar(&paths.directory, "rejected", &entry.id)?;
    let cancel = AtomicBool::new(false);
    if backup.exists() {
        ensure!(
            manifest(&backup, &cancel)? == check.original,
            "Backup PHP thiếu file hoặc đã đổi SHA-256"
        );
        entry.step = "recovery".into();
        store.transaction(entry)?;
        if paths.directory.exists() {
            ensure!(
                !rejected.exists() && replacement_at(&paths, &check, &cancel)?,
                "Runtime hiện tại khác checkpoint; dữ liệu được giữ để kiểm tra thủ công"
            );
            fs::rename(&paths.directory, &rejected)?;
        }
        fs::rename(&backup, &paths.directory)
            .context("Không đưa được backup PHP về đường dẫn gốc")?;
    } else {
        ensure!(
            manifest(&paths.directory, &cancel)? == check.original,
            "PHP gốc không khớp checkpoint và thiếu backup"
        );
    }
    let restored = probe(&paths, true, &cancel)?;
    ensure!(
        restored.version == entry.before,
        "PHP phục hồi chưa đúng phiên bản"
    );
    remove_stage(&paths.directory, &entry.id);
    entry.after = Some(restored.version);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn release_must_match_windows_build_and_same_branch() {
        let mut metadata = json!({
            "8.5": {
                "version": "8.5.13-1",
                "nts-vs17-x64": { "zip": {
                    "path": "php-8.5.13-1-nts-Win32-vs17-x64.zip",
                    "sha256": "ab".repeat(32),
                }}
            }
        });
        let build = demo_tool().php.unwrap().build;
        let release = release_from(&metadata, &build).unwrap();
        assert_eq!(release.version, "8.5.13");
        assert_eq!(release.package_version, "8.5.13-1");
        metadata["8.5"]["version"] = json!("8.6.1");
        assert!(release_from(&metadata, &build).is_err());
        metadata["8.5"]["version"] = json!("8.5.13-1");
        assert!(
            release_from(
                &metadata,
                &Build {
                    architecture: "x86".into(),
                    ..build
                }
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_paths_that_can_escape_or_alias_a_windows_runtime() {
        for path in [
            "../php.exe",
            "ext/../php.exe",
            "C:\\php.exe",
            "\\\\server\\php.exe",
            "/php.exe",
            "ext/php.dll:stream",
            "ext/CON.dll",
            "ext/LPT².dll",
            "ext/NUL .dll",
            "ext/php.dll.",
            "ext//php.dll",
        ] {
            assert!(safe_relative(path).is_err(), "{path}");
        }
        assert_eq!(
            safe_relative("ext/php_curl.dll").unwrap(),
            Path::new("ext").join("php_curl.dll")
        );
    }

    #[test]
    fn startup_messages_are_sorted_into_broken_harmless_and_fatal() {
        let json = r#"{"version":"8.4.1"}"#;
        let warning = "\nWarning: PHP Startup: Unable to load dynamic library 'php_redis.dll' (tried: ext\\php_redis.dll (The specified module could not be found\n), ext\\php_php_redis.dll.dll (x)) in Unknown on line 0\n";
        let xdebug = "PHP Warning:  Failed loading Zend extension 'C:\\php\\ext\\php_xdebug.dll' (tried: a (b), c (d)) in Unknown on line 0\n";
        let harmless = "PHP Warning:  Module \"openssl\" is already loaded in Unknown on line 0\nPHP Deprecated:  Directive 'x' is deprecated in Unknown on line 0\n";
        let (found, broken) = startup(
            &format!("{warning}{json}\n"),
            &format!("{xdebug}{harmless}"),
        )
        .unwrap();
        assert_eq!(found, json);
        assert_eq!(broken, ["redis", "xdebug"].map(String::from).into());
        for fatal in [
            "PHP Warning:  PHP Startup: foo: Unable to initialize module\nModule compiled with module API=20230831",
            "PHP Fatal error:  Failed opening required 'preload.php'",
        ] {
            assert!(startup(json, fatal).is_err(), "{fatal}");
        }
    }

    #[test]
    fn rewrites_runtime_paths_without_touching_similar_sibling_names() {
        let ini = "extension_dir=C:\\php\\ext\ncurl.cainfo=C:/php2/cacert.pem";
        let result = translate_ini(
            ini.as_bytes(),
            Path::new("C:\\php"),
            Path::new("D:\\staging"),
        )
        .unwrap();
        let result = String::from_utf8(result).unwrap();
        assert!(result.contains("extension_dir=D:/staging\\ext"));
        assert!(result.contains("curl.cainfo=C:/php2/cacert.pem"));
    }
}
