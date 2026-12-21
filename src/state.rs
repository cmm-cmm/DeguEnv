use crate::process::{redact, sanitized};
use anyhow::{Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    env, fs,
    fs::{File, OpenOptions, TryLockError},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

pub fn central_dir() -> PathBuf {
    let base = if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|path| PathBuf::from(path).join(".local/share")))
    };
    base.map_or_else(|| PathBuf::from(".deguenv"), |path| path.join("deguenv"))
}

pub fn hash(input: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(input))
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    write_json_mode(path, value, true)
}

fn write_json_fast(path: &Path, value: &impl Serialize) -> Result<()> {
    write_json_mode(path, value, false)
}

fn write_json_mode(path: &Path, value: &impl Serialize, durable: bool) -> Result<()> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    if durable {
        serde_json::to_writer_pretty(&mut temporary, value)?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
    } else {
        serde_json::to_writer(&mut temporary, value)?;
    }
    temporary
        .persist(path)
        .with_context(|| format!("Lưu {}", path.display()))?;
    #[cfg(unix)]
    if durable {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_reader(io::BufReader::new(File::open(path)?))
        .with_context(|| format!("Đọc {}", path.display()))
}

fn records<T: DeserializeOwned>(dir: &Path) -> Result<Vec<T>> {
    let files = match fs::read_dir(dir) {
        Ok(files) => files,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut values = Vec::new();
    for file in files.flatten() {
        let path = file.path();
        if path.extension().is_some_and(|ext| ext == "json")
            && let Ok(parsed) = read_json(&path)
        {
            values.push(parsed);
        }
    }
    Ok(values)
}

pub fn now() -> String {
    Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[derive(Clone)]
pub struct Store {
    pub data: PathBuf,
    pub shared: PathBuf,
    pub logs: PathBuf,
}

impl Store {
    pub fn ignored_selection(&self) -> Result<BTreeSet<String>> {
        let path = self.data.join("unselected.json");
        match File::open(&path) {
            Ok(file) => serde_json::from_reader(io::BufReader::new(file))
                .with_context(|| format!("Đọc {}", path.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save_selection(&self, ids: &[String], selected: bool) -> Result<()> {
        let lock = format!("selection:{}", self.data.display());
        let _lock = self
            .lock(&lock)
            .context("Không lấy được khóa lưu lựa chọn")?
            .context("Một phiên khác đang lưu lựa chọn")?;
        let mut ignored = self.ignored_selection()?;
        for id in ids {
            if selected {
                ignored.remove(id);
            } else {
                ignored.insert(id.clone());
            }
        }
        write_json(&self.data.join("unselected.json"), &ignored)
    }

    pub fn lock(&self, resource: &str) -> Result<Option<File>> {
        let dir = self.shared.join("locks");
        fs::create_dir_all(&dir)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(hash(resource.to_lowercase())))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub fn transaction(&self, entry: &Transaction) -> Result<()> {
        write_json(
            &self
                .shared
                .join("transactions")
                .join(format!("{}.json", entry.id)),
            entry,
        )
    }

    pub fn transactions(&self) -> Result<Vec<Transaction>> {
        let mut entries: Vec<Transaction> = records(&self.shared.join("transactions"))?;
        entries.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(entries)
    }

    pub fn save(&self, session: &Session) -> Result<()> {
        write_json(
            &self
                .data
                .join("history")
                .join(format!("{}.json", session.id)),
            session,
        )
    }

    pub fn history(&self) -> Result<Vec<Session>> {
        let mut sessions: Vec<Session> = records(&self.data.join("history"))?;
        sessions.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(sessions)
    }

    pub fn cache(&self, key: &str) -> Option<Cached> {
        read_json(&self.data.join("cache").join(format!("{}.json", hash(key)))).ok()
    }

    pub fn save_cache(&self, key: &str, value: &Cached) {
        let _ = write_json_fast(
            &self.data.join("cache").join(format!("{}.json", hash(key))),
            value,
        );
    }

    pub fn cache_json(&self, key: &str) -> Option<(i64, Value)> {
        read_json(&self.data.join("cache").join(format!("{}.json", hash(key)))).ok()
    }

    pub fn save_cache_json(&self, key: &str, fetched_at: i64, value: &Value) {
        let _ = write_json_fast(
            &self.data.join("cache").join(format!("{}.json", hash(key))),
            &(fetched_at, value),
        );
    }

    pub fn remove_cache(&self, key: &str) {
        let _ = fs::remove_file(self.data.join("cache").join(format!("{}.json", hash(key))));
    }

    pub fn load_preferences(&self) -> UiPreferences {
        read_json(&self.data.join("preferences.json")).unwrap_or_default()
    }

    pub fn save_preferences(&self, prefs: &UiPreferences) {
        let _ = write_json_fast(&self.data.join("preferences.json"), prefs);
    }

    pub fn load_snapshot(&self) -> Option<Vec<crate::model::Tool>> {
        let entries: Vec<SnapshotTool> = read_json(&self.data.join("last-scan.json")).ok()?;
        Some(entries.into_iter().map(SnapshotTool::into_tool).collect())
    }

    pub fn save_snapshot(&self, tools: &[crate::model::Tool]) {
        let entries: Vec<SnapshotTool> = tools.iter().map(SnapshotTool::from_tool).collect();
        let _ = write_json_fast(&self.data.join("last-scan.json"), &entries);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiPreferences {
    pub sort: String,
    pub filter: String,
    pub active_group: Option<String>,
    pub all_supported: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotTool {
    id: String,
    name: String,
    group: String,
    current: String,
    latest: String,
    manager: String,
    detail: String,
    status: crate::model::Status,
    target: Option<String>,
    priority: u8,
}

impl SnapshotTool {
    fn from_tool(tool: &crate::model::Tool) -> Self {
        Self {
            id: tool.id.clone(),
            name: tool.name.clone(),
            group: tool.group.clone(),
            current: tool.current.clone(),
            latest: tool.latest.clone(),
            manager: tool.manager.clone(),
            detail: tool.detail.clone(),
            status: tool.status,
            target: tool.target.clone(),
            priority: tool.priority,
        }
    }

    fn into_tool(self) -> crate::model::Tool {
        let mut tool = crate::model::Tool::new(&self.id, &self.name, &self.group, &self.manager);
        tool.current = self.current;
        tool.latest = self.latest;
        tool.detail = self.detail;
        tool.status = self.status;
        tool.target = self.target;
        tool.priority = self.priority;
        tool.metadata_stale = true;
        tool
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cached {
    pub fetched_at: i64,
    pub latest: Option<String>,
    pub versions: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Queued,
    Running,
    Updated,
    Unchanged,
    Failed,
    Cancelled,
    Recovered,
    DryRun,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transaction {
    pub id: String,
    pub tool_id: String,
    pub manager: String,
    pub resource: String,
    pub source: String,
    pub action: String,
    pub before: String,
    pub target: Option<String>,
    pub after: Option<String>,
    pub status: Outcome,
    pub step: String,
    pub error: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub php: Option<crate::php::Checkpoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub kind: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub status: Outcome,
    pub dry_run: bool,
    pub demo: bool,
    pub log_dir: String,
    pub tools: Vec<Transaction>,
}

struct LogWriters {
    session: Option<BufWriter<File>>,
    tools: HashMap<String, BufWriter<File>>,
}

impl LogWriters {
    fn flush_all(&mut self) {
        if let Some(writer) = &mut self.session {
            let _ = writer.flush();
        }
        for writer in self.tools.values_mut() {
            let _ = writer.flush();
        }
    }
}

impl Drop for LogWriters {
    fn drop(&mut self) {
        self.flush_all();
    }
}

#[derive(Clone)]
pub struct Log {
    pub id: String,
    pub directory: PathBuf,
    writers: Arc<Mutex<LogWriters>>,
}

impl Log {
    pub fn new(store: &Store) -> Result<Self> {
        fs::create_dir_all(&store.logs)?;
        let prefix = format!("{}-", Local::now().format("%Y%m%d-%H%M%S"));
        let directory = tempfile::Builder::new()
            .prefix(&prefix)
            .tempdir_in(&store.logs)?
            .keep();
        let id = directory
            .file_name()
            .expect("session directory")
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            id,
            directory,
            writers: Arc::new(Mutex::new(LogWriters {
                session: None,
                tools: HashMap::new(),
            })),
        })
    }

    pub fn prune(logs_dir: &Path, retention_days: u32, max_total_mb: u64, keep_id: &str) {
        let Ok(entries) = fs::read_dir(logs_dir) else {
            return;
        };
        let now = SystemTime::now();
        let max_age = Duration::from_secs(u64::from(retention_days) * 86_400);
        let max_bytes = max_total_mb.saturating_mul(1024 * 1024);
        let mut sessions = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == keep_id || !path.is_dir() || !is_session_dir_name(&name) {
                continue;
            }
            let modified = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .unwrap_or(now);
            if now.duration_since(modified).unwrap_or_default() > max_age {
                let _ = fs::remove_dir_all(&path);
                continue;
            }
            sessions.push((modified, dir_size(&path), path));
        }
        sessions.sort_by_key(|(modified, _, _)| *modified);
        let mut total: u64 = sessions.iter().map(|(_, size, _)| *size).sum();
        for (_, size, path) in sessions {
            if total <= max_bytes {
                break;
            }
            if fs::remove_dir_all(&path).is_ok() {
                total = total.saturating_sub(size);
            }
        }
    }

    pub fn entry(&self, id: &str, level: &str, message: &str) -> Result<()> {
        let message = redact(message);
        let event = json!({ "time": now(), "tool": id, "level": level, "message": message });
        let mut line = serde_json::to_vec(&event)?;
        line.push(b'\n');
        let mut writers = self
            .writers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let session = match &mut writers.session {
            Some(writer) => writer,
            slot => {
                let file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(self.directory.join("session.jsonl"))?;
                slot.insert(BufWriter::with_capacity(16 * 1024, file))
            }
        };
        session.write_all(&line)?;
        if level == "error" {
            let _ = session.flush();
        }
        if !id.is_empty() {
            let writer = if let Some(writer) = writers.tools.get_mut(id) {
                writer
            } else {
                let safe_id: String = id
                    .chars()
                    .take(60)
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '-' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let filename = format!("{safe_id}-{}.log", &hash(id)[..10]);
                let file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(self.directory.join(filename))?;
                writers
                    .tools
                    .entry(id.to_owned())
                    .or_insert_with(|| BufWriter::with_capacity(8 * 1024, file))
            };
            writeln!(writer, "[{level}] {message}")?;
            if level == "error" {
                let _ = writer.flush();
            }
        }
        Ok(())
    }

    pub fn summary(&self, value: &impl Serialize) -> Result<()> {
        self.writers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .flush_all();
        write_json(
            &self.directory.join("summary.json"),
            &sanitized(serde_json::to_value(value)?),
        )
    }
}

fn is_session_dir_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 16
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[8] == b'-'
        && bytes[9..15].iter().all(u8::is_ascii_digit)
        && bytes[15] == b'-'
}

fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .sum()
}

pub fn emit_json(value: &impl Serialize) -> Result<()> {
    let value: Value = sanitized(serde_json::to_value(value)?);
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_json_cache_and_log_pruning_work() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            data: dir.path().join("data"),
            shared: dir.path().join("shared"),
            logs: dir.path().join("logs"),
        };
        let payload = json!({ "version": "1.2.3" });
        store.save_cache_json("php-meta", 1_700_000_000, &payload);
        let (ts, loaded) = store.cache_json("php-meta").unwrap();
        assert_eq!(ts, 1_700_000_000);
        assert_eq!(loaded, payload);

        let log = Log::new(&store).unwrap();
        log.entry("git", "info", "line 1").unwrap();
        log.summary(&payload).unwrap();
        assert!(log.directory.join("session.jsonl").is_file());
        assert!(log.directory.join("summary.json").is_file());

        let old = store.logs.join("20240101-000000-old001");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("session.jsonl"), vec![b'x'; 2 * 1024 * 1024]).unwrap();
        Log::prune(&store.logs, 365, 1, &log.id);
        assert!(!old.exists());
        assert!(log.directory.exists());

        // Preferences & snapshot round-trip
        let prefs = UiPreferences {
            sort: "status".into(),
            filter: "updates".into(),
            active_group: Some("Runtimes".into()),
            all_supported: true,
        };
        store.save_preferences(&prefs);
        assert_eq!(store.load_preferences(), prefs);

        let mut tool = crate::model::Tool::new("rust", "Rust", "RUNTIME", "rustup");
        tool.current = "1.89.0".into();
        tool.latest = "1.90.0".into();
        tool.status = crate::model::Status::Outdated;
        store.save_snapshot(&[tool]);
        let restored = store.load_snapshot().unwrap();
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].id, "rust");
        assert!(restored[0].metadata_stale);
        assert!(!restored[0].eligible());

        // Corrupted JSON file in history/ must not crash history()
        fs::create_dir_all(store.data.join("history")).unwrap();
        fs::write(store.data.join("history/corrupt.json"), "{ not valid json").unwrap();
        assert!(store.history().unwrap().is_empty());
    }
}
