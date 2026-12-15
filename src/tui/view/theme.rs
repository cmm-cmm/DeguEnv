use crate::{
    model::{Language, Status},
    state::Outcome,
};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Padding},
};
use std::time::Duration;

pub(super) const BG: Color = Color::Rgb(11, 31, 59); // DeguEnv Navy #0B1F3B
pub(super) const SURFACE: Color = Color::Rgb(16, 39, 71);
pub(super) const RAISED: Color = Color::Rgb(24, 52, 90);
pub(super) const SELECTED: Color = Color::Rgb(14, 72, 98);
pub(super) const BORDER: Color = Color::Rgb(91, 107, 143); // Secondary #5B6B8F
pub(super) const TEXT: Color = Color::Rgb(230, 237, 245); // Surface #E6EDF5
pub(super) const MUTED: Color = Color::Rgb(138, 155, 173); // Muted #8A9BAD
pub(super) const DIM: Color = Color::Rgb(108, 126, 152);
pub(super) const TEAL: Color = Color::Rgb(64, 224, 255); // Highlight Cyan #40E0FF
pub(super) const PURPLE: Color = Color::Rgb(199, 181, 255);
pub(super) const GREEN: Color = Color::Rgb(134, 232, 174);
pub(super) const AMBER: Color = Color::Rgb(255, 138, 61); // Brand Orange #FF8A3D
pub(super) const RED: Color = Color::Rgb(255, 122, 144);
pub(super) const ALTERNATE: Color = Color::Rgb(19, 44, 79);

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub(super) fn spinner_frame(tick: usize) -> &'static str {
    SPINNER[tick % SPINNER.len()]
}

pub(super) fn light_color(color: Color, background: bool) -> Color {
    match (color, background) {
        (BG, true) => Color::Rgb(239, 244, 249),
        (BG | TEXT, false) => Color::Rgb(24, 38, 58),
        (SURFACE, true) => Color::Rgb(255, 255, 255),
        (RAISED, true) => Color::Rgb(221, 232, 244),
        (ALTERNATE, true) => Color::Rgb(247, 250, 254),
        (SELECTED, true) => Color::Rgb(205, 240, 235),
        (BORDER, _) => Color::Rgb(157, 180, 203),
        (MUTED | DIM, false) => Color::Rgb(71, 90, 117),
        (DIM | TEXT, true) => Color::Rgb(224, 233, 243),
        (TEAL, false) => Color::Rgb(5, 107, 101),
        (TEAL, true) => Color::Rgb(163, 226, 213),
        (PURPLE, false) => Color::Rgb(88, 61, 152),
        (PURPLE, true) => Color::Rgb(230, 219, 250),
        (GREEN, false) => Color::Rgb(30, 111, 64),
        (GREEN, true) => Color::Rgb(212, 240, 218),
        (AMBER, false) => Color::Rgb(131, 80, 10),
        (AMBER, true) => Color::Rgb(254, 231, 181),
        (RED, false) => Color::Rgb(160, 42, 70),
        (RED, true) => Color::Rgb(255, 219, 226),
        _ => color,
    }
}

pub(super) fn style(color: Color) -> Style {
    Style::default().fg(color)
}

pub(super) fn strong(color: Color) -> Style {
    style(color).add_modifier(Modifier::BOLD)
}

pub(super) fn span(color: Color, text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), style(color))
}

pub(super) fn emph(color: Color, text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), strong(color))
}

pub(super) fn panel(title: impl Into<String>, accent: Color) -> Block<'static> {
    let title = title.into();
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(style(accent))
        .style(style(TEXT).bg(SURFACE))
        .padding(Padding::horizontal(1));
    if title.is_empty() {
        block
    } else {
        block.title(Line::from(emph(
            if accent == BORDER { MUTED } else { accent },
            format!(" {title} "),
        )))
    }
}

pub(super) fn source_icon(manager: &str) -> &'static str {
    match manager {
        "native" => "⌘",
        "winget" => "◈",
        "npm" | "pnpm" => "⬡",
        "uv" | "pipx" | "pyenv" => "◎",
        "cargo" | "rustup" => "⚙",
        "volta" | "fnm" | "nvm" => "⬡",
        "dotnet" => "◆",
        "brew" => "❖",
        "php-portable" => "⟐",
        "scoop" | "choco" => "▣",
        "custom" => "★",
        "system" => "◉",
        _ => "·",
    }
}

pub(super) fn status(status: Status, language: Language) -> (&'static str, Color) {
    match status {
        Status::Outdated => (language.text("⬆ Có bản mới", "⬆ Update"), AMBER),
        Status::Current => (language.text("✔ Hiện hành", "✔ Current"), GREEN),
        Status::Ready => (language.text("◈ Tự kiểm tra", "◈ Self-check"), TEAL),
        Status::Missing => (language.text("◌ Chưa cài", "◌ Not installed"), DIM),
        Status::Managed => (language.text("↗ Nguồn riêng", "↗ Managed"), MUTED),
        Status::Held => (language.text("⊘ Đang giữ", "⊘ Held"), PURPLE),
        Status::CheckFailed => (language.text("✖ Lỗi kiểm tra", "✖ Check failed"), RED),
        Status::UpdateFailed => (language.text("✖ Lỗi cập nhật", "✖ Update failed"), RED),
        Status::Unavailable => (language.text("– Bỏ qua", "– Skipped"), DIM),
    }
}

pub(super) fn stage(stage: &str, language: Language) -> &'static str {
    match stage {
        "queued" => language.text("Chờ", "Queued"),
        "lock" => language.text("Chờ khóa", "Waiting for lock"),
        "start" | "check" => language.text("Kiểm tra", "Check"),
        "update" | "demo" => language.text("Cập nhật", "Updates"),
        "preflight" => language.text("Kiểm tra PHP", "Check PHP"),
        "download" => language.text("Tải ZIP", "Download ZIP"),
        "extract" => language.text("Giải nén", "Extract"),
        "migrate" => language.text("Chuyển cấu hình", "Migrate configuration"),
        "validate" => language.text("Nạp thử", "Validate staging"),
        "backup" => language.text("Sao lưu", "Back up"),
        "activate" => language.text("Kích hoạt", "Activate"),
        "repair" | "fix" => language.text("Sửa lỗi", "Repair"),
        "rollback" => "Rollback",
        "verify" => language.text("Xác minh", "Verify"),
        "retry" => language.text("Thử lại", "Retry"),
        "dry-run" => language.text("Chạy thử", "Dry run"),
        _ => language.text("Xử lý", "Running"),
    }
}

pub(super) fn outcome_color(outcome: Outcome) -> Color {
    match outcome {
        Outcome::Failed => RED,
        Outcome::Cancelled => AMBER,
        Outcome::Queued => MUTED,
        Outcome::Running => PURPLE,
        Outcome::DryRun => TEAL,
        _ => GREEN,
    }
}

pub(super) fn bar(percent: u16, width: usize, color: Color) -> Span<'static> {
    let fill = (width * usize::from(percent.min(100)) + 50) / 100;
    Span::styled(
        format!("{}{}", "━".repeat(fill), "─".repeat(width - fill)),
        style(color),
    )
}

pub(super) fn elapsed(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}
