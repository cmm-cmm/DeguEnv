use super::{
    BG, BORDER, DIM, MUTED, PURPLE, RAISED, SELECTED, TEAL, TEXT, emph, panel, span, strong, style,
    title,
};
use crate::tui::{
    Dashboard,
    settings::{Edit, Setting},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::Line,
    widgets::{Paragraph, Wrap},
};

pub(super) fn draw(frame: &mut Frame, ui: &mut Dashboard, area: Rect) {
    let Some(draft) = &ui.settings else { return };
    let language = draft.current.ui.language;
    let t = |vi, en| language.text(vi, en);
    let [header, body, footer, keys] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    title(
        frame,
        header,
        t("Cài đặt", "Settings"),
        Some(t("Chương trình và giao diện", "Program and appearance")),
        ui,
    );
    let [table, detail] = if body.width >= 92 {
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(36)])
            .spacing(1)
            .areas(body)
    } else if body.height >= 14 {
        Layout::vertical([Constraint::Fill(1), Constraint::Length(4)]).areas(body)
    } else {
        [body, Rect::default()]
    };
    let count = table.height.saturating_sub(2) as usize;
    let first = draft
        .selected
        .saturating_sub(count.saturating_sub(1))
        .min(Setting::ALL.len().saturating_sub(count));
    let last = (first + count).min(Setting::ALL.len());
    let block = panel(t("Thiết lập", "Preferences"), BORDER).title_bottom(
        Line::from(span(
            MUTED,
            format!(" {}–{} / {} ", first + 1, last, Setting::ALL.len()),
        ))
        .right_aligned(),
    );
    let inner = block.inner(table);
    frame.render_widget(block, table);
    for (row, (index, setting)) in Setting::ALL
        .iter()
        .copied()
        .enumerate()
        .skip(first)
        .take(count)
        .enumerate()
    {
        let line = Rect {
            y: inner.y + row as u16,
            height: 1,
            ..inner
        };
        let background = if index == draft.selected {
            SELECTED
        } else if row % 2 == 0 {
            RAISED
        } else {
            super::SURFACE
        };
        let marker = if index == draft.selected { "▸" } else { " " };
        let [label, left, value, right] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(3),
            Constraint::Length(13),
            Constraint::Length(3),
        ])
        .areas(line);
        let foreground = if index == draft.selected { TEAL } else { TEXT };
        frame.render_widget(
            Paragraph::new(format!("{marker} {}", setting.label(language)))
                .style(style(foreground).bg(background)),
            label,
        );
        frame.render_widget(
            Paragraph::new(Line::from(emph(TEAL, "‹")).centered())
                .style(style(TEXT).bg(background)),
            left,
        );
        frame.render_widget(
            Paragraph::new(
                Line::from(emph(TEXT, setting.value(&draft.current, language))).centered(),
            )
            .style(strong(TEXT).bg(background)),
            value,
        );
        frame.render_widget(
            Paragraph::new(Line::from(emph(TEAL, "›")).centered())
                .style(style(TEXT).bg(background)),
            right,
        );
        ui.hits.settings.extend([
            (label, Edit::Select(index)),
            (left, Edit::Change(index, -1)),
            (value, Edit::Change(index, 1)),
            (right, Edit::Change(index, 1)),
        ]);
    }
    if !detail.is_empty() {
        let setting = Setting::ALL[draft.selected];
        let block = panel(setting.label(language), BORDER);
        let inner = block.inner(detail);
        frame.render_widget(block, detail);
        let mut lines = vec![Line::from(span(MUTED, setting.detail(language)))];
        if setting == Setting::Theme {
            lines.push(Line::default());
            lines.push(Line::from(vec![
                span(MUTED, t("Bảng màu: ", "Palette: ")),
                emph(super::TEAL, "▪ "),
                emph(super::GREEN, "▪ "),
                emph(super::AMBER, "▪ "),
                emph(super::PURPLE, "▪ "),
                emph(super::RED, "▪"),
            ]));
            lines.push(Line::from(span(
                DIM,
                t(
                    "5 giao diện: Obsidian · Sáng · Midnight · Forest · Warm Dark (Ctrl+T đổi nhanh)",
                    "5 themes: Obsidian · Light · Midnight · Forest · Warm Dark (Ctrl+T quick cycle)",
                ),
            )));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
    }
    if ui.settings_exit.is_some() {
        let notice = draft
            .feedback
            .as_deref()
            .unwrap_or_else(|| t("Chưa lưu thay đổi", "Unsaved changes"));
        frame.render_widget(Paragraph::new(notice).style(style(PURPLE)), footer);
        let buttons: [Rect; 3] = Layout::horizontal([Constraint::Fill(1); 3])
            .spacing(1)
            .areas(keys);
        ui.hits.settings.clear();
        for (rect, (label, edit, foreground, background)) in buttons.into_iter().zip([
            (t("S Lưu", "S Save"), Edit::Save, BG, TEAL),
            (t("D Bỏ", "D Discard"), Edit::Discard, TEXT, RAISED),
            (t("Esc Hủy", "Esc Cancel"), Edit::Stay, TEXT, RAISED),
        ]) {
            frame.render_widget(
                Paragraph::new(label)
                    .centered()
                    .style(style(foreground).bg(background)),
                rect,
            );
            ui.hits.settings.push((rect, edit));
        }
        return;
    }
    let [notice, buttons] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(28)])
        .spacing(1)
        .areas(footer);
    let caption = draft.feedback.as_deref().unwrap_or_else(|| {
        if draft.dirty() {
            t("• Có thay đổi chưa lưu", "• Unsaved changes")
        } else if ui.app.args.demo {
            t(
                "Thiết lập demo lưu riêng",
                "Demo preferences are stored separately",
            )
        } else {
            t("✓ Thiết lập đã lưu", "✓ Preferences saved")
        }
    });
    frame.render_widget(
        Paragraph::new(Line::from(span(
            if draft.dirty() { PURPLE } else { DIM },
            caption,
        ))),
        notice,
    );
    let [save, reset] = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)])
        .spacing(1)
        .areas(buttons);
    frame.render_widget(
        Paragraph::new(Line::from(emph(BG, t("S  Lưu", "S  Save"))).centered())
            .style(style(BG).bg(TEAL)),
        save,
    );
    frame.render_widget(
        Paragraph::new(Line::from(emph(TEXT, t("R  Hoàn tác", "R  Reset"))).centered())
            .style(style(TEXT).bg(RAISED)),
        reset,
    );
    ui.hits
        .settings
        .extend([(save, Edit::Save), (reset, Edit::Reset)]);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            emph(TEAL, "Esc "),
            span(MUTED, t("Quay lại", "Back")),
            span(
                DIM,
                t(
                    "  ·  ↑ ↓ chọn  ·  ← → đổi giá trị",
                    "  ·  ↑ ↓ select  ·  ← → change",
                ),
            ),
        ])),
        keys,
    );
}
