use crate::{
    discovery::observe,
    model::{Command, Config, Tool, cmd, compare, pin},
    process::{self, permission_denied, redact, safe_args, transient},
    state::{Log, Outcome, Session, Store, Transaction, hash, now},
};
use anyhow::{Context, Result, bail, ensure};
use crossbeam_channel::{Sender, unbounded};
use serde::Serialize;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    fs::File,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering},
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Update,
    Fix,
    Rollback,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::Update => "update",
            Self::Fix => "fix",
            Self::Rollback => "rollback",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub tool: Tool,
    pub action: Action,
    pub target: Option<String>,
    pub command: Command,
    pub repair: Vec<Command>,
    pub rollback_available: bool,
    pub change: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub php_backup: Option<String>,
    #[serde(skip)]
    pinned: bool,
}

pub fn plan(tools: impl IntoIterator<Item = Tool>) -> Result<Vec<PlanItem>> {
    tools
        .into_iter()
        .filter(Tool::eligible)
        .map(|tool| {
            let target = tool.target.clone();
            let pinning = tool.pin.as_ref().zip(target.as_deref());
            let command = match pinning {
                Some((template, version)) => pin(template, version)?,
                None => tool.update.clone().context("Thiếu lệnh cập nhật")?,
            };
            let pinned = pinning.is_some();
            let change = if tool
                .php
                .as_ref()
                .is_some_and(|runtime| runtime.revision_update)
            {
                "revision"
            } else if tool
                .php
                .as_ref()
                .is_some_and(|runtime| !runtime.repair.is_empty())
                && target.as_deref() == Some(&tool.current)
            {
                "repair"
            } else {
                change(&tool.current, target.as_deref())
            };
            let rollback_available = tool.rollback.is_some() || tool.php.is_some();
            Ok(PlanItem {
                tool,
                target,
                action: Action::Update,
                command,
                repair: Vec::new(),
                rollback_available,
                change,
                php_backup: None,
                pinned,
            })
        })
        .collect()
}

pub fn format_command(tool: &Tool) -> Option<Command> {
    if !tool.eligible() {
        return None;
    }
    match tool.pin.as_ref().zip(tool.target.as_deref()) {
        Some((template, version)) => pin(template, version).ok(),
        None => tool.update.clone(),
    }
}

pub fn version_change(current: &str, target: Option<&str>) -> &'static str {
    let Some(target) = target else {
        return "unknown";
    };
    match compare(target, current) {
        Some(Ordering::Less) => "downgrade",
        Some(Ordering::Equal) => "same",
        Some(Ordering::Greater) => {
            let old: Vec<_> = current.split('.').take(2).collect();
            let new: Vec<_> = target.split('.').take(2).collect();
            if old.first() != new.first() {
                "major"
            } else if old.get(1) != new.get(1) {
                "minor"
            } else {
                "patch"
            }
        }
        None => "unknown",
    }
}

fn change(current: &str, target: Option<&str>) -> &'static str {
    version_change(current, target)
}

pub fn source(tool: &Tool) -> String {
    if tool.manager == "php-portable" {
        return hash(&tool.resource);
    }
    hash(format!(
        "{}\n{}\n{:?}\n{:?}\n{:?}",
        tool.manager, tool.resource, tool.path, tool.verify, tool.update
    ))
}

pub fn rollback(tool: Tool, history: &[Transaction]) -> Result<PlanItem> {
    if tool.manager == "php-portable" {
        let previous = crate::php::backup_id(&tool, history)?;
        let checkpoint = previous.php.as_ref().context("Thiếu checkpoint PHP")?;
        let target = previous.before.clone();
        return Ok(PlanItem {
            command: cmd(&[
                "deguenv:php-rollback",
                &checkpoint.directory.to_string_lossy(),
                &target,
            ]),
            tool,
            action: Action::Rollback,
            target: Some(target),
            repair: Vec::new(),
            rollback_available: true,
            change: "backup",
            php_backup: Some(previous.id.clone()),
            pinned: true,
        });
    }
    let template = tool
        .rollback
        .as_ref()
        .context("Nguồn cài không hỗ trợ rollback phiên bản")?;
    let fingerprint = source(&tool);
    let previous = history
        .iter()
        .find(|entry| {
            entry.tool_id == tool.id
                && entry.source == fingerprint
                && entry.status == Outcome::Updated
        })
        .context("Không có phiên cập nhật đã xác minh cho nguồn cài này")?;
    ensure!(
        matches!(previous.action.as_str(), "update" | "fix")
            && previous
                .after
                .as_deref()
                .is_some_and(|after| compare(after, &tool.current) == Some(Ordering::Equal)),
        "Phiên bản hiện tại không khớp với kết quả cập nhật gần nhất"
    );
    ensure!(
        compare(&previous.before, &tool.current) == Some(Ordering::Less),
        "Lịch sử không có phiên bản cũ hơn để khôi phục"
    );
    let command = pin(template, &previous.before)?;
    Ok(PlanItem {
        tool,
        action: Action::Rollback,
        target: Some(previous.before.clone()),
        command,
        repair: Vec::new(),
        rollback_available: true,
        change: "downgrade",
        php_backup: None,
        pinned: true,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repair {
    pub tool_id: String,
    pub error: String,
    pub detail: &'static str,
    pub plan: Option<PlanItem>,
}

pub fn repair(tools: &[Tool], history: &[Transaction], id: &str) -> Result<Vec<Repair>> {
    ensure!(
        id == "all" || tools.iter().any(|tool| tool.id == id),
        "Không tìm thấy công cụ {id}"
    );
    let mut repairs = Vec::new();
    for tool in tools.iter().filter(|tool| id == "all" || id == tool.id) {
        let fingerprint = source(tool);
        let previous = history.iter().find(|entry| {
            entry.tool_id == tool.id
                && entry.source == fingerprint
                && !matches!(
                    entry.status,
                    Outcome::DryRun | Outcome::Cancelled | Outcome::Running
                )
        });
        let Some(entry) = previous.filter(|entry| {
            entry.status == Outcome::Failed
                && entry.action != "rollback"
                && compare(&entry.before, &tool.current) == Some(Ordering::Equal)
        }) else {
            continue;
        };
        let Some(error) = &entry.error else { continue };
        let lower = error.to_ascii_lowercase();
        let (detail, commands) = if !tool.eligible() {
            ("Quét lại và kiểm tra nguồn cài hoặc policy.", None)
        } else if tool.manager == "npm"
            && ["eintegrity", "tar_bad_archive", "z_data_error"]
                .iter()
                .any(|marker| lower.contains(marker))
        {
            (
                "Xác minh cache npm, rồi thử cập nhật.",
                Some(vec![cmd(&["npm", "cache", "verify"])]),
            )
        } else if tool.manager == "npm"
            && ["eexist", "enotempty", "ebusy", "eperm"]
                .iter()
                .any(|marker| lower.contains(marker))
        {
            ("Dọn thư mục tạm npm và thử cập nhật lại.", Some(Vec::new()))
        } else if tool.manager == "winget"
            && [
                "0x8a15000f",
                "source data is missing",
                "failed to open source",
            ]
            .iter()
            .any(|marker| lower.contains(marker))
        {
            (
                "Làm mới chỉ mục WinGet, rồi thử cập nhật.",
                Some(vec![cmd(&[
                    "winget",
                    "source",
                    "update",
                    "--disable-interactivity",
                ])]),
            )
        } else if tool.manager == "pnpm"
            && tool.manager_update
            && lower.contains("err_pnpm_global_pnpm_install")
        {
            ("Thử lại bằng pnpm self-update.", Some(Vec::new()))
        } else if cfg!(windows) && permission_denied(error) {
            (
                "Thử cập nhật lại với xác nhận nâng quyền Administrator (UAC).",
                Some(Vec::new()),
            )
        } else if transient(error) {
            (
                "Thử lại với giới hạn retry/backoff trong cấu hình.",
                Some(Vec::new()),
            )
        } else {
            (
                "Kiểm tra log và chẩn đoán công cụ trước khi chạy lại.",
                None,
            )
        };
        let plan = if let Some(commands) = commands {
            let mut item = plan([tool.clone()])?.pop().context("Thiếu kế hoạch sửa")?;
            item.action = Action::Fix;
            item.repair = commands;
            Some(item)
        } else {
            None
        };
        repairs.push(Repair {
            tool_id: tool.id.clone(),
            error: error.clone(),
            detail,
            plan,
        });
    }
    Ok(repairs)
}

#[derive(Debug, Clone)]
pub struct Progress {
    pub id: String,
    pub step: String,
    pub message: String,
    pub outcome: Option<Outcome>,
}

pub struct Engine<'a> {
    pub config: &'a Config,
    pub store: &'a Store,
    pub log: &'a Log,
    pub cancel: &'a AtomicBool,
    pub paused: &'a AtomicBool,
    pub workers: Option<&'a AtomicUsize>,
    pub demo: bool,
    pub dry_run: bool,
    pub progress: &'a (dyn Fn(Progress) + Sync),
}

impl Engine<'_> {
    fn worker_limit(&self) -> usize {
        self.workers
            .map_or(self.config.workers, |limit| {
                limit.load(AtomicOrdering::Relaxed)
            })
            .clamp(1, 16)
    }

    pub fn execute(&self, mut items: Vec<PlanItem>, kind: &str) -> Result<Session> {
        items.sort_by_key(|item| {
            (
                item.tool.manager_update,
                std::cmp::Reverse(item.tool.priority),
            )
        });
        let blocked_resources: HashMap<String, String> = if self.demo || self.dry_run {
            HashMap::new()
        } else {
            self.store
                .transactions()?
                .into_iter()
                .filter(|entry| entry.status == Outcome::Running)
                .map(|entry| (entry.resource, entry.id))
                .collect()
        };
        let started_at = now();
        let mut session = Session {
            id: self.log.id.clone(),
            kind: kind.into(),
            started_at: started_at.clone(),
            finished_at: None,
            status: Outcome::Running,
            dry_run: self.dry_run,
            demo: self.demo,
            log_dir: self.log.directory.to_string_lossy().into_owned(),
            tools: items
                .iter()
                .map(|item| self.transaction(item, &started_at))
                .collect(),
        };
        self.store.save(&session)?;
        let (send, receive) = unbounded();
        let mut pending: Vec<_> = (0..items.len()).collect();
        let mut running = HashSet::<String>::new();
        let mut lock_notice = HashSet::<usize>::new();
        let mut lock_since = HashMap::<usize, Instant>::new();
        let mut persist_error = None;
        thread::scope(|scope| {
            while !pending.is_empty() || !running.is_empty() {
                if self.cancel.load(AtomicOrdering::Relaxed) || persist_error.is_some() {
                    for index in pending.drain(..) {
                        finish(&mut session.tools[index], Outcome::Cancelled, None);
                    }
                }
                if !self.paused.load(AtomicOrdering::Relaxed) {
                    let mut slot = 0;
                    while running.len() < self.worker_limit() && slot < pending.len() {
                        let index = pending[slot];
                        let item = &items[index];
                        let resource = item.tool.resource.to_lowercase();
                        if running.contains(&resource)
                            || item.tool.manager_update
                                && pending.iter().any(|&other| {
                                    other != index
                                        && !items[other].tool.manager_update
                                        && items[other]
                                            .tool
                                            .resource
                                            .eq_ignore_ascii_case(&resource)
                                })
                        {
                            slot += 1;
                            continue;
                        }
                        let lock = if self.demo || self.dry_run {
                            Ok(Some(None))
                        } else {
                            self.store.lock(&resource).map(|lock| lock.map(Some))
                        };
                        let lock = match lock {
                            Ok(Some(lock)) => lock,
                            Ok(None) => {
                                let since = lock_since.entry(index).or_insert_with(Instant::now);
                                if lock_notice.insert(index) {
                                    self.event(
                                        &item.tool.id,
                                        "lock",
                                        &format!("Chờ khóa {resource}"),
                                    );
                                }
                                if since.elapsed()
                                    < Duration::from_secs(self.config.timeout_seconds)
                                {
                                    slot += 1;
                                    continue;
                                }
                                finish(
                                    &mut session.tools[index],
                                    Outcome::Failed,
                                    Some(format!("Hết thời gian chờ khóa {resource}")),
                                );
                                pending.remove(slot);
                                continue;
                            }
                            Err(error) => {
                                finish(
                                    &mut session.tools[index],
                                    Outcome::Failed,
                                    Some(redact(&format!("{error:#}"))),
                                );
                                pending.remove(slot);
                                continue;
                            }
                        };
                        pending.remove(slot);
                        running.insert(resource.clone());
                        let entry = session.tools[index].clone();
                        let sender = send.clone();
                        let blocked = blocked_resources.get(&resource).cloned();
                        scope.spawn(move || {
                            self.run_item(
                                RunTask {
                                    index,
                                    item,
                                    entry,
                                    resource,
                                    lock,
                                    blocked_tx: blocked,
                                },
                                sender,
                            )
                        });
                    }
                }
                if !running.is_empty() {
                    if let Ok((index, resource, entry, error)) =
                        receive.recv_timeout(Duration::from_millis(25))
                    {
                        running.remove(&resource);
                        session.tools[index] = entry;
                        if error.is_some() && persist_error.is_none() {
                            persist_error = error;
                        }
                        if let Err(error) = self.store.save(&session) {
                            persist_error.get_or_insert(error);
                        }
                    }
                } else if !pending.is_empty() {
                    thread::sleep(Duration::from_millis(25));
                }
            }
        });
        session.finished_at = Some(now());
        session.status = if session
            .tools
            .iter()
            .any(|entry| entry.status == Outcome::Cancelled)
        {
            Outcome::Cancelled
        } else if persist_error.is_some()
            || session
                .tools
                .iter()
                .any(|entry| entry.status == Outcome::Failed)
        {
            Outcome::Failed
        } else if self.dry_run {
            Outcome::DryRun
        } else if session
            .tools
            .iter()
            .any(|entry| entry.status == Outcome::Updated)
        {
            Outcome::Updated
        } else {
            Outcome::Unchanged
        };
        self.store.save(&session)?;
        self.log.summary(&session)?;
        if let Some(error) = persist_error {
            return Err(error);
        }
        Ok(session)
    }

    fn transaction(&self, item: &PlanItem, time: &str) -> Transaction {
        Transaction {
            id: format!("{}-{}", self.log.id, &hash(&item.tool.id)[..16]),
            tool_id: item.tool.id.clone(),
            manager: item.tool.manager.clone(),
            resource: item.tool.resource.to_lowercase(),
            source: source(&item.tool),
            action: item.action.name().into(),
            before: item.tool.current.clone(),
            target: item.target.clone(),
            after: None,
            status: Outcome::Queued,
            step: "queued".into(),
            error: None,
            started_at: time.into(),
            finished_at: None,
            php: None,
        }
    }

    fn run_item(
        &self,
        task: RunTask<'_>,
        sender: Sender<(usize, String, Transaction, Option<anyhow::Error>)>,
    ) {
        let RunTask {
            index,
            item,
            mut entry,
            resource,
            lock,
            blocked_tx,
        } = task;
        entry.started_at = now();
        self.event(&entry.tool_id, "start", "Đã nhận tác vụ");
        let mut journaled = false;
        let result = self.apply(item, &mut entry, blocked_tx.as_deref(), &mut journaled);
        match result {
            Ok(outcome) => finish(&mut entry, outcome, None),
            Err(error) => {
                let outcome = if self.cancel.load(AtomicOrdering::Relaxed) {
                    Outcome::Cancelled
                } else {
                    Outcome::Failed
                };
                let error = redact(&format!("{error:#}"));
                finish(&mut entry, outcome, Some(error));
            }
        }
        let failure = if journaled {
            if entry.step == "recovery"
                || entry.manager != "php-portable"
                    && (entry.status == Outcome::Cancelled
                        || entry
                            .error
                            .as_ref()
                            .is_some_and(|error| error.starts_with("Hết thời gian chờ")))
            {
                // An interrupted installer can leave partially modified files.
                let mut interrupted = entry.clone();
                interrupted.status = Outcome::Running;
                interrupted.finished_at = None;
                if entry.manager != "php-portable" {
                    interrupted.step = "interrupted".into();
                }
                self.store.transaction(&interrupted).err()
            } else {
                self.store.transaction(&entry).err()
            }
        } else {
            None
        };
        self.report(
            &entry.tool_id,
            "done",
            &entry
                .error
                .clone()
                .unwrap_or_else(|| format!("{:?}", entry.status)),
            Some(entry.status),
        );
        drop(lock);
        let _ = sender.send((index, resource, entry, failure));
    }

    fn apply(
        &self,
        item: &PlanItem,
        entry: &mut Transaction,
        blocked_tx: Option<&str>,
        journaled: &mut bool,
    ) -> Result<Outcome> {
        let id = &item.tool.id;
        if self.cancel.load(AtomicOrdering::Relaxed) {
            bail!("Đã hủy");
        }
        if self.demo || self.dry_run {
            for command in item.repair.iter().chain([&item.command]) {
                self.event(
                    id,
                    if self.dry_run { "dry-run" } else { "demo" },
                    &format!("{:?}", safe_args(command)),
                );
            }
            if self.dry_run {
                return Ok(Outcome::DryRun);
            }
            for percent in [15, 35, 60, 85, 100] {
                if self.cancel.load(AtomicOrdering::Relaxed) {
                    bail!("Đã hủy");
                }
                self.event(id, "demo", &format!("Cập nhật mô phỏng · {percent}%"));
                thread::sleep(Duration::from_millis(140));
            }
            self.event(id, "verify", "Xác minh phiên bản mô phỏng");
            entry.after = item
                .target
                .clone()
                .or_else(|| Some(item.tool.current.clone()));
            return Ok(if item.target.is_some() {
                Outcome::Updated
            } else {
                Outcome::Unchanged
            });
        }
        if let Some(pending_id) = blocked_tx {
            bail!(
                "Tài nguyên {} có tác vụ gián đoạn. Dùng --recover {}",
                entry.resource,
                pending_id
            );
        }
        if item.tool.manager == "php-portable" {
            entry.status = Outcome::Running;
            let operation = crate::php::Update {
                store: self.store,
                config: self.config,
                cancel: self.cancel,
            };
            let result = operation.run(
                &item.tool,
                entry,
                item.php_backup.as_deref(),
                |stage, message| {
                    self.event(id, stage, message);
                },
            );
            *journaled = entry.php.is_some();
            return result;
        }
        let probe = item.tool.verify.as_ref().context("Thiếu lệnh xác minh")?;
        self.event(id, "check", "Kiểm tra lại bản đang cài");
        let current = observe(probe, self.config.scan_timeout_seconds, self.cancel)?;
        ensure!(
            compare(&current, &entry.before) == Some(Ordering::Equal),
            "Phiên bản đang cài đã đổi từ {} sang {current}",
            entry.before
        );
        entry.status = Outcome::Running;
        entry.step = "prepared".into();
        self.store.transaction(entry)?;
        *journaled = true;
        let isolated = matches!(item.tool.manager.as_str(), "npm" | "pnpm");
        let temporary = isolated.then(tempfile::tempdir).transpose()?;
        let cwd = temporary.as_ref().map(|dir| dir.path());
        let npm_pkg = (item.tool.manager == "npm").then(|| npm_package_name(item));
        if let Some(pkg) = npm_pkg.as_deref() {
            let cleaned = crate::discovery::cleanup_npm_staging_dirs(pkg);
            if cleaned > 0 {
                self.event(
                    id,
                    "prepare",
                    &format!("Đã dọn {cleaned} thư mục tạm npm bị kẹt"),
                );
            }
        }
        let allow_elevate = allow_uac_elevation(&item.tool);
        for command in &item.repair {
            entry.step = "repair".into();
            self.store.transaction(entry)?;
            self.command(id, "repair", command, cwd, false, None, false)?;
        }
        entry.step = item.action.name().into();
        self.store.transaction(entry)?;
        let mut exec_command = item.command.clone();
        if item.tool.manager == "npm"
            && exec_command.first().map(String::as_str) == Some("npm")
            && let Some((node_exe, npm_cli)) =
                crate::discovery::windows_npm_cli(item.tool.manager_update)
        {
            let mut rewritten = vec![
                node_exe.to_string_lossy().into_owned(),
                npm_cli.to_string_lossy().into_owned(),
            ];
            rewritten.extend(exec_command.iter().skip(1).cloned());
            exec_command = rewritten;
            if item.tool.manager_update {
                self.event(
                    id,
                    "prepare",
                    "Dùng npm đi kèm Node.js để tránh khóa thư mục khi tự cập nhật npm",
                );
            }
        }
        let run_res = self.command(
            id,
            item.action.name(),
            &exec_command,
            cwd,
            true,
            npm_pkg.as_deref(),
            allow_elevate,
        );
        if run_res.is_err()
            && let Some(pkg) = npm_pkg.as_deref()
        {
            // Never leave orphaned npm staging dirs behind after failure/cancellation,
            // otherwise subsequent manual `npm install -g` fails with ENOTEMPTY.
            let _ = crate::discovery::cleanup_npm_staging_dirs(pkg);
        }
        run_res?;
        if item.tool.manager == "winget" {
            self.store.remove_cache("inventory:winget");
        }
        entry.step = "verify".into();
        self.store.transaction(entry)?;
        self.event(id, "verify", "Xác minh phiên bản sau tác vụ");
        let after = observe(probe, self.config.scan_timeout_seconds, self.cancel)?;
        entry.after = Some(after.clone());
        if let Some(target) = &item.target {
            let order = compare(&after, target);
            ensure!(
                order == Some(Ordering::Equal)
                    || !item.pinned && order == Some(Ordering::Greater)
                    || item.tool.manager == "winget"
                        && crate::discovery::matches_winget(&item.tool.id, &after, target),
                "Không xác minh được đích {target}; phiên bản đang chạy là {after}"
            );
        }
        let order = compare(&after, &current).context("Không so sánh được phiên bản sau tác vụ")?;
        ensure!(
            order != Ordering::Less || item.action == Action::Rollback,
            "Updater đã hạ phiên bản từ {current} xuống {after}"
        );
        Ok(if order == Ordering::Equal {
            Outcome::Unchanged
        } else {
            Outcome::Updated
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn command(
        &self,
        id: &str,
        step: &str,
        command: &[String],
        cwd: Option<&std::path::Path>,
        retry: bool,
        npm_pkg: Option<&str>,
        allow_elevate: bool,
    ) -> Result<()> {
        let mut current_cmd = command.to_vec();
        let mut forced_eexist = false;
        let mut retried_online = false;
        let mut attempt = 0_u8;
        loop {
            self.event(id, step, &format!("{:?}", safe_args(&current_cmd)));
            let output = process::run(
                &current_cmd,
                Duration::from_secs(self.config.timeout_seconds),
                self.cancel,
                cwd,
                |err, line| {
                    if !line.is_empty() {
                        self.event(id, if err { "stderr" } else { "stdout" }, line);
                    }
                },
            );
            let result = output.and_then(|output| {
                self.event(id, step, &format!("Exit {:?}", output.code));
                output.checked().map(|_| ())
            });
            match result {
                Ok(()) => return Ok(()),
                Err(error) => {
                    let text = format!("{error:#}");
                    let lower = text.to_ascii_lowercase();
                    if cfg!(windows) && retry && allow_elevate && permission_denied(&text) {
                        self.event(
                            id,
                            "elevate",
                            "Thiếu quyền ghi — mở hộp thoại xác nhận nâng quyền Administrator (UAC)…",
                        );
                        return process::run_elevated(
                            &current_cmd,
                            Duration::from_secs(self.config.timeout_seconds),
                            self.cancel,
                            cwd,
                            |err, line| {
                                if !line.is_empty() {
                                    self.event(id, if err { "stderr" } else { "stdout" }, line);
                                }
                            },
                        )
                        .and_then(|output| {
                            self.event(id, "elevate", &format!("Exit {:?}", output.code));
                            output.checked().map(|_| ())
                        });
                    }
                    if retry
                        && !retried_online
                        && npm_pkg.is_some()
                        && lower.contains("etarget")
                        && !current_cmd.iter().any(|arg| arg == "--prefer-online")
                    {
                        retried_online = true;
                        current_cmd.push("--prefer-online".into());
                        self.event(
                            id,
                            "retry",
                            "Cache npm chưa thấy phiên bản mới (ETARGET), thử lại với --prefer-online",
                        );
                        continue;
                    }
                    if retry
                        && !forced_eexist
                        && npm_pkg.is_some()
                        && lower.contains("eexist")
                        && !current_cmd.iter().any(|arg| arg == "--force")
                    {
                        forced_eexist = true;
                        current_cmd.push("--force".into());
                        self.event(
                            id,
                            "retry",
                            "Phát hiện xung đột shim/file đã tồn tại (EEXIST), thử lại với --force",
                        );
                        continue;
                    }
                    if retry
                        && attempt < self.config.retries
                        && transient(&text)
                        && !text.contains("Hết thời gian chờ")
                    {
                        if let Some(pkg) = npm_pkg {
                            let cleaned = crate::discovery::cleanup_npm_staging_dirs(pkg);
                            if cleaned > 0 {
                                self.event(
                                    id,
                                    "retry",
                                    &format!("Đã dọn {cleaned} thư mục tạm npm trước khi thử lại"),
                                );
                            }
                        }
                        let delay = Duration::from_secs(
                            self.config.retry_delay_seconds * (1_u64 << attempt),
                        );
                        attempt += 1;
                        self.event(
                            id,
                            "retry",
                            &format!("Thử lại sau {} giây", delay.as_secs()),
                        );
                        let start = Instant::now();
                        while start.elapsed() < delay {
                            if self.cancel.load(AtomicOrdering::Relaxed) {
                                bail!("Đã hủy");
                            }
                            thread::sleep(Duration::from_millis(50));
                        }
                        continue;
                    }
                    return Err(error);
                }
            }
        }
    }

    fn event(&self, id: &str, step: &str, message: &str) {
        self.report(id, step, message, None);
    }

    fn report(&self, id: &str, step: &str, message: &str, outcome: Option<Outcome>) {
        let message = redact(message);
        let _ = self.log.entry(id, step, &message);
        (self.progress)(Progress {
            id: id.into(),
            step: step.into(),
            message,
            outcome,
        });
    }
}

struct RunTask<'a> {
    index: usize,
    item: &'a PlanItem,
    entry: Transaction,
    resource: String,
    lock: Option<File>,
    blocked_tx: Option<String>,
}

fn finish(entry: &mut Transaction, outcome: Outcome, error: Option<String>) {
    entry.status = outcome;
    entry.finished_at = Some(now());
    entry.error = error;
}

fn allow_uac_elevation(tool: &Tool) -> bool {
    // Never elevate user-profile package managers (npm/pnpm/cargo/uv/pipx):
    // writing into %APPDATA% or %LOCALAPPDATA% as Administrator creates
    // Admin-owned files/caches that break future non-admin manual updates.
    if tool.manager == "npm" && crate::discovery::npm_prefix_in_user_profile() {
        return false;
    }
    if matches!(
        tool.manager.as_str(),
        "pnpm" | "cargo" | "uv" | "pipx" | "rustup" | "volta" | "fnm"
    ) {
        return false;
    }
    if let Some(path) = &tool.path {
        let norm = path.to_string_lossy().replace('/', "\\").to_lowercase();
        for var in ["USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(var) {
                let base_norm = base.to_string_lossy().replace('/', "\\").to_lowercase();
                if !base_norm.is_empty() && norm.starts_with(&base_norm) {
                    return false;
                }
            }
        }
    }
    true
}

fn npm_package_name(item: &PlanItem) -> String {
    if let Some(crate::model::Probe::Package { name, .. }) = &item.tool.verify {
        return name.clone();
    }
    if let Some(spec) = item
        .command
        .iter()
        .rev()
        .find(|arg| !arg.starts_with('-') && arg.as_str() != "install" && arg.as_str() != "npm")
    {
        if let Some(idx) = spec.rfind('@')
            && idx > 0
        {
            return spec[..idx].to_owned();
        }
        return spec.clone();
    }
    item.tool.name.clone()
}

pub fn recover(
    store: &Store,
    config: &Config,
    tools: &[Tool],
    id: &str,
    cancel: &AtomicBool,
) -> Result<Vec<Transaction>> {
    let mut result = Vec::new();
    let pending: Vec<_> = store
        .transactions()?
        .into_iter()
        .filter(|entry| entry.status == Outcome::Running && (id == "all" || id == entry.id))
        .collect();
    ensure!(
        id == "all" || !pending.is_empty(),
        "Không tìm thấy transaction đang gián đoạn {id}"
    );
    for old in pending {
        let _lock = store
            .lock(&old.resource)?
            .with_context(|| format!("{} đang được giữ bởi một phiên khác", old.resource))?;
        let Some(mut entry) = store
            .transactions()?
            .into_iter()
            .find(|entry| entry.id == old.id && entry.status == Outcome::Running)
        else {
            continue;
        };
        if entry.manager == "php-portable" {
            let profile = config
                .php
                .as_ref()
                .context("Cần ghim đúng PHP trước khi phục hồi")?;
            crate::php::restore(store, profile, &mut entry)?;
            entry.step = "restored".into();
            finish(&mut entry, Outcome::Recovered, None);
            store.transaction(&entry)?;
            result.push(entry);
            continue;
        }
        let tool = tools
            .iter()
            .find(|tool| tool.id == entry.tool_id && source(tool) == entry.source)
            .with_context(|| {
                format!(
                    "Nguồn của {} đã thay đổi hoặc mất khỏi lần quét. Journal được giữ lại.",
                    entry.tool_id
                )
            })?;
        let probe = tool
            .verify
            .as_ref()
            .context("Công cụ chưa có probe phiên bản")?;
        entry.after = Some(observe(probe, config.scan_timeout_seconds, cancel)?);
        entry.step = "verified".into();
        finish(&mut entry, Outcome::Recovered, None);
        store.transaction(&entry)?;
        result.push(entry);
    }
    Ok(result)
}

pub fn resume_plan(store: &Store, tools: &[Tool]) -> Result<Vec<PlanItem>> {
    let history = store.history()?;
    let journal = store.transactions()?;
    let previous = history.iter().find(|session| {
        !session.dry_run && matches!(session.kind.as_str(), "update" | "resume" | "tui")
    });
    let Some(previous) = previous else {
        return Ok(Vec::new());
    };
    plan(
        tools
            .iter()
            .filter(|tool| {
                previous.tools.iter().any(|entry| {
                    let status = journal
                        .iter()
                        .find(|record| record.id == entry.id)
                        .map_or(entry.status, |record| record.status);
                    entry.action == "update"
                        && entry.tool_id == tool.id
                        && source(tool) == entry.source
                        && compare(&entry.before, &tool.current) == Some(Ordering::Equal)
                        && matches!(
                            status,
                            Outcome::Queued
                                | Outcome::Failed
                                | Outcome::Cancelled
                                | Outcome::Recovered
                        )
                })
            })
            .cloned(),
    )
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathCandidate {
    pub path: PathBuf,
    pub real_path: Option<PathBuf>,
    pub active: bool,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticFinding {
    pub severity: &'static str,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    pub tool: Tool,
    pub path_matches: Vec<PathBuf>,
    pub candidates: Vec<PathCandidate>,
    pub update_plan: Option<PlanItem>,
    pub install_directory: Option<PathBuf>,
    pub directory_read_only: Option<bool>,
    pub directory_writable: Option<bool>,
    pub policy: crate::model::Policy,
    pub config_file: PathBuf,
    pub platform: &'static str,
    pub findings: Vec<DiagnosticFinding>,
}

pub fn diagnose_tool(
    tool: &Tool,
    config: &Config,
    config_file: &Path,
    cancel: &AtomicBool,
) -> DiagnosticReport {
    let command = tool
        .verify
        .as_ref()
        .and_then(|probe| match probe {
            crate::model::Probe::Command(command) => command.first().map(String::as_str),
            _ => None,
        })
        .unwrap_or(&tool.name);
    let path_matches = process::find_all(command);
    let candidates: Vec<PathCandidate> = path_matches
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            let real_path = candidate.canonicalize().ok();
            let is_ps1 = candidate
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ps1"));
            let version = if is_ps1 || cancel.load(AtomicOrdering::Relaxed) {
                None
            } else {
                process::run(
                    &cmd(&[&candidate.to_string_lossy(), "--version"]),
                    Duration::from_secs(5),
                    cancel,
                    None,
                    |_, _| {},
                )
                .ok()
                .and_then(|out| out.checked().ok().and_then(crate::model::version))
            };
            PathCandidate {
                path: candidate.clone(),
                real_path,
                active: index == 0,
                version,
            }
        })
        .collect();
    let install_directory = tool
        .path
        .as_ref()
        .and_then(|path| path.parent())
        .map(Path::to_path_buf);
    let directory_read_only = install_directory
        .as_deref()
        .and_then(|dir| dir.metadata().ok())
        .map(|entry| entry.permissions().readonly());
    let directory_writable = install_directory.as_deref().map(probe_writable);
    let mut findings = Vec::new();
    if candidates.len() > 1 {
        findings.push(DiagnosticFinding {
            severity: "warning",
            title: "PATH shadowing".into(),
            detail: format!(
                "Tìm thấy {} executable '{}' trong PATH; bản đầu tiên đang chiếm quyền ưu tiên.",
                candidates.len(),
                redact(command)
            ),
        });
    }
    if directory_writable == Some(false) {
        findings.push(DiagnosticFinding {
            severity: "error",
            title: "Không có quyền ghi thư mục cài đặt".into(),
            detail: install_directory
                .as_ref()
                .map(|dir| redact(&dir.display().to_string()))
                .unwrap_or_default(),
        });
    }
    if tool.status == crate::model::Status::CheckFailed {
        findings.push(DiagnosticFinding {
            severity: "error",
            title: "Lỗi kiểm tra phiên bản / nguồn cài".into(),
            detail: redact(&tool.detail),
        });
    }
    if tool.metadata_stale {
        findings.push(DiagnosticFinding {
            severity: "warning",
            title: "Metadata từ cache cũ".into(),
            detail: "Kết nối mạng hoặc nguồn metadata gần nhất bị gián đoạn.".into(),
        });
    }
    if tool.rollback.is_none() && tool.php.is_none() {
        findings.push(DiagnosticFinding {
            severity: "info",
            title: "Nguồn cài không hỗ trợ rollback tự động".into(),
            detail: format!(
                "Manager '{}' không có lệnh pin/rollback mặc định.",
                tool.manager
            ),
        });
    }
    let mut plan_items = plan([tool.clone()]).unwrap_or_default();
    DiagnosticReport {
        tool: tool.clone(),
        path_matches,
        candidates,
        update_plan: plan_items.pop(),
        install_directory,
        directory_read_only,
        directory_writable,
        policy: config.policy(&tool.id),
        config_file: config_file.to_path_buf(),
        platform: std::env::consts::OS,
        findings,
    }
}

fn probe_writable(dir: &Path) -> bool {
    tempfile::Builder::new()
        .prefix(".deguenv-probe-")
        .tempfile_in(dir)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Probe, Status};

    fn sample_npm_tool(id: &str, name: &str, current: &str, latest: &str) -> Tool {
        let mut tool = Tool::new(id, name, "NPM", "npm");
        tool.current = current.into();
        tool.latest = latest.into();
        tool.target = Some(latest.into());
        tool.status = Status::Outdated;
        tool.update = Some(cmd(&["npm", "install", "-g", &format!("{name}@latest")]));
        tool.pin = Some(cmd(&[
            "npm",
            "install",
            "-g",
            &format!("{name}@{{version}}"),
        ]));
        tool.verify = Some(Probe::Package {
            manager: "npm".into(),
            name: name.into(),
        });
        tool
    }

    #[test]
    fn version_change_classifies_bumps_correctly() {
        assert_eq!(version_change("1.2.3", Some("2.0.0")), "major");
        assert_eq!(version_change("1.2.3", Some("1.3.0")), "minor");
        assert_eq!(version_change("1.2.3", Some("1.2.4")), "patch");
        assert_eq!(version_change("1.2.3", Some("1.2.0")), "downgrade");
        assert_eq!(version_change("1.2.3", Some("1.2.3")), "same");
        assert_eq!(version_change("1.2.3", None), "unknown");
    }

    #[test]
    fn repair_maps_known_errors_and_resume_plans_unfinished_items() {
        let ts = sample_npm_tool("npm:typescript", "typescript", "5.8.0", "5.9.0");
        let fp = source(&ts);
        let failed_tx = Transaction {
            id: "tx-1".into(),
            tool_id: ts.id.clone(),
            manager: "npm".into(),
            resource: "npm".into(),
            source: fp.clone(),
            action: "update".into(),
            before: "5.8.0".into(),
            target: Some("5.9.0".into()),
            after: None,
            status: Outcome::Failed,
            step: "update".into(),
            error: Some("npm error code EINTEGRITY checksum mismatch".into()),
            started_at: now(),
            finished_at: Some(now()),
            php: None,
        };
        let repairs = repair(
            std::slice::from_ref(&ts),
            std::slice::from_ref(&failed_tx),
            "all",
        )
        .unwrap();
        assert_eq!(repairs.len(), 1);
        let plan_item = repairs[0].plan.as_ref().unwrap();
        assert_eq!(plan_item.action, Action::Fix);
        assert_eq!(plan_item.repair, vec![cmd(&["npm", "cache", "verify"])]);

        // Resume plan picks up failed tool from latest session
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            data: dir.path().join("data"),
            shared: dir.path().join("shared"),
            logs: dir.path().join("logs"),
        };
        store.transaction(&failed_tx).unwrap();
        store
            .save(&Session {
                id: "s1".into(),
                kind: "tui".into(),
                started_at: now(),
                finished_at: Some(now()),
                status: Outcome::Failed,
                dry_run: false,
                demo: false,
                log_dir: String::new(),
                tools: vec![failed_tx],
            })
            .unwrap();
        let resumed = resume_plan(&store, std::slice::from_ref(&ts)).unwrap();
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0].tool.id, "npm:typescript");

        // Diagnose produces writable check & findings
        let cancel = AtomicBool::new(false);
        let mut tool = ts;
        tool.path = Some(dir.path().join("ts.cmd"));
        let report = diagnose_tool(
            &tool,
            &Config::default(),
            &dir.path().join("cfg.json"),
            &cancel,
        );
        assert_eq!(report.directory_writable, Some(true));
        assert!(report.findings.iter().any(|f| f.severity == "info"));
    }
}
