mod discovery;
mod docker;
mod engine;
mod inventory;
mod model;
mod php;
mod process;
mod selfupdate;
mod state;
mod tui;
mod windows;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use discovery::Scanner;
use engine::{Engine, PlanItem, Progress};
use model::{Config, Level, Provider, ScheduleMode, Tool, UNKNOWN};
use serde::Serialize;
use serde_json::json;
use state::{Log, Outcome, Store, emit_json, write_json};
use std::{
    env,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::ScheduleAction;

#[derive(Debug, Clone, Parser)]
#[command(
    version,
    about = "DeguEnv — Universal Development Environment Manager\nOne tool. Every runtime. Always up to date."
)]
struct Args {
    /// Thực hiện kế hoạch cập nhật trong chế độ văn bản
    #[arg(short, long)]
    yes: bool,
    /// Quét và hiển thị phiên bản
    #[arg(long, conflicts_with_all = ["resume", "rollback", "fix", "update_all"])]
    check: bool,
    /// In kết quả dạng JSON
    #[arg(long)]
    json: bool,
    /// Chỉ xem các lệnh cập nhật
    #[arg(long, conflicts_with = "resume")]
    plan: bool,
    /// Lập kế hoạch cho mọi mục đủ điều kiện, thêm --yes để chạy
    #[arg(long, conflicts_with_all = ["group", "resume", "rollback", "fix", "diagnose"])]
    update_all: bool,
    /// Chỉ ghi lệnh dự kiến
    #[arg(long)]
    dry_run: bool,
    /// Dùng dữ liệu mô phỏng, lưu riêng
    #[arg(long)]
    demo: bool,
    /// Dùng chế độ văn bản
    #[arg(long)]
    no_tui: bool,
    /// Chế độ màu của giao diện terminal
    #[arg(long, value_enum, default_value_t = tui::ColorMode::Auto)]
    color: tui::ColorMode,
    /// Số worker song song từ 1 đến 16
    #[arg(short, long)]
    workers: Option<usize>,
    /// File cấu hình JSON
    #[arg(long)]
    config: Option<PathBuf>,
    /// Thư mục dữ liệu và lịch sử
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Thư mục log
    #[arg(long)]
    log_dir: Option<PathBuf>,
    /// Bỏ các mục npm global bổ sung
    #[arg(long)]
    no_npm: bool,
    /// Chọn provider bổ sung, phân cách bằng dấu phẩy
    #[arg(long, value_delimiter = ',', conflicts_with = "no_providers")]
    providers: Option<Vec<Provider>>,
    /// Tắt các provider bổ sung
    #[arg(long)]
    no_providers: bool,
    /// Lọc theo nhóm từ cấu hình
    #[arg(long)]
    group: Option<String>,
    /// Giữ cùng major
    #[arg(long)]
    same_major: bool,
    /// Giới hạn phạm vi nâng phiên bản
    #[arg(long)]
    level: Option<Level>,
    /// Hiện thêm công cụ hỗ trợ chưa được cài
    #[arg(long)]
    all_supported: bool,
    /// Yêu cầu metadata mới
    #[arg(long)]
    refresh: bool,
    /// Tắt cache cho phiên hiện tại
    #[arg(long)]
    no_cache: bool,
    /// Hiện lịch sử tác vụ
    #[arg(long)]
    history: bool,
    /// Chạy lại các mục dở dang từ phiên gần nhất
    #[arg(long)]
    resume: bool,
    /// Xem kế hoạch rollback theo ID, thêm --yes để chạy
    #[arg(long, value_name = "ID")]
    rollback: Option<String>,
    /// Xem kế hoạch sửa theo ID hoặc all, thêm --yes để chạy
    #[arg(long, value_name = "ID|all", conflicts_with = "group")]
    fix: Option<String>,
    /// Chẩn đoán phiên bản, nguồn cài và các executable trong PATH
    #[arg(long, value_name = "ID")]
    diagnose: Option<String>,
    /// Kiểm tra yêu cầu runtime của dự án trong .deguenv.json
    #[arg(long)]
    doctor: bool,
    /// Hiện nhật ký tác vụ
    #[arg(long)]
    transactions: bool,
    /// Kiểm tra lại bản cài của tác vụ gián đoạn theo ID hoặc all
    #[arg(long, value_name = "ID|all")]
    recover: Option<String>,
    /// Ghim PHP từ PATH, thư mục hoặc executable
    #[arg(long, value_name = "auto|PATH")]
    configure_php: Option<String>,
    /// Xuất kết quả quét hoặc phiên cập nhật
    #[arg(long)]
    export: Option<PathBuf>,
    /// Xuất báo cáo chẩn đoán đã che thông tin nhạy cảm
    #[arg(long)]
    report: Option<PathBuf>,
    /// Đăng ký, xem hoặc gỡ lịch trên Windows
    #[arg(long)]
    schedule: Option<ScheduleAction>,
    /// Giờ chạy hằng ngày HH:mm
    #[arg(long, value_name = "HH:mm")]
    at: Option<String>,
    /// Xem thông số lịch chạy
    #[arg(long)]
    schedule_preview: bool,
    /// Liệt kê container Docker và kiểm tra image mới trên registry
    #[arg(long)]
    docker: bool,
    /// Xem kế hoạch cập nhật container theo tên hoặc all, thêm --yes để chạy
    #[arg(long, value_name = "NAME|all")]
    docker_update: Option<String>,
    /// Kiểm tra bản DeguEnv mới và xem cách cập nhật, thêm --yes để cập nhật
    #[arg(long)]
    self_update: bool,
    /// Bật thông báo Windows
    #[arg(long)]
    notify: bool,
    /// Thử thông báo trên Windows
    #[arg(long)]
    notify_test: bool,
}

#[derive(Clone)]
struct App {
    args: Args,
    config_file: PathBuf,
    config: Config,
    store: Store,
}

impl App {
    fn load(args: Args) -> Result<Self> {
        let central = std::path::absolute(state::central_dir())?;
        let root = std::path::absolute(args.data_dir.as_ref().unwrap_or(&central))?;
        let fallback = root.join("deguenv.config.json");
        let default = if fallback.exists() {
            fallback
        } else {
            ["update-manager.config.json", "update-hub.config.json"]
                .into_iter()
                .map(|name| root.join(name))
                .find(|path| path.is_file())
                .unwrap_or(fallback)
        };
        let config_file = std::path::absolute(args.config.as_ref().unwrap_or(&default))?;
        let mut config = Config::load(&config_file, args.config.is_some())?;
        if let Some(workers) = args.workers {
            config.workers = workers;
        }
        if let Some(providers) = &args.providers {
            config.providers.clone_from(providers);
        }
        if args.no_providers {
            config.providers.clear();
        }
        if args.no_npm {
            config.include_npm = false;
        }
        if args.same_major {
            config.same_major = true;
        }
        if args.level.is_some() {
            config.update_level = args.level;
        }
        if args.notify {
            config.notify = true;
        }
        config.validate()?;
        if let Some(group) = &args.group {
            ensure!(
                config.groups.contains_key(group),
                "Không tìm thấy nhóm {group}"
            );
        }
        let data = if args.demo { root.join("demo") } else { root };
        let shared = if args.demo { data.clone() } else { central };
        let logs = std::path::absolute(args.log_dir.clone().unwrap_or_else(|| data.join("logs")))?;
        Ok(Self {
            args,
            config_file,
            config,
            store: Store { data, shared, logs },
        })
    }

    fn scanner<'a>(&'a self, log: &'a Log, cancel: &'a AtomicBool) -> Scanner<'a> {
        Scanner {
            config: &self.config,
            store: &self.store,
            cancel,
            log,
            refresh: self.args.refresh,
            no_cache: self.args.no_cache,
            all_supported: self.args.all_supported,
            demo: self.args.demo,
            on_progress: None,
            on_partial: None,
        }
    }

    fn save_php(
        &self,
        input: &str,
        ini: Option<&str>,
        enabled: bool,
        only_missing: bool,
        cancel: &AtomicBool,
    ) -> Result<model::Php> {
        ensure!(
            !self.args.demo,
            "Cấu hình PHP thật cần chạy ngoài chế độ demo"
        );
        let lock = format!("config:{}", php::path_key(&self.config_file));
        let _guard = self
            .store
            .lock(&lock)?
            .context("Một phiên khác đang lưu cấu hình")?;
        let mut config = Config::load(&self.config_file, self.args.config.is_some())?;
        if only_missing && let Some(profile) = config.php {
            return Ok(profile);
        }
        let previous = config.php.take();
        let mut profile = if !enabled {
            previous.clone().context("Chưa có profile PHP để tạm tắt")?
        } else {
            discovery::locate_php(input, self.config.scan_timeout_seconds, cancel)?
        };
        if enabled {
            if let Some(ini) = ini.filter(|ini| !ini.trim().is_empty()) {
                let path = PathBuf::from(discovery::expand_php_path(ini));
                ensure!(
                    path.is_absolute() && path.is_file(),
                    "INI cần là đường dẫn tuyệt đối tới một file đang tồn tại"
                );
                profile.ini = Some(path);
            }
            if let Some(previous) = previous.filter(|previous| {
                php::path_key(&previous.executable) == php::path_key(&profile.executable)
            }) {
                profile.required_extensions = previous.required_extensions;
                profile.extra_files = previous.extra_files;
                profile.extra = previous.extra;
            }
        }
        profile.enabled = enabled;
        config.php = Some(profile.clone());
        config.validate()?;
        write_json(&self.config_file, &config)?;
        Ok(profile)
    }

    fn auto_pin_php(&mut self, cancel: &AtomicBool) -> Result<()> {
        if cfg!(windows)
            && !self.args.demo
            && self.args.recover.is_none()
            && self.config.php.is_none()
            && !self.config.disabled("php")
            && !self.config.custom_tools.iter().any(|tool| tool.id == "php")
            && process::find("php").is_some()
        {
            self.config.php = Some(self.save_php("auto", None, true, true, cancel)?);
        }
        Ok(())
    }

    fn output(&self, value: &impl Serialize, text: impl FnOnce()) -> Result<()> {
        if self.args.json {
            emit_json(value)
        } else {
            text();
            Ok(())
        }
    }

    fn notification(&self, message: &str, cancel: &AtomicBool) {
        if self.config.notify
            && !self.args.demo
            && cfg!(windows)
            && let Err(error) = windows::notify(message, cancel)
        {
            eprintln!(
                "Thông báo Windows: {}",
                process::redact(&format!("{error:#}"))
            );
        }
    }
}

impl Args {
    fn validate(&self) -> Result<()> {
        let special = [
            self.history,
            self.resume,
            self.update_all,
            self.rollback.is_some(),
            self.fix.is_some(),
            self.diagnose.is_some(),
            self.doctor,
            self.transactions,
            self.recover.is_some(),
            self.configure_php.is_some(),
            self.schedule.is_some() || self.schedule_preview,
            self.notify_test,
            self.docker || self.docker_update.is_some(),
            self.self_update,
        ];
        ensure!(
            special.into_iter().filter(|selected| *selected).count() <= 1,
            "Chọn một thao tác chính cho mỗi phiên"
        );
        ensure!(
            self.at.is_none() || self.schedule.is_some() || self.schedule_preview,
            "--at cần đi cùng --schedule hoặc --schedule-preview"
        );
        if self.configure_php.is_some()
            || self.recover.is_some()
            || self.schedule.is_some()
            || self.schedule_preview
            || self.notify_test
        {
            ensure!(
                !self.check && !self.plan && !self.yes && !self.dry_run && !self.demo,
                "Tác vụ này cần chạy riêng"
            );
        }
        Ok(())
    }

    fn interactive(&self) -> bool {
        !self.no_tui
            && !self.yes
            && !self.check
            && !self.plan
            && !self.json
            && !self.update_all
            && !self.resume
            && self.rollback.is_none()
            && self.fix.is_none()
            && self.diagnose.is_none()
            && !self.doctor
            && !self.docker
            && self.docker_update.is_none()
            && !self.self_update
            && self.recover.is_none()
            && self.export.is_none()
            && self.report.is_none()
            && io::stdin().is_terminal()
            && io::stdout().is_terminal()
    }
}

fn main() -> ExitCode {
    let args = Args::parse();
    let cancel = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&cancel);
    let result = (|| {
        args.validate()?;
        ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
        let app = App::load(args)?;
        run(app, cancel.clone())
    })();
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("{}", process::redact(&format!("{error:#}")));
            ExitCode::from(if cancel.load(Ordering::Relaxed) {
                130
            } else {
                1
            })
        }
    }
}

fn run(mut app: App, cancel: Arc<AtomicBool>) -> Result<u8> {
    let args = &app.args;
    if let Some(input) = &args.configure_php {
        let profile = app.save_php(input, None, true, false, &cancel)?;
        app.output(&profile, || {
            println!(
                "Đã ghim {}\nCấu hình {}",
                profile.executable.display(),
                app.config_file.display()
            )
        })?;
        return Ok(0);
    }
    if args.schedule.is_some() || args.schedule_preview {
        run_schedule(&app, &cancel)?;
        return Ok(0);
    }
    if args.notify_test {
        windows::notify("Thông báo thử từ DeguEnv", &cancel)?;
        return Ok(0);
    }
    if args.history {
        let history = app.store.history()?;
        app.output(&history, || {
            for entry in &history {
                println!(
                    "{}  {}  {:?}  {} tác vụ",
                    entry.started_at,
                    entry.kind,
                    entry.status,
                    entry.tools.len()
                );
            }
            if history.is_empty() {
                println!("Chưa có lịch sử cập nhật.");
            }
        })?;
        return Ok(0);
    }
    if args.transactions {
        let transactions = app.store.transactions()?;
        app.output(&transactions, || {
            for entry in &transactions {
                println!(
                    "{}  {}  {:?}  {}",
                    entry.id, entry.tool_id, entry.status, entry.step
                );
            }
            if transactions.is_empty() {
                println!("Chưa có transaction.");
            }
        })?;
        return Ok(0);
    }
    if args.docker || args.docker_update.is_some() {
        return run_docker(&app, &cancel);
    }
    if args.self_update {
        return run_self_update(&app, &cancel);
    }
    if app.args.interactive() {
        tui::run(app, cancel)?;
        return Ok(0);
    }
    if let Err(error) = app.auto_pin_php(&cancel) {
        eprintln!("PHP: {}", process::redact(&format!("{error:#}")));
    }
    let args = &app.args;
    let log = Log::new(&app.store)?;
    Log::prune(
        &app.store.logs,
        app.config.logs.retention_days,
        app.config.logs.max_total_mb,
        &log.id,
    );
    let mut scan = app.scanner(&log, &cancel).scan()?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(130);
    }
    for warning in &scan.warnings {
        log.entry("scan", "warning", warning)?;
        eprintln!("{warning}");
    }
    let scan_failed = scan.failed();
    let mut result_session = None;
    scan.tools
        .retain(|tool| app.config.in_group(&tool.id, args.group.as_deref()));
    let ignored = app.store.ignored_selection()?;
    for tool in &mut scan.tools {
        tool.selected &= !ignored.contains(&tool.id);
    }
    if let Some(id) = &args.recover {
        let result = engine::recover(&app.store, &app.config, &scan.tools, id, &cancel)?;
        app.output(&result, || {
            for entry in &result {
                println!("{}  {}  {:?}", entry.id, entry.tool_id, entry.after);
            }
            if result.is_empty() {
                println!("Không có tác vụ bị gián đoạn.");
            }
        })?;
    } else if args.doctor {
        let cwd = env::current_dir()?;
        let loaded = model::ProjectEnv::load_from(&cwd)?;
        let (path, checks) = match loaded {
            Some((path, env)) => (Some(path), env.evaluate(&scan.tools)),
            None => (None, Vec::new()),
        };
        let all_ok = checks.iter().all(|c| c.satisfied);
        app.output(
            &json!({
                "file": path,
                "ok": all_ok,
                "checks": checks,
            }),
            || {
                if let Some(file) = &path {
                    println!("Project manifest: {}", file.display());
                    for check in &checks {
                        let mark = if check.satisfied { "✔" } else { "✖" };
                        println!(
                            "{mark} {:<10} required {:<14} installed {:<12} {}",
                            check.id,
                            check.required,
                            check.installed.as_deref().unwrap_or("—"),
                            check.detail
                        );
                    }
                    if checks.is_empty() {
                        println!("Không có yêu cầu runtime nào trong manifest.");
                    }
                } else {
                    println!("Không tìm thấy file .deguenv.json trong thư mục hiện tại.");
                }
            },
        )?;
        if !all_ok {
            return Ok(1);
        }
    } else if let Some(id) = &args.diagnose {
        let tool = scan
            .tools
            .iter()
            .find(|tool| &tool.id == id)
            .with_context(|| format!("Không tìm thấy {id}"))?;
        emit_json(&engine::diagnose_tool(
            tool,
            &app.config,
            &app.config_file,
            &cancel,
        ))?;
    } else if args.check {
        app.output(&scan.tools, || print_tools(&scan.tools))?;
    } else if args.rollback.is_some()
        || args.fix.is_some()
        || args.yes
        || args.resume
        || args.plan
        || args.update_all
    {
        let mut repairs_printed = false;
        let (items, kind) = if let Some(id) = &args.rollback {
            let tool = scan
                .tools
                .iter()
                .find(|tool| &tool.id == id)
                .with_context(|| format!("Không tìm thấy {id}"))?;
            (
                vec![engine::rollback(tool.clone(), &app.store.transactions()?)?],
                "rollback",
            )
        } else if let Some(id) = &args.fix {
            let repairs = engine::repair(&scan.tools, &app.store.transactions()?, id)?;
            app.output(&repairs, || {
                if repairs.is_empty() {
                    println!("Không có lỗi cập nhật phù hợp trong journal.");
                }
                for repair in &repairs {
                    println!("{}  {}  {}", repair.tool_id, repair.error, repair.detail);
                }
                print_plan(
                    &repairs
                        .iter()
                        .filter_map(|repair| repair.plan.clone())
                        .collect::<Vec<_>>(),
                );
            })?;
            repairs_printed = true;
            (
                repairs
                    .into_iter()
                    .filter_map(|repair| repair.plan)
                    .collect(),
                "fix",
            )
        } else if args.resume {
            (engine::resume_plan(&app.store, &scan.tools)?, "resume")
        } else {
            (
                engine::plan(
                    scan.tools
                        .iter()
                        .filter(|tool| args.update_all || tool.selected)
                        .cloned(),
                )?,
                "update",
            )
        };
        let execute = !args.plan && (args.yes || args.resume);
        if !repairs_printed && (!execute || !args.json) {
            app.output(&items, || print_plan(&items))?;
        }
        if execute && !items.is_empty() {
            let progress = |event: Progress| {
                if !args.json {
                    eprintln!("[{} / {}] {}", event.id, event.step, event.message);
                }
            };
            let engine = Engine {
                config: &app.config,
                store: &app.store,
                log: &log,
                cancel: &cancel,
                paused: &AtomicBool::new(false),
                workers: None,
                demo: args.demo,
                dry_run: args.dry_run,
                progress: &progress,
            };
            let session = engine.execute(items, kind)?;
            if args.json && !repairs_printed {
                emit_json(&session)?;
            }
            if !args.json {
                println!(
                    "{:?} · {} tác vụ · {}",
                    session.status,
                    session.tools.len(),
                    session.log_dir
                );
            }
            result_session = Some(session);
        } else if execute && args.json && !repairs_printed {
            emit_json(&items)?;
        }
    } else {
        app.output(&scan.tools, || print_tools(&scan.tools))?;
    }
    if result_session.is_none() {
        log.summary(&scan)?;
    }
    if let Some(path) = &args.export {
        if let Some(session) = &result_session {
            export(path, session)?;
        } else {
            export(path, &scan)?;
        }
    }
    if let Some(path) = &args.report {
        let report = json!({ "platform": env::consts::OS, "architecture": env::consts::ARCH, "appVersion": env!("CARGO_PKG_VERSION"),
            "config": app.config_file, "dataDirectory": app.store.data, "logDirectory": log.directory, "scan": scan, "session": result_session });
        export(path, &report)?;
    }
    if !cancel.load(Ordering::Relaxed) && !args.dry_run {
        if let Some(session) = &result_session {
            app.notification(
                &format!(
                    "Cập nhật: {:?} · {} tác vụ",
                    session.status,
                    session.tools.len()
                ),
                &cancel,
            );
        } else if args.check || args.yes {
            let count = scan
                .tools
                .iter()
                .filter(|tool| tool.status == model::Status::Outdated)
                .count();
            if count > 0 {
                app.notification(&format!("{count} công cụ có bản mới"), &cancel);
            }
        }
    }
    let outcome = result_session.as_ref().map(|session| session.status);
    Ok(
        if cancel.load(Ordering::Relaxed) || outcome == Some(Outcome::Cancelled) {
            130
        } else if scan_failed || outcome == Some(Outcome::Failed) {
            1
        } else {
            0
        },
    )
}

fn run_schedule(app: &App, cancel: &AtomicBool) -> Result<()> {
    let mut persisted = Config::load(&app.config_file, app.args.config.is_some())?;
    let mut schedule = persisted.schedule.clone();
    if let Some(time) = &app.args.at {
        schedule.time.clone_from(time);
    }
    match app.args.schedule {
        Some(ScheduleAction::Check) => {
            schedule.enabled = true;
            schedule.mode = ScheduleMode::Check;
        }
        Some(ScheduleAction::Update) => {
            schedule.enabled = true;
            schedule.mode = ScheduleMode::Update;
        }
        Some(ScheduleAction::Remove) => schedule.enabled = false,
        _ => {}
    }
    persisted.schedule = schedule.clone();
    persisted.validate()?;
    let payload = windows::schedule_payload(
        &app.config_file,
        &app.store,
        &schedule,
        app.args.group.as_deref(),
    )?;
    if app.args.schedule_preview {
        return emit_json(&payload);
    }
    let action = app.args.schedule.context("Chọn chế độ lịch chạy")?;
    let install = matches!(action, ScheduleAction::Check | ScheduleAction::Update);
    if install && !app.config_file.exists() {
        let config = Config {
            schedule: Config::default().schedule,
            ..persisted.clone()
        };
        write_json(&app.config_file, &config)?;
    }
    let result = windows::schedule(action, &payload, cancel)?;
    if install || matches!(action, ScheduleAction::Remove) && app.config_file.exists() {
        write_json(&app.config_file, &persisted)?;
    }
    emit_json(&result)
}

fn export(path: &Path, value: &impl Serialize) -> Result<()> {
    write_json(path, &process::sanitized(serde_json::to_value(value)?))
}

fn print_tools(tools: &[Tool]) {
    // Size every column to its longest value so long versions such as
    // `13.3.0-6ubuntu2` never push the next column out of line.
    let rows: Vec<[String; 4]> = tools
        .iter()
        .map(|tool| {
            [
                process::redact(&tool.id),
                process::redact(&tool.current),
                process::redact(&tool.latest),
                process::redact(&tool.manager),
            ]
        })
        .collect();
    let headers = ["CÔNG CỤ", "HIỆN TẠI", "MỚI NHẤT", "NGUỒN"];
    let mut widths = [27, 14, 14, 12];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |cells: [&str; 4], status: &str| {
        let mut text = String::new();
        for (cell, width) in cells.iter().zip(widths) {
            text.push_str(cell);
            text.push_str(&" ".repeat(width - cell.chars().count() + 2));
        }
        println!("{text}{status}");
    };
    line(headers, "TRẠNG THÁI");
    for (tool, row) in tools.iter().zip(&rows) {
        line([&row[0], &row[1], &row[2], &row[3]], tool.status.label());
        if tool.status == model::Status::CheckFailed {
            println!("  {}", process::redact(&tool.detail));
        }
    }
}

fn print_plan(items: &[PlanItem]) {
    if items.is_empty() {
        println!("Không có mục đủ điều kiện.");
    }
    for item in items {
        println!(
            "{}  {} → {}  ({})",
            process::redact(&item.tool.id),
            item.tool.current,
            item.target.as_deref().unwrap_or(UNKNOWN),
            item.change
        );
        for command in item.repair.iter().chain([&item.command]) {
            println!("  {:?}", process::safe_args(command));
        }
    }
}

fn run_docker(app: &App, cancel: &AtomicBool) -> Result<u8> {
    let args = &app.args;
    let timeout = std::time::Duration::from_secs(app.config.timeout_seconds.max(30));
    let (mut inventory, raw) = if args.demo {
        (docker::demo(), docker::Raw::default())
    } else {
        let (inventory, raw) = docker::list(cancel)?;
        (inventory, raw)
    };
    if !args.demo {
        let checker = docker::Checker {
            store: (!args.no_cache).then_some(&app.store),
            refresh: args.refresh,
            timeout: std::time::Duration::from_secs(app.config.scan_timeout_seconds.max(10)),
            cancel,
        };
        let remotes = checker.check(&inventory.containers, app.config.workers, |_, _| {});
        for container in &mut inventory.containers {
            if let Some(remote) = container
                .reference()
                .and_then(|image| remotes.get(&image.key()))
            {
                docker::apply(container, remote);
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(130);
    }
    let Some(target) = &args.docker_update else {
        app.output(&inventory, || {
            println!("Docker {}", inventory.server_version);
            for container in &inventory.containers {
                println!(
                    "{:<28} {:<44} {:<10} {}",
                    container.name,
                    container.image,
                    container.state,
                    docker_status(container)
                );
            }
            if inventory.containers.is_empty() {
                println!("Không có container nào.");
            }
        })?;
        return Ok(u8::from(
            inventory
                .containers
                .iter()
                .any(|c| matches!(c.check, docker::Check::Failed { .. })),
        ));
    };
    let chosen: Vec<&docker::Container> = inventory
        .containers
        .iter()
        .filter(|c| {
            if target == "all" {
                c.updatable()
            } else {
                &c.name == target || c.id.starts_with(target.as_str())
            }
        })
        .collect();
    ensure!(
        target == "all" || !chosen.is_empty(),
        "Không tìm thấy container {target}"
    );
    if !args.yes || args.plan {
        let plans: Vec<_> = chosen
            .iter()
            .map(|container| {
                let steps = docker::preview(container, &raw, args.demo);
                json!({
                    "name": container.name,
                    "image": container.image,
                    "status": docker_status(container),
                    "steps": steps.as_ref().ok(),
                    "error": steps.err(),
                })
            })
            .collect();
        app.output(&plans, || {
            for (container, plan) in chosen.iter().zip(&plans) {
                println!("{}  ({})", container.name, docker_status(container));
                if let Some(error) = plan["error"].as_str() {
                    println!("  ✖ {error}");
                }
                for step in plan["steps"].as_array().into_iter().flatten() {
                    println!("  $ {}", step.as_str().unwrap_or_default());
                }
            }
            if chosen.is_empty() {
                println!("Không có container nào cần cập nhật.");
            } else {
                println!("Thêm --yes để thực hiện.");
            }
        })?;
        return Ok(0);
    }
    let log = Log::new(&app.store)?;
    let updater = docker::Updater {
        store: Some(&app.store),
        timeout,
        cancel,
        demo: args.demo,
        dry_run: args.dry_run,
    };
    let mut session = docker::Session::start(&log, args.demo, args.dry_run);
    for container in chosen {
        if !container.has_update() && !args.dry_run {
            if !args.json {
                println!("{}: không có bản mới", container.name);
            }
            continue;
        }
        if !args.json {
            println!("» {} ({})", container.name, container.image);
        }
        let id = format!("docker:{}", container.name);
        let report = |step: &str, line: &str| {
            let _ = log.entry(&id, step, line);
            if !args.json {
                println!("  [{step}] {line}");
            }
        };
        let result = updater.update(container, &report);
        if let Err(error) = &result
            && !args.json
        {
            eprintln!("  ✖ {}", process::redact(&format!("{error:#}")));
        }
        session.record(container, &result);
        if cancel.load(Ordering::Relaxed) {
            break;
        }
    }
    let session = session.finish(&app.store)?;
    let failed = session.tools.iter().any(|t| t.status == Outcome::Failed);
    if args.json {
        emit_json(&session)?;
    }
    Ok(if cancel.load(Ordering::Relaxed) {
        130
    } else {
        u8::from(failed)
    })
}

fn run_self_update(app: &App, cancel: &AtomicBool) -> Result<u8> {
    let args = &app.args;
    let language = app.config.ui.language;
    let install = if args.demo {
        selfupdate::Install::demo()
    } else {
        selfupdate::Install::detect()?
    };
    install.clean();
    let updater = selfupdate::Updater {
        install: &install,
        config: &app.config,
        store: &app.store,
        language,
        cancel,
        demo: args.demo,
    };
    let latest = updater.latest(true).context(language.text(
        "Không kiểm tra được phiên bản mới của DeguEnv",
        "Could not check for a newer DeguEnv",
    ))?;
    let plan = selfupdate::Plan::new(&install, latest, language);
    let execute = args.yes && !args.plan && !args.dry_run && plan.update_available;
    if !execute || !args.json {
        app.output(&plan, || {
            if !plan.update_available {
                println!(
                    "DeguEnv {} {}",
                    plan.current,
                    language.text("là bản mới nhất.", "is the newest version.")
                );
                return;
            }
            println!(
                "DeguEnv {} → {}  ({})",
                plan.current,
                plan.latest,
                install.channel.label(language)
            );
            println!(
                "{} {}",
                language.text("Có gì mới:", "What's new:"),
                plan.release_notes
            );
            if let Some(blocker) = &plan.blocker {
                println!("{blocker}");
            }
            for step in &plan.steps {
                println!("  {step}");
            }
            if !args.yes && plan.automatic {
                println!(
                    "{}",
                    language.text("Thêm --yes để cập nhật.", "Add --yes to update.")
                );
            }
        })?;
    }
    if !execute {
        return Ok(0);
    }
    if plan.blocker.is_some() {
        // The text output already explains it; JSON needs the plan itself.
        if args.json {
            emit_json(&plan)?;
        }
        return Ok(1);
    }
    let log = Log::new(&app.store)?;
    let session = updater.run(&plan.latest, &log, &|event| {
        if !args.json {
            match event.percent {
                Some(percent) => eprintln!("[{}] {} · {percent}%", event.step, event.text),
                None => eprintln!("[{}] {}", event.step, event.text),
            }
        }
    })?;
    if args.json {
        emit_json(&session)?;
    } else if let Some(error) = &session.tools[0].error {
        eprintln!("✖ {error}");
    } else {
        println!(
            "{} {}. {}",
            language.text("Đã cập nhật DeguEnv lên", "Updated DeguEnv to"),
            plan.latest,
            language.text(
                "Lần chạy tới sẽ dùng bản mới.",
                "The next run uses the new version.",
            )
        );
    }
    Ok(match session.status {
        Outcome::Updated => 0,
        Outcome::Cancelled => 130,
        _ => 1,
    })
}

fn docker_status(container: &docker::Container) -> String {
    let mut text = match &container.check {
        docker::Check::Pending => "CHECKING".to_owned(),
        docker::Check::Current => "CURRENT".to_owned(),
        docker::Check::Available { remote } => {
            format!("AVAILABLE {}", docker::short_digest(remote))
        }
        docker::Check::Downloaded => "PULLED".to_owned(),
        docker::Check::Pinned => "PINNED".to_owned(),
        docker::Check::Local => "LOCAL".to_owned(),
        docker::Check::Skipped => "SKIPPED".to_owned(),
        docker::Check::Failed { error } => format!("CHECK LATER · {error}"),
    };
    if let Some(tag) = &container.newer_tag {
        text.push_str(&format!(" · tag {tag}"));
    }
    if container.has_update()
        && let Some(blocker) = &container.blocker
    {
        text.push_str(&format!(" · {blocker}"));
    }
    text
}
