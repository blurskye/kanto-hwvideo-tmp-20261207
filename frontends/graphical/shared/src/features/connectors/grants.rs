//! Who can start work: each person's permission to start work from a chat,
//! with one exact model, an optional project, file tools and limits. Runtime
//! seals verified session/device/resource epochs. No tokens in this view.
mod state;
use super::desktop::destination_name;
use crate::{
    components::shared::dropdown::{Dropdown, DropdownOption},
    features::{
        dialogs::{ConfirmSettingsActionDialog, SettingsDialog},
        provider_catalog::{selection::use_ready_catalogs, state::ProviderAccountStatus},
        run_view,
        settings::kit::{SkAddRow, SkCard, SkRow, SkSection, SkSwitch},
    },
    models::AppState,
    primitives::controls::{Button, Fieldset, Input},
};
use dioxus::prelude::*;
use kanto_client::connectors::ConnectorConnection;
use kanto_contracts::connectors::*;
use state::*;
#[derive(Clone)]
enum Confirmation {
    Save(SaveSenderGrant),
    Revoke(SenderGrantView, run_view::Source, ConnectorRevision),
    Select(GrantDraft, ConnectorRevision, run_view::Source),
    Discard,
}

/// The file tools a person may be given; nothing else runs from a chat.
const TOOLS: [(ConnectorTool, &str, &str); 4] = [
    (ConnectorTool::Glob, "Find files", "folder"),
    (ConnectorTool::Grep, "Search files", "search"),
    (ConnectorTool::FileRead, "Read files", "file"),
    (ConnectorTool::FilePatch, "Edit files", "edit"),
];

fn model_value(provider_id: &str, account_id: &str, model_id: &str) -> String {
    serde_json::to_string(&(provider_id, account_id, model_id)).unwrap_or_default()
}

/// Each signed-in account's chat models: "Model · Provider · Account".
fn model_options(app: &AppState) -> Vec<DropdownOption> {
    let ready = app
        .auth
        .accounts
        .iter()
        .filter(|account| account.status == ProviderAccountStatus::Ready)
        .collect::<Vec<_>>();
    let mut options = Vec::new();
    for catalog in app.account_catalogs.values() {
        let Some(account) = ready.iter().find(|account| {
            account.provider_id == catalog.provider_id && account.id == catalog.account_id
        }) else {
            continue;
        };
        let from = format!(
            "{} · {}",
            crate::features::quota_usage::provider_name(&catalog.provider_id),
            account.label
        );
        for model in catalog
            .models
            .iter()
            .filter(|model| model.is_conversation())
        {
            options.push(DropdownOption {
                value: model_value(&catalog.provider_id, &catalog.account_id, &model.id),
                label: format!("{} · {from}", model.label),
            });
        }
    }
    options
}

#[component]
pub(super) fn SenderGrants(app: Signal<AppState>, view: ConnectorView, active: bool) -> Element {
    let wide = crate::routes::use_wide_layout();
    let mut state = use_signal(GrantState::default);
    let mut confirmation = use_signal(|| None::<Confirmation>);
    use_ready_catalogs(app, active);
    use_effect(move || {
        let app = app.read();
        let _ = (&app.runtime.selection_epoch, &app.auth.selection_epoch);
        let obsolete = state.peek().pending
            && state
                .peek()
                .pending_source
                .as_ref()
                .is_some_and(|s| !s.runtime_current());
        if obsolete {
            let mut s = state.write();
            s.pending = false;
            s.generation = s.generation.wrapping_add(1);
        }
    });
    let current = state.read();
    let draft = current.draft.clone();
    let rows = current.rows.clone();
    let pending = current.pending;
    let composing = current.activity.composing;
    let notice = current.notice.clone();
    let dirty = current.dirty();
    let stale = current.draft.is_some()
        && (!current
            .source
            .as_ref()
            .is_some_and(run_view::Source::runtime_current)
            || current.connection.as_ref().is_none_or(|c| {
                c.id != view.definition.id || c.expected_revision != view.definition.revision
            }));
    let more = current.more;
    let loaded = current.loaded_for.as_ref() == Some(&view.definition.id)
        && current.loaded_revision == Some(view.definition.revision)
        && current
            .loaded_source
            .as_ref()
            .is_some_and(run_view::Source::runtime_current);
    drop(current);
    let rows = if loaded { rows } else { Vec::new() };
    let target = ConnectorRevision {
        id: view.definition.id.clone(),
        expected_revision: view.definition.revision,
    };
    let load = use_callback({
        let target = target.clone();
        move |more: bool| {
            if !active || state.peek().pending {
                return;
            }
            let source = run_view::capture(app);
            let Ok(endpoint) = source.connection.endpoint.clone() else {
                return;
            };
            let id = target.id.clone();
            let after = if more && loaded {
                state.peek().after.clone()
            } else {
                None
            };
            let revision = target.expected_revision;
            let generation = state.peek().generation;
            {
                let mut s = state.write();
                s.pending = true;
                s.pending_source = Some(source.clone());
            }
            source.clone().spawn(async move {
                let result = endpoint
                    .sender_grants(SenderGrantRequest {
                        connection_id: id.clone(),
                        after: after.clone(),
                        limit: 50,
                    })
                    .await;
                if !source.runtime_current() {
                    return;
                }
                let Ok(mut s) = state.try_write() else {
                    return;
                };
                if s.generation != generation {
                    return;
                }
                s.pending = false;
                match result {
                    Ok(page) => {
                        if after.is_none() {
                            s.rows.clear();
                        }
                        for row in page.items {
                            if let Some(old) = s.rows.iter_mut().find(|g| g.id == row.id) {
                                if old.revision <= row.revision {
                                    *old = row;
                                }
                            } else {
                                s.rows.push(row);
                            }
                        }
                        s.loaded_for = Some(id);
                        s.loaded_revision = Some(revision);
                        s.loaded_source = Some(source);
                        s.after = page.next_after;
                        s.more = page.has_more;
                    }
                    Err(_) => s.notice = Some("Couldn't load permissions.".into()),
                }
            });
        }
    });
    let select = use_callback(
        move |(draft, connection): (GrantDraft, ConnectorRevision)| {
            if !active || state.peek().pending || state.peek().activity.composing {
                return;
            }
            if state.peek().dirty() || state.peek().uncertain.is_some() {
                confirmation.set(Some(Confirmation::Select(
                    draft,
                    connection,
                    run_view::capture(app),
                )));
                return;
            }
            let mut s = state.write();
            s.baseline = Some(draft.clone());
            s.draft = Some(draft);
            s.connection = Some(connection);
            s.source = Some(run_view::capture(app));
            s.generation = s.generation.wrapping_add(1);
            s.activity.edited();
            s.notice = None;
        },
    );
    let confirm_target = target.clone();
    let confirm = use_callback(move |()| {
        if !active || state.peek().pending || state.peek().activity.composing {
            return;
        }
        let Some(action) = confirmation.take() else {
            return;
        };
        if let Confirmation::Discard = action {
            let mut s = state.write();
            s.draft = None;
            s.baseline = None;
            s.connection = None;
            s.source = None;
            s.uncertain = None;
            s.notice = None;
            s.generation = s.generation.wrapping_add(1);
            return;
        }
        if let Confirmation::Select(draft, connection, source) = action {
            if !source.runtime_current() || connection != confirm_target {
                crate::features::notice::show(app, "The connection changed. Nothing was replaced.");
                return;
            }
            let mut s = state.write();
            s.baseline = Some(draft.clone());
            s.draft = Some(draft);
            s.connection = Some(connection);
            s.source = Some(source);
            s.generation = s.generation.wrapping_add(1);
            s.activity.edited();
            s.uncertain = None;
            return;
        }
        let source = match &action {
            Confirmation::Revoke(_, source, connection) => {
                if connection != &confirm_target {
                    crate::features::notice::show(
                        app,
                        "The connection changed. Nothing was revoked.",
                    );
                    return;
                }
                source.clone()
            }
            _ => {
                let Some(source) = state.peek().source.clone() else {
                    return;
                };
                source
            }
        };
        if !source.runtime_current() {
            crate::features::notice::show(
                app,
                "This is from an earlier session. Nothing was saved.",
            );
            return;
        }
        let source = source;
        let Ok(endpoint) = source.connection.endpoint.clone() else {
            return;
        };
        let generation = state.peek().generation;
        let edit = state.peek().activity.edit.clone();
        {
            let mut s = state.write();
            s.pending = true;
            s.pending_source = Some(source.clone());
        }
        let saving = if let Confirmation::Save(request) = &action {
            state.write().uncertain = Some(request.clone());
            true
        } else {
            false
        };
        source.clone().spawn(async move {
            let result = match action {
                Confirmation::Save(request) => endpoint.save_sender_grant(request).await.map(Some),
                Confirmation::Revoke(row, _, _) => endpoint
                    .revoke_sender_grant(RevokeSenderGrant {
                        id: row.id,
                        expected_revision: row.revision,
                        confirmed: true,
                    })
                    .await
                    .map(|_| None),
                Confirmation::Select(_, _, _) | Confirmation::Discard => return,
            };
            if !source.runtime_current() {
                return;
            }
            let Ok(mut s) = state.try_write() else {
                return;
            };
            if s.generation != generation {
                return;
            }
            s.pending = false;
            let refresh = result.is_ok();
            if refresh {
                s.invalidate_rows();
            }
            match result {
                Ok(Some(receipt)) => {
                    if s.acknowledge(receipt, generation, &edit) {
                        s.draft = None;
                        s.baseline = None;
                        s.notice = None;
                    } else {
                        crate::features::notice::show(app, "Saved, without your later changes.");
                    }
                }
                Ok(None) => s.notice = None,
                Err(e) => {
                    if saving
                        && crate::features::settings_services::write_settled::<()>(&Err(e.clone()))
                    {
                        s.uncertain = None;
                    }
                    crate::features::notice::show(
                        app,
                        "Couldn't confirm the change. Check the list before trying again.",
                    );
                }
            }
            drop(s);
            if refresh {
                load.call(false);
            }
        });
    });
    // Opening the tab, or a new connection version, loads its list.
    let key = (view.definition.id.clone(), view.definition.revision);
    use_effect(use_reactive!(|active, key| {
        let _ = &key;
        if active {
            load.call(false);
        }
    }));
    let models = model_options(&app.read());
    let (projects, project_ids) = {
        let state = app.read();
        let registered = &state.projects.registered;
        (
            std::iter::once(DropdownOption {
                value: String::new(),
                label: "No project".into(),
            })
            .chain(registered.iter().map(|project| DropdownOption {
                value: project.id.clone(),
                label: project.label.clone(),
            }))
            .collect::<Vec<_>>(),
            registered
                .iter()
                .map(|project| project.id.clone())
                .collect::<Vec<_>>(),
        )
    };
    let model_name = {
        let models = models.clone();
        move |inference: &ExactInference| {
            let value = model_value(
                &inference.provider_id,
                &inference.account_id,
                &inference.model_id,
            );
            models
                .iter()
                .find(|option| option.value == value)
                .and_then(|option| option.label.split(" · ").next().map(str::to_owned))
                .unwrap_or_else(|| inference.model_id.clone())
        }
    };
    let destinations = view.definition.draft.access.destinations.clone();
    let first_chat = destinations.first().cloned();
    let no_chat = first_chat.is_none();
    let busy = !active || pending || composing;
    let uncertain = state.read().uncertain.is_some();
    let dialog = draft.clone().map(|draft| {
        let saved = draft.revision.is_some();
        let title = if draft.restrictions.sender_id.is_empty() {
            "Add person".to_owned()
        } else {
            draft.restrictions.sender_id.clone()
        };
        let inference = &draft.restrictions.inference;
        let chosen = model_value(&inference.provider_id, &inference.account_id, &inference.model_id);
        let mut model_choices = models.clone();
        if !inference.model_id.is_empty() && !model_choices.iter().any(|option| option.value == chosen) {
            model_choices.push(DropdownOption {
                value: chosen.clone(),
                label: format!("{} · Unavailable", inference.model_id),
            });
        }
        let project = draft.restrictions.project_directory_id.clone().unwrap_or_default();
        let mut project_choices = projects.clone();
        if !project.is_empty() && !project_ids.contains(&project) {
            project_choices.push(DropdownOption { value: project.clone(), label: "A removed project".into() });
        }
        let mut chat_choices = destinations
            .iter()
            .enumerate()
            .map(|(index, destination)| DropdownOption { value: index.to_string(), label: destination_name(destination) })
            .collect::<Vec<_>>();
        let chat = destinations
            .iter()
            .position(|destination| destination == &draft.restrictions.destination)
            .map(|index| index.to_string())
            .unwrap_or_default();
        if chat.is_empty() {
            chat_choices.push(DropdownOption { value: String::new(), label: destination_name(&draft.restrictions.destination) });
        }
        let mut close = move |_: ()| {
            if state.peek().pending {
                return;
            }
            if state.peek().dirty() || state.peek().uncertain.is_some() {
                confirmation.set(Some(Confirmation::Discard));
            } else {
                let mut s = state.write();
                s.draft = None;
                s.baseline = None;
                s.notice = None;
            }
        };
        let save_target = target.clone();
        let footer = rsx! {
            span { class: "grow" }
            Button { r#type: "button", class: "sk-btn ghost", disabled: pending, onclick: move |_| close(()), "Cancel" }
            Button { r#type: "button", class: "sk-btn primary", disabled: composing || stale || (!dirty && !saved && !uncertain),
                onclick: move |_| {
                    let request = state.peek().uncertain.clone().map(Ok).unwrap_or_else(|| {
                        let s = state.peek();
                        s.draft.as_ref().ok_or_else(|| "Close and open it again.".to_owned()).and_then(|d| d.request(save_target.clone()))
                    });
                    match request {
                        Ok(request) => confirmation.set(Some(Confirmation::Save(request))),
                        Err(e) => crate::features::notice::show(app, e),
                    }
                },
                if uncertain { "Check save" } else { "Save" } }
        };
        rsx! {
            SettingsDialog { title, desktop: wide, sheet: !wide, blocked: pending, footer, on_close: move |_| close(()),
                if stale { p { class: "sk-note", role: "status", "The connection changed. Close and reopen to edit." } }
                Fieldset { class: "sk-form", disabled: busy || stale,
                    oncompositionstart: move |_| state.write().activity.composition(true),
                    oncompositionend: move |_| state.write().activity.composition(false),
                    div { class: "sk-grid",
                        label { class: "sk-field", span { "User ID" }
                            Input { class: "sk-input mono", disabled: saved, value: draft.restrictions.sender_id.clone(),
                                oninput: move |e: FormEvent| state.write().edited(|d| d.restrictions.sender_id = e.value()) }
                        }
                        div { class: "sk-field", span { "Chat" }
                            Dropdown { aria_label: "Chat", value: chat, options: chat_choices, disabled: saved || busy,
                                on_change: {
                                    let destinations = destinations.clone();
                                    move |index: String| {
                                        if let Some(destination) = index.parse::<usize>().ok().and_then(|index| destinations.get(index)) {
                                            state.write().edited(|d| d.restrictions.destination = destination.clone());
                                        }
                                    }
                                } }
                        }
                        div { class: "sk-field", span { "Model" }
                            Dropdown { aria_label: "Model", value: chosen, options: model_choices, searchable: true, disabled: busy,
                                on_change: move |value: String| {
                                    if let Ok((provider_id, account_id, model_id)) = serde_json::from_str::<(String, String, String)>(&value) {
                                        state.write().edited(|d| d.restrictions.inference = ExactInference { provider_id, account_id, model_id });
                                    }
                                } }
                        }
                        div { class: "sk-field", span { "Project" }
                            Dropdown { aria_label: "Project", value: project, options: project_choices, disabled: busy,
                                on_change: move |id: String| state.write().edited(|d| d.restrictions.project_directory_id = (!id.is_empty()).then_some(id)) }
                        }
                    }
                    div { class: "sk-field", span { "Tools" }
                        SkCard {
                            for (tool, label, icon) in TOOLS {
                                SkRow { key: "{label}", title: label, icon: icon.to_owned(), meta: if wide { String::new() } else { tool.name().to_owned() },
                                    end: rsx! { SkSwitch { label, value: draft.restrictions.tools.contains(&tool), disabled: busy || stale,
                                        on_change: move |on: bool| state.write().edited(|d| {
                                            d.restrictions.tools.remove(&tool);
                                            if on { d.restrictions.tools.insert(tool); }
                                        }) } } }
                            }
                        }
                    }
                    div { class: "sk-grid",
                        for (index, name) in ["Model calls", "Tool calls", if wide { "Time limit" } else { "Seconds" }].into_iter().enumerate() {
                            label { key: "{index}", class: "sk-field", span { "{name}" }
                                if wide && index == 2 {
                                    span { class: "sk-suffix",
                                        Input { class: "sk-input", inputmode: "numeric", value: draft.limits[index].clone(),
                                            oninput: move |e: FormEvent| state.write().edited(|d| d.limits[index] = e.value()) }
                                        small { "s" }
                                    }
                                } else {
                                    Input { class: "sk-input", inputmode: "numeric", value: draft.limits[index].clone(),
                                        oninput: move |e: FormEvent| state.write().edited(|d| d.limits[index] = e.value()) }
                                }
                            }
                        }
                    }
                }
            }
        }
    });
    let confirm_text = confirmation().map(|action| match action {
        Confirmation::Save(r) => {
            let tools = r.restrictions.tools.len();
            (
                "Allow this person to start work?",
                format!(
                    "{} can use {}{}, up to {} model calls per message.",
                    r.restrictions.sender_id,
                    model_name(&r.restrictions.inference),
                    if tools > 0 {
                        format!(" with {tools} file tools")
                    } else {
                        String::new()
                    },
                    r.restrictions.limits.model_attempts,
                ),
                "Allow",
            )
        }
        Confirmation::Revoke(row, _, _) => (
            "Revoke sender permission?",
            format!(
                "{} can no longer start work from this chat.",
                row.restrictions.sender_id
            ),
            "Revoke",
        ),
        Confirmation::Select(_, _, _) => (
            "Replace your edits?",
            "Your changes to this permission are lost.".to_owned(),
            "Replace",
        ),
        Confirmation::Discard => (
            "Discard these changes?",
            "Your changes to this permission are lost.".to_owned(),
            "Discard",
        ),
    });
    let rows_empty = rows.is_empty();
    let list = rows
        .into_iter()
        .map(|row| {
            let meta = [
                destination_name(&row.restrictions.destination),
                model_name(&row.restrictions.inference),
                row.explanation.clone(),
            ]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            (row, meta)
        })
        .collect::<Vec<_>>();
    rsx! {
        div { inert: (!active).then_some("true"),
            SkSection { title: "Who can start work",
                if let Some(notice) = notice.clone().filter(|_| draft.is_none()) { p { class: "sk-note", role: "status", "{notice}" } }
                SkCard {
                    for (row, meta) in list {
                        SkRow { key: "{row.id}", title: row.restrictions.sender_id.clone(), icon: "users", meta,
                            onclick: (!busy).then(|| EventHandler::new({ let row = row.clone(); let target = target.clone(); move |_: ()| select.call((GrantDraft::saved(&row), target.clone())) })),
                            end: rsx! { Button { r#type: "button", class: "sk-btn danger", disabled: busy || !row.enabled,
                                onclick: { let row = row.clone(); let target = target.clone(); move |_| {
                                    // Revoke is a new verified current-origin administrative operation.
                                    confirmation.set(Some(Confirmation::Revoke(row.clone(), run_view::capture(app), target.clone())));
                                } },
                                if row.enabled { "Revoke" } else { "Revoked" } } } }
                    }
                    if rows_empty {
                        if !loaded && pending { crate::components::shared::loading::Loading { label: "Loading" } } else { p { class: "sk-empty-line", "No one yet" } }
                    }
                    SkAddRow { label: "Add person", disabled: busy || no_chat,
                        on_click: { let target = target.clone(); move |_| if let Some(chat) = &first_chat { select.call((GrantDraft::new(chat.clone()), target.clone())); } } }
                }
                if more { Button { r#type: "button", class: "sk-btn ghost", disabled: busy, onclick: move |_| load.call(true), "Show more" } }
            }
        }
        {dialog}
        if active {
            crate::primitives::motion::Presented { open: confirm_text.is_some(),
                if let Some((title, description, action)) = confirm_text {
                    ConfirmSettingsActionDialog { title: title.to_owned(), description, action: action.to_owned(),
                        on_cancel: move |_| confirmation.set(None), on_confirm: move |_| confirm.call(()) }
                }
            }
        }
    }
}
