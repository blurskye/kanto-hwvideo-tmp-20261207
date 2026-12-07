//! The plan an agent proposes: a document with a copy button and, while no message has
//! followed it, Execute plan under it. Executing sends the plan as its own message, so
//! the draft in the composer stays as typed.

use super::{
    admit, markdown,
    rows::Row,
    transcript::{link_opener, TranscriptCopy},
    ChatView, ClientError, PendingSend,
};
use crate::{
    icons, net,
    settings::layout,
    theme::{px, Theme},
};
use gpui::{div, prelude::*, relative, AnyElement, ClickEvent, Context, FontWeight};
use kanto_contracts::runs::submissions::{ComposerSubmissionReceipt, SubmitComposerRun};
use kanto_frontend_shared::conversations::run_projection::{ToolCall, ToolStatus};

const PROPOSE_PLAN: &str = "propose_plan";
/// The message Execute plan sends, as the mock's; the plan follows it.
const EXECUTE: &str = "Execute the approved plan:\n\n";
/// The body's measure: 72 characters of its 14px text.
const MEASURE: f32 = 605.;

fn is_plan(tool: &ToolCall) -> bool {
    tool.name == PROPOSE_PLAN && tool.status == ToolStatus::Succeeded
}

/// The plan a call proposed, or a draft's while it is still being written. The stored
/// result comes first, then the call's own arguments.
pub(super) fn plan_text(tool: &ToolCall) -> Option<String> {
    if tool.name != PROPOSE_PLAN || !(is_plan(tool) || tool.status.is_running()) {
        return None;
    }
    let text = |value: &serde_json::Value| {
        value
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
    };
    let read = |raw: &str| serde_json::from_str::<serde_json::Value>(raw).ok();
    let stored = tool.presentation_json.as_deref().and_then(read);
    stored
        .as_ref()
        .and_then(|value| {
            value
                .get("after")
                .and_then(text)
                .or_else(|| value.pointer("/arguments/plan").and_then(text))
        })
        .or_else(|| read(&tool.arguments_json)?.get("plan").and_then(text))
}

impl ChatView {
    /// The last plan, while no message has followed it.
    pub(super) fn plan_awaiting(&self) -> Option<usize> {
        let at = self
            .rows
            .iter()
            .rposition(|row| matches!(row, Row::Tool(tool) if is_plan(tool)))?;
        let answered = self.rows[at..]
            .iter()
            .any(|row| matches!(row, Row::User { .. }));
        (!answered).then_some(at)
    }

    pub(super) fn plan_card(
        &self,
        index: usize,
        tool: &ToolCall,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let plan = plan_text(tool)?;
        let drafting = tool.status.is_running() && self.run.is_some();
        let actionable = !drafting && self.plan_awaiting() == Some(index);
        let state = if drafting {
            "Preparing a read-only plan"
        } else if actionable {
            "Ready for your review"
        } else {
            "Saved plan"
        };
        let copy = TranscriptCopy {
            id: ("plan-copy", index).into(),
            text: plan.clone(),
            label: Some("Copy plan"),
            copied: "Plan copied",
            theme,
            interactive: true,
            message: true,
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .min_h(px(48.))
            .px(px(16.))
            .py(px(10.))
            .border_b_1()
            .border_color(theme.line)
            .bg(theme.panel)
            .child(
                div()
                    .flex_none()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.line)
                    .bg(theme.content)
                    .child(icons::icon(icons::LU_FILE_TEXT, px(17.), theme.secondary)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child("Implementation plan"),
                    )
                    .child(
                        div()
                            .debug_selector(|| "plan-state".into())
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(theme.muted)
                            .child(state),
                    ),
            )
            .child(copy);
        let body = div().px(px(20.)).py(px(20.)).child(
            div()
                .mx_auto()
                .w_full()
                .max_w(px(MEASURE))
                .text_size(px(14.))
                .line_height(relative(1.68))
                .text_color(theme.text)
                .child(markdown::render(&plan, theme, theme.text, link_opener(cx))),
        );
        let footer = actionable.then(|| {
            let ready = self.run.is_none() && !self.sending() && self.runtime.is_some();
            let button =
                if ready {
                    layout::primary_button("plan-execute", "Execute plan", theme)
                        .gap(px(7.))
                        .child(icons::icon(icons::LU_ARROW_UP_RIGHT, px(14.), theme.bg))
                        .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                            chat.execute_plan(index, cx)
                        }))
                        .into_any_element()
                } else {
                    layout::primary_button_off("plan-execute", "Execute plan", theme)
                        .gap(px(7.))
                        .child(icons::icon(icons::LU_ARROW_UP_RIGHT, px(14.), theme.muted))
                        .into_any_element()
                };
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .px(px(16.))
                .py(px(12.))
                .border_t_1()
                .border_color(theme.line)
                .bg(theme.panel)
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(20.))
                        .text_color(theme.secondary)
                        .child("Approve this plan to start implementation and verification."),
                )
                .child(button)
        });
        let card = div()
            .debug_selector(|| "plan-document".into())
            .w_full()
            .overflow_hidden()
            .rounded(px(14.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.content)
            .child(header)
            .child(body)
            .children(footer);
        Some(card.into_any_element())
    }

    pub(super) fn execute_plan(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(chat_id) = self.chat_id else { return };
        if self.plan_awaiting() != Some(index)
            || self.run.is_some()
            || self.loading
            || self.sending()
            || self.load_failed
        {
            return;
        }
        let plan = match self.rows.get(index) {
            Some(Row::Tool(tool)) => plan_text(tool),
            _ => None,
        };
        let (Some(plan), Some(runtime)) = (plan, self.runtime.clone()) else {
            return;
        };
        let text = format!("{EXECUTE}{plan}");
        let PendingSend {
            text,
            intent,
            epoch,
        } = self.send_intent(chat_id, text, Vec::new(), runtime, self.epoch);
        self.plan_sending = Some(chat_id);
        self.push_row(Row::User {
            text: text.clone(),
            files: Vec::new(),
            bot: None,
        });
        self.relayout_folds();
        self.sync_composer(cx);
        let connection = self.session.connection.clone();
        let submitted = SubmitComposerRun {
            reference: self.submission_reference(),
            intent,
            composer_draft: None,
        };
        let request = net::spawn(cx, async move { admit(&connection, submitted).await });
        // Detached, so the reply still lands after the user switches chats.
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                chat.on_plan_sent(epoch, chat_id, &text, result, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn on_plan_sent(
        &mut self,
        epoch: u64,
        chat_id: i64,
        sent: &str,
        result: Result<ComposerSubmissionReceipt, ClientError>,
        cx: &mut Context<Self>,
    ) {
        if self.plan_sending == Some(chat_id) {
            self.plan_sending = None;
        }
        let same_view = self.epoch == epoch && self.chat_id == Some(chat_id);
        match result {
            Ok(receipt) if same_view => self.follow_run(chat_id, receipt.run.run_id, cx),
            Ok(_) => {
                if self.chat_id == Some(chat_id) {
                    self.load(chat_id, cx);
                }
            }
            // The plan's message stays, kept, with the signed-out line under it.
            Err(ClientError::ProviderSignInRequired(refusal))
                if same_view && refusal.saved.is_some() =>
            {
                self.signed_out(
                    refusal,
                    chat_id,
                    epoch,
                    sent.to_owned(),
                    None,
                    Vec::new(),
                    cx,
                );
            }
            Err(error) if same_view => {
                if matches!(self.rows.last(), Some(Row::User { text, .. }) if text == sent) {
                    self.pop_row();
                }
                self.show_send_failure(error, cx);
            }
            Err(_) => {}
        }
        if same_view {
            self.relayout_folds();
        }
        self.reconcile_if_pending(cx);
        self.sync_composer(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(status: ToolStatus, presentation: Option<&str>, arguments: &str) -> ToolCall {
        ToolCall {
            id: "call-1".into(),
            name: PROPOSE_PLAN.into(),
            title: "Plan".into(),
            target: None,
            presentation_json: presentation.map(str::to_owned),
            arguments_json: arguments.into(),
            details: String::new(),
            status,
            duration_ms: None,
        }
    }

    #[test]
    fn the_stored_plan_wins_over_the_call_arguments() {
        let stored = call(
            ToolStatus::Succeeded,
            Some(r#"{"after":"1. Stored"}"#),
            r#"{"plan":"1. Asked"}"#,
        );
        assert_eq!(plan_text(&stored).as_deref(), Some("1. Stored"));
        let asked = call(ToolStatus::Succeeded, None, r#"{"plan":"1. Asked"}"#);
        assert_eq!(plan_text(&asked).as_deref(), Some("1. Asked"));
        let drafting = call(ToolStatus::Running, None, r#"{"plan":"1. Draft"}"#);
        assert_eq!(plan_text(&drafting).as_deref(), Some("1. Draft"));
    }

    #[test]
    fn a_failed_or_empty_plan_stays_an_ordinary_call() {
        let failed = call(ToolStatus::Failed, None, r#"{"plan":"1. Asked"}"#);
        assert_eq!(plan_text(&failed), None);
        let empty = call(ToolStatus::Succeeded, Some(r#"{"after":" "}"#), "{}");
        assert_eq!(plan_text(&empty), None);
        let other = ToolCall {
            name: "todo_write".into(),
            ..call(ToolStatus::Succeeded, None, r#"{"plan":"1. Asked"}"#)
        };
        assert_eq!(plan_text(&other), None);
    }
}
