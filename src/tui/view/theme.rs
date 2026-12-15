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

pub(super) const BG: Color = Color::Rgb(10, 12, 16); // Deep obsidian canvas #0A0C10
pub(super) const SURFACE: Color = Color::Rgb(15, 18, 24); // Calm dark panel #0F1218
pub(super) const RAISED: Color = Color::Rgb(23, 28, 37); // Subtle header & pill #171C25
pub(super) const SELECTED: Color = Color::Rgb(21, 44, 58); // Crisp cyan-tinted focus #152C3A
pub(super) const BORDER: Color = Color::Rgb(48, 56, 70); // Quiet hairline border #303846
pub(super) const TEXT: Color = Color::Rgb(224, 230, 238); // Crisp off-white #E0E6EE
pub(super) const MUTED: Color = Color::Rgb(130, 142, 160); // Secondary slate #828EA0
pub(super) const DIM: Color = Color::Rgb(86, 96, 112); // Subtle dim slate #566070
pub(super) const TEAL: Color = Color::Rgb(56, 198, 232); // Refined DeguEnv Cyan #38C6E8
pub(super) const PURPLE: Color = Color::Rgb(175, 152, 240);
pub(super) const GREEN: Color = Color::Rgb(86, 204, 140);
pub(super) const AMBER: Color = Color::Rgb(242, 153, 74); // Refined DeguEnv Orange #F2994A
pub(super) const RED: Color = Color::Rgb(240, 113, 132);
pub(super) const ALTERNATE: Color = Color::Rgb(18, 22, 29); // Subtle zebra row #12161D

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
        "native" => "›",
        "winget" | "scoop" | "choco" => "▪",
        "npm" | "pnpm" | "volta" | "fnm" | "nvm" => "▫",
        "uv" | "pipx" | "pyenv" | "pymanager" => "◦",
        "cargo" | "rustup" => "*",
        "dotnet" => "+",
        "brew" => "~",
        "php-portable" | "composer" => "#",
        "custom" => "@",
        "system" => "•",
        _ => "·",
    }
}

pub(super) fn status(status: Status, language: Language) -> (&'static str, Color) {
    match status {
        Status::Outdated => (language.text("↑ Có bản mới", "↑ Update"), AMBER),
        Status::Current => (language.text("✓ Hiện hành", "✓ Current"), GREEN),
        Status::Ready => (language.text("• Tự kiểm tra", "• Self-check"), TEAL),
        Status::Missing => (language.text("◦ Chưa cài", "◦ Not installed"), DIM),
        Status::Managed => (language.text("› Nguồn riêng", "› Managed"), MUTED),
        Status::Held => (language.text("= Đang giữ", "= Held"), PURPLE),
        Status::CheckFailed => (language.text("× Lỗi kiểm tra", "× Check failed"), RED),
        Status::UpdateFailed => (language.text("× Lỗi cập nhật", "× Update failed"), RED),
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
        "elevate" => language.text("Nâng quyền UAC", "Elevate UAC"),
        "prepare" => language.text("Chuẩn bị", "Prepare"),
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
