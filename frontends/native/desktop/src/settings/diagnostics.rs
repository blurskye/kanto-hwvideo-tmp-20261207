//! Diagnostics: a redacted report of this computer's runtime, read when the person asks for it.
//! The report can be copied as JSON. Provider checks, logs and file export are not in this app yet.

use super::layout::{card, row, row_icon, row_text, titled};
use crate::icons;
use crate::session::Session;
use crate::theme::{px, Theme};
use gpui::{div, prelude::*, ClickEvent, Context, Render, Window};
use kanto_contracts::data_maintenance::DiagnosticsView;
use std::time::Duration;

/// How long the row says "Copied".
const COPIED_FOR: Duration = Duration::from_millis(1500);

/// Check states that mean something is wrong. Other states ("not tested", "unavailable") only
/// describe what the report covers, so they stay in the copied report.
const BAD_STATES: [&str; 3] = ["failed", "error", "offline"];

/// The Help section. Nothing is read until the person asks for a report.
pub struct DiagnosticsPage {
    session: Session,
    report: Option<DiagnosticsView>,
    busy: bool,
    copied: bool,
}

impl DiagnosticsPage {
    pub fn new(session: Session, _cx: &mut Context<Self>) -> Self {
        Self {
            session,
            report: None,
            busy: false,
            copied: false,
        }
    }

    /// Keep the last check until the person explicitly runs another one.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// Reads a fresh report, then copies it.
    fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.copied = false;
        let connection = self.session.connection.clone();
        super::layout::run(
            cx,
            async move {
                connection
                    .diagnostics_bundle()
                    .await
                    .map_err(|_| "Couldn't read the machine.".to_owned())
            },
            |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(report) => {
                        page.report = Some(report);
                        page.copy(cx);
                    }
                    Err(error) => crate::toast::show(error, cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Copies the report as pretty JSON. The daemon has already redacted it.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(report) = &self.report else {
            return;
        };
        match serde_json::to_string_pretty(report) {
            Ok(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.copied = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(COPIED_FOR).await;
                    this.update(cx, |page, cx| {
                        page.copied = false;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            Err(_) => crate::toast::show("Couldn't create the diagnostics report.", cx),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn opening_diagnostics_waits_for_run_check(cx: &mut gpui::TestAppContext) {
        let page =
            cx.add_window(|_, cx| DiagnosticsPage::new(crate::settings::tests::session(), cx));
        page.update(cx, |page, window, cx| {
            page.on_open(cx);
            assert!(!page.busy);
            assert!(page.report.is_none());
            assert!(!page.copied);
            let _ = page.render(window, cx);
        })
        .unwrap();
    }
}

impl Render for DiagnosticsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let bad: Vec<_> = self
            .report
            .iter()
            .flat_map(|report| report.checks.iter())
            .filter(|check| BAD_STATES.contains(&check.state.to_lowercase().as_str()))
            .collect();
        let (title, icon) = if self.copied {
            ("Copied", icons::KIT_CHECK)
        } else if self.busy {
            ("Checking…", icons::KIT_COPY)
        } else {
            ("Copy diagnostics", icons::KIT_COPY)
        };
        let mut body = card(theme).child(
            div()
                .id("diagnostics-copy")
                .when(!self.busy, |row| row.cursor_pointer())
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.copy_diagnostics(cx)))
                .child(
                    row(theme, bad.is_empty())
                        .child(row_icon(icon, theme))
                        .child(row_text(title, "A report to send with a bug", theme)),
                ),
        );
        let count = bad.len();
        for (index, check) in bad.into_iter().enumerate() {
            body = body.child(
                row(theme, index + 1 == count)
                    .child(row_icon(icons::LU_ALERT, theme))
                    .child(row_text(
                        check.name.clone(),
                        check.explanation.clone(),
                        theme,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .px(px(8.))
                            .rounded(px(999.))
                            .text_size(px(11.5))
                            .bg(theme.danger.opacity(0.16))
                            .text_color(theme.danger)
                            .child(check.state.clone()),
                    ),
            );
        }
        titled("Help", None::<gpui::Div>, body)
    }
}
