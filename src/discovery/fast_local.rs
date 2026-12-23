use super::{Inventory, expand_php_path};
use crate::{inventory::Package, process::find, state::hash};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
};

pub(super) fn npm_global_node_modules() -> Option<PathBuf> {
    let mut rc_prefix: Option<PathBuf> = None;
    if let Some(home) = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME")) {
        let user_rc = PathBuf::from(home).join(".npmrc");
        if let Ok(content) = fs::read_to_string(&user_rc) {
            for raw in content.lines() {
                let line = raw.trim();
                if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                    continue;
                }
                if let Some((key, value)) = line.split_once('=')
                    && key.trim().eq_ignore_ascii_case("prefix")
                {
                    let value = value.trim().trim_matches('"').trim_matches('\'');
                    if !value.is_empty() {
                        rc_prefix = Some(PathBuf::from(expand_php_path(value)));
                    }
                }
            }
        }
    }
    for (k, v) in env::vars() {
        if k.eq_ignore_ascii_case("npm_config_prefix") && !v.is_empty() {
            rc_prefix = Some(PathBuf::from(v));
        }
    }
    let npm_exe_dir = find("npm").and_then(|p| p.parent().map(Path::to_path_buf));
    let mut prefix_candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = rc_prefix {
        prefix_candidates.push(p);
    }
    #[cfg(windows)]
    if let Some(appdata) = env::var_os("APPDATA") {
        prefix_candidates.push(PathBuf::from(appdata).join("npm"));
    }
    if let Some(dir) = &npm_exe_dir {
        prefix_candidates.push(dir.clone());
        #[cfg(not(windows))]
        if let Some(parent) = dir.parent() {
            prefix_candidates.push(parent.to_path_buf());
        }
    }
    prefix_candidates.into_iter().find_map(|candidate| {
        let root = if cfg!(windows) {
            candidate.join("node_modules")
        } else {
            candidate.join("lib/node_modules")
        };
        (candidate.is_absolute() && root.is_dir()).then_some(root)
    })
}

pub(crate) fn read_npm_installed_version(name: &str) -> Option<String> {
    if let Some(root) = npm_global_node_modules() {
        let dir = if let Some((scope, pkg)) = name.split_once('/') {
            root.join(scope).join(pkg)
        } else {
            root.join(name)
        };
        if let Some(pkg) = read_npm_package(&dir) {
            return Some(pkg.version);
        }
    }
    if name == "npm"
        && let Some(dir) = find("npm").and_then(|p| p.parent().map(Path::to_path_buf))
    {
        let bundled = if cfg!(windows) {
            dir.join("node_modules").join("npm")
        } else {
            dir.parent()
                .map(|p| p.join("lib/node_modules/npm"))
                .unwrap_or_default()
        };
        if let Some(pkg) = read_npm_package(&bundled) {
            return Some(pkg.version);
        }
    }
    None
}

pub(crate) fn cleanup_npm_staging_dirs(package_name: &str) -> usize {
    let Some(root) = npm_global_node_modules() else {
        return 0;
    };
    cleanup_npm_staging_dirs_in(&root, package_name)
}

pub(super) fn cleanup_npm_staging_dirs_in(root: &Path, package_name: &str) -> usize {
    let (parent, prefix) = match package_name.split_once('/') {
        Some((scope, pkg)) => (root.join(scope), format!(".{pkg}-")),
        None => (root.to_path_buf(), format!(".{package_name}-")),
    };
    let Ok(entries) = fs::read_dir(&parent) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&prefix) || name.len() <= prefix.len() {
            continue;
        }
        let path = entry.path();
        if path.is_dir() && fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub(crate) fn windows_npm_cli(self_update: bool) -> Option<(PathBuf, PathBuf)> {
    #[cfg(not(windows))]
    {
        let _ = self_update;
        None
    }
    #[cfg(windows)]
    {
        let node = find("node")?;
        let node_dir = node.parent()?;
        let bundled_cli = node_dir.join("node_modules/npm/bin/npm-cli.js");
        if self_update {
            if !bundled_cli.is_file() {
                return None;
            }
            if let Some(global_nm) = npm_global_node_modules() {
                let bundled_nm = node_dir.join("node_modules");
                if global_nm
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&bundled_nm.to_string_lossy())
                {
                    return None;
                }
            }
            return Some((node, bundled_cli));
        }
        if let Some(global_nm) = npm_global_node_modules() {
            let global_cli = global_nm.join("npm/bin/npm-cli.js");
            if global_cli.is_file() {
                return Some((node, global_cli));
            }
        }
        bundled_cli.is_file().then_some((node, bundled_cli))
    }
}

pub(crate) fn npm_prefix_in_user_profile() -> bool {
    let Some(nm) = npm_global_node_modules() else {
        return false;
    };
    let norm = nm.to_string_lossy().replace('/', "\\").to_lowercase();
    for var in ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "HOME"] {
        if let Some(base) = env::var_os(var) {
            let base_norm = base.to_string_lossy().replace('/', "\\").to_lowercase();
            if !base_norm.is_empty() && norm.starts_with(&base_norm) {
                return true;
            }
        }
    }
    false
}

pub(super) fn fast_npm_inventory() -> Option<Inventory> {
    let mut rc_lines = Vec::new();
    let mut rc_sources = Vec::new();
    if let Some(home) = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME")) {
        let user_rc = PathBuf::from(home).join(".npmrc");
        if let Ok(content) = fs::read_to_string(&user_rc) {
            rc_sources.push(content.clone());
            rc_lines.extend(content.lines().map(str::to_owned));
        }
    }
    if let Ok(cwd) = env::current_dir() {
        let cwd_rc = cwd.join(".npmrc");
        if let Ok(content) = fs::read_to_string(&cwd_rc) {
            rc_sources.push(content.clone());
            rc_lines.extend(content.lines().map(str::to_owned));
        }
    }
    let mut rc_prefix: Option<PathBuf> = None;
    let mut registry = String::from("https://registry.npmjs.org");
    let mut scoped_registries = BTreeSet::new();
    let mut has_auth = false;
    let mut has_proxy = false;
    for raw in &rc_lines {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"').trim_matches('\'');
        let lower = key.to_ascii_lowercase();
        if lower.contains("_auth") || lower.contains("authtoken") {
            has_auth = true;
        } else if lower == "proxy" || lower == "https-proxy" {
            if !value.is_empty() {
                has_proxy = true;
            }
        } else if lower == "prefix" && !value.is_empty() {
            rc_prefix = Some(PathBuf::from(expand_php_path(value)));
        } else if lower == "registry" && !value.is_empty() {
            registry = value.trim_end_matches('/').to_owned();
        } else if let Some(scope) = lower.strip_suffix(":registry") {
            scoped_registries.insert(scope.to_owned());
        }
    }
    for (k, v) in env::vars() {
        let lower = k.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("npm_config_") {
            if rest.contains("auth") {
                has_auth = true;
            } else if matches!(rest, "proxy" | "https_proxy" | "https-proxy") && !v.is_empty() {
                has_proxy = true;
            } else if rest == "registry" && !v.is_empty() {
                registry = v.trim_end_matches('/').to_owned();
            } else if rest == "prefix" && !v.is_empty() {
                rc_prefix = Some(PathBuf::from(v));
            }
        }
    }
    let npm_exe_dir = find("npm").and_then(|p| p.parent().map(Path::to_path_buf));
    let mut prefix_candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = rc_prefix {
        prefix_candidates.push(p);
    }
    #[cfg(windows)]
    if let Some(appdata) = env::var_os("APPDATA") {
        prefix_candidates.push(PathBuf::from(appdata).join("npm"));
    }
    if let Some(dir) = &npm_exe_dir {
        prefix_candidates.push(dir.clone());
        #[cfg(not(windows))]
        if let Some(parent) = dir.parent() {
            prefix_candidates.push(parent.to_path_buf());
        }
    }
    let prefix = prefix_candidates.into_iter().find(|candidate| {
        let root = if cfg!(windows) {
            candidate.join("node_modules")
        } else {
            candidate.join("lib/node_modules")
        };
        candidate.is_absolute() && root.is_dir()
    })?;
    let root = if cfg!(windows) {
        prefix.join("node_modules")
    } else {
        prefix.join("lib/node_modules")
    };
    let mut packages = read_npm_root(&root)?;
    if !packages.iter().any(|pkg| pkg.name == "npm")
        && let Some(dir) = &npm_exe_dir
    {
        let bundled = if cfg!(windows) {
            dir.join("node_modules").join("npm")
        } else {
            dir.parent()
                .map(|p| p.join("lib/node_modules/npm"))
                .unwrap_or_default()
        };
        if let Some(pkg) = read_npm_package(&bundled) {
            packages.push(pkg);
        }
    }
    let public_registry =
        (!has_proxy && registry.starts_with("https://") && !registry.contains('@'))
            .then_some(registry.clone());
    let cwd = env::current_dir().ok()?;
    let registry_scope = hash(format!(
        "npm\n{}\n{}\n{}",
        cwd.display(),
        registry,
        rc_sources.join("\n")
    ));
    Some(Inventory {
        manager: "npm".into(),
        packages,
        prefix: Some(prefix),
        registry_scope,
        public_registry,
        has_auth,
        scoped_registries,
        winget: BTreeMap::new(),
    })
}

pub(super) fn read_npm_root(root: &Path) -> Option<Vec<Package>> {
    let mut packages = Vec::new();
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if name.starts_with('@') && path.is_dir() {
            if let Ok(scoped) = fs::read_dir(&path) {
                for sub in scoped.flatten() {
                    if let Some(pkg) = read_npm_package(&sub.path()) {
                        packages.push(pkg);
                    }
                }
            }
        } else if let Some(pkg) = read_npm_package(&path) {
            packages.push(pkg);
        }
    }
    Some(packages)
}

pub(super) fn read_npm_package(folder: &Path) -> Option<Package> {
    let manifest_path = folder.join("package.json");
    let text = fs::read_to_string(&manifest_path).ok()?;
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let name = value.get("name")?.as_str()?.to_owned();
    let version = value.get("version")?.as_str()?.to_owned();
    let private = value.get("private").and_then(Value::as_bool) == Some(true);
    let local = fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_symlink());
    let executable = match value.get("bin") {
        Some(Value::String(_)) => Some(name.rsplit('/').next().unwrap_or(&name).to_owned()),
        Some(Value::Object(map)) => map.keys().next().cloned(),
        _ => None,
    };
    Some(Package {
        name,
        version,
        executable,
        local,
        private,
        formula: false,
        managed: false,
        latest: None,
    })
}

pub(super) fn fast_cargo_inventory() -> Option<Inventory> {
    let cargo_home = env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| {
        env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(|home| PathBuf::from(home).join(".cargo"))
    })?;
    let crates2 = cargo_home.join(".crates2.json");
    let packages = parse_crates2(&crates2)?;
    Some(Inventory {
        manager: "cargo".into(),
        packages,
        ..Inventory::default()
    })
}

/// Whether `cargo install` put `name` into this root.
pub(crate) fn cargo_installed(root: &Path, name: &str) -> bool {
    parse_crates2(&root.join(".crates2.json"))
        .is_some_and(|packages| packages.iter().any(|package| package.name == name))
}

pub(super) fn parse_crates2(path: &Path) -> Option<Vec<Package>> {
    let text = fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let installs = value.get("installs")?.as_object()?;
    let mut packages = Vec::with_capacity(installs.len());
    for (spec, meta) in installs {
        let mut parts = spec.splitn(3, ' ');
        let Some(name) = parts.next() else { continue };
        let Some(version) = parts.next() else {
            continue;
        };
        let source = parts
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches('(')
            .trim_end_matches(')');
        let managed = !source.starts_with("registry+");
        let executable = meta
            .get("bins")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_str)
            .map(|bin| bin.trim_end_matches(".exe").to_owned());
        packages.push(Package {
            name: name.to_owned(),
            version: version.to_owned(),
            executable,
            local: false,
            private: false,
            formula: false,
            managed,
            latest: None,
        });
    }
    Some(packages)
}

pub(super) fn fast_dotnet_inventory() -> Option<Inventory> {
    let home = env::var_os("DOTNET_CLI_HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)?;
    let store = home.join(".dotnet").join("tools").join(".store");
    if !store.is_dir() {
        return None;
    }
    let packages = read_dotnet_store(&store)?;
    Some(Inventory {
        manager: "dotnet".into(),
        packages,
        ..Inventory::default()
    })
}

pub(super) fn read_dotnet_store(store: &Path) -> Option<Vec<Package>> {
    let mut packages = Vec::new();
    for pkg_entry in fs::read_dir(store).ok()?.flatten() {
        let name = pkg_entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !pkg_entry.path().is_dir() {
            continue;
        }
        let mut versions: Vec<String> = fs::read_dir(pkg_entry.path())
            .ok()?
            .flatten()
            .filter_map(|ver_entry| {
                let path = ver_entry.path();
                if !path.is_dir() || !path.join("project.assets.json").is_file() {
                    return None;
                }
                let ver = ver_entry.file_name().to_string_lossy().into_owned();
                crate::model::version(&ver).map(|_| ver)
            })
            .collect();
        versions.sort_by(|a, b| crate::model::compare(b, a).unwrap_or(std::cmp::Ordering::Equal));
        let Some(version) = versions.into_iter().next() else {
            continue;
        };
        let executable = find_dotnet_tool_command(&pkg_entry.path().join(&version), &name);
        packages.push(Package {
            name,
            version,
            executable,
            local: false,
            private: false,
            formula: false,
            managed: false,
            latest: None,
        });
    }
    Some(packages)
}

fn find_dotnet_tool_command(version_dir: &Path, pkg_name: &str) -> Option<String> {
    let tools_dir = version_dir.join(pkg_name);
    for inner in fs::read_dir(&tools_dir).ok()?.flatten() {
        let tools_root = inner.path().join("tools");
        let Ok(tfms) = fs::read_dir(&tools_root) else {
            continue;
        };
        for tfm in tfms.flatten() {
            let settings = tfm.path().join("any").join("DotnetToolSettings.xml");
            if let Ok(xml) = fs::read_to_string(settings)
                && let Some(pos) = xml.find("<Command Name=\"")
            {
                let rest = &xml[pos + "<Command Name=\"".len()..];
                if let Some(end) = rest.find('"')
                    && end > 0
                {
                    return Some(rest[..end].to_owned());
                }
            }
        }
    }
    None
}
