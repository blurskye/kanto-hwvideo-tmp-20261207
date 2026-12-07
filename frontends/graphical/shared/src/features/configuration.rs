//! Machine configuration drafts live at the application root. Explicit saves,
//! not per-keystroke autosave, carry the revision the user actually observed.
use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_client::{configuration::ConfigurationConnection, connection::ClientError};
use kanto_contracts::configuration::Configuration;
mod instructions;
pub(crate) mod operations;
pub(crate) mod state;
#[cfg(test)]
mod tests;

pub(crate) fn edited(mut app: Signal<AppState>) {
    app.with_mut(|state| {
        state.configuration_edit.edited();
        state.configuration_status = "Unsaved changes".into();
    });
}
pub(crate) fn composition(mut app: Signal<AppState>, active: bool) {
    app.write().configuration_edit.composition(active);
}
#[derive(Clone, Copy)]
pub(crate) enum PreferenceFlag {
    Subagents,
}
impl PreferenceFlag {
    fn apply(self, preferences: &mut kanto_contracts::configuration::AppPreferences, value: bool) {
        match self {
            Self::Subagents => preferences.subagents_enabled = value,
        }
    }
}
pub(crate) fn set_flag(mut app: Signal<AppState>, flag: PreferenceFlag, value: bool) {
    if app.peek().configuration_pending
        || app.peek().settings.original.blocked()
        || app.peek().configuration_edit.composing
        || app.peek().configuration.is_none()
    {
        return;
    }
    app.with_mut(|state| {
        flag.apply(&mut state.preferences, value);
        state.configuration_edit.edited();
        state.configuration_status = "Unsaved changes".into();
    });
    let receipt = submit(app, Change::Flag(flag, value));
    spawn(async move {
        let _ = receipt.await;
    });
}
/// The name the agents call you. Empty falls back to the sign-in name.
pub(crate) fn set_display_name(mut app: Signal<AppState>, name: &str) {
    let name = name.trim().to_owned();
    let state = app.peek();
    let Some(saved) = state.configuration.as_ref() else {
        return;
    };
    if state.configuration_pending
        || state.settings.original.blocked()
        || state.configuration_edit.composing
    {
        return;
    }
    let already_saved = saved.preferences.display_name == name;
    let changed = state.preferences.display_name != name;
    drop(state);
    if changed {
        app.with_mut(|state| {
            state.preferences.display_name = name.clone();
            state.configuration_edit.edited();
            state.configuration_status = if draft_changed(state) {
                "Unsaved changes".into()
            } else {
                String::new()
            };
        });
    }
    if already_saved {
        return;
    }
    let receipt = submit(app, Change::DisplayName(name));
    spawn(async move {
        let _ = receipt.await;
    });
}
pub(crate) fn set_compaction(
    mut app: Signal<AppState>,
    mode: kanto_contracts::configuration::CompactionMode,
) {
    if app.peek().configuration_pending
        || app.peek().settings.original.blocked()
        || app.peek().configuration_edit.composing
        || app.peek().configuration.is_none()
    {
        return;
    }
    app.with_mut(|state| {
        state.preferences.model_rules.all.compaction = Some(mode);
        state.configuration_edit.edited();
        state.configuration_status = "Unsaved changes".into();
    });
    let receipt = submit(app, Change::Compaction(mode));
    spawn(async move {
        let _ = receipt.await;
    });
}

pub(crate) fn set_codemode(
    mut app: Signal<AppState>,
    mode: kanto_contracts::configuration::Codemode,
) {
    if app.peek().configuration_pending
        || app.peek().settings.original.blocked()
        || app.peek().configuration_edit.composing
        || app.peek().configuration.is_none()
    {
        return;
    }
    app.with_mut(|state| {
        state.preferences.model_rules.all.codemode = Some(mode);
        state.configuration_edit.edited();
        state.configuration_status = "Unsaved changes".into();
    });
    let receipt = submit(app, Change::ToolCalling(mode));
    spawn(async move {
        let _ = receipt.await;
    });
}

/// AI › Models › one rule (every model, a provider's or a model's): shows at
/// once and saves through the machine configuration. The receipt says whether
/// it went through; a blocked save changes nothing.
pub(crate) fn set_model_rule(
    mut app: Signal<AppState>,
    scope: super::model_rules::ModelScope,
    rule: kanto_contracts::providers::model_rules::ModelRule,
) -> impl std::future::Future<Output = Result<(), ClientError>> {
    let blocked = app.peek().configuration_pending
        || app.peek().settings.original.blocked()
        || app.peek().configuration_edit.composing
        || app.peek().configuration.is_none()
        || !rule.valid();
    let receipt = (!blocked).then(|| {
        app.with_mut(|state| {
            scope.put(&mut state.preferences.model_rules, rule.clone());
            state.configuration_edit.edited();
            state.configuration_status = "Unsaved changes".into();
        });
        submit(app, Change::ModelRule(scope, rule))
    });
    async move {
        match receipt {
            Some(receipt) => receipt.await,
            None => Err(ClientError::Conflict),
        }
    }
}

enum Change {
    MoveInstructions(instructions::InstructionMove, super::draft::Edit),
    ToolCalling(kanto_contracts::configuration::Codemode),
    Compaction(kanto_contracts::configuration::CompactionMode),
    ModelRule(
        super::model_rules::ModelScope,
        kanto_contracts::providers::model_rules::ModelRule,
    ),
    DisplayName(String),
    MachineName,
    Flag(PreferenceFlag, bool),
    Agents,
    Default(kanto_contracts::conversations::sessions::DefaultRuntimeSelection),
}
pub(crate) fn save_machine_name(
    app: Signal<AppState>,
) -> impl std::future::Future<Output = Result<(), ClientError>> {
    submit(app, Change::MachineName)
}
/// Existing full-page Agents owner can submit its explicit profile edit through
/// the SAME root-retained original configuration path, without another writer.
pub(crate) fn save_agents(
    app: Signal<AppState>,
) -> impl std::future::Future<Output = Result<(), ClientError>> {
    submit(app, Change::Agents)
}
pub(crate) fn save_default(
    app: Signal<AppState>,
    default: kanto_contracts::conversations::sessions::DefaultRuntimeSelection,
) -> impl std::future::Future<Output = Result<(), ClientError>> {
    submit(app, Change::Default(default))
}
fn submit(
    mut app: Signal<AppState>,
    change: Change,
) -> impl std::future::Future<Output = Result<(), ClientError>> {
    let (send, receive) = futures_channel::oneshot::channel();
    let source = super::run_view::capture(app);
    let mut configuration = app.peek().configuration.clone();
    let agent_change = matches!(&change, Change::Agents);
    if agent_change && app.peek().agents.save_conflict.is_some() {
        let _ = send.send(Err(ClientError::Conflict));
    } else if app.peek().configuration_pending
        || app.peek().settings.original.blocked()
        || app.peek().configuration_edit.composing
        || configuration.is_none()
    {
        app.write().configuration_status =
            "Wait for the current save to finish, then try again.".into();
        let _ = send.send(Err(ClientError::Conflict));
    } else {
        let mut configuration = configuration.take().unwrap();
        let default_change = matches!(&change, Change::Default(_));
        let name_change = match &change {
            Change::MachineName => Some(operations::NameChange::Machine),
            Change::DisplayName(_) => Some(operations::NameChange::Display),
            _ => None,
        };
        if name_change == Some(operations::NameChange::Machine) {
            let name = app.peek().machine_name.clone();
            if !kanto_contracts::configuration::valid_machine_name(&name) {
                app.write().configuration_status =
                    "Use 1–64 characters without control characters for the machine name.".into();
                let _ = send.send(Err(ClientError::InvalidRequest));
                return save_receipt(receive);
            }
            configuration.machine_name = Some(name.trim().to_owned());
        }
        let instruction_move = if let Change::MoveInstructions(proposal, edit) = &change {
            if !app.peek().configuration_edit.accepts(edit)
                || !proposal.matches_draft(&app.peek())
                || !proposal.apply(&mut configuration)
            {
                app.write().configuration_status =
                    "Settings changed. Preview the instruction move again before confirming."
                        .into();
                let _ = send.send(Err(ClientError::Conflict));
                return save_receipt(receive);
            }
            Some(proposal.clone())
        } else {
            None
        };
        if let Change::ToolCalling(mode) = &change {
            configuration.preferences.model_rules.all.codemode = Some(*mode);
        }
        if let Change::Compaction(mode) = &change {
            configuration.preferences.model_rules.all.compaction = Some(*mode);
        }
        if let Change::ModelRule(scope, rule) = &change {
            scope.put(&mut configuration.preferences.model_rules, rule.clone());
        }
        if let Change::DisplayName(name) = &change {
            configuration.preferences.display_name = name.clone();
        }
        if let Change::Flag(flag, value) = &change {
            flag.apply(&mut configuration.preferences, *value);
        }
        let agent_base = agent_change.then(|| configuration.agents.clone());
        if agent_base.is_some() {
            configuration.agents = super::agents::saving::projection(&app.peek().agents.items);
        }
        if let Change::Default(default) = change {
            configuration.default_runtime = Some(default);
        }
        let edit = app.peek().configuration_edit.edit.clone();
        let default_edit = app.peek().default_runtime_edit.clone();
        match operations::retain(
            app,
            source,
            configuration,
            edit,
            default_edit,
            default_change,
            name_change,
            agent_base,
            instruction_move,
        ) {
            Ok(flight) => operations::dispatch(app, flight, send),
            Err(error) => {
                app.write().configuration_status =
                    "Not saved: you're signed out of this machine. Your edits were kept.".into();
                app.with_mut(|state| {
                    state.settings.error = Some(state.configuration_status.clone())
                });
                let _ = send.send(Err(error));
            }
        }
    }
    save_receipt(receive)
}

async fn save_receipt(
    receive: futures_channel::oneshot::Receiver<Result<(), ClientError>>,
) -> Result<(), ClientError> {
    receive.await.unwrap_or(Err(ClientError::StaleContext))
}

/// Switches show their new value at once, so saving needs no notice; a blocked
/// save says why. Failures belong to Settings.
#[component]
pub(crate) fn ConfigurationPending(app: Signal<AppState>) -> Element {
    let state = app.read();
    let original = &state.settings.original;
    let name_dirty = display_name_dirty(&state);
    let idle = !state.configuration_pending && !original.blocked();
    let can_review = if name_dirty {
        super::run_view::capture(app).owner_endpoint().is_ok()
    } else {
        original.read_current()
    };
    rsx! {
        if original.blocked() && !state.configuration_pending {
            p { class: "mb-0 mt-3 text-xs text-kanto-secondary", role: "status", "{state.configuration_status}" }
            operations::Reconciliation { app }
        }
        if idle && (name_dirty || original.name_conflict().is_some()) {
            Button { r#type: "button", class: "min-h-11 px-3 text-xs", disabled: state.configuration_edit.composing || !can_review,
                onclick: move |_| reload(app), "Read saved configuration for review" }
            if !can_review {
                p { class: "text-xs text-kanto-secondary", "The sign-in for this machine ended. Your edits were kept; sign in again to save them." }
            }
            operations::ReviewedChanges { app, agents: false }
            if name_dirty {
                Button { r#type: "button", class: "min-h-11 px-3 text-xs", disabled: state.configuration_edit.composing || !can_review,
                    onclick: move |_| {
                        let name = app.peek().preferences.display_name.clone();
                        set_display_name(app, &name);
                    }, "Retry saving your name" }
            }
        }
    }
}

fn display_name_dirty(state: &AppState) -> bool {
    state
        .configuration
        .as_ref()
        .is_some_and(|saved| state.preferences.display_name != saved.preferences.display_name)
}

#[component]
pub(crate) fn ConfigurationActions(
    app: Signal<AppState>,
    #[props(default)] agents: bool,
) -> Element {
    rsx! {
        Div { class:"grid min-w-0 gap-1", title:"Selected machine · admin settings",
            Div { class:"flex flex-wrap gap-2",
            Button { r#type:"button", class:"min-h-11 rounded-md border border-kanto-border bg-kanto-raised px-3 text-xs", aria_label:"Save configuration", disabled:app.read().configuration_pending || app.read().settings.original.blocked() || app.read().configuration_edit.composing || app.read().configuration.is_none() || (!agents && !kanto_contracts::configuration::valid_machine_name(&app.read().machine_name)),
                onclick:move |_| {
                    let source = super::run_view::capture(app);
                    let receipt = submit(app, if agents { Change::Agents } else { Change::MachineName });
                    spawn(async move {
                        if receipt.await.is_err() && source.runtime_current() {
                            crate::features::notice::show(app, "Couldn't confirm the save.");
                        }
                    });
                }, "Save" }
            Button { r#type: "button", class: "min-h-11 rounded-md border border-kanto-border px-3 text-xs", aria_label: "Discard configuration changes",
                disabled: app.read().configuration_pending || app.read().settings.original.blocked() || app.read().configuration_edit.composing || app.read().configuration.is_none(),
                onclick: move |_| discard(app, agents), "Discard changes" }
            }
            operations::Reconciliation { app }
            if draft_changed(&app.read()) && !app.read().settings.original.blocked() {
                Button { r#type: "button", class: "min-h-11 px-3 text-xs", disabled: app.read().configuration_pending || app.read().configuration_edit.composing,
                    onclick: move |_| reload(app), "Read saved configuration for review" }
            }
            operations::ReviewedChanges { app, agents }
            if !app.read().configuration_status.is_empty() && (app.read().configuration_pending || app.read().settings.error.is_none()) {
                span { class:"max-w-xs break-words text-xs text-kanto-secondary", role:"status", "{app.read().configuration_status}" }
            }
        }
    }
}

/// Deliberate draft-only discard never forgets uncertain original custody or
/// rearms a retired root. Only this form's slice changes; other drafts survive.
fn discard(mut app: Signal<AppState>, agents: bool) {
    if app.peek().configuration_pending
        || app.peek().settings.original.blocked()
        || app.peek().configuration_edit.composing
    {
        return;
    }
    if !super::run_view::capture(app).runtime_current() {
        return;
    }
    let Some(saved) = app.peek().configuration.clone() else {
        return;
    };
    app.with_mut(|state| {
        if agents {
            state.agents.items = saved
                .agents
                .into_iter()
                .map(crate::features::agents::state::agent_from_store)
                .collect();
        } else {
            state.machine_name = saved.machine_name.unwrap_or_default();
        }
        state.configuration_edit.edited();
        state.configuration_status.clear();
    });
}

#[component]
pub(crate) fn MachineNameSettings(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default)] compact: bool,
) -> Element {
    let name = app
        .read()
        .configuration
        .as_ref()
        .and_then(|c| c.machine_name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Connected machine".into());
    rsx! { super::identity::Profile { target: super::identity::Target::Machine, name, active, compact } }
}

// A new base should not make an untouched name look like a local edit.
pub(super) fn adopt_display_name(state: &mut AppState, saved: &Configuration) {
    if !display_name_dirty(state) {
        state.preferences.display_name = saved.preferences.display_name.clone();
    }
}

/// Unsaved machine name, preferences or agent edits. The new-chat model
/// (`empty_runtime`) is not a draft: it is derived at startup and saved at once
/// when chosen, so it never counts as an unsaved change here.
pub(crate) fn draft_changed(state: &AppState) -> bool {
    state.configuration.as_ref().is_some_and(|saved| {
        state.machine_name != saved.machine_name.clone().unwrap_or_default()
            || state.preferences != saved.preferences
            || state.agents.items
                != saved
                    .agents
                    .clone()
                    .into_iter()
                    .map(crate::features::agents::state::agent_from_store)
                    .collect::<Vec<_>>()
    })
}

/// Internal configuration refresh; edits made before OR after capture stay exact.
pub(crate) fn reload(mut app: Signal<AppState>) {
    if app.peek().settings.original.blocked() {
        operations::check(app); // Read ORIGINAL identity, never load today's document/replay.
        return;
    }
    if app.peek().configuration_pending || app.peek().configuration_edit.composing {
        return;
    }
    let loading = super::draft::Edit::default();
    app.write().settings.original.loading = Some(loading.clone());
    let edit = app.peek().configuration_edit.edit.clone();
    let revision = app
        .peek()
        .configuration
        .as_ref()
        .map(|configuration| configuration.revision);
    let source = super::run_view::capture(app);
    app.write().configuration_pending = true;
    app.write().configuration_status = "Loading machine configuration…".into();
    source.clone().spawn(async move {
        let preflight = source.revalidate_retained().await;
        let current = || {
            app.try_peek().is_ok_and(|state| {
                state.settings.original.loading.as_ref() == Some(&loading)
                    && !state.settings.original.blocked()
                    && state.configuration_edit.accepts(&edit)
                    && state
                        .configuration
                        .as_ref()
                        .map(|configuration| configuration.revision)
                        == revision
            })
        };
        if preflight.is_err() || !current() {
            settle_load_refusal(app, &loading);
            return;
        }
        let result = match source.owner_endpoint() {
            Ok(endpoint) => endpoint.load_configuration().await,
            Err(e) => Err(e),
        };
        if source.revalidate_retained().await.is_err() || !source.root_current() || !current() {
            settle_load_refusal(app, &loading);
            return;
        }
        app.write().settings.original.loading = None;
        app.write().configuration_pending = false;
        match result {
            Ok(saved)
                if app
                    .peek()
                    .configuration
                    .as_ref()
                    .is_none_or(|known| known.revision <= saved.revision) =>
            {
                if draft_changed(&app.peek()) {
                    if let Some(known) = revision {
                        operations::reviewed(app, source.clone(), edit.clone(), known, saved);
                    }
                    app.write().configuration_status =
                        "Loaded the saved settings. Your edits were kept.".into();
                } else {
                    app.with_mut(|state| accept_loaded(state, saved));
                }
            }
            Ok(_) => {
                app.write().configuration_status =
                    "Newer edits were kept; saved settings were not applied.".into()
            }
            Err(e) => {
                let message = format!("Could not load saved settings: {e}. Your edits were kept.");
                app.write().configuration_status = message.clone();
                app.write().settings.error = Some(message);
            }
        }
    });
}

fn settle_load_refusal(mut app: Signal<AppState>, loading: &super::draft::Edit) {
    let Ok(mut state) = app.try_write() else {
        return;
    };
    if state.settings.original.loading.as_ref() != Some(loading)
        || state.settings.original.blocked()
    {
        return;
    }
    state.settings.original.loading = None;
    state.configuration_pending = false;
    state.configuration_status = "Could not load the saved settings. Your edits were kept.".into();
    state.settings.error = Some(state.configuration_status.clone());
}

// Called only after the captured authority, view and edit checks in reload.
/// A newer saved configuration whose agents are the ones this draft started
/// from (a prompt stack save moved the revision): take it and keep the agent
/// draft, so the next agent save is made against it. False when the agents
/// changed elsewhere; that save then meets the usual conflict.
pub(crate) fn adopt_newer(state: &mut AppState, latest: Configuration) -> bool {
    let Some(known) = state.configuration.as_ref() else {
        return false;
    };
    if latest.revision <= known.revision || latest.agents != known.agents {
        return false;
    }
    if state.preferences == known.preferences {
        state.preferences = latest.preferences.clone();
    }
    if state.machine_name == known.machine_name.clone().unwrap_or_default() {
        state.machine_name = latest.machine_name.clone().unwrap_or_default();
    }
    if state.empty_runtime == known.default_runtime {
        state.empty_runtime = latest.default_runtime.clone();
    }
    state.configuration = Some(latest);
    true
}

/// The machine deleted an agent: its saved roster replaces the draft, and a
/// composer that had it picked moves to the agent that took over.
pub(crate) fn adopt_deleted(
    state: &mut AppState,
    id: &str,
    deleted: kanto_contracts::configuration::DeletedAgent,
) {
    let latest = deleted.configuration;
    if state
        .configuration
        .as_ref()
        .is_some_and(|known| state.preferences == known.preferences)
    {
        state.preferences = latest.preferences.clone();
    }
    state.agents.items = latest
        .agents
        .iter()
        .cloned()
        .map(crate::features::agents::state::agent_from_store)
        .collect();
    state.agents.save_conflict = None;
    state.empty_runtime = latest.default_runtime.clone();
    if state.runtime.selected_agent_id == id {
        state.runtime.selected_agent_id = deleted
            .deletion
            .successor
            .map(|successor| successor.id)
            .unwrap_or_default();
    }
    state.configuration = Some(latest);
    state.configuration_edit.edited();
    state.configuration_status.clear();
    state.settings.error = None;
}

fn accept_loaded(state: &mut AppState, saved: Configuration) {
    state.machine_name = saved.machine_name.clone().unwrap_or_default();
    state.preferences = saved.preferences.clone();
    state.agents.items = saved
        .agents
        .clone()
        .into_iter()
        .map(crate::features::agents::state::agent_from_store)
        .collect();
    state.empty_runtime = saved.default_runtime.clone();
    state.configuration = Some(saved);
    state.configuration_status.clear();
    state.settings.error = None;
}
