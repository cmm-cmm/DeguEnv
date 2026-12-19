use anyhow::{Context, Result, anyhow, bail};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::HashMap,
    env,
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        LazyLock, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

struct PathIndex {
    raw: OsString,
    /// Exact lowercased filename (e.g. `git.exe`, `npm.cmd`, `git`) -> ordered matches.
    by_name: HashMap<String, Vec<PathBuf>>,
    /// Lowercased stem for Windows extensionless lookups (e.g. `git` -> `.exe` before `.cmd` per dir).
    by_stem_exec: HashMap<String, Vec<PathBuf>>,
    /// All executable matches including `.com`/`.ps1` for diagnostics (`find_all`).
    by_stem_all: HashMap<String, Vec<PathBuf>>,
}

static PATH_CACHE: LazyLock<RwLock<Option<PathIndex>>> = LazyLock::new(|| RwLock::new(None));

pub fn invalidate_path_cache() {
    let mut guard = PATH_CACHE
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = None;
}

fn build_path_index(raw: OsString) -> PathIndex {
    let mut by_name: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut by_stem_exec: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut by_stem_all: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut seen_dirs = std::collections::HashSet::new();
    for dir in env::split_paths(&raw) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let Ok(abs_dir) = std::path::absolute(&dir) else {
            continue;
        };
        let dir_key = abs_dir.to_string_lossy().to_lowercase();
        if !seen_dirs.insert(dir_key) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&abs_dir) else {
            continue;
        };
        #[cfg(windows)]
        let mut dir_exec: HashMap<String, [Option<PathBuf>; 4]> = HashMap::new();
        #[cfg(windows)]
        let mut dir_all: HashMap<String, [Option<PathBuf>; 6]> = HashMap::new();
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                continue;
            }
            let path = entry.path();
            if ft.is_symlink() && path.is_dir() {
                continue;
            }
            if !executable_file(&path) {
                continue;
            }
            let file_name = entry.file_name().to_string_lossy().to_lowercase();
            by_name
                .entry(file_name.clone())
                .or_default()
                .push(path.clone());
            #[cfg(windows)]
            {
                let (stem, exec_rank, all_rank) = if let Some(s) = file_name.strip_suffix(".exe") {
                    (s, Some(0), Some(0))
                } else if let Some(s) = file_name.strip_suffix(".com") {
                    (s, None, Some(1))
                } else if let Some(s) = file_name.strip_suffix(".cmd") {
                    (s, Some(1), Some(2))
                } else if let Some(s) = file_name.strip_suffix(".bat") {
                    (s, Some(2), Some(3))
                } else if let Some(s) = file_name.strip_suffix(".ps1") {
                    (s, None, Some(4))
                } else if !file_name.contains('.') {
                    (file_name.as_str(), Some(3), Some(5))
                } else {
                    ("", None, None)
                };
                if !stem.is_empty() {
                    if let Some(rank) = exec_rank {
                        let slots = dir_exec.entry(stem.to_owned()).or_default();
                        if slots[rank].is_none() {
                            slots[rank] = Some(path.clone());
                        }
                    }
                    if let Some(rank) = all_rank {
                        let slots = dir_all.entry(stem.to_owned()).or_default();
                        if slots[rank].is_none() {
                            slots[rank] = Some(path);
                        }
                    }
                }
            }
            #[cfg(not(windows))]
            {
                by_stem_exec
                    .entry(file_name.clone())
                    .or_default()
                    .push(path.clone());
                by_stem_all.entry(file_name).or_default().push(path);
            }
        }
        #[cfg(windows)]
        {
            for (stem, slots) in dir_exec {
                let target = by_stem_exec.entry(stem).or_default();
                for slot in slots.into_iter().flatten() {
                    target.push(slot);
                }
            }
            for (stem, slots) in dir_all {
                let target = by_stem_all.entry(stem).or_default();
                for slot in slots.into_iter().flatten() {
                    target.push(slot);
                }
            }
        }
    }
    PathIndex {
        raw,
        by_name,
        by_stem_exec,
        by_stem_all,
    }
}

fn with_path_index<R>(f: impl FnOnce(&PathIndex) -> R) -> Option<R> {
    let raw = env::var_os("PATH")?;
    {
        let guard = PATH_CACHE
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(index) = guard.as_ref()
            && index.raw == raw
        {
            return Some(f(index));
        }
    }
    let built = build_path_index(raw);
    let result = f(&built);
    let mut guard = PATH_CACHE
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Some(built);
    Some(result)
}

pub fn find(executable: &str) -> Option<PathBuf> {
    let path = Path::new(executable);
    let direct = path.is_absolute() || executable.contains(['/', '\\']);
    if direct {
        let extensions: &[&str] = if cfg!(windows) && path.extension().is_none() {
            &[".exe", ".cmd", ".bat", ""]
        } else {
            &[""]
        };
        for extension in extensions {
            let mut candidate = path.as_os_str().to_os_string();
            candidate.push(extension);
            let candidate = std::path::absolute(PathBuf::from(candidate)).ok()?;
            if fs::symlink_metadata(&candidate).is_ok_and(|entry| !entry.is_dir())
                && executable_file(&candidate)
            {
                return Some(candidate);
            }
        }
        return None;
    }
    let key = executable.to_lowercase();
    let has_ext = path.extension().is_some();
    with_path_index(|index| {
        if has_ext {
            index.by_name.get(&key).and_then(|v| v.first()).cloned()
        } else {
            index
                .by_stem_exec
                .get(&key)
                .and_then(|v| v.first())
                .cloned()
        }
    })
    .flatten()
}

pub fn find_all(executable: &str) -> Vec<PathBuf> {
    let path = Path::new(executable);
    let direct = path.is_absolute() || executable.contains(['/', '\\']);
    if direct {
        let extensions: &[&str] = if cfg!(windows) && path.extension().is_none() {
            &[".exe", ".com", ".cmd", ".bat", ".ps1", ""]
        } else {
            &[""]
        };
        let mut found = Vec::new();
        for extension in extensions {
            let mut candidate = path.as_os_str().to_os_string();
            candidate.push(extension);
            if let Ok(candidate) = std::path::absolute(PathBuf::from(candidate))
                && fs::symlink_metadata(&candidate).is_ok_and(|entry| !entry.is_dir())
                && executable_file(&candidate)
            {
                found.push(candidate);
            }
        }
        return found;
    }
    let key = executable.to_lowercase();
    let has_ext = path.extension().is_some();
    with_path_index(|index| {
        if has_ext {
            index.by_name.get(&key).cloned().unwrap_or_default()
        } else {
            index.by_stem_all.get(&key).cloned().unwrap_or_default()
        }
    })
    .unwrap_or_default()
}

#[cfg(unix)]
fn executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable_file(_: &Path) -> bool {
    true
}

pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
}

impl Output {
    pub fn checked(&self) -> Result<&str> {
        if self.code == Some(0) {
            return Ok(if self.stdout.trim().is_empty() {
                &self.stderr
            } else {
                &self.stdout
            });
        }
        let message = if self.stderr.trim().is_empty() {
            &self.stdout
        } else {
            &self.stderr
        };
        let detail: String = message
            .trim()
            .chars()
            .rev()
            .take(1000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        bail!("Exit {:?}: {}", self.code, redact(&detail));
    }
}

pub fn run(
    command: &[String],
    timeout: Duration,
    cancel: &AtomicBool,
    cwd: Option<&Path>,
    on_line: impl Fn(bool, &str),
) -> Result<Output> {
    run_with_env(command, timeout, cancel, cwd, &[], on_line)
}

pub fn run_elevated(
    command: &[String],
    timeout: Duration,
    cancel: &AtomicBool,
    cwd: Option<&Path>,
    on_line: impl Fn(bool, &str),
) -> Result<Output> {
    #[cfg(not(windows))]
    {
        let _ = (command, timeout, cancel, cwd, on_line);
        bail!("Không hỗ trợ nâng quyền UAC trên nền tảng này")
    }
    #[cfg(windows)]
    {
        if cancel.load(Ordering::Relaxed) {
            bail!("Đã hủy");
        }
        let (program, args) = command.split_first().context("Lệnh trống")?;
        let executable = find(program)
            .ok_or_else(|| anyhow!("Không tìm thấy executable {}", redact(program)))?;
        let dir = tempfile::tempdir().context("Tạo thư mục tạm cho tác vụ nâng quyền")?;
        let cfg_path = dir.path().join("cfg.json");
        let stdout_path = dir.path().join("stdout.txt");
        let stderr_path = dir.path().join("stderr.txt");
        let code_path = dir.path().join("code.txt");
        let runner_path = dir.path().join("runner.ps1");
        let launcher_path = dir.path().join("launcher.ps1");

        let cfg = serde_json::json!({
            "program": executable.to_string_lossy(),
            "args": args,
            "cwd": cwd.map(|p| p.to_string_lossy().into_owned()),
            "stdout": stdout_path.to_string_lossy(),
            "stderr": stderr_path.to_string_lossy(),
            "code": code_path.to_string_lossy(),
        });
        fs::write(&cfg_path, serde_json::to_vec(&cfg)?)?;

        let runner_script = r#"param([string]$CfgPath)
$ErrorActionPreference = 'Continue'
$utf8 = New-Object System.Text.UTF8Encoding($false)
$OutputEncoding = $utf8
try { [Console]::OutputEncoding = $utf8 } catch {}
$cfg = Get-Content -LiteralPath $CfgPath -Raw -Encoding UTF8 | ConvertFrom-Json
if ($cfg.cwd) { Set-Location -LiteralPath $cfg.cwd }
$env:NO_COLOR = '1'
$env:FORCE_COLOR = '0'
$env:CI = '1'
$env:npm_config_progress = 'false'
$env:npm_config_audit = 'false'
$env:npm_config_fund = 'false'
$env:npm_config_update_notifier = 'false'
$argList = @($cfg.args)
$outLines = New-Object System.Collections.Generic.List[string]
$errLines = New-Object System.Collections.Generic.List[string]
try {
    & $cfg.program @argList 2>&1 | ForEach-Object {
        if ($_ -is [System.Management.Automation.ErrorRecord]) {
            $errLines.Add($_.ToString())
        } else {
            $outLines.Add("$_")
        }
    }
    $exitCode = if ($null -eq $LASTEXITCODE) { 0 } else { [int]$LASTEXITCODE }
} catch {
    $errLines.Add(($_ | Out-String).TrimEnd())
    $exitCode = 1
}
[System.IO.File]::WriteAllLines($cfg.stdout, $outLines, $utf8)
[System.IO.File]::WriteAllLines($cfg.stderr, $errLines, $utf8)
[System.IO.File]::WriteAllText($cfg.code, "$exitCode", $utf8)
exit $exitCode
"#;
        fs::write(&runner_path, runner_script)?;

        let launcher_script = r#"param([string]$RunnerPath, [string]$CfgPath)
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if ($isAdmin) { exit 1224 }
try {
    $p = Start-Process -FilePath 'powershell.exe' -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-WindowStyle','Hidden','-File',$RunnerPath,$CfgPath) -Verb RunAs -PassThru -Wait
    if ($null -eq $p) { exit 1 }
    exit $p.ExitCode
} catch [System.ComponentModel.Win32Exception] {
    if ($_.Exception.NativeErrorCode -eq 1223) { exit 1223 }
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
"#;
        fs::write(&launcher_path, launcher_script)?;

        let ps_cmd = vec![
            "powershell.exe".to_owned(),
            "-NoProfile".to_owned(),
            "-NonInteractive".to_owned(),
            "-ExecutionPolicy".to_owned(),
            "Bypass".to_owned(),
            "-File".to_owned(),
            launcher_path.to_string_lossy().into_owned(),
            runner_path.to_string_lossy().into_owned(),
            cfg_path.to_string_lossy().into_owned(),
        ];
        let launcher_out = run_with_env(&ps_cmd, timeout, cancel, None, &[], |_, _| {})?;
        match launcher_out.code {
            Some(1223) => bail!("Người dùng đã hủy xác nhận nâng quyền Administrator (UAC)"),
            Some(1224) => {
                bail!("Tiến trình đã chạy với quyền Administrator nhưng vẫn không có quyền ghi tệp")
            }
            _ => {}
        }

        let stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
        let stderr = fs::read_to_string(&stderr_path).unwrap_or(launcher_out.stderr);
        let code = fs::read_to_string(&code_path)
            .ok()
            .and_then(|raw| raw.trim().parse::<i32>().ok())
            .or(launcher_out.code);

        for line in stdout.lines() {
            let clean = redact(line);
            if !clean.is_empty() {
                on_line(false, &clean);
            }
        }
        for line in stderr.lines() {
            let clean = redact(line);
            if !clean.is_empty() {
                on_line(true, &clean);
            }
        }

        Ok(Output {
            stdout,
            stderr,
            code,
        })
    }
}

pub fn run_with_env(
    command: &[String],
    timeout: Duration,
    cancel: &AtomicBool,
    cwd: Option<&Path>,
    variables: &[(&str, &str)],
    on_line: impl Fn(bool, &str),
) -> Result<Output> {
    if cancel.load(Ordering::Relaxed) {
        bail!("Đã hủy");
    }
    let (program, args) = command.split_first().context("Lệnh trống")?;
    let executable =
        find(program).ok_or_else(|| anyhow!("Không tìm thấy executable {}", redact(program)))?;
    let mut process = Command::new(executable);
    process
        .args(args)
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .env("npm_config_progress", "false")
        .env("npm_config_audit", "false")
        .env("npm_config_fund", "false")
        .env("npm_config_update_notifier", "false")
        .envs(variables.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if program.eq_ignore_ascii_case("copilot") {
        process.env_remove("CI");
    } else {
        process.env("CI", "1");
    }
    if let Some(cwd) = cwd {
        process.current_dir(cwd);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x08000000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        process.process_group(0);
    }
    let mut child = process
        .spawn()
        .with_context(|| format!("Chạy {}", redact(program)))?;
    let (sender, receiver) = mpsc::sync_channel(256);
    read_pipe(
        child.stdout.take().expect("piped stdout"),
        false,
        sender.clone(),
    );
    read_pipe(child.stderr.take().expect("piped stderr"), true, sender);
    let start = Instant::now();
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut exited = None;
    let mut pipes_closed = false;
    let mut quiet = false;
    let mut stopped = None;
    let mut truncated = false;
    loop {
        if exited.is_none() {
            if cancel.load(Ordering::Relaxed) || start.elapsed() >= timeout {
                stopped = Some(if cancel.load(Ordering::Relaxed) {
                    "Đã hủy"
                } else {
                    "Hết thời gian chờ"
                });
                terminate(&mut child);
            }
            if let Some(status) = child.try_wait()? {
                exited = Some((status.code(), Instant::now()));
            }
        }
        match receiver.recv_timeout(Duration::from_millis(8)) {
            Ok((is_stderr, line)) => {
                quiet = false;
                let clean = clean_output(&String::from_utf8_lossy(&line));
                let buffer = if is_stderr { &mut stderr } else { &mut stdout };
                if buffer.len() + clean.len() <= 16 * 1024 * 1024 {
                    buffer.push_str(&clean);
                } else {
                    truncated = true;
                }
                on_line(is_stderr, clean.trim_end_matches(['\r', '\n']));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                pipes_closed = true;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => quiet = true,
        }
        if let Some((code, instant)) = exited {
            if pipes_closed || instant.elapsed() > Duration::from_millis(300) && quiet {
                if let Some(message) = stopped {
                    bail!("{message}: {}", redact(program));
                }
                if truncated {
                    bail!("Output của {} vượt quá giới hạn 16 MiB", redact(program));
                }
                return Ok(Output {
                    stdout,
                    stderr,
                    code,
                });
            }
        } else if pipes_closed {
            thread::sleep(Duration::from_millis(5));
        }
    }
}

fn read_pipe(
    pipe: impl Read + Send + 'static,
    is_stderr: bool,
    sender: mpsc::SyncSender<(bool, Vec<u8>)>,
) {
    thread::spawn(move || {
        let mut pipe = BufReader::new(pipe);
        loop {
            let mut buffer = Vec::new();
            match pipe.by_ref().take(64 * 1024).read_until(b'\n', &mut buffer) {
                Ok(n) if n > 0 => {
                    if sender.send((is_stderr, buffer)).is_err() {
                        return;
                    }
                }
                _ => return,
            }
        }
    });
}

fn terminate(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Some(root) = env::var_os("SystemRoot") {
            let _ = Command::new(PathBuf::from(root).join("System32").join("taskkill.exe"))
                .args(["/F", "/T", "/PID", &child.id().to_string()])
                .creation_flags(0x08000000)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)").unwrap()
});
static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)token|password|passwd|secret|api[_-]?key|authorization|credential").unwrap()
});
static ENV_SECRETS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut found: Vec<_> = env::vars_os()
        .filter_map(|(key, value)| {
            let value = value.into_string().ok()?;
            (value.len() >= 6 && SENSITIVE.is_match(&key.to_string_lossy())).then_some(value)
        })
        .collect();
    found.sort_by_key(|value| std::cmp::Reverse(value.len()));
    found
});
static REDACTIONS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"(?i)(https?://)[^\s/@]+@", "${1}[REDACTED]@"),
        (r#"(?i)(\bBearer\s+)[^\s"'<>]+"#, "${1}[REDACTED]"),
        (r#"(?i)((?:[\w.-]*(?:token|password|passwd|secret|api[_-]?key|credential)[\w.-]*)["']?\s*(?:=|:)\s*)("[^"]*"|'[^']*'|[^\s&,;"'}]+)"#, "${1}[REDACTED]"),
        (r#"(?i)(--(?:token|password|passwd|secret|api[_-]?key)\s+)("[^"]*"|'[^']*'|\S+)"#, "${1}[REDACTED]"),
        (r"\bnpm_[A-Za-z0-9]{20,}\b", "[REDACTED]"),
    ].into_iter().map(|(pattern, replacement)| (Regex::new(pattern).unwrap(), replacement)).collect()
});

fn clean_output(text: &str) -> String {
    let has_control = text
        .bytes()
        .any(|b| b < 0x20 && !matches!(b, b'\t' | b'\r' | b'\n') || b == 0x7f);
    if !has_control && !text.contains('\u{0080}') {
        return text.to_owned();
    }
    let stripped = if text.contains('\x1b') {
        ANSI.replace_all(text, "")
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    stripped
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\r' | '\n'))
        .collect()
}

/// TLS settings for every HTTPS request. Certificates are checked against the
/// operating system's store, so company proxies and private registries with
/// their own root certificate work as they do in the browser and Docker CLI.
pub fn tls() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build()
}

pub fn redact(text: &str) -> String {
    let mut text = clean_output(text);
    for secret in &*ENV_SECRETS {
        if text.contains(secret.as_str()) {
            text = text.replace(secret, "[REDACTED]");
        }
    }
    let maybe_secret = text.contains("://")
        || text.contains('=')
        || text.contains(':')
        || text.contains("--")
        || text.contains("npm_")
        || text
            .as_bytes()
            .windows(6)
            .any(|w| w.eq_ignore_ascii_case(b"bearer"));
    if maybe_secret {
        for (pattern, replacement) in &*REDACTIONS {
            if let std::borrow::Cow::Owned(updated) = pattern.replace_all(&text, *replacement) {
                text = updated;
            }
        }
    }
    text
}

pub fn safe_args(args: &[String]) -> Vec<String> {
    args.iter()
        .enumerate()
        .map(|(index, arg)| {
            if index > 0
                && args[index - 1]
                    .strip_prefix("--")
                    .is_some_and(|name| SENSITIVE.is_match(name) && !name.contains('='))
            {
                "[REDACTED]".into()
            } else {
                redact(arg)
            }
        })
        .collect()
}

pub fn sanitized(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact(&text)),
        Value::Array(items) => {
            if items.iter().all(Value::is_string) {
                let args: Vec<_> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                Value::Array(safe_args(&args).into_iter().map(Value::String).collect())
            } else {
                Value::Array(items.into_iter().map(sanitized).collect())
            }
        }
        Value::Object(items) => Value::Object(
            items
                .into_iter()
                .map(|(key, value)| {
                    let value = if SENSITIVE.is_match(&key) && !value.is_null() {
                        Value::String("[REDACTED]".into())
                    } else {
                        sanitized(value)
                    };
                    (key, value)
                })
                .collect(),
        ),
        value => value,
    }
}

pub fn transient(error: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)ETIMEDOUT|ECONNRESET|EAI_AGAIN|ECONNREFUSED|ENETUNREACH|EBUSY|ENOTEMPTY|EPERM|temporary failure|connection reset|timed out|hết thời gian chờ|HTTP\s+(?:429|502|503|504)\b"
    ).unwrap()
    });
    PATTERN.is_match(error)
}

pub fn permission_denied(error: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)permission denied|access is denied|could not be written|administrator privileges|elevated privileges|run as administrator|requires elevation|unauthorizedaccessexception|EACCES|0x80070005"
    ).unwrap()
    });
    PATTERN.is_match(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_fast_path_and_secret_masking() {
        assert_eq!(redact("Claude Code 2.1.3"), "Claude Code 2.1.3");
        assert_eq!(
            redact("https://user:secretpass@registry.example.com/pkg"),
            "https://[REDACTED]@registry.example.com/pkg"
        );
        assert_eq!(
            redact("Authorization: Bearer supersecret123"),
            "Authorization: Bearer [REDACTED]"
        );
        assert_eq!(redact("token=mysecretvalue123"), "token=[REDACTED]");
        assert!(transient("npm error code ENOTEMPTY: directory not empty"));
        assert!(transient("npm error code EBUSY: resource busy or locked"));
        assert!(transient("EPERM: operation not permitted, rename"));
        assert!(!transient("npm error code E404 Not Found"));
        assert!(permission_denied(
            r#"Composer update failed: "C:/ProgramData/ComposerSetup/bin/composer.phar" could not be written. Failed to open stream: Permission denied"#
        ));
        assert!(permission_denied("Access is denied. (0x80070005)"));
        assert!(!permission_denied("EPERM: operation not permitted, rename"));
    }
}
