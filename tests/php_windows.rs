//! Updates real Windows PHP builds from windows.php.net with the real binary.
//! These tests download about 60 MiB, so they are ignored by default; CI runs
//! them on Windows with `cargo test --test php_windows -- --ignored`.
#![cfg(windows)]

use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::LazyLock,
    time::Duration,
};

const OLD: &str = "8.4.1";
const OLD_ZIP: &str =
    "https://downloads.php.net/~windows/releases/archives/php-8.4.1-nts-Win32-vs17-x64.zip";
/// The last release that dropped the user's files.
const BEFORE_FIX: &str =
    "https://github.com/cmm-cmm/DeguEnv/releases/download/v0.4.0/deguenv-v0.4.0-windows-x86_64.zip";
const FILE_SHARE_READ: u32 = 1;
const CA: &str = "https://curl.se/ca/cacert.pem";

fn get(url: &str) -> Vec<u8> {
    let mut last = None;
    for attempt in 0..4 {
        std::thread::sleep(Duration::from_secs(attempt * 5));
        let result = ureq::get(url)
            .config()
            .timeout_global(Some(Duration::from_secs(180)))
            .build()
            .call()
            .map_err(|error| error.to_string())
            .and_then(|mut response| {
                let mut body = Vec::new();
                response
                    .body_mut()
                    .as_reader()
                    .read_to_end(&mut body)
                    .map_err(|error| error.to_string())?;
                Ok(body)
            });
        match result {
            Ok(body) => return body,
            Err(error) => last = Some(error),
        }
    }
    panic!("{url}: {last:?}");
}

static OLD_PACKAGE: LazyLock<Vec<u8>> = LazyLock::new(|| get(OLD_ZIP));
static BEFORE_FIX_PACKAGE: LazyLock<Vec<u8>> = LazyLock::new(|| get(BEFORE_FIX));
static CA_BUNDLE: LazyLock<Vec<u8>> = LazyLock::new(|| get(CA));

struct Machine {
    work: tempfile::TempDir,
}

impl Machine {
    /// A fresh PHP the way people install it: the official ZIP, unpacked.
    fn new() -> Self {
        let work = tempfile::Builder::new()
            .prefix("deguenv-php-test")
            .tempdir_in(std::env::var_os("RUNNER_TEMP").unwrap_or_else(|| "C:\\".into()))
            .unwrap();
        let machine = Self { work };
        zip::ZipArchive::new(Cursor::new(&*OLD_PACKAGE))
            .unwrap()
            .extract(machine.php())
            .unwrap();
        fs::write(
            machine.work.path().join("config.json"),
            json!({
                "groups": {"php": ["php"]},
                "providers": [],
                "includeNpm": false,
                "timeoutSeconds": 600,
                "scanTimeoutSeconds": 60,
            })
            .to_string(),
        )
        .unwrap();
        machine
    }

    fn php(&self) -> PathBuf {
        self.work.path().join("php")
    }

    fn ini(&self) -> PathBuf {
        self.php().join("php.ini")
    }

    fn command(&self, program: impl AsRef<Path>) -> Command {
        let mut command = Command::new(program.as_ref());
        command
            .current_dir(self.work.path())
            .env(
                "PATH",
                format!("{};C:\\Windows\\System32", self.php().display()),
            )
            .env("LOCALAPPDATA", self.work.path().join("local"))
            .env_remove("PHPRC")
            .env_remove("PHP_INI_SCAN_DIR");
        command
    }

    fn deguenv(&self, args: &[&str]) -> Output {
        self.deguenv_at(env!("CARGO_BIN_EXE_deguenv").as_ref(), args)
    }

    fn deguenv_at(&self, program: &Path, args: &[&str]) -> Output {
        let output = self
            .command(program)
            .args(["--config", "config.json", "--data-dir", "data", "--no-tui"])
            .args(args)
            .output()
            .unwrap();
        eprintln!(
            "deguenv {args:?} -> {}\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| !line.contains("\"sha256\"") && !line.contains("\"path\""))
                .collect::<Vec<_>>()
                .join("\n"),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn scan(&self) -> Value {
        let output = self.deguenv(&["--check", "--group", "php", "--json"]);
        let tools: Value = serde_json::from_slice(&output.stdout).unwrap();
        tools[0].clone()
    }

    fn update(&self) -> Value {
        let output = self.deguenv(&["--group", "php", "--yes", "--json"]);
        let session: Value = serde_json::from_slice(&output.stdout).unwrap();
        session["tools"][0].clone()
    }

    fn update_ok(&self) {
        let result = self.update();
        assert_eq!(result["status"], "updated", "{}", result["error"]);
        self.assert_no_stage();
        let scan = self.scan();
        assert_eq!(scan["status"], "current", "{}", scan["detail"]);
        assert_eq!(scan["php"]["repair"], Value::Null);
    }

    fn assert_no_stage(&self) {
        for entry in fs::read_dir(self.work.path()).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            assert!(!name.starts_with(".deguenv-php-stage"), "{name}");
        }
    }

    fn write(&self, name: &str, data: impl AsRef<[u8]>) {
        let path = self.php().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.php().join(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
    }

    /// php.ini, a CA file, an extension of its own, Composer and a session
    /// folder: what a PHP that has been used for a while looks like.
    fn furnish(&self) -> Vec<u8> {
        self.write("ssl/cacert.pem", &*CA_BUNDLE);
        self.write("composer.phar", "composer");
        self.write("tmp/note.txt", "mine");
        fs::create_dir(self.php().join("sessions")).unwrap();
        let bz2 = self.read("ext/php_bz2.dll");
        self.write("ext/php_mine.dll", &bz2);
        self.write("ext/php_spare.dll", &bz2);
        let root = self.php().display().to_string();
        let mut ini = format!(
            "[PHP]\r\nextension_dir = \"ext\"\r\nmemory_limit = 777M\r\nextension=curl\r\n\
             extension=mbstring\r\nextension=openssl\r\nextension=mine\r\n;extension=gd\r\n\
             zend_extension=opcache\r\nsession.save_path = \"{root}\\sessions\"\r\n\
             curl.cainfo = \"{root}\\ssl\\cacert.pem\"\r\n"
        )
        .into_bytes();
        // A comment saved by an old editor, not valid UTF-8.
        ini.extend(b"; caf\xE9\r\n");
        fs::write(self.ini(), &ini).unwrap();
        assert_eq!(self.curl(), "ok");
        ini
    }

    fn assert_furnished(&self, ini: &[u8]) {
        assert!(fs::read(self.ini()).unwrap() == ini, "php.ini changed");
        assert!(self.read("ssl/cacert.pem") == *CA_BUNDLE);
        assert_eq!(self.read("composer.phar"), b"composer");
        assert_eq!(self.read("tmp/note.txt"), b"mine");
        assert!(self.php().join("sessions").is_dir());
        assert!(self.php().join("ext/php_spare.dll").is_file());
        let modules = self.modules();
        for name in ["curl", "mbstring", "openssl", "bz2", "zend opcache"] {
            assert!(modules.iter().any(|module| module == name), "{name}");
        }
        assert_eq!(self.run("echo ini_get('memory_limit');"), "777M");
        assert_eq!(self.curl(), "ok");
    }

    /// Runs PHP exactly like a user would: no `-c`, no `-n`.
    fn run(&self, code: &str) -> String {
        let output = self
            .command(self.php().join("php.exe"))
            .args(["-r", code])
            .output()
            .unwrap();
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
        .trim()
        .to_owned()
    }

    fn version(&self) -> String {
        self.run("echo PHP_VERSION;")
    }

    fn modules(&self) -> Vec<String> {
        self.run("echo strtolower(implode(',', get_loaded_extensions()));")
            .split(',')
            .map(|name| name.trim().to_owned())
            .collect()
    }

    fn curl(&self) -> String {
        self.run(
            "$c = curl_init('https://www.php.net/'); \
             curl_setopt_array($c, [CURLOPT_RETURNTRANSFER => true, CURLOPT_NOBODY => true]); \
             curl_exec($c); echo curl_errno($c) ? curl_error($c) : 'ok';",
        )
    }
}

#[test]
#[ignore = "downloads real PHP builds"]
fn update_keeps_the_ini_extensions_ca_and_own_files_and_rolls_back() {
    let machine = Machine::new();
    let ini = machine.furnish();
    machine.update_ok();
    assert_ne!(machine.version(), OLD);
    machine.assert_furnished(&ini);
    assert!(!machine.php().join("icudt75.dll").exists());

    machine.deguenv(&["--rollback", "php", "--yes", "--json"]);
    assert_eq!(machine.version(), OLD);
    machine.assert_furnished(&ini);
}

#[test]
#[ignore = "downloads real PHP builds"]
fn php_without_an_ini_gets_one_that_works() {
    let machine = Machine::new();
    assert!(!machine.ini().exists());
    let scan = machine.scan();
    assert_eq!(scan["status"], "outdated", "{}", scan["detail"]);
    machine.update_ok();
    assert_ne!(machine.version(), OLD);
    let modules = machine.modules();
    for name in [
        "curl",
        "fileinfo",
        "mbstring",
        "openssl",
        "pdo_mysql",
        "pdo_pgsql",
        "pdo_sqlite",
        "sqlite3",
        "zip",
    ] {
        assert!(modules.iter().any(|module| module == name), "{name}");
    }
    assert_eq!(machine.curl(), "ok");
}

#[test]
#[ignore = "downloads real PHP builds"]
fn an_ini_without_a_ca_or_a_dll_is_completed_and_keeps_its_lines() {
    let machine = Machine::new();
    let ini = "[PHP]\r\nextension_dir = \"ext\"\r\nextension=curl\r\nextension=intl\r\n;curl.cainfo =\r\n; end\r\n";
    fs::write(machine.ini(), ini).unwrap();
    fs::remove_file(machine.php().join("ext/php_intl.dll")).unwrap();
    assert_ne!(machine.curl(), "ok");
    machine.update_ok();
    let ca = machine.php().display().to_string().replace('\\', "/") + "/extras/ssl/cacert.pem";
    assert_eq!(
        fs::read_to_string(machine.ini()).unwrap(),
        ini.replace(
            ";curl.cainfo =\r\n",
            &format!(";curl.cainfo =\r\ncurl.cainfo = \"{ca}\"\r\n")
        )
    );
    assert_eq!(machine.curl(), "ok");
    assert!(machine.modules().iter().any(|module| module == "intl"));

    // The newest version can lose a DLL as well; the package brings it back.
    fs::remove_file(machine.php().join("ext/php_intl.dll")).unwrap();
    assert_eq!(machine.scan()["status"], "outdated");
    machine.update_ok();
    assert!(machine.modules().iter().any(|module| module == "intl"));
}

#[test]
#[ignore = "downloads real PHP builds"]
fn a_runtime_updated_by_an_older_deguenv_gets_its_files_back() {
    let machine = Machine::new();
    let ini = machine.furnish();
    let old = machine.work.path().join("old");
    zip::ZipArchive::new(Cursor::new(&*BEFORE_FIX_PACKAGE))
        .unwrap()
        .extract(&old)
        .unwrap();
    // 0.4.0 stops at a byte that is not UTF-8.
    let plain = &ini[..ini.len() - b"; caf\xE9\r\n".len()];
    fs::write(machine.ini(), plain).unwrap();
    machine.deguenv_at(
        &old.join("deguenv.exe"),
        &["--group", "php", "--yes", "--json"],
    );
    assert_ne!(machine.version(), OLD);
    assert_ne!(machine.curl(), "ok");
    assert!(!machine.php().join("composer.phar").exists());
    let rewritten = fs::read(machine.ini()).unwrap();

    let scan = machine.scan();
    assert_eq!(scan["status"], "outdated", "{}", scan["detail"]);
    assert_eq!(scan["target"], scan["current"]);
    machine.update_ok();
    machine.assert_furnished(&rewritten);
}

#[test]
#[ignore = "downloads real PHP builds"]
fn a_failed_update_leaves_php_as_it_was_and_no_folders_behind() {
    let machine = Machine::new();
    let ini = machine.furnish();
    // Another program reads php.ini and does not let anyone move it.
    let held = std::os::windows::fs::OpenOptionsExt::share_mode(
        fs::OpenOptions::new().read(true),
        FILE_SHARE_READ,
    )
    .open(machine.ini())
    .unwrap();
    let result = machine.update();
    drop(held);
    assert_eq!(result["status"], "failed");
    assert_eq!(machine.version(), OLD);
    machine.assert_furnished(&ini);
    machine.assert_no_stage();
}
