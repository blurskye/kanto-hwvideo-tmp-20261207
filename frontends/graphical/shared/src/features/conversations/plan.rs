//! Plan documents in the transcript: classification and rendering.
use crate::components::shared::copy_button::CopyButton;
use crate::features::conversations::state::{ChatMessage, MessageRole, ToolStatus};
use crate::features::conversations::transcript::Markdown;
use crate::models::AppState;
use crate::primitives::controls::{Button, Div, Header, Section};
use dioxus::prelude::*;
use kanto_client::conversations::ConversationConnection;
use std::collections::HashSet;

#[component]
pub(crate) fn PlanDocument(
    app: Signal<AppState>,
    content: String,
    copy_content: String,
    drafting: bool,
    actionable: bool,
) -> Element {
    rsx! {
        Section {
            class: "plan-document w-full overflow-hidden rounded-[14px] border border-kanto-border bg-kanto-content",
            role: "article",
            aria_label: "Implementation plan",
            "data-plan-document": "true",
            Header { class: "flex min-h-12 items-center gap-3 border-b border-kanto-border bg-kanto-panel px-4 py-2.5 max-[768px]:px-3.5",
                span { class: "grid size-7 shrink-0 place-items-center rounded-lg border border-kanto-border bg-kanto-content text-kanto-secondary",
                    IconPlanDocument {}
                }
                Div { class: "min-w-0 flex-1",
                    h2 { class: "text-[13px] font-semibold leading-5 text-kanto-primary", "Implementation plan" }
                    p { class: "text-[11px] leading-4 text-kanto-muted",
                        if drafting { "Preparing a read-only plan" } else if actionable { "Ready for your review" } else { "Saved plan" }
                    }
                }
                CopyButton {
                    content: copy_content,
                    label: "Copy plan",
                    copied_label: "Plan copied",
                    class: "grid size-8 shrink-0 cursor-pointer place-items-center rounded-lg border-0 bg-transparent text-kanto-secondary transition-colors duration-150 hover:bg-kanto-hover hover:text-kanto-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-kanto-accent max-[768px]:size-11 [&_svg]:size-[17px]",
                }
            }
            Div { class: "px-5 py-5 max-[768px]:px-4 max-[768px]:py-4",
                Markdown {
                    content,
                    class: "mx-auto max-w-[72ch] text-[14px] leading-[1.68] text-kanto-primary max-[768px]:text-base",
                }
            }
            if actionable {
                Div { class: "flex items-center justify-between gap-4 border-t border-kanto-border bg-kanto-panel px-4 py-3 max-[620px]:items-stretch max-[620px]:flex-col",
                    p { class: "text-xs leading-5 text-kanto-secondary", "Approve this plan to start implementation and verification." }
                    Button {
                        r#type: "button",
                        class: "inline-flex min-h-9 shrink-0 cursor-pointer items-center justify-center gap-2 rounded-lg border-0 bg-kanto-primary px-3.5 text-xs font-semibold text-kanto-inverse transition-opacity duration-150 hover:opacity-90 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-kanto-accent active:opacity-75 max-[620px]:min-h-11 max-[620px]:text-sm",
                        aria_label: "Execute this plan",
                        "data-plan-execute": "true",
                        onclick: move |_| crate::features::conversations::run::submit_command(app, "execute it".into()),
                        "Execute plan"
                        IconExecutePlan {}
                    }
                }
            }
        }
    }
}
#[component]
pub(crate) fn IconPlanDocument() -> Element {
    rsx! {
        svg { view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
            path { d: "M6 3h8l4 4v14H6z M14 3v5h5 M9 12h6 M9 16h6" }
        }
    }
}
#[component]
pub(crate) fn IconExecutePlan() -> Element {
    rsx! {
        svg { view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
            path { d: "M5 12h13 M13 6l6 6-6 6" }
        }
    }
}
// Successful proposals count even when the page only carries their tool metadata.
fn is_plan(message: &ChatMessage) -> bool {
    message.role == MessageRole::Tool
        && message
            .tool
            .as_ref()
            .is_some_and(|tool| tool.name == "propose_plan" && tool.status == ToolStatus::Succeeded)
}

pub(crate) fn plan_tool_content(message: &ChatMessage) -> Option<String> {
    if !is_plan(message) {
        return None;
    }
    let tool = message.tool.as_ref()?;
    plan_content(tool.presentation_json.as_deref(), &tool.arguments_json)
}

fn plan_content(presentation: Option<&str>, arguments: &str) -> Option<String> {
    let nonempty = |value: &str| (!value.trim().is_empty()).then(|| value.to_owned());
    if let Some(raw) = presentation {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) {
            if let Some(plan) = value
                .get("after")
                .and_then(|v| v.as_str())
                .and_then(nonempty)
            {
                return Some(plan);
            }
            if let Some(plan) = value
                .get("arguments")
                .and_then(|a| a.get("plan"))
                .and_then(|v| v.as_str())
                .and_then(nonempty)
            {
                return Some(plan);
            }
        }
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(arguments) {
        if let Some(plan) = value
            .get("plan")
            .and_then(|v| v.as_str())
            .and_then(nonempty)
        {
            return Some(plan);
        }
    }
    None
}
#[component]
pub(super) fn DeferredPlan(
    app: Signal<AppState>,
    message_id: usize,
    history_epoch: u64,
    actionable: bool,
    fallback: Element,
) -> Element {
    let plan = use_resource(move || {
        let source = crate::features::run_view::capture(app);
        async move {
            let raw = source
                .endpoint()
                .ok()?
                .tool_presentation(source.chat_id, message_id as i64)
                .await
                .ok()??;
            if !source.current() || app.peek().chat.history.epoch != history_epoch {
                return None;
            }
            plan_content(Some(&raw), "")
        }
    });
    let plan = plan.read().as_ref().and_then(|plan| plan.clone());
    rsx! {
        if let Some(plan) = plan {
            PlanDocument { app, content: plan.clone(), copy_content: plan, drafting: false, actionable }
        } else {
            {fallback}
        }
    }
}

pub(crate) fn classify_plan_documents(messages: &[ChatMessage]) -> (HashSet<usize>, Option<usize>) {
    let mut documents = HashSet::new();
    let mut awaiting_approval = None;

    for message in messages {
        // Any later user turn (including "execute it") closes the approval window.
        if message.role == MessageRole::User {
            if let Some(id) = awaiting_approval.take() {
                documents.insert(id);
            }
        }
        if is_plan(message) {
            if let Some(id) = awaiting_approval.take() {
                documents.insert(id);
            }
            awaiting_approval = Some(message.id);
        }
    }

    if let Some(id) = awaiting_approval {
        documents.insert(id);
    }
    (documents, awaiting_approval)
}
