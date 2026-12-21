//! State and actions of the Docker tab.

use super::{Dashboard, Message, Panel};
use crate::{
    docker::{self, Check, Container, Remote, Updated},
    model::Language,
    process::redact,
    state::{Log, Session},
};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(super) struct Listing {
    inventory: docker::Inventory,
    raw: docker::Raw,
    previews: HashMap<String, Result<Vec<String>, String>>,
}

pub(super) enum DockerMessage {
    Listed(u64, Box<Result<Listing, String>>),
    Checked(u64, String, Remote),
    CheckDone(u64),
    Log(String, String, String),
    Started(String),
    Updated(String, Result<Updated, String>),
    RunDone(Result<Session, String>),
}

/// Result of the last update of a container, keyed by name because a
/// recreated container gets a new ID. Shown until the next manual recheck.
#[derive(Clone)]
pub(super) enum Outcome {
    Running,
    Updated(Updated),
    Failed(String),
}

pub(super) struct LogLine {
    pub at: String,
    pub name: String,
    pub step: String,
    pub text: String,
}

pub(super) struct Run {
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    pub total: usize,
    pub done: usize,
    pub current: Option<String>,
    pub started: Instant,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum DockerFilter {
    #[default]
    All,
    Updates,
    Running,
    Issues,
}

impl DockerFilter {
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Updates,
            Self::Updates => Self::Running,
            Self::Running => Self::Issues,
            Self::Issues => Self::All,
        }
    }

    pub fn label(self, language: Language) -> &'static str {
        match self {
            Self::All => language.text("Tất cả", "All"),
            Self::Updates => language.text("Cập nhật", "Updates"),
            Self::Running => language.text("Đang chạy", "Running"),
            Self::Issues => language.text("Cần chú ý", "Attention"),
        }
    }

    fn matches(self, container: &Container) -> bool {
        match self {
            Self::All => true,
            Self::Updates => container.has_update(),
            Self::Running => container.running(),
            Self::Issues => {
                matches!(container.check, Check::Failed { .. })
                    || container.blocker.is_some()
                    || container.health.as_deref() == Some("unhealthy")
            }
        }
    }
}

#[derive(Default)]
pub(super) struct DockerTab {
    pub containers: Vec<Container>,
    pub raw: docker::Raw,
    /// Commands each update would run, or why it cannot run.
    pub previews: HashMap<String, Result<Vec<String>, String>>,
    pub server: Option<String>,
    pub error: Option<String>,
    pub listing: bool,
    pub checking: bool,
    pub loaded: bool,
    pub cursor: usize,
    pub offset: usize,
    pub filter: DockerFilter,
    pub query: String,
    pub searching: bool,
    pub detail_scroll: u16,
    pub detail_scroll_max: u16,
    pub selected: BTreeSet<String>,
    /// Container IDs waiting for the user's confirmation.
    pub confirm: Option<Vec<String>>,
    pub logs: VecDeque<LogLine>,
    pub run: Option<Run>,
    pub outcomes: HashMap<String, Outcome>,
    pub checked_at: Option<Instant>,
    generation: u64,
    scan_cancel: Arc<AtomicBool>,
    scan_handle: Option<JoinHandle<()>>,
}

impl DockerTab {
    pub fn busy(&self) -> bool {
        self.listing || self.checking || self.run.is_some()
    }

    pub fn visible(&self) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        self.containers
            .iter()
            .enumerate()
            .filter(|(_, container)| {
                self.filter.matches(container)
                    && (q.is_empty()
                        || container.name.to_lowercase().contains(&q)
                        || container.image.to_lowercase().contains(&q)
                        || container.compose.as_ref().is_some_and(|c| {
                            c.project.to_lowercase().contains(&q)
                                || c.service.to_lowercase().contains(&q)
                        }))
            })
            .map(|(index, _)| index)
            .collect()
    }

    pub fn focused(&self) -> Option<&Container> {
        let visible = self.visible();
        let index = *visible.get(self.cursor).or_else(|| visible.first())?;
        self.containers.get(index)
    }

    pub fn targets(&self) -> Vec<&Container> {
        let ids = self.confirm.as_deref().unwrap_or_default();
        self.containers
            .iter()
            .filter(|c| ids.contains(&c.id))
            .collect()
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        let updates = self.containers.iter().filter(|c| c.has_update()).count();
        let failed = self
            .containers
            .iter()
            .filter(|c| matches!(c.check, Check::Failed { .. }))
            .count();
        let running = self.containers.iter().filter(|c| c.running()).count();
        (updates, failed, running)
    }

    fn push_log(&mut self, name: &str, step: &str, text: &str) {
        if self.logs.len() >= 500 {
            self.logs.pop_front();
        }
        self.logs.push_back(LogLine {
            at: chrono::Local::now().format("%H:%M:%S").to_string(),
            name: name.into(),
            step: step.into(),
            text: redact(text),
        });
    }

    /// Stops background work and waits for it; a running update rolls back.
    pub fn shutdown(&mut self) {
        self.scan_cancel.store(true, Ordering::Relaxed);
        if let Some(run) = &self.run {
            run.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.scan_handle.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.run.as_mut().and_then(|run| run.handle.take()) {
            let _ = handle.join();
        }
    }
}

impl Dashboard {
    pub(super) fn open_docker(&mut self) {
        self.show(Panel::Docker);
        if !self.docker.loaded && !self.docker.busy() {
            self.docker_scan(false);
        }
    }

    pub(super) fn docker_scan(&mut self, refresh: bool) {
        if self.docker.run.is_some() {
            return;
        }
        self.docker.scan_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.docker.scan_cancel = cancel.clone();
        self.docker.generation += 1;
        let generation = self.docker.generation;
        self.docker.listing = true;
        self.docker.checking = false;
        self.docker.loaded = true;
        self.docker.error = None;
        if refresh {
            self.docker.outcomes.clear();
        }
        let sender = self.sender.clone();
        let store = self.app.store.clone();
        let demo = self.app.args.demo;
        let workers = self.app.config.workers;
        let timeout = Duration::from_secs(self.app.config.scan_timeout_seconds.max(10));
        let previous = self.docker.scan_handle.take();
        self.docker.scan_handle = Some(thread::spawn(move || {
            if let Some(previous) = previous {
                let _ = previous.join();
            }
            let send = |message| {
                let _ = sender.send(Message::Docker(message));
            };
            let listed = if demo {
                thread::sleep(Duration::from_millis(150));
                Ok((docker::demo(), docker::Raw::default()))
            } else {
                docker::list(&cancel).map_err(|error| redact(&format!("{error:#}")))
            };
            let listed = listed.map(|(inventory, raw)| {
                let previews = inventory
                    .containers
                    .iter()
                    .map(|c| (c.id.clone(), docker::preview(c, &raw, demo)))
                    .collect();
                Listing {
                    inventory,
                    raw,
                    previews,
                }
            });
            let containers = listed
                .as_ref()
                .map(|listing| listing.inventory.containers.clone())
                .unwrap_or_default();
            send(DockerMessage::Listed(generation, Box::new(listed)));
            if !demo && !containers.is_empty() {
                let checker = docker::Checker {
                    store: Some(&store),
                    refresh,
                    timeout,
                    cancel: &cancel,
                };
                checker.check(&containers, workers, |key, remote| {
                    send(DockerMessage::Checked(
                        generation,
                        key.to_owned(),
                        remote.clone(),
                    ));
                });
            }
            send(DockerMessage::CheckDone(generation));
        }));
    }

    pub(super) fn docker_message(&mut self, message: DockerMessage) {
        let language = self.appearance().language;
        let mut status = None;
        let mut rescan = false;
        let tab = &mut self.docker;
        match message {
            DockerMessage::Listed(generation, result) if generation == tab.generation => {
                tab.listing = false;
                match *result {
                    Ok(listing) => {
                        let focus = tab.focused().map(|c| c.name.clone());
                        tab.server = Some(listing.inventory.server_version);
                        tab.containers = listing.inventory.containers;
                        tab.raw = listing.raw;
                        tab.previews = listing.previews;
                        tab.checking = !tab.containers.is_empty() && !self.app.args.demo;
                        let ids: BTreeSet<&String> = tab.containers.iter().map(|c| &c.id).collect();
                        tab.selected.retain(|id| ids.contains(id));
                        tab.cursor = focus
                            .and_then(|name| tab.containers.iter().position(|c| c.name == name))
                            .unwrap_or(0)
                            .min(tab.containers.len().saturating_sub(1));
                    }
                    Err(error) => {
                        tab.error = Some(error);
                        tab.containers.clear();
                        tab.checking = false;
                    }
                }
            }
            DockerMessage::Checked(generation, key, remote) if generation == tab.generation => {
                for container in &mut tab.containers {
                    if container
                        .reference()
                        .is_some_and(|image| image.key() == key)
                    {
                        docker::apply(container, &remote);
                    }
                }
            }
            DockerMessage::CheckDone(generation) if generation == tab.generation => {
                tab.checking = false;
                tab.listing = false;
                tab.checked_at = Some(Instant::now());
                let (updates, failed, _) = tab.counts();
                if tab.error.is_none() {
                    status = Some(format!(
                        "Docker · {} container · {updates} {} · {failed} {}",
                        tab.containers.len(),
                        language.text("có bản mới", "with updates"),
                        language.text("chưa kiểm tra được", "unchecked"),
                    ));
                }
            }
            DockerMessage::Log(name, step, text) => tab.push_log(&name, &step, &text),
            DockerMessage::Started(name) => {
                if let Some(run) = &mut tab.run {
                    run.current = Some(name.clone());
                }
                tab.outcomes.insert(name, Outcome::Running);
            }
            DockerMessage::Updated(name, result) => {
                if let Some(run) = &mut tab.run {
                    run.done += 1;
                    run.current = None;
                }
                let outcome = match result {
                    Ok(updated) => {
                        if let Some(container) = tab.containers.iter_mut().find(|c| c.name == name)
                        {
                            container.check = Check::Current;
                            tab.selected.remove(&container.id);
                        }
                        Outcome::Updated(updated)
                    }
                    Err(error) => Outcome::Failed(error),
                };
                tab.outcomes.insert(name, outcome);
            }
            DockerMessage::RunDone(result) => {
                if let Some(mut run) = tab.run.take()
                    && let Some(handle) = run.handle.take()
                {
                    let _ = handle.join();
                }
                let count = |failed: bool| {
                    tab.outcomes
                        .values()
                        .filter(|o| matches!(o, Outcome::Failed(_)) == failed)
                        .filter(|o| !matches!(o, Outcome::Running))
                        .count()
                };
                let (updated, failed) = (count(false), count(true));
                status = Some(match result {
                    Ok(_) => format!(
                        "Docker: {updated} {} · {failed} {}",
                        language.text("đã cập nhật", "updated"),
                        language.text("lỗi", "failed")
                    ),
                    Err(error) => error,
                });
                tab.selected.clear();
                rescan = true;
            }
            _ => {}
        }
        if let Some(status) = status {
            self.status = status;
        }
        // Demo data never changes, so a rescan would undo the simulated update.
        if rescan && !self.exiting && !self.app.args.demo {
            self.docker_scan(false);
        }
    }

    pub(super) fn docker_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if self.docker.searching {
            let tab = &mut self.docker;
            match code {
                KeyCode::Esc | KeyCode::Enter => tab.searching = false,
                KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                    tab.query.clear();
                    tab.cursor = 0;
                    tab.offset = 0;
                    tab.detail_scroll = 0;
                }
                KeyCode::Backspace => {
                    tab.query.pop();
                    tab.cursor = 0;
                    tab.offset = 0;
                    tab.detail_scroll = 0;
                }
                KeyCode::Char(ch) if !modifiers.contains(KeyModifiers::CONTROL) => {
                    tab.query.push(ch);
                    tab.cursor = 0;
                    tab.offset = 0;
                    tab.detail_scroll = 0;
                }
                _ => {}
            }
            return;
        }
        let visible = self.docker.visible();
        let len = visible.len();
        let tab = &mut self.docker;
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                let next = tab.cursor.saturating_sub(1);
                if next != tab.cursor {
                    tab.cursor = next;
                    tab.detail_scroll = 0;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let next = (tab.cursor + 1).min(len.saturating_sub(1));
                if next != tab.cursor {
                    tab.cursor = next;
                    tab.detail_scroll = 0;
                }
            }
            KeyCode::PageUp => {
                tab.cursor = tab.cursor.saturating_sub(10);
                tab.detail_scroll = 0;
            }
            KeyCode::PageDown => {
                tab.cursor = (tab.cursor + 10).min(len.saturating_sub(1));
                tab.detail_scroll = 0;
            }
            KeyCode::Home => {
                tab.cursor = 0;
                tab.detail_scroll = 0;
            }
            KeyCode::End => {
                tab.cursor = len.saturating_sub(1);
                tab.detail_scroll = 0;
            }
            KeyCode::Char('[') => {
                tab.detail_scroll = tab.detail_scroll.saturating_sub(2);
            }
            KeyCode::Char(']') => {
                tab.detail_scroll = (tab.detail_scroll + 2).min(tab.detail_scroll_max);
            }
            KeyCode::Char('/') => {
                tab.searching = true;
            }
            KeyCode::Char('v' | 'V') => {
                tab.filter = tab.filter.next();
                tab.cursor = 0;
                tab.offset = 0;
                tab.detail_scroll = 0;
            }
            KeyCode::Char(' ') => {
                if let Some(&idx) = visible.get(tab.cursor)
                    && let Some(container) = tab.containers.get(idx)
                    && container.updatable()
                    && !tab.selected.remove(&container.id)
                {
                    tab.selected.insert(container.id.clone());
                }
                tab.cursor = (tab.cursor + 1).min(len.saturating_sub(1));
                tab.detail_scroll = 0;
            }
            KeyCode::Char('a') if modifiers.contains(KeyModifiers::CONTROL) => {
                let ids: Vec<String> = visible
                    .iter()
                    .filter_map(|&idx| tab.containers.get(idx))
                    .filter(|c| c.updatable())
                    .map(|c| c.id.clone())
                    .collect();
                if ids.iter().all(|id| tab.selected.contains(id)) {
                    for id in ids {
                        tab.selected.remove(&id);
                    }
                } else {
                    tab.selected.extend(ids);
                }
            }
            KeyCode::Char('r' | 'R') => self.docker_scan(true),
            KeyCode::Char('u' | 'U') => {
                let ids: Vec<String> = self
                    .docker
                    .focused()
                    .map(|c| c.id.clone())
                    .into_iter()
                    .collect();
                self.docker_request(ids);
            }
            KeyCode::Char('n' | 'N') => {
                let ids = self.docker.selected.iter().cloned().collect();
                self.docker_request(ids);
            }
            KeyCode::Char('a' | 'A') => {
                let ids = visible
                    .iter()
                    .filter_map(|&idx| self.docker.containers.get(idx))
                    .filter(|c| c.updatable())
                    .map(|c| c.id.clone())
                    .collect();
                self.docker_request(ids);
            }
            KeyCode::Char('c' | 'C') => self.docker_stop(),
            _ => {}
        }
    }

    pub(super) fn docker_stop(&mut self) {
        if let Some(run) = &self.docker.run {
            run.cancel.store(true, Ordering::Relaxed);
            self.status = self
                .text(
                    "Đang dừng cập nhật Docker; container đang dở sẽ được khôi phục…",
                    "Stopping Docker updates; the container in progress will be restored…",
                )
                .into();
        }
    }

    /// Opens the confirmation for the given containers, keeping only those
    /// that can be updated safely.
    fn docker_request(&mut self, ids: Vec<String>) {
        if self.docker.run.is_some() {
            self.status = self
                .text(
                    "Đang có cập nhật Docker chạy.",
                    "A Docker update is already running.",
                )
                .into();
            return;
        }
        let chosen: Vec<&Container> = self
            .docker
            .containers
            .iter()
            .filter(|c| ids.contains(&c.id))
            .collect();
        let ready: Vec<String> = chosen
            .iter()
            .filter(|c| c.updatable())
            .map(|c| c.id.clone())
            .collect();
        if ready.is_empty() {
            let reason = chosen
                .first()
                .and_then(|c| c.has_update().then(|| c.blocker.clone()).flatten());
            self.status = match reason {
                Some(blocker) if chosen.len() == 1 => blocker,
                _ if ids.is_empty() => self
                    .text(
                        "Chưa chọn container nào (Space để chọn).",
                        "No container selected (Space to select).",
                    )
                    .into(),
                _ => self
                    .text(
                        "Không có container nào cần cập nhật.",
                        "No container needs an update.",
                    )
                    .into(),
            };
            return;
        }
        self.docker.confirm = Some(ready);
    }

    pub(super) fn docker_confirm_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Enter | KeyCode::Char('y' | 'Y') => {
                if let Some(ids) = self.docker.confirm.take() {
                    self.docker_start(ids);
                }
            }
            KeyCode::Esc | KeyCode::Char('n' | 'N' | 'q' | 'Q') => self.docker.confirm = None,
            _ => {}
        }
    }

    fn docker_start(&mut self, ids: Vec<String>) {
        let containers: Vec<Container> = self
            .docker
            .containers
            .iter()
            .filter(|c| ids.contains(&c.id))
            .cloned()
            .collect();
        if containers.is_empty() {
            return;
        }
        // Stop the background check so it cannot overwrite fresh results.
        self.docker.scan_cancel.store(true, Ordering::Relaxed);
        self.docker.generation += 1;
        self.docker.listing = false;
        self.docker.checking = false;
        self.docker.logs.clear();
        self.docker.outcomes.clear();
        let cancel = Arc::new(AtomicBool::new(false));
        let sender = self.sender.clone();
        let store = self.app.store.clone();
        let demo = self.app.args.demo;
        let timeout = Duration::from_secs(self.app.config.timeout_seconds.max(60));
        let total = containers.len();
        let thread_cancel = cancel.clone();
        let handle = thread::spawn(move || {
            let send = |message| {
                let _ = sender.send(Message::Docker(message));
            };
            let result = (|| -> Result<Session> {
                let log = Log::new(&store)?;
                let updater = docker::Updater {
                    store: Some(&store),
                    timeout,
                    cancel: &thread_cancel,
                    demo,
                    dry_run: false,
                };
                let mut session = docker::Session::start(&log, demo, false);
                for container in &containers {
                    if thread_cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    send(DockerMessage::Started(container.name.clone()));
                    let id = format!("docker:{}", container.name);
                    let report = |step: &str, line: &str| {
                        let _ = log.entry(&id, step, line);
                        send(DockerMessage::Log(
                            container.name.clone(),
                            step.to_owned(),
                            line.to_owned(),
                        ));
                    };
                    let result = updater.update(container, &report);
                    session.record(container, &result);
                    send(DockerMessage::Updated(
                        container.name.clone(),
                        result.map_err(|error| redact(&format!("{error:#}"))),
                    ));
                }
                session.finish(&store)
            })();
            send(DockerMessage::RunDone(
                result.map_err(|error| redact(&format!("{error:#}"))),
            ));
        });
        self.docker.run = Some(Run {
            cancel,
            handle: Some(handle),
            total,
            done: 0,
            current: None,
            started: Instant::now(),
        });
        self.status = format!(
            "{} {total} container…",
            self.text("Đang cập nhật", "Updating")
        );
    }
}
