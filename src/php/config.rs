//! What a PHP runtime needs around its executable: php.ini, extensions, the CA
//! file cURL verifies HTTPS with, and the files its owner keeps beside it.

use super::{
    Checkpoint, Entry, LEGACY_RECEIPTS, PhpInfo, RECEIPT, STOCK, file_hash, ini_path, path_key,
    relative_inside, safe_file, sidecar,
};
use crate::state::{Outcome, Transaction};
use anyhow::{Context, Result, ensure};
use regex::bytes::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

/// Where a CA bundle goes when php.ini does not name one.
pub(super) const CA_FILE: &str = "extras/ssl/cacert.pem";

/// Extensions a new php.ini turns on: what Composer and common frameworks need.
const STARTER: [&str; 9] = [
    "curl",
    "fileinfo",
    "mbstring",
    "openssl",
    "pdo_mysql",
    "pdo_pgsql",
    "pdo_sqlite",
    "sqlite3",
    "zip",
];

/// DLLs that ship inside the official Windows packages.
const OFFICIAL: [&str; 37] = [
    "bz2",
    "com_dotnet",
    "curl",
    "dba",
    "enchant",
    "exif",
    "ffi",
    "fileinfo",
    "ftp",
    "gd",
    "gettext",
    "gmp",
    "imap",
    "intl",
    "ldap",
    "mbstring",
    "mysqli",
    "odbc",
    "opcache",
    "openssl",
    "pdo_firebird",
    "pdo_mysql",
    "pdo_odbc",
    "pdo_pgsql",
    "pdo_sqlite",
    "pgsql",
    "phpdbg_webhelper",
    "shmop",
    "snmp",
    "soap",
    "sockets",
    "sodium",
    "sqlite3",
    "sysvshm",
    "tidy",
    "xsl",
    "zip",
];

pub(super) fn official(extension: &str) -> bool {
    OFFICIAL.contains(&&*extension.to_lowercase())
}

/// `C:\php\ext\php_redis.dll`, `php_redis.dll` and `redis` are all `redis`.
pub(super) fn extension_name(value: &str) -> String {
    let name = value
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let name = name.strip_suffix(".dll").unwrap_or(&name);
    match name.strip_prefix("php_").unwrap_or(name) {
        "zend opcache" => "opcache".into(),
        name => name.into(),
    }
}

pub(super) fn dll(directory: &Path, extension: &str) -> PathBuf {
    directory
        .join("ext")
        .join(format!("php_{}.dll", extension_name(extension)))
}

/// The CA file cURL would use, judged from php.ini.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Ca {
    Ready,
    /// cURL is loaded and php.ini names no CA file: every HTTPS call fails.
    Unset,
    /// php.ini names a file inside the runtime that is not there.
    Missing(PathBuf),
    /// php.ini names a file elsewhere that is not there. Not ours to create.
    Elsewhere(PathBuf),
}

pub(super) fn ca(info: &PhpInfo, directory: &Path) -> Ca {
    let named = |value: &Option<String>| {
        value
            .as_ref()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let (cafile, cainfo) = (named(&info.cafile), named(&info.cainfo));
    let mut elsewhere = None;
    for path in [&cafile, &cainfo].into_iter().flatten() {
        if !path.is_absolute() || path.exists() {
            continue;
        }
        match relative_inside(directory, path) {
            Ok(relative) => return Ca::Missing(relative),
            Err(_) => elsewhere = Some(path.clone()),
        }
    }
    if let Some(path) = elsewhere {
        return Ca::Elsewhere(path);
    }
    // An empty `curl.cainfo =` line is a choice, so only a missing one counts.
    if cafile.is_none()
        && info.cainfo.is_none()
        && info
            .modules
            .iter()
            .any(|name| name.eq_ignore_ascii_case("curl"))
    {
        return Ca::Unset;
    }
    Ca::Ready
}

/// A file or folder that an earlier update left behind in its backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Lost {
    entry: Entry,
    backup: PathBuf,
}

impl Lost {
    pub(super) fn path(&self) -> &Path {
        &self.entry.path
    }

    /// Files of the old package that the new one no longer has are not a loss.
    fn owned(&self) -> bool {
        let key = key(&self.entry.path);
        let (first, rest) = key.split_once('/').unwrap_or((&key, ""));
        if rest.is_empty() {
            return !["dev", "ext", "extras", "lib", "sasl2"].contains(&first)
                && ![".dll", ".exe", ".lib", ".pdb", ".txt"]
                    .iter()
                    .any(|suffix| first.ends_with(suffix));
        }
        match first {
            "dev" | "lib" | "sasl2" => false,
            "ext" => {
                self.entry.sha256.is_some()
                    && !(rest.ends_with(".dll") && official(&extension_name(rest)))
            }
            "extras" => {
                self.entry.sha256.is_some()
                    && rest != "ssl/openssl.cnf"
                    && !rest.starts_with("sbom/")
            }
            _ => true,
        }
    }
}

pub(super) fn any_owned(lost: &[Lost]) -> bool {
    lost.iter().any(Lost::owned)
}

fn key(path: &Path) -> String {
    path_key(path).replace('\\', "/")
}

/// DeguEnv's own records. They describe one package and never move to the next.
fn record(path: &Path) -> bool {
    path.parent()
        .is_none_or(|parent| parent.as_os_str().is_empty())
        && path.file_name().is_some_and(|name| {
            [RECEIPT, STOCK]
                .into_iter()
                .chain(LEGACY_RECEIPTS)
                .any(|record| name.eq_ignore_ascii_case(record))
        })
}

/// ICU puts its version in the DLL names, so the old set would pile up (40 MB
/// each) beside the new one. Every official package brings its own.
fn icu(path: &Path) -> bool {
    let key = key(path);
    key.starts_with("icu") && key.ends_with(".dll") && !key.contains('/')
}

/// Files that updates before 0.4.1 dropped: they were in the runtime before the
/// update, not in the one that replaced it, and are still missing today.
pub(super) fn lost(directory: &Path, history: &[Transaction]) -> Vec<Lost> {
    let mut settled = BTreeSet::new();
    let mut lost = Vec::new();
    let updates = history.iter().filter_map(|entry| {
        let checkpoint = entry.php.as_ref()?;
        (entry.manager == "php-portable"
            && entry.status == Outcome::Updated
            && path_key(&checkpoint.directory) == path_key(directory))
        .then_some((entry, checkpoint))
    });
    for (entry, checkpoint) in updates {
        let Checkpoint {
            original,
            replacement,
            ..
        } = checkpoint;
        // What a newer update delivered was there; if it is gone, its owner
        // removed it.
        settled.extend(replacement.iter().map(|file| key(&file.path)));
        let Ok(backup) = sidecar(directory, "backup", &entry.id) else {
            continue;
        };
        if entry.action == "rollback" || !backup.is_dir() {
            continue;
        }
        for file in original {
            if !record(&file.path)
                && !icu(&file.path)
                && !directory.join(&file.path).exists()
                && settled.insert(key(&file.path))
            {
                lost.push(Lost {
                    entry: file.clone(),
                    backup: backup.clone(),
                });
            }
        }
    }
    lost
}

/// Copies everything the new package does not bring from the old runtime:
/// php.ini, extra DLLs, the CA file, Composer, session folders. Files listed in
/// `stock` belong to the old package itself and stay behind.
pub(super) fn carry(
    files: &[Entry],
    original: &Path,
    stage: &Path,
    stock: Option<&[Entry]>,
    cancel: &AtomicBool,
) -> Result<usize> {
    let stock: BTreeMap<_, _> = stock
        .unwrap_or_default()
        .iter()
        .map(|file| (key(&file.path), &file.sha256))
        .collect();
    let mut copied = 0;
    for file in files {
        if record(&file.path)
            || icu(&file.path)
            || stock.get(&key(&file.path)) == Some(&&file.sha256)
        {
            continue;
        }
        copied += usize::from(copy(file, original, stage, cancel)?);
    }
    Ok(copied)
}

/// Copies a whole runtime, records included.
pub(super) fn copy_all(files: &[Entry], from: &Path, to: &Path, cancel: &AtomicBool) -> Result<()> {
    for file in files {
        copy(file, from, to, cancel)?;
    }
    Ok(())
}

pub(super) fn restore_lost(lost: &[Lost], stage: &Path, cancel: &AtomicBool) -> Result<usize> {
    let mut copied = 0;
    for file in lost {
        copied += usize::from(copy(&file.entry, &file.backup, stage, cancel)?);
    }
    Ok(copied)
}

/// Copies one entry unless the target already has it. Returns whether a file
/// was written.
fn copy(file: &Entry, from: &Path, to: &Path, cancel: &AtomicBool) -> Result<bool> {
    super::cancel_check(cancel)?;
    let target = to.join(&file.path);
    if target.exists() {
        return Ok(false);
    }
    let Some(sha256) = &file.sha256 else {
        fs::create_dir_all(target)?;
        return Ok(false);
    };
    let source = from.join(&file.path);
    safe_file(&source)?;
    fs::create_dir_all(target.parent().context("File không có thư mục đích")?)?;
    fs::copy(&source, &target)
        .with_context(|| format!("Không chép được {}", file.path.display()))?;
    ensure!(
        file_hash(&mut File::open(&target)?, cancel)? == *sha256,
        "File đã đổi trong khi chuyển sang bản mới: {}",
        file.path.display()
    );
    Ok(true)
}

/// Adds `line` after the commented-out example of `directive`, or at the end.
/// Every other byte of the file stays as it was.
fn add(ini: &mut Vec<u8>, example: &str, section: &str, line: &str) {
    let eol = if ini.windows(2).any(|pair| pair == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let example = Regex::new(&format!(r"(?im)^[ \t]*;[ \t]*{example}[^\r\n]*(\r?\n|\z)"))
        .expect("valid directive pattern");
    if let Some(found) = example.find(ini) {
        let at = found.end();
        let text = if found.as_bytes().ends_with(b"\n") {
            format!("{line}{eol}")
        } else {
            format!("{eol}{line}{eol}")
        };
        ini.splice(at..at, text.into_bytes());
        return;
    }
    if !ini.is_empty() && !ini.ends_with(b"\n") {
        ini.extend_from_slice(eol.as_bytes());
    }
    // A plain section header ends a [PATH=…] or [HOST=…] block above it.
    ini.extend_from_slice(format!("{eol}[{section}]{eol}{line}{eol}").as_bytes());
}

pub(super) fn add_extension(ini: &mut Vec<u8>, extension: &str) {
    let name = extension_name(extension);
    let directive = if ["opcache", "xdebug"].contains(&&*name) {
        "zend_extension"
    } else {
        "extension"
    };
    add(
        ini,
        &format!(r"{directive}[ \t]*=[ \t]*(?:php_)?{name}(?-u:\b)"),
        "PHP",
        &format!("{directive}={name}"),
    );
}

pub(super) fn add_extension_dir(ini: &mut Vec<u8>) {
    add(
        ini,
        r#"extension_dir[ \t]*=[ \t]*"ext""#,
        "PHP",
        "extension_dir = \"ext\"",
    );
}

pub(super) fn add_ca(ini: &mut Vec<u8>, path: &Path) -> Result<()> {
    let line = format!("curl.cainfo = \"{}\"", ini_path(path)?);
    add(ini, r"curl\.cainfo[ \t]*=", "curl", &line);
    Ok(())
}

/// A first php.ini, made from the example inside the package.
pub(super) fn starter(directory: &Path) -> Result<Vec<u8>> {
    let mut ini = match fs::read(directory.join("php.ini-development")) {
        Ok(ini) => ini,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => b"[PHP]\r\n".to_vec(),
        Err(error) => return Err(error.into()),
    };
    add_extension_dir(&mut ini);
    for extension in STARTER {
        if dll(directory, extension).is_file() {
            add_extension(&mut ini, extension);
        }
    }
    Ok(ini)
}

#[cfg(test)]
mod tests {
    use super::*;

    static RUN: AtomicBool = AtomicBool::new(false);

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (name, text) in files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    fn root() -> (tempfile::TempDir, PathBuf) {
        let work = tempfile::tempdir().unwrap();
        // Windows runners hand out short names such as RUNNER~1.
        let path = work.path().canonicalize().unwrap();
        let path = path
            .to_str()
            .unwrap()
            .trim_start_matches(r"\\?\")
            .to_owned();
        (work, path.into())
    }

    fn info(value: serde_json::Value) -> PhpInfo {
        let mut base = serde_json::json!({
            "version": "8.4.1", "binary": "php.exe", "ini": null, "scanned": null,
            "extdir": "ext", "modules": ["Core", "curl"], "zend": [],
            "cainfo": null, "cafile": null, "extdir_set": true,
        });
        base.as_object_mut()
            .unwrap()
            .extend(value.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    fn text(ini: Vec<u8>) -> String {
        String::from_utf8(ini).unwrap()
    }

    #[test]
    fn everything_the_package_lacks_moves_to_the_new_runtime() {
        let (_work, root) = root();
        let (old, new) = (root.join("php"), root.join("stage"));
        let ini = "[PHP]\r\nextension=redis\r\n";
        write(
            &old,
            &[
                ("php.exe", "old"),
                ("php.ini", ini),
                ("cacert.pem", "ca"),
                ("composer.phar", "composer"),
                ("ext/php_curl.dll", "old curl"),
                ("ext/php_redis.dll", "redis"),
                ("icudt75.dll", "old icu"),
                ("dropped.dll", "stock"),
                (RECEIPT, "{}"),
                (STOCK, "[]"),
            ],
        );
        fs::create_dir_all(old.join("tmp/sessions")).unwrap();
        write(
            &new,
            &[
                ("php.exe", "new"),
                ("ext/php_curl.dll", "new curl"),
                ("icudt77.dll", "new icu"),
            ],
        );
        let files = super::super::manifest(&old, &RUN).unwrap();
        let stock: Vec<_> = files
            .iter()
            .filter(|file| file.path == Path::new("dropped.dll"))
            .cloned()
            .collect();
        assert_eq!(carry(&files, &old, &new, Some(&stock), &RUN).unwrap(), 4);
        let read = |name: &str| fs::read_to_string(new.join(name)).unwrap();
        assert_eq!(read("php.ini"), ini);
        assert_eq!(read("cacert.pem"), "ca");
        assert_eq!(read("composer.phar"), "composer");
        assert_eq!(read("ext/php_redis.dll"), "redis");
        assert_eq!(read("php.exe"), "new");
        assert_eq!(read("ext/php_curl.dll"), "new curl");
        assert!(new.join("tmp/sessions").is_dir());
        for name in ["icudt75.dll", "dropped.dll", RECEIPT, STOCK] {
            assert!(!new.join(name).exists(), "{name}");
        }
    }

    #[test]
    fn a_file_that_changes_while_it_is_copied_stops_the_update() {
        let (_work, root) = root();
        let (old, new) = (root.join("php"), root.join("stage"));
        write(&old, &[("php.ini", "before")]);
        fs::create_dir(&new).unwrap();
        let files = super::super::manifest(&old, &RUN).unwrap();
        fs::write(old.join("php.ini"), "after").unwrap();
        assert!(carry(&files, &old, &new, None, &RUN).is_err());
    }

    fn update(id: &str, directory: &Path, before: &[Entry], after: &[Entry]) -> Transaction {
        serde_json::from_value(serde_json::json!({
            "id": id, "toolId": "php", "manager": "php-portable", "resource": "php",
            "source": "", "action": "update", "before": "8.4.1", "target": "8.4.2",
            "after": "8.4.2", "status": "updated", "step": "verify", "error": null,
            "startedAt": "", "finishedAt": null,
            "php": {"directory": directory, "ini": "php.ini",
                    "original": before, "replacement": after},
        }))
        .unwrap()
    }

    #[test]
    fn files_dropped_by_an_older_version_come_back_from_its_backup() {
        let (_work, root) = root();
        let php = root.join("php");
        let backup = root.join(".deguenv-php-backup-one");
        write(
            &backup,
            &[
                ("php.exe", "old"),
                ("cacert.pem", "ca"),
                ("removed-later.txt", "x"),
                ("ext/php_redis.dll", "redis"),
            ],
        );
        write(&php, &[("php.exe", "new")]);
        let before = super::super::manifest(&backup, &RUN).unwrap();
        let after = super::super::manifest(&php, &RUN).unwrap();
        let first = update("one", &php, &before, &after);
        // A later update did deliver this file, so its owner deleted it.
        let kept: Vec<_> = before
            .iter()
            .filter(|file| file.path == Path::new("removed-later.txt"))
            .cloned()
            .collect();
        let second = update("two", &php, &after, &kept);
        let found = lost(&php, &[second, first.clone()]);
        let names: BTreeSet<_> = found.iter().map(|file| key(file.path())).collect();
        assert_eq!(
            names,
            ["cacert.pem", "ext", "ext/php_redis.dll"]
                .map(String::from)
                .into()
        );
        assert!(any_owned(&found));
        assert_eq!(restore_lost(&found, &php, &RUN).unwrap(), 2);
        assert_eq!(fs::read_to_string(php.join("cacert.pem")).unwrap(), "ca");

        assert!(lost(&root.join("other"), std::slice::from_ref(&first)).is_empty());
        fs::remove_dir_all(&backup).unwrap();
        fs::remove_file(php.join("cacert.pem")).unwrap();
        assert!(lost(&php, &[first]).is_empty());
    }

    #[test]
    fn files_the_official_package_stopped_shipping_are_not_a_loss() {
        let lost = |path: &str| Lost {
            entry: Entry {
                path: path.into(),
                sha256: Some(String::new()),
            },
            backup: PathBuf::new(),
        };
        for path in [
            "glib-2.dll",
            "news.txt",
            "extras/ssl/openssl.cnf",
            "extras/sbom/php.cdx.json",
            "ext/php_imap.dll",
            "dev/php8.lib",
        ] {
            assert!(!any_owned(&[lost(path)]), "{path}");
        }
        for path in [
            "cacert.pem",
            "extras/ssl/cacert.pem",
            "composer.bat",
            "ext/php_redis.dll",
            "tmp/keep",
        ] {
            assert!(any_owned(&[lost(path)]), "{path}");
        }
    }

    #[test]
    fn additions_leave_every_existing_byte_alone() {
        // \xE9 is not UTF-8: files saved by old editors must still work.
        let mut ini = b"[PHP]\r\n; caf\xE9\r\nmemory_limit=1G\r\n;extension=pdo_mysql\r\n;extension=mysqli\r\n[curl]\r\n;curl.cainfo =\r\nlast=1".to_vec();
        add_extension(&mut ini, "MySQLi");
        add_ca(&mut ini, Path::new(r"C:\php\extras/ssl/cacert.pem")).unwrap();
        assert_eq!(
            ini,
            b"[PHP]\r\n; caf\xE9\r\nmemory_limit=1G\r\n;extension=pdo_mysql\r\n;extension=mysqli\r\nextension=mysqli\r\n[curl]\r\n;curl.cainfo =\r\ncurl.cainfo = \"C:/php/extras/ssl/cacert.pem\"\r\nlast=1"
        );
        let mut ini = b"a=1\n[PATH=C:\\www]\nb=2".to_vec();
        add_extension(&mut ini, "opcache");
        assert_eq!(
            text(ini),
            "a=1\n[PATH=C:\\www]\nb=2\n\n[PHP]\nzend_extension=opcache\n"
        );
    }

    #[test]
    fn a_first_ini_enables_only_extensions_the_package_has() {
        let (_work, root) = root();
        write(
            &root,
            &[
                (
                    "php.ini-development",
                    "[PHP]\r\n; extension_dir = \"./\"\r\n; On windows:\r\n;extension_dir = \"ext\"\r\n;extension=bz2\r\n;extension=curl\r\n;extension=zip\r\n",
                ),
                ("ext/php_curl.dll", ""),
                ("ext/php_bz2.dll", ""),
            ],
        );
        assert_eq!(
            text(starter(&root).unwrap()),
            "[PHP]\r\n; extension_dir = \"./\"\r\n; On windows:\r\n;extension_dir = \"ext\"\r\nextension_dir = \"ext\"\r\n;extension=bz2\r\n;extension=curl\r\nextension=curl\r\n;extension=zip\r\n"
        );
    }

    #[test]
    fn ca_state_follows_php_ini() {
        let (_work, root) = root();
        let php = root.join("php");
        write(&php, &[("here.pem", "ca")]);
        let path = |name: &str| php.join(name).to_str().unwrap().to_owned();
        let state = |value| ca(&info(value), &php);
        assert_eq!(state(serde_json::json!({})), Ca::Unset);
        assert_eq!(state(serde_json::json!({"modules": ["Core"]})), Ca::Ready);
        assert_eq!(state(serde_json::json!({"cainfo": ""})), Ca::Ready);
        assert_eq!(
            state(serde_json::json!({"cafile": path("here.pem")})),
            Ca::Ready
        );
        assert_eq!(
            state(serde_json::json!({"cainfo": path("ssl/gone.pem")})),
            Ca::Missing(Path::new("ssl").join("gone.pem"))
        );
        let outside = root.join("gone.pem");
        assert_eq!(
            state(serde_json::json!({"cainfo": outside.to_str().unwrap()})),
            Ca::Elsewhere(outside)
        );
    }
}
