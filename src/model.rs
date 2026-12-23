use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub type Command = Vec<String>;
pub const UNKNOWN: &str = "—";

pub fn cmd(args: &[&str]) -> Command {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Pnpm,
    Pipx,
    Uv,
    Dotnet,
    Cargo,
    Brew,
}

impl Provider {
    pub const ALL: [Self; 6] = [
        Self::Pnpm,
        Self::Pipx,
        Self::Uv,
        Self::Dotnet,
        Self::Cargo,
        Self::Brew,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Pnpm => "pnpm",
            Self::Pipx => "pipx",
            Self::Uv => "uv",
            Self::Dotnet => "dotnet",
            Self::Cargo => "cargo",
            Self::Brew => "brew",
        }
    }

    pub fn group(self) -> &'static str {
        match self {
            Self::Pipx | Self::Uv => "PYTHON",
            Self::Pnpm => "PNPM",
            Self::Dotnet => "DOTNET",
            Self::Cargo => "CARGO",
            Self::Brew => "BREW",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Patch,
    Minor,
    #[default]
    Major,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Policy {
    pub same_major: Option<bool>,
    pub same_minor: bool,
    pub level: Option<Level>,
    pub range: Option<String>,
    pub ignored_versions: Vec<String>,
    pub priority: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomTool {
    pub id: String,
    pub name: String,
    pub command: String,
    pub update_command: Command,
    pub version_command: Option<Command>,
    pub latest_command: Option<Command>,
    pub pin_command: Option<Command>,
    pub rollback_command: Option<Command>,
    pub resource: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Php {
    pub enabled: bool,
    pub executable: PathBuf,
    pub ini: Option<PathBuf>,
    #[serde(default = "portable")]
    pub source: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_extensions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_files: Vec<PathBuf>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn portable() -> String {
    "portable".into()
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleMode {
    #[default]
    Check,
    Update,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Schedule {
    pub enabled: bool,
    pub time: String,
    pub mode: ScheduleMode,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            enabled: false,
            time: "09:00".into(),
            mode: ScheduleMode::Check,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Vi,
    En,
}

impl Language {
    pub fn text<'a>(self, vietnamese: &'a str, english: &'a str) -> &'a str {
        match self {
            Self::Vi => vietnamese,
            Self::En => english,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    Midnight,
    Forest,
    Amber,
}

impl Theme {
    pub const ALL: [Self; 5] = [
        Self::Dark,
        Self::Light,
        Self::Midnight,
        Self::Forest,
        Self::Amber,
    ];

    pub fn step(self, delta: i64) -> Self {
        let idx = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        let next = (idx as isize + delta.signum() as isize).rem_euclid(Self::ALL.len() as isize);
        Self::ALL[next as usize]
    }

    pub fn label(self, language: Language) -> &'static str {
        match self {
            Self::Dark => "Obsidian",
            Self::Light => language.text("Sáng", "Light"),
            Self::Midnight => "Midnight",
            Self::Forest => "Forest",
            Self::Amber => "Warm Dark",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub language: Language,
    pub theme: Theme,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LogConfig {
    pub retention_days: u32,
    pub max_total_mb: u64,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            retention_days: 14,
            max_total_mb: 200,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub workers: usize,
    pub timeout_seconds: u64,
    pub scan_timeout_seconds: u64,
    pub include_npm: bool,
    pub ignored_npm: Vec<String>,
    pub disabled_tools: Vec<String>,
    pub custom_tools: Vec<CustomTool>,
    pub providers: Vec<Provider>,
    pub retries: u8,
    pub retry_delay_seconds: u64,
    pub same_major: bool,
    pub update_level: Option<Level>,
    pub policies: BTreeMap<String, Policy>,
    pub groups: BTreeMap<String, Vec<String>>,
    pub cache_ttl_seconds: u64,
    pub cache_fallback: bool,
    pub notify: bool,
    /// Look for a newer DeguEnv when the TUI starts.
    pub check_self_update: bool,
    pub logs: LogConfig,
    pub schedule: Schedule,
    pub php: Option<Php>,
    pub ui: UiSettings,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Config {
    fn default() -> Self {
        let groups = [
            (
                "AI CLI",
                &[
                    "claude",
                    "codex",
                    "copilot",
                    "agy",
                    "gemini",
                    "qwen",
                    "opencode",
                    "npm:opencode-ai",
                    "herdr",
                    "cline",
                    "amp",
                    "goose",
                    "aider",
                    "kiro-cli",
                    "ollama",
                ][..],
            ),
            ("Git tools", &["git", "lazygit", "gh"][..]),
            (
                "DevOps & Shell",
                &["pwsh", "docker", "git", "gh", "lazygit"][..],
            ),
            ("C/C++", &["gcc", "clang", "cmake"][..]),
            (
                "Runtimes",
                &[
                    "rust",
                    "node",
                    "python",
                    "go",
                    "gcc",
                    "clang",
                    "php",
                    "composer",
                    "java",
                    "dotnet-sdk",
                    "bun",
                    "deno",
                    "flutter",
                    "ruby",
                    "zig",
                ][..],
            ),
            ("npm", &["npm:*", "pnpm:*"][..]),
        ];
        Self {
            workers: 4,
            timeout_seconds: 600,
            scan_timeout_seconds: 45,
            include_npm: true,
            ignored_npm: Vec::new(),
            disabled_tools: Vec::new(),
            custom_tools: Vec::new(),
            providers: vec![
                Provider::Pnpm,
                Provider::Pipx,
                Provider::Uv,
                Provider::Dotnet,
                Provider::Cargo,
                Provider::Brew,
            ],
            retries: 2,
            retry_delay_seconds: 2,
            same_major: false,
            update_level: None,
            policies: BTreeMap::new(),
            groups: groups
                .into_iter()
                .map(|(name, ids)| (name.into(), cmd(ids)))
                .collect(),
            cache_ttl_seconds: 900,
            cache_fallback: true,
            notify: false,
            check_self_update: true,
            logs: LogConfig::default(),
            schedule: Schedule::default(),
            php: None,
            ui: UiSettings::default(),
            extra: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn load(path: &Path, required: bool) -> Result<Self> {
        let input = match fs::read_to_string(path) {
            Ok(input) => input,
            Err(error) if !required && error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(error).with_context(|| format!("Đọc {}", path.display())),
        };
        let config: Self = serde_json::from_str(input.trim_start_matches('\u{feff}'))
            .with_context(|| format!("Cấu hình {}", path.display()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!((1..=16).contains(&self.workers), "workers phải từ 1 đến 16");
        ensure!(
            (1..=86400).contains(&self.timeout_seconds)
                && (1..=3600).contains(&self.scan_timeout_seconds),
            "timeoutSeconds phải từ 1–86400, scanTimeoutSeconds từ 1–3600"
        );
        ensure!(
            self.retries <= 5 && self.retry_delay_seconds <= 60,
            "retries phải từ 0–5, retryDelaySeconds từ 0–60"
        );
        ensure!(
            self.cache_ttl_seconds <= 604800,
            "cacheTtlSeconds phải từ 0–604800"
        );
        ensure!(
            (1..=365).contains(&self.logs.retention_days)
                && (1..=10_000).contains(&self.logs.max_total_mb),
            "logs.retentionDays phải từ 1–365, logs.maxTotalMB từ 1–10000"
        );
        let names: HashSet<_> = self
            .providers
            .iter()
            .map(|provider| provider.name())
            .collect();
        ensure!(names.len() == self.providers.len(), "providers bị trùng");
        for (id, policy) in &self.policies {
            ensure!(policy.priority <= 9, "priority của {id} phải từ 0–9");
            if let Some(range) = &policy.range {
                node_semver::Range::parse(range)
                    .with_context(|| format!("Range của {id} không hợp lệ"))?;
            }
        }
        ensure!(
            chrono::NaiveTime::parse_from_str(&self.schedule.time, "%H:%M").is_ok()
                && self.schedule.time.len() == 5,
            "schedule.time phải có dạng HH:mm"
        );
        let mut ids = HashSet::new();
        for tool in &self.custom_tools {
            ensure!(
                !tool.id.is_empty()
                    && tool
                        .id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                    && ids.insert(&tool.id),
                "ID custom không hợp lệ hoặc bị trùng: {}",
                tool.id
            );
            ensure!(
                !tool.name.trim().is_empty()
                    && valid_arg(&tool.command)
                    && !tool.command.trim().is_empty(),
                "{} cần name và command hợp lệ",
                tool.id
            );
            for command in [
                Some(&tool.update_command),
                tool.version_command.as_ref(),
                tool.latest_command.as_ref(),
                tool.pin_command.as_ref(),
                tool.rollback_command.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                ensure!(
                    command.first().is_some_and(|arg| !arg.trim().is_empty())
                        && command.iter().all(|arg| valid_arg(arg)),
                    "{} cần một mảng executable và arguments hợp lệ",
                    tool.id
                );
            }
            for template in [&tool.pin_command, &tool.rollback_command]
                .into_iter()
                .flatten()
            {
                ensure!(
                    template.iter().skip(1).any(|arg| arg.contains("{version}")),
                    "{} cần {{version}} trong pinCommand/rollbackCommand",
                    tool.id
                );
            }
            if let Some(resource) = &tool.resource {
                ensure!(
                    !resource.trim().is_empty() && valid_arg(resource),
                    "resource của {} không hợp lệ",
                    tool.id
                );
            }
        }
        if let Some(php) = &self.php {
            ensure!(
                php.executable.is_absolute()
                    && php.source == "portable"
                    && php.ini.as_ref().is_none_or(|ini| ini.is_absolute()),
                "Profile PHP portable cần đường dẫn tuyệt đối"
            );
            ensure!(
                !php.enabled || !ids.iter().any(|id| id.as_str() == "php"),
                "ID php đã được profile PHP sử dụng"
            );
            crate::php::validate_profile_options(php)?;
        }
        Ok(())
    }

    pub fn disabled(&self, id: &str) -> bool {
        self.disabled_tools.iter().any(|item| item == id)
    }

    pub fn in_group(&self, id: &str, group: Option<&str>) -> bool {
        group.is_none_or(|name| {
            self.groups.get(name).is_some_and(|patterns| {
                patterns
                    .iter()
                    .any(|pattern| match pattern.strip_suffix('*') {
                        Some(prefix) => id.starts_with(prefix),
                        None => id == pattern,
                    })
            })
        })
    }

    pub fn policy(&self, id: &str) -> Policy {
        let mut policy = self.policies.get(id).cloned().unwrap_or_default();
        policy.same_major = policy.same_major.or(Some(self.same_major));
        policy.level = policy.level.or(self.update_level);
        policy
    }
}

fn valid_arg(arg: &str) -> bool {
    !arg.contains(['\0', '\r', '\n'])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Current,
    Outdated,
    Ready,
    Managed,
    Missing,
    Unavailable,
    CheckFailed,
    UpdateFailed,
    Held,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Current => "CURRENT",
            Self::Outdated => "AVAILABLE",
            Self::Ready => "CHECK+UPD",
            Self::Managed => "MANAGED",
            Self::Missing => "MISSING",
            Self::Unavailable => "UNAVAILABLE",
            Self::CheckFailed => "CHECK LATER",
            Self::UpdateFailed => "UPDATE FAIL",
            Self::Held => "HELD",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub group: String,
    pub current: String,
    pub latest: String,
    pub manager: String,
    pub path: Option<PathBuf>,
    pub detail: String,
    pub status: Status,
    pub selected: bool,
    pub target: Option<String>,
    pub metadata_stale: bool,
    pub priority: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub php: Option<crate::php::Runtime>,
    #[serde(skip)]
    pub update: Option<Command>,
    #[serde(skip)]
    pub pin: Option<Command>,
    #[serde(skip)]
    pub rollback: Option<Command>,
    #[serde(skip)]
    pub verify: Option<Probe>,
    #[serde(skip)]
    pub resource: String,
    #[serde(skip)]
    pub manager_update: bool,
}

#[derive(Debug, Clone)]
pub enum Probe {
    Command(Command),
    Package { manager: String, name: String },
}

impl Tool {
    pub fn new(id: &str, name: &str, group: &str, manager: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            group: group.into(),
            manager: manager.into(),
            resource: manager.into(),
            current: UNKNOWN.into(),
            latest: UNKNOWN.into(),
            detail: String::new(),
            status: Status::Managed,
            selected: false,
            path: None,
            target: None,
            metadata_stale: false,
            priority: 0,
            php: None,
            update: None,
            pin: None,
            rollback: None,
            verify: None,
            manager_update: false,
        }
    }

    pub fn eligible(&self) -> bool {
        self.update.is_some()
            && self.verify.is_some()
            && matches!(
                self.status,
                Status::Outdated | Status::Ready | Status::UpdateFailed
            )
    }

    pub fn apply_policy(&mut self, policy: &Policy, versions: Vec<String>) {
        self.priority = policy.priority;
        if self.eligible() {
            if policy.restricts() {
                let range = policy
                    .range
                    .as_ref()
                    .and_then(|value| node_semver::Range::parse(value).ok());
                let current = semver_version(&self.current);
                let known = semver_version(&self.latest);
                let target = versions
                    .into_iter()
                    .filter(|candidate| {
                        let (Some(next), Some(current)) = (semver_version(candidate), &current)
                        else {
                            return false;
                        };
                        let permits_pre = !current.pre.is_empty()
                            || known.as_ref().is_some_and(|v| !v.pre.is_empty());
                        (permits_pre || next.pre.is_empty())
                            && (!policy.keep_major() || current.major == next.major)
                            && (!policy.keep_minor() || current.minor == next.minor)
                            && !policy.ignored_versions.contains(candidate)
                            && range.as_ref().is_none_or(|range| {
                                node_semver::Version::parse(next.to_string())
                                    .is_ok_and(|next| range.satisfies(&next))
                            })
                            && compare(candidate, &self.current) == Some(Ordering::Greater)
                            && (known.is_none()
                                || compare(candidate, &self.latest)
                                    .is_some_and(|order| order != Ordering::Greater))
                    })
                    .max_by(|a, b| compare(a, b).unwrap_or(Ordering::Equal));
                if self.pin.is_some() && target.is_some() {
                    self.target = target;
                    self.status = Status::Outdated;
                } else {
                    self.status = Status::Held;
                    self.detail =
                        "Policy cần phiên bản mới phù hợp và nguồn hỗ trợ pin phiên bản.".into();
                }
            } else if semver_version(&self.latest).is_some() && self.status == Status::Outdated {
                self.target = Some(self.latest.clone());
            }
        }
        self.selected = self.eligible();
    }
}

impl Policy {
    fn keep_major(&self) -> bool {
        self.same_major == Some(true)
            || self.keep_minor()
            || matches!(self.level, Some(Level::Minor))
    }

    fn keep_minor(&self) -> bool {
        self.same_minor || matches!(self.level, Some(Level::Patch))
    }

    pub fn restricts(&self) -> bool {
        self.keep_major() || self.range.is_some() || !self.ignored_versions.is_empty()
    }
}

static VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:v|go)?(\d+(?:\.\d+)+(?:-[A-Za-z0-9.-]+)?(?:\+[A-Za-z0-9.-]+)?)").unwrap()
});

pub fn version(text: &str) -> Option<String> {
    // The JVM prints `Picked up JAVA_TOOL_OPTIONS: …` before its version when
    // that variable is set (often by proxies or IDEs); its flags can contain
    // version-like text such as `-Dhttps.proxyHost=127.0.0.1`.
    let text: String = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("Picked up "))
        .collect::<Vec<_>>()
        .join("\n");
    let normalized = text.replace(".windows.", ".");
    VERSION
        .captures(&normalized)
        .map(|parts| parts[1].to_owned())
}

pub fn numeric_version(text: &str) -> Option<Vec<u64>> {
    let mut parts: Vec<u64> = text
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    if !(2..=4).contains(&parts.len()) {
        return None;
    }
    parts.resize(4, 0);
    Some(parts)
}

fn semver_version(text: &str) -> Option<semver::Version> {
    semver::Version::parse(text).ok().or_else(|| {
        let parts = numeric_version(text)?;
        Some(semver::Version::new(parts[0], parts[1], parts[2]))
    })
}

pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    if let (Some(a), Some(b)) = (numeric_version(a), numeric_version(b)) {
        return Some(a.cmp(&b));
    }
    Some(semver_version(a)?.cmp_precedence(&semver_version(b)?))
}

pub fn status(current: &str, latest: &str) -> Status {
    match compare(latest, current) {
        Some(Ordering::Greater) => Status::Outdated,
        Some(_) => Status::Current,
        None if latest == UNKNOWN => Status::Ready,
        None if current == latest => Status::Current,
        None => Status::Held,
    }
}

pub fn pin(template: &[String], version: &str) -> Result<Command> {
    if semver_version(version).is_none() {
        bail!("Phiên bản không hợp lệ: {version}");
    }
    Ok(template
        .iter()
        .map(|arg| arg.replace("{version}", version))
        .collect())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProjectEnv {
    pub runtimes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorCheck {
    pub id: String,
    pub required: String,
    pub installed: Option<String>,
    pub satisfied: bool,
    pub detail: String,
}

impl ProjectEnv {
    pub fn load_from(dir: &Path) -> Result<Option<(PathBuf, Self)>> {
        let path = dir.join(".deguenv.json");
        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).with_context(|| format!("Đọc {}", path.display())),
        };
        let env: Self = serde_json::from_str(content.trim_start_matches('\u{feff}'))
            .with_context(|| format!("Phân tích {}", path.display()))?;
        Ok(Some((path, env)))
    }

    pub fn evaluate(&self, tools: &[Tool]) -> Vec<DoctorCheck> {
        self.runtimes
            .iter()
            .map(|(id, required)| {
                let tool = tools
                    .iter()
                    .find(|t| t.id.eq_ignore_ascii_case(id) && t.status != Status::Missing);
                let Some(tool) = tool else {
                    return DoctorCheck {
                        id: id.clone(),
                        required: required.clone(),
                        installed: None,
                        satisfied: false,
                        detail: "Runtime chưa được cài đặt hoặc không có trong PATH.".into(),
                    };
                };
                let installed = tool.current.clone();
                let satisfied = matches_requirement(&installed, required);
                let detail = if satisfied {
                    format!("Đạt yêu cầu ({installed} thỏa {required}).")
                } else {
                    format!("Không đạt yêu cầu: đang cài {installed}, cần {required}.")
                };
                DoctorCheck {
                    id: id.clone(),
                    required: required.clone(),
                    installed: Some(installed),
                    satisfied,
                    detail,
                }
            })
            .collect()
    }
}

pub fn matches_requirement(installed: &str, range_str: &str) -> bool {
    let Some(ver) = semver_version(installed) else {
        return installed == range_str;
    };
    let Ok(range) = node_semver::Range::parse(range_str) else {
        return compare(installed, range_str) == Some(Ordering::Equal);
    };
    node_semver::Version::parse(ver.to_string()).is_ok_and(|v| range.satisfies(&v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_version_ignores_picked_up_tool_options() {
        let output = "Picked up JAVA_TOOL_OPTIONS: -Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort=8080\n\
openjdk version \"21.0.13.1\" 2026-11-17\n\
OpenJDK Runtime Environment (build 21.0.13.1+2-1-24.04.1-Ubuntu)";
        assert_eq!(version(output).as_deref(), Some("21.0.13.1"));
        assert_eq!(
            version("git version 2.49.0.windows.1").as_deref(),
            Some("2.49.0.1")
        );
    }

    #[test]
    fn policy_enforces_patch_minor_range_ignored_and_pin_requirement() {
        let mut tool = Tool::new("npm:typescript", "typescript", "NPM", "npm");
        tool.current = "5.8.1".into();
        tool.latest = "6.0.0".into();
        tool.status = Status::Outdated;
        tool.update = Some(cmd(&["npm", "install", "-g", "typescript@latest"]));
        tool.pin = Some(cmd(&["npm", "install", "-g", "typescript@{version}"]));
        tool.verify = Some(Probe::Package {
            manager: "npm".into(),
            name: "typescript".into(),
        });

        let policy = Policy {
            same_major: Some(true),
            same_minor: false,
            level: Some(Level::Minor),
            range: Some(">=5.8.0 <5.10.0".into()),
            ignored_versions: vec!["5.9.2".into()],
            priority: 7,
        };
        tool.apply_policy(
            &policy,
            vec![
                "5.8.2".into(),
                "5.9.1".into(),
                "5.9.2".into(),
                "6.0.0".into(),
            ],
        );
        assert_eq!(tool.status, Status::Outdated);
        assert_eq!(tool.target.as_deref(), Some("5.9.1"));
        assert_eq!(tool.priority, 7);

        // Without pin support, restricted policy must hold the tool
        tool.pin = None;
        tool.apply_policy(&policy, vec!["5.9.1".into()]);
        assert_eq!(tool.status, Status::Held);
        assert!(!tool.eligible());
    }

    #[test]
    fn update_failed_stays_eligible_and_project_doctor_checks_ranges() {
        let mut node = Tool::new("node", "Node.js", "RUNTIME", "volta");
        node.current = "22.14.0".into();
        node.status = Status::UpdateFailed;
        node.update = Some(cmd(&["volta", "install", "node@lts"]));
        node.verify = Some(Probe::Command(cmd(&["node", "--version"])));
        assert!(node.eligible());

        let mut rust = Tool::new("rust", "Rust", "RUNTIME", "rustup");
        rust.current = "1.88.0".into();
        rust.status = Status::Current;

        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(".deguenv.json"),
            r#"{"runtimes":{"node":">=20.0.0","rust":">=1.89.0","go":">=1.24.0"}}"#,
        )
        .unwrap();
        let (_, env) = ProjectEnv::load_from(dir.path()).unwrap().unwrap();
        let checks = env.evaluate(&[node, rust]);
        assert!(checks.iter().find(|c| c.id == "node").unwrap().satisfied);
        assert!(!checks.iter().find(|c| c.id == "rust").unwrap().satisfied);
        let go = checks.iter().find(|c| c.id == "go").unwrap();
        assert!(!go.satisfied);
        assert!(go.installed.is_none());

        assert_eq!(
            version("go version go1.24.2 windows/amd64").as_deref(),
            Some("1.24.2")
        );
        assert_eq!(version("v22.15.0").as_deref(), Some("22.15.0"));
        assert_eq!(
            version("git version 2.49.0.windows.1").as_deref(),
            Some("2.49.0.1")
        );
    }
}
