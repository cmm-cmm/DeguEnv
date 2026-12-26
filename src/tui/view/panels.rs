use super::{
    Metric, about, active_job, command_for, command_line, counts, log_entries, metrics, render_log,
    spinner,
    theme::{
        AMBER, BORDER, DIM, GREEN, MUTED, PURPLE, RAISED, RED, SELECTED, TEAL, TEXT, bar, elapsed,
        emph, indeterminate_bar, outcome_color, panel, span, stage, status, strong, style,
    },
    title,
};
use crate::{
    engine::DiagnosticReport,
    model::Language,
    process::redact,
    state::{Outcome, Session},
    tui::{Dashboard, Panel, Section, outcome_text},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Cell, Paragraph, Row, Table, Wrap},
};

pub(super) fn draw_panel(
    frame: &mut Frame,
    ui: &Dashboard,
    panel: &Panel,
    area: Rect,
) -> (usize, Vec<Rect>) {
    let language = ui.appearance().language;
    let [heading, tabs, body, footer] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Min(4),
        Constraint::Length(if area.height >= 20 { 2 } else { 1 }),
    ])
    .areas(area);
    let (label, context, options, help): (&str, Option<&str>, Vec<&str>, &str) = match panel {
        Panel::Settings | Panel::Docker => unreachable!("Settings and Docker have their own views"),
        Panel::About => (
            Section::About.label(language),
            None,
            vec![],
            if ui.update.available().is_some() && ui.update.blocker.is_none() {
                language.text("U cập nhật · R kiểm tra lại", "U update · R check again")
            } else {
                language.text("R kiểm tra bản mới", "R check for updates")
            },
        ),
        Panel::Info => {
            let mut opts = vec![
                language.text("Tổng quan", "Overview"),
                language.text("Lệnh", "Commands"),
                language.text("Môi trường", "Environment"),
                language.text("Nhật ký tác vụ", "Journal"),
            ];
            if ui.focused().is_some_and(|tool| tool.php.is_some()) {
                opts.push("PHP Runtime");
            }
            let has_running = ui
                .tool_transactions
                .iter()
                .any(|tx| tx.status == Outcome::Running);
            let help_text = if has_running && ui.task.is_none() {
                language.text(
                    "← → đổi tab · M major · L level · N ignore · +/- ưu tiên · R khôi phục",
                    "← → tab · M major · L level · N ignore · +/- priority · R recover",
                )
            } else {
                language.text(
                    "← → đổi tab · M major · L level · N ignore · +/- ưu tiên · D log · Y chẩn đoán",
                    "← → tab · M major · L level · N ignore · +/- priority · D logs · Y diagnose",
                )
            };
            (
                language.text("Chi tiết công cụ", "Tool details"),
                ui.focused().map(|tool| tool.name.as_str()),
                opts,
                help_text,
            )
        }
        Panel::Jobs => (
            language.text("Tác vụ cập nhật", "Update jobs"),
            None,
            vec!["Worker", language.text("Hàng đợi", "Queue")],
            language.text(
                "Tab đổi màn · Enter mở log · +/- worker · Space tạm dừng · C dừng",
                "Tab switch · Enter open log · +/- workers · Space pause · C stop",
            ),
        ),
        Panel::History {
            selected_session, ..
        } => (
            language.text("Lịch sử", "History"),
            None,
            vec![],
            if selected_session.is_some() {
                language.text(
                    "↑ ↓ cuộn · Esc về danh sách phiên",
                    "↑ ↓ scroll · Esc back to runs",
                )
            } else {
                language.text(
                    "↑ ↓ chọn phiên · Enter xem chi tiết · R làm mới",
                    "↑ ↓ select run · Enter inspect · R refresh",
                )
            },
        ),
        Panel::Review { title, items, .. } => (
            title,
            None,
            vec![],
            if items.is_empty() {
                language.text("↑ ↓ cuộn", "↑ ↓ scroll")
            } else {
                language.text(
                    "↑ ↓ chọn · Space bật/tắt · A tất cả · Enter thực hiện",
                    "↑ ↓ move · Space toggle · A all · Enter execute",
                )
            },
        ),
        Panel::Diagnose { tool_name, .. } => (
            language.text("Chẩn đoán công cụ", "Tool diagnostics"),
            Some(tool_name.as_str()),
            vec![],
            language.text(
                "↑ ↓ cuộn · R chạy lại chẩn đoán",
                "↑ ↓ scroll · R re-run diagnostics",
            ),
        ),
        Panel::SaveGroup { .. } => (
            language.text("Lưu nhóm công cụ", "Save tool group"),
            None,
            vec![],
            language.text(
                "Nhập tên nhóm · Enter lưu · Esc hủy",
                "Type group name · Enter save · Esc cancel",
            ),
        ),
        Panel::Logs => (
            language.text("Nhật ký", "Log"),
            ui.filter_logs
                .then(|| ui.focused().map(|tool| tool.name.as_str()))
                .flatten(),
            vec![],
            language.text(
                "↑ ↓ cuộn  ·  End về cuối  ·  F lọc theo công cụ",
                "↑ ↓ scroll  ·  End to latest  ·  F filter by tool",
            ),
        ),
        Panel::Help => (
            language.text("Phím tắt", "Keyboard shortcuts"),
            None,
            vec![],
            language.text("↑ ↓ cuộn", "↑ ↓ scroll"),
        ),
    };
    title(frame, heading, label, context, ui);
    let mut clickable_tabs = Vec::new();
    if !options.is_empty() {
        let mut x = tabs.x;
        let parts = options
            .iter()
            .enumerate()
            .flat_map(|(index, option)| {
                let color = if ui.tab == index { TEAL } else { MUTED };
                let label = format!(" {} {option} ", index + 1);
                let width = (label.chars().count() as u16).min(tabs.right().saturating_sub(x));
                clickable_tabs.push(Rect { x, width, ..tabs });
                x = x.saturating_add(width).saturating_add(1);
                [
                    Span::styled(
                        label,
                        strong(color).bg(if ui.tab == index { SELECTED } else { RAISED }),
                    ),
                    span(DIM, " "),
                ]
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(Line::from(parts)), tabs);
    }
    let scroll_max = match panel {
        Panel::Settings | Panel::Docker => unreachable!("Settings and Docker have their own views"),
        Panel::About => text_panel(
            frame,
            body,
            "DeguEnv",
            about::lines(ui, body.height),
            ui.scroll,
        ),
        Panel::Info => info(frame, body, ui),
        Panel::Jobs => jobs(frame, body, ui),
        Panel::History {
            sessions,
            selected_session,
            cursor,
        } => history_view(
            frame,
            body,
            sessions,
            *selected_session,
            *cursor,
            ui.scroll,
            language,
        ),
        Panel::Review {
            notes,
            items,
            enabled,
            cursor,
            ..
        } => {
            let mut lines = Vec::new();
            lines.extend(
                notes
                    .iter()
                    .map(|note| Line::from(span(MUTED, redact(note)))),
            );
            if !notes.is_empty() && !items.is_empty() {
                lines.push(Line::default());
            }
            let enabled_count = enabled.iter().filter(|flag| **flag).count();
            if !items.is_empty() {
                lines.push(Line::from(vec![emph(
                    TEAL,
                    format!(
                        "{} {enabled_count}/{}",
                        language.text("Đã chọn thực thi:", "Selected to execute:"),
                        items.len()
                    ),
                )]));
                lines.push(Line::default());
            }
            for (idx, item) in items.iter().enumerate() {
                let checked = enabled.get(idx).copied().unwrap_or(true);
                let active = idx == *cursor;
                let marker = if active { "▸ " } else { "  " };
                let box_str = if checked { "[✓] " } else { "[ ] " };
                let mut row = vec![
                    emph(if active { TEAL } else { DIM }, marker),
                    emph(if checked { TEAL } else { DIM }, box_str),
                    emph(if checked { TEXT } else { MUTED }, redact(&item.tool.name)),
                    span(
                        MUTED,
                        format!(
                            "  {} → {}",
                            item.tool.current,
                            item.target
                                .as_deref()
                                .unwrap_or(language.text("tự kiểm tra", "self-check"))
                        ),
                    ),
                ];
                match item.change {
                    "major" => row.push(emph(RED, "  [! MAJOR]")),
                    "minor" => row.push(emph(TEAL, "  [minor]")),
                    "patch" | "revision" => row.push(emph(GREEN, "  [patch]")),
                    "repair" => row.push(emph(
                        GREEN,
                        language.text("  [bổ sung cấu hình]", "  [repair]"),
                    )),
                    "downgrade" | "backup" => row.push(emph(AMBER, "  [rollback]")),
                    "unknown" => row.push(emph(AMBER, "  [?]")),
                    _ => {}
                }
                if item.tool.metadata_stale {
                    row.push(emph(AMBER, "  [~ cache]"));
                }
                if item.rollback_available {
                    row.push(span(DIM, "  · rollback OK"));
                }
                lines.push(Line::from(row));
                for command in item.repair.iter().chain([&item.command]) {
                    lines.push(Line::from(vec![
                        span(DIM, "      "),
                        span(
                            if checked { TEAL } else { DIM },
                            command_line(command, language),
                        ),
                    ]));
                }
                lines.push(Line::default());
            }
            text_panel(
                frame,
                body,
                if items.is_empty() {
                    language.text("Trạng thái", "Status")
                } else {
                    language.text("Kế hoạch thực thi", "Execution plan")
                },
                lines,
                ui.scroll,
            )
        }
        Panel::Diagnose { report, .. } => diagnose_view(frame, body, report.as_deref(), ui),
        Panel::SaveGroup { name } => text_panel(
            frame,
            body,
            language.text(
                "Tạo nhóm mới từ các mục đã chọn",
                "Create group from selection",
            ),
            vec![
                Line::from(span(
                    MUTED,
                    format!(
                        "{} {}",
                        language.text("Số công cụ đã chọn:", "Selected tools:"),
                        ui.selected.len()
                    ),
                )),
                Line::default(),
                Line::from(vec![
                    emph(TEAL, language.text("Tên nhóm: ", "Group name: ")),
                    emph(TEXT, format!("{name}▏")),
                ]),
                Line::default(),
                Line::from(span(
                    DIM,
                    language.text(
                        "Nhấn Enter để lưu nhóm vào cấu hình, hoặc Esc để hủy.",
                        "Press Enter to save group to configuration, or Esc to cancel.",
                    ),
                )),
            ],
            0,
        ),
        Panel::Logs => {
            let block = super::theme::panel(
                language.text("Sự kiện trong phiên", "Session events"),
                BORDER,
            );
            let content = block.inner(body);
            frame.render_widget(block, body);
            let entries = log_entries(ui, None);
            render_log(frame, content, &entries, ui.scroll, language);
            entries.len().saturating_sub(content.height as usize)
        }
        Panel::Help => text_panel(
            frame,
            body,
            language.text("Điều khiển", "Controls"),
            help_lines(ui.appearance().language),
            ui.scroll,
        ),
    };
    if footer.height >= 2 {
        let [sep, bar] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(footer);
        frame.render_widget(
            Paragraph::new("─".repeat(usize::from(sep.width))).style(style(BORDER)),
            sep,
        );
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                emph(TEAL, " Esc "),
                span(TEXT, language.text("Quay lại", "Back")),
                emph(TEAL, "   Q "),
                span(TEXT, language.text("Thoát", "Quit")),
                span(MUTED, format!("   {help}")),
            ])),
            bar,
        );
    } else {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                emph(TEAL, " Esc "),
                span(TEXT, language.text("Quay lại", "Back")),
                emph(TEAL, "   Q "),
                span(TEXT, language.text("Thoát", "Quit")),
                span(MUTED, format!("   {help}")),
            ])),
            footer,
        );
    }
    (scroll_max, clickable_tabs)
}

fn info(frame: &mut Frame, area: Rect, ui: &Dashboard) -> usize {
    let language = ui.appearance().language;
    let Some(tool) = ui.focused() else {
        return text_panel(
            frame,
            area,
            language.text("Công cụ", "Tool"),
            vec![Line::from(span(
                MUTED,
                language.text(
                    "Chọn một công cụ trong danh sách.",
                    "Select a tool from the list.",
                ),
            ))],
            0,
        );
    };
    let cards = if area.height >= 9 { 4 } else { 1 };
    let [summary, body] =
        Layout::vertical([Constraint::Length(cards), Constraint::Fill(1)]).areas(area);
    let (label, color) = status(tool.status, ui.appearance().language);
    metrics(
        frame,
        summary,
        &[
            Metric::new(
                language.text("Đang cài", "Installed"),
                redact(&tool.current),
                TEAL,
            ),
            Metric::new(
                language.text("Phiên bản đích", "Target version"),
                redact(tool.target.as_deref().unwrap_or(&tool.latest)),
                AMBER,
            ),
            Metric::new(
                language.text("Nguồn", "Source"),
                redact(&tool.manager),
                PURPLE,
            ),
            Metric::new(language.text("Trạng thái", "Status"), label, color),
        ],
    );
    let (title, lines) = match ui.tab {
        1 => {
            let mut lines = Vec::new();
            if let Some(probe) = &tool.verify {
                heading(
                    &mut lines,
                    language.text("Kiểm tra phiên bản", "Version check"),
                );
                match probe {
                    crate::model::Probe::Command(command) => lines.push(Line::from(span(
                        TEXT,
                        command_line(command, ui.appearance().language),
                    ))),
                    crate::model::Probe::Package { manager, .. } => lines.push(Line::from(span(
                        TEXT,
                        command_line(
                            &crate::inventory::inventory_command(manager),
                            ui.appearance().language,
                        ),
                    ))),
                }
            }
            heading(&mut lines, language.text("Cập nhật", "Updates"));
            lines.push(Line::from(span(
                TEAL,
                command_for(tool, ui.appearance().language).unwrap_or_else(|| {
                    language
                        .text("Không có lệnh đủ điều kiện.", "No eligible update command.")
                        .into()
                }),
            )));
            heading(&mut lines, "Rollback");
            lines.push(Line::from(span(
                MUTED,
                if tool.rollback.is_some() || tool.php.is_some() {
                    language.text(
                        "Có thể mở kế hoạch bằng X khi lịch sử có phiên bản trước.",
                        "Press X to review a rollback when a previous version is available.",
                    )
                } else {
                    language.text(
                        "Nguồn cài chưa hỗ trợ rollback.",
                        "Rollback is unavailable for this source.",
                    )
                },
            )));
            (language.text("Lệnh", "Commands"), lines)
        }
        2 => {
            let mut lines = Vec::new();
            field(
                &mut lines,
                language.text("Nền tảng", "Platform"),
                &format!("{} / {}", std::env::consts::OS, std::env::consts::ARCH),
            );
            field(
                &mut lines,
                language.text("File cấu hình", "Configuration file"),
                &ui.app.config_file.display().to_string(),
            );
            field(
                &mut lines,
                language.text("Dữ liệu", "Data directory"),
                &ui.app.store.data.display().to_string(),
            );
            field(
                &mut lines,
                language.text("Thư mục log", "Log directory"),
                &ui.log_dir
                    .as_ref()
                    .unwrap_or(&ui.app.store.logs)
                    .display()
                    .to_string(),
            );
            field(
                &mut lines,
                language.text("Timeout quét", "Scan timeout"),
                &format!("{} s", ui.app.config.scan_timeout_seconds),
            );
            (language.text("Môi trường", "Environment"), lines)
        }
        3 => {
            let mut lines = Vec::new();
            if ui.tool_transactions.is_empty() {
                lines.push(Line::from(span(
                    MUTED,
                    language.text(
                        "Chưa có giao dịch nào được ghi nhận cho công cụ này.",
                        "No transactions recorded for this tool yet.",
                    ),
                )));
            } else {
                for tx in &ui.tool_transactions {
                    let time = chrono::DateTime::parse_from_rfc3339(&tx.started_at)
                        .map(|date| date.format("%d/%m %H:%M").to_string())
                        .unwrap_or_else(|_| tx.started_at.clone());
                    lines.push(Line::from(vec![
                        span(DIM, format!("{time}  ")),
                        emph(outcome_color(tx.status), outcome_text(tx.status, language)),
                        span(
                            MUTED,
                            format!(
                                "  {}  {} → {}",
                                tx.action,
                                tx.before,
                                tx.after.as_deref().or(tx.target.as_deref()).unwrap_or("—")
                            ),
                        ),
                    ]));
                    if tx.status == Outcome::Running {
                        lines.push(Line::from(emph(
                            AMBER,
                            language.text(
                                "  ! Tác vụ gián đoạn — nhấn R để khôi phục ngay.",
                                "  ! Interrupted transaction — press R to recover now.",
                            ),
                        )));
                    }
                    if let Some(error) = &tx.error {
                        lines.push(Line::from(span(RED, format!("  {}", redact(error)))));
                    }
                }
            }
            (language.text("Nhật ký tác vụ", "Journal"), lines)
        }
        4 if tool.php.is_some() => {
            let php = tool.php.as_ref().unwrap();
            let mut lines = Vec::new();
            field(
                &mut lines,
                "Build / ABI",
                &format!(
                    "PHP {} · {} · {} · {} · PHP API {} · Zend API {}",
                    php.build.version,
                    php.build.thread_safety,
                    php.build.architecture,
                    php.build.compiler,
                    php.build.api,
                    php.build.zend_api
                ),
            );
            field(
                &mut lines,
                language.text("Thư mục runtime", "Runtime directory"),
                &php.directory.display().to_string(),
            );
            field(&mut lines, "php.ini", &php.ini.display().to_string());
            if !php.repair.is_empty() {
                field(
                    &mut lines,
                    language.text("Sẽ bổ sung khi cập nhật", "Added by an update"),
                    &php.repair.join(", "),
                );
            }
            if let Some(release) = &php.release {
                field(
                    &mut lines,
                    language.text("Gói phát hành", "Release package"),
                    &format!("{} ({})", release.package_version, release.url),
                );
            }
            heading(
                &mut lines,
                &format!(
                    "{} ({})",
                    language.text("Extension đã nạp", "Loaded modules"),
                    php.modules.len()
                ),
            );
            lines.push(Line::from(span(TEXT, php.modules.join(", "))));
            if !php.zend_modules.is_empty() {
                heading(&mut lines, "Zend Extensions");
                lines.push(Line::from(span(TEAL, php.zend_modules.join(", "))));
            }
            ("PHP Runtime", lines)
        }
        _ => {
            let mut lines = Vec::new();
            field(
                &mut lines,
                language.text("Định danh", "Identifier"),
                &format!("{}  ·  {}", tool.id, tool.group),
            );
            field(
                &mut lines,
                language.text("Trạng thái", "Status"),
                &tool.detail,
            );
            field(
                &mut lines,
                "Executable",
                &tool
                    .path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| {
                        language
                            .text("Đọc từ inventory", "Read from package inventory")
                            .into()
                    }),
            );
            field(
                &mut lines,
                language.text("Tài nguyên khóa", "Resource lock"),
                &tool.resource,
            );
            let policy = ui.app.config.policy(&tool.id);
            let level_text = match policy.level {
                Some(crate::model::Level::Patch) => "Patch",
                Some(crate::model::Level::Minor) => "Minor",
                Some(crate::model::Level::Major) => "Major",
                None => language.text("Mặc định", "Default"),
            };
            field(
                &mut lines,
                language.text("Chính sách phiên bản", "Version policy"),
                &format!(
                    "sameMajor: {}  ·  level: {level_text}  ·  {} {}  ·  ignored: {}",
                    if policy.same_major == Some(true) {
                        language.text("Bật", "On")
                    } else {
                        language.text("Tắt", "Off")
                    },
                    language.text("Ưu tiên", "Priority"),
                    tool.priority,
                    if policy.ignored_versions.is_empty() {
                        "—".into()
                    } else {
                        policy.ignored_versions.join(", ")
                    }
                ),
            );
            lines.push(Line::from(span(
                TEAL,
                language.text(
                    "  Phím nhanh: M bật/tắt sameMajor · L đổi level · N bỏ qua bản mới nhất · +/- đổi ưu tiên",
                    "  Shortcuts: M toggle sameMajor · L cycle level · N ignore latest · +/- priority",
                ),
            )));
            if tool.metadata_stale {
                field(
                    &mut lines,
                    "Metadata",
                    language.text(
                        "Đang dùng dữ liệu cache cũ.",
                        "Using older cached metadata.",
                    ),
                );
            }
            (language.text("Tổng quan", "Overview"), lines)
        }
    };
    text_panel(frame, body, title, lines, ui.scroll)
}

fn heading(lines: &mut Vec<Line<'static>>, name: &str) {
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    lines.push(Line::from(emph(PURPLE, name)));
}

fn field(lines: &mut Vec<Line<'static>>, key: &str, value: &str) {
    heading(lines, key);
    lines.push(Line::from(span(TEXT, redact(value))));
}

fn text_panel(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    lines: Vec<Line<'static>>,
    scroll: usize,
) -> usize {
    let block = panel(title, BORDER);
    let content = block.inner(area);
    frame.render_widget(block, area);
    if content.is_empty() {
        return 0;
    }
    let width = usize::from(content.width);
    let rows: usize = lines
        .iter()
        .map(|line| line.width().max(1).div_ceil(width))
        .sum();
    let limit = rows
        .saturating_sub(usize::from(content.height))
        .min(u16::MAX as usize);
    let offset = scroll.min(limit) as u16;
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((offset, 0)),
        content,
    );
    limit
}

fn jobs(frame: &mut Frame, area: Rect, ui: &Dashboard) -> usize {
    let language = ui.appearance().language;
    let counts = counts(&ui.jobs);
    let [summary, content] = Layout::vertical([
        Constraint::Length(if area.height >= 10 { 4 } else { 1 }),
        Constraint::Fill(1),
    ])
    .areas(area);
    metrics(
        frame,
        summary,
        &[
            Metric::new(
                language.text("Đang chạy", "Active"),
                format!("{}/{}", counts.active, ui.worker_limit()),
                PURPLE,
            ),
            Metric::new(
                language.text("Trong hàng đợi", "Queued"),
                counts.queued,
                AMBER,
            ),
            Metric::new(language.text("Hoàn tất", "Completed"), counts.done, GREEN),
            Metric::new(language.text("Lỗi", "Errors"), counts.failed, RED),
        ],
    );
    if ui.tab == 1 {
        return queue(frame, content, ui);
    }
    let columns = if content.width >= 82 { 2 } else { 1 };
    let card_height = if content.height >= 8 { 4 } else { 3 };
    let capacity = usize::from((content.height / card_height).max(1)) * columns;
    let chosen = ui.scroll.min(ui.worker_limit().saturating_sub(1));
    let start = chosen / capacity * capacity;
    let visible = (ui.worker_limit() - start).min(capacity);
    for row in 0..visible.div_ceil(columns) {
        let y = content.y + row as u16 * card_height;
        let row_area = Rect {
            y,
            height: card_height.min(content.bottom().saturating_sub(y)),
            ..content
        };
        let cards = Layout::horizontal((0..columns).map(|_| Constraint::Fill(1)))
            .spacing(1)
            .split(row_area);
        for (column, rect) in cards.iter().enumerate() {
            let slot = start + row * columns + column;
            if slot >= ui.worker_limit() {
                break;
            }
            let job = active_job(ui, slot);
            let block = panel(
                format!(
                    "{} W{:02}  {}",
                    if slot == chosen { "▸" } else { "·" },
                    slot + 1,
                    job.map_or_else(
                        || language.text("Rảnh", "Idle").into(),
                        |job| redact(&job.name)
                    )
                ),
                if slot == chosen {
                    TEAL
                } else if job.is_some() {
                    PURPLE
                } else {
                    BORDER
                },
            );
            let body = block.inner(*rect);
            frame.render_widget(block, *rect);
            let lines = if let Some(job) = job {
                let mut detail = vec![
                    emph(TEAL, format!("{} ", spinner(ui))),
                    emph(PURPLE, stage(&job.stage, ui.appearance().language)),
                    span(
                        MUTED,
                        format!("   {}   {}", job.manager, elapsed(job.elapsed())),
                    ),
                ];
                if let Some(percent) = job.percent {
                    detail.extend([
                        span(MUTED, "   "),
                        bar(percent, 9, TEAL),
                        span(TEAL, format!(" {percent}%")),
                    ]);
                } else {
                    detail.extend([span(MUTED, "   "), indeterminate_bar(ui.tick, 9, PURPLE)]);
                }
                vec![Line::from(detail), Line::from(span(MUTED, &job.output))]
            } else {
                vec![Line::from(span(
                    MUTED,
                    language.text("Đang chờ tác vụ", "Waiting for a job"),
                ))]
            };
            frame.render_widget(Paragraph::new(lines), body);
        }
    }
    ui.worker_limit().saturating_sub(1)
}

fn queue(frame: &mut Frame, area: Rect, ui: &Dashboard) -> usize {
    let language = ui.appearance().language;
    let block = panel(language.text("Hàng đợi của phiên", "Session queue"), BORDER);
    let content = block.inner(area);
    frame.render_widget(block, area);
    if ui.jobs.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(span(
                MUTED,
                language.text(
                    "Chọn công cụ để bắt đầu một phiên cập nhật.",
                    "Select tools to start an update run.",
                ),
            ))),
            content,
        );
        return 0;
    }
    let capacity = content.height.saturating_sub(1) as usize;
    let offset = ui.scroll.min(ui.jobs.len().saturating_sub(capacity));
    let rows = ui.jobs.iter().skip(offset).take(capacity).map(|job| {
        let (label, color) = job.outcome.map_or(
            (
                stage(&job.stage, ui.appearance().language),
                if job.active() { PURPLE } else { MUTED },
            ),
            |outcome| {
                (
                    outcome_text(outcome, ui.appearance().language),
                    outcome_color(outcome),
                )
            },
        );
        Row::new(vec![
            Cell::from(redact(&job.name)),
            Cell::from(redact(&job.version)).style(style(MUTED)),
            Cell::from(redact(&job.manager)).style(style(PURPLE)),
            Cell::from(label).style(strong(color)),
        ])
    });
    frame.render_widget(
        Table::new(
            rows,
            [
                Constraint::Fill(1),
                Constraint::Length(20),
                Constraint::Length(11),
                Constraint::Length(14),
            ],
        )
        .column_spacing(1)
        .header(
            Row::new([
                language.text("Công cụ", "Tool"),
                language.text("Phiên bản", "Version"),
                language.text("Nguồn", "Source"),
                language.text("Trạng thái", "Status"),
            ])
            .style(strong(MUTED)),
        ),
        content,
    );
    ui.jobs.len().saturating_sub(capacity)
}

fn history_view(
    frame: &mut Frame,
    area: Rect,
    history: &[Session],
    selected_session: Option<usize>,
    cursor: usize,
    scroll: usize,
    language: Language,
) -> usize {
    if let Some(session) = selected_session.and_then(|idx| history.get(idx)) {
        let mut lines = Vec::new();
        let time = chrono::DateTime::parse_from_rfc3339(&session.started_at)
            .map(|date| date.format("%d/%m/%Y %H:%M:%S").to_string())
            .unwrap_or_else(|_| session.started_at.clone());
        lines.push(Line::from(vec![
            emph(TEAL, time),
            span(MUTED, format!("  ·  {}  ·  ", session.kind)),
            emph(
                outcome_color(session.status),
                outcome_text(session.status, language),
            ),
        ]));
        if session.demo || session.dry_run {
            lines.push(Line::from(span(
                AMBER,
                format!(
                    "{}{}",
                    if session.demo { "DEMO " } else { "" },
                    if session.dry_run { "DRY-RUN" } else { "" }
                ),
            )));
        }
        lines.push(Line::from(span(
            DIM,
            format!("Log: {}", redact(&session.log_dir)),
        )));
        lines.push(Line::default());
        for entry in &session.tools {
            lines.push(Line::from(vec![
                emph(
                    outcome_color(entry.status),
                    format!("{:<12}", outcome_text(entry.status, language)),
                ),
                emph(TEXT, format!(" {} ", redact(&entry.tool_id))),
                span(
                    MUTED,
                    format!(
                        " {} → {}  ({})",
                        entry.before,
                        entry
                            .after
                            .as_deref()
                            .or(entry.target.as_deref())
                            .unwrap_or("—"),
                        entry.manager
                    ),
                ),
            ]));
            if let Some(error) = &entry.error {
                lines.push(Line::from(span(RED, format!("  ! {}", redact(error)))));
            }
        }
        return text_panel(
            frame,
            area,
            language.text("Chi tiết phiên", "Run details"),
            lines,
            scroll,
        );
    }
    let block = panel(language.text("Các phiên đã lưu", "Saved runs"), BORDER);
    let content = block.inner(area);
    frame.render_widget(block, area);
    if history.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(span(
                MUTED,
                language.text("Chưa có phiên cập nhật.", "No update runs yet."),
            ))),
            content,
        );
        return 0;
    }
    let capacity = content.height.saturating_sub(1).max(1) as usize;
    let offset = cursor
        .saturating_sub(capacity.saturating_sub(1))
        .min(history.len().saturating_sub(capacity));
    let rows = history
        .iter()
        .enumerate()
        .skip(offset)
        .take(capacity)
        .map(|(index, session)| {
            let time = chrono::DateTime::parse_from_rfc3339(&session.started_at)
                .map(|date| date.format("%d/%m/%Y %H:%M").to_string())
                .unwrap_or_else(|_| session.started_at.clone());
            let mut kind = match session.kind.as_str() {
                "rollback" => "Rollback".to_owned(),
                "fix" => language.text("Sửa cập nhật", "Repair").to_owned(),
                "resume" => language.text("Tiếp tục", "Resume").to_owned(),
                "self-update" => language
                    .text("Cập nhật DeguEnv", "Update DeguEnv")
                    .to_owned(),
                _ => language.text("Cập nhật", "Updates").to_owned(),
            };
            if session.demo {
                kind.push_str(" [DEMO]");
            }
            if session.dry_run {
                kind.push_str(" [DRY]");
            }
            let marker = if index == cursor { "▸ " } else { "  " };
            let row = Row::new(vec![
                Cell::from(format!("{marker}{time}")),
                Cell::from(kind),
                Cell::from(session.tools.len().to_string()),
                Cell::from(outcome_text(session.status, language))
                    .style(strong(outcome_color(session.status))),
            ]);
            if index == cursor {
                row.style(Style::default().bg(SELECTED).add_modifier(Modifier::BOLD))
            } else {
                row
            }
        });
    frame.render_widget(
        Table::new(
            rows,
            [
                Constraint::Length(20),
                Constraint::Fill(1),
                Constraint::Length(8),
                Constraint::Length(16),
            ],
        )
        .column_spacing(1)
        .header(
            Row::new([
                language.text("Thời gian", "Time"),
                language.text("Thao tác", "Action"),
                language.text("Tác vụ", "Jobs"),
                language.text("Kết quả", "Result"),
            ])
            .style(strong(MUTED)),
        ),
        content,
    );
    history.len().saturating_sub(1)
}

fn diagnose_view(
    frame: &mut Frame,
    area: Rect,
    report: Option<&DiagnosticReport>,
    ui: &Dashboard,
) -> usize {
    let language = ui.appearance().language;
    let Some(report) = report else {
        return text_panel(
            frame,
            area,
            language.text("Chẩn đoán", "Diagnostics"),
            vec![Line::from(emph(
                TEAL,
                format!(
                    "{} {}",
                    spinner(ui),
                    language.text(
                        "Đang kiểm tra PATH, phiên bản và quyền ghi thư mục…",
                        "Checking PATH, executables, versions, and write permissions…"
                    )
                ),
            ))],
            0,
        );
    };
    let mut lines = Vec::new();
    heading(
        &mut lines,
        language.text("Ứng viên trong PATH", "PATH candidates"),
    );
    if report.candidates.is_empty() {
        lines.push(Line::from(span(
            MUTED,
            language.text(
                "Không tìm thấy executable trực tiếp trong PATH.",
                "No direct executable found in PATH.",
            ),
        )));
    } else {
        for candidate in &report.candidates {
            let badge = if candidate.active {
                emph(GREEN, "ACTIVE   ")
            } else {
                emph(AMBER, "SHADOWED ")
            };
            let ver = candidate.version.as_deref().unwrap_or("—");
            lines.push(Line::from(vec![
                badge,
                span(TEXT, redact(&candidate.path.display().to_string())),
                span(TEAL, format!("  ({ver})")),
            ]));
            if let Some(real) = &candidate.real_path
                && real != &candidate.path
            {
                lines.push(Line::from(span(
                    DIM,
                    format!("         → {}", redact(&real.display().to_string())),
                )));
            }
        }
    }
    heading(
        &mut lines,
        language.text(
            "Thư mục cài đặt & quyền ghi",
            "Install directory & permissions",
        ),
    );
    if let Some(dir) = &report.install_directory {
        let perm = match report.directory_writable {
            Some(true) => emph(GREEN, language.text("CÓ QUYỀN GHI", "WRITABLE")),
            Some(false) => emph(RED, language.text("KHÔNG GHI ĐƯỢC", "DENIED")),
            None => emph(MUTED, "UNKNOWN"),
        };
        lines.push(Line::from(vec![
            perm,
            span(TEXT, format!("  {}", redact(&dir.display().to_string()))),
        ]));
    } else {
        lines.push(Line::from(span(
            MUTED,
            language.text("Đọc từ inventory gói.", "Resolved from package inventory."),
        )));
    }
    heading(&mut lines, language.text("Nhận định & gợi ý", "Findings"));
    if report.findings.is_empty() {
        lines.push(Line::from(emph(
            GREEN,
            language.text("✓ Không phát hiện bất thường nào.", "✓ No issues detected."),
        )));
    } else {
        for finding in &report.findings {
            let color = match finding.severity {
                "error" => RED,
                "warning" => AMBER,
                _ => TEAL,
            };
            lines.push(Line::from(vec![
                emph(color, format!("[{}] ", finding.severity.to_uppercase())),
                emph(TEXT, redact(&finding.title)),
            ]));
            if !finding.detail.is_empty() {
                lines.push(Line::from(span(
                    MUTED,
                    format!("  {}", redact(&finding.detail)),
                )));
            }
        }
    }
    text_panel(
        frame,
        area,
        language.text("Kết quả chẩn đoán", "Diagnostic report"),
        lines,
        ui.scroll,
    )
}

fn help_lines(language: Language) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (title, shortcuts) in [
        (
            language.text("Danh sách", "Tool list"),
            &[
                (
                    "↑ ↓ / PgUp PgDn",
                    language.text("Di chuyển và cuộn danh sách", "Move and scroll the list"),
                ),
                (
                    "/ · V · O · g · G · Z",
                    language.text(
                        "Tìm kiếm, lọc, sắp xếp, đổi nhóm, lưu nhóm mới (Shift+G), đổi danh mục",
                        "Search, filter, sort, switch group, save group (Shift+G), toggle catalog",
                    ),
                ),
                (
                    "Space · Ctrl+A",
                    language.text(
                        "Chọn mục đang trỏ hoặc các mục trong bộ lọc",
                        "Select the focused tool or all filtered tools",
                    ),
                ),
            ][..],
        ),
        (
            language.text("Cập nhật & Bảo trì", "Updates & Maintenance"),
            &[
                (
                    "U · N · A · P",
                    language.text(
                        "Cập nhật mục trỏ, mục chọn, tất cả hoặc xem trước kế hoạch",
                        "Update focused, selected, all, or preview execution plan",
                    ),
                ),
                (
                    "B · T · E · X · Y",
                    language.text(
                        "Tiếp tục, thử lại lỗi, sửa cập nhật, rollback hoặc chẩn đoán",
                        "Resume, retry failed, repair, rollback, or diagnose tool",
                    ),
                ),
                (
                    "R · r · + / -",
                    language.text(
                        "Quét mới, quét cache, hoặc đổi số worker song song (1–16)",
                        "Refresh metadata, cached rescan, or adjust live workers (1–16)",
                    ),
                ),
                (
                    "F2 · C",
                    language.text(
                        "Mở Tác vụ hoặc dừng phiên đang chạy tại đó",
                        "Open Jobs or stop the active run from there",
                    ),
                ),
            ][..],
        ),
        (
            "Docker (F5)",
            &[
                (
                    "U · N · A",
                    language.text(
                        "Cập nhật container đang trỏ, các container đã chọn hoặc mọi container có bản mới (hỏi xác nhận trước)",
                        "Update the focused, selected, or every container with a newer image (asks first)",
                    ),
                ),
                (
                    "R · C",
                    language.text(
                        "Kiểm tra lại registry, hoặc dừng lượt cập nhật (container đang dở được khôi phục)",
                        "Check registries again, or stop the run (the container in progress is restored)",
                    ),
                ),
            ][..],
        ),
        (
            language.text("Giới thiệu (F6)", "About (F6)"),
            &[(
                "U · R",
                language.text(
                    "Cập nhật chính DeguEnv (hỏi xác nhận trước), hoặc kiểm tra bản mới",
                    "Update DeguEnv itself (asks first), or check for a new version",
                ),
            )][..],
        ),
        (
            language.text("Điều hướng", "Navigation"),
            &[
                (
                    "F1–F6",
                    language.text(
                        "Công cụ / Tác vụ / Lịch sử / Cài đặt / Docker / Giới thiệu",
                        "Tools / Jobs / History / Settings / Docker / About",
                    ),
                ),
                (
                    "W · H · S · C",
                    language.text(
                        "Từ Công cụ: mở Tác vụ, Lịch sử, Cài đặt hoặc Docker",
                        "From Tools: open Jobs, History, Settings, or Docker",
                    ),
                ),
                (
                    "I · D",
                    language.text("Mở chi tiết hoặc nhật ký", "Open details or logs"),
                ),
                (
                    "Ctrl+T",
                    language.text(
                        "Đổi nhanh giữa 5 giao diện (Obsidian / Sáng / Midnight / Forest / Warm Dark)",
                        "Quick-cycle 5 themes (Obsidian / Light / Midnight / Forest / Warm Dark)",
                    ),
                ),
                (
                    "Tab · ← → · Enter",
                    language.text(
                        "Đổi vùng, chọn và thực hiện nút",
                        "Move focus and activate buttons",
                    ),
                ),
                (
                    "F",
                    language.text(
                        "Lọc nhật ký theo công cụ đang trỏ",
                        "Filter logs by the focused tool",
                    ),
                ),
                ("Q", language.text("Thoát ứng dụng", "Exit the application")),
            ][..],
        ),
    ] {
        heading(&mut lines, title);
        for (keys, description) in shortcuts {
            lines.push(Line::from(vec![
                emph(TEAL, format!("{keys:<21}")),
                span(TEXT, *description),
            ]));
        }
    }
    lines
}
