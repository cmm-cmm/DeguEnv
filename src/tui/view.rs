mod about;
mod docker_screen;
mod panels;
mod settings_screen;
mod theme;

use self::theme::{
    ALTERNATE, AMBER, BG, BORDER, DIM, GREEN, MUTED, PURPLE, RAISED, RED, SELECTED, SURFACE, TEAL,
    TEXT, bar, elapsed, emph, indeterminate_bar, panel, source_icon, span, spinner_frame, stage,
    status, strong, style, theme_color,
};
use super::{Action, Activity, Dashboard, Filter, Focus, HitAreas, Job, Panel, Section, SortOrder};
use crate::{
    engine,
    model::{Language, Status, Theme, Tool},
    process::{redact, safe_args},
    state::Outcome,
};
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Cell, Clear, Paragraph, Row, Table, Wrap},
};
use std::{cmp::Reverse, collections::HashMap, sync::atomic::Ordering};

fn spinner(ui: &Dashboard) -> &'static str {
    spinner_frame(ui.tick)
}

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
    let active_theme = ui.appearance().theme;
    if active_theme != Theme::Dark {
        for cell in &mut frame.buffer_mut().content {
            cell.fg = theme_color(active_theme, cell.fg, false);
            cell.bg = theme_color(active_theme, cell.bg, true);
        }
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
        let line = if ui.settings_exit.is_some() {
            language.text("S lưu · D bỏ · Esc hủy", "S save · D discard · Esc")
        } else if area.width >= 22 {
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
        } else if matches!(panel, Panel::Docker) {
            docker_screen::draw(frame, ui, area);
        } else {
            (ui.hits.panel_scroll_max, ui.hits.tabs) = panels::draw_panel(frame, ui, panel, area);
            if ui.update.confirm {
                about::confirm(frame, area, ui);
            }
        }
    } else {
        dashboard(frame, ui, area);
    }
}

fn navigation(frame: &mut Frame, ui: &mut Dashboard, area: Rect) {
    frame.render_widget(Block::default().style(style(TEXT).bg(BG)), area);
    let active = ui.section();
    let language = ui.appearance().language;
    // Pick the richest tab style that fits: keys and separators first, then
    // without separators, then labels only, so no tab is ever cut off.
    let needed = |keys: bool, gap: u16| -> u16 {
        let tabs: u16 = Section::ALL
            .into_iter()
            .map(|section| {
                let name = section.label(language).chars().count() as u16;
                let chrome = if keys { 5 } else { 2 };
                name + chrome + if section == active { 2 } else { 0 }
            })
            .sum();
        tabs + gap * (Section::ALL.len() as u16 - 1)
    };
    let (show_keys, spacing, roomy) = [
        (true, 1, true),
        (true, 0, true),
        (false, 1, true),
        (false, 0, true),
    ]
    .into_iter()
    .find(|(keys, gap, _)| needed(*keys, *gap) <= area.width)
    .unwrap_or((false, 0, false));
    let mut x = area.x;
    let update = ui.update.available().is_some();
    for (idx, section) in Section::ALL.into_iter().enumerate() {
        let is_active = active == section;
        // A new DeguEnv marks the About tab in place of its trailing space.
        let marked = update && section == Section::About;
        let end = if marked {
            emph(AMBER, "↑")
        } else {
            span(DIM, " ")
        };
        let name = section.label(language);
        let spans = if show_keys {
            let key = format!("F{} ", idx + 1);
            if is_active {
                vec![emph(TEAL, " ▪ "), span(DIM, key), emph(TEXT, name), end]
            } else {
                vec![span(DIM, format!(" {key}")), span(MUTED, name), end]
            }
        } else if roomy {
            if is_active {
                vec![emph(TEAL, " ▪ "), emph(TEXT, name), end]
            } else {
                vec![span(MUTED, format!(" {name}")), end]
            }
        } else if is_active {
            vec![emph(TEAL, name)]
        } else {
            vec![span(if marked { AMBER } else { MUTED }, name)]
        };
        let text_len: usize = spans.iter().map(|s| s.content.chars().count()).sum();
        let width = (text_len as u16).min(area.right().saturating_sub(x));
        if width == 0 {
            break;
        }
        let rect = Rect { x, width, ..area };
        let bg = if is_active { SELECTED } else { BG };
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(style(TEXT).bg(bg)),
            rect,
        );
        ui.hits.navigation.push((rect, section));
        x = x.saturating_add(width);
        if idx + 1 < Section::ALL.len() && spacing > 0 && x < area.right() {
            {
                frame.render_widget(
                    Paragraph::new(Line::from(span(BORDER, "│"))).style(style(BORDER).bg(BG)),
                    Rect {
                        x,
                        width: 1,
                        ..area
                    },
                );
            }
            x = x.saturating_add(spacing);
        }
    }
    let remaining = area.right().saturating_sub(x);
    if remaining >= 18 {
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
                    if ui.from_snapshot {
                        language.text("Đang làm mới…", "Refreshing…")
                    } else {
                        language.text("Đang quét…", "Scanning…")
                    }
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
                .filter(|tool| {
                    ui.in_group(tool)
                        && matches!(tool.status, Status::CheckFailed | Status::UpdateFailed)
                })
                .count();
            if errors > 0 {
                Line::from(vec![
                    emph(
                        AMBER,
                        if updatable > 0 {
                            format!("↑ {updatable}  ")
                        } else {
                            String::new()
                        },
                    ),
                    emph(RED, format!("× {errors} {} ", language.text("lỗi", "err"))),
                ])
            } else if updatable > 0 {
                Line::from(emph(
                    AMBER,
                    format!("↑ {updatable} {} ", language.text("bản mới", "updates")),
                ))
            } else if !ui.tools.is_empty() {
                Line::from(emph(
                    GREEN,
                    format!("✓ {} ", language.text("Mới nhất", "Up to date")),
                ))
            } else {
                Line::default()
            }
        };
        frame.render_widget(
            Paragraph::new(badge.right_aligned()).style(style(TEXT).bg(BG)),
            badge_rect,
        );
    }
}

/// Draws a confirmation dialog and returns its buttons: accept, then cancel.
/// `spare` adds rows for text that wraps earlier than its width suggests.
fn popup(
    frame: &mut Frame,
    area: Rect,
    title: String,
    lines: Vec<Line<'static>>,
    spare: u16,
    language: Language,
) -> Vec<(Rect, bool)> {
    let t = |vi, en| language.text(vi, en);
    let width = area.width.saturating_sub(4).min(90);
    let text_width = usize::from(width.saturating_sub(4)).max(1);
    let text_height: usize = lines
        .iter()
        .map(|line| line.width().div_ceil(text_width).max(1))
        .sum();
    let text_height = text_height as u16 + spare;
    let height = (text_height + 4).min(area.height.saturating_sub(2));
    let [popup] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    let [popup] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(popup);
    frame.render_widget(Clear, popup);
    let block = panel(title, AMBER);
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
    vec![(accept_rect, true), (cancel_rect, false)]
}

fn dashboard(frame: &mut Frame, ui: &mut Dashboard, area: Rect) {
    let tall = area.height >= 30;
    let wide = area.width >= 108;
    let footer_height = if area.height >= 22 {
        if area.width >= 96 { 5 } else { 6 }
    } else if area.height >= 15 {
        4
    } else {
        2
    };
    let activity_height = if area.height >= 38 {
        10
    } else if tall {
        7
    } else if area.height >= 24 {
        5
    } else if area.height >= 19 {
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
        Paragraph::new(Line::from(vec![emph(TEAL, " ▪ "), emph(TEXT, text)]))
            .style(style(TEXT).bg(SURFACE)),
        name,
    );
    let mut right = vec![emph(flag, mode)];
    if area.width >= 56 {
        right.push(span(MUTED, concat!("  v", env!("CARGO_PKG_VERSION"))));
    }
    right.push(span(MUTED, " "));
    frame.render_widget(
        Paragraph::new(Line::from(right).right_aligned()).style(style(TEXT).bg(SURFACE)),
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
            } else if ui.docker.run.is_some() {
                (
                    format!(
                        "{spin} {}",
                        language.text("Đang cập nhật Docker", "Updating Docker")
                    ),
                    PURPLE,
                )
            } else if ui.docker.listing || ui.docker.checking {
                (
                    format!(
                        "{spin} {}",
                        language.text("Đang kiểm tra Docker", "Checking Docker")
                    ),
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
                        .text("▪ Tạm dừng hàng đợi", "▪ Queue paused")
                        .to_owned(),
                    AMBER,
                )
            } else if ui.task.is_some() {
                (
                    format!("{spin} {}", language.text("Đang cập nhật", "Updating")),
                    PURPLE,
                )
            } else {
                (language.text("• Sẵn sàng", "• Ready").to_owned(), GREEN)
            };
        let mut parts = vec![emph(color, format!(" {state_text}"))];
        if (ui.scanning || ui.task.is_some() || ui.diagnosing)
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
            language.text("▪ Đã cài", "▪ Installed"),
            if updatable > 0 {
                format!("{installed}  ↑ {updatable}")
            } else {
                installed.to_string()
            },
            TEAL,
        ),
        Metric::new(
            language.text("✓ Đã chọn", "✓ Selected"),
            format!("{selected}/{eligible}"),
            AMBER,
        ),
        Metric::new(
            "▸ Worker",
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
                language.text("× Hoàn tất", "× Completed")
            } else {
                language.text("✓ Hoàn tất", "✓ Completed")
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
        language.text("▪ Danh sách công cụ", "▪ Tools"),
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
                    (TEAL, SELECTED)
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
                (PURPLE, SELECTED)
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
                (AMBER, SELECTED)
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
                (TEAL, SELECTED)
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
                    (TEAL, SELECTED)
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
                    "· Chưa tìm thấy công cụ. Nhấn R để quét lại.",
                    "· No tools found. Press R to rescan.",
                )
            } else {
                language.text(
                    "· Bộ lọc hiện tại chưa có kết quả.",
                    "· No tools match this filter.",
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
        widths.push(Constraint::Length(15));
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
                label = language.text("~ Chờ khóa", "~ Locked");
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
                format!("~ {}", redact(&tool.name))
            } else {
                redact(&tool.name)
            };
            if tool.priority > 0 {
                name.push_str(&format!(" P{}", tool.priority));
            }
            let mut cells = vec![
                Cell::from(if chosen {
                    "•"
                } else if tool.eligible() {
                    "◦"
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

fn inspector(frame: &mut Frame, area: Rect, tool: Option<&Tool>, language: Language) {
    let card = panel(
        language.text("▪ Chi tiết công cụ", "▪ Tool details"),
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
                    language.text("› Lệnh cập nhật", "› Update command"),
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
                emph(TEAL, " I "),
                span(MUTED, language.text("Chi tiết  ·  ", "Details  ·  ")),
                emph(PURPLE, "Y "),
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

fn dashboard_workers(frame: &mut Frame, area: Rect, ui: &Dashboard) {
    let language = ui.appearance().language;
    let counts = counts(&ui.jobs);
    let card = panel("▸ Worker", BORDER).title_bottom(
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
        let active_credit: usize = ui
            .jobs
            .iter()
            .filter(|job| job.active())
            .map(|job| {
                job.percent.map_or_else(
                    || match job.stage.as_str() {
                        "verify" => 90,
                        "install" | "activate" => 75,
                        "verify-hash" | "extract" => 65,
                        "elevate" => 40,
                        "update" | "download" | "demo" => 25,
                        _ => 10,
                    },
                    usize::from,
                )
            })
            .sum();
        let raw_done = ((counts.done * 100 + active_credit) / ui.jobs.len()).min(100) as u16;
        let done = if ui.task.is_some() {
            raw_done.min(99)
        } else {
            raw_done
        };
        let length = usize::from(body.width.saturating_sub(18).clamp(2, 20));
        Line::from(vec![
            emph(PURPLE, format!("{}/{} ", counts.active, ui.worker_limit())),
            span(
                MUTED,
                format!("{} {}  ", counts.queued, language.text("chờ", "queued")),
            ),
            if ui.task.is_some() && counts.done == 0 && active_credit <= 25 {
                indeterminate_bar(ui.tick, length, TEAL)
            } else {
                bar(done, length, TEAL)
            },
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
                        || {
                            format!(
                                "{} {}",
                                stage(&job.stage, ui.appearance().language),
                                elapsed(job.elapsed())
                            )
                        },
                        |percent| {
                            format!("{} {percent}%", stage(&job.stage, ui.appearance().language))
                        },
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

fn dashboard_logs(frame: &mut Frame, area: Rect, ui: &mut Dashboard, visible: &[usize]) {
    let language = ui.appearance().language;
    let title = if ui.filter_logs {
        language.text("▪ Nhật ký mục đang trỏ", "▪ Selected tool log")
    } else {
        language.text("▪ Nhật ký trực tiếp", "▪ Live log")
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
                "scan" => ("◦", TEAL),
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

    let bordered_dock = area.height >= 5;
    let rows: u16 = if area.width >= 96 || area.height < 4 {
        1
    } else {
        2
    };

    let (status_area, buttons_area, divider_area, hint_area) = if bordered_dock {
        let dock_height = rows + 2;
        let [status_rect, dock_rect, hint_rect] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(dock_height),
            Constraint::Fill(1),
        ])
        .areas(area);
        let dock_block = panel(
            language.text("Điều khiển", "Actions"),
            if ui.focus == Focus::Actions {
                TEAL
            } else {
                BORDER
            },
        );
        let inner = dock_block.inner(dock_rect);
        frame.render_widget(dock_block, dock_rect);
        (Some(status_rect), inner, None, Some(hint_rect))
    } else if area.height == 4 {
        if rows == 1 {
            let [status_rect, btn_rect, div_rect, hint_rect] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(area);
            (Some(status_rect), btn_rect, Some(div_rect), Some(hint_rect))
        } else {
            let [btn_rect, div_rect, hint_rect] = Layout::vertical([
                Constraint::Length(2),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(area);
            (None, btn_rect, Some(div_rect), Some(hint_rect))
        }
    } else {
        let [btn_rect, hint_rect] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        (None, btn_rect, None, Some(hint_rect))
    };

    if let Some(status_rect) = status_area {
        let [notice, path] = Layout::horizontal([Constraint::Percentage(55), Constraint::Fill(1)])
            .areas(status_rect);
        let mut line = vec![span(MUTED, format!(" {}", redact(&ui.status)))];
        if let Some(version) = ui.update.available() {
            line.push(emph(
                AMBER,
                format!(
                    "  ↑ DeguEnv {version} {}",
                    language.text("(F6 để cập nhật)", "(F6 to update)")
                ),
            ));
        }
        frame.render_widget(
            Paragraph::new(Line::from(line)),
            if area.width >= 108 {
                notice
            } else {
                status_rect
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
    let dock_bg = if bordered_dock { SURFACE } else { BG };
    for (row, chunk) in Action::ALL.chunks(count).enumerate() {
        let button_bar = Rect {
            y: buttons_area.y + row as u16,
            height: 1,
            ..buttons_area
        };
        let mut widths: Vec<Constraint> = chunk
            .iter()
            .map(|action| {
                Constraint::Fill(if rows == 1 && matches!(action, Action::All) {
                    7
                } else {
                    5
                })
            })
            .collect();
        while rows == 2 && widths.len() < 4 {
            widths.push(Constraint::Fill(5));
        }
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
            let key_accent = if disabled {
                DIM
            } else {
                match action {
                    Action::Update => TEAL,
                    Action::All => AMBER,
                    Action::Jobs => PURPLE,
                    Action::Exit => RED,
                    _ => TEAL,
                }
            };
            let fill = if focused {
                SELECTED
            } else if disabled {
                dock_bg
            } else if matches!(action, Action::Update) {
                SELECTED
            } else if rows == 1 {
                RAISED
            } else {
                dock_bg
            };
            let label = if rect.width < 17 && matches!(action, Action::All) {
                language.text("Tất cả", "All")
            } else {
                action.label(language)
            };
            let key_str = format!("{} ", action.key().to_ascii_uppercase());
            let spans = if focused {
                vec![emph(TEAL, "▸ "), emph(TEAL, key_str), emph(TEXT, label)]
            } else if disabled {
                vec![span(DIM, key_str), span(DIM, label)]
            } else if matches!(action, Action::Update) {
                vec![emph(TEAL, key_str), emph(TEXT, label)]
            } else {
                vec![emph(key_accent, key_str), span(TEXT, label)]
            };
            let content = Line::from(spans).centered();
            frame.render_widget(Paragraph::new(content).style(style(TEXT).bg(fill)), rect);
            ui.hits.actions.push((rect, index));
        }
    }

    if let Some(div_rect) = divider_area {
        let line = "─".repeat(usize::from(div_rect.width));
        frame.render_widget(Paragraph::new(line).style(style(BORDER).bg(BG)), div_rect);
    }

    if let Some(hint_rect) = hint_area
        && !hint_rect.is_empty()
    {
        let items: &[(&str, &str)] = if area.width >= 108 {
            if language == Language::Vi {
                &[
                    ("Tab", "đổi vùng"),
                    ("/", "tìm"),
                    ("O", "xếp"),
                    ("g", "nhóm"),
                    ("P", "kế hoạch"),
                    ("B", "tiếp tục"),
                    ("E", "sửa"),
                    ("X", "rollback"),
                    ("Y", "chẩn đoán"),
                    ("C", "Docker"),
                    ("?", "trợ giúp"),
                ]
            } else {
                &[
                    ("Tab", "focus"),
                    ("/", "search"),
                    ("O", "sort"),
                    ("g", "group"),
                    ("P", "plan"),
                    ("B", "resume"),
                    ("E", "repair"),
                    ("X", "rollback"),
                    ("Y", "diagnose"),
                    ("C", "Docker"),
                    ("?", "help"),
                ]
            }
        } else if area.width >= 68 {
            if language == Language::Vi {
                &[
                    ("Tab", "vùng"),
                    ("/", "tìm"),
                    ("O", "xếp"),
                    ("g", "nhóm"),
                    ("P", "kế hoạch"),
                    ("Y", "chẩn đoán"),
                    ("?", "trợ giúp"),
                ]
            } else {
                &[
                    ("Tab", "focus"),
                    ("/", "search"),
                    ("O", "sort"),
                    ("g", "group"),
                    ("P", "plan"),
                    ("Y", "diagnose"),
                    ("?", "help"),
                ]
            }
        } else if language == Language::Vi {
            &[
                ("Tab", "vùng"),
                ("/", "tìm"),
                ("O", "xếp"),
                ("?", "trợ giúp"),
            ]
        } else {
            &[
                ("Tab", "focus"),
                ("/", "search"),
                ("O", "sort"),
                ("?", "help"),
            ]
        };
        // Show whole hints only and always keep the last one (help): drop
        // hints from the end of the list until the rest fits.
        let item_width =
            |(key, label): &(&str, &str)| key.chars().count() + label.chars().count() + 4;
        let budget = usize::from(hint_rect.width).saturating_sub(1);
        let (last, rest) = items.split_last().expect("hint list is never empty");
        let mut used = item_width(last);
        let mut shown: Vec<&(&str, &str)> = Vec::new();
        for item in rest {
            if used + item_width(item) > budget {
                break;
            }
            used += item_width(item);
            shown.push(item);
        }
        shown.push(last);
        let mut spans = Vec::with_capacity(shown.len() * 3 + 1);
        spans.push(span(DIM, " "));
        for (i, (key, label)) in shown.into_iter().enumerate() {
            if i > 0 {
                spans.push(span(DIM, "   "));
            }
            spans.push(emph(TEAL, *key));
            spans.push(span(MUTED, format!(" {label}")));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(style(MUTED).bg(BG)),
            hint_rect,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, Args, state::Log, tui::Message};
    use clap::Parser;
    use crossbeam_channel::bounded;
    use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::{Terminal, backend::TestBackend};
    use std::sync::{Arc, atomic::AtomicBool};

    #[test]
    fn navigation_labels_match_function_keys_and_mouse_tabs() {
        let dir = tempfile::tempdir().unwrap();
        let args = Args::parse_from([
            "deguenv",
            "--demo",
            "--data-dir",
            dir.path().to_str().unwrap(),
        ]);
        let app = App::load(args).unwrap();
        let (sender, _receiver) = bounded(4);
        let mut ui = Dashboard::new(app, Arc::new(AtomicBool::new(false)), sender);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let tabs = [
            (1, Section::Tools, "F1 Công cụ", "F1 Tools"),
            (2, Section::Jobs, "F2 Tác vụ", "F2 Jobs"),
            (3, Section::History, "F3 Lịch sử", "F3 History"),
            (4, Section::Settings, "F4 Cài đặt", "F4 Settings"),
            (5, Section::Docker, "F5 Docker", "F5 Docker"),
            (6, Section::About, "F6 Giới thiệu", "F6 About"),
        ];

        for (key, section, vietnamese, english) in tabs {
            ui.open_section(Section::Tools);
            ui.app.config.ui.language = Language::Vi;
            ui.key(KeyCode::F(key), KeyModifiers::NONE).unwrap();
            assert!(ui.section() == section, "F{key} opened the wrong tab");
            terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
            let screen = terminal.backend().to_string();
            let header = screen.lines().next().unwrap();
            assert!(header.contains(vietnamese), "{header}");

            ui.open_section(Section::Tools);
            ui.app.config.ui.language = Language::En;
            terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
            let (rect, _) = ui.hits.navigation[usize::from(key - 1)];
            ui.mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: rect.x,
                row: rect.y,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
            assert!(
                ui.section() == section,
                "F{key} mouse tab opened the wrong screen"
            );
            terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
            let screen = terminal.backend().to_string();
            let header = screen.lines().next().unwrap();
            assert!(header.contains(english), "{header}");
        }
    }

    #[test]
    fn settings_confirm_navigation_and_quit_without_losing_the_draft() {
        use crate::tui::settings::Edit;

        let dir = tempfile::tempdir().unwrap();
        let args = Args::parse_from([
            "deguenv",
            "--demo",
            "--data-dir",
            dir.path().to_str().unwrap(),
        ]);
        let app = App::load(args).unwrap();
        let (sender, _receiver) = bounded(4);
        let mut ui = Dashboard::new(app, Arc::new(AtomicBool::new(false)), sender);
        let mut terminal = Terminal::new(TestBackend::new(44, 16)).unwrap();
        let key = |ui: &mut Dashboard, code| ui.key(code, KeyModifiers::NONE).unwrap();
        let click = |ui: &mut Dashboard, rect: Rect| {
            ui.mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: rect.x,
                row: rect.y,
                modifiers: KeyModifiers::NONE,
            })
            .unwrap();
        };

        key(&mut ui, KeyCode::F(4));
        ui.edit_settings(Edit::Change(1, 1));
        let changed_theme = ui.appearance().theme;
        key(&mut ui, KeyCode::F(5));
        key(&mut ui, KeyCode::F(5));
        assert!(ui.section() == Section::Settings && ui.settings_exit.is_some());
        key(&mut ui, KeyCode::Esc);
        assert!(ui.settings.as_ref().unwrap().dirty() && ui.settings_exit.is_none());

        terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
        let (jobs, _) = ui.hits.navigation[1];
        click(&mut ui, jobs);
        assert!(ui.section() == Section::Settings && ui.settings_exit.is_some());
        terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
        let screen = terminal.backend().to_string();
        assert!(screen.contains("S Lưu") && screen.contains("D Bỏ") && screen.contains("Esc Hủy"));
        let (save, _) = ui.hits.settings[0];
        click(&mut ui, save);
        assert!(ui.section() == Section::Jobs && ui.settings.is_none());
        assert_eq!(ui.app.config.ui.theme, changed_theme);

        key(&mut ui, KeyCode::F(4));
        ui.edit_settings(Edit::Change(1, 1));
        key(&mut ui, KeyCode::Esc);
        assert!(ui.section() == Section::Settings && ui.settings_exit.is_some());
        key(&mut ui, KeyCode::Char('d'));
        assert!(ui.section() == Section::Tools && ui.settings.is_none());
        assert_eq!(ui.app.config.ui.theme, changed_theme);

        key(&mut ui, KeyCode::F(4));
        ui.edit_settings(Edit::Change(1, 1));
        let path = ui.app.store.data.join("settings.json");
        let lock_name = format!("config:{}", crate::php::path_key(&path));
        let lock = ui.app.store.lock(&lock_name).unwrap().unwrap();
        key(&mut ui, KeyCode::Char('q'));
        assert!(!ui.exiting && ui.settings_exit.is_some());
        key(&mut ui, KeyCode::Char('s'));
        assert!(!ui.exiting && ui.settings_exit.is_some());
        assert!(ui.settings.as_ref().unwrap().dirty());
        drop(lock);
        key(&mut ui, KeyCode::Char('s'));
        assert!(ui.exiting && ui.settings_exit.is_none());
        assert!(ui.app.config.ui.theme != changed_theme);
    }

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
            theme_color(Theme::Light, BG, true)
        );
        ui.key(
            crossterm::event::KeyCode::F(6),
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();
        ui.key(KeyCode::Char('d'), KeyModifiers::NONE).unwrap();
        assert!(ui.section() == Section::About);
        let mut terminal = Terminal::new(TestBackend::new(44, 16)).unwrap();
        terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
        let screen = terminal.backend().to_string();
        assert_eq!(ui.hits.navigation.len(), Section::ALL.len());
        assert!(screen.contains("DeguEnv"), "{screen}");
        assert!(screen.contains("Sản phẩm của KonexForge"), "{screen}");
        assert!(
            screen.contains("https://deguenv.konexforge.com/"),
            "{screen}"
        );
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

        // Inline policy mutation in Info panel
        ui.tab = 0;
        ui.key(
            crossterm::event::KeyCode::Char('m'),
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();
        assert_eq!(ui.app.config.policies["php"].same_major, Some(true));
        ui.key(
            crossterm::event::KeyCode::Char('+'),
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();
        assert_eq!(ui.app.config.policies["php"].priority, 1);
        ui.key(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();

        // Action::All triggers MAJOR confirmation Review panel in demo (cargo:ripgrep 14 -> 15)
        ui.action(Action::All).unwrap();
        assert!(matches!(ui.panel, Some(Panel::Review { .. })));
        assert!(ui.task.is_none());
        ui.key(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();

        // Save selection as group via Shift+G
        ui.key(
            crossterm::event::KeyCode::Char('G'),
            crossterm::event::KeyModifiers::SHIFT,
        )
        .unwrap();
        assert!(matches!(ui.panel, Some(Panel::SaveGroup { .. })));
        for ch in "MyStack".chars() {
            ui.key(
                crossterm::event::KeyCode::Char(ch),
                crossterm::event::KeyModifiers::NONE,
            )
            .unwrap();
        }
        ui.key(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        )
        .unwrap();
        assert!(ui.app.config.groups.contains_key("MyStack"));
        assert_eq!(ui.active_group.as_deref(), Some("MyStack"));

        // Quick-cycle all 5 themes via Ctrl+T
        let mut seen_themes = Vec::new();
        for _ in 0..Theme::ALL.len() {
            seen_themes.push(ui.appearance().theme);
            ui.key(
                crossterm::event::KeyCode::Char('t'),
                crossterm::event::KeyModifiers::CONTROL,
            )
            .unwrap();
        }
        assert_eq!(seen_themes, Theme::ALL);
        assert_eq!(ui.appearance().theme, Theme::Dark);

        // Progress tracking transitions 100% download into active install stage without sticking at 100%
        ui.jobs = vec![Job {
            id: "node".into(),
            name: "Node.js".into(),
            version: "26.8.1 → 26.12.1".into(),
            manager: "winget".into(),
            stage: "queued".into(),
            output: String::new(),
            outcome: None,
            percent: None,
            worker: None,
            started: None,
            elapsed: None,
        }];
        ui.progress(crate::engine::Progress {
            id: "node".into(),
            step: "start".into(),
            message: "Đã nhận tác vụ".into(),
            outcome: None,
        });
        ui.progress(crate::engine::Progress {
            id: "node".into(),
            step: "stdout".into(),
            message: "Downloading installer 64%".into(),
            outcome: None,
        });
        assert_eq!(ui.jobs[0].stage, "download");
        assert_eq!(ui.jobs[0].percent, Some(64));
        ui.progress(crate::engine::Progress {
            id: "node".into(),
            step: "stdout".into(),
            message: "Downloading installer 100%".into(),
            outcome: None,
        });
        assert_eq!(ui.jobs[0].stage, "install");
        assert_eq!(ui.jobs[0].percent, None);
        ui.progress(crate::engine::Progress {
            id: "node".into(),
            step: "done".into(),
            message: "Updated".into(),
            outcome: Some(Outcome::Updated),
        });
        assert_eq!(ui.jobs[0].outcome, Some(Outcome::Updated));
        assert_eq!(ui.jobs[0].percent, None);
    }

    #[test]
    fn docker_tab_lists_confirms_and_updates_demo_containers() {
        let dir = tempfile::tempdir().unwrap();
        let args = Args::parse_from([
            "deguenv",
            "--demo",
            "--data-dir",
            dir.path().to_str().unwrap(),
        ]);
        let app = App::load(args).unwrap();
        let (sender, receiver) = bounded(256);
        let mut ui = Dashboard::new(app, Arc::new(AtomicBool::new(false)), sender);
        let drain = |ui: &mut Dashboard, until: &dyn Fn(&Dashboard) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !until(ui) && std::time::Instant::now() < deadline {
                if let Ok(message) = receiver.recv_timeout(std::time::Duration::from_millis(50)) {
                    ui.message(message);
                }
            }
            assert!(until(ui), "timed out");
        };
        ui.key(KeyCode::Char('c'), KeyModifiers::NONE).unwrap();
        assert!(ui.section() == Section::Docker);
        drain(&mut ui, &|ui| {
            !ui.docker.busy() && !ui.docker.containers.is_empty()
        });
        for (width, height) in [(44, 16), (80, 24), (140, 42)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
            let screen = terminal.backend().to_string();
            assert!(screen.contains("erp-api-1"), "{width}×{height}\n{screen}");
            assert!(screen.contains("Có bản mới"), "{width}×{height}\n{screen}");
            assert!(
                screen.contains("Esc Quay lại"),
                "{width}×{height}\n{screen}"
            );
            if width >= 80 {
                assert!(screen.contains("F5 Docker") && screen.contains("F6 Giới thiệu"));
            }
            if width >= 140 {
                assert!(
                    screen.contains("docker compose -p konexforge-erp"),
                    "{screen}"
                );
            }
        }
        // A container that cannot be recreated safely explains why instead.
        let blocked = ui
            .docker
            .containers
            .iter()
            .position(|c| c.blocker.is_some())
            .unwrap();
        ui.docker.cursor = blocked;
        ui.key(KeyCode::Char('u'), KeyModifiers::NONE).unwrap();
        assert!(ui.docker.confirm.is_none());
        assert!(ui.status.contains("--rm"), "{}", ui.status);
        // Confirm, cancel, then confirm and run the focused update.
        ui.docker.cursor = 0;
        ui.key(KeyCode::Char('u'), KeyModifiers::NONE).unwrap();
        assert_eq!(ui.docker.confirm.as_ref().map(Vec::len), Some(1));
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| draw(frame, &mut ui)).unwrap();
        let screen = terminal.backend().to_string();
        assert!(screen.contains("Cập nhật 1 container"), "{screen}");
        assert_eq!(ui.hits.confirm.len(), 2);
        // Clicking the top navigation bar while the confirm modal is open must
        // not switch sections or leave the modal stuck behind another tab.
        let tools_nav = ui
            .hits
            .navigation
            .iter()
            .find(|(_, section)| *section == Section::Tools)
            .unwrap()
            .0;
        ui.mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: tools_nav.x,
            row: tools_nav.y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
        assert!(ui.section() == Section::Docker);
        assert!(ui.docker.confirm.is_some());
        ui.key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
        assert!(ui.docker.confirm.is_none() && ui.section() == Section::Docker);
        ui.key(KeyCode::Char('u'), KeyModifiers::NONE).unwrap();
        ui.key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
        assert!(ui.docker.run.is_some());
        drain(&mut ui, &|ui| ui.docker.run.is_none());
        let name = ui.docker.containers[0].name.clone();
        assert!(matches!(
            ui.docker.outcomes.get(&name),
            Some(super::super::docker_tab::Outcome::Updated(_))
        ));
        assert_eq!(ui.docker.containers[0].check, crate::docker::Check::Current);
        assert!(!ui.docker.logs.is_empty());
        // Every updatable container can be queued at once with A.
        ui.key(KeyCode::Char('a'), KeyModifiers::NONE).unwrap();
        let queued = ui.docker.confirm.take().unwrap();
        assert!(queued.len() >= 2);
        assert!(!queued.contains(&ui.docker.containers[blocked].id));
        // Search (/), status filter (V), and Esc clearing work inside Docker tab.
        ui.key(KeyCode::Char('/'), KeyModifiers::NONE).unwrap();
        assert!(ui.docker.searching);
        for ch in "nginx".chars() {
            ui.key(KeyCode::Char(ch), KeyModifiers::NONE).unwrap();
        }
        ui.key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
        assert!(!ui.docker.searching);
        assert_eq!(ui.docker.visible().len(), 1);
        assert_eq!(ui.docker.focused().unwrap().name, "nginx-proxy");
        ui.key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
        assert!(ui.docker.query.is_empty());
        assert_eq!(ui.docker.visible().len(), ui.docker.containers.len());
        ui.key(KeyCode::Char('v'), KeyModifiers::NONE).unwrap();
        assert!(
            ui.docker
                .visible()
                .iter()
                .all(|&i| ui.docker.containers[i].has_update())
        );
        ui.key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
        assert_eq!(ui.docker.visible().len(), ui.docker.containers.len());
    }

    #[test]
    fn about_tab_offers_confirms_and_runs_an_update_of_deguenv() {
        let dir = tempfile::tempdir().unwrap();
        let args = Args::parse_from([
            "deguenv",
            "--demo",
            "--data-dir",
            dir.path().to_str().unwrap(),
        ]);
        let app = App::load(args).unwrap();
        let (sender, receiver) = bounded(256);
        let mut ui = Dashboard::new(app, Arc::new(AtomicBool::new(false)), sender);
        let drain = |ui: &mut Dashboard| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while ui.update.busy() && std::time::Instant::now() < deadline {
                if let Ok(message) = receiver.recv_timeout(std::time::Duration::from_millis(50)) {
                    ui.message(message);
                }
            }
            assert!(!ui.update.busy(), "timed out");
        };
        let screen = |ui: &mut Dashboard, width, height| {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| draw(frame, ui)).unwrap();
            terminal.backend().to_string()
        };
        let press = |ui: &mut Dashboard, code| ui.key(code, KeyModifiers::NONE).unwrap();

        press(&mut ui, KeyCode::F(6));
        assert!(screen(&mut ui, 80, 24).contains("nhấn R"));
        // Without a newer version there is nothing to confirm.
        press(&mut ui, KeyCode::Char('u'));
        assert!(!ui.update.confirm);

        press(&mut ui, KeyCode::Char('r'));
        drain(&mut ui);
        let next = ui.update.available().unwrap().to_owned();
        for (width, height) in [(44, 16), (80, 24), (140, 42)] {
            let about = screen(&mut ui, width, height);
            assert!(about.contains(env!("CARGO_PKG_VERSION")), "{about}");
            assert!(about.contains(&format!("{next}  ↑ Có bản mới")), "{about}");
            assert_eq!(ui.hits.navigation.len(), Section::ALL.len());
            if width >= 80 {
                assert!(about.contains("F6 Giới thiệu↑"), "{about}");
            }
        }
        ui.open_section(Section::Tools);
        assert!(screen(&mut ui, 80, 24).contains(&format!("DeguEnv {next} (F6")));

        // Nothing runs before the dialog is accepted, by key or by mouse.
        press(&mut ui, KeyCode::F(6));
        press(&mut ui, KeyCode::Char('u'));
        press(&mut ui, KeyCode::F(1));
        assert!(ui.update.confirm && ui.section() == Section::About);
        assert!(screen(&mut ui, 80, 24).contains("npm install --global"));
        press(&mut ui, KeyCode::Esc);
        assert!(!ui.update.confirm && ui.update.run.is_none());
        press(&mut ui, KeyCode::Char('u'));
        screen(&mut ui, 80, 24);
        let (accept, _) = ui.hits.confirm[0];
        ui.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: accept.x,
            row: accept.y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
        assert!(ui.update.run.is_some());
        assert!(screen(&mut ui, 80, 24).contains("Đang cập nhật DeguEnv"));
        // Tool updates wait, and quitting lets the update finish.
        ui.start(Vec::new());
        assert!(ui.status.contains("DeguEnv đang tự cập nhật"));
        drain(&mut ui);
        assert_eq!(ui.update.outcome, Some(Ok(next.clone())));
        let about = screen(&mut ui, 80, 24);
        assert!(about.contains(&format!("Đã cập nhật DeguEnv lên {next}")));
        assert!(!about.contains("Giới thiệu↑"), "{about}");
        let history = ui.app.store.history().unwrap();
        assert_eq!(history[0].kind, "self-update");

        // A copy DeguEnv does not own shows the command instead of a dialog.
        ui.update.outcome = None;
        ui.update.blocker = Some("Bản này do Volta quản lý.".into());
        press(&mut ui, KeyCode::Char('u'));
        assert!(!ui.update.confirm);
        let about = screen(&mut ui, 100, 30);
        assert!(about.contains("Bản này do Volta") && about.contains("npm install --global"));
    }
}
