mod fast_local;
mod runtimes;

pub(crate) use self::fast_local::{
    cargo_installed, cleanup_npm_staging_dirs, npm_prefix_in_user_profile,
    read_npm_installed_version, windows_npm_cli,
};
use self::{
    fast_local::{fast_cargo_inventory, fast_dotnet_inventory, fast_npm_inventory},
    runtimes::{PHASE1_RUNTIME_IDS, PHASE2_RUNTIME_IDS},
};
use crate::{
    inventory::{self, Package},
    model::{
        Command, Config, Php, Probe, Provider, Status, Tool, UNKNOWN, cmd, compare, status, version,
    },
    process::{self, Output, find},
    state::{Cached, Log, Store, hash},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use rayon::prelude::*;
use serde::Serialize;
use serde_json::Value;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
    },
    time::Duration,
};

struct Builtin {
    id: &'static str,
    name: &'static str,
    group: &'static str,
    npm: Option<&'static str>,
    winget: Option<&'static str>,
    github: Option<&'static str>,
    native_cmd: Option<&'static str>,
}

const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "claude",
        name: "Claude Code",
        group: "AI",
        npm: Some("@anthropic-ai/claude-code"),
        winget: Some("Anthropic.ClaudeCode"),
        github: None,
        native_cmd: Some("update"),
    },
    Builtin {
        id: "codex",
        name: "Codex CLI",
        group: "AI",
        npm: Some("@openai/codex"),
        winget: Some("OpenAI.Codex"),
        github: Some("openai/codex"),
        native_cmd: Some("update"),
    },
    Builtin {
        id: "copilot",
        name: "GitHub Copilot",
        group: "AI",
        npm: Some("@github/copilot"),
        winget: Some("GitHub.Copilot"),
        github: None,
        native_cmd: Some("update"),
    },
    Builtin {
        id: "agy",
        name: "Antigravity CLI",
        group: "AI",
        npm: None,
        winget: None,
        github: None,
        native_cmd: None,
    },
    Builtin {
        id: "gemini",
        name: "Gemini CLI",
        group: "AI",
        npm: Some("@google/gemini-cli"),
        winget: None,
        github: Some("google-gemini/gemini-cli"),
        native_cmd: None,
    },
    Builtin {
        id: "qwen",
        name: "Qwen Code",
        group: "AI",
        npm: Some("@qwen-code/qwen-code"),
        winget: None,
        github: Some("QwenLM/qwen-code"),
        native_cmd: None,
    },
    Builtin {
        id: "opencode",
        name: "OpenCode",
        group: "AI",
        npm: Some("opencode-ai"),
        winget: Some("SST.opencode"),
        github: Some("anomalyco/opencode"),
        native_cmd: Some("upgrade"),
    },
    Builtin {
        id: "herdr",
        name: "Herdr",
        group: "AI",
        npm: None,
        winget: None,
        github: Some("herdrdev/herdr"),
        native_cmd: Some("update"),
    },
    Builtin {
        id: "cline",
        name: "Cline CLI",
        group: "AI",
        npm: Some("cline"),
        winget: None,
        github: None,
        native_cmd: None,
    },
    Builtin {
        id: "amp",
        name: "Amp CLI",
        group: "AI",
        npm: Some("@sourcegraph/amp"),
        winget: None,
        github: None,
        native_cmd: Some("update"),
    },
    Builtin {
        id: "goose",
        name: "Goose",
        group: "AI",
        npm: None,
        winget: None,
        github: Some("block/goose"),
        native_cmd: Some("update"),
    },
    Builtin {
        id: "aider",
        name: "Aider",
        group: "AI",
        npm: None,
        winget: None,
        github: Some("Aider-AI/aider"),
        native_cmd: None,
    },
    Builtin {
        id: "kiro-cli",
        name: "Kiro CLI",
        group: "AI",
        npm: None,
        winget: None,
        github: None,
        native_cmd: Some("update"),
    },
    Builtin {
        id: "ollama",
        name: "Ollama",
        group: "AI",
        npm: None,
        winget: Some("Ollama.Ollama"),
        github: Some("ollama/ollama"),
        native_cmd: None,
    },
    Builtin {
        id: "lazygit",
        name: "Lazygit",
        group: "CLI",
        npm: None,
        winget: Some("JesseDuffield.lazygit"),
        github: None,
        native_cmd: None,
    },
    Builtin {
        id: "git",
        name: "Git",
        group: "CLI",
        npm: None,
        winget: Some("Git.Git"),
        github: None,
        native_cmd: None,
    },
    Builtin {
        id: "gh",
        name: "GitHub CLI",
        group: "CLI",
        npm: None,
        winget: Some("GitHub.cli"),
        github: None,
        native_cmd: None,
    },
];

#[derive(Debug, Default, Serialize)]
pub struct ScanResult {
    pub tools: Vec<Tool>,
    pub warnings: Vec<String>,
}

impl ScanResult {
    pub fn failed(&self) -> bool {
        !self.warnings.is_empty()
            || self
                .tools
                .iter()
                .any(|tool| tool.status == Status::CheckFailed)
    }
}

pub type PartialScanCallback<'a> = &'a (dyn Fn(&[Tool]) + Sync);

pub struct Scanner<'a> {
    pub config: &'a Config,
    pub store: &'a Store,
    pub cancel: &'a AtomicBool,
    pub log: &'a Log,
    pub refresh: bool,
    pub no_cache: bool,
    pub all_supported: bool,
    pub demo: bool,
    pub on_progress: Option<&'a (dyn Fn(&str) + Sync)>,
    pub on_partial: Option<PartialScanCallback<'a>>,
}

#[derive(Default)]
struct Inventory {
    manager: String,
    packages: Vec<Package>,
    prefix: Option<PathBuf>,
    registry_scope: String,
    public_registry: Option<String>,
    has_auth: bool,
    scoped_registries: BTreeSet<String>,
    winget: BTreeMap<String, (String, String)>,
}

enum Source<'a> {
    Builtin(&'a Builtin, Option<PathBuf>, Option<Result<String>>),
    Package(&'a Inventory, &'a Package),
    Custom(&'a crate::model::CustomTool, Option<PathBuf>),
    Runtime(&'static str),
}

impl Scanner<'_> {
    fn notify(&self, message: &str) {
        if let Some(cb) = self.on_progress {
            cb(message);
        }
    }

    pub fn scan(&self) -> Result<ScanResult> {
        if self.demo {
            return Ok(self.demo());
        }
        self.notify("Lập chỉ mục PATH…");
        process::invalidate_path_cache();
        let scan_threads = self.config.workers.clamp(6, 16);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(scan_threads)
            .build()?;
        let warnings = Mutex::new(Vec::new());
        let builtin_paths: Vec<(&Builtin, Option<PathBuf>)> = BUILTINS
            .iter()
            .map(|builtin| {
                let path = if self.config.disabled(builtin.id)
                    || self
                        .config
                        .custom_tools
                        .iter()
                        .any(|tool| tool.id == builtin.id)
                {
                    None
                } else {
                    find(builtin.id)
                };
                (builtin, path)
            })
            .collect();
        let need_winget = builtin_paths.iter().any(|(builtin, path)| {
            let Some(path) = path else {
                return false;
            };
            if builtin.winget.is_none() {
                return false;
            }
            let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
            let obviously_non_winget = norm.contains("\\scoop\\")
                || norm.contains("\\chocolatey\\")
                || (builtin.id == "codex"
                    && (norm.contains("\\openai\\codex\\bin\\")
                        || norm.contains("\\windowsapps\\openai.codex")))
                || (builtin.id == "copilot" && norm.contains("\\copilot-shim\\"));
            !obviously_non_winget
        }) || [
            "node", "python", "go", "java", "dotnet", "pwsh", "docker", "gcc", "clang", "cmake",
            "ruby", "zig",
        ]
        .iter()
        .any(|bin| find(bin).is_some());
        let provider_names: Vec<_> = self
            .config
            .providers
            .iter()
            .map(|provider| provider.name())
            .collect();
        let mut manager_candidates: Vec<&str> = Vec::with_capacity(2 + provider_names.len());
        manager_candidates.push("npm");
        if need_winget {
            manager_candidates.push("winget");
        }
        manager_candidates.extend(provider_names);
        let managers: Vec<_> = manager_candidates
            .into_iter()
            .filter(|manager| find(manager).is_some())
            .collect();
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(self.config.scan_timeout_seconds)))
            .timeout_connect(Some(Duration::from_secs(8)))
            .timeout_recv_response(Some(Duration::from_secs(15)))
            .user_agent(concat!("deguenv/", env!("CARGO_PKG_VERSION")))
            .tls_config(crate::process::tls())
            .build()
            .new_agent();
        let need_php = !self.config.disabled("php")
            && !self.config.custom_tools.iter().any(|tool| tool.id == "php")
            && self
                .config
                .php
                .as_ref()
                .is_none_or(|profile| profile.enabled)
            && (self.config.php.is_some() || find("php").is_some() || self.all_supported);
        self.notify(&format!("Đang quét {} nguồn gói & CLI…", managers.len()));
        let ((inventories, builtin_versions), (php_tool, phase1_runtimes)) = pool.install(|| {
            rayon::join(
                || {
                    rayon::join(
                        || {
                            managers
                                .par_iter()
                                .filter_map(|manager| match self.inventory(manager) {
                                    Ok(inventory) => Some(inventory),
                                    Err(error) => {
                                        warnings.lock().unwrap_or_else(|e| e.into_inner()).push(
                                            process::redact(&format!("{manager}: {error:#}")),
                                        );
                                        None
                                    }
                                })
                                .collect::<Vec<_>>()
                        },
                        || {
                            builtin_paths
                                .par_iter()
                                .map(|(builtin, path)| {
                                    path.as_ref().map(|_| {
                                        observe(
                                            &Probe::Command(cmd(&[builtin.id, "--version"])),
                                            self.config.scan_timeout_seconds,
                                            self.cancel,
                                        )
                                    })
                                })
                                .collect::<Vec<_>>()
                        },
                    )
                },
                || {
                    rayon::join(
                        || need_php.then(|| self.php()),
                        || {
                            PHASE1_RUNTIME_IDS
                                .par_iter()
                                .filter_map(|id| self.runtime(id, None, &agent))
                                .collect::<Vec<_>>()
                        },
                    )
                },
            )
        });
        let mut inputs = Vec::new();
        let npm = inventories
            .iter()
            .find(|inventory| inventory.manager == "npm");
        let winget = inventories
            .iter()
            .find(|inventory| inventory.manager == "winget");
        let mut consumed = BTreeSet::new();
        for ((builtin, path), probed) in builtin_paths.into_iter().zip(builtin_versions) {
            if self.config.disabled(builtin.id) {
                if let Some(name) = builtin.npm {
                    consumed.insert(name);
                }
                continue;
            }
            if self
                .config
                .custom_tools
                .iter()
                .any(|tool| tool.id == builtin.id)
            {
                continue;
            }
            if let Some(path) = path {
                if let Some(name) = builtin.npm
                    && npm.and_then(|npm| owning_npm(npm, name, &path)).is_some()
                {
                    consumed.insert(name);
                }
                inputs.push(Source::Builtin(builtin, Some(path), probed));
            } else if self.all_supported {
                inputs.push(Source::Builtin(builtin, None, None));
            }
        }
        for inventory in &inventories {
            let mut seen = BTreeSet::new();
            for package in &inventory.packages {
                let manager = inventory.manager.as_str();
                if !seen.insert(&package.name)
                    || self.config.disabled(&format!("{manager}:{}", package.name))
                    || inventory::application(&package.name)
                    || (manager == "npm"
                        && (!self.config.include_npm || consumed.contains(package.name.as_str())))
                    || (matches!(manager, "npm" | "pnpm")
                        && self.config.ignored_npm.contains(&package.name))
                    || (manager == "pnpm"
                        && package.name == "@pnpm/exe"
                        && inventory.packages.iter().any(|pkg| pkg.name == "pnpm"))
                {
                    continue;
                }
                inputs.push(Source::Package(inventory, package));
            }
        }
        for custom in &self.config.custom_tools {
            if !self.config.disabled(&custom.id) {
                let path = find(&custom.command);
                if path.is_some() || self.all_supported {
                    inputs.push(Source::Custom(custom, path));
                }
            }
        }
        for &runtime_id in PHASE2_RUNTIME_IDS {
            inputs.push(Source::Runtime(runtime_id));
        }
        if let Some(cb) = self.on_partial {
            let mut partial = phase1_runtimes.clone();
            if let Some(php) = &php_tool {
                partial.push(php.clone());
            }
            if !partial.is_empty() {
                cb(&partial);
            }
        }
        self.notify(&format!(
            "Đang đối chiếu phiên bản ({} nguồn)…",
            inputs.len() + phase1_runtimes.len() + usize::from(php_tool.is_some())
        ));
        let mut tools: Vec<_> = pool.install(|| {
            inputs
                .into_par_iter()
                .filter_map(|input| match input {
                    Source::Builtin(builtin, path, probed) => {
                        Some(self.builtin(builtin, path.as_deref(), probed, npm, winget, &agent))
                    }
                    Source::Package(inventory, package) => {
                        Some(self.package(inventory, package, &agent))
                    }
                    Source::Custom(custom, path) => Some(self.custom(custom, path.as_deref())),
                    Source::Runtime(id) => self.runtime(id, winget, &agent),
                })
                .collect()
        });
        tools.extend(phase1_runtimes);
        if let Some(php) = php_tool {
            tools.push(php);
        }
        tools.sort_by(|a, b| {
            a.group
                .cmp(&b.group)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let mut warnings = warnings.into_inner().unwrap_or_else(|e| e.into_inner());
        warnings.sort();
        Ok(ScanResult { tools, warnings })
    }

    fn run(&self, command: &[String]) -> Result<Output> {
        process::run(
            command,
            Duration::from_secs(self.config.scan_timeout_seconds),
            self.cancel,
            None,
            |_, _| {},
        )
    }

    fn inventory(&self, manager: &str) -> Result<Inventory> {
        let mut inventory = Inventory {
            manager: manager.into(),
            ..Inventory::default()
        };
        if manager == "npm"
            && let Some(fast) = fast_npm_inventory()
        {
            return Ok(fast);
        }
        if manager == "cargo"
            && let Some(fast) = fast_cargo_inventory()
        {
            return Ok(fast);
        }
        if manager == "dotnet"
            && let Some(fast) = fast_dotnet_inventory()
        {
            return Ok(fast);
        }
        if manager == "winget" {
            const WINGET_CACHE_KEY: &str = "inventory:winget";
            const WINGET_CACHE_TTL_SECS: i64 = 120;
            if !self.refresh
                && !self.no_cache
                && self.config.cache_ttl_seconds > 0
                && let Some((fetched_at, value)) = self.store.cache_json(WINGET_CACHE_KEY)
                && (0..WINGET_CACHE_TTL_SECS.min(self.config.cache_ttl_seconds as i64))
                    .contains(&(chrono::Utc::now().timestamp() - fetched_at))
                && let Ok(cached_map) =
                    serde_json::from_value::<BTreeMap<String, (String, String)>>(value)
            {
                inventory.winget = cached_map;
                return Ok(inventory);
            }
            let result = self.run(&cmd(&[
                "winget",
                "list",
                "--source",
                "winget",
                "--disable-interactivity",
                "--accept-source-agreements",
            ]))?;
            // APPINSTALLER_CLI_ERROR_NO_APPLICATIONS_FOUND is a valid empty inventory.
            if result.code != Some(0x8a150014_u32 as i32) {
                inventory.winget = parse_winget(result.checked()?);
            }
            if !self.no_cache
                && let Ok(value) = serde_json::to_value(&inventory.winget)
            {
                self.store.save_cache_json(
                    WINGET_CACHE_KEY,
                    chrono::Utc::now().timestamp(),
                    &value,
                );
            }
            return Ok(inventory);
        }
        let (output, node_config) = if matches!(manager, "npm" | "pnpm") {
            let (list, cfg) = rayon::join(
                || self.run(&inventory::inventory_command(manager)),
                || {
                    self.run(&cmd(&[manager, "config", "list", "--json"]))
                        .ok()
                        .and_then(|output| output.checked().ok().map(str::to_owned))
                },
            );
            (list?, cfg)
        } else {
            (self.run(&inventory::inventory_command(manager))?, None)
        };
        let text = if manager == "npm" && !output.stdout.trim().is_empty() {
            &output.stdout
        } else {
            output.checked()?
        };
        inventory.packages = inventory::parse(manager, text)?;
        if output.code != Some(0) && (manager != "npm" || inventory.packages.is_empty()) {
            output.checked()?;
        }
        let parsed_config = node_config
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')).ok());
        if manager == "npm" {
            inventory.prefix = parsed_config
                .as_ref()
                .and_then(|cfg| cfg.get("prefix").and_then(Value::as_str))
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| {
                    self.run(&cmd(&["npm", "prefix", "-g"]))
                        .ok()
                        .and_then(|result| result.checked().ok().map(str::trim).map(PathBuf::from))
                        .filter(|path| path.is_absolute())
                });
            if let Some(prefix) = &inventory.prefix {
                let root = if cfg!(windows) {
                    prefix.join("node_modules")
                } else {
                    prefix.join("lib/node_modules")
                };
                for package in &mut inventory.packages {
                    let folder = root.join(&package.name);
                    if fs::symlink_metadata(&folder).is_ok_and(|entry| entry.is_symlink()) {
                        package.local = true;
                    }
                    if let Ok(text) = fs::read_to_string(folder.join("package.json"))
                        && let Ok(value) = serde_json::from_str::<Value>(&text)
                    {
                        package.private |= value["private"].as_bool() == Some(true);
                    }
                }
            }
        }
        if matches!(manager, "npm" | "pnpm")
            && let Some(config) = node_config
        {
            let directory = env::current_dir()?;
            inventory.registry_scope =
                hash(format!("{manager}\n{}\n{config}", directory.display()));
            if let Some(map) = parsed_config.as_ref().and_then(Value::as_object) {
                let has_auth = map.keys().any(|key| {
                    let lower = key.to_ascii_lowercase();
                    lower.contains("_auth") || lower.contains("authtoken")
                });
                let has_proxy = map
                    .get("proxy")
                    .or_else(|| map.get("https-proxy"))
                    .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()));
                for key in map.keys() {
                    if let Some(scope) = key.strip_suffix(":registry") {
                        inventory
                            .scoped_registries
                            .insert(scope.to_ascii_lowercase());
                    }
                }
                inventory.has_auth = has_auth;
                if !has_proxy {
                    let registry = map
                        .get("registry")
                        .and_then(Value::as_str)
                        .unwrap_or("https://registry.npmjs.org/")
                        .trim_end_matches('/');
                    if registry.starts_with("https://") && !registry.contains('@') {
                        inventory.public_registry = Some(registry.to_owned());
                    }
                }
            }
        }
        Ok(inventory)
    }

    fn builtin(
        &self,
        builtin: &Builtin,
        resolved_path: Option<&Path>,
        probed_version: Option<Result<String>>,
        npm: Option<&Inventory>,
        winget: Option<&Inventory>,
        agent: &ureq::Agent,
    ) -> Tool {
        let mut tool = Tool::new(builtin.id, builtin.name, builtin.group, UNKNOWN);
        let Some(path) = resolved_path
            .map(Path::to_path_buf)
            .or_else(|| find(builtin.id))
        else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&[builtin.id, "--version"]));
        tool.verify = Some(probe.clone());
        let version_result = probed_version
            .unwrap_or_else(|| observe(&probe, self.config.scan_timeout_seconds, self.cancel));
        match version_result {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let normalized = path.to_string_lossy().replace('/', "\\").to_lowercase();
        if let (Some(npm), Some(name)) = (npm, builtin.npm)
            && let Some(package) = owning_npm(npm, name, &path)
        {
            if compare(&tool.current, &package.version) != Some(Ordering::Equal) {
                tool.detail = "Phiên bản CLI khác inventory npm; cần kiểm tra nguồn cài.".into();
                return tool;
            }
            return self.resolve_package(tool, npm, package, agent);
        }
        let owned_npm_shim = builtin.npm.is_some()
            && (normalized.ends_with(".cmd") || normalized.ends_with(".bat"))
            && fs::read_to_string(&path)
                .is_ok_and(|text| text.replace('\\', "/").contains(builtin.npm.unwrap()));
        let npm_prefix_unconfirmed =
            builtin.npm.is_some() && npm.is_none_or(|inventory| inventory.prefix.is_none());
        if owned_npm_shim || npm_prefix_unconfirmed && normalized.contains("\\npm\\") {
            tool.detail = "Chưa xác minh được inventory của npm shim đang chạy.".into();
            return tool;
        }
        if builtin.id == "codex"
            && (normalized.contains("\\openai\\codex\\bin\\")
                || normalized.contains("\\windowsapps\\openai.codex"))
        {
            if self.cli_has_subcommand("codex", &["update"]) {
                native(&mut tool, "update");
                tool.detail = "Codex CLI · trình cập nhật tích hợp (`codex update`).".into();
            } else {
                tool.manager = "Codex app".into();
                tool.status = Status::Managed;
                tool.detail = "CLI đi kèm ứng dụng Codex.".into();
            }
        } else if builtin.id == "copilot" && normalized.contains("\\copilot-shim\\") {
            native(&mut tool, "update");
        } else if normalized.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", builtin.id]));
        } else if normalized.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", builtin.id, "-y", "--no-progress"]),
            );
        } else if let Some(id) = builtin.winget
            && let Some((current, latest)) = winget.and_then(|source| source.winget.get(id))
            && matches_winget(builtin.id, &tool.current, current)
        {
            let command = cmd(&[
                "winget",
                "upgrade",
                "--id",
                id,
                "--exact",
                "--source",
                "winget",
                "--silent",
                "--disable-interactivity",
                "--accept-source-agreements",
                "--accept-package-agreements",
            ]);
            tool.pin = Some([command.as_slice(), &cmd(&["--version", "{version}"])].concat());
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest.clone_from(latest);
            tool.status = status(&tool.current, latest);
            tool.detail = format!("WinGet · {id}");
        } else if let Some(sub) = builtin.native_cmd {
            native(&mut tool, sub);
        } else if builtin.id == "agy" {
            tool.manager = "auto".into();
            tool.detail = "Antigravity có updater nền.".into();
            if let Ok(output) = self.run(&cmd(&["agy", "--help"]))
                && let Ok(help) = output.checked()
                && let Some(action) = help
                    .lines()
                    .filter(|line| line.starts_with(char::is_whitespace))
                    .filter_map(|line| line.split_whitespace().next())
                    .find(|arg| matches!(*arg, "update" | "--update"))
            {
                native(&mut tool, action);
            }
            if matches!(env::consts::OS, "windows" | "linux")
                && matches!(env::consts::ARCH, "x86_64" | "aarch64")
            {
                let os = if cfg!(windows) { "windows" } else { "linux" };
                let arch = if cfg!(target_arch = "aarch64") {
                    "arm64"
                } else {
                    "amd64"
                };
                let url = format!(
                    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/{os}_{arch}.json"
                );
                match self.metadata(&url, || {
                    let value = get_json(agent, &url)?;
                    let latest = value["version"]
                        .as_str()
                        .and_then(version)
                        .context("Manifest Antigravity thiếu phiên bản")?;
                    Ok((Some(latest.clone()), vec![latest]))
                }) {
                    Ok((metadata, stale)) => {
                        tool.metadata_stale = stale;
                        if let Some(latest) = metadata.latest {
                            tool.latest = latest;
                            if tool.update.is_some() {
                                tool.status = status(&tool.current, &tool.latest);
                            } else if compare(&tool.current, &tool.latest)
                                .is_some_and(|order| order != Ordering::Less)
                            {
                                tool.status = Status::Current;
                            }
                        }
                    }
                    Err(error) => return self.failed(tool, error),
                }
            }
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = "Chưa xác định được nguồn cài; có thể khai báo customTools.".into();
        }
        // Enrich native/standalone AI CLIs with exact upstream latest versions
        if tool.latest == UNKNOWN {
            if builtin.id == "herdr" {
                let url = "https://herdr.dev/latest.json";
                if let Ok((meta, stale)) = self.metadata(url, || {
                    let value = get_json(agent, url)?;
                    let latest = value["version"]
                        .as_str()
                        .and_then(version)
                        .context("Manifest Herdr thiếu phiên bản")?;
                    Ok((Some(latest.clone()), vec![latest]))
                }) {
                    tool.metadata_stale = stale;
                    if let Some(latest) = meta.latest {
                        apply_upstream_latest(&mut tool, latest);
                    }
                }
            }
            if builtin.id == "claude" {
                let gcs_url = "https://storage.googleapis.com/claude-code-dist-86c565f3-f756-42ad-8dfa-d59b1c096819/claude-code-releases/latest";
                if let Ok((meta, stale)) = self.metadata(gcs_url, || {
                    let mut response = agent.get(gcs_url).call()?;
                    let body = response
                        .body_mut()
                        .with_config()
                        .limit(64 * 1024)
                        .read_to_string()?;
                    let latest = version(body.trim())
                        .context("Claude Code release manifest thiếu phiên bản")?;
                    Ok((Some(latest.clone()), vec![latest]))
                }) {
                    tool.metadata_stale = stale;
                    if let Some(latest) = meta.latest {
                        apply_upstream_latest(&mut tool, latest);
                    }
                }
            }
            if tool.latest == UNKNOWN
                && let Some(pkg_name) = builtin.npm
            {
                let key = format!("builtin-npm:{pkg_name}");
                if let Ok((meta, stale)) = self.metadata(&key, || {
                    node_http_metadata(agent, "https://registry.npmjs.org", pkg_name, false)
                }) {
                    tool.metadata_stale = stale;
                    if let Some(latest) = meta.latest {
                        apply_upstream_latest(&mut tool, latest);
                    }
                }
            }
            if tool.latest == UNKNOWN
                && let Some(repo) = builtin.github
            {
                let url = format!("https://api.github.com/repos/{repo}/releases/latest");
                if let Ok((meta, stale)) = self.metadata(&url, || {
                    let value = get_json(agent, &url)?;
                    let tag = value["tag_name"]
                        .as_str()
                        .and_then(version)
                        .context("GitHub release thiếu tag_name")?;
                    Ok((Some(tag.clone()), vec![tag]))
                }) {
                    tool.metadata_stale = stale;
                    if let Some(latest) = meta.latest {
                        apply_upstream_latest(&mut tool, latest);
                    }
                }
            }
        }
        let versions = if tool.latest != UNKNOWN {
            vec![tool.latest.clone()]
        } else {
            Vec::new()
        };
        tool.apply_policy(&self.config.policy(&tool.id), versions);
        tool
    }

    fn cli_has_subcommand(&self, exe: &str, targets: &[&str]) -> bool {
        let Ok(output) = self.run(&cmd(&[exe, "--help"])) else {
            return false;
        };
        let Ok(help) = output.checked() else {
            return false;
        };
        help.lines()
            .filter(|line| line.starts_with(char::is_whitespace))
            .filter_map(|line| line.split_whitespace().next())
            .any(|token| targets.contains(&token))
    }

    fn package(&self, inventory: &Inventory, package: &Package, agent: &ureq::Agent) -> Tool {
        let provider = self
            .config
            .providers
            .iter()
            .copied()
            .find(|provider| provider.name() == inventory.manager);
        let group = provider.map_or("NPM", Provider::group);
        let id = format!("{}:{}", inventory.manager, package.name);
        let mut tool = Tool::new(&id, &package.name, group, &inventory.manager);
        tool.current.clone_from(&package.version);
        tool.path = find(package.executable.as_deref().unwrap_or(&package.name));
        self.resolve_package(tool, inventory, package, agent)
    }

    fn resolve_package(
        &self,
        mut tool: Tool,
        inventory: &Inventory,
        package: &Package,
        agent: &ureq::Agent,
    ) -> Tool {
        let manager = inventory.manager.as_str();
        tool.manager = manager.into();
        tool.resource = manager.into();
        if package.local
            || package.private
            || self.config.ignored_npm.contains(&package.name) && matches!(manager, "npm" | "pnpm")
        {
            tool.status = Status::Unavailable;
            tool.detail = "Gói local, private hoặc đã được bỏ qua trong cấu hình.".into();
            return tool;
        }
        if package.managed {
            tool.status = Status::Managed;
            tool.detail = "Gói được pin hoặc được cài từ nguồn riêng.".into();
            return tool;
        }
        if manager == "npm" && inventory.prefix.is_none() {
            return self.failed(tool, anyhow!("Chưa xác định được npm global prefix"));
        }
        let pnpm_self = manager == "pnpm" && inventory::pnpm_self(&package.name);
        tool.manager_update = pnpm_self || manager == "npm" && package.name == "npm";
        if pnpm_self {
            tool.path = find("pnpm");
            tool.verify = Some(Probe::Command(cmd(&["pnpm", "--version"])));
            match observe(
                tool.verify.as_ref().unwrap(),
                self.config.scan_timeout_seconds,
                self.cancel,
            ) {
                Ok(actual) => tool.current = actual,
                Err(error) => return self.failed(tool, error),
            }
        } else if tool.verify.is_none() {
            tool.verify = Some(Probe::Package {
                manager: manager.into(),
                name: package.name.clone(),
            });
        }
        let (update, pin, rollback) = inventory::commands(manager, package);
        tool.update = Some(update);
        tool.pin = pin;
        tool.rollback = rollback;
        let policy = self.config.policy(&tool.id);
        let result = match manager {
            "npm" | "pnpm" => {
                let name = if pnpm_self { "pnpm" } else { &package.name };
                let key = format!(
                    "{manager}:{}:{name}:{}",
                    inventory.registry_scope,
                    policy.restricts()
                );
                let scope_override = name
                    .split('/')
                    .next()
                    .filter(|part| part.starts_with('@'))
                    .is_some_and(|scope| {
                        inventory
                            .scoped_registries
                            .contains(&scope.to_ascii_lowercase())
                    });
                let direct_registry = (!scope_override)
                    .then_some(inventory.public_registry.as_deref())
                    .flatten();
                let fetch = || {
                    if let Some(registry) = direct_registry {
                        match node_http_metadata(agent, registry, name, policy.restricts()) {
                            Ok((Some(latest), versions)) => return Ok((Some(latest), versions)),
                            Ok((None, _)) if !inventory.has_auth => return Ok((None, Vec::new())),
                            _ => {}
                        }
                    }
                    self.node_metadata(manager, name, policy.restricts())
                };
                if inventory.registry_scope.is_empty() {
                    fetch().map(|(latest, versions)| (cached(latest, versions), false))
                } else {
                    self.metadata(&key, fetch)
                }
            }
            "brew" => Ok((
                cached(
                    package.latest.clone(),
                    package.latest.iter().cloned().collect(),
                ),
                false,
            )),
            _ => {
                let provider = self
                    .config
                    .providers
                    .iter()
                    .copied()
                    .find(|provider| provider.name() == manager)
                    .unwrap();
                let url = inventory::registry(provider, &package.name).unwrap();
                self.metadata(&url, || {
                    let response = get_json(agent, &url);
                    if response.as_ref().is_err_and(|error| {
                        error
                            .downcast_ref::<ureq::Error>()
                            .is_some_and(|err| matches!(err, ureq::Error::StatusCode(404)))
                    }) {
                        return Ok((None, Vec::new()));
                    }
                    let versions: Vec<_> = inventory::registry_versions(provider, &response?)?
                        .into_iter()
                        .filter(|candidate| {
                            semver::Version::parse(candidate).is_ok_and(|v| v.pre.is_empty())
                                || crate::model::numeric_version(candidate).is_some()
                        })
                        .collect();
                    let latest = versions
                        .iter()
                        .max_by(|a, b| compare(a, b).unwrap_or(Ordering::Equal))
                        .cloned();
                    Ok((latest, versions))
                })
            }
        };
        match result {
            Ok((entry, stale)) => {
                tool.metadata_stale = stale;
                if let Some(latest) = entry.latest {
                    tool.status = status(&tool.current, &latest);
                    tool.latest = latest;
                    tool.detail = format!("{manager} · {}", package.name);
                    if stale {
                        tool.detail.push_str(" · dữ liệu cache cũ");
                    }
                    tool.apply_policy(&policy, entry.versions);
                } else {
                    tool.status = Status::Unavailable;
                    tool.detail = "Nguồn cài chưa có phiên bản phù hợp.".into();
                }
                tool
            }
            Err(error) => self.failed(tool, error),
        }
    }

    fn node_metadata(
        &self,
        manager: &str,
        name: &str,
        history: bool,
    ) -> Result<(Option<String>, Vec<String>)> {
        let output = self.run(&cmd(&[manager, "view", name, "dist-tags.latest", "--json"]))?;
        let text = match output.checked() {
            Ok(value) => value.trim(),
            Err(_)
                if ["E404", "ETARGET", "ENOVERSIONS", "ERR_PNPM_FETCH_404"]
                    .iter()
                    .any(|code| output.stderr.contains(code) || output.stdout.contains(code)) =>
            {
                return Ok((None, Vec::new()));
            }
            Err(error) => return Err(error),
        };
        let Some(tag) = node_latest(text)? else {
            return Ok((None, Vec::new()));
        };
        let mut versions = vec![tag.clone()];
        if history {
            let output = self.run(&cmd(&[manager, "view", name, "versions", "--json"]))?;
            let value: Value = serde_json::from_str(output.checked()?)?;
            node_versions(&value, &mut versions);
        }
        Ok((Some(tag), versions))
    }

    fn metadata(
        &self,
        key: &str,
        request: impl FnOnce() -> Result<(Option<String>, Vec<String>)>,
    ) -> Result<(Cached, bool)> {
        ensure!(!self.cancel.load(AtomicOrdering::Relaxed), "Đã hủy");
        let previous = (!self.no_cache).then(|| self.store.cache(key)).flatten();
        if let Some(entry) = &previous
            && !self.refresh
            && self.config.cache_ttl_seconds > 0
            && (0..self.config.cache_ttl_seconds as i64)
                .contains(&(chrono::Utc::now().timestamp() - entry.fetched_at))
        {
            return Ok((entry.clone(), false));
        }
        match request() {
            Ok((latest, versions)) => {
                let entry = cached(latest, versions);
                if !self.no_cache {
                    self.store.save_cache(key, &entry);
                }
                Ok((entry, false))
            }
            Err(_)
                if self.config.cache_fallback
                    && previous.is_some()
                    && !self.cancel.load(AtomicOrdering::Relaxed) =>
            {
                Ok((previous.unwrap(), true))
            }
            Err(error) => Err(error),
        }
    }

    fn cached_json(&self, key: &str, request: impl FnOnce() -> Result<Value>) -> Result<Value> {
        ensure!(!self.cancel.load(AtomicOrdering::Relaxed), "Đã hủy");
        let previous = (!self.no_cache)
            .then(|| self.store.cache_json(key))
            .flatten();
        if let Some((fetched_at, value)) = &previous
            && !self.refresh
            && self.config.cache_ttl_seconds > 0
            && (0..self.config.cache_ttl_seconds as i64)
                .contains(&(chrono::Utc::now().timestamp() - *fetched_at))
        {
            return Ok(value.clone());
        }
        match request() {
            Ok(value) => {
                if !self.no_cache {
                    self.store
                        .save_cache_json(key, chrono::Utc::now().timestamp(), &value);
                }
                Ok(value)
            }
            Err(_)
                if self.config.cache_fallback
                    && previous.is_some()
                    && !self.cancel.load(AtomicOrdering::Relaxed) =>
            {
                Ok(previous.unwrap().1)
            }
            Err(error) => Err(error),
        }
    }

    fn custom(&self, custom: &crate::model::CustomTool, resolved_path: Option<&Path>) -> Tool {
        let mut tool = Tool::new(&custom.id, &custom.name, "CUSTOM", "custom");
        let Some(path) = resolved_path
            .map(Path::to_path_buf)
            .or_else(|| find(&custom.command))
        else {
            return missing(tool);
        };
        tool.path = Some(path);
        let probe = Probe::Command(
            custom
                .version_command
                .clone()
                .unwrap_or_else(|| cmd(&[&custom.command, "--version"])),
        );
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        tool.verify = Some(probe);
        if let Some(command) = &custom.latest_command {
            match self.run(command).and_then(|output| {
                version(output.checked()?).context("Lệnh latest không trả về phiên bản")
            }) {
                Ok(latest) => tool.latest = latest,
                Err(error) => return self.failed(tool, error),
            }
        }
        tool.status = status(&tool.current, &tool.latest);
        tool.resource = custom
            .resource
            .clone()
            .unwrap_or_else(|| format!("custom:{}", custom.id));
        tool.update = Some(custom.update_command.clone());
        tool.pin = custom.pin_command.clone();
        tool.rollback = custom.rollback_command.clone();
        tool.detail = "Lệnh tùy chỉnh từ cấu hình.".into();
        let versions = vec![tool.latest.clone()];
        tool.apply_policy(&self.config.policy(&tool.id), versions);
        tool
    }

    fn php(&self) -> Tool {
        let mut tool = Tool::new("php", "PHP", "CLI", "php-portable");
        let Some(executable) = self
            .config
            .php
            .as_ref()
            .map(|profile| profile.executable.clone())
            .or_else(|| find("php"))
        else {
            return missing(tool);
        };
        if find(&executable.to_string_lossy()).is_none() {
            tool.path = Some(executable);
            return missing(tool);
        }
        tool.path = Some(executable.clone());
        tool.resource = format!("php:{}", crate::php::path_key(&executable));
        if cfg!(windows)
            && let Some(profile) = &self.config.php
        {
            let agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(self.config.scan_timeout_seconds)))
                .timeout_connect(Some(Duration::from_secs(8)))
                .timeout_recv_response(Some(Duration::from_secs(15)))
                .max_redirects(0)
                .user_agent(concat!("deguenv/", env!("CARGO_PKG_VERSION")))
                .tls_config(crate::process::tls())
                .build()
                .new_agent();
            let history = self.store.transactions().unwrap_or_default();
            if let Err(error) = crate::php::discover(
                &mut tool,
                profile,
                self.config,
                &history,
                self.cancel,
                || {
                    self.cached_json(crate::php::METADATA, || {
                        get_json(&agent, crate::php::METADATA)
                            .context("Đọc danh mục phát hành PHP chính thức")
                    })
                },
            ) {
                tool.status = if tool.php.is_some() {
                    Status::CheckFailed
                } else {
                    Status::Held
                };
                tool.detail = process::redact(&format!("{error:#}"));
                let _ = self.log.entry(&tool.id, "warning", &tool.detail);
            }
            return tool;
        }
        match observe(
            &Probe::Command(cmd(&[&executable.to_string_lossy(), "-n", "--version"])),
            self.config.scan_timeout_seconds,
            self.cancel,
        ) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        tool.status = Status::Held;
        tool.detail = if cfg!(windows) {
            "Chưa ghim được runtime PHP. Quét lại để nhận diện PHP trong PATH."
        } else {
            "Adapter PHP portable sử dụng gói Windows chính thức."
        }
        .into();
        if let Some(ini) = self
            .config
            .php
            .as_ref()
            .and_then(|profile| profile.ini.as_ref())
        {
            tool.detail = format!("Runtime PHP · INI {}", ini.display());
        }
        tool
    }

    fn failed(&self, mut tool: Tool, error: anyhow::Error) -> Tool {
        tool.status = Status::CheckFailed;
        tool.detail = process::redact(&format!("{error:#}"));
        let _ = self.log.entry(&tool.id, "error", &tool.detail);
        tool
    }

    fn demo(&self) -> ScanResult {
        let mut tools = Vec::new();
        for (id, name, group, manager, current, latest) in [
            ("claude", "Claude Code", "CLI", "native", "2.1.3", UNKNOWN),
            ("codex", "Codex CLI", "CLI", "Codex app", "0.94.0", UNKNOWN),
            (
                "copilot",
                "GitHub Copilot",
                "CLI",
                "winget",
                "1.0.60",
                "1.0.91",
            ),
            ("agy", "Antigravity CLI", "CLI", "native", "1.3.1", "1.4.4"),
            ("git", "Git", "CLI", "winget", "2.49.0", "2.50.1"),
            ("gh", "GitHub CLI", "CLI", "winget", "2.71.0", "2.72.0"),
            ("herdr", "Herdr", "CLI", "native", "0.9.4", "0.9.5"),
            ("lazygit", "Lazygit", "CLI", "winget", "0.66.1", "0.67.0"),
            ("rust", "Rust", "RUNTIME", "rustup", "1.89.0", "1.90.0"),
            ("node", "Node.js", "RUNTIME", "volta", "22.14.0", "22.15.0"),
            (
                "npm:typescript",
                "typescript",
                "NPM",
                "npm",
                "5.8.2",
                "5.9.3",
            ),
            ("npm:prettier", "prettier", "NPM", "npm", "3.6.2", "3.6.2"),
            (
                "cargo:ripgrep",
                "ripgrep",
                "CARGO",
                "cargo",
                "14.1.1",
                "15.1.0",
            ),
            ("npm:pm2", "pm2", "NPM", "npm", "6.0.9", "6.0.13"),
            ("uv:ruff", "ruff", "PYTHON", "uv", "0.11.3", "0.11.13"),
            (
                "dotnet:dotnet-ef",
                "dotnet-ef",
                "DOTNET",
                "dotnet",
                "9.0.1",
                "9.0.5",
            ),
        ] {
            if self.config.disabled(id)
                || manager == "npm" && !self.config.include_npm
                || matches!(manager, "cargo" | "uv" | "dotnet")
                    && !self
                        .config
                        .providers
                        .iter()
                        .any(|provider| provider.name() == manager)
            {
                continue;
            }
            let mut tool = Tool::new(id, name, group, manager);
            tool.current = current.into();
            tool.latest = latest.into();
            tool.detail = match manager {
                "Codex app" => "Codex CLI được cập nhật qua ứng dụng Codex.",
                "winget" => "Cài qua Windows Package Manager.",
                "native" => "Updater tích hợp quản lý kênh phát hành của CLI.",
                _ => "Phiên bản được kiểm tra qua danh sách gói đã cài.",
            }
            .into();
            if manager != "Codex app" {
                tool.status = status(current, latest);
                tool.verify = Some(Probe::Command(cmd(&[name, "--version"])));
                if group == "RUNTIME" {
                    match manager {
                        "rustup" => tool.update = Some(cmd(&["rustup", "update", "stable"])),
                        "volta" => {
                            tool.update = Some(cmd(&["volta", "install", "node@lts"]));
                            tool.pin = Some(cmd(&["volta", "install", "node@{version}"]));
                            tool.rollback = tool.pin.clone();
                        }
                        _ => {}
                    }
                } else if group == "CLI" {
                    if manager == "winget" {
                        let package_id = BUILTINS
                            .iter()
                            .find(|builtin| builtin.id == id)
                            .and_then(|builtin| builtin.winget)
                            .unwrap_or(id);
                        tool.update = Some(cmd(&["winget", "upgrade", "--id", package_id]));
                        tool.pin = Some(cmd(&[
                            "winget",
                            "upgrade",
                            "--id",
                            package_id,
                            "--version",
                            "{version}",
                        ]));
                    } else {
                        tool.update = Some(cmd(&[id, "update"]));
                    }
                } else {
                    let (update, pin, rollback) = inventory::commands(
                        manager,
                        &Package {
                            name: name.into(),
                            ..Package::default()
                        },
                    );
                    tool.update = Some(update);
                    tool.pin = pin;
                    tool.rollback = rollback;
                }
            }
            tool.apply_policy(&self.config.policy(id), vec![latest.into()]);
            tools.push(tool);
        }
        if self.all_supported {
            for builtin in BUILTINS {
                if !self.config.disabled(builtin.id)
                    && !tools.iter().any(|tool| tool.id == builtin.id)
                {
                    tools.push(missing(Tool::new(
                        builtin.id,
                        builtin.name,
                        builtin.group,
                        UNKNOWN,
                    )));
                }
            }
        }
        if !self.config.disabled("php")
            && self
                .config
                .php
                .as_ref()
                .is_none_or(|profile| profile.enabled)
            && !tools.iter().any(|tool| tool.id == "php")
        {
            tools.insert(5.min(tools.len()), crate::php::demo_tool());
        }
        ScanResult {
            tools,
            warnings: Vec::new(),
        }
    }
}

fn missing(mut tool: Tool) -> Tool {
    tool.status = Status::Missing;
    tool.detail = "Không tìm thấy executable.".into();
    tool
}

fn cached(latest: Option<String>, versions: Vec<String>) -> Cached {
    Cached {
        fetched_at: chrono::Utc::now().timestamp(),
        latest,
        versions,
    }
}

fn apply_upstream_latest(tool: &mut Tool, latest: String) {
    tool.latest = latest;
    if tool.update.is_some() {
        tool.status = status(&tool.current, &tool.latest);
    } else if compare(&tool.current, &tool.latest).is_some_and(|ord| ord != Ordering::Less) {
        tool.status = Status::Current;
    }
}

fn ready(tool: &mut Tool, manager: &str, command: Command) {
    tool.manager = manager.into();
    tool.resource = manager.into();
    tool.update = Some(command);
    tool.status = Status::Ready;
    tool.detail = "Updater sẽ kiểm tra phiên bản theo kênh đang cài.".into();
}

fn native(tool: &mut Tool, arg: &str) {
    let id = tool.id.clone();
    ready(tool, "native", cmd(&[&id, arg]));
    tool.resource = format!("native:{id}");
}

fn get_json(agent: &ureq::Agent, url: &str) -> Result<Value> {
    let mut response = agent.get(url).header("Accept", "application/json").call()?;
    Ok(response
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_json()?)
}

fn node_http_metadata(
    agent: &ureq::Agent,
    registry: &str,
    name: &str,
    history: bool,
) -> Result<(Option<String>, Vec<String>)> {
    if !history && !name.contains('/') {
        let url = format!("{registry}/{name}/latest");
        let response = agent.get(&url).header("Accept", "application/json").call();
        if response
            .as_ref()
            .is_err_and(|err| matches!(err, ureq::Error::StatusCode(404)))
        {
            return Ok((None, Vec::new()));
        }
        let value: Value = response?
            .body_mut()
            .with_config()
            .limit(4 * 1024 * 1024)
            .read_json()?;
        let latest = value
            .get("version")
            .and_then(Value::as_str)
            .map(|tag| tag.trim_start_matches('v'))
            .filter(|tag| semver::Version::parse(tag).is_ok())
            .context("Registry npm thiếu version hợp lệ")?
            .to_owned();
        return Ok((Some(latest.clone()), vec![latest]));
    }
    let encoded = name.replace('/', "%2F");
    let url = format!("{registry}/{encoded}");
    let response = agent
        .get(&url)
        .header("Accept", "application/vnd.npm.install-v1+json")
        .call();
    if response
        .as_ref()
        .is_err_and(|err| matches!(err, ureq::Error::StatusCode(404)))
    {
        return Ok((None, Vec::new()));
    }
    let value: Value = response?
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_json()?;
    let Some(latest) = value
        .get("dist-tags")
        .and_then(|tags| tags.get("latest"))
        .and_then(Value::as_str)
        .map(|tag| tag.trim_start_matches('v'))
        .filter(|tag| semver::Version::parse(tag).is_ok())
        .map(str::to_owned)
    else {
        return Ok((None, Vec::new()));
    };
    let mut versions = vec![latest.clone()];
    if history && let Some(map) = value.get("versions").and_then(Value::as_object) {
        for key in map.keys() {
            let tag = key.trim_start_matches('v');
            if semver::Version::parse(tag).is_ok() {
                versions.push(tag.to_owned());
            }
        }
    }
    Ok((Some(latest), versions))
}

fn owning_npm<'a>(npm: &'a Inventory, name: &str, path: &Path) -> Option<&'a Package> {
    let prefix = npm.prefix.as_ref()?;
    let real = path.canonicalize().ok();
    let contains = |path: &Path| {
        if cfg!(windows) {
            let clean = |path: &Path| {
                path.to_string_lossy()
                    .replace('/', "\\")
                    .trim_start_matches(r"\\?\")
                    .to_lowercase()
            };
            clean(path).starts_with(&format!("{}\\", clean(prefix).trim_end_matches('\\')))
        } else {
            path.starts_with(prefix.join("bin"))
                || path.starts_with(prefix.join("lib/node_modules"))
        }
    };
    if contains(path) || real.as_deref().is_some_and(contains) {
        npm.packages.iter().find(|package| package.name == name)
    } else {
        None
    }
}

fn parse_winget_id(output: &str, id: &str) -> Option<(String, String)> {
    for line in output.split(['\r', '\n']) {
        let mut fields = line
            .split_whitespace()
            .skip_while(|field| !field.eq_ignore_ascii_case(id));
        if fields.next().is_none() {
            continue;
        }
        let Some(current) = fields.next().and_then(version) else {
            continue;
        };
        let latest = fields
            .next()
            .and_then(version)
            .unwrap_or_else(|| current.clone());
        return Some((current, latest));
    }
    None
}

fn parse_winget(output: &str) -> BTreeMap<String, (String, String)> {
    let mut found = BTreeMap::new();
    let extra = [
        "OpenJS.NodeJS",
        "OpenJS.NodeJS.LTS",
        "GoLang.Go",
        "Microsoft.PowerShell",
        "Docker.DockerDesktop",
        "LLVM.LLVM",
        "Kitware.CMake",
        "BrechtSanders.WinLibs.POSIX.UCRT",
        "zig.zig",
        "Python.Python.3.12",
        "Python.Python.3.13",
        "Python.Python.3.14",
        "Python.Python.3.15",
        "EclipseAdoptium.Temurin.17.JDK",
        "EclipseAdoptium.Temurin.21.JDK",
        "EclipseAdoptium.Temurin.25.JDK",
        "Microsoft.OpenJDK.21",
        "Microsoft.DotNet.SDK.8",
        "Microsoft.DotNet.SDK.9",
        "Microsoft.DotNet.SDK.10",
        "Microsoft.DotNet.SDK.11",
        "RubyInstallerTeam.RubyWithDevKit.3.3",
        "RubyInstallerTeam.RubyWithDevKit.3.4",
    ];
    for id in BUILTINS.iter().filter_map(|tool| tool.winget).chain(extra) {
        if let Some(pair) = parse_winget_id(output, id) {
            found.insert(id.into(), pair);
        }
    }
    found
}

pub fn matches_winget(tool_id: &str, observed: &str, package: &str) -> bool {
    if compare(observed, package) == Some(Ordering::Equal) {
        return true;
    }
    tool_id == "git"
        && package.split('.').count() == 3
        && observed.split('.').count() == 4
        && crate::model::numeric_version(observed)
            .zip(crate::model::numeric_version(package))
            .is_some_and(|(observed, package)| observed[..3] == package[..3])
}

fn node_latest(text: &str) -> Result<Option<String>> {
    if text.is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    let value = match value.as_array().map(Vec::as_slice) {
        Some([]) => return Ok(None),
        Some([tag]) => tag,
        _ => &value,
    };
    if value.is_null() || value.as_str() == Some("") {
        return Ok(None);
    }
    let tag = value
        .as_str()
        .context("dist-tags.latest không phải phiên bản")?
        .trim_start_matches('v');
    ensure!(
        semver::Version::parse(tag).is_ok(),
        "dist-tags.latest không phải SemVer"
    );
    Ok(Some(tag.into()))
}

fn node_versions(value: &Value, versions: &mut Vec<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| node_versions(item, versions)),
        Value::String(tag) => {
            let tag = tag.trim_start_matches('v');
            if semver::Version::parse(tag).is_ok() {
                versions.push(tag.into());
            }
        }
        _ => {}
    }
}

pub fn observe(probe: &Probe, timeout: u64, cancel: &AtomicBool) -> Result<String> {
    let timeout = Duration::from_secs(timeout);
    match probe {
        Probe::Command(command) => {
            let pnpm_version = command == &cmd(&["pnpm", "--version"]);
            let temporary = pnpm_version.then(tempfile::tempdir).transpose()?;
            let output = process::run(
                command,
                timeout,
                cancel,
                temporary.as_ref().map(|dir| dir.path()),
                |_, _| {},
            )?;
            version(output.checked()?).context("Không đọc được phiên bản đang cài")
        }
        Probe::Package { manager, name } => {
            if manager == "npm"
                && let Some(ver) = read_npm_installed_version(name)
            {
                return Ok(ver);
            }
            if manager == "winget" {
                let command = cmd(&[
                    "winget",
                    "list",
                    "--id",
                    name,
                    "--exact",
                    "--source",
                    "winget",
                    "--disable-interactivity",
                    "--accept-source-agreements",
                ]);
                let output = process::run(&command, timeout, cancel, None, |_, _| {})?;
                let text = output.checked()?;
                return parse_winget_id(text, name)
                    .map(|(current, _)| current)
                    .with_context(|| format!("WinGet không tìm thấy {name}"));
            }
            let command = if manager == "npm" {
                cmd(&["npm", "list", "-g", name, "--depth=0", "--json"])
            } else {
                inventory::inventory_command(manager)
            };
            let isolated = matches!(manager.as_str(), "npm" | "pnpm")
                .then(tempfile::tempdir)
                .transpose()?;
            let output = process::run(
                &command,
                timeout,
                cancel,
                isolated.as_ref().map(|dir| dir.path()),
                |_, _| {},
            )?;
            let text = if manager == "npm" && !output.stdout.trim().is_empty() {
                &output.stdout
            } else {
                output.checked()?
            };
            let packages = inventory::parse(manager, text)?;
            packages
                .into_iter()
                .find(|pkg| &pkg.name == name)
                .map(|pkg| pkg.version)
                .with_context(|| format!("Inventory {manager} không có {name}"))
        }
    }
}

pub fn locate_php(input: &str, timeout: u64, cancel: &AtomicBool) -> Result<Php> {
    let input = input.trim().trim_matches('"');
    let input = expand_php_path(input);
    let path = PathBuf::from(&input);
    let program = if input.eq_ignore_ascii_case("auto") {
        find("php").context("Không tìm thấy PHP trong PATH")?
    } else if path.is_dir() {
        let executable = path.join(if cfg!(windows) { "php.exe" } else { "php" });
        find(&executable.to_string_lossy()).context("Thư mục không chứa PHP")?
    } else {
        find(&path.to_string_lossy()).context("Không tìm thấy executable PHP")?
    };
    let result = process::run(
        &cmd(&[&program.to_string_lossy(), "-n", "-r", "echo PHP_BINARY;"]),
        Duration::from_secs(timeout),
        cancel,
        None,
        |_, _| {},
    )?;
    let executable = PathBuf::from(result.checked()?.trim());
    if !executable.is_absolute() || !executable.is_file() {
        bail!("PHP_BINARY không trả về executable hợp lệ");
    }
    Ok(Php {
        enabled: true,
        ini: php_ini(&executable, timeout, cancel)?,
        executable,
        source: "portable".into(),
        required_extensions: Vec::new(),
        extra_files: Vec::new(),
        extra: BTreeMap::new(),
    })
}

pub fn php_ini(executable: &Path, timeout: u64, cancel: &AtomicBool) -> Result<Option<PathBuf>> {
    let result = process::run(
        &cmd(&[&executable.to_string_lossy(), "--ini"]),
        Duration::from_secs(timeout),
        cancel,
        None,
        |_, _| {},
    )?;
    Ok(result.checked()?.lines().find_map(|line| {
        let path = PathBuf::from(
            line.trim_start()
                .strip_prefix("Loaded Configuration File:")?
                .trim()
                .trim_matches('"'),
        );
        (path.is_absolute() && path.is_file()).then_some(path)
    }))
}

pub fn expand_php_path(input: &str) -> String {
    static ENV: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"%([A-Za-z_][A-Za-z0-9_]*)%").unwrap());
    let expanded = ENV.replace_all(
        input.trim().trim_matches('"'),
        |parts: &regex::Captures<'_>| env::var(&parts[1]).unwrap_or_else(|_| parts[0].to_owned()),
    );
    if let Some(path) = expanded
        .strip_prefix("~/")
        .or_else(|| expanded.strip_prefix("~\\"))
        && let Some(home) = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME"))
    {
        return PathBuf::from(home)
            .join(path)
            .to_string_lossy()
            .into_owned();
    }
    expanded.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn npm_tags_accept_npm_array_and_pnpm_string() {
        assert_eq!(
            node_latest(r#"["3.10.3"]"#).unwrap().as_deref(),
            Some("3.10.3")
        );
        assert_eq!(
            node_latest(r#""12.29.0""#).unwrap().as_deref(),
            Some("12.29.0")
        );
        assert!(node_latest("[]").unwrap().is_none());
        assert!(node_latest(r#"["1.0.0", "2.0.0"]"#).is_err());
    }

    #[test]
    fn winget_git_package_may_omit_windows_revision() {
        let inventory = parse_winget("Git  Git.Git  2.56.1  2.56.1.2  winget");
        let (current, latest) = &inventory["Git.Git"];
        let cli = version("git version 2.56.1.windows.1").unwrap();
        assert!(matches_winget("git", &cli, current));
        assert!(!matches_winget("git", &cli, latest));
        let node_parsed = parse_winget(
            "Name    Id            Version Available Source\n----------------------------------------------\nNode.js OpenJS.NodeJS 26.8.1  26.12.1   winget\n",
        );
        assert_eq!(
            node_parsed.get("OpenJS.NodeJS"),
            Some(&("26.8.1".into(), "26.12.1".into()))
        );
    }

    #[test]
    fn runtime_manifest_parsers_extract_stable_versions() {
        let rust_toml = r#"
manifest-version = "2"
[pkg.cargo]
version = "1.90.0 (abc)"
[pkg.rustc]
version = "1.90.0 (1159e78c4 2025-09-14)"
"#;
        assert_eq!(
            runtimes::parse_rust_stable_toml(rust_toml).as_deref(),
            Some("1.90.0")
        );

        let node_json = serde_json::json!([
            { "version": "v24.1.0", "lts": false },
            { "version": "v22.15.0", "lts": "Jod" },
            { "version": "v22.14.0", "lts": "Jod" }
        ]);
        let (lts, versions) = runtimes::parse_node_lts(&node_json).unwrap();
        assert_eq!(lts, "22.15.0");
        assert_eq!(versions, vec!["24.1.0", "22.15.0", "22.14.0"]);

        let py_json = serde_json::json!([
            { "cycle": "3.13", "latest": "3.13.3" },
            { "cycle": "3.12", "latest": "3.12.10" }
        ]);
        let (py_latest, py_versions) = runtimes::parse_python_releases(&py_json).unwrap();
        assert_eq!(py_latest, "3.13.3");
        assert_eq!(py_versions, vec!["3.13.3", "3.12.10"]);

        let go_json = serde_json::json!([
            { "version": "go1.24.2", "stable": true },
            { "version": "go1.25rc1", "stable": false },
            { "version": "go1.23.8", "stable": true }
        ]);
        let (go_latest, go_versions) = runtimes::parse_go_releases(&go_json).unwrap();
        assert_eq!(go_latest, "1.24.2");
        assert_eq!(go_versions, vec!["1.24.2", "1.23.8"]);

        let composer_json = serde_json::json!({
            "stable": [
                { "version": "2.11.4", "lts": false },
                { "version": "2.2.34", "lts": true }
            ]
        });
        let (composer_latest, composer_versions) =
            runtimes::parse_composer_versions(&composer_json).unwrap();
        assert_eq!(composer_latest, "2.11.4");
        assert_eq!(composer_versions, vec!["2.11.4", "2.2.34"]);

        let dotnet_json = serde_json::json!({
            "releases-index": [
                { "channel-version": "11.0", "latest-sdk": "11.0.101" },
                { "channel-version": "10.0", "latest-sdk": "10.0.405" }
            ]
        });
        let (dotnet_latest, dotnet_versions) =
            runtimes::parse_dotnet_sdk_releases(&dotnet_json).unwrap();
        assert_eq!(dotnet_latest, "11.0.101");
        assert_eq!(dotnet_versions, vec!["11.0.101", "10.0.405"]);

        let zig_json = serde_json::json!({
            "master": { "version": "0.15.0-dev" },
            "0.14.0": { "date": "2025-03-04" },
            "0.13.0": { "date": "2024-06-07" }
        });
        let (zig_latest, zig_versions) = runtimes::parse_zig_releases(&zig_json).unwrap();
        assert_eq!(zig_latest, "0.14.0");
        assert_eq!(zig_versions, vec!["0.14.0", "0.13.0"]);

        assert_eq!(
            runtimes::parse_pacman_version(
                "Name            : mingw-w64-ucrt-x86_64-gcc\nVersion         : 16.1.0-3\n"
            )
            .as_deref(),
            Some("16.1.0")
        );
    }

    #[test]
    fn fast_local_npm_and_cargo_parsers_read_filesystem_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let nm = dir.path().join("node_modules");
        fs::create_dir_all(nm.join("pm2")).unwrap();
        fs::write(
            nm.join("pm2/package.json"),
            r#"{"name":"pm2","version":"6.0.9","bin":{"pm2":"bin/pm2"}}"#,
        )
        .unwrap();
        fs::create_dir_all(nm.join("@scope/private-cli")).unwrap();
        fs::write(
            nm.join("@scope/private-cli/package.json"),
            r#"{"name":"@scope/private-cli","version":"1.0.0","private":true}"#,
        )
        .unwrap();
        let pkgs = fast_local::read_npm_root(&nm).unwrap();
        let pm2 = pkgs.iter().find(|p| p.name == "pm2").unwrap();
        assert_eq!(pm2.version, "6.0.9");
        assert_eq!(pm2.executable.as_deref(), Some("pm2"));
        assert!(!pm2.private);
        let priv_pkg = pkgs
            .iter()
            .find(|p| p.name == "@scope/private-cli")
            .unwrap();
        assert!(priv_pkg.private);

        fs::create_dir_all(nm.join(".pm2-a1b2c3d4")).unwrap();
        fs::create_dir_all(nm.join(".other-12345678")).unwrap();
        fs::create_dir_all(nm.join("@scope/.private-cli-deadbeef")).unwrap();
        assert_eq!(fast_local::cleanup_npm_staging_dirs_in(&nm, "pm2"), 1);
        assert!(!nm.join(".pm2-a1b2c3d4").exists());
        assert!(nm.join("pm2").exists());
        assert!(nm.join(".other-12345678").exists());
        assert_eq!(
            fast_local::cleanup_npm_staging_dirs_in(&nm, "@scope/private-cli"),
            1
        );
        assert!(!nm.join("@scope/.private-cli-deadbeef").exists());
        assert!(nm.join("@scope/private-cli").exists());

        let crates2 = dir.path().join(".crates2.json");
        fs::write(
            &crates2,
            r#"{"installs":{
                "ripgrep 14.1.1 (registry+https://github.com/rust-lang/crates.io-index)":{"bins":["rg.exe"]},
                "localtool 0.1.0 (path+file:///tmp/local)":{"bins":["localtool"]}
            }}"#,
        )
        .unwrap();
        let crates = fast_local::parse_crates2(&crates2).unwrap();
        let rg = crates.iter().find(|p| p.name == "ripgrep").unwrap();
        assert_eq!(rg.version, "14.1.1");
        assert_eq!(rg.executable.as_deref(), Some("rg"));
        assert!(!rg.managed);
        let local = crates.iter().find(|p| p.name == "localtool").unwrap();
        assert!(local.managed);

        let dotnet_store = dir.path().join(".dotnet/tools/.store");
        fs::create_dir_all(dotnet_store.join(".stage")).unwrap();
        let pkg_ver = dotnet_store.join("dotnet-ef/9.0.4");
        fs::create_dir_all(pkg_ver.join("dotnet-ef/9.0.4/tools/net9.0/any")).unwrap();
        fs::write(pkg_ver.join("project.assets.json"), "{}").unwrap();
        fs::write(
            pkg_ver.join("dotnet-ef/9.0.4/tools/net9.0/any/DotnetToolSettings.xml"),
            r#"<DotNetCliTool Version="1"><Commands><Command Name="dotnet-ef" EntryPoint="dotnet-ef.dll" Runner="dotnet" /></Commands></DotNetCliTool>"#,
        )
        .unwrap();
        let dotnet_pkgs = fast_local::read_dotnet_store(&dotnet_store).unwrap();
        assert_eq!(dotnet_pkgs.len(), 1);
        assert_eq!(dotnet_pkgs[0].name, "dotnet-ef");
        assert_eq!(dotnet_pkgs[0].version, "9.0.4");
        assert_eq!(dotnet_pkgs[0].executable.as_deref(), Some("dotnet-ef"));
    }
}
