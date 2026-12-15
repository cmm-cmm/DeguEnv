use crate::model::{Command, Provider, cmd};
use anyhow::{Context, Result, bail};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

#[derive(Debug, Clone, Default)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub executable: Option<String>,
    pub local: bool,
    pub private: bool,
    pub formula: bool,
    pub managed: bool,
    pub latest: Option<String>,
}

static PACKAGE_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:@[A-Za-z0-9_.-]+/)?[A-Za-z0-9_][A-Za-z0-9_.-]*$").unwrap());
static BREW_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9_][A-Za-z0-9_.+@-]*(?:/[A-Za-z0-9_][A-Za-z0-9_.+@-]*){0,2}$").unwrap()
});
static TOOL_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([A-Za-z0-9_][A-Za-z0-9_.-]*)\s+v(\d[^\s:]*)(.*)$").unwrap());

pub fn pnpm_self(name: &str) -> bool {
    matches!(name, "pnpm" | "@pnpm/exe")
}

pub fn application(name: &str) -> bool {
    matches!(
        name,
        "cli-update-hub" | "updatehub" | "update-manager" | "deguenv"
    )
}

pub fn inventory_command(manager: &str) -> Command {
    match manager {
        "npm" | "pnpm" => cmd(&[manager, "list", "-g", "--depth=0", "--json"]),
        "pipx" => cmd(&["pipx", "list", "--json"]),
        "uv" => cmd(&["uv", "tool", "list"]),
        "dotnet" => cmd(&["dotnet", "tool", "list", "--global"]),
        "cargo" => cmd(&["cargo", "install", "--list"]),
        "brew" => cmd(&["brew", "info", "--json=v2", "--installed"]),
        "winget" => cmd(&[
            "winget",
            "list",
            "--source",
            "winget",
            "--disable-interactivity",
            "--accept-source-agreements",
        ]),
        _ => unreachable!("unsupported inventory: {manager}"),
    }
}

pub fn parse(manager: &str, text: &str) -> Result<Vec<Package>> {
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.is_empty() {
        return Ok(Vec::new());
    }
    match manager {
        "npm" | "pnpm" => node_packages(manager, text),
        "pipx" => pipx_packages(text),
        "brew" => brew_packages(text),
        _ => Ok(text
            .lines()
            .filter_map(|line| text_package(manager, line))
            .collect()),
    }
}

fn node_packages(manager: &str, text: &str) -> Result<Vec<Package>> {
    let value: Value = serde_json::from_str(text)?;
    let roots = value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(&value));
    if roots.iter().any(|root| {
        !root.is_object() || root.get("error").is_some() && root.get("dependencies").is_none()
    }) {
        bail!("Inventory {manager} không hợp lệ");
    }
    Ok(roots
        .iter()
        .flat_map(|root| root["dependencies"].as_object().into_iter().flatten())
        .filter_map(|(name, item)| {
            let version = item["version"].as_str()?;
            PACKAGE_NAME.is_match(name).then(|| Package {
                name: name.clone(),
                version: version.into(),
                executable: Some(name.rsplit('/').next().unwrap_or(name).to_owned()),
                private: item["private"].as_bool() == Some(true),
                local: ["version", "from", "resolved", "_from", "_resolved"]
                    .into_iter()
                    .filter_map(|key| item[key].as_str())
                    .any(local_source)
                    || item["link"].as_bool() == Some(true),
                ..Package::default()
            })
        })
        .collect())
}

fn local_source(source: &str) -> bool {
    let source = source.to_ascii_lowercase();
    let package_source = source
        .rsplit_once('@')
        .map(|(_, source)| source)
        .unwrap_or(&source);
    [
        "file:",
        "link:",
        "workspace:",
        "git:",
        "git+",
        "github:",
        "gitlab:",
        "bitbucket:",
        "./",
        "../",
        "/",
        "\\",
    ]
    .iter()
    .any(|prefix| source.starts_with(prefix) || package_source.starts_with(prefix))
        || source.as_bytes().get(1) == Some(&b':')
        || source.starts_with("https://")
            && (source.contains("github.com/") || source.contains("gitlab.com/"))
}

fn pipx_packages(text: &str) -> Result<Vec<Package>> {
    let value: Value = serde_json::from_str(text)?;
    let venvs = value["venvs"]
        .as_object()
        .context("Thiếu venvs trong pipx inventory")?;
    Ok(venvs
        .iter()
        .filter_map(|(name, item)| {
            let main = &item["metadata"]["main_package"];
            let package = main["package"].as_str().unwrap_or(name);
            let source = main["package_or_url"].as_str().unwrap_or(package);
            let version = main["package_version"].as_str()?;
            PACKAGE_NAME.is_match(name).then(|| Package {
                name: name.clone(),
                version: version.into(),
                executable: main["apps"]
                    .as_array()
                    .and_then(|apps| apps.first())
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                managed: source != package && !source.eq_ignore_ascii_case(package),
                ..Package::default()
            })
        })
        .collect())
}

fn brew_packages(text: &str) -> Result<Vec<Package>> {
    let value: Value = serde_json::from_str(text)?;
    let formulae = value["formulae"]
        .as_array()
        .context("Thiếu formulae trong Brew inventory")?;
    let casks = value["casks"]
        .as_array()
        .context("Thiếu casks trong Brew inventory")?;
    let formulae = formulae.iter().filter_map(|item| {
        let name = item["full_name"].as_str().or(item["name"].as_str())?;
        let version = item["installed"].as_array()?.last()?["version"].as_str()?;
        BREW_NAME.is_match(name).then(|| Package {
            name: name.into(),
            version: version.into(),
            latest: item["versions"]["stable"].as_str().map(str::to_owned),
            formula: true,
            managed: item["pinned"].as_bool() == Some(true),
            ..Package::default()
        })
    });
    let casks = casks.iter().filter_map(|item| {
        let name = item["token"].as_str()?;
        let version = item["installed"].as_str()?;
        BREW_NAME.is_match(name).then(|| Package {
            name: name.into(),
            version: version.into(),
            latest: item["version"].as_str().map(str::to_owned),
            ..Package::default()
        })
    });
    Ok(formulae.chain(casks).collect())
}

fn text_package(manager: &str, line: &str) -> Option<Package> {
    if manager == "dotnet" {
        let mut fields = line.split_whitespace();
        let name = fields.next()?;
        let version = fields.next()?;
        let command = fields.next()?.split(',').next()?;
        return (PACKAGE_NAME.is_match(name)
            && version.starts_with(|ch: char| ch.is_ascii_digit()))
        .then(|| Package {
            name: name.into(),
            version: version.into(),
            executable: Some(command.into()),
            ..Package::default()
        });
    }
    let captures = TOOL_LINE.captures(line)?;
    let source = &captures[3];
    Some(Package {
        name: captures[1].into(),
        version: captures[2].into(),
        managed: source.contains("://")
            || source.contains("git+")
            || source.contains("file:")
            || source.trim_start().starts_with('('),
        ..Package::default()
    })
}

pub fn commands(manager: &str, package: &Package) -> (Command, Option<Command>, Option<Command>) {
    let name = &package.name;
    let template = match manager {
        "npm" => cmd(&[
            "npm",
            "install",
            "-g",
            "--no-audit",
            "--no-fund",
            "--no-update-notifier",
            &format!("{name}@{{version}}"),
        ]),
        "pnpm" if pnpm_self(name) => cmd(&["pnpm", "self-update", "{version}"]),
        "pnpm" => cmd(&["pnpm", "add", "-g", &format!("{name}@{{version}}")]),
        "uv" => cmd(&[
            "uv",
            "tool",
            "upgrade",
            name,
            "--upgrade-package",
            &format!("{name}=={{version}}"),
        ]),
        "dotnet" => cmd(&[
            "dotnet",
            "tool",
            "update",
            "--global",
            name,
            "--version",
            "{version}",
        ]),
        "cargo" => cmd(&[
            "cargo",
            "install",
            name,
            "--locked",
            "--version",
            "{version}",
        ]),
        "pipx" => return (cmd(&["pipx", "upgrade", name]), None, None),
        "brew" => {
            let kind = if package.formula {
                "--formula"
            } else {
                "--cask"
            };
            return (cmd(&["brew", "upgrade", kind, name]), None, None);
        }
        _ => unreachable!("unsupported inventory: {manager}"),
    };
    let update = match manager {
        "npm" | "pnpm" => template
            .iter()
            .map(|arg| arg.replace("{version}", "latest"))
            .collect(),
        "uv" => cmd(&["uv", "tool", "upgrade", name]),
        _ => template[..template.len() - 2].to_vec(),
    };
    let rollback = match manager {
        "npm" | "pnpm" => Some(template.clone()),
        "dotnet" => Some([template.as_slice(), &cmd(&["--allow-downgrade"])].concat()),
        "cargo" => Some([template.as_slice(), &cmd(&["--force"])].concat()),
        _ => None,
    };
    (update, Some(template), rollback)
}

pub fn registry(provider: Provider, name: &str) -> Option<String> {
    match provider {
        Provider::Pipx | Provider::Uv => Some(format!("https://pypi.org/pypi/{name}/json")),
        Provider::Dotnet => Some(format!(
            "https://api.nuget.org/v3-flatcontainer/{}/index.json",
            name.to_ascii_lowercase()
        )),
        Provider::Cargo => Some(format!("https://crates.io/api/v1/crates/{name}/versions")),
        _ => None,
    }
}

pub fn registry_versions(provider: Provider, value: &Value) -> Result<Vec<String>> {
    match provider {
        Provider::Pipx | Provider::Uv => {
            let releases = value["releases"]
                .as_object()
                .context("Thiếu releases trong phản hồi PyPI")?;
            Ok(releases
                .iter()
                .filter(|(_, files)| {
                    files.as_array().is_some_and(|files| {
                        files
                            .iter()
                            .any(|file| file["yanked"].as_bool() != Some(true))
                    })
                })
                .map(|(version, _)| version.to_owned())
                .collect())
        }
        _ => {
            let versions = value["versions"]
                .as_array()
                .context("Thiếu versions trong phản hồi registry")?;
            Ok(versions
                .iter()
                .filter_map(|entry| {
                    if entry["yanked"].as_bool() == Some(true) {
                        return None;
                    }
                    entry.as_str().or(entry["num"].as_str()).map(str::to_owned)
                })
                .collect())
        }
    }
}
