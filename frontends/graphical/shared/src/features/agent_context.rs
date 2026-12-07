//! Agent-owned prompt/tail drafts share the existing configuration save boundary.
use crate::{
    models::AppState,
    primitives::controls::{Div, Input},
};
use dioxus::prelude::*;
use kanto_contracts::configuration::TailFile;

pub(super) fn set_reminder(mut app: Signal<AppState>, id: &str, on: bool) {
    super::agents::edit_agent(&mut app, id, |agent| {
        if on {
            agent.tail.get_or_insert_with(TailFile::default);
        } else {
            agent.tail = None;
        }
    });
}

pub(super) fn set_reminder_path(mut app: Signal<AppState>, id: &str, path: String) {
    super::agents::edit_agent(&mut app, id, |agent| {
        if let Some(tail) = &mut agent.tail {
            tail.path = path;
        }
    });
}

pub(super) fn set_reminder_interval(mut app: Signal<AppState>, id: &str, value: &str) {
    if let Ok(turns) = value.parse::<u16>() {
        super::agents::edit_agent(&mut app, id, |agent| {
            if let Some(tail) = &mut agent.tail {
                tail.every_turns = turns;
            }
        });
    }
}
#[component]
pub(crate) fn AgentTailSettings(app: Signal<AppState>, agent_id: String) -> Element {
    let tail = app
        .read()
        .agents
        .items
        .iter()
        .find(|a| a.id == agent_id)
        .and_then(|a| a.tail.clone());
    let path_id = agent_id.clone();
    let interval_id = agent_id.clone();
    rsx! {
        Div { class: "grid gap-3 border-t border-kanto-border pt-4",
            label { class: "flex min-h-11 items-center gap-3 text-sm",
                Input { r#type: "checkbox", checked: tail.is_some(), disabled: app.read().configuration_pending,
                    onchange: move |event: FormEvent| set_reminder(app, &agent_id, event.checked()) }
                "Periodic tail file"
            }
            if let Some(tail) = tail {
                label { class: "grid gap-2 text-xs", "Project-relative file",
                    Input { class: "kanto-field", value: tail.path, placeholder: "tail.md", disabled: app.read().configuration_pending,
                        oninput: move |event: FormEvent| set_reminder_path(app, &path_id, event.value()) }
                }
                label { class: "grid gap-2 text-xs", "Inject every N model turns",
                    Input { class: "kanto-field", r#type: "number", min: "1", max: "1000", value: tail.every_turns.to_string(), disabled: app.read().configuration_pending,
                        oninput: move |event: FormEvent| set_reminder_interval(app, &interval_id, &event.value()) }
                }
                p { class: "text-xs text-kanto-muted", "Added on the first turn, then at this interval. Save agents to apply." }
            }
        }
    }
}
