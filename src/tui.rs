mod docker_tab;
mod self_update;
mod settings;
mod view;

use self::settings::{Draft, Edit};
use crate::{
    App,
    discovery::ScanResult,
    engine::{self, DiagnosticReport, Engine, PlanItem, Progress},
    model::{Config, Language, Level, Php, Status, Tool, UiSettings},
    process::redact,
    state::{Log, Outcome, Session, Transaction, UiPreferences, write_json},
};
use anyhow::Result;
use crossbeam_channel::{Receiver, Sender, bounded};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Position, Rect},
    widgets::TableState,
};
use std::{
    collections::{BTreeSet, VecDeque},
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

enum Message {
    Scan(Result<(ScanResult, Log, Option<Php>)>),
    ScanProgress(String),
    ScanPartial(Vec<Tool>),
    Log(Log),
    Done(Result<Session>),
    Progress(Progress),
    Diagnose(String, Box<DiagnosticReport>),
    Recovered(Result<Vec<Transaction>>),
    Docker(docker_tab::DockerMessage),
    SelfUpdate(self_update::SelfMessage),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum ColorMode {
    Auto,
    Always,
    Never,
}

enum Panel {
    Settings,
    Docker,
    About,
    Info,
    Jobs,
    History {
        sessions: Vec<Session>,
        selected_session: Option<usize>,
        cursor: usize,
    },
    Review {
        title: &'static str,
        notes: Vec<String>,
        items: Vec<PlanItem>,
        enabled: Vec<bool>,
        cursor: usize,
    },
    Diagnose {
        tool_id: String,
        tool_name: String,
        report: Option<Box<DiagnosticReport>>,
    },
    SaveGroup {
        name: String,
    },
    Logs,
    Help,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Tools,
    Jobs,
    History,
    Settings,
    Docker,
    About,
}

impl Section {
    const ALL: [Self; 6] = [
        Self::Tools,
        Self::Jobs,
        Self::History,
        Self::Settings,
        Self::Docker,
        Self::About,
    ];

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Tools => language.text("Công cụ", "Tools"),
            Self::Jobs => language.text("Tác vụ", "Jobs"),
            Self::History => language.text("Lịch sử", "History"),
            Self::Settings => language.text("Cài đặt", "Settings"),
            Self::Docker => "Docker",
            Self::About => language.text("Giới thiệu", "About"),
        }
    }
}

#[derive(Clone, Copy)]
enum SettingsExit {
    Back,
    Section(Section),
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Tools,
    Logs,
    Actions,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Updates,
    Running,
    Issues,
    Selected,
}

impl Filter {
    const PRIMARY: [Self; 3] = [Self::All, Self::Updates, Self::Issues];

    fn next(self) -> Self {
        match self {
            Self::All => Self::Updates,
            Self::Updates => Self::Running,
            Self::Running => Self::Issues,
            Self::Issues => Self::Selected,
            Self::Selected => Self::All,
        }
    }

    fn key_name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Updates => "updates",
            Self::Running => "running",
            Self::Issues => "issues",
            Self::Selected => "selected",
        }
    }

    fn from_key(key: &str) -> Self {
        match key {
            "updates" => Self::Updates,
            "running" => Self::Running,
            "issues" => Self::Issues,
            "selected" => Self::Selected,
            _ => Self::All,
        }
    }

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::All => language.text("Tất cả", "All"),
            Self::Updates => language.text("Cập nhật", "Updates"),
            Self::Running => language.text("Đang chạy", "Running"),
            Self::Issues => language.text("Cần chú ý", "Attention"),
            Self::Selected => language.text("Đã chọn", "Selected"),
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum SortOrder {
    #[default]
    Default,
    Status,
    Name,
    Source,
    Priority,
}

impl SortOrder {
    fn next(self) -> Self {
        match self {
            Self::Default => Self::Status,
            Self::Status => Self::Name,
            Self::Name => Self::Source,
            Self::Source => Self::Priority,
            Self::Priority => Self::Default,
        }
    }

    fn key_name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Status => "status",
            Self::Name => "name",
            Self::Source => "source",
            Self::Priority => "priority",
        }
    }

    fn from_key(key: &str) -> Self {
        match key {
            "status" => Self::Status,
            "name" => Self::Name,
            "source" => Self::Source,
            "priority" => Self::Priority,
            _ => Self::Default,
        }
    }

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Default => language.text("Nhóm", "Group"),
            Self::Status => language.text("Trạng thái", "Status"),
            Self::Name => language.text("Tên A–Z", "Name A–Z"),
            Self::Source => language.text("Nguồn", "Source"),
            Self::Priority => language.text("Ưu tiên", "Priority"),
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Update,
    Selected,
    All,
    Info,
    Jobs,
    Refresh,
    Exit,
}

impl Action {
    const ALL: [Self; 7] = [
        Self::Update,
        Self::Selected,
        Self::All,
        Self::Info,
        Self::Jobs,
        Self::Refresh,
        Self::Exit,
    ];

    fn key(self) -> char {
        match self {
            Self::Update => 'u',
            Self::Selected => 'n',
            Self::All => 'a',
            Self::Info => 'i',
            Self::Jobs => 'w',
            Self::Refresh => 'R',
            Self::Exit => 'q',
        }
    }

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Update => language.text("Cập nhật", "Update"),
            Self::Selected => language.text("Mục chọn", "Selected"),
            Self::All => language.text("Cập nhật tất cả", "Update all"),
            Self::Info => language.text("Chi tiết", "Details"),
            Self::Jobs => language.text("Tác vụ", "Jobs"),
            Self::Refresh => language.text("Quét lại", "Rescan"),
            Self::Exit => language.text("Thoát", "Quit"),
        }
    }
}

#[derive(Default)]
struct HitAreas {
    table: Rect,
    rows: usize,
    logs: Rect,
    actions: Vec<(Rect, usize)>,
    tabs: Vec<Rect>,
    panel_scroll_max: usize,
    navigation: Vec<(Rect, Section)>,
    settings: Vec<(Rect, Edit)>,
    search: Rect,
    filters: Vec<(Rect, Filter)>,
    sort: Rect,
    group: Rect,
    catalog: Rect,
    docker_rows: Rect,
    docker_details: Rect,
    confirm: Vec<(Rect, bool)>,
}

struct Activity {
    at: String,
    id: String,
    step: String,
    text: String,
}

struct Job {
    id: String,
    name: String,
    manager: String,
    version: String,
    worker: Option<usize>,
    started: Option<Instant>,
    elapsed: Option<Duration>,
    stage: String,
    output: String,
    percent: Option<u16>,
    outcome: Option<Outcome>,
}

impl Job {
    fn active(&self) -> bool {
        self.worker.is_some() && self.outcome.is_none()
    }

    fn elapsed(&self) -> Duration {
        self.elapsed
            .or_else(|| self.started.map(|time| time.elapsed()))
            .unwrap_or_default()
    }
}

struct Dashboard {
    app: App,
    tools: Vec<Tool>,
    selected: BTreeSet<String>,
    cursor: TableState,
    filter: Filter,
    sort: SortOrder,
    active_group: Option<String>,
    query: String,
    query_cursor: usize,
    searching: bool,
    all_supported: bool,
    focus: Focus,
    action_index: usize,
    hits: HitAreas,
    logs: VecDeque<Activity>,
    log_dir: Option<std::path::PathBuf>,
    filter_logs: bool,
    log_offset: usize,
    jobs: Vec<Job>,
    live_workers: Arc<AtomicUsize>,
    run_started: Option<Instant>,
    run_elapsed: Option<Duration>,
    sender: Sender<Message>,
    cancel: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    task: Option<JoinHandle<()>>,
    diagnosing: bool,
    diagnose_cancel: Arc<AtomicBool>,
    scanning: bool,
    scan_stage: String,
    panel: Option<Panel>,
    tool_transactions: Vec<Transaction>,
    tab: usize,
    scroll: usize,
    status: String,
    exiting: bool,
    settings: Option<Draft>,
    settings_exit: Option<SettingsExit>,
    from_snapshot: bool,
    tick: usize,
    monochrome: bool,
    dirty: bool,
    docker: docker_tab::DockerTab,
    update: self_update::SelfUpdate,
}

pub fn run(mut app: App, cancel: Arc<AtomicBool>) -> Result<()> {
    settings::load_demo(&mut app)?;
    match app.args.color {
        ColorMode::Always => crossterm::style::force_color_output(true),
        ColorMode::Never => crossterm::style::force_color_output(false),
        ColorMode::Auto => {}
    }
    let (sender, receiver) = bounded(512);
    let mut dashboard = Dashboard::new(app, cancel, sender);
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));
    enable_raw_mode()?;
    let _restore = RestoreTerminal;
    let mut output = io::stdout();
    execute!(
        output,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    let mut terminal = Terminal::new(CrosstermBackend::new(output))?;
    dashboard.scan(dashboard.app.args.refresh);
    if dashboard.app.config.check_self_update {
        dashboard.self_check(false);
    }
    let result = dashboard.event_loop(&mut terminal, &receiver);
    dashboard.cancel.store(true, Ordering::Relaxed);
    dashboard.diagnose_cancel.store(true, Ordering::Relaxed);
    dashboard.docker.shutdown();
    dashboard.update.shutdown();
    drop(receiver);
    dashboard.join();
    result
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
}

struct RestoreTerminal;

impl Drop for RestoreTerminal {
    fn drop(&mut self) {
        restore_terminal();
    }
}

impl Dashboard {
    fn appearance(&self) -> UiSettings {
        self.settings
            .as_ref()
            .map_or(self.app.config.ui, |settings| settings.current.ui)
    }

    fn text<'a>(&self, vietnamese: &'a str, english: &'a str) -> &'a str {
        self.appearance().language.text(vietnamese, english)
    }

    fn new(app: App, cancel: Arc<AtomicBool>, sender: Sender<Message>) -> Self {
        let workers = app.config.workers.clamp(1, 16);
        let prefs = app.store.load_preferences();
        let active_group = app.args.group.clone().or_else(|| {
            prefs
                .active_group
                .filter(|name| app.config.groups.contains_key(name))
        });
        let all_supported = app.args.all_supported || prefs.all_supported;
        let filter = Filter::from_key(&prefs.filter);
        let sort = SortOrder::from_key(&prefs.sort);
        let snapshot = app.store.load_snapshot();
        let from_snapshot = snapshot.as_ref().is_some_and(|list| !list.is_empty());
        let tools = snapshot.unwrap_or_default();
        let monochrome = app.args.color == ColorMode::Never;
        let mut ui = Self {
            all_supported,
            app,
            tools,
            selected: BTreeSet::new(),
            cursor: TableState::default(),
            filter,
            sort,
            active_group,
            query: String::new(),
            query_cursor: 0,
            searching: false,
            focus: Focus::Tools,
            action_index: 0,
            hits: HitAreas::default(),
            logs: VecDeque::new(),
            log_dir: None,
            filter_logs: false,
            log_offset: 0,
            jobs: Vec::new(),
            live_workers: Arc::new(AtomicUsize::new(workers)),
            run_started: None,
            run_elapsed: None,
            sender,
            cancel,
            paused: Arc::new(AtomicBool::new(false)),
            task: None,
            diagnosing: false,
            diagnose_cancel: Arc::new(AtomicBool::new(false)),
            scanning: false,
            scan_stage: String::new(),
            panel: None,
            tool_transactions: Vec::new(),
            tab: 0,
            scroll: 0,
            status: String::new(),
            exiting: false,
            settings: None,
            settings_exit: None,
            from_snapshot,
            tick: 0,
            monochrome,
            dirty: true,
            docker: docker_tab::DockerTab::default(),
            update: self_update::SelfUpdate::default(),
        };
        if !ui.tools.is_empty() {
            ui.reset_cursor(None);
        }
        ui
    }

    fn persist_prefs(&self) {
        self.app.store.save_preferences(&UiPreferences {
            sort: self.sort.key_name().into(),
            filter: self.filter.key_name().into(),
            active_group: self.active_group.clone(),
            all_supported: self.all_supported,
        });
    }

    fn busy(&self) -> bool {
        self.scanning
            || self.task.is_some()
            || self.diagnosing
            || self.docker.busy()
            || self.update.busy()
    }

    fn run_duration(&self) -> Option<Duration> {
        self.run_elapsed
            .or_else(|| self.run_started.map(|start| start.elapsed()))
    }

    fn event_loop(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
        receiver: &Receiver<Message>,
    ) -> Result<()> {
        let mut last_tick = Instant::now();
        loop {
            for message in receiver.try_iter().take(512) {
                self.message(message);
                self.dirty = true;
            }
            if self.exiting
                && self.task.is_none()
                && self.docker.run.is_none()
                && self.update.run.is_none()
            {
                return Ok(());
            }
            let tick_interval = if self.busy() {
                Duration::from_millis(120)
            } else {
                Duration::from_secs(1)
            };
            if last_tick.elapsed() >= tick_interval {
                last_tick = Instant::now();
                if self.busy() {
                    self.tick = self.tick.wrapping_add(1);
                    self.dirty = true;
                }
            }
            if self.dirty {
                terminal.draw(|frame| view::draw(frame, self))?;
                self.dirty = false;
            }
            let poll_wait = if self.busy() {
                Duration::from_millis(40)
            } else {
                Duration::from_millis(150)
            };
            if event::poll(poll_wait)? {
                match event::read()? {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        self.key(key.code, key.modifiers)?;
                        self.dirty = true;
                    }
                    Event::Mouse(mouse) => {
                        if matches!(
                            mouse.kind,
                            MouseEventKind::Down(_)
                                | MouseEventKind::ScrollUp
                                | MouseEventKind::ScrollDown
                        ) {
                            self.mouse(mouse)?;
                            self.dirty = true;
                        }
                    }
                    Event::Paste(text) => {
                        let text: String = text.chars().filter(|ch| !ch.is_control()).collect();
                        if !text.is_empty() {
                            if matches!(self.panel, Some(Panel::Docker)) && self.docker.searching {
                                self.docker.query.push_str(&text);
                                self.docker.cursor = 0;
                                self.docker.offset = 0;
                                self.docker.detail_scroll = 0;
                                self.dirty = true;
                            } else if self.searching {
                                self.insert_query(&text);
                                self.dirty = true;
                            }
                        }
                    }
                    Event::Resize(_, _) => {
                        self.dirty = true;
                    }
                    _ => {}
                }
            }
        }
    }

    fn insert_query(&mut self, text: &str) {
        let byte_pos = char_to_byte_idx(&self.query, self.query_cursor);
        self.query.insert_str(byte_pos, text);
        self.query_cursor += text.chars().count();
        self.reset_cursor(None);
    }

    fn scan(&mut self, refresh: bool) {
        if self.task.is_some() {
            return;
        }
        self.status = self.text("Đang quét công cụ…", "Scanning tools…").into();
        self.scan_stage = self
            .text("Khởi tạo bộ quét…", "Initializing scanner…")
            .into();
        self.scanning = true;
        self.run_started = Some(Instant::now());
        self.run_elapsed = None;
        self.cancel.store(false, Ordering::Relaxed);
        self.log(
            "system",
            "scan",
            self.text(
                "Đang quét phiên bản và nguồn cài.",
                "Checking versions and install sources.",
            ),
        );
        let (mut app, sender, cancel, supported) = (
            self.app.clone(),
            self.sender.clone(),
            self.cancel.clone(),
            self.all_supported,
        );
        self.task = Some(thread::spawn(move || {
            let result = (|| {
                let log = Log::new(&app.store)?;
                Log::prune(
                    &app.store.logs,
                    app.config.logs.retention_days,
                    app.config.logs.max_total_mb,
                    &log.id,
                );
                let pin_warning = app.auto_pin_php(&cancel).err();
                let progress_sender = sender.clone();
                let progress_cb = |msg: &str| {
                    let _ = progress_sender.try_send(Message::ScanProgress(msg.to_owned()));
                };
                let partial_sender = sender.clone();
                let partial_cb = |batch: &[Tool]| {
                    let _ = partial_sender.try_send(Message::ScanPartial(batch.to_vec()));
                };
                let mut scanner = app.scanner(&log, &cancel);
                scanner.refresh = refresh;
                scanner.all_supported = supported;
                scanner.on_progress = Some(&progress_cb);
                scanner.on_partial = Some(&partial_cb);
                let mut result = scanner.scan()?;
                if let Some(error) = pin_warning {
                    result.warnings.push(redact(&format!("PHP: {error:#}")));
                }
                log.summary(&result)?;
                Ok((result, log, app.config.php))
            })();
            let _ = sender.send(Message::Scan(result));
        }));
    }

    fn start(&mut self, items: Vec<PlanItem>) {
        if self.task.is_some() {
            self.status = self
                .text(
                    "Đang chạy tác vụ. Mở Tác vụ để theo dõi hàng đợi.",
                    "An operation is running. Open Jobs to follow the queue.",
                )
                .into();
            return;
        }
        if self.update.run.is_some() {
            self.status = self
                .text(
                    "DeguEnv đang tự cập nhật. Hãy đợi xong rồi cập nhật công cụ.",
                    "DeguEnv is updating itself. Update tools once it finishes.",
                )
                .into();
            return;
        }
        self.panel = None;
        if items.is_empty() {
            self.status = self
                .text(
                    "Không có mục đủ điều kiện cập nhật.",
                    "There are no eligible updates.",
                )
                .into();
            return;
        }
        self.cancel.store(false, Ordering::Relaxed);
        self.paused.store(false, Ordering::Relaxed);
        self.run_started = Some(Instant::now());
        self.run_elapsed = None;
        self.status = format!(
            "{} {}",
            self.text("Số tác vụ đang xử lý", "Jobs in this run"),
            items.len()
        );
        self.jobs = items
            .iter()
            .map(|item| Job {
                id: item.tool.id.clone(),
                name: item.tool.name.clone(),
                manager: item.tool.manager.clone(),
                version: format!(
                    "{} → {}",
                    item.tool.current,
                    item.target.as_deref().unwrap_or("—")
                ),
                worker: None,
                started: None,
                elapsed: None,
                stage: "queued".into(),
                output: String::new(),
                percent: None,
                outcome: None,
            })
            .collect();
        let (app, sender, cancel, paused, live_workers) = (
            self.app.clone(),
            self.sender.clone(),
            self.cancel.clone(),
            self.paused.clone(),
            self.live_workers.clone(),
        );
        self.task = Some(thread::spawn(move || {
            let result = (|| {
                let log = Log::new(&app.store)?;
                Log::prune(
                    &app.store.logs,
                    app.config.logs.retention_days,
                    app.config.logs.max_total_mb,
                    &log.id,
                );
                let _ = sender.send(Message::Log(log.clone()));
                let engine = Engine {
                    config: &app.config,
                    store: &app.store,
                    log: &log,
                    cancel: &cancel,
                    paused: &paused,
                    workers: Some(&live_workers),
                    demo: app.args.demo,
                    dry_run: app.args.dry_run,
                    progress: &|event| {
                        let output = matches!(event.step.as_str(), "stdout" | "stderr");
                        let message = Message::Progress(event);
                        if output {
                            let _ = sender.try_send(message);
                        } else {
                            let _ = sender.send(message);
                        }
                    },
                };
                engine.execute(items, "tui")
            })();
            let _ = sender.send(Message::Done(result));
        }));
    }

    fn start_diagnose(&mut self) {
        let Some(tool) = self.focused().cloned() else {
            return;
        };
        self.diagnose_cancel.store(true, Ordering::Relaxed);
        let diag_cancel = Arc::new(AtomicBool::new(false));
        self.diagnose_cancel = diag_cancel.clone();
        let tool_id = tool.id.clone();
        let tool_name = tool.name.clone();
        self.diagnosing = true;
        self.show(Panel::Diagnose {
            tool_id: tool_id.clone(),
            tool_name,
            report: None,
        });
        let config = self.app.config.clone();
        let config_file = self.app.config_file.clone();
        let sender = self.sender.clone();
        thread::spawn(move || {
            let report = engine::diagnose_tool(&tool, &config, &config_file, &diag_cancel);
            if !diag_cancel.load(Ordering::Relaxed) {
                let _ = sender.send(Message::Diagnose(tool_id, Box::new(report)));
            }
        });
    }

    fn recover_focused(&mut self) {
        if self.task.is_some() {
            return;
        }
        let Some(pending) = self
            .tool_transactions
            .iter()
            .find(|tx| tx.status == Outcome::Running)
            .cloned()
        else {
            return;
        };
        if self.app.args.demo {
            self.status = self
                .text(
                    "Khôi phục journal không khả dụng ở chế độ demo.",
                    "Journal recovery is unavailable in demo mode.",
                )
                .into();
            return;
        }
        self.status = format!(
            "{} {}…",
            self.text("Đang khôi phục", "Recovering"),
            pending.id
        );
        let store = self.app.store.clone();
        let config = self.app.config.clone();
        let tools = self.tools.clone();
        let sender = self.sender.clone();
        let cancel = self.cancel.clone();
        let id = pending.id;
        self.task = Some(thread::spawn(move || {
            let result = engine::recover(&store, &config, &tools, &id, &cancel);
            let _ = sender.send(Message::Recovered(result));
        }));
    }

    fn message(&mut self, message: Message) {
        match message {
            Message::ScanProgress(stage) => {
                self.scan_stage = stage.clone();
                self.status = stage;
            }
            Message::ScanPartial(batch) => {
                if self.tools.is_empty() && !batch.is_empty() {
                    self.tools = batch;
                    self.reset_cursor(None);
                }
            }
            Message::Log(log) => self.log_dir = Some(log.directory),
            Message::Progress(event) => self.progress(event),
            Message::Docker(message) => self.docker_message(message),
            Message::SelfUpdate(message) => self.self_message(message),
            Message::Diagnose(id, report) => {
                self.diagnosing = false;
                if let Some(Panel::Diagnose {
                    tool_id,
                    report: slot,
                    ..
                }) = &mut self.panel
                    && *tool_id == id
                {
                    *slot = Some(report);
                }
            }
            Message::Recovered(result) => {
                self.join();
                match result {
                    Ok(entries) => {
                        self.status = format!(
                            "{} {} {}",
                            self.text("Đã khôi phục", "Recovered"),
                            entries.len(),
                            self.text("tác vụ.", "transactions.")
                        );
                        self.refresh_tool_transactions();
                        self.scan(false);
                    }
                    Err(error) => self.status = redact(&format!("{error:#}")),
                }
            }
            Message::Scan(result) => {
                self.join();
                self.scanning = false;
                self.run_elapsed = self.run_started.map(|start| start.elapsed());
                match result {
                    Ok((result, log, php)) if !self.cancel.load(Ordering::Relaxed) => {
                        self.app.config.php = php;
                        let focus_id = self.focused().map(|tool| tool.id.clone());
                        let mut warnings = result.warnings;
                        for tool in &result.tools {
                            if tool.status == Status::CheckFailed {
                                warnings.push(format!("{} · {}", tool.name, tool.detail));
                            }
                        }
                        let count = result
                            .tools
                            .iter()
                            .filter(|tool| tool.status != Status::Missing)
                            .count();
                        let updatable = result
                            .tools
                            .iter()
                            .filter(|tool| tool.status == Status::Outdated)
                            .count();
                        self.status = if warnings.is_empty() {
                            format!(
                                "{} {count} · {updatable} {}",
                                self.text("Đã quét", "Scanned"),
                                self.text("có bản mới", "updatable")
                            )
                        } else {
                            format!(
                                "{} {count} · {updatable} {} · {} {}",
                                self.text("Đã quét", "Scanned"),
                                self.text("có bản mới", "updatable"),
                                warnings.len(),
                                self.text("cảnh báo", "warnings")
                            )
                        };
                        self.log_dir = Some(log.directory);
                        self.log("system", "scan", &self.status.clone());
                        for warning in warnings {
                            self.log("scan", "warning", &warning);
                        }
                        self.from_snapshot = false;
                        self.app.store.save_snapshot(&result.tools);
                        self.tools = result.tools;
                        match self.app.store.ignored_selection() {
                            Ok(ignored) => {
                                self.selected = self
                                    .tools
                                    .iter()
                                    .filter(|tool| {
                                        tool.eligible()
                                            && self.in_group(tool)
                                            && !ignored.contains(&tool.id)
                                    })
                                    .map(|tool| tool.id.clone())
                                    .collect();
                            }
                            Err(error) => self.status = redact(&format!("{error:#}")),
                        }
                        self.reset_cursor(focus_id.as_deref());
                    }
                    Ok(_) => self.status = self.text("Đã dừng quét.", "Scan stopped.").into(),
                    Err(error) => self.status = redact(&format!("{error:#}")),
                }
            }
            Message::Done(result) => {
                self.join();
                self.paused.store(false, Ordering::Relaxed);
                self.run_elapsed = self.run_started.map(|start| start.elapsed());
                match result {
                    Ok(session) => {
                        let refresh_php = !session.demo
                            && !session.dry_run
                            && session.tools.iter().any(|entry| {
                                entry.manager == "php-portable" && entry.status == Outcome::Updated
                            });
                        self.status = format!(
                            "{} · {} {}",
                            outcome_text(session.status, self.appearance().language),
                            session.tools.len(),
                            self.text("tác vụ", "jobs")
                        );
                        for entry in session.tools {
                            if let Some(job) =
                                self.jobs.iter_mut().find(|job| job.id == entry.tool_id)
                            {
                                job.outcome = Some(entry.status);
                                job.elapsed = job
                                    .elapsed
                                    .or_else(|| job.started.map(|time| time.elapsed()));
                            }
                            if let Some(tool) =
                                self.tools.iter_mut().find(|tool| tool.id == entry.tool_id)
                            {
                                if let Some(after) = entry.after {
                                    tool.current = after;
                                }
                                match entry.status {
                                    Outcome::Updated | Outcome::Unchanged => {
                                        tool.target = None;
                                        tool.status = Status::Current;
                                        self.selected.remove(&tool.id);
                                    }
                                    Outcome::Failed => {
                                        tool.status = Status::UpdateFailed;
                                        tool.detail = entry.error.unwrap_or_default();
                                        self.selected.remove(&tool.id);
                                    }
                                    _ => {}
                                }
                            }
                        }
                        self.move_cursor(0);
                        if refresh_php {
                            self.scan(true);
                        }
                    }
                    Err(error) => self.status = redact(&format!("{error:#}")),
                }
            }
        }
    }

    fn progress(&mut self, event: Progress) {
        let limit = self.worker_limit();
        let available = (0..limit).find(|slot| {
            !self
                .jobs
                .iter()
                .any(|job| job.active() && job.worker == Some(*slot))
        });
        if let Some(job) = self.jobs.iter_mut().find(|job| job.id == event.id) {
            match event.step.as_str() {
                "start" => {
                    job.worker = available;
                    job.started = Some(Instant::now());
                    job.stage = "check".into();
                    job.percent = None;
                }
                "done" => {
                    job.outcome = event.outcome;
                    job.percent = None;
                    job.elapsed = job.started.map(|time| time.elapsed());
                }
                "stdout" | "stderr" => {
                    if let Some(sub) = infer_substage(&event.message)
                        && sub != job.stage
                    {
                        job.stage = sub.into();
                        if sub != "download" {
                            job.percent = None;
                        }
                    }
                }
                step if step != job.stage => {
                    job.percent = None;
                    job.stage = step.into();
                }
                _ => {}
            }
            job.output.clone_from(&event.message);
            if job.outcome.is_none()
                && let Some(percent) = parse_percent(&event.message)
            {
                if percent >= 100 {
                    // Download/substep reached 100%, but the job is still active
                    // (installer/extract/verify still running): transition cleanly
                    // instead of appearing frozen at 100%.
                    job.percent = None;
                    if matches!(
                        job.stage.as_str(),
                        "download" | "update" | "start" | "check"
                    ) {
                        job.stage = "install".into();
                    }
                } else {
                    job.percent = Some(percent);
                }
            }
        }
        let step = match event.outcome {
            Some(Outcome::Failed) => "error",
            _ => &event.step,
        };
        self.log(&event.id, step, &event.message);
    }

    fn worker_limit(&self) -> usize {
        self.live_workers.load(Ordering::Relaxed).clamp(1, 16)
    }

    fn adjust_workers(&mut self, delta: isize) {
        let current = self.worker_limit();
        let next = current.saturating_add_signed(delta).clamp(1, 16);
        if next != current {
            self.live_workers.store(next, Ordering::Relaxed);
            self.app.config.workers = next;
            self.status = format!("{}: {next}", self.text("Worker song song", "Workers"));
        }
    }

    fn join(&mut self) {
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }

    fn log(&mut self, id: &str, step: &str, message: &str) {
        if self.logs.len() == 1_000 {
            self.logs.pop_front();
        }
        if self.log_offset > 0 {
            self.log_offset = (self.log_offset + 1).min(self.logs.len());
        }
        self.logs.push_back(Activity {
            at: chrono::Local::now().format("%H:%M:%S").to_string(),
            id: id.into(),
            step: step.into(),
            text: redact(message),
        });
    }

    fn in_group(&self, tool: &Tool) -> bool {
        self.app
            .config
            .in_group(&tool.id, self.active_group.as_deref())
    }

    fn cycle_theme(&mut self) {
        let next = self.appearance().theme.step(1);
        self.app.config.ui.theme = next;
        if let Some(draft) = &mut self.settings {
            draft.current.ui.theme = next;
        }
        if !self.app.args.demo {
            let _ = (|| -> Result<()> {
                let lock = format!("config:{}", crate::php::path_key(&self.app.config_file));
                let _guard = self.app.store.lock(&lock)?;
                let mut stored =
                    Config::load(&self.app.config_file, self.app.args.config.is_some())?;
                stored.ui.theme = next;
                write_json(&self.app.config_file, &stored)
            })();
        }
        let name = next.label(self.appearance().language);
        self.status = format!("{}: {name}", self.text("Giao diện", "Theme"));
    }

    fn cycle_group(&mut self) {
        let groups: Vec<String> = self.app.config.groups.keys().cloned().collect();
        if groups.is_empty() {
            self.active_group = None;
            return;
        }
        self.active_group = match &self.active_group {
            None => Some(groups[0].clone()),
            Some(current) => groups
                .iter()
                .position(|name| name == current)
                .and_then(|idx| groups.get(idx + 1).cloned()),
        };
        self.reset_cursor(None);
        self.persist_prefs();
        let label = self
            .active_group
            .as_deref()
            .unwrap_or_else(|| self.text("Tất cả nhóm", "All groups"));
        self.status = format!("{}: {label}", self.text("Nhóm", "Group"));
    }

    fn filter_matches(&self, tool: &Tool) -> bool {
        match self.filter {
            Filter::All => true,
            Filter::Updates => tool.eligible() || tool.status == Status::Held,
            Filter::Running => self
                .jobs
                .iter()
                .any(|job| job.id == tool.id && job.outcome.is_none()),
            Filter::Issues => matches!(
                tool.status,
                Status::CheckFailed | Status::UpdateFailed | Status::Held | Status::Unavailable
            ),
            Filter::Selected => self.selected.contains(&tool.id),
        }
    }

    fn visible(&self) -> Vec<usize> {
        let query = self.query.to_lowercase();
        let mut indices: Vec<usize> = self
            .tools
            .iter()
            .enumerate()
            .filter(|(_, tool)| {
                self.in_group(tool)
                    && self.filter_matches(tool)
                    && (query.is_empty()
                        || [&tool.id, &tool.name, &tool.manager, &tool.group]
                            .iter()
                            .any(|value| value.to_lowercase().contains(&query)))
            })
            .map(|(index, _)| index)
            .collect();
        match self.sort {
            SortOrder::Default => {}
            SortOrder::Status => indices.sort_by(|&a, &b| {
                status_rank(self.tools[a].status)
                    .cmp(&status_rank(self.tools[b].status))
                    .then_with(|| {
                        self.tools[a]
                            .name
                            .to_lowercase()
                            .cmp(&self.tools[b].name.to_lowercase())
                    })
            }),
            SortOrder::Name => indices.sort_by(|&a, &b| {
                self.tools[a]
                    .name
                    .to_lowercase()
                    .cmp(&self.tools[b].name.to_lowercase())
            }),
            SortOrder::Source => indices.sort_by(|&a, &b| {
                self.tools[a]
                    .manager
                    .to_lowercase()
                    .cmp(&self.tools[b].manager.to_lowercase())
                    .then_with(|| {
                        self.tools[a]
                            .name
                            .to_lowercase()
                            .cmp(&self.tools[b].name.to_lowercase())
                    })
            }),
            SortOrder::Priority => indices.sort_by(|&a, &b| {
                self.tools[b]
                    .priority
                    .cmp(&self.tools[a].priority)
                    .then_with(|| {
                        status_rank(self.tools[a].status).cmp(&status_rank(self.tools[b].status))
                    })
                    .then_with(|| {
                        self.tools[a]
                            .name
                            .to_lowercase()
                            .cmp(&self.tools[b].name.to_lowercase())
                    })
            }),
        }
        indices
    }

    fn focused_from<'a>(&'a self, visible: &[usize]) -> Option<&'a Tool> {
        self.cursor
            .selected()
            .and_then(|index| visible.get(index).copied())
            .and_then(|index| self.tools.get(index))
    }

    fn focused(&self) -> Option<&Tool> {
        let visible = self.visible();
        self.cursor
            .selected()
            .and_then(|index| visible.get(index).copied())
            .and_then(|index| self.tools.get(index))
    }

    fn reset_cursor(&mut self, id: Option<&str>) {
        let visible = self.visible();
        let index = id.and_then(|id| visible.iter().position(|&index| self.tools[index].id == id));
        self.cursor = TableState::default()
            .with_selected(index.or_else(|| (!visible.is_empty()).then_some(0)));
    }

    fn move_cursor(&mut self, delta: isize) {
        self.cursor
            .select(self.visible().len().checked_sub(1).map(|last| {
                self.cursor
                    .selected()
                    .unwrap_or(0)
                    .saturating_add_signed(delta)
                    .min(last)
            }));
    }

    fn select(&mut self, ids: Vec<String>, selected: bool) {
        if self.task.is_some() || ids.is_empty() {
            return;
        }
        match self.app.store.save_selection(&ids, selected) {
            Ok(()) if selected => self.selected.extend(ids),
            Ok(()) => {
                for id in ids {
                    self.selected.remove(&id);
                }
            }
            Err(error) => self.status = redact(&format!("{error:#}")),
        }
    }

    fn toggle_selected(&mut self) {
        if let Some(id) = self
            .focused()
            .filter(|tool| tool.eligible())
            .map(|tool| tool.id.clone())
        {
            let selected = !self.selected.contains(&id);
            self.select(vec![id], selected);
        }
    }

    fn refresh_tool_transactions(&mut self) {
        self.tool_transactions.clear();
        if let Some(tool) = self.focused() {
            let id = tool.id.clone();
            if let Ok(all) = self.app.store.transactions() {
                self.tool_transactions = all
                    .into_iter()
                    .filter(|tx| tx.tool_id == id)
                    .take(20)
                    .collect();
            }
        }
    }

    fn show(&mut self, panel: Panel) {
        self.settings = matches!(panel, Panel::Settings).then(|| Draft::new(&self.app.config));
        self.settings_exit = None;
        let is_info = matches!(panel, Panel::Info);
        self.panel = Some(panel);
        self.tab = 0;
        self.scroll = 0;
        if is_info {
            self.refresh_tool_transactions();
        }
    }

    fn section(&self) -> Section {
        match &self.panel {
            Some(Panel::Jobs) => Section::Jobs,
            Some(Panel::History { .. }) => Section::History,
            Some(Panel::Settings) => Section::Settings,
            Some(Panel::About) => Section::About,
            Some(Panel::Docker) => Section::Docker,
            _ => Section::Tools,
        }
    }

    fn open_section(&mut self, section: Section) {
        if section != Section::Settings && !self.can_leave_settings(SettingsExit::Section(section))
        {
            return;
        }
        self.searching = false;
        match section {
            Section::Tools => {
                self.panel = None;
                self.settings = None;
                self.focus = Focus::Tools;
            }
            Section::Jobs => self.show(Panel::Jobs),
            Section::History => match self.app.store.history() {
                Ok(sessions) => self.show(Panel::History {
                    sessions,
                    selected_session: None,
                    cursor: 0,
                }),
                Err(error) => self.status = redact(&format!("{error:#}")),
            },
            Section::Settings if !matches!(self.panel, Some(Panel::Settings)) => {
                self.show(Panel::Settings)
            }
            Section::Settings => {}
            Section::Docker if !matches!(self.panel, Some(Panel::Docker)) => self.open_docker(),
            Section::Docker => {}
            Section::About => self.show(Panel::About),
        }
    }

    fn can_leave_settings(&mut self, destination: SettingsExit) -> bool {
        if let Some(draft) = &mut self.settings
            && draft.dirty()
        {
            draft.feedback = None;
            self.settings_exit = Some(destination);
            return false;
        }
        true
    }

    fn close_panel(&mut self) {
        self.panel = None;
        self.diagnose_cancel.store(true, Ordering::Relaxed);
        self.diagnosing = false;
        self.settings = None;
        self.settings_exit = None;
    }

    fn quit(&mut self) {
        if self.can_leave_settings(SettingsExit::Quit) {
            self.exiting = true;
            self.stop();
            self.docker_stop();
            self.self_stop();
        }
    }

    fn edit_settings(&mut self, edit: Edit) {
        let Some(draft) = &mut self.settings else {
            return;
        };
        let language = draft.current.ui.language;
        match edit {
            Edit::Stay => self.settings_exit = None,
            Edit::Discard if self.settings_exit.is_some() => draft.reset(),
            Edit::Save => {
                let needs_rescan = draft.affects_scan();
                draft.feedback = match draft.save(&mut self.app) {
                    Ok(true) => {
                        self.live_workers
                            .store(self.app.config.workers.clamp(1, 16), Ordering::Relaxed);
                        if needs_rescan {
                            Some(
                                language
                                    .text(
                                        "Đã lưu cài đặt. Nhấn R để quét lại theo nguồn/policy mới.",
                                        "Settings saved. Press R to rescan with new sources/policy.",
                                    )
                                    .into(),
                            )
                        } else {
                            Some(language.text("Đã lưu cài đặt.", "Settings saved.").into())
                        }
                    }
                    Ok(false) => Some(
                        language
                            .text("Cài đặt đã được lưu.", "Settings are already saved.")
                            .into(),
                    ),
                    Err(error) => Some(redact(&format!("{error:#}"))),
                };
            }
            _ if self.settings_exit.is_some() => return,
            Edit::Select(index) => draft.select(index),
            Edit::Move(by) => draft.move_by(by),
            Edit::Change(index, by) => {
                draft.select(index);
                draft.change(by);
            }
            Edit::Adjust(by) => draft.change(by),
            Edit::Reset => draft.reset(),
            Edit::Discard => return,
        }
        if matches!(edit, Edit::Save | Edit::Discard)
            && !draft.dirty()
            && let Some(destination) = self.settings_exit.take()
        {
            match destination {
                SettingsExit::Back => self.close_panel(),
                SettingsExit::Section(section) => self.open_section(section),
                SettingsExit::Quit => self.quit(),
            }
        }
    }

    fn action(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Update => self.start(engine::plan(self.focused().cloned())?),
            Action::All => {
                let items = engine::plan(
                    self.tools
                        .iter()
                        .filter(|tool| self.in_group(tool))
                        .cloned(),
                )?;
                if items.iter().any(|item| item.change == "major") {
                    self.show_review(
                        self.text("Xác nhận nâng cấp MAJOR", "Confirm MAJOR updates"),
                        vec![
                            self.text(
                                "! Kế hoạch chứa bản nâng MAJOR có thể thay đổi tương thích. Kiểm tra và bấm Enter để chạy.",
                                "! Plan includes MAJOR version upgrades. Review items and press Enter to execute.",
                            )
                            .into(),
                        ],
                        items,
                    );
                } else {
                    self.start(items);
                }
            }
            Action::Selected => self.start(engine::plan(
                self.tools
                    .iter()
                    .filter(|tool| self.selected.contains(&tool.id) && self.in_group(tool))
                    .cloned(),
            )?),
            Action::Info => self.show(Panel::Info),
            Action::Jobs => self.show(Panel::Jobs),
            Action::Refresh => self.scan(true),
            Action::Exit => self.quit(),
        }
        Ok(())
    }

    fn key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> Result<()> {
        if code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL) {
            self.stop();
            self.docker_stop();
            self.self_stop();
            return Ok(());
        }
        if self.docker.confirm.is_some() {
            self.docker_confirm_key(code);
            return Ok(());
        }
        if self.update.confirm {
            self.self_confirm_key(code);
            return Ok(());
        }
        if self.settings_exit.is_some() {
            match code {
                KeyCode::Char('s' | 'S') => self.edit_settings(Edit::Save),
                KeyCode::Char('d' | 'D') => self.edit_settings(Edit::Discard),
                KeyCode::Esc => self.edit_settings(Edit::Stay),
                _ => {}
            }
            return Ok(());
        }
        if code == KeyCode::Char('t')
            && modifiers.contains(KeyModifiers::CONTROL)
            && !self.searching
            && !matches!(self.panel, Some(Panel::SaveGroup { .. }))
        {
            self.cycle_theme();
            return Ok(());
        }
        if self.searching {
            match code {
                KeyCode::Esc | KeyCode::Enter => self.searching = false,
                KeyCode::Left => self.query_cursor = self.query_cursor.saturating_sub(1),
                KeyCode::Right => {
                    let len = self.query.chars().count();
                    self.query_cursor = (self.query_cursor + 1).min(len);
                }
                KeyCode::Home => self.query_cursor = 0,
                KeyCode::End => self.query_cursor = self.query.chars().count(),
                KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.query.clear();
                    self.query_cursor = 0;
                    self.reset_cursor(None);
                }
                KeyCode::Char('w') if modifiers.contains(KeyModifiers::CONTROL) => {
                    let byte_end = char_to_byte_idx(&self.query, self.query_cursor);
                    let trimmed = self.query[..byte_end].trim_end();
                    let new_end = trimmed.rfind(char::is_whitespace).map_or(0, |pos| pos + 1);
                    self.query.replace_range(new_end..byte_end, "");
                    self.query_cursor = self.query[..new_end].chars().count();
                    self.reset_cursor(None);
                }
                KeyCode::Backspace => {
                    if self.query_cursor > 0 {
                        let start = char_to_byte_idx(&self.query, self.query_cursor - 1);
                        let end = char_to_byte_idx(&self.query, self.query_cursor);
                        self.query.replace_range(start..end, "");
                        self.query_cursor -= 1;
                        self.reset_cursor(None);
                    }
                }
                KeyCode::Delete => {
                    let len = self.query.chars().count();
                    if self.query_cursor < len {
                        let start = char_to_byte_idx(&self.query, self.query_cursor);
                        let end = char_to_byte_idx(&self.query, self.query_cursor + 1);
                        self.query.replace_range(start..end, "");
                        self.reset_cursor(None);
                    }
                }
                KeyCode::Char(ch) if !modifiers.contains(KeyModifiers::CONTROL) => {
                    let mut buf = [0_u8; 4];
                    self.insert_query(ch.encode_utf8(&mut buf));
                }
                _ => {}
            }
            return Ok(());
        }
        if let Some(Panel::SaveGroup { name }) = &mut self.panel {
            match code {
                KeyCode::Esc => {
                    self.panel = None;
                }
                KeyCode::Enter => {
                    let trimmed = name.trim().to_owned();
                    self.panel = None;
                    if !trimmed.is_empty() {
                        self.save_selection_group(trimmed);
                    }
                }
                KeyCode::Backspace => {
                    name.pop();
                }
                KeyCode::Char(ch)
                    if !modifiers.contains(KeyModifiers::CONTROL) && name.len() < 40 =>
                {
                    name.push(ch);
                }
                _ => {}
            }
            return Ok(());
        }
        if matches!(self.panel, Some(Panel::Docker)) && self.docker.searching {
            self.docker_key(code, modifiers);
            return Ok(());
        }
        if matches!(code, KeyCode::Char('q' | 'Q')) {
            return self.action(Action::Exit);
        }
        if let KeyCode::F(key @ 1..) = code
            && let Some(&section) = Section::ALL.get(usize::from(key - 1))
        {
            self.open_section(section);
            return Ok(());
        }
        if code == KeyCode::Esc {
            if matches!(self.panel, Some(Panel::Docker))
                && (!self.docker.query.is_empty()
                    || self.docker.filter != docker_tab::DockerFilter::All)
            {
                self.docker.query.clear();
                self.docker.filter = docker_tab::DockerFilter::All;
                self.docker.cursor = 0;
                self.docker.offset = 0;
                self.docker.detail_scroll = 0;
                return Ok(());
            }
            if let Some(Panel::History {
                selected_session,
                cursor,
                ..
            }) = &mut self.panel
                && selected_session.is_some()
            {
                *selected_session = None;
                self.scroll = *cursor;
                return Ok(());
            }
            if self.panel.is_some() {
                if self.can_leave_settings(SettingsExit::Back) {
                    self.close_panel();
                }
                return Ok(());
            }
            if self.task.is_some() {
                self.stop();
            } else if !self.query.is_empty() {
                self.query.clear();
                self.query_cursor = 0;
                self.reset_cursor(None);
            } else {
                self.focus = Focus::Tools;
            }
            return Ok(());
        }
        if matches!(self.panel, Some(Panel::Settings)) {
            let edit = match code {
                KeyCode::Up | KeyCode::BackTab => Some(Edit::Move(-1)),
                KeyCode::Down | KeyCode::Tab => Some(Edit::Move(1)),
                KeyCode::Left => Some(Edit::Adjust(-1)),
                KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ') => Some(Edit::Adjust(1)),
                KeyCode::Char('s' | 'S') => Some(Edit::Save),
                KeyCode::Char('r' | 'R') => Some(Edit::Reset),
                _ => None,
            };
            if let Some(edit) = edit {
                self.edit_settings(edit);
            }
            return Ok(());
        }
        if matches!(self.panel, Some(Panel::Docker)) {
            self.docker_key(code, modifiers);
            return Ok(());
        }
        if matches!(self.panel, Some(Panel::About)) && self.self_key(code) {
            return Ok(());
        }
        if self.panel.is_some() {
            self.panel_key(code);
            return Ok(());
        }
        if matches!(code, KeyCode::Char('s' | 'S')) {
            self.open_section(Section::Settings);
            return Ok(());
        }
        if matches!(code, KeyCode::Char('c' | 'C')) {
            self.open_section(Section::Docker);
            return Ok(());
        }
        match code {
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Focus::Tools => Focus::Logs,
                    Focus::Logs => Focus::Actions,
                    Focus::Actions => Focus::Tools,
                }
            }
            KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::Tools => Focus::Actions,
                    Focus::Logs => Focus::Tools,
                    Focus::Actions => Focus::Logs,
                }
            }
            KeyCode::Left if self.focus == Focus::Actions => {
                self.action_index = (self.action_index + Action::ALL.len() - 1) % Action::ALL.len()
            }
            KeyCode::Right if self.focus == Focus::Actions => {
                self.action_index = (self.action_index + 1) % Action::ALL.len()
            }
            KeyCode::Enter if self.focus == Focus::Actions => {
                self.action(Action::ALL[self.action_index])?
            }
            KeyCode::Enter if self.focus == Focus::Logs => self.show(Panel::Logs),
            KeyCode::Up if self.focus == Focus::Logs => self.scroll_logs(1),
            KeyCode::Down if self.focus == Focus::Logs => self.scroll_logs(-1),
            KeyCode::PageUp if self.focus == Focus::Logs => self.scroll_logs(10),
            KeyCode::PageDown if self.focus == Focus::Logs => self.scroll_logs(-10),
            KeyCode::End if self.focus == Focus::Logs => self.log_offset = 0,
            KeyCode::Up | KeyCode::Char('k') => self.move_cursor(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_cursor(1),
            KeyCode::PageUp => self.move_cursor(-(self.hits.rows.max(1) as isize)),
            KeyCode::PageDown => self.move_cursor(self.hits.rows.max(1) as isize),
            KeyCode::Home => self.move_cursor(isize::MIN),
            KeyCode::End => self.move_cursor(isize::MAX),
            KeyCode::Char('/') => {
                self.searching = true;
                self.query_cursor = self.query.chars().count();
                self.focus = Focus::Tools;
            }
            KeyCode::Char('v' | 'V') => {
                self.filter = self.filter.next();
                self.reset_cursor(None);
                self.persist_prefs();
            }
            KeyCode::Char('o' | 'O') => {
                let focus_id = self.focused().map(|tool| tool.id.clone());
                self.sort = self.sort.next();
                self.reset_cursor(focus_id.as_deref());
                self.persist_prefs();
                self.status = format!(
                    "{}: {}",
                    self.text("Sắp xếp", "Sort"),
                    self.sort.label(self.appearance().language)
                );
            }
            KeyCode::Char('g') => self.cycle_group(),
            KeyCode::Char('G') if self.task.is_none() => {
                if self.selected.is_empty() {
                    self.status = self
                        .text(
                            "Chọn ít nhất 1 công cụ (Space) trước khi lưu nhóm.",
                            "Select at least one tool (Space) before saving a group.",
                        )
                        .into();
                } else {
                    self.show(Panel::SaveGroup {
                        name: String::new(),
                    });
                }
            }
            KeyCode::Char('+' | '=') => self.adjust_workers(1),
            KeyCode::Char('-') => self.adjust_workers(-1),
            KeyCode::Char('f' | 'F') => {
                self.filter_logs = !self.filter_logs;
                self.log_offset = 0;
            }
            KeyCode::Char(' ') if self.focus == Focus::Tools => self.toggle_selected(),
            KeyCode::Char('a') if modifiers.contains(KeyModifiers::CONTROL) => {
                let ids: Vec<_> = self
                    .visible()
                    .into_iter()
                    .map(|index| &self.tools[index])
                    .filter(|tool| tool.eligible())
                    .map(|tool| tool.id.clone())
                    .collect();
                let selected = ids.iter().any(|id| !self.selected.contains(id));
                self.select(ids, selected);
            }
            KeyCode::Char('u' | 'U') => self.action(Action::Update)?,
            KeyCode::Char('n' | 'N') => self.action(Action::Selected)?,
            KeyCode::Char('a' | 'A') => self.action(Action::All)?,
            KeyCode::Char('p' | 'P') if self.task.is_none() => self.preview_plan(),
            KeyCode::Char('b' | 'B') if self.task.is_none() => self.resume(),
            KeyCode::Char('t' | 'T') if self.task.is_none() => self.retry_failed(),
            KeyCode::Char('y' | 'Y') => self.start_diagnose(),
            KeyCode::Char('i' | 'I') | KeyCode::Enter => self.show(Panel::Info),
            KeyCode::Char('w' | 'W') => self.show(Panel::Jobs),
            KeyCode::Char('d' | 'D') => self.show(Panel::Logs),
            KeyCode::Char('h' | 'H') => self.open_section(Section::History),
            KeyCode::Char('r') => self.scan(false),
            KeyCode::Char('R') => self.action(Action::Refresh)?,
            KeyCode::Char('z' | 'Z') if self.task.is_none() => {
                self.all_supported = !self.all_supported;
                self.persist_prefs();
                self.scan(false);
            }
            KeyCode::Char('x' | 'X') if self.task.is_none() => self.rollback(),
            KeyCode::Char('e' | 'E') if self.task.is_none() => self.repair(),
            KeyCode::Char('?') => self.show(Panel::Help),
            _ => {}
        }
        Ok(())
    }

    fn info_tabs(&self) -> usize {
        if self.focused().is_some_and(|tool| tool.php.is_some()) {
            5
        } else {
            4
        }
    }

    fn panel_key(&mut self, code: KeyCode) {
        let limit = self.hits.panel_scroll_max;
        self.scroll = self.scroll.min(limit);
        if matches!(self.panel, Some(Panel::Logs)) {
            match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.scroll = self.scroll.saturating_add(1).min(limit)
                }
                KeyCode::Down | KeyCode::Char('j') => self.scroll = self.scroll.saturating_sub(1),
                KeyCode::PageUp => self.scroll = self.scroll.saturating_add(8).min(limit),
                KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(8),
                KeyCode::Home => self.scroll = limit,
                KeyCode::End => self.scroll = 0,
                KeyCode::Char('f' | 'F') => {
                    self.filter_logs = !self.filter_logs;
                    self.scroll = 0;
                }
                _ => {}
            }
            return;
        }
        if matches!(self.panel, Some(Panel::Diagnose { .. })) {
            match code {
                KeyCode::Up | KeyCode::Char('k') => self.scroll = self.scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    self.scroll = self.scroll.saturating_add(1).min(limit)
                }
                KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(8),
                KeyCode::PageDown => self.scroll = self.scroll.saturating_add(8).min(limit),
                KeyCode::Home => self.scroll = 0,
                KeyCode::End => self.scroll = limit,
                KeyCode::Char('r' | 'R') if !self.diagnosing => self.start_diagnose(),
                _ => {}
            }
            return;
        }
        if let Some(Panel::History {
            sessions,
            selected_session,
            cursor,
        }) = &mut self.panel
        {
            match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    if selected_session.is_some() {
                        self.scroll = self.scroll.saturating_sub(1);
                    } else {
                        *cursor = cursor.saturating_sub(1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if selected_session.is_some() {
                        self.scroll = self.scroll.saturating_add(1).min(limit);
                    } else if !sessions.is_empty() {
                        *cursor = (*cursor + 1).min(sessions.len() - 1);
                    }
                }
                KeyCode::PageUp => {
                    if selected_session.is_some() {
                        self.scroll = self.scroll.saturating_sub(8);
                    } else {
                        *cursor = cursor.saturating_sub(8);
                    }
                }
                KeyCode::PageDown => {
                    if selected_session.is_some() {
                        self.scroll = self.scroll.saturating_add(8).min(limit);
                    } else if !sessions.is_empty() {
                        *cursor = (*cursor + 8).min(sessions.len() - 1);
                    }
                }
                KeyCode::Enter if selected_session.is_none() && !sessions.is_empty() => {
                    *selected_session = Some((*cursor).min(sessions.len() - 1));
                    self.scroll = 0;
                }
                KeyCode::Char('r' | 'R') => {
                    self.open_section(Section::History);
                }
                _ => {}
            }
            return;
        }
        if let Some(Panel::Review {
            items,
            enabled,
            cursor,
            ..
        }) = &mut self.panel
        {
            match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    if !items.is_empty() {
                        *cursor = cursor.saturating_sub(1);
                    } else {
                        self.scroll = self.scroll.saturating_sub(1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if !items.is_empty() {
                        *cursor = (*cursor + 1).min(items.len() - 1);
                    } else {
                        self.scroll = self.scroll.saturating_add(1).min(limit);
                    }
                }
                KeyCode::Char(' ') if *cursor < enabled.len() => {
                    enabled[*cursor] = !enabled[*cursor];
                }
                KeyCode::Char('a' | 'A') if !enabled.is_empty() => {
                    let next = !enabled.iter().all(|v| *v);
                    for flag in enabled.iter_mut() {
                        *flag = next;
                    }
                }
                KeyCode::Enter | KeyCode::Char('u' | 'U') if !items.is_empty() => {
                    if let Some(Panel::Review { items, enabled, .. }) = self.panel.take() {
                        let chosen: Vec<_> = items
                            .into_iter()
                            .zip(enabled)
                            .filter_map(|(item, keep)| keep.then_some(item))
                            .collect();
                        self.start(chosen);
                    }
                }
                _ => {}
            }
            return;
        }
        let tabs = match &self.panel {
            Some(Panel::Info) => self.info_tabs(),
            Some(Panel::Jobs) => 2,
            _ => 1,
        };
        match code {
            KeyCode::Char(ch @ '1'..='5') if tabs > 1 => {
                let target = ch as usize - '1' as usize;
                if target < tabs {
                    self.tab = target;
                    self.scroll = 0;
                }
            }
            KeyCode::Tab | KeyCode::Right if tabs > 1 => {
                self.tab = (self.tab + 1) % tabs;
                self.scroll = 0;
            }
            KeyCode::BackTab | KeyCode::Left if tabs > 1 => {
                self.tab = (self.tab + tabs - 1) % tabs;
                self.scroll = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll = self.scroll.saturating_add(1).min(limit)
            }
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(8),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(8).min(limit),
            KeyCode::Home => self.scroll = 0,
            KeyCode::End => self.scroll = limit,
            KeyCode::Char('+' | '=') if matches!(self.panel, Some(Panel::Jobs)) => {
                self.adjust_workers(1)
            }
            KeyCode::Char('-') if matches!(self.panel, Some(Panel::Jobs)) => {
                self.adjust_workers(-1)
            }
            KeyCode::Char(' ')
                if matches!(self.panel, Some(Panel::Jobs))
                    && self.task.is_some()
                    && !self.scanning =>
            {
                self.paused.fetch_xor(true, Ordering::Relaxed);
            }
            KeyCode::Enter if matches!(self.panel, Some(Panel::Jobs)) && self.tab == 0 => {
                let slot = self.scroll.min(self.worker_limit().saturating_sub(1));
                if let Some(id) = self
                    .jobs
                    .iter()
                    .find(|job| job.active() && job.worker == Some(slot))
                    .map(|job| job.id.clone())
                {
                    self.reset_cursor(Some(&id));
                    self.filter_logs = true;
                    self.show(Panel::Logs);
                }
            }
            KeyCode::Char('c' | 'C') if matches!(self.panel, Some(Panel::Jobs)) => self.stop(),
            KeyCode::Char('d' | 'D') if matches!(self.panel, Some(Panel::Info)) => {
                self.filter_logs = true;
                self.show(Panel::Logs);
            }
            KeyCode::Char('y' | 'Y') if matches!(self.panel, Some(Panel::Info)) => {
                self.start_diagnose();
            }
            KeyCode::Char('r' | 'R')
                if matches!(self.panel, Some(Panel::Info)) && self.task.is_none() =>
            {
                self.recover_focused();
            }
            KeyCode::Char('m' | 'M')
                if matches!(self.panel, Some(Panel::Info)) && self.task.is_none() =>
            {
                self.mutate_focused_policy(PolicyAction::ToggleSameMajor);
            }
            KeyCode::Char('l' | 'L')
                if matches!(self.panel, Some(Panel::Info)) && self.task.is_none() =>
            {
                self.mutate_focused_policy(PolicyAction::CycleLevel);
            }
            KeyCode::Char('n' | 'N')
                if matches!(self.panel, Some(Panel::Info)) && self.task.is_none() =>
            {
                self.mutate_focused_policy(PolicyAction::ToggleIgnoreLatest);
            }
            KeyCode::Char('p' | 'P' | '+' | '=')
                if matches!(self.panel, Some(Panel::Info)) && self.task.is_none() =>
            {
                self.mutate_focused_policy(PolicyAction::BumpPriority(1));
            }
            KeyCode::Char('-')
                if matches!(self.panel, Some(Panel::Info)) && self.task.is_none() =>
            {
                self.mutate_focused_policy(PolicyAction::BumpPriority(-1));
            }
            _ => {}
        }
    }

    fn mouse(&mut self, mouse: MouseEvent) -> Result<()> {
        let position = Position::new(mouse.column, mouse.row);
        if self.docker.confirm.is_some() || self.update.confirm {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                && let Some((_, accept)) = self
                    .hits
                    .confirm
                    .iter()
                    .find(|(rect, _)| rect.contains(position))
            {
                let code = if *accept {
                    KeyCode::Enter
                } else {
                    KeyCode::Esc
                };
                if self.update.confirm {
                    self.self_confirm_key(code);
                } else {
                    self.docker_confirm_key(code);
                }
            }
            return Ok(());
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            if let Some((_, edit)) = self
                .hits
                .settings
                .iter()
                .find(|(rect, _)| rect.contains(position))
            {
                self.edit_settings(*edit);
                return Ok(());
            }
            if self.settings_exit.is_some() {
                return Ok(());
            }
            if !self.hits.search.contains(position) {
                self.searching = false;
            }
            if let Some((_, section)) = self
                .hits
                .navigation
                .iter()
                .find(|(rect, _)| rect.contains(position))
            {
                self.open_section(*section);
                return Ok(());
            }
            if let Some((_, filter)) = self
                .hits
                .filters
                .iter()
                .find(|(rect, _)| rect.contains(position))
            {
                self.filter = *filter;
                self.reset_cursor(None);
                self.persist_prefs();
                return Ok(());
            }
            if !self.hits.sort.is_empty() && self.hits.sort.contains(position) {
                let focus_id = self.focused().map(|tool| tool.id.clone());
                self.sort = self.sort.next();
                self.reset_cursor(focus_id.as_deref());
                self.persist_prefs();
                return Ok(());
            }
            if !self.hits.group.is_empty() && self.hits.group.contains(position) {
                self.cycle_group();
                return Ok(());
            }
            if !self.hits.catalog.is_empty()
                && self.hits.catalog.contains(position)
                && self.task.is_none()
            {
                self.all_supported = !self.all_supported;
                self.persist_prefs();
                self.scan(false);
                return Ok(());
            }
            if self.hits.search.contains(position) {
                self.searching = true;
                self.query_cursor = self.query.chars().count();
                self.focus = Focus::Tools;
                return Ok(());
            }
        }
        if self.settings_exit.is_some() {
            return Ok(());
        }
        if matches!(self.panel, Some(Panel::Docker)) {
            let rows = self.hits.docker_rows;
            let details_area = self.hits.docker_details;
            match mouse.kind {
                MouseEventKind::ScrollUp if details_area.contains(position) => {
                    self.docker.detail_scroll = self.docker.detail_scroll.saturating_sub(2);
                }
                MouseEventKind::ScrollDown if details_area.contains(position) => {
                    self.docker.detail_scroll =
                        (self.docker.detail_scroll + 2).min(self.docker.detail_scroll_max);
                }
                MouseEventKind::ScrollUp => self.docker_key(KeyCode::Up, KeyModifiers::NONE),
                MouseEventKind::ScrollDown => self.docker_key(KeyCode::Down, KeyModifiers::NONE),
                MouseEventKind::Down(MouseButton::Left) if rows.contains(position) => {
                    let visible = self.docker.visible();
                    let index = self.docker.offset + usize::from(mouse.row - rows.y);
                    if index < visible.len() {
                        self.docker.cursor = index;
                        self.docker.detail_scroll = 0;
                        if mouse.column < rows.x + 4 {
                            self.docker_key(KeyCode::Char(' '), KeyModifiers::NONE);
                            self.docker.cursor = index;
                        }
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        if matches!(self.panel, Some(Panel::Settings)) {
            match mouse.kind {
                MouseEventKind::ScrollUp => self.edit_settings(Edit::Move(-1)),
                MouseEventKind::ScrollDown => self.edit_settings(Edit::Move(1)),
                _ => {}
            }
            return Ok(());
        }
        if self.panel.is_some() {
            match mouse.kind {
                MouseEventKind::ScrollUp => self.panel_key(KeyCode::Up),
                MouseEventKind::ScrollDown => self.panel_key(KeyCode::Down),
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(tab) = self
                        .hits
                        .tabs
                        .iter()
                        .position(|rect| rect.contains(position))
                    {
                        self.tab = tab;
                        self.scroll = 0;
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((_, index)) = self
                    .hits
                    .actions
                    .iter()
                    .find(|(rect, _)| rect.contains(position))
                {
                    let index = *index;
                    self.focus = Focus::Actions;
                    self.action_index = index;
                    self.action(Action::ALL[index])?;
                } else if self.hits.table.contains(position) {
                    self.focus = Focus::Tools;
                    let index = self.cursor.offset() + usize::from(mouse.row - self.hits.table.y);
                    if index < self.visible().len() {
                        self.cursor.select(Some(index));
                        if mouse.column < self.hits.table.x + 5 {
                            self.toggle_selected();
                        }
                    }
                } else if self.hits.logs.contains(position) {
                    self.focus = Focus::Logs;
                }
            }
            MouseEventKind::ScrollUp if self.hits.logs.contains(position) => self.scroll_logs(2),
            MouseEventKind::ScrollDown if self.hits.logs.contains(position) => self.scroll_logs(-2),
            MouseEventKind::ScrollUp if self.hits.table.contains(position) => self.move_cursor(-2),
            MouseEventKind::ScrollDown if self.hits.table.contains(position) => self.move_cursor(2),
            _ => {}
        }
        Ok(())
    }

    fn scroll_logs(&mut self, delta: isize) {
        self.log_offset = self
            .log_offset
            .saturating_add_signed(delta)
            .min(self.logs.len().saturating_sub(1));
    }

    fn show_review(&mut self, title: &'static str, notes: Vec<String>, items: Vec<PlanItem>) {
        let enabled = vec![true; items.len()];
        self.show(Panel::Review {
            title,
            notes,
            items,
            enabled,
            cursor: 0,
        });
    }

    fn preview_plan(&mut self) {
        let targets: Vec<Tool> = if !self.selected.is_empty() {
            self.tools
                .iter()
                .filter(|tool| self.selected.contains(&tool.id) && self.in_group(tool))
                .cloned()
                .collect()
        } else {
            self.focused().cloned().into_iter().collect()
        };
        match engine::plan(targets) {
            Ok(items) => {
                let notes = if items.is_empty() {
                    vec![
                        self.text(
                            "Không có công cụ nào đủ điều kiện cập nhật trong phạm vi hiện tại.",
                            "No eligible tools in the current scope.",
                        )
                        .into(),
                    ]
                } else {
                    Vec::new()
                };
                self.show_review(
                    self.text("Xem trước kế hoạch", "Plan preview"),
                    notes,
                    items,
                );
            }
            Err(error) => self.status = redact(&format!("{error:#}")),
        }
    }

    fn resume(&mut self) {
        match engine::resume_plan(&self.app.store, &self.tools) {
            Ok(items) => {
                let notes = if items.is_empty() {
                    vec![
                        self.text(
                            "Không có tác vụ dở dang nào khớp nguồn và phiên bản từ phiên gần nhất.",
                            "No unfinished jobs from the latest run still match current versions.",
                        )
                        .into(),
                    ]
                } else {
                    vec![
                        self.text(
                            "Các mục dở dang/lỗi từ phiên gần nhất sẵn sàng tiếp tục.",
                            "Unfinished or failed jobs from the latest run are ready to resume.",
                        )
                        .into(),
                    ]
                };
                self.show_review(
                    self.text("Tiếp tục phiên trước", "Resume unfinished"),
                    notes,
                    items,
                );
            }
            Err(error) => self.status = redact(&format!("{error:#}")),
        }
    }

    fn retry_failed(&mut self) {
        let failed_ids: BTreeSet<&str> = self
            .jobs
            .iter()
            .filter(|job| matches!(job.outcome, Some(Outcome::Failed | Outcome::Cancelled)))
            .map(|job| job.id.as_str())
            .collect();
        let tools: Vec<Tool> = self
            .tools
            .iter()
            .filter(|tool| failed_ids.contains(tool.id.as_str()))
            .cloned()
            .collect();
        match engine::plan(tools) {
            Ok(items) => {
                let notes = if items.is_empty() {
                    vec![
                        self.text(
                            "Chưa có tác vụ lỗi/đã dừng đủ điều kiện thử lại trong phiên này.",
                            "No failed or cancelled jobs from this run are eligible to retry.",
                        )
                        .into(),
                    ]
                } else {
                    Vec::new()
                };
                self.show_review(
                    self.text("Thử lại tác vụ lỗi", "Retry failed jobs"),
                    notes,
                    items,
                );
            }
            Err(error) => self.status = redact(&format!("{error:#}")),
        }
    }

    fn rollback(&mut self) {
        if let Some(tool) = self.focused().cloned() {
            self.rollback_tool(tool);
        }
    }

    fn rollback_tool(&mut self, tool: Tool) {
        match self
            .app
            .store
            .transactions()
            .and_then(|journal| engine::rollback(tool, &journal))
        {
            Ok(item) => self.show_review("Rollback", Vec::new(), vec![item]),
            Err(error) => {
                self.show_review("Rollback", vec![redact(&format!("{error:#}"))], Vec::new())
            }
        }
    }

    fn repair(&mut self) {
        match self
            .app
            .store
            .transactions()
            .and_then(|journal| engine::repair(&self.tools, &journal, "all"))
        {
            Ok(repairs) => {
                let mut notes = Vec::new();
                let mut items = Vec::new();
                for repair in repairs {
                    notes.push(format!("{} · {}", repair.tool_id, repair.detail));
                    notes.push(repair.error);
                    items.extend(repair.plan);
                }
                if notes.is_empty() {
                    notes.push(
                        self.text(
                            "Chưa có lỗi cập nhật phù hợp trong nhật ký tác vụ.",
                            "No repairable failures were found in the job log.",
                        )
                        .into(),
                    );
                }
                self.show_review(self.text("Sửa cập nhật", "Repair updates"), notes, items);
            }
            Err(error) => self.status = redact(&format!("{error:#}")),
        }
    }

    fn stop(&mut self) {
        if self.task.is_some() {
            self.cancel.store(true, Ordering::Relaxed);
            self.paused.store(false, Ordering::Relaxed);
            self.status = self
                .text("Đang dừng tác vụ…", "Stopping the operation…")
                .into();
        }
    }

    fn save_selection_group(&mut self, name: String) {
        let ids: Vec<String> = self.selected.iter().cloned().collect();
        if ids.is_empty() {
            return;
        }
        self.app.config.groups.insert(name.clone(), ids.clone());
        if !self.app.args.demo {
            let result = (|| -> Result<()> {
                let lock = format!("config:{}", crate::php::path_key(&self.app.config_file));
                let _guard = self.app.store.lock(&lock)?;
                let mut stored =
                    Config::load(&self.app.config_file, self.app.args.config.is_some())?;
                stored.groups.insert(name.clone(), ids);
                stored.validate()?;
                write_json(&self.app.config_file, &stored)
            })();
            if let Err(error) = result {
                self.status = redact(&format!("{error:#}"));
                return;
            }
        }
        self.active_group = Some(name.clone());
        self.persist_prefs();
        self.reset_cursor(None);
        self.status = format!("{} '{name}'", self.text("Đã lưu nhóm", "Saved group"));
    }

    fn mutate_focused_policy(&mut self, action: PolicyAction) {
        let Some(tool) = self.focused().cloned() else {
            return;
        };
        let entry = self.app.config.policies.entry(tool.id.clone()).or_default();
        match action {
            PolicyAction::ToggleSameMajor => {
                let current = entry.same_major.unwrap_or(self.app.config.same_major);
                entry.same_major = Some(!current);
            }
            PolicyAction::CycleLevel => {
                entry.level = match entry.level {
                    None => Some(Level::Patch),
                    Some(Level::Patch) => Some(Level::Minor),
                    Some(Level::Minor) => Some(Level::Major),
                    Some(Level::Major) => None,
                };
            }
            PolicyAction::ToggleIgnoreLatest => {
                if tool.latest != crate::model::UNKNOWN {
                    if let Some(pos) = entry
                        .ignored_versions
                        .iter()
                        .position(|v| v == &tool.latest)
                    {
                        entry.ignored_versions.remove(pos);
                    } else {
                        entry.ignored_versions.push(tool.latest.clone());
                    }
                }
            }
            PolicyAction::BumpPriority(delta) => {
                entry.priority = entry.priority.saturating_add_signed(delta).min(9);
            }
        }
        let updated_policy = entry.clone();
        if let Some(target_tool) = self.tools.iter_mut().find(|t| t.id == tool.id) {
            target_tool.priority = updated_policy.priority;
        }
        if !self.app.args.demo {
            let result = (|| -> Result<()> {
                let lock = format!("config:{}", crate::php::path_key(&self.app.config_file));
                let _guard = self.app.store.lock(&lock)?;
                let mut stored =
                    Config::load(&self.app.config_file, self.app.args.config.is_some())?;
                stored.policies.insert(tool.id.clone(), updated_policy);
                stored.validate()?;
                write_json(&self.app.config_file, &stored)
            })();
            if let Err(error) = result {
                self.status = redact(&format!("{error:#}"));
                return;
            }
        }
        self.status = self
            .text(
                "Đã lưu policy công cụ. Nhấn R khi cần quét lại theo policy mới.",
                "Saved tool policy. Press R to rescan if constraints changed.",
            )
            .into();
    }
}

enum PolicyAction {
    ToggleSameMajor,
    CycleLevel,
    ToggleIgnoreLatest,
    BumpPriority(i8),
}

fn char_to_byte_idx(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(idx, _)| idx)
}

fn status_rank(status: Status) -> u8 {
    match status {
        Status::Outdated => 0,
        Status::UpdateFailed => 1,
        Status::CheckFailed => 2,
        Status::Ready => 3,
        Status::Held => 4,
        Status::Current => 5,
        Status::Managed => 6,
        Status::Unavailable => 7,
        Status::Missing => 8,
    }
}

fn outcome_text(outcome: Outcome, language: Language) -> &'static str {
    match outcome {
        Outcome::Queued => language.text("Chờ", "Queued"),
        Outcome::Running => language.text("Đang chạy", "Running"),
        Outcome::Updated => language.text("Đã cập nhật", "Updated"),
        Outcome::Unchanged => language.text("Đã kiểm tra", "Checked"),
        Outcome::Failed => language.text("Có lỗi", "Failed"),
        Outcome::Cancelled => language.text("Đã dừng", "Stopped"),
        Outcome::Recovered => language.text("Đã xác minh", "Recovered"),
        Outcome::DryRun => language.text("Đã chạy thử", "Dry run"),
    }
}

fn infer_substage(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    if [
        "starting package install",
        "installing ",
        "installing...",
        "upgrading to ",
        "extracting",
        "unpacking",
        "compiling ",
        "reifying",
        "linking ",
        "added ",
        "changed ",
        "removing ",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return Some("install");
    }
    if [
        "successfully verified",
        "verifying installer",
        "verifying hash",
        "checksum",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return Some("verify-hash");
    }
    if ["downloading", "fetching "]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return Some("download");
    }
    None
}

fn parse_percent(text: &str) -> Option<u16> {
    text.split('%').rev().skip(1).find_map(|part| {
        let digits = part
            .trim_end()
            .rsplit(|ch: char| !ch.is_ascii_digit())
            .next()?;
        digits.parse::<u16>().ok().filter(|value| *value <= 100)
    })
}
