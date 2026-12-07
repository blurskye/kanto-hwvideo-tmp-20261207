//! Adding an agent (an id from the machine first) and comparing a conflicted
//! save with the saved profiles.
use super::{saving, state::AgentsPage, *};
use crate::primitives::controls::{Button, Div, Section};
use kanto_client::tasks::TaskControlConnection;
use kanto_contracts::providers::ThinkingVariant;

fn new_profile(id: String, source: Option<AgentConfig>) -> AgentConfig {
    if let Some(mut source) = source {
        source.id = id;
        source.name = format!("{} copy", source.name);
        return source;
    }
    AgentConfig {
        tools: None,
        id,
        name: String::new(),
        is_main_agent: false,
        is_subagent: true,
        description: String::new(),
        icon: "agent".into(),
        provider: String::new(),
        model: String::new(),
        model_selection: None,
        default_thinking_variant: ThinkingVariant::Medium.label().into(),
        prompt: String::new(),
        tail: None,
    }
}
pub(super) fn add(
    mut app: Signal<AppState>,
    mut page: Signal<AgentsPage>,
    source_agent: Option<AgentConfig>,
) {
    if app.peek().configuration_pending || app.peek().configuration_edit.composing {
        return;
    }
    let source = crate::features::run_view::capture(app);
    let edit = app.peek().configuration_edit.edit.clone();
    let copies = source_agent.as_ref().map(|agent| agent.id.clone());
    app.write().configuration_pending = true;
    // Existing authority-owned opaque ID allocation; no client count collision.
    source.clone().spawn(async move {
        let result = match source.endpoint() {
            Ok(endpoint) => endpoint.task_operation_id().await,
            Err(e) => Err(e),
        };
        if !source.authority_current() {
            return;
        }
        app.write().configuration_pending = false;
        if !app.peek().configuration_edit.accepts(&edit) {
            return;
        }
        match result {
            Ok(id) => {
                let id = kanto_frontend_shared::presentation::agents::new_agent_id(&id);
                if app.peek().agents.items.iter().any(|a| a.id == id) {
                    return;
                }
                app.write()
                    .agents
                    .items
                    .push(new_profile(id.clone(), source_agent));
                crate::features::configuration::edited(app);
                page.with_mut(|p| {
                    p.stack_from = copies.map(|from| (id.clone(), from));
                    p.selected_id = Some(id);
                    p.detail_open = true;
                });
            }
            Err(_) => app.write().configuration_status = "Couldn't create the agent.".into(),
        }
    });
}
#[component]
pub(super) fn AgentConflictDialog(
    mut app: Signal<AppState>,
    value: saving::Conflict,
    on_close: EventHandler<()>,
    on_merged: EventHandler<()>,
) -> Element {
    let draft = saving::projection(&app.read().agents.items);
    let merged = saving::merge(&value.base, &draft, &value.latest.agents);
    let conflict_ids = merged.as_ref().err().cloned().unwrap_or_default();
    rsx! {
        Div { class: "fixed inset-0 z-[5000] grid place-items-center bg-[var(--kanto-scrim)] p-4", onclick: move |_| on_close.call(()),
            Section { class: "kanto-dialog max-h-[85dvh] overflow-auto", role: "dialog", aria_modal: "true", aria_label: "Compare agent profiles", onclick: move |e: MouseEvent| e.stop_propagation(),
                h2 { "Compare saved profiles" }
                p { class: "text-xs text-kanto-muted", "Changes that don't overlap can be merged." }
                for id in conflict_ids.clone() {
                    h3 { class: "text-sm", "Conflicting profile: {id}" }
                    if let Some(local) = draft.iter().find(|a| a.id == id) { p { class: "text-xs", "Your name: {local.name}" } pre { class: "whitespace-pre-wrap break-words text-xs", "{local.prompt}" } }
                    if let Some(remote) = value.latest.agents.iter().find(|a| a.id == id) { p { class: "text-xs", "Saved name: {remote.name}" } pre { class: "whitespace-pre-wrap break-words text-xs", "{remote.prompt}" } }
                }
                if !conflict_ids.is_empty() { p { class: "text-xs text-kanto-secondary", "Some changes overlap. Keep editing, or use the saved agents." } }
                Div { class: "mt-4 flex flex-wrap justify-end gap-2",
                    Button { class: "kanto-button", autofocus: true, onclick: move |_| on_close.call(()), "Keep editing" }
                    Button { class: "kanto-button", disabled: app.read().configuration_pending || app.read().configuration_edit.composing, onclick: {
                        let latest = value.latest.clone(); move |_| { app.with_mut(|s| { s.agents.items = latest.agents.clone().into_iter().map(state::agent_from_store).collect(); s.configuration = Some(latest.clone()); s.agents.save_conflict = None; s.configuration_edit.edited(); s.configuration_status.clear(); }); on_merged.call(()); }
                    }, "Use saved agents" }
                    Button { class: "kanto-button", disabled: merged.is_err() || app.read().configuration_pending || app.read().configuration_edit.composing, onclick: move |_| {
                        if let Ok(agents) = &merged { app.with_mut(|s| { s.configuration = Some(value.latest.clone()); s.agents.save_conflict = None; s.agents.items = agents.clone().into_iter().map(state::agent_from_store).collect(); s.configuration_edit.edited(); s.configuration_status = "Changes merged. Save agents to apply.".into(); }); on_merged.call(()); }
                    }, "Merge non-overlapping changes" }
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_keeps_disabled_roles_tail_exact_pin_and_bytes_but_changes_identity() {
        let mut agent = new_profile("old".into(), None);
        agent.is_main_agent = false;
        agent.is_subagent = false;
        agent.model = "unavailable/exact".into();
        agent.prompt = "日本語\r\n👩‍💻\n\n".into();
        let copy = new_profile("new".into(), Some(agent.clone()));
        assert_eq!(copy.id, "new");
        assert_eq!(copy.prompt, agent.prompt);
        assert_eq!(copy.model, agent.model);
        assert!(!copy.is_main_agent && !copy.is_subagent);
    }
    #[test]
    fn compact_back_preserves_selection_and_only_closes_detail() {
        let mut page = AgentsPage {
            selected_id: Some("stable".into()),
            detail_open: true,
            stack_from: None,
        };
        assert!(page.back());
        assert_eq!(page.selected_id.as_deref(), Some("stable"));
        assert!(!page.back());
    }
}
