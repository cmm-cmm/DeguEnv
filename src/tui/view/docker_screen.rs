//! The Docker tab: containers, the registry check, and safe updates.

use super::{
    spinner,
    theme::{
        ALTERNATE, AMBER, BORDER, DIM, GREEN, MUTED, PURPLE, RAISED, RED, SELECTED, SURFACE, TEAL,
        TEXT, bar, elapsed, emph, panel, span, strong, style,
    },
    title,
};
use crate::{
    docker::{Check, Container, Method, short_digest, short_image},
    model::Language,
    process::redact,
    tui::{Dashboard, docker_tab::Outcome},
};
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    text::Line,
    widgets::{Cell, Clear, Paragraph, Row, Table, Wrap},
};

pub(super) fn draw(frame: &mut Frame, ui: &mut Dashboard, area: Rect) {
    let language = ui.appearance().language;
    let t = |vi, en| language.text(vi, en);
    let has_log = !ui.docker.logs.is_empty() || ui.docker.run.is_some();
    let log_height = match (has_log, area.height) {
        (false, _) => 0,
        (true, h) if h >= 34 => 8,
        (true, h) if h >= 24 => 6,
        (true, _) => 0,
    };
    let footer_height = if area.height >= 20 { 2 } else { 1 };
    let [header, summary, main, log, footer] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Min(4),
        Constraint::Length(log_height),
        Constraint::Length(footer_height),
    ])
    .areas(area);
    let context = match (&ui.docker.server, &ui.docker.error) {
        (_, Some(_)) => t("Không kết nối được Docker", "Docker is not reachable").to_owned(),
        (Some(version), None) => format!("Docker Engine {version}"),
        (None, None) => t("Đang kết nối Docker…", "Connecting to Docker…").to_owned(),
    };
    title(frame, header, "Docker", Some(&context), ui);
    summary_line(frame, summary, ui, language);
    if let Some(error) = ui.docker.error.clone() {
        unavailable(frame, main, &error, language);
    } else {
        let rows = ui.docker.containers.len().max(1) as u16;
        let [table, detail] = if main.width >= 150 {
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(54)])
                .spacing(1)
                .areas(main)
        } else if main.height >= 16 {
            // Containers are few: size the table to its rows and give the
            // rest to the details of the focused container.
            let table_height = (rows + 3).clamp(5, main.height.saturating_sub(8));
            Layout::vertical([Constraint::Length(table_height), Constraint::Fill(1)]).areas(main)
        } else {
            [main, Rect::default()]
        };
        containers(frame, table, ui, language);
        if !detail.is_empty() {
            details(frame, detail, ui, language);
        }
    }
    if !log.is_empty() {
        logs(frame, log, ui, language);
    }
    keys(frame, footer, ui, language);
    if ui.docker.confirm.is_some() {
        confirm(frame, area, ui, language);
    }
}

fn summary_line(frame: &mut Frame, area: Rect, ui: &Dashboard, language: Language) {
    let tab = &ui.docker;
    let (updates, failed, running) = tab.counts();
    let mut parts = vec![span(MUTED, " ")];
    if let Some(run) = &tab.run {
        let width = 16;
        let percent = (run.done * 100 / run.total.max(1)) as u16;
        parts.extend([
            emph(PURPLE, format!("{} ", spinner(ui))),
            emph(
                TEXT,
                format!(
                    "{} {}/{}",
                    language.text("Đang cập nhật", "Updating"),
                    run.done,
                    run.total
                ),
            ),
            span(MUTED, "  "),
            bar(percent, width, PURPLE),
            span(DIM, format!("  {}", elapsed(run.started.elapsed()))),
        ]);
        if let Some(current) = &run.current {
            parts.push(span(MUTED, format!("  ·  {}", redact(current))));
        }
    } else if tab.listing {
        parts.push(emph(
            TEAL,
            format!(
                "{} {}",
                spinner(ui),
                language.text("Đang đọc container…", "Reading containers…")
            ),
        ));
    } else {
        parts.extend([
            emph(TEXT, format!("{} ", tab.containers.len())),
            span(MUTED, "container  "),
            emph(GREEN, format!("▶ {running} ")),
            span(MUTED, language.text("đang chạy  ", "running  ")),
            emph(
                if updates > 0 { AMBER } else { GREEN },
                format!("↑ {updates} "),
            ),
            span(MUTED, language.text("có bản mới  ", "updates  ")),
        ]);
        if failed > 0 {
            parts.extend([
                emph(RED, format!("! {failed} ")),
                span(MUTED, language.text("chưa kiểm tra được  ", "unchecked  ")),
            ]);
        }
        if !tab.selected.is_empty() {
            parts.extend([
                emph(TEAL, format!("✓ {} ", tab.selected.len())),
                span(MUTED, language.text("đã chọn", "selected")),
            ]);
        }
        if tab.checking {
            parts.push(emph(
                TEAL,
                format!(
                    "  {} {}",
                    spinner(ui),
                    language.text("Đang hỏi registry…", "Checking registries…")
                ),
            ));
        }
    }
    if tab.filter != crate::tui::docker_tab::DockerFilter::All {
        parts.push(emph(TEAL, format!("  ·  {}", tab.filter.label(language))));
    }
    if tab.searching || !tab.query.is_empty() {
        parts.push(emph(
            if tab.searching { AMBER } else { TEAL },
            format!(
                "  ·  /{}{}",
                redact(&tab.query),
                if tab.searching { "▏" } else { "" }
            ),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(parts)), area);
}

fn localize_docker(text: &str, language: Language) -> String {
    let clean = redact(text);
    if language != Language::En {
        return clean;
    }
    match clean.as_str() {
        "Docker daemon chưa chạy. Hãy mở Docker Desktop hoặc khởi động dịch vụ Docker." => {
            "Docker daemon is not running. Open Docker Desktop or start the Docker service.".into()
        }
        "Không tìm thấy Docker CLI trong PATH." => "Docker CLI was not found in PATH.".into(),
        "Không có quyền truy cập Docker daemon (thêm tài khoản vào nhóm docker)." => {
            "Permission denied accessing Docker daemon (add your user to the docker group).".into()
        }
        "Registry yêu cầu đăng nhập (docker login)" => {
            "Registry requires authentication (docker login).".into()
        }
        "Container dùng --rm (tự xóa khi dừng); hãy tạo lại thủ công." => {
            "Container uses --rm (auto-removed on stop); recreate it manually.".into()
        }
        "Container do Docker Swarm quản lý; hãy cập nhật service." => {
            "Container is managed by Docker Swarm; update the Swarm service instead.".into()
        }
        "Container do Kubernetes quản lý." => "Container is managed by Kubernetes.".into(),
        "Không biết file compose của dự án này." => {
            "Compose configuration files for this project are unknown.".into()
        }
        _ if clean.starts_with("Không tìm thấy file compose trên máy này: ") => {
            let rest = &clean["Không tìm thấy file compose trên máy này: ".len()..];
            format!("Compose file not found on this machine: {rest}")
        }
        _ if clean.starts_with("DeguEnv chưa tạo lại được container có thiết lập: ") =>
        {
            let rest = &clean["DeguEnv chưa tạo lại được container có thiết lập: ".len()..];
            format!("DeguEnv cannot recreate containers with setting: {rest}")
        }
        _ => clean,
    }
}

fn unavailable(frame: &mut Frame, area: Rect, error: &str, language: Language) {
    let lines = vec![
        Line::from(emph(AMBER, localize_docker(error, language))),
        Line::default(),
        Line::from(span(
            MUTED,
            language.text(
                "DeguEnv dùng Docker CLI trên máy này để đọc container. Hãy cài Docker Desktop hoặc Docker Engine, khởi động nó rồi nhấn R để thử lại.",
                "DeguEnv reads containers through the Docker CLI on this machine. Install Docker Desktop or Docker Engine, start it, then press R to try again.",
            ),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: true })
            .block(panel("Docker", AMBER)),
        area,
    );
}

/// The status cell for a container: last update result first, then the
/// registry check.
pub(super) fn status(
    container: &Container,
    outcome: Option<&Outcome>,
    checking: bool,
    tick: &str,
    language: Language,
) -> (String, ratatui::style::Color) {
    let t = |vi: &str, en: &str| language.text(vi, en).to_owned();
    match outcome {
        Some(Outcome::Running) => {
            return (format!("{tick} {}", t("Đang cập nhật", "Updating")), PURPLE);
        }
        Some(Outcome::Updated(updated)) if updated.unchanged => {
            return (t("✓ Đã là bản mới", "✓ Already newest"), GREEN);
        }
        Some(Outcome::Updated(_)) => return (t("✓ Đã cập nhật", "✓ Updated"), GREEN),
        Some(Outcome::Failed(_)) => return (t("× Lỗi · đã khôi phục", "× Failed · restored"), RED),
        None => {}
    }
    match &container.check {
        Check::Pending if checking => (format!("{tick} {}", t("Đang kiểm tra", "Checking")), TEAL),
        Check::Pending => (t("· Chưa kiểm tra", "· Not checked"), DIM),
        Check::Current => (t("✓ Mới nhất", "✓ Up to date"), GREEN),
        Check::Available { .. } if container.blocker.is_some() => {
            (t("↑ Cập nhật thủ công", "↑ Manual update"), AMBER)
        }
        Check::Available { .. } => (t("↑ Có bản mới", "↑ Update"), AMBER),
        Check::Downloaded => (t("↑ Đã tải, chờ tạo lại", "↑ Pulled, recreate"), AMBER),
        Check::Pinned => (t("= Ghim digest", "= Pinned digest"), PURPLE),
        Check::Local => (t("· Image cục bộ", "· Local image"), MUTED),
        Check::Skipped => (t("– Bỏ qua (label)", "– Skipped (label)"), DIM),
        Check::Failed { .. } => (t("! Kiểm tra sau", "! Check later"), RED),
    }
}

fn containers(frame: &mut Frame, area: Rect, ui: &mut Dashboard, language: Language) {
    let visible_indices = ui.docker.visible();
    let total = visible_indices.len();
    let block = panel(
        language.text("Container", "Containers"),
        if ui.docker.counts().0 > 0 {
            AMBER
        } else {
            TEAL
        },
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if total == 0 {
        let text = if ui.docker.listing {
            language.text("Đang đọc danh sách container…", "Reading containers…")
        } else if !ui.docker.containers.is_empty() {
            language.text(
                "Không có container khớp bộ lọc hiện tại (Esc để xóa lọc).",
                "No containers match the current filter (Esc to clear).",
            )
        } else {
            language.text(
                "Không có container nào trên Docker này.",
                "There are no containers on this Docker engine.",
            )
        };
        frame.render_widget(Paragraph::new(Line::from(span(MUTED, text))), inner);
        return;
    }
    let rows_area = Rect {
        y: inner.y + 1,
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let visible = usize::from(rows_area.height).max(1);
    let tab = &mut ui.docker;
    tab.cursor = tab.cursor.min(total.saturating_sub(1));
    if tab.cursor < tab.offset {
        tab.offset = tab.cursor;
    } else if tab.cursor >= tab.offset + visible {
        tab.offset = tab.cursor + 1 - visible;
    }
    tab.offset = tab.offset.min(total.saturating_sub(visible));
    ui.hits.docker_rows = rows_area;
    let wide = inner.width >= 96;
    let medium = inner.width >= 64;
    let tick = spinner(ui);
    let tab = &ui.docker;
    let header_cells: Vec<&str> = if wide {
        vec![
            "",
            language.text("Tên", "Name"),
            "Image",
            language.text("Nguồn", "Source"),
            language.text("Chạy", "State"),
            language.text("Phiên bản", "Version"),
            language.text("Trạng thái", "Status"),
        ]
    } else if medium {
        vec![
            "",
            language.text("Tên", "Name"),
            "Image",
            language.text("Trạng thái", "Status"),
        ]
    } else {
        vec![
            "",
            language.text("Tên", "Name"),
            language.text("Trạng thái", "Status"),
        ]
    };
    let rows: Vec<Row> = visible_indices
        .iter()
        .enumerate()
        .skip(tab.offset)
        .take(visible)
        .filter_map(|(vis_index, &real_index)| {
            let container = tab.containers.get(real_index)?;
            let focused = vis_index == tab.cursor;
            let selected = tab.selected.contains(&container.id);
            let mark = match (focused, selected, container.updatable()) {
                (_, true, _) => emph(TEAL, if focused { "▸✓" } else { " ✓" }),
                (true, false, _) => emph(TEAL, "▸ "),
                (false, false, true) => span(DIM, " ·"),
                _ => span(DIM, "  "),
            };
            let name = container.name.clone();
            let source = match &container.compose {
                Some(compose) => format!("▪ {}", compose.project),
                None => language.text("– độc lập", "– standalone").to_owned(),
            };
            let (label, color) = status(
                container,
                tab.outcomes.get(&container.name),
                tab.checking,
                tick,
                language,
            );
            let state_color = match container.state.as_str() {
                "running" if container.health.as_deref() == Some("unhealthy") => RED,
                "running" => GREEN,
                "restarting" | "paused" => AMBER,
                _ => DIM,
            };
            let state = match container.health.as_deref() {
                Some("healthy") if container.running() => "running ♥".to_owned(),
                Some("unhealthy") => "unhealthy".to_owned(),
                _ => container.state.clone(),
            };
            let version = container.version.clone().unwrap_or_else(|| "—".into());
            let mut cells = vec![
                Cell::from(Line::from(mark)),
                Cell::from(Line::from(emph(TEXT, redact(&name)))),
            ];
            if wide {
                cells.extend([
                    Cell::from(Line::from(span(MUTED, redact(&container.image)))),
                    Cell::from(Line::from(span(DIM, redact(&source)))),
                    Cell::from(Line::from(span(state_color, state))),
                    Cell::from(Line::from(span(MUTED, version))),
                ]);
            } else if medium {
                cells.push(Cell::from(Line::from(span(
                    MUTED,
                    redact(&container.image),
                ))));
            }
            cells.push(Cell::from(Line::from(emph(color, label))));
            let background = if focused {
                SELECTED
            } else if vis_index % 2 == 1 {
                ALTERNATE
            } else {
                SURFACE
            };
            Some(Row::new(cells).style(style(TEXT).bg(background)))
        })
        .collect();
    let widths: Vec<Constraint> = if wide {
        vec![
            Constraint::Length(2),
            Constraint::Fill(3),
            Constraint::Fill(4),
            Constraint::Fill(3),
            Constraint::Length(10),
            Constraint::Length(10),
            Constraint::Length(22),
        ]
    } else if medium {
        vec![
            Constraint::Length(2),
            Constraint::Fill(2),
            Constraint::Fill(3),
            Constraint::Length(22),
        ]
    } else {
        vec![
            Constraint::Length(2),
            Constraint::Fill(1),
            Constraint::Length(22),
        ]
    };
    let table = Table::new(rows, widths)
        .header(Row::new(header_cells).style(strong(MUTED).bg(RAISED)))
        .column_spacing(1);
    frame.render_widget(table, inner);
    if total > visible {
        let position = format!(
            " {}–{} / {total} ",
            tab.offset + 1,
            (tab.offset + visible).min(total)
        );
        let width = position.chars().count() as u16;
        if area.width > width + 4 {
            frame.render_widget(
                Paragraph::new(Line::from(span(MUTED, position))),
                Rect {
                    x: area.right() - width - 2,
                    y: area.bottom() - 1,
                    width,
                    height: 1,
                },
            );
        }
    }
}

fn field(
    lines: &mut Vec<Line<'static>>,
    key: &str,
    value: impl Into<String>,
    color: ratatui::style::Color,
) {
    lines.push(Line::from(vec![
        span(DIM, format!("{key:<12}")),
        span(color, value.into()),
    ]));
}

fn details(frame: &mut Frame, area: Rect, ui: &mut Dashboard, language: Language) {
    let t = |vi, en| language.text(vi, en);
    let block = panel(t("Chi tiết", "Details"), BORDER);
    let inner = block.inner(area);
    ui.hits.docker_details = inner;
    frame.render_widget(block, area);
    let Some(container) = ui.docker.focused().cloned() else {
        ui.docker.detail_scroll_max = 0;
        ui.docker.detail_scroll = 0;
        return;
    };
    let mut lines = vec![Line::from(vec![
        emph(TEAL, "› "),
        emph(TEXT, redact(&container.name)),
        span(DIM, format!("  {}", container.short_id())),
    ])];
    field(&mut lines, "Image", redact(&container.image), TEXT);
    field(
        &mut lines,
        t("Đang chạy", "Running"),
        format!(
            "{}{}",
            short_image(&container.image_id),
            container
                .version
                .as_deref()
                .map(|v| format!("  ·  v{}", v.trim_start_matches('v')))
                .unwrap_or_default()
        ),
        MUTED,
    );
    if let Some(digest) = container.digests.first() {
        field(&mut lines, "Digest", short_digest(digest), MUTED);
    }
    match &container.check {
        Check::Available { remote } => {
            field(
                &mut lines,
                "Registry",
                format!("{} ↑", short_digest(remote)),
                AMBER,
            );
        }
        Check::Downloaded => field(
            &mut lines,
            "Registry",
            t(
                "đã tải image mới, container còn chạy bản cũ",
                "newer image pulled, container still on the old one",
            ),
            AMBER,
        ),
        Check::Failed { error } => field(
            &mut lines,
            "Registry",
            localize_docker(error, language),
            RED,
        ),
        _ => {}
    }
    if let Some(tag) = &container.newer_tag {
        field(
            &mut lines,
            t("Tag mới", "Newer tag"),
            format!(
                "{tag}  {}",
                t("(đổi tag thủ công)", "(change the tag yourself)")
            ),
            PURPLE,
        );
    }
    let source = match (&container.compose, container.method()) {
        (Some(compose), _) => format!("Compose · {} / {}", compose.project, compose.service),
        (None, Method::Recreate) | (None, Method::Compose) => {
            t("Container độc lập", "Standalone container").to_owned()
        }
    };
    field(&mut lines, t("Nguồn", "Source"), redact(&source), TEXT);
    if let Some(Outcome::Updated(updated)) = ui.docker.outcomes.get(&container.name) {
        field(
            &mut lines,
            t("Đã cập nhật", "Updated"),
            if updated.unchanged {
                t("image đã là bản mới nhất", "image was already the newest").to_owned()
            } else {
                format!("{} → {}", updated.before, updated.after)
            },
            GREEN,
        );
    }
    if let Some(Outcome::Failed(error)) = ui.docker.outcomes.get(&container.name) {
        lines.push(Line::default());
        lines.push(Line::from(emph(
            RED,
            t("Lần cập nhật trước lỗi:", "Last update failed:"),
        )));
        lines.push(Line::from(span(RED, localize_docker(error, language))));
    }
    if container.has_update() {
        lines.push(Line::default());
        match ui.docker.previews.get(&container.id) {
            Some(Ok(steps)) => {
                lines.push(Line::from(emph(
                    TEAL,
                    match container.method() {
                        Method::Compose => t("Khi cập nhật, DeguEnv chạy:", "Updating runs:"),
                        Method::Recreate => t(
                            "Khi cập nhật (lỗi sẽ tự khôi phục):",
                            "Updating runs (restores on failure):",
                        ),
                    },
                )));
                for step in steps {
                    lines.push(Line::from(vec![span(DIM, "$ "), span(MUTED, step.clone())]));
                }
            }
            Some(Err(reason)) => {
                lines.push(Line::from(emph(
                    AMBER,
                    t("Cần cập nhật thủ công:", "Update manually:"),
                )));
                lines.push(Line::from(span(AMBER, localize_docker(reason, language))));
            }
            None => {}
        }
    } else if let Some(blocker) = &container.blocker {
        lines.push(Line::default());
        lines.push(Line::from(span(DIM, localize_docker(blocker, language))));
    }
    let width = usize::from(inner.width).max(1);
    let wrapped: usize = lines
        .iter()
        .map(|line| line.width().div_ceil(width).max(1))
        .sum();
    let max_scroll = wrapped.saturating_sub(usize::from(inner.height)) as u16;
    ui.docker.detail_scroll_max = max_scroll;
    ui.docker.detail_scroll = ui.docker.detail_scroll.min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((ui.docker.detail_scroll, 0)),
        inner,
    );
    if max_scroll > 0 && area.width > 12 {
        let hint = format!(" [/] {}/{} ", ui.docker.detail_scroll, max_scroll);
        let hw = hint.chars().count() as u16;
        if area.width > hw + 4 {
            frame.render_widget(
                Paragraph::new(Line::from(span(MUTED, hint))),
                Rect {
                    x: area.right() - hw - 2,
                    y: area.bottom() - 1,
                    width: hw,
                    height: 1,
                },
            );
        }
    }
}

fn logs(frame: &mut Frame, area: Rect, ui: &Dashboard, language: Language) {
    let block = panel(
        language.text("Nhật ký cập nhật Docker", "Docker update log"),
        if ui.docker.run.is_some() {
            PURPLE
        } else {
            BORDER
        },
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let height = usize::from(inner.height);
    let skip = ui.docker.logs.len().saturating_sub(height);
    let lines: Vec<Line> = ui
        .docker
        .logs
        .iter()
        .skip(skip)
        .map(|line| {
            let color = match line.step.as_str() {
                "rollback" => AMBER,
                "verify" => GREEN,
                _ => MUTED,
            };
            Line::from(vec![
                span(DIM, format!("{} ", line.at)),
                emph(TEAL, format!("{} ", redact(&line.name))),
                span(PURPLE, format!("{:<8}", line.step)),
                span(color, line.text.clone()),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn keys(frame: &mut Frame, area: Rect, ui: &Dashboard, language: Language) {
    let t = |vi, en| language.text(vi, en);
    let mut groups = vec![
        vec![emph(TEAL, " Esc "), span(TEXT, t("Quay lại", "Back"))],
        vec![emph(TEAL, "   U "), span(TEXT, t("Cập nhật", "Update"))],
    ];
    if ui.docker.run.is_some() {
        groups.push(vec![emph(AMBER, "   C "), span(TEXT, t("Dừng", "Stop"))]);
    }
    groups.extend([
        vec![emph(TEAL, "   N "), span(TEXT, t("Mục chọn", "Selected"))],
        vec![emph(TEAL, "   A "), span(TEXT, t("Tất cả", "All"))],
        vec![
            emph(TEAL, "   R "),
            span(TEXT, t("Kiểm tra lại", "Recheck")),
        ],
        vec![
            emph(TEAL, "   / "),
            span(TEXT, t("Tìm", "Find")),
            emph(TEAL, "  V "),
            span(TEXT, t("Lọc", "Filter")),
        ],
        vec![span(
            MUTED,
            t(
                "   Space chọn · Ctrl+A chọn hết",
                "   Space select · Ctrl+A all",
            ),
        )],
    ]);
    // Keep whole hints only: drop the ones that do not fit.
    let mut parts = Vec::new();
    let mut used = 0;
    for group in groups {
        let width: usize = group.iter().map(|s| s.content.chars().count()).sum();
        if used + width > usize::from(area.width) {
            break;
        }
        used += width;
        parts.extend(group);
    }
    let bar = if area.height >= 2 {
        let [sep, bar] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
        frame.render_widget(
            Paragraph::new("─".repeat(usize::from(sep.width))).style(style(BORDER)),
            sep,
        );
        bar
    } else {
        area
    };
    let status = if ui.status.is_empty() {
        String::new()
    } else {
        format!("   {}", redact(&ui.status))
    };
    let mut line = parts;
    if used + status.chars().count() < usize::from(bar.width) {
        line.push(span(DIM, status));
    }
    frame.render_widget(Paragraph::new(Line::from(line)), bar);
}

fn confirm(frame: &mut Frame, area: Rect, ui: &mut Dashboard, language: Language) {
    let t = |vi, en| language.text(vi, en);
    let targets = ui.docker.targets();
    let standalone = targets.iter().any(|c| c.method() == Method::Recreate);
    let compose = targets.iter().any(|c| c.method() == Method::Compose);
    let width = area.width.saturating_sub(4).min(90);
    let mut lines: Vec<Line> = Vec::new();
    for container in targets.iter().take(8) {
        let target = match &container.check {
            Check::Available { remote } => short_digest(remote),
            _ => t("image đã tải", "pulled image").to_owned(),
        };
        lines.push(Line::from(vec![
            emph(TEAL, "  • "),
            emph(TEXT, redact(&container.name)),
            span(MUTED, format!("  {}", redact(&container.image))),
            span(AMBER, format!("  → {target}")),
        ]));
    }
    if targets.len() > 8 {
        lines.push(Line::from(span(
            MUTED,
            format!("    … +{} container", targets.len() - 8),
        )));
    }
    lines.push(Line::default());
    if standalone {
        lines.push(Line::from(span(
            TEXT,
            t(
                "Container độc lập: DeguEnv tải image, dừng container, đổi tên nó thành bản dự phòng, tạo container mới với cùng cấu hình (cổng, volume, mạng, biến môi trường) rồi kiểm tra nó chạy ổn. Nếu có lỗi, container cũ được khôi phục.",
                "Standalone containers: DeguEnv pulls the image, stops the container, renames it as a backup, creates a new one with the same settings (ports, volumes, networks, environment) and checks it runs. On any failure the old container is restored.",
            ),
        )));
    }
    if compose {
        lines.push(Line::from(span(
            TEXT,
            t(
                "Compose: DeguEnv chạy docker compose pull và up -d --no-deps cho từng service bằng file compose của dự án.",
                "Compose: DeguEnv runs docker compose pull and up -d --no-deps for each service with the project's compose files.",
            ),
        )));
    }
    lines.push(Line::from(span(
        MUTED,
        t(
            "Tag giữ nguyên; container sẽ gián đoạn trong lúc tạo lại.",
            "Tags stay the same; each container is briefly down while it is recreated.",
        ),
    )));
    let text_width = usize::from(width.saturating_sub(4)).max(1);
    let text_height: usize = lines
        .iter()
        .map(|line| line.width().div_ceil(text_width).max(1))
        .sum();
    let text_height = text_height as u16 + u16::from(standalone && compose);
    let height = (text_height + 4).min(area.height.saturating_sub(2));
    let [popup] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    let [popup] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(popup);
    frame.render_widget(Clear, popup);
    let block = panel(
        format!("{} {} container", t("Cập nhật", "Update"), targets.len()),
        AMBER,
    );
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let [body, _, buttons] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), body);
    let accept = format!(" Enter  {} ", t("Cập nhật", "Update"));
    let cancel = format!(" Esc  {} ", t("Hủy", "Cancel"));
    let accept_width = accept.chars().count() as u16;
    let cancel_width = cancel.chars().count() as u16;
    let accept_rect = Rect {
        width: accept_width.min(buttons.width),
        ..buttons
    };
    let cancel_rect = Rect {
        x: buttons.x + accept_width + 2,
        width: cancel_width.min(buttons.width.saturating_sub(accept_width + 2)),
        ..buttons
    };
    frame.render_widget(
        Paragraph::new(Line::from(emph(SURFACE, accept))).style(style(SURFACE).bg(AMBER)),
        accept_rect,
    );
    frame.render_widget(
        Paragraph::new(Line::from(emph(TEXT, cancel))).style(style(TEXT).bg(RAISED)),
        cancel_rect,
    );
    ui.hits.docker_confirm = vec![(accept_rect, true), (cancel_rect, false)];
}
