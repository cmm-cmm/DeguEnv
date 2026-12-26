//! Updates real copies of DeguEnv from a local server that stands in for
//! GitHub Releases and the npm registry. The "new version" is a tiny program
//! that only answers `--version`.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU8, Ordering},
    },
    thread,
    time::Duration,
};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const NEXT: &str = "99.0.0";
const EXE: &str = if cfg!(windows) {
    "deguenv.exe"
} else {
    "deguenv"
};
const PLATFORM: &str = if cfg!(windows) {
    "windows-x86_64.zip"
} else if cfg!(target_arch = "aarch64") {
    "linux-aarch64.tar.gz"
} else {
    "linux-x86_64.tar.gz"
};

enum Reply {
    Body(Vec<u8>),
    Redirect(String),
    /// The version list of the platform package around a release.
    Listing {
        without: Vec<u8>,
        with: Vec<u8>,
        gap: Gap,
    },
}

/// npm's servers can list the new `deguenv` before its platform package.
#[derive(Clone, Default)]
struct Gap(Arc<AtomicU8>);

impl Gap {
    const CLOSED: u8 = 0;
    const OPEN: u8 = 1;
    /// DeguEnv's own look gets the new list, the package manager the old one.
    const OPEN_FOR_MANAGERS: u8 = 2;

    fn set(&self, state: u8) {
        self.0.store(state, Ordering::Relaxed);
    }
}

/// Serves fixed replies on a loopback port until the test process ends.
fn serve(routes: impl FnOnce(&str) -> HashMap<String, Reply>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let routes = Arc::new(routes(&base));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let routes = routes.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut stream = stream;
                let mut request = String::new();
                let _ = reader.read_line(&mut request);
                let mut line = String::new();
                let mut own = false;
                while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                    own |= line.to_lowercase().starts_with("user-agent: deguenv/");
                    line.clear();
                }
                let path = request.split(' ').nth(1).unwrap_or_default();
                let path = path.to_lowercase().replace("%2f", "/");
                let (status, extra, body): (_, _, &[u8]) = match routes.get(&path) {
                    Some(Reply::Body(body)) => ("200 OK", String::new(), body),
                    Some(Reply::Redirect(to)) => ("302 Found", format!("Location: {to}\r\n"), b""),
                    Some(Reply::Listing { without, with, gap }) => {
                        let body = match gap.0.load(Ordering::Relaxed) {
                            Gap::CLOSED => with,
                            Gap::OPEN_FOR_MANAGERS if own => with,
                            _ => without,
                        };
                        ("200 OK", String::new(), body)
                    }
                    None => ("404 Not Found", String::new(), b"{}"),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            });
        }
    });
    base
}

/// A program that reports `version`, built once per version.
fn program(version: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("next.rs");
    fs::write(
        &source,
        format!("fn main() {{ println!(\"deguenv {version}\"); }}"),
    )
    .unwrap();
    let output = dir.path().join(EXE);
    let status = Command::new("rustc")
        .args(["--edition", "2021", "-C", "strip=symbols", "-o"])
        .arg(&output)
        .arg(&source)
        .status()
        .expect("run rustc");
    assert!(status.success());
    fs::read(output).unwrap()
}

static NEXT_PROGRAM: LazyLock<Vec<u8>> = LazyLock::new(|| program(NEXT));

fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(encoder);
    for (name, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        tar.append_data(&mut header, name, *data).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

/// A release archive laid out like the ones release.yml builds.
fn archive(binary: &[u8]) -> Vec<u8> {
    if cfg!(windows) {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, data) in [("README.md", b"readme".as_slice()), (EXE, binary)] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    } else {
        tar_gz(&[("./README.md", b"readme"), ("./deguenv", binary)])
    }
}

fn releases(archive: Vec<u8>, sha256: Option<String>) -> String {
    let asset = format!("deguenv-v{NEXT}-{PLATFORM}");
    let hash = sha256.unwrap_or_else(|| format!("{:x}", Sha256::digest(&archive)));
    serve(|base| {
        HashMap::from([
            (
                "/latest".into(),
                Reply::Redirect(format!("{base}/tag/v{NEXT}")),
            ),
            (
                format!("/download/v{NEXT}/sha256sums"),
                Reply::Body(format!("{hash}  {asset}\n").into_bytes()),
            ),
            // GitHub redirects downloads to its file host.
            (
                format!("/download/v{NEXT}/{}", asset.to_lowercase()),
                Reply::Redirect(format!("{base}/files/archive")),
            ),
            ("/files/archive".into(), Reply::Body(archive)),
        ])
    })
}

fn isolated(program: impl AsRef<std::ffi::OsStr>, work: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(work)
        .env("LOCALAPPDATA", work.join("local"))
        .env("APPDATA", work.join("roaming"))
        .env("XDG_DATA_HOME", work.join("local"))
        .env("HOME", work)
        .env("npm_config_cache", work.join("npm-cache"))
        .env("npm_config_userconfig", work.join("npmrc"))
        .env("npm_config_update_notifier", "false")
        .env_remove("npm_config_prefix")
        .env_remove("DEGUENV_BINARY");
    command
}

fn version_of(exe: &Path) -> String {
    let output = Command::new(exe).arg("--version").output().unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn text(output: &Output) -> String {
    format!(
        "{}\nstdout={}\nstderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn standalone(work: &Path) -> (PathBuf, PathBuf) {
    let folder = work.join("app folder");
    fs::create_dir_all(&folder).unwrap();
    let exe = folder.join(EXE);
    fs::copy(env!("CARGO_BIN_EXE_deguenv"), &exe).unwrap();
    (folder, exe)
}

fn names(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn a_downloaded_binary_replaces_itself_after_the_checksum_matches() {
    let work = tempfile::tempdir().unwrap();
    let (folder, exe) = standalone(work.path());
    let base = releases(archive(&NEXT_PROGRAM), None);
    let run = |exe: &Path, args: &[&str]| {
        let output = isolated(exe, work.path())
            .env("DEGUENV_TEST_RELEASES", &base)
            .args(["--data-dir", "data"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        output
    };

    let plan: Value =
        serde_json::from_slice(&run(&exe, &["--self-update", "--json"]).stdout).unwrap();
    assert_eq!(plan["current"], CURRENT);
    assert_eq!(plan["latest"], NEXT);
    assert_eq!(plan["updateAvailable"], true);
    assert_eq!(plan["channel"], "github-release");
    assert_eq!(plan["automatic"], true);
    // Looking never changes anything.
    run(&exe, &["--self-update", "--yes", "--dry-run"]);
    assert_eq!(version_of(&exe), format!("deguenv {CURRENT}"));

    let session: Value =
        serde_json::from_slice(&run(&exe, &["--self-update", "--yes", "--json"]).stdout).unwrap();
    assert_eq!(session["status"], "updated");
    assert_eq!(version_of(&exe), format!("deguenv {NEXT}"));

    // Another copy in the folder sweeps up what Windows kept locked.
    let second = folder.join(if cfg!(windows) {
        "second.exe"
    } else {
        "second"
    });
    fs::copy(env!("CARGO_BIN_EXE_deguenv"), &second).unwrap();
    run(&second, &["--self-update", "--json"]);
    let mut left = names(&folder);
    left.sort();
    assert_eq!(left.len(), 2, "{left:?}");

    let history: Value =
        serde_json::from_slice(&run(&second, &["--history", "--json"]).stdout).unwrap();
    assert_eq!(history[0]["kind"], "self-update");
    assert_eq!(history[0]["tools"][0]["before"], CURRENT);
    assert_eq!(history[0]["tools"][0]["after"], NEXT);
}

#[test]
fn a_bad_download_leaves_the_installed_binary_alone() {
    let wrong_hash = releases(archive(&NEXT_PROGRAM), Some("0".repeat(64)));
    let wrong_version = releases(archive(&program("1.0.0")), None);
    let not_an_archive = releases(b"<html>sign in</html>".to_vec(), None);
    for (base, reason) in [
        (wrong_hash, "SHA-256"),
        (wrong_version, "1.0.0"),
        (not_an_archive, ""),
    ] {
        let work = tempfile::tempdir().unwrap();
        let (folder, exe) = standalone(work.path());
        let output = isolated(&exe, work.path())
            .env("DEGUENV_TEST_RELEASES", &base)
            .args(["--data-dir", "data", "--self-update", "--yes"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{}", text(&output));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{}",
            text(&output)
        );
        assert_eq!(version_of(&exe), format!("deguenv {CURRENT}"));
        assert_eq!(names(&folder), [EXE]);
    }
}

/// The npm packages of one version, as routes of a registry.
fn npm_packages(base: &str, versions: &[(&str, Vec<u8>)], gap: &Gap) -> HashMap<String, Reply> {
    let (platform, os, cpu) = if cfg!(windows) {
        ("win32-x64", "win32", "x64")
    } else if cfg!(target_arch = "aarch64") {
        ("linux-arm64", "linux", "arm64")
    } else {
        ("linux-x64", "linux", "x64")
    };
    let binary_name = format!("@cmm_cmm/deguenv-{platform}");
    let launcher = fs::read("npm/deguenv/bin/deguenv.js").unwrap();
    let mut routes = HashMap::new();
    let mut lists = HashMap::from([
        ("deguenv".to_owned(), json!({})),
        (binary_name.clone(), json!({})),
    ]);
    for (version, binary) in versions {
        let main = json!({
            "name": "deguenv", "version": version, "bin": { "deguenv": "bin/deguenv.js" },
            "optionalDependencies": { &binary_name: version },
        });
        let native = json!({
            "name": binary_name, "version": version, "os": [os], "cpu": [cpu],
        });
        for (mut manifest, file, data) in [
            (main, "package/bin/deguenv.js".to_owned(), &launcher),
            (native, format!("package/bin/{EXE}"), binary),
        ] {
            let name = manifest["name"].as_str().unwrap().to_owned();
            let tarball = tar_gz(&[
                ("package/package.json", manifest.to_string().as_bytes()),
                (&file, data),
            ]);
            let path = format!("/tarballs/{}-{version}.tgz", name.replace('/', "-"));
            manifest["dist"] = json!({ "tarball": format!("{base}{path}") });
            routes.insert(path.to_lowercase(), Reply::Body(tarball));
            routes.insert(
                format!("/{name}/latest"),
                Reply::Body(manifest.to_string().into_bytes()),
            );
            lists.get_mut(&name).unwrap()[version] = manifest;
        }
    }
    let latest = versions.last().unwrap().0;
    for (name, list) in lists {
        let listing = |latest: &str, versions: &Value| {
            json!({ "name": name, "dist-tags": { "latest": latest }, "versions": versions })
                .to_string()
                .into_bytes()
        };
        let reply = if name == binary_name {
            let mut older = list.clone();
            older.as_object_mut().unwrap().remove(latest);
            Reply::Listing {
                without: listing(versions[0].0, &older),
                with: listing(latest, &list),
                gap: gap.clone(),
            }
        } else {
            Reply::Body(listing(latest, &list))
        };
        routes.insert(format!("/{name}"), reply);
    }
    routes
}

/// The current version installed by real npm from a local registry that also
/// has the next one.
struct NpmCopy {
    work: tempfile::TempDir,
    prefix: PathBuf,
    registry: String,
    gap: Gap,
}

impl NpmCopy {
    fn install() -> Option<Self> {
        let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
        if Command::new(npm).arg("--version").output().is_err() {
            assert!(std::env::var_os("CI").is_none(), "CI needs npm");
            eprintln!("npm is not installed; skipped");
            return None;
        }
        let work = tempfile::tempdir().unwrap();
        let current = fs::read(env!("CARGO_BIN_EXE_deguenv")).unwrap();
        let gap = Gap::default();
        let versions = [(CURRENT, current), (NEXT, NEXT_PROGRAM.to_vec())];
        let registry = serve(|base| npm_packages(base, &versions, &gap));
        // Resolved like npm does, so the paths DeguEnv compares are the same.
        let prefix = work.path().join("npm prefix");
        fs::create_dir_all(&prefix).unwrap();
        let output = isolated(npm, work.path())
            .env("npm_config_registry", &registry)
            .args(["install", "--global", "--prefix"])
            .arg(&prefix)
            .arg(format!("deguenv@{CURRENT}"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        Some(Self {
            work,
            prefix,
            registry,
            gap,
        })
    }

    /// Runs the npm launcher, as someone at a terminal would.
    fn try_run(&self, args: &[&str]) -> Output {
        let launcher = if cfg!(windows) {
            self.prefix.join("deguenv.cmd")
        } else {
            self.prefix.join("bin/deguenv")
        };
        isolated(&launcher, self.work.path())
            .env("npm_config_registry", &self.registry)
            .env("DEGUENV_TEST_PACKAGE_WAIT", "15")
            .args(args)
            .output()
            .unwrap()
    }

    fn run(&self, args: &[&str]) -> String {
        let output = self.try_run(args);
        assert!(output.status.success(), "{}", text(&output));
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[cfg(windows)]
    fn exe(&self) -> PathBuf {
        self.prefix
            .join(r"node_modules\deguenv\node_modules\@cmm_cmm\deguenv-win32-x64\bin")
            .join(EXE)
    }
}

#[test]
fn an_npm_copy_updates_itself_through_npm() {
    let Some(copy) = NpmCopy::install() else {
        return;
    };
    assert_eq!(copy.run(&["--version"]), format!("deguenv {CURRENT}"));

    let plan: Value = serde_json::from_str(&copy.run(&["--self-update", "--json"])).unwrap();
    assert_eq!(plan["channel"], "npm", "{plan}");
    assert_eq!(plan["latest"], NEXT);
    let step = plan["steps"][0].as_str().unwrap();
    assert!(step.contains("npm install --global --prefix"), "{step}");

    let output = copy.run(&["--self-update", "--yes"]);
    assert!(output.contains(NEXT), "{output}");
    assert_eq!(copy.run(&["--version"]), format!("deguenv {NEXT}"));
}

#[test]
fn an_npm_copy_waits_until_its_platform_package_is_published() {
    let Some(copy) = NpmCopy::install() else {
        return;
    };
    copy.gap.set(Gap::OPEN);
    let gap = copy.gap.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(5));
        gap.set(Gap::CLOSED);
    });
    copy.run(&["--self-update", "--yes"]);
    assert_eq!(copy.run(&["--version"]), format!("deguenv {NEXT}"));
}

#[test]
fn an_npm_copy_is_kept_while_its_platform_package_is_missing() {
    let Some(copy) = NpmCopy::install() else {
        return;
    };
    copy.gap.set(Gap::OPEN);
    let output = copy.try_run(&["--self-update", "--yes"]);
    assert_eq!(copy.run(&["--version"]), format!("deguenv {CURRENT}"));
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("chưa có đủ gói"), "{message}");
    assert!(!message.contains("[install]"), "{message}");
}

/// npm can get an older list than the one DeguEnv just saw.
#[test]
fn an_npm_install_without_the_executable_is_undone() {
    let Some(copy) = NpmCopy::install() else {
        return;
    };
    copy.gap.set(Gap::OPEN_FOR_MANAGERS);
    let output = copy.try_run(&["--self-update", "--yes"]);
    assert_eq!(copy.run(&["--version"]), format!("deguenv {CURRENT}"));
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("trở lại bản"), "{message}");

    copy.gap.set(Gap::CLOSED);
    copy.run(&["--self-update", "--yes"]);
    assert_eq!(copy.run(&["--version"]), format!("deguenv {NEXT}"));
}

/// pnpm and Bun skip a missing platform package just like npm does.
#[test]
fn pnpm_and_bun_copies_survive_an_install_without_the_executable() {
    for manager in ["pnpm", "bun"] {
        let Some(program) = on_path(manager) else {
            eprintln!("{manager} is not installed; skipped");
            continue;
        };
        let work = tempfile::tempdir().unwrap();
        let gap = Gap::default();
        gap.set(Gap::OPEN);
        let current = fs::read(env!("CARGO_BIN_EXE_deguenv")).unwrap();
        let versions = [(CURRENT, current), (NEXT, NEXT_PROGRAM.to_vec())];
        let registry = serve(|base| npm_packages(base, &versions, &gap));
        let home = work.path().join(manager);
        let bin = if manager == "bun" {
            home.join("bin")
        } else {
            home.clone()
        };
        fs::create_dir_all(&bin).unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let path = std::env::join_paths(
            [bin.clone()]
                .into_iter()
                .chain(std::env::split_paths(&path)),
        )
        .unwrap();
        let run = |program: &Path, args: &[&str]| {
            isolated(program, work.path())
                .env("npm_config_registry", &registry)
                .env("BUN_CONFIG_REGISTRY", &registry)
                .env("BUN_INSTALL", &home)
                .env("PNPM_HOME", &home)
                .env("PATH", &path)
                .env("DEGUENV_TEST_PACKAGE_WAIT", "1")
                .args(args)
                .output()
                .unwrap()
        };
        let output = run(
            &program,
            &["add", "--global", &format!("deguenv@{CURRENT}")],
        );
        assert!(output.status.success(), "{}", text(&output));
        let launcher = ["deguenv.exe", "deguenv.cmd", "deguenv"]
            .map(|name| bin.join(name))
            .into_iter()
            .find(|launcher| launcher.is_file())
            .unwrap();
        let version = || {
            let output = run(&launcher, &["--version"]);
            assert!(output.status.success(), "{}", text(&output));
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        assert_eq!(version(), format!("deguenv {CURRENT}"));

        for (state, reason) in [
            (Gap::OPEN, "chưa có đủ gói"),
            (Gap::OPEN_FOR_MANAGERS, "trở lại bản"),
        ] {
            gap.set(state);
            let output = run(&launcher, &["--self-update", "--yes"]);
            assert_eq!(version(), format!("deguenv {CURRENT}"), "{}", text(&output));
            assert_eq!(output.status.code(), Some(1), "{}", text(&output));
            let message = String::from_utf8_lossy(&output.stderr);
            assert!(message.contains(reason), "{message}");
        }
        gap.set(Gap::CLOSED);
        let output = run(&launcher, &["--self-update", "--yes"]);
        // Not the exit code: pnpm rewrites `deguenv.cmd` while cmd.exe runs it.
        let done = format!("lên {NEXT}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(&done),
            "{}",
            text(&output)
        );
        assert_eq!(version(), format!("deguenv {NEXT}"));
    }
}

fn on_path(program: &str) -> Option<PathBuf> {
    let names = if cfg!(windows) {
        vec![format!("{program}.exe"), format!("{program}.cmd")]
    } else {
        vec![program.to_owned()]
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .flat_map(|folder| {
            names
                .iter()
                .map(move |name| folder.join(name))
                .collect::<Vec<_>>()
        })
        .find(|path| path.is_file())
}

/// Other programs, such as antivirus scanners, that keep the executable open.
#[cfg(windows)]
mod locked {
    use super::*;
    use std::{
        fs::{File, OpenOptions},
        os::windows::fs::OpenOptionsExt,
        sync::mpsc,
    };

    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;

    /// Others may read and run the file, but not move or delete it.
    fn hold(exe: &Path) -> File {
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(exe)
            .unwrap()
    }

    fn release_after(file: File, time: Duration) {
        thread::spawn(move || {
            thread::sleep(time);
            drop(file);
        });
    }

    /// Opens the unlocked copy as soon as DeguEnv has put it in place of the
    /// running executable, and keeps it for `time`.
    fn hold_the_copy(
        exe: PathBuf,
        aside: PathBuf,
        time: Duration,
    ) -> (mpsc::Sender<()>, thread::JoinHandle<bool>) {
        let (stop, stopped) = mpsc::channel();
        // Windows never opens a running executable for writing.
        let open = |path: &Path| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(FILE_SHARE_READ)
                .open(path)
        };
        let watcher = thread::spawn(move || {
            while stopped.recv_timeout(Duration::from_millis(1))
                == Err(mpsc::RecvTimeoutError::Timeout)
            {
                let moved = names(&aside).iter().any(|name| {
                    name.starts_with(".deguenv-old-") && open(&aside.join(name)).is_err()
                });
                if moved && let Ok(writable) = open(&exe) {
                    // A scanner only reads, so the file can still run.
                    let file = OpenOptions::new()
                        .read(true)
                        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                        .open(&exe)
                        .unwrap();
                    drop(writable);
                    let _ = stopped.recv_timeout(time);
                    drop(file);
                    return true;
                }
            }
            false
        });
        (stop, watcher)
    }

    fn leftovers(folder: &Path) -> Vec<String> {
        names(folder)
            .into_iter()
            .filter(|name| name.starts_with('.'))
            .collect()
    }

    fn update_standalone(work: &Path, exe: &Path) -> Output {
        let base = releases(archive(&NEXT_PROGRAM), None);
        isolated(exe, work)
            .env("DEGUENV_TEST_RELEASES", &base)
            .args(["--data-dir", "data", "--self-update", "--yes"])
            .output()
            .unwrap()
    }

    #[test]
    fn a_downloaded_binary_waits_for_a_short_lock() {
        let work = tempfile::tempdir().unwrap();
        let (_, exe) = standalone(work.path());
        release_after(hold(&exe), Duration::from_secs(6));
        let output = update_standalone(work.path(), &exe);
        assert!(output.status.success(), "{}", text(&output));
        assert_eq!(version_of(&exe), format!("deguenv {NEXT}"));
    }

    #[test]
    fn a_downloaded_binary_that_stays_locked_is_kept() {
        let work = tempfile::tempdir().unwrap();
        let (folder, exe) = standalone(work.path());
        let lock = hold(&exe);
        let output = update_standalone(work.path(), &exe);
        assert_explained(&output, &exe);
        assert_eq!(version_of(&exe), format!("deguenv {CURRENT}"));
        assert_eq!(names(&folder), [EXE]);
        drop(lock);
        let output = update_standalone(work.path(), &exe);
        assert!(output.status.success(), "{}", text(&output));
    }

    #[test]
    fn an_npm_copy_waits_for_a_short_lock() {
        let copy = NpmCopy::install().unwrap();
        release_after(hold(&copy.exe()), Duration::from_secs(6));
        copy.run(&["--self-update", "--yes"]);
        assert_eq!(copy.run(&["--version"]), format!("deguenv {NEXT}"));
    }

    #[test]
    fn an_npm_copy_that_stays_locked_is_kept() {
        let copy = NpmCopy::install().unwrap();
        let lock = hold(&copy.exe());
        let output = copy.try_run(&["--self-update", "--yes"]);
        assert_explained(&output, &copy.exe());
        assert_eq!(copy.run(&["--version"]), format!("deguenv {CURRENT}"));
        assert!(leftovers(&copy.prefix).is_empty());
        drop(lock);
        copy.run(&["--self-update", "--yes"]);
        assert_eq!(copy.run(&["--version"]), format!("deguenv {NEXT}"));
    }

    #[test]
    fn npm_gets_past_a_short_lock_on_the_unlocked_copy() {
        let copy = NpmCopy::install().unwrap();
        let (stop, watcher) =
            hold_the_copy(copy.exe(), copy.prefix.clone(), Duration::from_secs(6));
        let output = copy.try_run(&["--self-update", "--yes"]);
        drop(stop);
        assert!(watcher.join().unwrap(), "the copy was never held");
        assert!(output.status.success(), "{}", text(&output));
        assert_eq!(copy.run(&["--version"]), format!("deguenv {NEXT}"));
    }

    #[test]
    fn an_npm_copy_still_runs_when_npm_cannot_replace_it() {
        let copy = NpmCopy::install().unwrap();
        let (stop, watcher) =
            hold_the_copy(copy.exe(), copy.prefix.clone(), Duration::from_secs(600));
        let output = copy.try_run(&["--self-update", "--yes"]);
        assert_eq!(copy.run(&["--version"]), format!("deguenv {CURRENT}"));
        drop(stop);
        assert!(watcher.join().unwrap(), "the copy was never held");
        assert_explained(&output, &copy.exe());
        assert_eq!(copy.run(&["--version"]), format!("deguenv {CURRENT}"));
    }

    /// The message names the file and says what to do.
    fn assert_explained(output: &Output, exe: &Path) {
        assert_eq!(output.status.code(), Some(1), "{}", text(output));
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.contains(&*exe.to_string_lossy()), "{message}");
        assert!(message.contains("diệt virus"), "{message}");
    }
}
