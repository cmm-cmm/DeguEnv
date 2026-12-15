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

pub(super) const RUNTIME_IDS: &[&str] =
    &["rust", "node", "python", "go", "bun", "deno", "composer"];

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
    let list = value.as_array()?;
    let mut versions = Vec::new();
    for entry in list {
        if let Some(latest) = entry["latest"].as_str().and_then(version) {
            versions.push(latest);
        }
    }
    let highest = versions
        .iter()
        .max_by(|a, b| compare(a, b).unwrap_or(Ordering::Equal))
        .cloned()?;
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
