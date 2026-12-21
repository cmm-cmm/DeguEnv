use super::{Inventory, Scanner, get_json, missing, observe, ready};
use crate::{
    model::{Probe, Status, Tool, UNKNOWN, cmd, compare, status, version},
    process::{find, find_all},
};
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::Value;
use std::{cmp::Ordering, collections::HashSet, path::PathBuf};

#[derive(Deserialize)]
struct NodeDistEntry {
    version: String,
    #[serde(default)]
    lts: Value,
}

/// Runtimes that never consult WinGet inventory and can run in Phase 1 alongside
/// package-manager inventories and builtin version probes.
pub(super) const PHASE1_RUNTIME_IDS: &[&str] = &["rust", "bun", "deno", "composer", "flutter"];

/// Runtimes that may use WinGet inventory once Phase 1 completes.
pub(super) const PHASE2_RUNTIME_IDS: &[&str] = &[
    "node",
    "python",
    "go",
    "java",
    "dotnet-sdk",
    "pwsh",
    "docker",
    "ruby",
    "zig",
    "gcc",
    "clang",
    "cmake",
];

impl Scanner<'_> {
    pub(super) fn runtime(
        &self,
        id: &str,
        winget: Option<&Inventory>,
        agent: &ureq::Agent,
    ) -> Option<Tool> {
        if self.config.disabled(id) || self.config.custom_tools.iter().any(|tool| tool.id == id) {
            return None;
        }
        let tool = match id {
            "rust" => self.runtime_rust(agent),
            "node" => self.runtime_node(winget, agent),
            "python" => self.runtime_python(winget, agent),
            "go" => self.runtime_go(winget, agent),
            "bun" => self.runtime_bun(agent),
            "deno" => self.runtime_deno(agent),
            "composer" => self.runtime_composer(agent),
            "java" => self.runtime_java(winget, agent),
            "dotnet-sdk" => self.runtime_dotnet_sdk(winget, agent),
            "pwsh" => self.runtime_pwsh(winget, agent),
            "docker" => self.runtime_docker(winget, agent),
            "flutter" => self.runtime_flutter(),
            "ruby" => self.runtime_ruby(winget, agent),
            "zig" => self.runtime_zig(winget, agent),
            "gcc" => self.runtime_gcc(winget),
            "clang" => self.runtime_clang(winget, agent),
            "cmake" => self.runtime_cmake(winget, agent),
            _ => return None,
        };
        if tool.status == Status::Missing && !self.all_supported {
            return None;
        }
        Some(tool)
    }

    fn runtime_rust(&self, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("rust", "Rust", "RUNTIME", "rustup");
        let Some(rustc_path) = find("rustc") else {
            return missing(tool);
        };
        tool.path = Some(rustc_path);
        let probe = Probe::Command(cmd(&["rustc", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        if find("rustup").is_some() {
            ready(&mut tool, "rustup", cmd(&["rustup", "update", "stable"]));
            tool.detail = "Toolchain quản lý bởi rustup (stable).".into();
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = "Rust cài độc lập ngoài rustup.".into();
        }
        let url = "https://static.rust-lang.org/dist/channel-rust-stable.toml";
        match self.metadata(url, || {
            let text = get_text(agent, url)?;
            let latest = parse_rust_stable_toml(&text)
                .context("Không tìm thấy phiên bản Rust stable trong channel manifest")?;
            Ok((Some(latest.clone()), vec![latest]))
        }) {
            Ok((meta, stale)) => {
                tool.metadata_stale = stale;
                if let Some(latest) = meta.latest {
                    tool.latest = latest;
                    if tool.update.is_some() {
                        tool.status = status(&tool.current, &tool.latest);
                    } else if compare(&tool.current, &tool.latest)
                        .is_some_and(|ord| ord != Ordering::Less)
                    {
                        tool.status = Status::Current;
                    }
                }
            }
            Err(_) => {
                // Keep rustup CHECK+UPD if manifest fetch fails transiently
            }
        }
        let versions = vec![tool.latest.clone()];
        tool.apply_policy(&self.config.policy(&tool.id), versions);
        tool
    }

    fn runtime_node(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("node", "Node.js", "RUNTIME", UNKNOWN);
        let Some(path) = find("node") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["node", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let winget_node = winget.and_then(|w| {
            w.winget
                .get("OpenJS.NodeJS")
                .map(|pair| ("OpenJS.NodeJS", pair))
                .or_else(|| {
                    w.winget
                        .get("OpenJS.NodeJS.LTS")
                        .map(|pair| ("OpenJS.NodeJS.LTS", pair))
                })
        });
        let mut winget_latest: Option<String> = None;
        if norm.contains("\\volta\\") && find("volta").is_some() {
            ready(&mut tool, "volta", cmd(&["volta", "install", "node@lts"]));
            tool.pin = Some(cmd(&["volta", "install", "node@{version}"]));
            tool.rollback = tool.pin.clone();
            tool.detail = "Node.js quản lý bởi Volta.".into();
        } else if norm.contains("\\fnm") && find("fnm").is_some() {
            ready(&mut tool, "fnm", cmd(&["fnm", "install", "--lts"]));
            tool.pin = Some(cmd(&["fnm", "install", "{version}"]));
            tool.detail = "Node.js quản lý bởi fnm.".into();
        } else if norm.contains("\\scoop\\") && find("scoop").is_some() {
            let pkg = if norm.contains("\\nodejs-lts\\") {
                "nodejs-lts"
            } else {
                "nodejs"
            };
            ready(&mut tool, "scoop", cmd(&["scoop", "update", pkg]));
            tool.detail = format!("Node.js cài qua Scoop ({pkg}).");
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "nodejs-lts", "-y", "--no-progress"]),
            );
            tool.detail = "Node.js cài qua Chocolatey.".into();
        } else if let Some((pkg_id, (_, latest))) = winget_node {
            let command = cmd(&[
                "winget",
                "upgrade",
                "--id",
                pkg_id,
                "--exact",
                "--source",
                "winget",
                "--silent",
                "--disable-interactivity",
                "--accept-source-agreements",
                "--accept-package-agreements",
            ]);
            tool.pin = Some([command.as_slice(), &cmd(&["--version", "{version}"])].concat());
            tool.rollback = tool.pin.clone();
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest = latest.clone();
            tool.status = status(&tool.current, &tool.latest);
            winget_latest = Some(latest.clone());
            tool.detail = format!("Node.js · WinGet ({pkg_id}).");
        } else {
            tool.manager = if norm.contains("\\nvm") {
                "nvm".into()
            } else {
                "system".into()
            };
            tool.status = Status::Managed;
            tool.detail = "Node.js cài đặt trực tiếp hoặc qua nvm.".into();
        }
        if let Some(latest) = winget_latest {
            tool.apply_policy(&self.config.policy(&tool.id), vec![latest]);
            return tool;
        }
        let url = "https://nodejs.org/dist/index.json";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let mut response = agent.get(url).header("Accept", "application/json").call()?;
            let entries: Vec<NodeDistEntry> = response
                .body_mut()
                .with_config()
                .limit(16 * 1024 * 1024)
                .read_json()?;
            let (latest, versions) = parse_node_lts_entries(&entries)
                .context("Không đọc được danh sách phiên bản LTS từ nodejs.org")?;
            Ok((Some(latest), versions))
        }) {
            tool.metadata_stale = stale;
            if let Some(latest) = meta.latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_python(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("python", "Python", "RUNTIME", UNKNOWN);
        let names: &[&str] = if cfg!(windows) {
            &["python", "python3"]
        } else {
            &["python3", "python"]
        };
        let mut candidates: Vec<(&str, PathBuf)> = Vec::new();
        let mut seen = HashSet::new();
        for &name in names {
            for candidate in find_all(name) {
                let key = candidate.to_string_lossy().to_lowercase();
                if seen.insert(key) {
                    candidates.push((name, candidate));
                }
            }
        }
        if candidates.is_empty()
            && cfg!(windows)
            && let Some(py_path) = find("py")
        {
            candidates.push(("py", py_path));
        }
        if candidates.is_empty() {
            return missing(tool);
        }

        // Probe candidates in PATH order so real WindowsApps/pymanager installs work
        // while empty Microsoft Store App Execution Alias stubs are skipped cleanly.
        let mut resolved: Option<(&str, PathBuf, String, Probe)> = None;
        let mut last_error = None;
        let mut saw_non_stub = false;
        for (idx, (exe_name, path)) in candidates.iter().enumerate() {
            let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
            let is_windows_apps = norm.contains("\\windowsapps\\");
            if !is_windows_apps {
                saw_non_stub = true;
            }
            let probe = if idx == 0 {
                Probe::Command(cmd(&[exe_name, "--version"]))
            } else {
                Probe::Command(cmd(&[&path.to_string_lossy(), "--version"]))
            };
            match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
                Ok(current) => {
                    resolved = Some((*exe_name, path.clone(), current, probe));
                    break;
                }
                Err(error) => {
                    if !is_windows_apps {
                        last_error = Some(error);
                    }
                }
            }
        }

        let Some((_exe_name, path, current, probe)) = resolved else {
            if let Some(error) = last_error.filter(|_| saw_non_stub) {
                return self.failed(tool, error);
            }
            return missing(tool);
        };

        tool.path = Some(path.clone());
        tool.verify = Some(probe);
        tool.current = current;

        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let all_norms: Vec<String> = candidates
            .iter()
            .map(|(_, p)| p.to_string_lossy().replace('/', "\\").to_lowercase())
            .collect();
        let branch: Vec<&str> = tool.current.split('.').take(2).collect();
        let branch_tag = if branch.len() == 2 {
            format!("{}.{}", branch[0], branch[1])
        } else {
            String::new()
        };
        let winget_id = if !branch_tag.is_empty() {
            format!("Python.Python.{branch_tag}")
        } else {
            String::new()
        };
        let has_pymanager = cfg!(windows)
            && find("py").is_some()
            && (find("pymanager").is_some()
                || all_norms
                    .iter()
                    .any(|p| p.contains("\\appdata\\local\\python\\")));

        if norm.contains("\\uv\\python\\") && find("uv").is_some() {
            ready(&mut tool, "uv", cmd(&["uv", "python", "upgrade"]));
            tool.detail = "Python runtime quản lý bởi uv.".into();
        } else if has_pymanager && !branch_tag.is_empty() {
            ready(
                &mut tool,
                "pymanager",
                cmd(&["py", "install", "-u", "-y", &branch_tag]),
            );
            tool.pin = Some(cmd(&["py", "install", "-f", "-y", "{version}"]));
            tool.rollback = tool.pin.clone();
            tool.resource = "pymanager:python".into();
            tool.detail = format!(
                "Python {branch_tag} quản lý bởi Python Install Manager (`py install -u -y {branch_tag}`)."
            );
        } else if norm.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", "python"]));
            tool.detail = "Python cài qua Scoop.".into();
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "python", "-y", "--no-progress"]),
            );
            tool.detail = "Python cài qua Chocolatey.".into();
        } else if !winget_id.is_empty() && winget.and_then(|w| w.winget.get(&winget_id)).is_some() {
            ready(
                &mut tool,
                "winget",
                cmd(&[
                    "winget",
                    "upgrade",
                    "--id",
                    &winget_id,
                    "-e",
                    "--accept-package-agreements",
                    "--accept-source-agreements",
                ]),
            );
            tool.resource = "winget".into();
            tool.detail = format!("Python {branch_tag} cài qua WinGet ({winget_id}).");
        } else {
            tool.manager = if norm.contains("pyenv") {
                "pyenv".into()
            } else {
                "system".into()
            };
            tool.status = Status::Managed;
            tool.detail = "Python runtime cài đặt bởi trình cài hệ thống.".into();
        }
        let url = "https://endoflife.date/api/python.json";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let (latest, versions) = parse_python_releases(&value)
                .context("Không đọc được danh mục phát hành Python")?;
            Ok((Some(latest), versions))
        }) {
            tool.metadata_stale = stale;
            let branch_prefix = if !branch_tag.is_empty() {
                format!("{branch_tag}.")
            } else {
                String::new()
            };
            let target_latest = meta
                .versions
                .iter()
                .find(|v| !branch_prefix.is_empty() && v.starts_with(&branch_prefix))
                .cloned()
                .or(meta.latest);
            if let Some(latest) = target_latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_go(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("go", "Go", "RUNTIME", UNKNOWN);
        let Some(path) = find("go") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["go", "version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        if norm.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", "go"]));
            tool.detail = "Go cài qua Scoop.".into();
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "golang", "-y", "--no-progress"]),
            );
            tool.detail = "Go cài qua Chocolatey.".into();
        } else if let Some((_, latest)) = winget.and_then(|w| w.winget.get("GoLang.Go")) {
            let command = cmd(&[
                "winget",
                "upgrade",
                "--id",
                "GoLang.Go",
                "--exact",
                "--source",
                "winget",
                "--silent",
                "--disable-interactivity",
                "--accept-source-agreements",
                "--accept-package-agreements",
            ]);
            tool.pin = Some([command.as_slice(), &cmd(&["--version", "{version}"])].concat());
            tool.rollback = tool.pin.clone();
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest = latest.clone();
            tool.status = status(&tool.current, &tool.latest);
            tool.detail = "Go · WinGet (GoLang.Go).".into();
            tool.apply_policy(&self.config.policy(&tool.id), vec![latest.clone()]);
            return tool;
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = "Go runtime cài đặt độc lập.".into();
        }
        let url = "https://go.dev/dl/?mode=json";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let (latest, versions) =
                parse_go_releases(&value).context("Không đọc được danh mục phát hành Go")?;
            Ok((Some(latest), versions))
        }) {
            tool.metadata_stale = stale;
            if let Some(latest) = meta.latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_bun(&self, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("bun", "Bun", "RUNTIME", "native");
        let Some(path) = find("bun") else {
            return missing(tool);
        };
        tool.path = Some(path);
        let probe = Probe::Command(cmd(&["bun", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        ready(&mut tool, "native", cmd(&["bun", "upgrade"]));
        tool.resource = "native:bun".into();
        tool.detail = "Bun runtime · trình cập nhật tích hợp (`bun upgrade`).".into();
        let url = "https://api.github.com/repos/oven-sh/bun/releases/latest";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let tag = value["tag_name"]
                .as_str()
                .and_then(version)
                .context("GitHub release Bun thiếu tag_name")?;
            Ok((Some(tag.clone()), vec![tag]))
        }) {
            tool.metadata_stale = stale;
            if let Some(latest) = meta.latest {
                tool.latest = latest;
                tool.status = status(&tool.current, &tool.latest);
            }
        }
        let versions = vec![tool.latest.clone()];
        tool.apply_policy(&self.config.policy(&tool.id), versions);
        tool
    }

    fn runtime_deno(&self, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("deno", "Deno", "RUNTIME", "native");
        let Some(path) = find("deno") else {
            return missing(tool);
        };
        tool.path = Some(path);
        let probe = Probe::Command(cmd(&["deno", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        ready(&mut tool, "native", cmd(&["deno", "upgrade"]));
        tool.resource = "native:deno".into();
        tool.pin = Some(cmd(&["deno", "upgrade", "--version", "{version}"]));
        tool.rollback = tool.pin.clone();
        tool.detail = "Deno runtime · hỗ trợ nâng cấp & rollback (`deno upgrade`).".into();
        let url = "https://dl.deno.land/release-latest.txt";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let text = get_text(agent, url)?;
            let latest = version(text.trim()).context("Thiếu phiên bản Deno mới nhất")?;
            Ok((Some(latest.clone()), vec![latest]))
        }) {
            tool.metadata_stale = stale;
            if let Some(latest) = meta.latest {
                tool.latest = latest;
                tool.status = status(&tool.current, &tool.latest);
            }
        }
        let versions = vec![tool.latest.clone()];
        tool.apply_policy(&self.config.policy(&tool.id), versions);
        tool
    }

    fn runtime_composer(&self, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("composer", "Composer", "RUNTIME", "composer");
        let Some(path) = find("composer") else {
            return missing(tool);
        };
        tool.path = Some(path);
        let probe = Probe::Command(cmd(&["composer", "--no-ansi", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        ready(
            &mut tool,
            "composer",
            cmd(&["composer", "self-update", "--stable", "--no-interaction"]),
        );
        tool.resource = "composer".into();
        tool.pin = Some(cmd(&[
            "composer",
            "self-update",
            "{version}",
            "--no-interaction",
        ]));
        tool.rollback = tool.pin.clone();
        tool.detail = "PHP Composer · hỗ trợ nâng cấp & rollback (`composer self-update`).".into();
        let url = "https://getcomposer.org/versions";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let (latest, versions) = parse_composer_versions(&value)
                .context("Không đọc được danh mục phát hành Composer")?;
            Ok((Some(latest), versions))
        }) {
            tool.metadata_stale = stale;
            if let Some(latest) = meta.latest {
                tool.latest = latest;
                tool.status = status(&tool.current, &tool.latest);
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_java(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("java", "Java JDK", "RUNTIME", UNKNOWN);
        let Some(path) = find("java") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["java", "-version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let major = tool.current.split('.').next().unwrap_or("").to_owned();
        let winget_candidates = [
            format!("EclipseAdoptium.Temurin.{major}.JDK"),
            format!("Microsoft.OpenJDK.{major}"),
        ];
        let winget_match = winget.and_then(|w| {
            winget_candidates
                .iter()
                .find_map(|id| w.winget.get(id).map(|pair| (id.as_str(), pair)))
        });
        if norm.contains("\\scoop\\") && find("scoop").is_some() {
            let pkg = if norm.contains("temurin") {
                format!("temurin{major}-jdk")
            } else {
                "openjdk".to_owned()
            };
            ready(&mut tool, "scoop", cmd(&["scoop", "update", &pkg]));
            tool.detail = format!("Java JDK cài qua Scoop ({pkg}).");
        } else if let Some((pkg_id, (_, latest))) = winget_match {
            let command = winget_upgrade_cmd(pkg_id);
            tool.pin = Some([command.as_slice(), &cmd(&["--version", "{version}"])].concat());
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest = latest.clone();
            tool.status = status(&tool.current, &tool.latest);
            tool.detail = format!("Java JDK · WinGet ({pkg_id}).");
            tool.apply_policy(&self.config.policy(&tool.id), vec![latest.clone()]);
            return tool;
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = format!("Java JDK {major} cài độc lập.");
        }
        let url = "https://endoflife.date/api/eclipse-temurin.json";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let (latest, versions) = parse_endoflife_releases(&value)
                .context("Không đọc được danh mục phát hành Java")?;
            Ok((Some(latest), versions))
        }) {
            tool.metadata_stale = stale;
            let prefix = format!("{major}.");
            let branch_latest = meta
                .versions
                .iter()
                .find(|v| !major.is_empty() && v.starts_with(&prefix))
                .cloned()
                .or(meta.latest);
            if let Some(latest) = branch_latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_dotnet_sdk(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("dotnet-sdk", ".NET SDK", "RUNTIME", UNKNOWN);
        let Some(path) = find("dotnet") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["dotnet", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let major = tool.current.split('.').next().unwrap_or("").to_owned();
        let winget_id = format!("Microsoft.DotNet.SDK.{major}");
        if norm.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", "dotnet-sdk"]));
            tool.detail = ".NET SDK cài qua Scoop.".into();
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "dotnet-sdk", "-y", "--no-progress"]),
            );
            tool.detail = ".NET SDK cài qua Chocolatey.".into();
        } else if let Some((_, latest)) = winget.and_then(|w| w.winget.get(&winget_id)) {
            let command = winget_upgrade_cmd(&winget_id);
            tool.pin = Some([command.as_slice(), &cmd(&["--version", "{version}"])].concat());
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest = latest.clone();
            tool.status = status(&tool.current, &tool.latest);
            tool.detail = format!(".NET SDK {major} · WinGet ({winget_id}).");
            tool.apply_policy(&self.config.policy(&tool.id), vec![latest.clone()]);
            return tool;
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = format!(".NET SDK {major} cài đặt hệ thống.");
        }
        let url = "https://builds.dotnet.microsoft.com/dotnet/release-metadata/releases-index.json";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let (latest, versions) =
                parse_dotnet_sdk_releases(&value).context("Không đọc được danh mục .NET SDK")?;
            Ok((Some(latest), versions))
        }) {
            tool.metadata_stale = stale;
            let prefix = format!("{major}.");
            let branch_latest = meta
                .versions
                .iter()
                .find(|v| !major.is_empty() && v.starts_with(&prefix))
                .cloned()
                .or(meta.latest);
            if let Some(latest) = branch_latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_pwsh(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("pwsh", "PowerShell", "CLI", UNKNOWN);
        let Some(path) = find("pwsh") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["pwsh", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        if norm.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", "pwsh"]));
            tool.detail = "PowerShell cài qua Scoop.".into();
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "powershell-core", "-y", "--no-progress"]),
            );
            tool.detail = "PowerShell cài qua Chocolatey.".into();
        } else if let Some((_, latest)) = winget.and_then(|w| w.winget.get("Microsoft.PowerShell"))
        {
            let command = winget_upgrade_cmd("Microsoft.PowerShell");
            tool.pin = Some([command.as_slice(), &cmd(&["--version", "{version}"])].concat());
            tool.rollback = tool.pin.clone();
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest = latest.clone();
            tool.status = status(&tool.current, &tool.latest);
            tool.detail = "PowerShell · WinGet (Microsoft.PowerShell).".into();
            tool.apply_policy(&self.config.policy(&tool.id), vec![latest.clone()]);
            return tool;
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = "PowerShell 7+ cài đặt hệ thống.".into();
        }
        let url = "https://api.github.com/repos/PowerShell/PowerShell/releases/latest";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let tag = value["tag_name"]
                .as_str()
                .and_then(version)
                .context("GitHub release PowerShell thiếu tag_name")?;
            Ok((Some(tag.clone()), vec![tag]))
        }) {
            tool.metadata_stale = stale;
            if let Some(latest) = meta.latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_docker(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("docker", "Docker CLI", "CLI", "system");
        let Some(path) = find("docker") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["docker", "--version"]));
        tool.verify = Some(probe.clone());
        let cli_ver = match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => current,
            Err(error) => return self.failed(tool, error),
        };
        tool.current = cli_ver.clone();
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        if let Some((desktop_ver, desktop_latest)) =
            winget.and_then(|w| w.winget.get("Docker.DockerDesktop"))
        {
            let command = winget_upgrade_cmd("Docker.DockerDesktop");
            tool.name = "Docker Desktop".into();
            tool.current = desktop_ver.clone();
            tool.latest = desktop_latest.clone();
            tool.verify = Some(Probe::Package {
                manager: "winget".into(),
                name: "Docker.DockerDesktop".into(),
            });
            tool.pin = Some([command.as_slice(), &cmd(&["--version", "{version}"])].concat());
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.status = status(&tool.current, &tool.latest);
            tool.detail =
                format!("Docker Desktop (CLI {cli_ver}) · WinGet (Docker.DockerDesktop).");
            tool.apply_policy(&self.config.policy(&tool.id), vec![desktop_latest.clone()]);
            return tool;
        }
        if norm.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", "docker"]));
            tool.detail = "Docker CLI cài qua Scoop.".into();
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "docker-desktop", "-y", "--no-progress"]),
            );
            tool.detail = "Docker Desktop cài qua Chocolatey.".into();
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = "Docker CLI cài đặt hệ thống.".into();
        }
        let url = "https://api.github.com/repos/docker/cli/releases/latest";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let tag = value["tag_name"]
                .as_str()
                .and_then(version)
                .context("GitHub release Docker CLI thiếu tag_name")?;
            Ok((Some(tag.clone()), vec![tag]))
        }) {
            tool.metadata_stale = stale;
            if let Some(latest) = meta.latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_flutter(&self) -> Tool {
        let mut tool = Tool::new("flutter", "Flutter SDK", "RUNTIME", "native");
        let Some(path) = find("flutter") else {
            return missing(tool);
        };
        tool.path = Some(path);
        let probe = Probe::Command(cmd(&["flutter", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        ready(&mut tool, "native", cmd(&["flutter", "upgrade"]));
        tool.resource = "native:flutter".into();
        tool.detail = "Flutter SDK · trình cập nhật tích hợp (`flutter upgrade`).".into();
        tool.apply_policy(&self.config.policy(&tool.id), Vec::new());
        tool
    }

    fn runtime_ruby(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("ruby", "Ruby", "RUNTIME", UNKNOWN);
        let Some(path) = find("ruby") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["ruby", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let branch: Vec<&str> = tool.current.split('.').take(2).collect();
        let branch_tag = if branch.len() == 2 {
            format!("{}.{}", branch[0], branch[1])
        } else {
            String::new()
        };
        let winget_id = format!("RubyInstallerTeam.RubyWithDevKit.{branch_tag}");
        if norm.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", "ruby"]));
            tool.detail = "Ruby cài qua Scoop.".into();
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "ruby", "-y", "--no-progress"]),
            );
            tool.detail = "Ruby cài qua Chocolatey.".into();
        } else if !branch_tag.is_empty()
            && let Some((_, latest)) = winget.and_then(|w| w.winget.get(&winget_id))
        {
            let command = winget_upgrade_cmd(&winget_id);
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest = latest.clone();
            tool.status = status(&tool.current, &tool.latest);
            tool.detail = format!("Ruby · WinGet ({winget_id}).");
            tool.apply_policy(&self.config.policy(&tool.id), vec![latest.clone()]);
            return tool;
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = "Ruby runtime cài đặt hệ thống.".into();
        }
        let url = "https://endoflife.date/api/ruby.json";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let (latest, versions) = parse_endoflife_releases(&value)
                .context("Không đọc được danh mục phát hành Ruby")?;
            Ok((Some(latest), versions))
        }) {
            tool.metadata_stale = stale;
            let prefix = format!("{branch_tag}.");
            let branch_latest = meta
                .versions
                .iter()
                .find(|v| !branch_tag.is_empty() && v.starts_with(&prefix))
                .cloned()
                .or(meta.latest);
            if let Some(latest) = branch_latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_zig(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("zig", "Zig", "RUNTIME", UNKNOWN);
        let Some(path) = find("zig") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["zig", "version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        if norm.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", "zig"]));
            tool.detail = "Zig cài qua Scoop.".into();
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "zig", "-y", "--no-progress"]),
            );
            tool.detail = "Zig cài qua Chocolatey.".into();
        } else if let Some((_, latest)) = winget.and_then(|w| w.winget.get("zig.zig")) {
            let command = winget_upgrade_cmd("zig.zig");
            tool.pin = Some([command.as_slice(), &cmd(&["--version", "{version}"])].concat());
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest = latest.clone();
            tool.status = status(&tool.current, &tool.latest);
            tool.detail = "Zig · WinGet (zig.zig).".into();
            tool.apply_policy(&self.config.policy(&tool.id), vec![latest.clone()]);
            return tool;
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = "Zig toolchain cài độc lập.".into();
        }
        let url = "https://ziglang.org/download/index.json";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let (latest, versions) =
                parse_zig_releases(&value).context("Không đọc được danh mục phát hành Zig")?;
            Ok((Some(latest), versions))
        }) {
            tool.metadata_stale = stale;
            if let Some(latest) = meta.latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_gcc(&self, winget: Option<&Inventory>) -> Tool {
        let mut tool = Tool::new("gcc", "GCC (C/C++)", "RUNTIME", UNKNOWN);
        let Some(path) = find("gcc") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["gcc", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        if let Some((pacman, pkg)) = msys2_package(&path, "gcc") {
            let pacman_str = pacman.to_string_lossy().into_owned();
            ready(
                &mut tool,
                "msys2",
                cmd(&[&pacman_str, "-Sy", "--noconfirm", "--needed", &pkg]),
            );
            tool.resource = "msys2".into();
            tool.detail = format!("GCC (C/C++) · MSYS2 pacman ({pkg}).");
            if let Some(repo_ver) = self.msys2_pacman_latest(&pacman_str, &pkg) {
                super::apply_upstream_latest(&mut tool, repo_ver);
            }
        } else if norm.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", "gcc"]));
            tool.detail = "GCC (C/C++) cài qua Scoop.".into();
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "mingw", "-y", "--no-progress"]),
            );
            tool.detail = "MinGW GCC cài qua Chocolatey.".into();
        } else if let Some((_, latest)) =
            winget.and_then(|w| w.winget.get("BrechtSanders.WinLibs.POSIX.UCRT"))
        {
            let command = winget_upgrade_cmd("BrechtSanders.WinLibs.POSIX.UCRT");
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest = latest.clone();
            tool.status = status(&tool.current, &tool.latest);
            tool.detail = "WinLibs GCC · WinGet.".into();
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = "GCC (C/C++) cài đặt hệ thống.".into();
        }
        let versions = if tool.latest != UNKNOWN {
            vec![tool.latest.clone()]
        } else {
            Vec::new()
        };
        tool.apply_policy(&self.config.policy(&tool.id), versions);
        tool
    }

    fn runtime_clang(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("clang", "Clang / LLVM", "RUNTIME", UNKNOWN);
        let Some(path) = find("clang") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["clang", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        if let Some((pacman, pkg)) = msys2_package(&path, "clang") {
            let pacman_str = pacman.to_string_lossy().into_owned();
            ready(
                &mut tool,
                "msys2",
                cmd(&[&pacman_str, "-Sy", "--noconfirm", "--needed", &pkg]),
            );
            tool.resource = "msys2".into();
            tool.detail = format!("Clang / LLVM · MSYS2 pacman ({pkg}).");
            if let Some(repo_ver) = self.msys2_pacman_latest(&pacman_str, &pkg) {
                super::apply_upstream_latest(&mut tool, repo_ver);
                let versions = vec![tool.latest.clone()];
                tool.apply_policy(&self.config.policy(&tool.id), versions);
                return tool;
            }
        } else if norm.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", "llvm"]));
            tool.detail = "LLVM / Clang cài qua Scoop.".into();
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "llvm", "-y", "--no-progress"]),
            );
            tool.detail = "LLVM / Clang cài qua Chocolatey.".into();
        } else if let Some((_, latest)) = winget.and_then(|w| w.winget.get("LLVM.LLVM")) {
            let command = winget_upgrade_cmd("LLVM.LLVM");
            tool.pin = Some([command.as_slice(), &cmd(&["--version", "{version}"])].concat());
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest = latest.clone();
            tool.status = status(&tool.current, &tool.latest);
            tool.detail = "LLVM / Clang · WinGet (LLVM.LLVM).".into();
            tool.apply_policy(&self.config.policy(&tool.id), vec![latest.clone()]);
            return tool;
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = "Clang / LLVM cài đặt hệ thống.".into();
        }
        let url = "https://api.github.com/repos/llvm/llvm-project/releases/latest";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let tag = value["tag_name"]
                .as_str()
                .and_then(version)
                .context("GitHub release LLVM thiếu tag_name")?;
            Ok((Some(tag.clone()), vec![tag]))
        }) {
            tool.metadata_stale = stale;
            if let Some(latest) = meta.latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn runtime_cmake(&self, winget: Option<&Inventory>, agent: &ureq::Agent) -> Tool {
        let mut tool = Tool::new("cmake", "CMake", "CLI", UNKNOWN);
        let Some(path) = find("cmake") else {
            return missing(tool);
        };
        tool.path = Some(path.clone());
        let probe = Probe::Command(cmd(&["cmake", "--version"]));
        tool.verify = Some(probe.clone());
        match observe(&probe, self.config.scan_timeout_seconds, self.cancel) {
            Ok(current) => tool.current = current,
            Err(error) => return self.failed(tool, error),
        }
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        if let Some((pacman, pkg)) = msys2_package(&path, "cmake") {
            let pacman_str = pacman.to_string_lossy().into_owned();
            ready(
                &mut tool,
                "msys2",
                cmd(&[&pacman_str, "-Sy", "--noconfirm", "--needed", &pkg]),
            );
            tool.resource = "msys2".into();
            tool.detail = format!("CMake · MSYS2 pacman ({pkg}).");
            if let Some(repo_ver) = self.msys2_pacman_latest(&pacman_str, &pkg) {
                super::apply_upstream_latest(&mut tool, repo_ver);
                let versions = vec![tool.latest.clone()];
                tool.apply_policy(&self.config.policy(&tool.id), versions);
                return tool;
            }
        } else if norm.contains("\\scoop\\") && find("scoop").is_some() {
            ready(&mut tool, "scoop", cmd(&["scoop", "update", "cmake"]));
            tool.detail = "CMake cài qua Scoop.".into();
        } else if norm.contains("\\chocolatey\\") && find("choco").is_some() {
            ready(
                &mut tool,
                "choco",
                cmd(&["choco", "upgrade", "cmake", "-y", "--no-progress"]),
            );
            tool.detail = "CMake cài qua Chocolatey.".into();
        } else if let Some((_, latest)) = winget.and_then(|w| w.winget.get("Kitware.CMake")) {
            let command = winget_upgrade_cmd("Kitware.CMake");
            tool.pin = Some([command.as_slice(), &cmd(&["--version", "{version}"])].concat());
            tool.rollback = tool.pin.clone();
            ready(&mut tool, "winget", command);
            tool.resource = "winget".into();
            tool.latest = latest.clone();
            tool.status = status(&tool.current, &tool.latest);
            tool.detail = "CMake · WinGet (Kitware.CMake).".into();
            tool.apply_policy(&self.config.policy(&tool.id), vec![latest.clone()]);
            return tool;
        } else {
            tool.manager = "system".into();
            tool.status = Status::Managed;
            tool.detail = "CMake cài đặt hệ thống.".into();
        }
        let url = "https://api.github.com/repos/Kitware/CMake/releases/latest";
        if let Ok((meta, stale)) = self.metadata(url, || {
            let value = get_json(agent, url)?;
            let tag = value["tag_name"]
                .as_str()
                .and_then(version)
                .context("GitHub release CMake thiếu tag_name")?;
            Ok((Some(tag.clone()), vec![tag]))
        }) {
            tool.metadata_stale = stale;
            if let Some(latest) = meta.latest {
                tool.latest = latest;
                if tool.update.is_some() {
                    tool.status = status(&tool.current, &tool.latest);
                } else if compare(&tool.current, &tool.latest)
                    .is_some_and(|ord| ord != Ordering::Less)
                {
                    tool.status = Status::Current;
                }
            }
            tool.apply_policy(&self.config.policy(&tool.id), meta.versions);
        } else {
            let versions = vec![tool.latest.clone()];
            tool.apply_policy(&self.config.policy(&tool.id), versions);
        }
        tool
    }

    fn msys2_pacman_latest(&self, pacman_str: &str, pkg: &str) -> Option<String> {
        let cache_key = format!("msys2:pacman:{pkg}");
        self.cached_json(&cache_key, || {
            let out = self.run(&cmd(&[pacman_str, "-Si", pkg]))?;
            let text = out.checked()?;
            let repo_ver =
                parse_pacman_version(text).context("Không đọc được phiên bản từ pacman -Si")?;
            Ok(serde_json::json!({ "latest": repo_ver }))
        })
        .ok()
        .and_then(|value| {
            value
                .get("latest")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    }
}

fn msys2_package(exe_path: &std::path::Path, tool_name: &str) -> Option<(PathBuf, String)> {
    let bin_dir = exe_path.parent()?;
    let subsys_dir = bin_dir.parent()?;
    let root_dir = subsys_dir.parent()?;
    let pacman = root_dir.join("usr").join("bin").join("pacman.exe");
    if !pacman.is_file() {
        return None;
    }
    let subsys = subsys_dir.file_name()?.to_string_lossy().to_lowercase();
    let prefix = match subsys.as_str() {
        "ucrt64" => "mingw-w64-ucrt-x86_64",
        "mingw64" => "mingw-w64-x86_64",
        "clang64" => "mingw-w64-clang-x86_64",
        "mingw32" => "mingw-w64-i686",
        "clangarm64" => "mingw-w64-clang-aarch64",
        _ => return None,
    };
    Some((pacman, format!("{prefix}-{tool_name}")))
}

pub(super) fn parse_pacman_version(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Version")
            && let Some((_, val)) = rest.split_once(':')
        {
            let clean = val.trim().split('-').next().unwrap_or("");
            return version(clean);
        }
    }
    None
}

fn winget_upgrade_cmd(pkg_id: &str) -> crate::model::Command {
    cmd(&[
        "winget",
        "upgrade",
        "--id",
        pkg_id,
        "--exact",
        "--source",
        "winget",
        "--silent",
        "--disable-interactivity",
        "--accept-source-agreements",
        "--accept-package-agreements",
    ])
}

fn get_text(agent: &ureq::Agent, url: &str) -> Result<String> {
    let mut response = agent.get(url).call()?;
    Ok(response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_string()?)
}

pub(super) fn parse_rust_stable_toml(text: &str) -> Option<String> {
    let mut in_rustc = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_rustc = trimmed == "[pkg.rustc]";
            continue;
        }
        if in_rustc
            && let Some(rest) = trimmed.strip_prefix("version")
            && let Some((_, val)) = rest.split_once('=')
        {
            return version(val);
        }
    }
    None
}

fn parse_node_lts_entries(entries: &[NodeDistEntry]) -> Option<(String, Vec<String>)> {
    let mut versions = Vec::new();
    let mut latest_lts = None;
    for entry in entries {
        let Some(ver) = version(&entry.version) else {
            continue;
        };
        if entry.lts.is_string() && latest_lts.is_none() {
            latest_lts = Some(ver.clone());
        }
        if versions.len() < 120 {
            versions.push(ver);
        }
    }
    Some((latest_lts?, versions))
}

#[cfg(test)]
pub(super) fn parse_node_lts(value: &Value) -> Option<(String, Vec<String>)> {
    let entries: Vec<NodeDistEntry> = serde_json::from_value(value.clone()).ok()?;
    parse_node_lts_entries(&entries)
}

pub(super) fn parse_python_releases(value: &Value) -> Option<(String, Vec<String>)> {
    parse_endoflife_releases(value)
}

pub(super) fn parse_endoflife_releases(value: &Value) -> Option<(String, Vec<String>)> {
    let list = value.as_array()?;
    let mut versions = Vec::new();
    for entry in list {
        if let Some(raw) = entry["latest"].as_str() {
            let clean = raw.split('+').next().unwrap_or(raw);
            if let Some(latest) = version(clean) {
                versions.push(latest);
            }
        }
    }
    let highest = versions
        .iter()
        .max_by(|a, b| compare(a, b).unwrap_or(Ordering::Equal))
        .cloned()?;
    Some((highest, versions))
}

pub(super) fn parse_dotnet_sdk_releases(value: &Value) -> Option<(String, Vec<String>)> {
    let list = value.get("releases-index")?.as_array()?;
    let mut versions = Vec::new();
    for entry in list {
        if let Some(sdk) = entry["latest-sdk"].as_str().and_then(version) {
            versions.push(sdk);
        }
    }
    let highest = versions
        .iter()
        .max_by(|a, b| compare(a, b).unwrap_or(Ordering::Equal))
        .cloned()?;
    Some((highest, versions))
}

pub(super) fn parse_zig_releases(value: &Value) -> Option<(String, Vec<String>)> {
    let map = value.as_object()?;
    let mut versions = Vec::new();
    for key in map.keys() {
        if key == "master" {
            continue;
        }
        if let Some(ver) = version(key) {
            versions.push(ver);
        }
    }
    versions.sort_by(|a, b| compare(b, a).unwrap_or(Ordering::Equal));
    let highest = versions.first()?.clone();
    Some((highest, versions))
}

pub(super) fn parse_go_releases(value: &Value) -> Option<(String, Vec<String>)> {
    let list = value.as_array()?;
    let mut versions = Vec::new();
    for entry in list {
        if entry["stable"].as_bool() == Some(true)
            && let Some(ver) = entry["version"].as_str().and_then(version)
        {
            versions.push(ver);
        }
    }
    let latest = versions.first()?.clone();
    Some((latest, versions))
}

pub(super) fn parse_composer_versions(value: &Value) -> Option<(String, Vec<String>)> {
    let list = value.get("stable")?.as_array()?;
    let mut versions = Vec::new();
    for entry in list {
        if let Some(ver) = entry["version"].as_str().and_then(version) {
            versions.push(ver);
        }
    }
    let highest = versions
        .iter()
        .max_by(|a, b| compare(a, b).unwrap_or(Ordering::Equal))
        .cloned()?;
    Some((highest, versions))
}
