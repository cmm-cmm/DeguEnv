use crate::{
    App,
    model::{Config, Language, Level, LogConfig, Provider, UiSettings},
    state::write_json,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::PathBuf};

#[derive(Clone, Copy)]
pub(super) enum Edit {
    Select(usize),
    Move(isize),
    Change(usize, i64),
    Adjust(i64),
    Save,
    Reset,
    Discard,
    Stay,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Values {
    pub ui: UiSettings,
    workers: usize,
    timeout_seconds: u64,
    scan_timeout_seconds: u64,
    retries: u8,
    retry_delay_seconds: u64,
    include_npm: bool,
    same_major: bool,
    #[serde(default)]
    update_level: Option<Level>,
    #[serde(default)]
    notify: bool,
    #[serde(default = "enabled")]
    check_self_update: bool,
    cache_ttl_seconds: u64,
    cache_fallback: bool,
    #[serde(default)]
    logs: LogConfig,
    #[serde(default)]
    providers: Vec<Provider>,
}

fn enabled() -> bool {
    true
}

impl Values {
    fn read(config: &Config) -> Self {
        Self {
            ui: config.ui,
            workers: config.workers,
            timeout_seconds: config.timeout_seconds,
            scan_timeout_seconds: config.scan_timeout_seconds,
            retries: config.retries,
            retry_delay_seconds: config.retry_delay_seconds,
            include_npm: config.include_npm,
            same_major: config.same_major,
            update_level: config.update_level,
            notify: config.notify,
            check_self_update: config.check_self_update,
            cache_ttl_seconds: config.cache_ttl_seconds,
            cache_fallback: config.cache_fallback,
            logs: config.logs,
            providers: config.providers.clone(),
        }
    }

    fn merge(&self, original: &Self, config: &mut Config) {
        if self.ui.language != original.ui.language {
            config.ui.language = self.ui.language;
        }
        if self.ui.theme != original.ui.theme {
            config.ui.theme = self.ui.theme;
        }
        macro_rules! changed {
            ($($field:ident),*) => {
                $(if self.$field != original.$field { config.$field = self.$field.clone(); })*
            };
        }
        changed!(
            workers,
            timeout_seconds,
            scan_timeout_seconds,
            retries,
            retry_delay_seconds,
            include_npm,
            same_major,
            update_level,
            notify,
            check_self_update,
            cache_ttl_seconds,
            cache_fallback,
            logs,
            providers
        );
    }

    fn apply(&self, config: &mut Config) {
        config.ui = self.ui;
        config.workers = self.workers;
        config.timeout_seconds = self.timeout_seconds;
        config.scan_timeout_seconds = self.scan_timeout_seconds;
        config.retries = self.retries;
        config.retry_delay_seconds = self.retry_delay_seconds;
        config.include_npm = self.include_npm;
        config.same_major = self.same_major;
        config.update_level = self.update_level;
        config.notify = self.notify;
        config.check_self_update = self.check_self_update;
        config.cache_ttl_seconds = self.cache_ttl_seconds;
        config.cache_fallback = self.cache_fallback;
        config.logs = self.logs;
        if !self.providers.is_empty() {
            config.providers.clone_from(&self.providers);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Setting {
    Language,
    Theme,
    Workers,
    IncludeNpm,
    SameMajor,
    UpdateLevel,
    Notify,
    SelfUpdate,
    UpdateTimeout,
    ScanTimeout,
    Retries,
    RetryDelay,
    CacheTtl,
    CacheFallback,
    LogRetentionDays,
    LogMaxTotalMb,
    Provider(Provider),
}

impl Setting {
    pub const ALL: [Self; 22] = [
        Self::Language,
        Self::Theme,
        Self::Workers,
        Self::IncludeNpm,
        Self::SameMajor,
        Self::UpdateLevel,
        Self::Notify,
        Self::SelfUpdate,
        Self::UpdateTimeout,
        Self::ScanTimeout,
        Self::Retries,
        Self::RetryDelay,
        Self::CacheTtl,
        Self::CacheFallback,
        Self::LogRetentionDays,
        Self::LogMaxTotalMb,
        Self::Provider(Provider::Pnpm),
        Self::Provider(Provider::Pipx),
        Self::Provider(Provider::Uv),
        Self::Provider(Provider::Dotnet),
        Self::Provider(Provider::Cargo),
        Self::Provider(Provider::Brew),
    ];

    pub fn label(self, language: Language) -> &'static str {
        let (vi, en) = match self {
            Self::Language => ("Ngôn ngữ", "Language"),
            Self::Theme => ("Giao diện", "Theme"),
            Self::Workers => ("Worker song song", "Concurrent workers"),
            Self::IncludeNpm => ("Quét npm toàn cục", "Scan global npm"),
            Self::SameMajor => ("Giữ major hiện tại", "Keep current major"),
            Self::UpdateLevel => ("Mức nâng phiên bản", "Default update level"),
            Self::Notify => ("Thông báo Windows", "Desktop notifications"),
            Self::SelfUpdate => ("Tự kiểm tra DeguEnv mới", "Check for new DeguEnv"),
            Self::UpdateTimeout => ("Giới hạn cập nhật", "Update timeout"),
            Self::ScanTimeout => ("Giới hạn quét", "Scan timeout"),
            Self::Retries => ("Số lần thử lại", "Retry attempts"),
            Self::RetryDelay => ("Chờ trước khi thử lại", "Retry delay"),
            Self::CacheTtl => ("Thời gian giữ cache", "Metadata cache TTL"),
            Self::CacheFallback => ("Dùng cache khi mất mạng", "Use cache when offline"),
            Self::LogRetentionDays => ("Lưu log (ngày)", "Log retention (days)"),
            Self::LogMaxTotalMb => ("Dung lượng log tối đa", "Max log storage"),
            Self::Provider(Provider::Pnpm) => ("Nguồn pnpm", "Provider: pnpm"),
            Self::Provider(Provider::Pipx) => ("Nguồn pipx", "Provider: pipx"),
            Self::Provider(Provider::Uv) => ("Nguồn uv", "Provider: uv"),
            Self::Provider(Provider::Dotnet) => ("Nguồn .NET", "Provider: dotnet"),
            Self::Provider(Provider::Cargo) => ("Nguồn Cargo", "Provider: cargo"),
            Self::Provider(Provider::Brew) => ("Nguồn Homebrew", "Provider: brew"),
        };
        language.text(vi, en)
    }

    pub fn detail(self, language: Language) -> &'static str {
        let (vi, en) = match self {
            Self::Language => (
                "Đổi ngôn ngữ các nhãn và thao tác trong TUI.",
                "Changes the labels and actions shown in the terminal interface.",
            ),
            Self::Theme => (
                "Xem trước bảng màu sáng hoặc tối ngay khi đổi.",
                "Previews the light or dark palette as you change it.",
            ),
            Self::Workers => (
                "Số cập nhật có thể chạy đồng thời (cũng chỉnh nhanh bằng +/-).",
                "Maximum number of concurrent updates (also adjustable via +/-).",
            ),
            Self::IncludeNpm => (
                "Đưa các gói npm cài toàn cục vào danh sách quét.",
                "Includes globally installed npm packages in scans.",
            ),
            Self::SameMajor => (
                "Giữ major hiện tại khi nguồn hỗ trợ pin phiên bản.",
                "Limits updates to the installed major when the source supports version pinning.",
            ),
            Self::UpdateLevel => (
                "Mức nâng mặc định cho mọi công cụ: patch, minor hoặc major.",
                "Default upgrade scope across tools: patch, minor, or major.",
            ),
            Self::Notify => (
                "Gửi thông báo Windows khi hoàn tất kiểm tra hoặc cập nhật.",
                "Send Windows desktop notifications when checks or updates finish.",
            ),
            Self::SelfUpdate => (
                "Hỏi npm hoặc GitHub khi mở (tối đa 6 giờ một lần) xem có bản DeguEnv mới. Cập nhật vẫn luôn hỏi trước.",
                "Asks npm or GitHub on start (at most every 6 hours) for a newer DeguEnv. Updating always asks first.",
            ),
            Self::UpdateTimeout => (
                "Thời gian tối đa được cấp cho một lệnh cập nhật.",
                "Maximum time allowed for an update command.",
            ),
            Self::ScanTimeout => (
                "Thời gian tối đa cho một truy vấn khi quét.",
                "Maximum time allowed for a scan query.",
            ),
            Self::Retries => (
                "Số lần thử lại sau lỗi tạm thời.",
                "Number of retries after a transient failure.",
            ),
            Self::RetryDelay => (
                "Thời gian chờ ban đầu giữa các lần thử lại.",
                "Initial wait between retry attempts.",
            ),
            Self::CacheTtl => (
                "Metadata mới hơn giới hạn này được dùng lại khi quét. Đặt 0 để luôn truy vấn.",
                "Scans reuse metadata younger than this age. Set to 0 to query every time.",
            ),
            Self::CacheFallback => (
                "Dùng metadata đã lưu nếu truy vấn nguồn thất bại.",
                "Reuses saved metadata if the live source cannot be reached.",
            ),
            Self::LogRetentionDays => (
                "Tự động dọn các thư mục log phiên cũ hơn số ngày này.",
                "Automatically prunes session log directories older than this many days.",
            ),
            Self::LogMaxTotalMb => (
                "Giới hạn tổng dung lượng thư mục log trước khi dọn phiên cũ nhất.",
                "Maximum total log directory size before oldest sessions are pruned.",
            ),
            Self::Provider(provider) => match provider {
                Provider::Pnpm => (
                    "Quét và cập nhật gói pnpm global cùng pnpm self-update.",
                    "Scan and update global pnpm packages and pnpm self-update.",
                ),
                Provider::Pipx => (
                    "Quét và cập nhật ứng dụng CLI Python cài qua pipx.",
                    "Scan and update Python CLI apps installed via pipx.",
                ),
                Provider::Uv => (
                    "Quét và cập nhật công cụ Python quản lý bởi uv tool.",
                    "Scan and update Python tools managed by uv tool.",
                ),
                Provider::Dotnet => (
                    "Quét và cập nhật .NET global tools từ NuGet.",
                    "Scan and update .NET global tools from NuGet.",
                ),
                Provider::Cargo => (
                    "Quét và cập nhật Cargo binaries từ crates.io.",
                    "Scan and update Cargo binaries from crates.io.",
                ),
                Provider::Brew => (
                    "Quét và cập nhật Homebrew formulae và casks.",
                    "Scan and update Homebrew formulae and casks.",
                ),
            },
        };
        language.text(vi, en)
    }

    pub fn value(self, values: &Values, language: Language) -> String {
        let state = |value| {
            if value {
                language.text("Bật", "On")
            } else {
                language.text("Tắt", "Off")
            }
        };
        let seconds = |value| format!("{value} s");
        match self {
            Self::Language => match values.ui.language {
                Language::Vi => "Tiếng Việt",
                Language::En => "English",
            }
            .into(),
            Self::Theme => values.ui.theme.label(language).into(),
            Self::Workers => values.workers.to_string(),
            Self::IncludeNpm => state(values.include_npm).into(),
            Self::SameMajor => state(values.same_major).into(),
            Self::UpdateLevel => match values.update_level.unwrap_or(Level::Major) {
                Level::Patch => "Patch",
                Level::Minor => "Minor",
                Level::Major => "Major",
            }
            .into(),
            Self::Notify => state(values.notify).into(),
            Self::SelfUpdate => state(values.check_self_update).into(),
            Self::UpdateTimeout => seconds(values.timeout_seconds),
            Self::ScanTimeout => seconds(values.scan_timeout_seconds),
            Self::Retries => values.retries.to_string(),
            Self::RetryDelay => seconds(values.retry_delay_seconds),
            Self::CacheTtl => seconds(values.cache_ttl_seconds),
            Self::CacheFallback => state(values.cache_fallback).into(),
            Self::LogRetentionDays => format!(
                "{} {}",
                values.logs.retention_days,
                language.text("ngày", "d")
            ),
            Self::LogMaxTotalMb => format!("{} MB", values.logs.max_total_mb),
            Self::Provider(provider) => state(values.providers.contains(&provider)).into(),
        }
    }

    fn change(self, values: &mut Values, delta: i64) {
        let step = |value: u64, scale, min, max| {
            value.saturating_add_signed(delta * scale).clamp(min, max)
        };
        match self {
            Self::Language => {
                values.ui.language = match values.ui.language {
                    Language::Vi => Language::En,
                    Language::En => Language::Vi,
                }
            }
            Self::Theme => {
                values.ui.theme = values.ui.theme.step(delta);
            }
            Self::Workers => values.workers = step(values.workers as u64, 1, 1, 16) as usize,
            Self::IncludeNpm => values.include_npm = !values.include_npm,
            Self::SameMajor => values.same_major = !values.same_major,
            Self::UpdateLevel => {
                let order = [Level::Patch, Level::Minor, Level::Major];
                let current = values.update_level.unwrap_or(Level::Major);
                let idx = order
                    .iter()
                    .position(|level| *level == current)
                    .unwrap_or(2);
                let next = (idx as isize + delta.signum() as isize).rem_euclid(3) as usize;
                values.update_level = Some(order[next]);
            }
            Self::Notify => values.notify = !values.notify,
            Self::SelfUpdate => values.check_self_update = !values.check_self_update,
            Self::UpdateTimeout => {
                values.timeout_seconds = step(values.timeout_seconds, 30, 1, 86_400)
            }
            Self::ScanTimeout => {
                values.scan_timeout_seconds = step(values.scan_timeout_seconds, 5, 1, 3_600)
            }
            Self::Retries => values.retries = step(u64::from(values.retries), 1, 0, 5) as u8,
            Self::RetryDelay => {
                values.retry_delay_seconds = step(values.retry_delay_seconds, 1, 0, 60)
            }
            Self::CacheTtl => {
                values.cache_ttl_seconds = step(values.cache_ttl_seconds, 60, 0, 604_800)
            }
            Self::CacheFallback => values.cache_fallback = !values.cache_fallback,
            Self::LogRetentionDays => {
                values.logs.retention_days =
                    step(u64::from(values.logs.retention_days), 1, 1, 365) as u32;
            }
            Self::LogMaxTotalMb => {
                values.logs.max_total_mb = step(values.logs.max_total_mb, 10, 10, 10_000);
            }
            Self::Provider(provider) => {
                if let Some(pos) = values.providers.iter().position(|item| *item == provider) {
                    values.providers.remove(pos);
                } else {
                    values.providers.push(provider);
                    values.providers.sort_by_key(|p| {
                        Provider::ALL
                            .iter()
                            .position(|item| item == p)
                            .unwrap_or(99)
                    });
                }
            }
        }
    }
}

pub(super) struct Draft {
    original: Values,
    pub current: Values,
    pub selected: usize,
    pub feedback: Option<String>,
}

impl Draft {
    pub fn new(config: &Config) -> Self {
        let original = Values::read(config);
        Self {
            current: original.clone(),
            original,
            selected: 0,
            feedback: None,
        }
    }

    pub fn dirty(&self) -> bool {
        self.original != self.current
    }

    pub fn affects_scan(&self) -> bool {
        self.original.include_npm != self.current.include_npm
            || self.original.same_major != self.current.same_major
            || self.original.update_level != self.current.update_level
            || self.original.providers != self.current.providers
    }

    pub fn select(&mut self, index: usize) {
        self.selected = index.min(Setting::ALL.len() - 1);
    }

    pub fn move_by(&mut self, delta: isize) {
        self.select(self.selected.saturating_add_signed(delta));
    }

    pub fn change(&mut self, delta: i64) {
        Setting::ALL[self.selected].change(&mut self.current, delta);
        self.feedback = None;
    }

    pub fn reset(&mut self) {
        self.current = self.original.clone();
        self.feedback = None;
    }

    pub fn save(&mut self, app: &mut App) -> Result<bool> {
        if !self.dirty() {
            return Ok(false);
        }
        let mut current = app.config.clone();
        self.current.merge(&self.original, &mut current);
        current.validate()?;
        let path = if app.args.demo {
            demo_file(app)
        } else {
            app.config_file.clone()
        };
        let lock = format!("config:{}", crate::php::path_key(&path));
        let _guard = app
            .store
            .lock(&lock)?
            .context(self.current.ui.language.text(
                "Một phiên khác đang lưu cấu hình.",
                "Another session is saving the configuration.",
            ))?;
        if app.args.demo {
            write_json(&path, &Values::read(&current))?;
        } else {
            let mut stored = Config::load(&path, app.args.config.is_some())?;
            self.current.merge(&self.original, &mut stored);
            stored.validate()?;
            write_json(&path, &stored)?;
        }
        app.config = current;
        self.original = self.current.clone();
        Ok(true)
    }
}

fn demo_file(app: &App) -> PathBuf {
    app.store.data.join("settings.json")
}

pub(super) fn load_demo(app: &mut App) -> Result<()> {
    if !app.args.demo {
        return Ok(());
    }
    let path = demo_file(app);
    let file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let settings: Values =
        serde_json::from_reader(file).with_context(|| format!("Settings {}", path.display()))?;
    settings.apply(&mut app.config);
    if let Some(workers) = app.args.workers {
        app.config.workers = workers;
    }
    if app.args.no_npm {
        app.config.include_npm = false;
    }
    if app.args.same_major {
        app.config.same_major = true;
    }
    app.config.validate()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Args;
    use crate::model::Theme;
    use clap::Parser;

    #[test]
    fn saving_appearance_keeps_unedited_settings_and_command_line_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        write_json(
            &path,
            &serde_json::json!({ "workers": 6, "customField": "keep" }),
        )
        .unwrap();
        let mut app = App::load(Args::parse_from([
            "deguenv",
            "--config",
            path.to_str().unwrap(),
            "--workers",
            "8",
            "--data-dir",
            dir.path().to_str().unwrap(),
        ]))
        .unwrap();
        app.store.shared = dir.path().join("locks");
        let mut draft = Draft::new(&app.config);
        draft.change(1);
        draft.select(1);
        draft.change(1);
        assert!(draft.save(&mut app).unwrap());
        assert_eq!(app.config.workers, 8);
        let stored = Config::load(&path, true).unwrap();
        assert_eq!(stored.workers, 6);
        assert_eq!(stored.extra["customField"], "keep");
        assert_eq!(
            stored.ui,
            UiSettings {
                language: Language::En,
                theme: Theme::Light
            }
        );
    }
}
