//! Feature-owned Pools / Aliases / Catalog. Never writes chat/agent selections.
mod conflict;
mod desktop;
mod family;
mod form;
mod state;
use crate::{
    features::{draft::Edit, run_view},
    models::AppState,
    primitives::controls::{Button, Input, Select},
};
pub(crate) use desktop::DesktopPools;
use dioxus::prelude::*;
use kanto_client::{
    connection::ClientError,
    providers::{pools::PoolsConnection, ProviderAccountsConnection, ProviderCatalogConnection},
};
use kanto_contracts::providers::pools::*;
use state::{Editor, State, Tab};

const UNCONFIRMED: &str = "Couldn't confirm the save. Check the saved pools before saving again.";

pub(super) fn account_choices(
    app: &AppState,
    state: &State,
) -> Vec<kanto_contracts::providers::accounts::ProviderAccountView> {
    use crate::features::provider_catalog::state::ProviderAccountStatus;
    let mut rows = app
        .auth
        .accounts
        .iter()
        .filter(|a| !state.account_lists.contains_key(&a.provider_id))
        .map(
            |a| kanto_contracts::providers::accounts::ProviderAccountView {
                region: String::new(),
                connection_message: None,
                method: String::new(),
                revision: None,
                operation_id: None,
                id: a.id.clone(),
                provider_id: a.provider_id.clone(),
                label: a.label.clone(),
                credential_present: a.credential_present,
                enabled: a.status == ProviderAccountStatus::Ready,
                claim_required: matches!(
                    a.status,
                    ProviderAccountStatus::ClaimRequired | ProviderAccountStatus::Claimed
                ),
                signed_in_as: None,
                plan: None,
            },
        )
        .collect::<Vec<_>>();
    rows.extend(state.account_lists.values().flatten().cloned());
    rows
}
fn settle_composition(mut state: Signal<State>, key: &str) {
    if !state
        .try_peek()
        .is_ok_and(|s| s.editors.get(key).is_some_and(|e| e.activity.composing))
    {
        return;
    }
    if let Ok(mut s) = state.try_write() {
        if let Some(editor) = s.editors.get_mut(key) {
            editor.activity.composition(false);
        }
        s.prune_closed_editors();
    }
}

fn reply_current(state: Signal<State>, source: &run_view::Source) -> bool {
    source.current() && state.try_peek().is_ok()
}
fn refresh(app: Signal<AppState>, mut state: Signal<State>, more: bool) {
    let source = run_view::capture(app);
    let request = Edit::default();
    let after = if more {
        state
            .peek()
            .page
            .as_ref()
            .and_then(|p| p.next_after.clone())
    } else {
        None
    };
    if state.peek().loading || state.peek().source.as_ref().is_some_and(|s| !s.current()) {
        return;
    }
    state.with_mut(|s| {
        s.loading = true;
        s.error = None;
        s.request = request.clone();
        s.source = Some(source.clone());
    });
    let check_key = {
        let s = state.peek();
        s.conflict_key.clone().filter(|_| s.unconfirmed)
    };
    source.clone().spawn(async move {
        let result = match source.endpoint() {
            Ok(c) => c.list_pools(ListPools { after, limit: 50 }).await,
            Err(error) => Err(error),
        };
        if !reply_current(state, &source) || state.peek().request != request {
            return;
        }
        state.with_mut(|s| {
            s.loading = false;
            match result {
                Ok(page) => {
                    if let Some(key) = check_key
                        .as_ref()
                        .filter(|key| s.unconfirmed && s.conflict_key.as_ref() == Some(*key))
                    {
                        s.conflict = s.editors.get(key).and_then(|editor| {
                            page.pools
                                .iter()
                                .find(|pool| {
                                    editor.base.as_ref().map_or(
                                        pool.configuration.slug == editor.draft.slug,
                                        |base| base.id == pool.id,
                                    )
                                })
                                .cloned()
                        });
                    }
                    s.merge_page(page);
                    s.prune_closed_editors();
                }
                Err(error) => s.error = Some(error.to_string()),
            }
        });
    });
}
fn open(source: run_view::Source, mut state: Signal<State>, pool: PoolView) {
    state.with_mut(|s| {
        let prefix = format!("scope-{}:", s.scope_number);
        let key = s
            .editors
            .iter()
            .find(|(key, editor)| {
                key.starts_with(&prefix) && editor.base.as_ref().is_some_and(|p| p.id == pool.id)
            })
            .map_or_else(|| format!("{prefix}{}", pool.id), |(key, _)| key.clone());
        let pool = s
            .page
            .as_ref()
            .and_then(|page| page.pools.iter().find(|row| row.id == pool.id))
            .filter(|row| row.revision >= pool.revision)
            .cloned()
            .unwrap_or(pool);
        s.editors
            .entry(key.clone())
            .or_insert_with(|| Editor::new(Some(pool.clone()), pool.configuration.clone(), source));
        s.sync_clean_editors(&pool);
        s.selected = Some(key);
        s.prune_closed_editors();
        s.conflict = None;
        s.preflight = None;
        s.error = None;
    });
}
fn new_pool(app: Signal<AppState>, mut state: Signal<State>, duplicate: bool) {
    let source = run_view::capture(app);
    state.with_mut(|s| {
        let draft = if duplicate {
            let Some(editor) = s.editor() else {
                return;
            };
            let draft = &editor.draft;
            draft.clone().duplicate(
                format!("{}-copy", draft.slug),
                format!("{} copy", draft.label),
            )
        } else {
            PoolDraft::default()
        };
        // A counter that is never reused: a discarded draft's key must not be taken over by a new one.
        let serial = s.next_draft;
        s.next_draft = s
            .next_draft
            .checked_add(1)
            .expect("pool draft keys exhausted");
        let key = format!("scope-{}:unsaved-{}", s.scope_number, serial);
        s.editors
            .insert(key.clone(), Editor::new(None, draft, source));
        s.selected = Some(key);
        s.prune_closed_editors();
        s.error = None;
        s.preflight = None;
        s.conflict = None;
    });
}
pub(super) fn save_editor(app: Signal<AppState>, state: Signal<State>) {
    start_save(app, state, true);
}
/// A saved pool's instant save: a number still being typed keeps its last
/// valid value. False when nothing was sent.
pub(super) fn autosave_editor(app: Signal<AppState>, state: Signal<State>) -> bool {
    start_save(app, state, false)
}
fn start_save(app: Signal<AppState>, mut state: Signal<State>, strict: bool) -> bool {
    if !state.peek().pending {
        state.with_mut(State::fill_identities);
    }
    let Some(editor) = state.peek().editor().cloned() else {
        return false;
    };
    if state.peek().pending
        || state.peek().unconfirmed
        || editor.activity.composing
        || (strict && !editor.invalid_numbers.is_empty())
        || !editor.source.current()
        || !editor.dirty()
        || editor.draft.slug.is_empty()
    {
        return false;
    }
    let key = state.peek().selected.clone().unwrap_or_default();
    let request = editor.request();
    let identities = editor.identity_capture();
    let activity = editor.activity.edit.clone();
    let source = editor.source;
    state.with_mut(|s| {
        s.pending = true;
        s.pending_editor = Some(key.clone());
        s.error = None;
        s.conflict = None;
    });
    source.clone().spawn(async move {
        let result = match source.endpoint() {
            Ok(c) => c.save_pool(request.clone()).await,
            Err(error) => Err(error),
        };
        if !reply_current(state, &source) {
            return;
        }
        match result {
            Ok(view) => state.with_mut(|s| {
                s.pending = false;
                s.pending_editor = None;
                s.unconfirmed = false;
                if let Some(editor) = s.editors.get_mut(&key) {
                    editor.acknowledge(view.clone(), &activity, &identities);
                }
                s.publish(view);
                s.prune_closed_editors();
            }),
            Err(error) => {
                let latest = if error == ClientError::Conflict {
                    match (request.pool_id, source.endpoint()) {
                        (Some(id), Ok(c)) => c.load_pool(id).await.ok(),
                        _ => None,
                    }
                } else {
                    None
                };
                if !reply_current(state, &source) {
                    return;
                }
                let unconfirmed = matches!(
                    error,
                    ClientError::Offline
                        | ClientError::InvalidResponse
                        | ClientError::Rejected(503)
                );
                state.with_mut(|s| {
                    s.pending = false;
                    s.pending_editor = None;
                    s.unconfirmed = unconfirmed;
                    s.conflict = latest;
                    s.conflict_key = Some(key.clone());
                    s.prune_closed_editors();
                });
                crate::features::notice::show(
                    app,
                    if unconfirmed {
                        UNCONFIRMED.to_owned()
                    } else {
                        error.to_string()
                    },
                );
            }
        }
    });
    true
}
pub(super) fn inspect_alias(app: Signal<AppState>, mut state: Signal<State>, alias_index: usize) {
    let Some(editor) = state.peek().editor().cloned() else {
        return;
    };
    let Some(pool) = editor.base.clone() else {
        return;
    };
    let Some(alias) = pool.configuration.aliases.get(alias_index) else {
        return;
    };
    let Some(alias_id) = alias.id.clone() else {
        return;
    };
    if editor.dirty() {
        crate::features::notice::show(app, "Save before checking routes.");
        return;
    }
    let request = PreflightPool {
        selection: ModelSelection::PoolAlias {
            pool_id: pool.id,
            alias_id,
            revision: pool.revision,
        },
        requirements: alias.requirements.clone(),
    };
    let source = editor.source;
    let generation = editor.activity.edit;
    source.clone().spawn(async move {
        let result = match source.endpoint() {
            Ok(c) => c.preflight_pool(request).await,
            Err(error) => Err(error),
        };
        if !reply_current(state, &source)
            || state
                .peek()
                .editor()
                .is_none_or(|e| e.activity.edit != generation)
        {
            return;
        }
        match result {
            Ok(view) => state.with_mut(|s| s.preflight = Some(view)),
            Err(error) => crate::features::notice::show(app, error.to_string()),
        }
    });
}
/// Reads the saved accounts of the chosen provider, so the account list is current.
fn load_accounts(app: Signal<AppState>, mut state: Signal<State>) {
    let source = run_view::capture(app);
    let provider = state.peek().provider.clone();
    let generation = Edit::default();
    state.with_mut(|s| s.request = generation.clone());
    source.clone().spawn(async move {
        let result = match source.endpoint() {
            Ok(c) => c.list_provider_accounts(provider.clone()).await,
            Err(error) => Err(error),
        };
        if !reply_current(state, &source) || state.peek().request != generation {
            return;
        }
        state.with_mut(|s| match result {
            Ok(accounts) if accounts.len() <= 512 => {
                s.account_lists.insert(provider, accounts);
            }
            Ok(_) => s.error = Some("Too many accounts in this pool.".into()),
            Err(error) => s.error = Some(error.to_string()),
        });
    });
}
fn load_catalog(app: Signal<AppState>, mut state: Signal<State>) {
    let source = run_view::capture(app);
    let provider = state.peek().provider.clone();
    let account = state.peek().account.clone();
    if account.is_empty() {
        return;
    }
    let request = Edit::default();
    state.with_mut(|s| {
        s.request = request.clone();
        s.loading = true;
    });
    source.clone().spawn(async move {
        let result = match source.endpoint() {
            Ok(c) => c.list_provider_models(provider, account).await,
            Err(error) => Err(error),
        };
        if !reply_current(state, &source) || state.peek().request != request {
            return;
        }
        state.with_mut(|s| {
            s.loading = false;
            match result {
                Ok(catalog) => s.catalog = Some(catalog),
                Err(error) => s.error = Some(error.to_string()),
            }
        });
    });
}
fn retire(app: Signal<AppState>, mut state: Signal<State>, request: PoolRevision) {
    if state.peek().pending || state.peek().unconfirmed {
        return;
    }
    let Some(editor) = state.peek().editor().cloned() else {
        return;
    };
    if editor
        .base
        .as_ref()
        .is_none_or(|p| p.id != request.pool_id || p.revision != request.expected_revision)
    {
        return;
    }
    let identities = editor.identity_capture();
    let source = editor.source;
    let key = state.peek().selected.clone().unwrap_or_default();
    let activity = editor.activity.edit;
    state.with_mut(|s| {
        s.pending = true;
        s.pending_editor = Some(key.clone());
    });
    source.clone().spawn(async move {
        let result = match source.endpoint() {
            Ok(c) => c.retire_pool(request).await,
            Err(error) => Err(error),
        };
        if !reply_current(state, &source) {
            return;
        }
        let failure = state.with_mut(|s| {
            s.pending = false;
            s.pending_editor = None;
            let failure = match result {
                Ok(view) => {
                    if let Some(editor) = s.editors.get_mut(&key) {
                        editor.acknowledge(view.clone(), &activity, &identities);
                    }
                    s.publish(view);
                    None
                }
                Err(error) => {
                    s.unconfirmed =
                        matches!(error, ClientError::Offline | ClientError::InvalidResponse);
                    if s.unconfirmed {
                        s.conflict_key = Some(key.clone());
                    }
                    Some(error.to_string())
                }
            };
            s.prune_closed_editors();
            failure
        });
        if let Some(message) = failure {
            crate::features::notice::show(app, message);
        }
    });
}

#[component]
pub(crate) fn PoolsModelsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default)] compact: bool,
) -> Element {
    let mut state = use_signal(State::default);
    let mut confirm = use_signal(|| None::<PoolRevision>);
    use_effect(move || {
        if active
            && state.peek().page.is_none()
            && !state.peek().loading
            && state.peek().error.is_none()
        {
            refresh(app, state, false);
        }
    });
    use_effect(use_reactive!(|active| {
        if !active {
            state.with_mut(State::close_editor);
        }
    }));
    let stale = state.read().source.as_ref().is_some_and(|s| !s.current());
    let selected = state.read().selected.clone();
    let current = state.read().editor().cloned();
    let tab = state.read().tab;
    let shown = selected.as_ref().filter(|_| active && tab != Tab::Catalog);
    // Keep dirty inputs mounted for native Undo, but don't mount clean closed forms.
    let forms: Vec<_> = state
        .read()
        .editors
        .iter()
        .filter_map(|(key, editor)| {
            let visible = shown == Some(key);
            (visible || editor.has_edits()).then(|| (key.clone(), visible))
        })
        .collect();
    let search = state.read().search.to_lowercase();
    let rows = state
        .read()
        .page
        .as_ref()
        .map(|p| {
            p.pools
                .iter()
                .filter(|p| {
                    p.configuration.label.to_lowercase().contains(&search)
                        || p.configuration.slug.contains(&search)
                })
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let accounts = account_choices(&app.read(), &state.read());
    let providers = kanto_contracts::providers::inventory::all_providers();
    let catalog_view = state.read().catalog.clone().map(|catalog| {
        let provider = providers
            .iter()
            .find(|p| p.id == catalog.provider_id)
            .map_or(catalog.provider_id.as_str(), |p| p.label);
        let title = match accounts.iter().find(|a| a.id == catalog.account_id) {
            Some(account) => format!("{provider} / {}", account.label),
            None => provider.to_owned(),
        };
        (catalog, title)
    });
    rsx! {
        style { {include_str!("pools/pools.css")} }
        section { class: "kanto-pools", aria_label: "Pools and models",
            div {
                div { class: "settings-section-head",
                    h2 { "Pools" }
                    Button { disabled: !active || stale || state.read().pending, onclick: move |_| new_pool(app, state, false),
                        crate::features::settings_controls::SettingsMenuIcon { name: "add" } "New pool"
                    }
                }
            }
            if stale {
                p { role: "alert", "The machine or account changed. These drafts are read-only." }
                Button { disabled: !active, onclick: move |_| {
                    state.with_mut(|s| {
                        s.scope_number = s.scope_number.checked_add(1).expect("scope epoch exhausted");
                        s.source = None;
                        s.page = None;
                        s.pending = false;
                        s.pending_editor = None;
                        s.loading = false;
                        s.unconfirmed = false;
                        s.error = None;
                        s.conflict = None;
                        s.conflict_key = None;
                        s.preflight = None;
                        s.catalog = None;
                        s.account_lists.clear();
                        s.request = Edit::default();
                        s.close_editor();
                    });
                    refresh(app, state, false);
                }, "Use current computer (keep drafts)" }
            }
            if let Some(error) = state.read().error.clone() { p { role: "alert", "{error}" } }
            if state.read().unconfirmed {
                Button { disabled: !active || stale || state.read().loading, onclick: move |_| refresh(app, state, false), "Check saved pools" }
            }
            div { hidden: tab == Tab::Catalog, inert: (tab == Tab::Catalog || !active).then_some("true"),
                if compact {
                details { class: "settings-release-more pool-search", summary { "Search and refresh" }
                div { class: "pool-toolbar",
                    Input { aria_label: "Search pools", placeholder: "Search pools", value: "{state.read().search}", oninput: move |e: FormEvent| state.with_mut(|s| s.search = e.value()) }
                    Button { disabled: !active || stale || state.read().pending, onclick: move |_| new_pool(app, state, false), "Create pool" }
                    Button { disabled: !active || stale || state.read().loading, onclick: move |_| refresh(app, state, false), "Refresh" }
                }
                }
                }
                div { class: "pool-master-detail", "data-detail": selected.is_some().to_string(),
                    aside { aria_label: "Saved pools",
                        if state.read().loading { crate::components::shared::loading::Loading { label: "Loading saved pools" } }
                        else if state.read().page.as_ref().is_some_and(|p| p.pools.is_empty()) { p { class: if compact { "" } else { "settings-empty" }, "No pools yet" } }
                        for pool in rows {
                            Button { key: "{pool.id}", class: "pool-list-row settings-row-button", aria_pressed: current.as_ref().and_then(|e| e.base.as_ref()).is_some_and(|p| p.id == pool.id), disabled: !active || stale,
                                onclick: { let pool = pool.clone(); move |_| open(run_view::capture(app), state, pool.clone()) },
                                span { class: "settings-row-icon", crate::features::settings_controls::SettingsMenuIcon { name: "pools" } }
                                span { class: "settings-row-copy", strong { "{pool.configuration.label}" }
                                    small { "{pool.configuration.slug} · {pool.configuration.aliases.iter().map(|a| a.targets.len()).sum::<usize>()} routes"
                                        if pool.retired { " · Retired" } else if pool.configuration.paused { " · Paused" }
                                    }
                                }
                            }
                        }
                        if state.read().page.as_ref().is_some_and(|p| p.next_after.is_some()) { Button { disabled: state.read().loading || stale || !active, onclick: move |_| refresh(app, state, true), "More pools" } }
                        for (key, editor) in state.read().editors.iter().filter(|(_, e)| e.base.is_none() || !e.source.current()) {
                            Button { key: "{key}", disabled: !active, onclick: { let key = key.clone(); move |_| state.with_mut(|s| { s.selected = Some(key.clone()); s.prune_closed_editors(); }) },
                                if editor.source.current() { "Unsaved: {editor.draft.label}" } else { "Kept read-only: {editor.draft.label}" }
                            }
                        }
                    }
                    crate::features::settings_controls::SettingsModal {
                        title: current.as_ref().map(|e| e.draft.label.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| "New pool".into()),
                        open: active && selected.is_some() && tab != Tab::Catalog, compact,
                        on_close: move |_| state.with_mut(|s| { s.close_editor(); s.tab = Tab::Pools; }),
                        nav { class: "pool-tabs", aria_label: "Pool sections",
                            Button { aria_pressed: tab == Tab::Pools, onclick: move |_| state.with_mut(|s| s.tab = Tab::Pools), "General" }
                            Button { aria_pressed: tab == Tab::Aliases, onclick: move |_| state.with_mut(|s| s.tab = Tab::Aliases), "Aliases" }
                        }
                        for (key, visible) in forms {
                            div { key: "{key}", hidden: !visible, inert: (!visible).then_some(""),
                                form::PoolEditor { state, app, editor_key: key.clone(), active: visible && !stale, aliases_only: tab == Tab::Aliases }
                            }
                        }
                        if let Some(editor) = current {
                            if !editor.source.current() { p { role: "status", "Draft from another machine. It's read-only here." } }
                            div { class: "pool-actions",
                                Button { disabled: !active || stale || !editor.source.current() || state.read().pending || editor.base.as_ref().is_some_and(|p| p.retired) || state.read().unconfirmed || !editor.dirty() || editor.draft.slug.is_empty() || editor.activity.composing || !editor.invalid_numbers.is_empty(),
                                    onclick: move |_| save_editor(app, state), if state.read().pending { "Saving…" } else { "Save pool" } }
                                Button { disabled: !active || state.read().pending || !editor.has_edits(), onclick: move |_| state.with_mut(|s| {
                                    if let Some(key) = s.selected.clone() { if let Some(e) = s.editors.get_mut(&key) { if let Some(base) = &e.base { e.draft = base.configuration.clone(); e.activity.composition(false); e.rekey(); } else { s.editors.remove(&key); s.selected = None; } } }
                                }), "Discard changes" }
                                Button { disabled: !active || stale || !editor.source.current() || state.read().pending, onclick: move |_| new_pool(app, state, true), "Copy this draft" }
                                if let Some(base) = editor.base.clone().filter(|p| !p.retired) {
                                    Button { disabled: !active || stale || !editor.source.current() || state.read().pending || state.read().unconfirmed || editor.dirty(), onclick: move |_| confirm.set(Some(PoolRevision { pool_id: base.id.clone(), expected_revision: base.revision })), "Retire pool" }
                                }
                            }
                        } else { p { "Choose a pool to edit it, or create one." } }
                        if let Some(view) = state.read().preflight.clone() {
                            h3 { "Eligible routes" }
                            p { "{view.quota_support}" }
                            table { caption { "Check routes (no model requests)" }
                                thead { tr { th { "Provider/account" } th { "Exact model" } th { "Eligibility" } } }
                                tbody { for route in view.routes { tr { td { "{route.provider_id} / {route.account_id}" } td { "{route.model_id}" }
                                    td { if route.reasons.is_empty() { "Eligible under these requirements" } else { for reason in route.reasons { p { "{reason.label()}" } } } }
                                } } }
                            }
                        }
                        if state.read().conflict.is_some() { p { role: "status", "Pools changed elsewhere. Review the comparison." } }
                    }
                }
            }
            div {
                section { class: "settings-release-section",
                    h2 { "Models" }
                    div { class: "settings-card",
                        Button { class: "settings-row-button", disabled: !active || stale, onclick: move |_| state.with_mut(|s| s.tab = Tab::Catalog),
                            span { class: "settings-row-icon", crate::features::settings_controls::SettingsMenuIcon { name: "search" } }
                            span { class: "settings-row-copy", strong { "Browse models" } small { "See what each account offers" } }
                            span { class: "settings-row-chevron", aria_hidden: "true", crate::features::settings_controls::SettingsChevronIcon {} }
                        }
                    }
                }
            }
            crate::features::settings_controls::SettingsModal {
                title: "Browse models", open: active && tab == Tab::Catalog, compact,
                on_close: move |_| state.with_mut(|s| s.tab = Tab::Pools),
                label { "Provider"
                    Select { value: "{state.read().provider}", disabled: !active || stale || state.read().loading,
                        onchange: move |e: FormEvent| {
                            state.with_mut(|s| { s.provider = e.value(); s.account.clear(); s.catalog = None; });
                            load_accounts(app, state);
                        },
                        for provider in providers { option { value: provider.id, "{provider.label}" } }
                    }
                }
                label { "Account"
                    Select { value: "{state.read().account}", disabled: !active || stale || state.read().loading,
                        onchange: move |e: FormEvent| {
                            state.with_mut(|s| { s.account = e.value(); s.catalog = None; });
                            load_catalog(app, state);
                        },
                        option { value: "", "Choose account" }
                        for account in accounts.iter().filter(|a| a.provider_id == state.read().provider) { option { value: "{account.id}", "{account.label}" } }
                    }
                }
                if let Some((catalog, title)) = catalog_view {
                    table { caption { "{title}" }
                        thead { tr { th { "Exact model" } th { "Protocol" } th { "Context" } th { "Output" } } }
                        tbody { for model in catalog.models { tr { td { "{model.label}" small { "{model.id}" } } td { "{model.protocol.label()}" }
                            td { "{model.capabilities.context_window.value().map(|n| n.to_string()).unwrap_or_else(|| String::from(\"Unknown\"))}" }
                            td { "{model.capabilities.max_output_tokens.value().map(|n| n.to_string()).unwrap_or_else(|| String::from(\"Unknown\"))}" }
                        } } }
                    }
                } else { p { "Choose an account to see its models." } }
                details { summary { "Choose a pool alias for new messages" }
                    crate::features::provider_catalog::pool_picker::ComposerPoolSelection { app, active: active && !stale }
                }
                p { "Changes apply to new messages. Work already started isn't changed." }
            }
            crate::primitives::motion::Presented { open: active && state.read().conflict.is_some() && state.read().conflict_key.is_some(),
            if active { if let (Some(remote), Some(editor_key)) = (state.read().conflict.clone(), state.read().conflict_key.clone()) { conflict::PoolConflictDialog { state, remote, editor_key } } }
            }
            crate::primitives::motion::Presented { open: active && confirm().is_some(),
            if active { if let Some(request) = confirm() {
                crate::features::dialogs::ConfirmSettingsActionDialog { title: "Retire this pool?", description: "Agents and chats that use this pool stop working until you choose another model.", action: "Retire pool",
                    on_cancel: move |_| confirm.set(None), on_confirm: move |_| { confirm.set(None); retire(app, state, request.clone()); }
                }
            } }
            }
        }
    }
}
