//! The About tab: what DeguEnv is, its version, and updating DeguEnv itself.

use super::{
    popup, spinner,
    theme::{AMBER, DIM, GREEN, MUTED, RED, TEAL, TEXT, bar, elapsed, emph, span, stage},
};
use crate::{
    process::redact,
    selfupdate::{CURRENT, release_url},
    tui::Dashboard,
};
use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
};

pub(super) fn lines(ui: &Dashboard, height: u16) -> Vec<Line<'static>> {
    let language = ui.appearance().language;
    let t = |vi, en| language.text(vi, en);
    let update = &ui.update;
    let mut lines = Vec::new();
    // Short terminals keep the version section in view without scrolling.
    if height >= 16 {
        lines.extend([
            Line::from(emph(
                TEXT,
                "DeguEnv — Universal Development Environment Manager",
            )),
            Line::from(span(MUTED, "One tool. Every runtime. Always up to date.")),
            Line::default(),
        ]);
    }
    lines.extend([
        Line::from(vec![
            span(TEXT, t("Sản phẩm của ", "A product by ")),
            emph(TEAL, env!("CARGO_PKG_AUTHORS")),
        ]),
        Line::from(span(TEAL, env!("CARGO_PKG_HOMEPAGE"))),
        Line::default(),
    ]);
    let field = |label: &str, value: Vec<Span<'static>>| {
        let mut spans = vec![span(MUTED, format!("{label:<14}"))];
        spans.extend(value);
        Line::from(spans)
    };
    lines.push(field(t("Phiên bản", "Version"), vec![emph(TEXT, CURRENT)]));
    let available = update.available().map(str::to_owned);
    let latest = if update.checking {
        vec![span(
            TEAL,
            format!("{} {}", spinner(ui), t("Đang kiểm tra…", "Checking…")),
        )]
    } else if let Some(version) = &available {
        vec![
            emph(AMBER, version.clone()),
            emph(
                AMBER,
                format!("  ↑ {}", t("Có bản mới", "Update available")),
            ),
        ]
    } else if let Some(Ok(version)) = &update.outcome {
        vec![emph(TEXT, version.clone())]
    } else if let Some(version) = &update.latest {
        vec![
            emph(TEXT, version.clone()),
            emph(
                GREEN,
                format!("  ✓ {}", t("Đang dùng bản mới nhất", "Up to date")),
            ),
        ]
    } else {
        vec![span(
            DIM,
            t("Chưa kiểm tra · nhấn R", "Not checked · press R"),
        )]
    };
    lines.push(field(t("Bản mới nhất", "Latest"), latest));
    if let Some(install) = &update.install {
        lines.push(field(
            t("Cài qua", "Installed by"),
            vec![span(TEXT, install.channel.label(language))],
        ));
    }
    if let Some(error) = &update.error {
        lines.push(Line::from(span(
            RED,
            format!(
                "× {} {}",
                t(
                    "Không kiểm tra được bản mới:",
                    "Could not check for a new version:",
                ),
                redact(error)
            ),
        )));
    }
    if let Some(run) = &update.run {
        lines.push(Line::default());
        let mut head = vec![
            emph(TEAL, format!("{} ", spinner(ui))),
            emph(
                TEXT,
                t("Đang cập nhật DeguEnv", "Updating DeguEnv").to_owned(),
            ),
            span(
                MUTED,
                format!(
                    " · {} · {}",
                    stage(run.step, language),
                    elapsed(run.started.elapsed())
                ),
            ),
        ];
        if let Some(percent) = run.percent {
            head.push(span(MUTED, "  "));
            head.push(bar(percent, 16, TEAL));
            head.push(span(TEXT, format!(" {percent}%")));
        }
        lines.push(Line::from(head));
        log(
            &mut lines,
            ui,
            usize::from(height.saturating_sub(16)).max(2),
        );
        return lines;
    }
    match &update.outcome {
        Some(Ok(version)) => {
            lines.push(Line::default());
            lines.push(Line::from(emph(
                GREEN,
                format!(
                    "✓ {} {version}.",
                    t("Đã cập nhật DeguEnv lên", "Updated DeguEnv to")
                ),
            )));
            lines.push(Line::from(span(
                TEXT,
                t(
                    "Thoát (Q) rồi mở lại deguenv để dùng bản mới.",
                    "Quit (Q) and open deguenv again to use the new version.",
                ),
            )));
            return lines;
        }
        Some(Err(error)) => {
            lines.push(Line::default());
            lines.push(Line::from(emph(
                RED,
                format!("× {}", t("Chưa cập nhật được", "The update did not finish")),
            )));
            lines.push(Line::from(span(RED, redact(error))));
            log(&mut lines, ui, 6);
        }
        None => {}
    }
    if let Some(version) = &available {
        lines.push(Line::from(vec![
            span(MUTED, format!("{:<14}", t("Có gì mới", "What's new"))),
            span(TEAL, release_url(version)),
        ]));
        lines.push(Line::default());
        if let Some(blocker) = &update.blocker {
            lines.push(Line::from(span(AMBER, blocker.clone())));
            for step in update
                .install
                .iter()
                .flat_map(|install| install.steps(version, language))
            {
                lines.push(Line::from(emph(TEXT, format!("  {step}"))));
            }
        } else {
            lines.push(Line::from(vec![
                emph(TEAL, "U "),
                span(
                    TEXT,
                    t(
                        "để xem các bước và cập nhật ngay tại đây.",
                        "to see the steps and update right here.",
                    ),
                ),
            ]));
        }
    }
    lines
}

fn log(lines: &mut Vec<Line<'static>>, ui: &Dashboard, count: usize) {
    let logs = &ui.update.logs;
    lines.extend(
        logs.iter()
            .skip(logs.len().saturating_sub(count))
            .map(|(_, text)| Line::from(span(DIM, format!("  {}", redact(text))))),
    );
}

pub(super) fn confirm(frame: &mut Frame, area: Rect, ui: &mut Dashboard) {
    let language = ui.appearance().language;
    let t = |vi, en| language.text(vi, en);
    let (Some(install), Some(version)) = (&ui.update.install, ui.update.available()) else {
        return;
    };
    let mut lines = vec![
        Line::from(vec![
            emph(TEXT, format!("{CURRENT} → ")),
            emph(AMBER, version.to_owned()),
            span(MUTED, format!("  {}", install.channel.label(language))),
        ]),
        Line::default(),
    ];
    lines.extend(
        install
            .steps(version, language)
            .into_iter()
            .map(|step| Line::from(span(TEAL, step))),
    );
    lines.push(Line::default());
    lines.push(Line::from(span(
        MUTED,
        t(
            "Cấu hình, lịch sử và log được giữ nguyên. Bản đang mở vẫn chạy tới khi bạn thoát.",
            "Settings, history and logs stay. This session keeps running until you quit.",
        ),
    )));
    ui.hits.confirm = popup(
        frame,
        area,
        t("Cập nhật DeguEnv", "Update DeguEnv").to_owned(),
        lines,
        0,
        language,
    );
}
