mod settings_screen;

use super::{
    Action, Activity, Dashboard, Filter, Focus, HitAreas, Job, Panel, Section, SortOrder,
    outcome_text,
};
use crate::{
    engine::{self, DiagnosticReport},
    model::{Language, Status, Theme, Tool},
    process::{redact, safe_args},
    state::{Outcome, Session},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Cell, Clear, Padding, Paragraph, Row, Table, Wrap},
};
use std::{cmp::Reverse, collections::HashMap, sync::atomic::Ordering, time::Duration};

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

fn spinner(ui: &Dashboard) -> &'static str {
    SPINNER[ui.tick % SPINNER.len()]
}

const BG: Color = Color::Rgb(11, 31, 59); // DeguEnv Navy #0B1F3B
const SURFACE: Color = Color::Rgb(16, 39, 71);
const RAISED: Color = Color::Rgb(24, 52, 90);
const SELECTED: Color = Color::Rgb(14, 72, 98);
const BORDER: Color = Color::Rgb(91, 107, 143); // Secondary #5B6B8F
const TEXT: Color = Color::Rgb(230, 237, 245); // Surface #E6EDF5
const MUTED: Color = Color::Rgb(138, 155, 173); // Muted #8A9BAD
const DIM: Color = Color::Rgb(108, 126, 152);
const TEAL: Color = Color::Rgb(64, 224, 255); // Highlight Cyan #40E0FF
const PURPLE: Color = Color::Rgb(199, 181, 255);
const GREEN: Color = Color::Rgb(134, 232, 174);
const AMBER: Color = Color::Rgb(255, 138, 61); // Brand Orange #FF8A3D
const RED: Color = Color::Rgb(255, 122, 144);
const ALTERNATE: Color = Color::Rgb(19, 44, 79);

pub(super) fn draw(frame: &mut Frame, ui: &mut Dashboard) {
    draw_layout(frame, ui);
    if ui.monochrome {
        for cell in &mut frame.buffer_mut().content {
            let highlighted = matches!(cell.bg, SELECTED | TEAL | AMBER | PURPLE | RED);
            cell.fg = Color::Reset;
            cell.bg = Color::Reset;
            if highlighted {
                cell.modifier.insert(Modifier::REVERSED);
            }
        }
        return;
    }
    if ui.appearance().theme == Theme::Light {
        for cell in &mut frame.buffer_mut().content {
            cell.fg = light_color(cell.fg, false);
            cell.bg = light_color(cell.bg, true);
        }
    }
}

fn light_color(color: Color, background: bool) -> Color {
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

fn draw_layout(frame: &mut Frame, ui: &mut Dashboard) {
    let language = ui.appearance().language;
    let full = frame.area();
    frame.render_widget(Clear, full);
    frame.render_widget(Block::default().style(style(TEXT).bg(BG)), full);
    let area = full.inner(Margin {
        horizontal: u16::from(full.width >= 64),
        vertical: 0,
    });
    ui.hits = HitAreas::default();
    if area.height < 10 || area.width < 32 {
        let line = if area.width >= 22 {
            language.text("DeguEnv · Q thoát", "DeguEnv · Q quit")
        } else {
            language.text("Q thoát", "Q quit")
        };
        frame.render_widget(Paragraph::new(line).style(style(TEAL)), area);
        return;
    }
    let [nav, area] = Layout::vertical([
        Constraint::Length(u16::from(area.height >= 16)),
        Constraint::Fill(1),
    ])
    .areas(area);
    if !nav.is_empty() {
        navigation(frame, ui, nav);
    }
    if let Some(panel) = &ui.panel {
        if matches!(panel, Panel::Settings) {
            settings_screen::draw(frame, ui, area);
        } else {
            (ui.hits.panel_scroll_max, ui.hits.tabs) = draw_panel(frame, ui, panel, area);
        }
    } else {
        dashboard(frame, ui, area);
    }
}

fn navigation(frame: &mut Frame, ui: &mut Dashboard, area: Rect) {
    frame.render_widget(Block::default().style(style(TEXT).bg(SURFACE)), area);
    let active = ui.section();
    let language = ui.appearance().language;
    let show_keys = area.width >= 66;
    let show_icons = area.width >= 50;
    let spacing = u16::from(area.width >= 35);
    let mut x = area.x;
    for section in Section::ALL {
        let key = match section {
            Section::Tools => "",
            Section::Jobs => "W ",
            Section::History => "H ",
            Section::Settings => "S ",
            Section::About => "F5 ",
        };
        let name = section.label(language);
        let label = if show_keys {
            format!(" {} {key}{name} ", section.icon())
        } else if show_icons {
            format!(" {} {name} ", section.icon())
        } else {
            name.to_owned()
        };
        let width = (label.chars().count() as u16).min(area.right().saturating_sub(x));
        if width == 0 {
            break;
        }
        let rect = Rect { x, width, ..area };
        let (fg, bg) = if active == section {
            (BG, TEAL)
        } else {
            (MUTED, SURFACE)
        };
        frame.render_widget(Paragraph::new(label).style(strong(fg).bg(bg)), rect);
        ui.hits.navigation.push((rect, section));
        x = x.saturating_add(width + spacing);
    }
    let remaining = area.right().saturating_sub(x);
    if remaining >= 20 {
        let badge_rect = Rect {
            x,
            width: remaining,
            ..area
        };
        let badge = if ui.scanning {
            Line::from(emph(
                TEAL,
                format!(
                    "{} {} ",
                    spinner(ui),
                    language.text("Đang quét…", "Scanning…")
                ),
            ))
        } else {
            let updatable = ui
                .tools
                .iter()
                .filter(|tool| ui.in_group(tool) && tool.status == Status::Outdated)
                .count();
            let errors = ui
                .tools
                .iter()
                .filter(|tool| ui.in_group(tool) && tool.status == Status::CheckFailed)
                .count();
            if errors > 0 {
                Line::from(vec![
                    emph(
                        AMBER,
                        if updatable > 0 {
                            format!("⬆ {updatable}  ")
                        } else {
                            String::new()
                        },
                    ),
                    emph(RED, format!("✖ {errors} {} ", language.text("lỗi", "err"))),
                ])
            } else if updatable > 0 {
                Line::from(emph(
                    AMBER,
                    format!("⬆ {updatable} {} ", language.text("bản mới", "updates")),
                ))
            } else if !ui.tools.is_empty() {
                Line::from(emph(
                    GREEN,
                    format!("✔ {} ", language.text("Mới nhất", "Up to date")),
                ))
            } else {
                Line::default()
            }
        };
        frame.render_widget(
            Paragraph::new(badge.right_aligned()).style(style(TEXT).bg(SURFACE)),
            badge_rect,
        );
    }
}

fn dashboard(frame: &mut Frame, ui: &mut Dashboard, area: Rect) {
    let tall = area.height >= 30;
    let wide = area.width >= 108;
    let footer_height = if area.height >= 20 {
        if area.width >= 94 { 4 } else { 5 }
    } else if area.height >= 15 {
        4
    } else {
        2
    };
    let activity_height = if area.height >= 38 {
        10
    } else if tall {
        8
    } else if area.height >= 23 {
        6
    } else if area.height >= 17 {
        4
    } else {
        0
    };
    let [header, cards, browser, activity, footer] = Layout::vertical([
        Constraint::Length(if area.height >= 15 { 2 } else { 1 }),
        Constraint::Length(if tall { 4 } else { 1 }),
        Constraint::Min(4),
        Constraint::Length(activity_height),
        Constraint::Length(footer_height),
    ])
    .areas(area);
    let visible = ui.visible();
    let heading = if header.width >= 84 {
        "DeguEnv — Universal Development Environment Manager"
    } else {
        "DeguEnv"
    };
    title(frame, header, heading, None, ui);
    metrics(frame, cards, &dashboard_metrics(ui));
    let table = if wide {
        let [table, detail] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(if area.width >= 136 { 40 } else { 34 }),
        ])
        .spacing(1)
        .areas(browser);
        inspector(
            frame,
            detail,
            ui.focused_from(&visible),
            ui.appearance().language,
        );
        table
    } else {
        browser
    };
    tools(frame, table, ui, &visible);
    if activity.height > 0 {
        if area.width >= 65 {
            let [workers, logs] = Layout::horizontal([
                Constraint::Percentage(if wide { 41 } else { 42 }),
                Constraint::Fill(1),
            ])
            .spacing(1)
            .areas(activity);
            dashboard_workers(frame, workers, ui);
            dashboard_logs(frame, logs, ui, &visible);
        } else {
            dashboard_logs(frame, activity, ui, &visible);
        }
    }
    actions(frame, footer, ui, &visible);
}

fn style(color: Color) -> Style {
    Style::default().fg(color)
}

fn strong(color: Color) -> Style {
    style(color).add_modifier(Modifier::BOLD)
}

fn span(color: Color, text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), style(color))
}

fn emph(color: Color, text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), strong(color))
}

fn panel(title: impl Into<String>, accent: Color) -> Block<'static> {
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

fn title(frame: &mut Frame, area: Rect, text: &str, context: Option<&str>, ui: &Dashboard) {
    let language = ui.appearance().language;
    if area.is_empty() {
        return;
    }
    let [top, sub] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
    let mode = match (ui.app.args.demo, ui.app.args.dry_run) {
        (true, true) => language.text("DEMO · CHẠY THỬ", "DEMO · DRY RUN"),
        (true, false) => "DEMO",
        (false, true) => language.text("CHẠY THỬ", "DRY RUN"),
        (false, false) => language.text("TRỰC TIẾP", "LIVE"),
    };
    let flag = if ui.app.args.demo || ui.app.args.dry_run {
        AMBER
    } else {
        GREEN
    };
    let status_width = if area.width >= 56 {
        mode.chars().count() as u16 + 11
    } else {
        mode.chars().count() as u16 + 2
    };
    let [name, status] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(status_width)]).areas(top);
    frame.render_widget(
        Paragraph::new(Line::from(vec![emph(TEAL, "◆ "), emph(TEXT, text)]))
            .style(style(TEXT).bg(RAISED)),
        name,
    );
    let mut right = vec![emph(flag, mode)];
    if area.width >= 56 {
        right.push(span(MUTED, concat!("  v", env!("CARGO_PKG_VERSION"))));
    }
    right.push(span(MUTED, " "));
    frame.render_widget(
        Paragraph::new(Line::from(right).right_aligned()).style(style(TEXT).bg(RAISED)),
        status,
    );
    if !sub.is_empty() {
        let spin = spinner(ui);
        let (state_text, color) =
            if ui.exiting || ui.task.is_some() && ui.cancel.load(Ordering::Relaxed) {
                (
                    format!("{spin} {}", language.text("Đang dừng", "Stopping")),
                    AMBER,
                )
            } else if ui.scanning {
                (
                    format!("{spin} {}", language.text("Đang quét", "Scanning")),
                    TEAL,
                )
            } else if ui.diagnosing {
                (
                    format!("{spin} {}", language.text("Đang chẩn đoán", "Diagnosing")),
                    TEAL,
                )
            } else if ui.paused.load(Ordering::Relaxed) {
                (
                    language
                        .text("Ⅱ Tạm dừng hàng đợi", "Ⅱ Queue paused")
                        .to_owned(),
                    AMBER,
                )
            } else if ui.task.is_some() {
                (
                    format!("{spin} {}", language.text("Đang cập nhật", "Updating")),
                    PURPLE,
                )
            } else {
                (language.text("● Sẵn sàng", "● Ready").to_owned(), GREEN)
            };
        let mut parts = vec![emph(color, format!(" {state_text}"))];
        if ui.busy()
            && let Some(dur) = ui.run_duration()
        {
            parts.push(span(DIM, format!("  {}", elapsed(dur))));
        }
        if let Some(context) = context {
            parts.push(span(MUTED, format!("  ·  {context}")));
        } else if let Some(group) = &ui.active_group {
            parts.push(span(
                TEAL,
                format!("  ·  {} {}", language.text("Nhóm", "Group"), redact(group)),
            ));
        } else {
            parts.push(span(
                MUTED,
                if cfg!(windows) {
                    "  ·  Windows"
                } else {
                    "  ·  Terminal"
                },
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(parts)), sub);
    }
}

struct Metric {
    label: &'static str,
    value: String,
    color: Color,
}

impl Metric {
    fn new(label: &'static str, value: impl ToString, color: Color) -> Self {
        Self {
            label,
            value: value.to_string(),
            color,
        }
    }
}

struct Counts {
    active: usize,
    queued: usize,
    done: usize,
    failed: usize,
}

fn counts(jobs: &[Job]) -> Counts {
    Counts {
        active: jobs.iter().filter(|job| job.active()).count(),
        queued: jobs
            .iter()
            .filter(|job| job.outcome.is_none() && !job.active())
            .count(),
        done: jobs.iter().filter(|job| job.outcome.is_some()).count(),
        failed: jobs
            .iter()
            .filter(|job| job.outcome == Some(Outcome::Failed))
            .count(),
    }
}

fn dashboard_metrics(ui: &Dashboard) -> [Metric; 4] {
    let language = ui.appearance().language;
    let counts = counts(&ui.jobs);
    let mut installed = 0_usize;
    let mut updatable = 0_usize;
    let mut eligible = 0_usize;
    for tool in &ui.tools {
        if !ui.in_group(tool) {
            continue;
        }
        if tool.status != Status::Missing {
            installed += 1;
        }
        if tool.status == Status::Outdated {
            updatable += 1;
        }
        if tool.eligible() {
            eligible += 1;
        }
    }
    let selected = ui
        .tools
        .iter()
        .filter(|tool| ui.in_group(tool) && ui.selected.contains(&tool.id))
        .count();
    [
        Metric::new(
            language.text("▣ Đã cài", "▣ Installed"),
            if updatable > 0 {
                format!("{installed}  ⬆{updatable}")
            } else {
                installed.to_string()
            },
            TEAL,
        ),
        Metric::new(
            language.text("☑ Đã chọn", "☑ Selected"),
            format!("{selected}/{eligible}"),
            AMBER,
        ),
        Metric::new(
            "⚡ Worker",
            if counts.queued > 0 {
                format!(
                    "{}/{} · {}+",
                    counts.active,
                    ui.worker_limit(),
                    counts.queued
                )
            } else {
                format!("{}/{}", counts.active, ui.worker_limit())
            },
            PURPLE,
        ),
        Metric::new(
            if counts.failed > 0 {
                language.text("✖ Hoàn tất", "✖ Completed")
            } else {
                language.text("✔ Hoàn tất", "✔ Completed")
            },
            if counts.failed > 0 {
                format!(
                    "{}/{} · {} {}",
                    counts.done,
                    ui.jobs.len(),
                    counts.failed,
                    language.text("lỗi", "err")
                )
            } else if !ui.jobs.is_empty() {
                format!("{}/{}", counts.done, ui.jobs.len())
            } else {
                "0".into()
            },
            if counts.failed > 0 { RED } else { GREEN },
        ),
    ]
}

fn metrics(frame: &mut Frame, area: Rect, metrics: &[Metric]) {
    if area.is_empty() {
        return;
    }
    if area.height < 3 || area.width < 58 {
        let mut parts = Vec::new();
        for metric in metrics {
            parts.push(emph(metric.color, format!(" {} ", metric.value)));
            parts.push(span(MUTED, format!("{}  ", metric.label)));
        }
        frame.render_widget(
            Paragraph::new(Line::from(parts)).style(style(TEXT).bg(SURFACE)),
            area,
        );
        return;
    }
    let rects = Layout::horizontal((0..metrics.len()).map(|_| Constraint::Fill(1)))
        .spacing(1)
        .split(area);
    for (metric, rect) in metrics.iter().zip(rects.iter().copied()) {
        let card = panel("", metric.color);
        let body = card.inner(rect);
        frame.render_widget(card, rect);
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(span(MUTED, metric.label)),
                Line::from(emph(metric.color, &metric.value)),
            ]),
            body,
        );
    }
}

fn tools(frame: &mut Frame, area: Rect, ui: &mut Dashboard, visible: &[usize]) {
    let language = ui.appearance().language;
    if area.is_empty() {
        return;
    }
    let panel_block = panel(
        language.text("☰ Danh sách công cụ", "☰ Tools"),
        if ui.focus == Focus::Tools {
            TEAL
        } else {
            BORDER
        },
    )
    .title_bottom(
        Line::from(vec![
            span(MUTED, format!(" {} ", ui.sort.label(language))),
            emph(PURPLE, "O "),
            span(DIM, "· "),
            span(
                if ui.all_supported { TEAL } else { MUTED },
                if ui.all_supported {
                    language.text("Danh mục ", "Catalog ")
                } else {
                    language.text("Đã cài ", "Installed ")
                },
            ),
            emph(PURPLE, "Z "),
        ])
        .right_aligned(),
    );
    let body = panel_block.inner(area);
    frame.render_widget(panel_block, area);
    let show_footer = body.height >= 6;
    let [search, table, footer] = Layout::vertical([
        Constraint::Length(u16::from(body.height >= 3)),
        Constraint::Fill(1),
        Constraint::Length(u16::from(show_footer)),
    ])
    .areas(body);
    if !search.is_empty() {
        let pattern = if ui.query.is_empty() && !ui.searching {
            language
                .text("Tìm theo tên hoặc nguồn", "Search name or source")
                .into()
        } else if ui.searching {
            let byte_pos = ui
                .query
                .char_indices()
                .nth(ui.query_cursor)
                .map_or(ui.query.len(), |(idx, _)| idx);
            format!(
                "{}▏{}",
                redact(&ui.query[..byte_pos]),
                redact(&ui.query[byte_pos..])
            )
        } else {
            redact(&ui.query)
        };
        if search.width >= 82 {
            let [input, filters, group_pill, sort_pill, cat_pill] = Layout::horizontal([
                Constraint::Fill(1),
                Constraint::Length(34),
                Constraint::Length(12),
                Constraint::Length(11),
                Constraint::Length(10),
            ])
            .spacing(1)
            .areas(search);
            ui.hits.search = input;
            let hint = if ui.searching || !ui.query.is_empty() {
                TEXT
            } else {
                MUTED
            };
            let count_badge = if !ui.query.is_empty() || ui.filter != Filter::All {
                format!(" {}/{}", visible.len(), ui.tools.len())
            } else {
                String::new()
            };
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    emph(if ui.searching { AMBER } else { TEAL }, " / "),
                    span(hint, pattern),
                    span(DIM, count_badge),
                ]))
                .style(style(TEXT).bg(RAISED)),
                input,
            );
            let areas = Layout::horizontal([
                Constraint::Length(9),
                Constraint::Length(11),
                Constraint::Fill(1),
            ])
            .spacing(1)
            .areas::<3>(filters);
            for (filter, area) in Filter::PRIMARY.into_iter().zip(areas) {
                let text = if filter == Filter::Issues
                    && matches!(ui.filter, Filter::Running | Filter::Selected)
                {
                    ui.filter.label(language)
                } else {
                    filter.label(language)
                };
                let is_active = ui.filter == filter
                    || (filter == Filter::Issues
                        && matches!(ui.filter, Filter::Running | Filter::Selected));
                let (text_color, surface) = if is_active {
                    (BG, TEAL)
                } else {
                    (MUTED, RAISED)
                };
                frame.render_widget(
                    Paragraph::new(Line::from(emph(text_color, text)).centered())
                        .style(style(text_color).bg(surface)),
                    area,
                );
                ui.hits.filters.push((area, filter));
            }
            let group_label = ui
                .active_group
                .as_deref()
                .unwrap_or_else(|| language.text("Nhóm", "Group"));
            let (g_fg, g_bg) = if ui.active_group.is_some() {
                (BG, PURPLE)
            } else {
                (MUTED, RAISED)
            };
            frame.render_widget(
                Paragraph::new(Line::from(emph(g_fg, format!("g {group_label}"))).centered())
                    .style(style(g_fg).bg(g_bg)),
                group_pill,
            );
            ui.hits.group = group_pill;
            let (s_fg, s_bg) = if ui.sort != SortOrder::Default {
                (BG, AMBER)
            } else {
                (MUTED, RAISED)
            };
            frame.render_widget(
                Paragraph::new(
                    Line::from(emph(s_fg, format!("O {}", ui.sort.label(language)))).centered(),
                )
                .style(style(s_fg).bg(s_bg)),
                sort_pill,
            );
            ui.hits.sort = sort_pill;
            let (c_fg, c_bg) = if ui.all_supported {
                (BG, TEAL)
            } else {
                (MUTED, RAISED)
            };
            frame.render_widget(
                Paragraph::new(
                    Line::from(emph(
                        c_fg,
                        if ui.all_supported {
                            language.text("Z Đủ", "Z All")
                        } else {
                            language.text("Z Cài", "Z Inst")
                        },
                    ))
                    .centered(),
                )
                .style(style(c_fg).bg(c_bg)),
                cat_pill,
            );
            ui.hits.catalog = cat_pill;
        } else if search.width >= 62 {
            let [input, filters] =
                Layout::horizontal([Constraint::Fill(1), Constraint::Length(38)])
                    .spacing(1)
                    .areas(search);
            ui.hits.search = input;
            let hint = if ui.searching || !ui.query.is_empty() {
                TEXT
            } else {
                MUTED
            };
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    emph(if ui.searching { AMBER } else { TEAL }, " / "),
                    span(hint, pattern),
                ]))
                .style(style(TEXT).bg(RAISED)),
                input,
            );
            let areas = Layout::horizontal([
                Constraint::Length(10),
                Constraint::Length(13),
                Constraint::Fill(1),
            ])
            .spacing(1)
            .areas::<3>(filters);
            for (filter, area) in Filter::PRIMARY.into_iter().zip(areas) {
                let text = if filter == Filter::Issues
                    && matches!(ui.filter, Filter::Running | Filter::Selected)
                {
                    ui.filter.label(language)
                } else {
                    filter.label(language)
                };
                let is_active = ui.filter == filter
                    || (filter == Filter::Issues
                        && matches!(ui.filter, Filter::Running | Filter::Selected));
                let (text_color, surface) = if is_active {
                    (BG, TEAL)
                } else {
                    (MUTED, RAISED)
                };
                frame.render_widget(
                    Paragraph::new(Line::from(emph(text_color, text)).centered())
                        .style(style(text_color).bg(surface)),
                    area,
                );
                ui.hits.filters.push((area, filter));
            }
        } else {
            ui.hits.search = search;
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    emph(if ui.searching { AMBER } else { TEAL }, " / "),
                    span(
                        if ui.searching || !ui.query.is_empty() {
                            TEXT
                        } else {
                            MUTED
                        },
                        pattern,
                    ),
                    span(MUTED, "  │  "),
                    emph(PURPLE, "V "),
                    span(MUTED, ui.filter.label(language)),
                    span(MUTED, "  │  "),
                    emph(PURPLE, "O "),
                    span(MUTED, ui.sort.label(language)),
                ]))
                .style(style(TEXT).bg(RAISED)),
                search,
            );
        }
    }
    if visible.is_empty() {
        if ui.scanning {
            let bar_width = usize::from(table.width.saturating_sub(6).clamp(10, 34));
            let pos = ui.tick % bar_width.max(1);
            let seg = (bar_width / 4).max(3);
            let track: String = (0..bar_width)
                .map(|i| {
                    let dist = (i + bar_width - pos) % bar_width;
                    if dist < seg { '━' } else { '─' }
                })
                .collect();
            let stage_msg = if ui.scan_stage.is_empty() {
                language.text("Đang phát hiện công cụ đã cài…", "Finding installed tools…")
            } else {
                ui.scan_stage.as_str()
            };
            frame.render_widget(
                Paragraph::new(vec![
                    Line::default(),
                    Line::from(vec![
                        emph(TEAL, format!(" {} ", spinner(ui))),
                        emph(TEXT, stage_msg),
                    ]),
                    Line::from(vec![span(DIM, "   "), emph(TEAL, track)]),
                ]),
                table,
            );
        } else {
            let empty = if ui.tools.is_empty() {
                language.text(
                    "◌ Chưa tìm thấy công cụ. Nhấn R để quét lại.",
                    "◌ No tools found. Press R to rescan.",
                )
            } else {
                language.text(
                    "◌ Bộ lọc hiện tại chưa có kết quả.",
                    "◌ No tools match this filter.",
                )
            };
            frame.render_widget(
                Paragraph::new(Line::from(span(MUTED, format!(" {empty}")))),
                table,
            );
        }
        return;
    }
    let show_source = table.width >= 63;
    let show_versions = table.width >= 53;
    let show_delta = table.width >= 90;
    let version_width = if table.width >= 85 { 13 } else { 10 };
    let status_width = if table.width >= 46 { 15 } else { 11 };
    let mut widths = vec![Constraint::Length(2), Constraint::Fill(1)];
    let mut headers = vec!["", language.text("Công cụ", "Tool")];
    if show_versions {
        widths.extend([
            Constraint::Length(version_width),
            Constraint::Length(if show_delta {
                version_width + 5
            } else {
                version_width
            }),
        ]);
        headers.extend([
            language.text("Hiện tại", "Installed"),
            language.text("Mới nhất", "Latest"),
        ]);
    } else if table.width >= 40 {
        widths.push(Constraint::Length(10));
        headers.push(language.text("Hiện tại", "Installed"));
    }
    if show_source {
        widths.push(Constraint::Length(14));
        headers.push(language.text("Nguồn", "Source"));
    }
    widths.push(Constraint::Length(status_width));
    headers.push(language.text("Trạng thái", "Status"));
    let job_map: HashMap<&str, &Job> = ui.jobs.iter().map(|job| (job.id.as_str(), job)).collect();
    let spin = spinner(ui);
    let rows = visible
        .iter()
        .enumerate()
        .map(|(position, &index)| {
            let tool = &ui.tools[index];
            let chosen = ui.selected.contains(&tool.id);
            let job = job_map.get(tool.id.as_str()).copied();
            let (mut label, color) = status(tool.status, language);
            let phase;
            if let Some(job) = job.filter(|job| job.active()) {
                phase = format!("{spin} {}", stage(&job.stage, language));
                label = &phase;
            } else if job.is_some_and(|job| job.stage == "lock" && job.outcome.is_none()) {
                label = language.text("◷ Chờ khóa", "◷ Locked");
            }
            let row_color = if job.is_some_and(Job::active) {
                PURPLE
            } else {
                color
            };
            let name_color = if tool.status == Status::Missing {
                DIM
            } else {
                TEXT
            };
            let mut name = if tool.metadata_stale {
                format!("◷ {}", redact(&tool.name))
            } else {
                redact(&tool.name)
            };
            if tool.priority > 0 {
                name.push_str(&format!(" P{}", tool.priority));
            }
            let mut cells = vec![
                Cell::from(if chosen {
                    "●"
                } else if tool.eligible() {
                    "○"
                } else {
                    "·"
                })
                .style(style(if chosen { TEAL } else { DIM })),
                Cell::from(name).style(if ui.cursor.selected() == Some(position) {
                    strong(TEXT)
                } else {
                    style(name_color)
                }),
            ];
            if show_versions || table.width >= 40 {
                cells.push(Cell::from(redact(&tool.current)).style(style(MUTED)));
            }
            if show_versions {
                let target_str = tool.target.as_deref().unwrap_or(&tool.latest);
                if show_delta && tool.status == Status::Outdated {
                    let delta = engine::version_change(&tool.current, Some(target_str));
                    let (badge, badge_color) = match delta {
                        "major" => (" maj", RED),
                        "minor" => (" min", TEAL),
                        "patch" => (" pat", GREEN),
                        _ => ("", DIM),
                    };
                    cells.push(Cell::from(Line::from(vec![
                        span(AMBER, redact(target_str)),
                        emph(badge_color, badge),
                    ])));
                } else {
                    cells.push(Cell::from(redact(target_str)).style(style(
                        if tool.status == Status::Outdated {
                            AMBER
                        } else {
                            DIM
                        },
                    )));
                }
            }
            if show_source {
                let icon = source_icon(&tool.manager);
                cells.push(
                    Cell::from(format!("{icon} {}", redact(&tool.manager))).style(style(PURPLE)),
                );
            }
            cells.push(Cell::from(label.to_owned()).style(style(row_color)));
            Row::new(cells).style(style(TEXT).bg(if position % 2 == 0 {
                SURFACE
            } else {
                ALTERNATE
            }))
        })
        .collect::<Vec<_>>();
    frame.render_stateful_widget(
        Table::new(rows, widths)
            .column_spacing(1)
            .header(Row::new(headers).style(strong(MUTED).bg(SURFACE)))
            .highlight_symbol(emph(TEAL, "▸ "))
            .row_highlight_style(Style::default().bg(SELECTED).add_modifier(Modifier::BOLD)),
        table,
        &mut ui.cursor,
    );
    ui.hits.table = Rect {
        y: table.y.saturating_add(1),
        height: table.height.saturating_sub(1),
        ..table
    };
    ui.hits.rows = ui.hits.table.height as usize;
    if show_footer {
        let first = ui.cursor.offset() + 1;
        let last = (ui.cursor.offset() + ui.hits.rows).min(visible.len());
        let footer_text = format!(
            " {first}–{last} / {}  ·  {}",
            visible.len(),
            language.text(
                "Space chọn  ·  P xem kế hoạch  ·  Y chẩn đoán  ·  Enter chi tiết",
                "Space select  ·  P preview plan  ·  Y diagnose  ·  Enter details"
            )
        );
        frame.render_widget(Paragraph::new(Line::from(span(MUTED, footer_text))), footer);
    }
}

fn source_icon(manager: &str) -> &'static str {
    match manager {
        "native" => "⌘",
        "winget" => "◈",
        "npm" | "pnpm" => "⬡",
        "uv" | "pipx" => "◎",
        "cargo" => "⚙",
        "dotnet" => "◆",
        "brew" => "❖",
        "php-portable" => "⟐",
        "scoop" | "choco" => "▣",
        "custom" => "★",
        _ => "·",
    }
}

fn status(status: Status, language: Language) -> (&'static str, Color) {
    match status {
        Status::Outdated => (language.text("⬆ Có bản mới", "⬆ Update"), AMBER),
        Status::Current => (language.text("✔ Hiện hành", "✔ Current"), GREEN),
        Status::Ready => (language.text("◈ Tự kiểm tra", "◈ Self-check"), TEAL),
        Status::Missing => (language.text("◌ Chưa cài", "◌ Not installed"), DIM),
        Status::Managed => (language.text("↗ Nguồn riêng", "↗ Managed"), MUTED),
        Status::Held => (language.text("⊘ Đang giữ", "⊘ Held"), PURPLE),
        Status::CheckFailed => (language.text("✖ Lỗi kiểm tra", "✖ Check failed"), RED),
        Status::Unavailable => (language.text("– Bỏ qua", "– Skipped"), DIM),
    }
}

fn inspector(frame: &mut Frame, area: Rect, tool: Option<&Tool>, language: Language) {
    let card = panel(
        language.text("◈ Chi tiết công cụ", "◈ Tool details"),
        BORDER,
    );
    let body = card.inner(area);
    frame.render_widget(card, area);
    let Some(tool) = tool else {
        frame.render_widget(
            Paragraph::new(Line::from(span(
                MUTED,
                language.text(
                    "Chọn một công cụ trong danh sách.",
                    "Select a tool from the list.",
                ),
            )))
            .wrap(Wrap { trim: true }),
            body,
        );
        return;
    };
    let (label, color) = status(tool.status, language);
    let target_str = tool.target.as_deref().unwrap_or(&tool.latest);
    let delta = if tool.status == Status::Outdated {
        Some(engine::version_change(&tool.current, Some(target_str)))
    } else {
        None
    };
    let [head, details, command, hint] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Fill(1),
        Constraint::Length(if body.height >= 10 { 3 } else { 0 }),
        Constraint::Length(u16::from(body.height >= 7)),
    ])
    .areas(body);
    let mut version_line = vec![
        span(MUTED, redact(&tool.current)),
        span(DIM, "  →  "),
        emph(color, redact(target_str)),
    ];
    if let Some(delta) = delta {
        let (tag, tag_color) = match delta {
            "major" => ("  [MAJOR]", RED),
            "minor" => ("  [minor]", TEAL),
            "patch" => ("  [patch]", GREEN),
            _ => ("", DIM),
        };
        if !tag.is_empty() {
            version_line.push(emph(tag_color, tag));
        }
    }
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                emph(TEAL, format!("{} ", source_icon(&tool.manager))),
                emph(TEXT, redact(&tool.name)),
            ]),
            Line::from(vec![
                emph(color, label),
                span(MUTED, format!("  ·  {}", redact(&tool.manager))),
            ]),
            Line::from(version_line),
        ]),
        head,
    );
    if !details.is_empty() {
        let mut detail_lines = vec![
            Line::from(span(
                DIM,
                format!("{} · {}", redact(&tool.id), redact(&tool.group)),
            )),
            Line::from(span(MUTED, redact(&tool.detail))),
        ];
        if let Some(php) = &tool.php {
            detail_lines.push(Line::from(span(
                TEAL,
                format!(
                    "PHP {} · {} {} · {} ext",
                    php.build.version,
                    php.build.thread_safety,
                    php.build.architecture,
                    php.modules.len()
                ),
            )));
        }
        frame.render_widget(
            Paragraph::new(detail_lines).wrap(Wrap { trim: true }),
            details,
        );
    }
    if !command.is_empty() {
        let line = command_for(tool, language).unwrap_or_else(|| "—".into());
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(emph(
                    PURPLE,
                    language.text("⚡ Lệnh cập nhật", "⚡ Update command"),
                )),
                Line::from(span(TEXT, line)),
            ])
            .wrap(Wrap { trim: true }),
            command,
        );
    }
    if !hint.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                emph(TEAL, " ◈ I "),
                span(MUTED, language.text("Chi tiết · ", "Details · ")),
                emph(PURPLE, "⚑ Y "),
                span(MUTED, language.text("Chẩn đoán", "Diagnose")),
            ]))
            .style(style(TEXT).bg(RAISED)),
            hint,
        );
    }
}

fn command_line(command: &[String], language: Language) -> String {
    if command.first().is_some_and(|program| {
        matches!(
            program.as_str(),
            "deguenv:php"
                | "deguenv:php-rollback"
                | "update-manager:php"
                | "update-manager:php-rollback"
        )
    }) {
        let action = if command[0].ends_with("-rollback") {
            language.text("Phục hồi backup PHP", "Restore PHP backup")
        } else {
            language.text("Cập nhật PHP portable", "Update PHP portable")
        };
        return format!(
            "{action} {} · {}",
            safe_args(command).get(2).map_or("—", String::as_str),
            safe_args(command).get(1).map_or("—", String::as_str)
        );
    }
    safe_args(command)
        .into_iter()
        .map(|arg| {
            if arg.is_empty() || arg.contains(char::is_whitespace) {
                format!("{arg:?}")
            } else {
                arg
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn command_for(tool: &Tool, language: Language) -> Option<String> {
    engine::format_command(tool).map(|command| command_line(&command, language))
}

fn stage(stage: &str, language: Language) -> &'static str {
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

fn outcome_color(outcome: Outcome) -> Color {
    match outcome {
        Outcome::Failed => RED,
        Outcome::Cancelled => AMBER,
        Outcome::Queued => MUTED,
        Outcome::Running => PURPLE,
        Outcome::DryRun => TEAL,
        _ => GREEN,
    }
}

fn dashboard_workers(frame: &mut Frame, area: Rect, ui: &Dashboard) {
    let language = ui.appearance().language;
    let counts = counts(&ui.jobs);
    let card = panel("⚡ Worker", BORDER).title_bottom(
        Line::from(vec![
            emph(PURPLE, " W "),
            span(MUTED, language.text("Tác vụ ", "Jobs ")),
        ])
        .right_aligned(),
    );
    let body = card.inner(area);
    frame.render_widget(card, area);
    let [summary, grid] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
    let summary_line = if ui.jobs.is_empty() {
        Line::from(vec![
            emph(PURPLE, format!("{}/{}", counts.active, ui.worker_limit())),
            span(
                MUTED,
                language.text("  ·  Hàng đợi trống", "  ·  Queue empty"),
            ),
        ])
    } else {
        let done = (100 * counts.done / ui.jobs.len()) as u16;
        let length = usize::from(body.width.saturating_sub(18).clamp(2, 20));
        Line::from(vec![
            emph(PURPLE, format!("{}/{} ", counts.active, ui.worker_limit())),
            span(
                MUTED,
                format!("{} {}  ", counts.queued, language.text("chờ", "queued")),
            ),
            bar(done, length, TEAL),
            span(MUTED, format!(" {done}%")),
        ])
    };
    frame.render_widget(Paragraph::new(summary_line), summary);
    let columns =
        if grid.width >= 44 || grid.width >= 28 && ui.worker_limit() > grid.height as usize {
            2
        } else {
            1
        };
    let mut slots: Vec<_> = (0..ui.worker_limit()).collect();
    slots.sort_by_key(|slot| {
        Reverse(
            ui.jobs
                .iter()
                .any(|job| job.active() && job.worker == Some(*slot)),
        )
    });
    for (row, row_slots) in slots.chunks(columns).take(grid.height as usize).enumerate() {
        let slices = Layout::horizontal((0..columns).map(|_| Constraint::Fill(1)))
            .spacing(1)
            .split(Rect {
                y: grid.y + row as u16,
                height: 1,
                ..grid
            });
        for (rect, &slot) in slices.iter().zip(row_slots) {
            let job = active_job(ui, slot);
            let mut line = vec![emph(
                if job.is_some() { PURPLE } else { DIM },
                format!("W{:02} ", slot + 1),
            )];
            if let Some(job) = job {
                line.push(emph(TEAL, format!("{} ", spinner(ui))));
                if rect.width >= 20 {
                    line.push(span(TEXT, format!("{} ", redact(&job.name))));
                }
                line.push(span(
                    TEAL,
                    job.percent.map_or_else(
                        || stage(&job.stage, ui.appearance().language).into(),
                        |percent| format!("{percent}%"),
                    ),
                ));
            } else {
                line.push(span(MUTED, language.text("Rảnh", "Idle")));
            }
            frame.render_widget(Paragraph::new(Line::from(line)), *rect);
        }
    }
}

fn active_job(ui: &Dashboard, slot: usize) -> Option<&Job> {
    ui.jobs
        .iter()
        .find(|job| job.active() && job.worker == Some(slot))
}

fn bar(percent: u16, width: usize, color: Color) -> Span<'static> {
    let fill = (width * usize::from(percent.min(100)) + 50) / 100;
    Span::styled(
        format!("{}{}", "━".repeat(fill), "─".repeat(width - fill)),
        style(color),
    )
}

fn dashboard_logs(frame: &mut Frame, area: Rect, ui: &mut Dashboard, visible: &[usize]) {
    let language = ui.appearance().language;
    let title = if ui.filter_logs {
        language.text("☰ Nhật ký mục đang trỏ", "☰ Selected tool log")
    } else {
        language.text("☰ Nhật ký trực tiếp", "☰ Live log")
    };
    let card = panel(
        title,
        if ui.focus == Focus::Logs {
            TEAL
        } else {
            BORDER
        },
    )
    .title_bottom(
        Line::from(vec![
            emph(PURPLE, " D "),
            span(MUTED, language.text("Mở nhật ký ", "Open log ")),
        ])
        .right_aligned(),
    );
    let body = card.inner(area);
    frame.render_widget(card, area);
    ui.hits.logs = body;
    let entries = log_entries(ui, Some(visible));
    render_log(
        frame,
        body,
        &entries,
        ui.log_offset,
        ui.appearance().language,
    );
}

fn log_entries<'a>(ui: &'a Dashboard, visible: Option<&[usize]>) -> Vec<&'a Activity> {
    let active = ui
        .filter_logs
        .then(|| {
            visible
                .map(|vis| ui.focused_from(vis))
                .unwrap_or_else(|| ui.focused())
        })
        .flatten()
        .map(|tool| &tool.id);
    ui.logs
        .iter()
        .filter(|entry| active.is_none_or(|id| &entry.id == id))
        .collect()
}

fn render_log(
    frame: &mut Frame,
    area: Rect,
    entries: &[&Activity],
    offset: usize,
    language: Language,
) {
    let visible = area.height as usize;
    let end = entries
        .len()
        .saturating_sub(offset.min(entries.len().saturating_sub(visible)));
    let lines: Vec<_> = entries[end.saturating_sub(visible)..end]
        .iter()
        .map(|entry| {
            let (label, color) = match entry.step.as_str() {
                "error" => ("×", RED),
                "warning" | "stderr" | "retry" => ("!", AMBER),
                "done" => ("✓", GREEN),
                "scan" => ("◇", TEAL),
                _ => ("›", PURPLE),
            };
            let mut parts = vec![
                span(DIM, format!("{} ", entry.at)),
                emph(color, format!("{label} ")),
            ];
            if area.width >= 48 {
                let short: String = entry.id.chars().take(19).collect();
                parts.push(span(PURPLE, format!("{short}  ")));
            }
            parts.push(span(
                if color == RED || color == AMBER {
                    color
                } else {
                    TEXT
                },
                &entry.text,
            ));
            Line::from(parts)
        })
        .collect();
    if lines.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(span(
                MUTED,
                language.text("Chưa có sự kiện.", "No events yet."),
            ))),
            area,
        );
    } else {
        frame.render_widget(Paragraph::new(lines), area);
    }
}

fn actions(frame: &mut Frame, area: Rect, ui: &mut Dashboard, visible: &[usize]) {
    let language = ui.appearance().language;
    if area.is_empty() {
        return;
    }
    let focused_eligible = ui.focused_from(visible).is_some_and(Tool::eligible);
    let any_eligible = ui
        .tools
        .iter()
        .any(|tool| ui.in_group(tool) && tool.eligible());
    let any_selected = ui
        .tools
        .iter()
        .any(|tool| ui.in_group(tool) && ui.selected.contains(&tool.id));
    let show_extra = area.height >= 3;
    let rows = if area.width >= 94 || !show_extra {
        1
    } else {
        2
    };
    let [status_area, buttons, hint] = Layout::vertical([
        Constraint::Length(u16::from(show_extra)),
        Constraint::Length(rows),
        Constraint::Fill(1),
    ])
    .areas(area);
    if show_extra {
        let [notice, path] = Layout::horizontal([Constraint::Percentage(55), Constraint::Fill(1)])
            .areas(status_area);
        frame.render_widget(
            Paragraph::new(Line::from(span(MUTED, format!(" {}", redact(&ui.status))))),
            if area.width >= 108 {
                notice
            } else {
                status_area
            },
        );
        if area.width >= 108
            && let Some(dir) = &ui.log_dir
        {
            let name = dir
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("logs");
            frame.render_widget(
                Paragraph::new(
                    Line::from(span(
                        DIM,
                        format!("{} {name} ", language.text("Nhật ký phiên", "Session log")),
                    ))
                    .right_aligned(),
                ),
                path,
            );
        }
    }
    let count = if rows == 1 { 7 } else { 4 };
    for (row, chunk) in Action::ALL.chunks(count).enumerate() {
        let button_bar = Rect {
            y: buttons.y + row as u16,
            height: 1,
            ..buttons
        };
        let widths = chunk
            .iter()
            .map(|action| Constraint::Fill(if matches!(action, Action::All) { 6 } else { 5 }));
        let cells = Layout::horizontal(widths).spacing(1).split(button_bar);
        for (column, (&action, rect)) in chunk.iter().zip(cells.iter().copied()).enumerate() {
            let index = row * count + column;
            let focused = ui.focus == Focus::Actions && index == ui.action_index;
            let disabled = match action {
                Action::Update => ui.task.is_some() || !focused_eligible,
                Action::Selected => ui.task.is_some() || !any_selected,
                Action::All => ui.task.is_some() || !any_eligible,
                Action::Refresh => ui.task.is_some(),
                _ => false,
            };
            let accent = if disabled {
                DIM
            } else {
                match action {
                    Action::Update => TEAL,
                    Action::All => AMBER,
                    Action::Jobs => PURPLE,
                    _ => TEXT,
                }
            };
            let fill = if focused {
                accent
            } else if matches!(action, Action::Update) && !disabled {
                SELECTED
            } else {
                RAISED
            };
            let label = if rect.width < 17 && matches!(action, Action::All) {
                language.text("Tất cả", "All")
            } else {
                action.label(ui.appearance().language)
            };
            let foreground = if focused { BG } else { accent };
            let mut spans = Vec::with_capacity(3);
            if rect.width >= 13 {
                spans.push(span(foreground, format!("{} ", action.icon())));
            }
            spans.push(emph(
                foreground,
                format!("{} ", action.key().to_ascii_uppercase()),
            ));
            spans.push(span(foreground, label));
            let content = Line::from(spans).centered();
            frame.render_widget(
                Paragraph::new(content).style(style(foreground).bg(fill)),
                rect,
            );
            ui.hits.actions.push((rect, index));
        }
    }
    if !hint.is_empty() {
        let text = if area.width >= 100 {
            language.text(
                "Tab đổi vùng · / tìm · O xếp · g nhóm · P kế hoạch · B tiếp tục · E sửa · X rollback · Y chẩn đoán · ? trợ giúp",
                "Tab focus · / search · O sort · g group · P plan · B resume · E repair · X rollback · Y diagnose · ? help",
            )
        } else if area.width >= 65 {
            language.text(
                "Tab vùng · / tìm · O xếp · g nhóm · E sửa · X rollback · Y chẩn đoán · ? trợ giúp",
                "Tab focus · / search · O sort · g group · E repair · X rollback · Y diagnose · ? help",
            )
        } else {
            language.text(
                "Tab đổi vùng · / tìm · O xếp · ? trợ giúp",
                "Tab focus · / search · O sort · ? help",
            )
        };
        frame.render_widget(
            Paragraph::new(Line::from(span(MUTED, format!(" {text}")))),
            hint,
        );
    }
}

fn draw_panel(frame: &mut Frame, ui: &Dashboard, panel: &Panel, area: Rect) -> (usize, Vec<Rect>) {
    let language = ui.appearance().language;
    let [heading, tabs, body, footer] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Min(4),
        Constraint::Length(if area.height >= 20 { 2 } else { 1 }),
    ])
    .areas(area);
    let (label, context, options, help): (&str, Option<&str>, Vec<&str>, &str) = match panel {
        Panel::Settings => unreachable!("Settings has its own view"),
        Panel::About => (Section::About.label(language), None, vec![], ""),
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
                    "← → đổi tab · D nhật ký · Y chẩn đoán · R khôi phục",
                    "← → switch tab · D logs · Y diagnose · R recover",
                )
            } else {
                language.text(
                    "← → đổi tab · ↑ ↓ cuộn · D nhật ký · Y chẩn đoán",
                    "← → switch tab · ↑ ↓ scroll · D logs · Y diagnose",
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
        Panel::Settings => unreachable!("Settings has its own view"),
        Panel::About => text_panel(
            frame,
            body,
            "DeguEnv",
            vec![
                Line::from(emph(
                    TEXT,
                    "DeguEnv — Universal Development Environment Manager",
                )),
                Line::from(span(MUTED, "One tool. Every runtime. Always up to date.")),
                Line::default(),
                Line::from(vec![
                    span(TEXT, language.text("Sản phẩm của ", "A product by ")),
                    emph(TEAL, env!("CARGO_PKG_AUTHORS")),
                ]),
                Line::from(span(TEAL, env!("CARGO_PKG_HOMEPAGE"))),
            ],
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
                let box_str = if checked { "[●] " } else { "[ ] " };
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
                    "downgrade" | "backup" => row.push(emph(AMBER, "  [rollback]")),
                    "unknown" => row.push(emph(AMBER, "  [?]")),
                    _ => {}
                }
                if item.tool.metadata_stale {
                    row.push(emph(AMBER, "  [◷ cache]"));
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
        Panel::Logs => {
            let block = self::panel(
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
    frame.render_widget(
        Paragraph::new(vec![Line::from(vec![
            emph(TEAL, " Esc "),
            span(TEXT, language.text("Quay lại", "Back")),
            emph(TEAL, "   Q "),
            span(TEXT, language.text("Thoát", "Quit")),
            span(MUTED, format!("   {help}")),
        ])])
        .style(style(TEXT).bg(RAISED)),
        footer,
    );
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
            field(
                &mut lines,
                language.text("Chính sách phiên bản", "Version policy"),
                &format!(
                    "{}  ·  {} {}",
                    policy
                        .range
                        .as_deref()
                        .unwrap_or_else(|| if policy.restricts() {
                            language.text("Giới hạn phiên bản", "Version constraints")
                        } else {
                            language.text("Theo nguồn cài", "Follow source")
                        }),
                    language.text("Ưu tiên", "Priority"),
                    tool.priority
                ),
            );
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

fn elapsed(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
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
                    "/ · V · O · g · Z",
                    language.text(
                        "Tìm kiếm, lọc trạng thái, sắp xếp, đổi nhóm, đổi danh mục",
                        "Search, filter status, sort, switch group, or toggle catalog",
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
                    "W · Esc",
                    language.text(
                        "Xem tác vụ hoặc dừng phiên đang chạy",
                        "Open jobs or stop the active run",
                    ),
                ),
            ][..],
        ),
        (
            language.text("Điều hướng", "Navigation"),
            &[
                (
                    "F1–F5",
                    language.text("Chuyển thẻ chính", "Switch main tabs"),
                ),
                (
                    "I · D · H",
                    language.text(
                        "Chi tiết, nhật ký hoặc lịch sử",
                        "Details, logs, or history",
                    ),
                ),
                (
                    "S",
                    language.text(
                        "Thiết lập chương trình, ngôn ngữ và giao diện",
                        "Program settings, language, and theme",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, Args, state::Log, tui::Message};
    use clap::Parser;
    use crossbeam_channel::bounded;
    use ratatui::{Terminal, backend::TestBackend};
    use std::sync::{Arc, atomic::AtomicBool};

    #[test]
    fn dashboard_keeps_actions_visible_at_short_and_wide_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let args = Args::parse_from([
            "deguenv",
            "--demo",
            "--data-dir",
            dir.path().to_str().unwrap(),
        ]);
        let app = App::load(args).unwrap();
        let log = Log::new(&app.store).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let scan = app.scanner(&log, &cancel).scan().unwrap();
        let (sender, receiver) = bounded(4);
        let mut ui = Dashboard::new(app, cancel, sender);
        ui.message(Message::Scan(Ok((scan, log, None))));
        for (width, height) in [(44, 16), (80, 24), (140, 42)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
            let content = terminal.backend().to_string();
            assert!(
                content.contains("Danh sách công cụ"),
                "{width}×{height}\n{content}"
            );
            assert!(
                content.contains("Claude Code"),
                "{width}×{height}\n{content}"
            );
            assert!(content.contains("Q Thoát"), "{width}×{height}\n{content}");
            assert_eq!(ui.hits.actions.len(), Action::ALL.len());
            if width >= 108 {
                assert!(content.contains("Chi tiết công cụ"), "{content}");
                assert!(content.contains("claude update"), "{content}");
            }
        }
        ui.show(Panel::Info);
        ui.tab = 1;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
        assert!(terminal.backend().to_string().contains("claude update"));
        ui.open_section(Section::Settings);
        let mut terminal = Terminal::new(TestBackend::new(140, 42)).unwrap();
        ui.edit_settings(super::super::settings::Edit::Change(0, 1));
        ui.edit_settings(super::super::settings::Edit::Change(1, 1));
        terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
        let screen = terminal.backend().to_string();
        assert!(
            screen.contains("Language") && screen.contains("English"),
            "{screen}"
        );
        assert!(
            screen.contains("Theme") && screen.contains("Light"),
            "{screen}"
        );
        assert!(!screen.contains("P PHP portable"), "{screen}");
        assert_eq!(ui.hits.navigation.len(), Section::ALL.len());
        assert_eq!(
            terminal.backend().buffer()[(0, 0)].bg,
            light_color(BG, true)
        );
        ui.key(
            crossterm::event::KeyCode::F(5),
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();
        assert!(ui.section() == Section::About);
        let mut terminal = Terminal::new(TestBackend::new(44, 16)).unwrap();
        terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
        let screen = terminal.backend().to_string();
        assert_eq!(ui.hits.navigation.len(), Section::ALL.len());
        assert!(screen.contains("DeguEnv"), "{screen}");
        assert!(screen.contains("Sản phẩm của KonexForge"), "{screen}");
        assert!(screen.contains("https://konexforge.com/"), "{screen}");
        ui.open_section(Section::Tools);
        let php = ui
            .visible()
            .iter()
            .position(|index| ui.tools[*index].id == "php")
            .unwrap();
        ui.cursor.select(Some(php));
        ui.action(Action::Update).unwrap();
        assert!(ui.task.is_some());
        assert!(ui.panel.is_none());
        assert_eq!(ui.jobs[0].id, "php");
        ui.cancel.store(true, Ordering::Relaxed);
        drop(receiver);
        ui.join();
    }

    #[test]
    fn sort_group_plan_preview_php_tab_and_monochrome_work() {
        let dir = tempfile::tempdir().unwrap();
        let args = Args::parse_from([
            "deguenv",
            "--demo",
            "--color",
            "never",
            "--data-dir",
            dir.path().to_str().unwrap(),
        ]);
        let app = App::load(args).unwrap();
        let log = Log::new(&app.store).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let scan = app.scanner(&log, &cancel).scan().unwrap();
        let (sender, _receiver) = bounded(16);
        let mut ui = Dashboard::new(app, cancel, sender);
        ui.message(Message::Scan(Ok((scan, log, None))));

        // Monochrome strips RGB colors
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
        assert_eq!(terminal.backend().buffer()[(0, 0)].bg, Color::Reset);
        assert_eq!(terminal.backend().buffer()[(0, 0)].fg, Color::Reset);

        // Sort by status puts outdated tools first
        ui.key(
            crossterm::event::KeyCode::Char('o'),
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();
        let first = ui.tools[ui.visible()[0]].status;
        assert_eq!(first, Status::Outdated);

        // Live worker scaling
        let before = ui.worker_limit();
        ui.key(
            crossterm::event::KeyCode::Char('+'),
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();
        assert_eq!(ui.worker_limit(), (before + 1).min(16));

        // Group cycling narrows list and returns to all
        let all_count = ui.visible().len();
        ui.key(
            crossterm::event::KeyCode::Char('g'),
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();
        assert!(ui.active_group.is_some());
        assert!(ui.visible().len() < all_count);
        while ui.active_group.is_some() {
            ui.cycle_group();
        }
        assert_eq!(ui.visible().len(), all_count);

        // Plan preview allows toggling items
        ui.key(
            crossterm::event::KeyCode::Char('p'),
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();
        assert!(matches!(ui.panel, Some(Panel::Review { .. })));
        terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
        let screen = terminal.backend().to_string();
        assert!(screen.contains("Kế hoạch thực thi"), "{screen}");
        ui.key(
            crossterm::event::KeyCode::Char(' '),
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();
        if let Some(Panel::Review { enabled, .. }) = &ui.panel {
            assert!(!enabled[0]);
        }
        ui.key(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();

        // PHP Info has 5 tabs including PHP Runtime
        let php = ui
            .visible()
            .iter()
            .position(|index| ui.tools[*index].id == "php")
            .unwrap();
        ui.cursor.select(Some(php));
        ui.show(Panel::Info);
        assert_eq!(ui.info_tabs(), 5);
        ui.tab = 4;
        terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
        let screen = terminal.backend().to_string();
        assert!(screen.contains("PHP Runtime"), "{screen}");
        assert!(screen.contains("Build / ABI"), "{screen}");
    }
}
