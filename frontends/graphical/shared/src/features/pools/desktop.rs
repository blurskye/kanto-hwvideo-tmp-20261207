//! Wide Pools: "Default for new chats", then the pool list. A pool opens as
//! its own page (`settings/models/<pool id>` or a separate draft route)
//! with its name, the accounts it routes to and how it picks between them.
//! Each account row is a route of the pool's alias; its members follow the
//! routes, so the backend's member list never needs editing by hand.
use super::family;
use super::form::{
    number, parse_reset_policy, parse_strategy, reset_policy_id, strategy_id, RESET_POLICIES,
};
use super::state::RouteCatalog;
use super::*;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::conversations::composer::{RuntimePicker, RuntimePickerOption};
use crate::features::provider_catalog::state::RuntimePickerView as RuntimePickerKind;
use crate::features::settings::autosave::{self, use_autosave, FieldProblems};
use crate::features::settings::kit::{
    use_detail, DetailAction, DetailPage, MenuButton, MenuItem, SkAddRow, SkCard, SkIcon, SkPage,
    SkRow, SkSection, SkSwitch,
};
use kanto_contracts::providers::catalog::AccountCatalog;
use kanto_frontend_shared::presentation::pools::{
    alternates_label, reset_policy_label, routing_strategy_label, ROUTING_STRATEGIES,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

fn draft_route(key: &str) -> String {
    format!("draft-{key}")
}

/// An account choice's dropdown value. Ids never hold a newline.
fn account_value(provider_id: &str, account_id: &str) -> String {
    format!("{provider_id}\n{account_id}")
}

fn parse_account_value(value: &str) -> Option<(String, String)> {
    let (provider, account) = value.split_once('\n')?;
    (!provider.is_empty() && !account.is_empty()).then(|| (provider.to_owned(), account.to_owned()))
}

fn accounts_meta(count: usize) -> String {
    if count == 1 {
        "1 account".to_owned()
    } else {
        format!("{count} accounts")
    }
}

fn provider_label(provider_id: &str) -> String {
    kanto_contracts::providers::inventory::find_provider(provider_id)
        .map_or_else(|| provider_id.to_owned(), |p| p.label.to_owned())
}

fn route_selected(state: &State, item: &str) -> bool {
    if let Some(key) = item.strip_prefix("draft-") {
        return state.selected.as_deref() == Some(key) && state.editors.contains_key(key);
    }
    let prefix = format!("scope-{}:", state.scope_number);
    state.selected.as_ref().is_some_and(|key| {
        key.starts_with(&prefix)
            && state.editors.get(key).is_some_and(|editor| {
                editor.source.current() && editor.base.as_ref().is_some_and(|pool| pool.id == item)
            })
    })
}

fn current_list_pool<'a>(state: &'a State, item: &str) -> Option<&'a PoolView> {
    state
        .page
        .as_ref()
        .filter(|_| state.source.as_ref().is_some_and(run_view::Source::current))
        .and_then(|page| page.pools.iter().find(|pool| pool.id == item))
}

/// Selects a kept draft or a saved pool already in the current list.
fn follow_route(app: Signal<AppState>, mut state: Signal<State>, item: Option<&str>) {
    let Some(item) = item else {
        if state.peek().selected.is_some() {
            state.with_mut(State::close_editor);
        }
        return;
    };
    if route_selected(&state.peek(), item) {
        return;
    }
    if let Some(key) = item.strip_prefix("draft-") {
        state.with_mut(|s| {
            s.selected = s.editors.contains_key(key).then(|| key.to_owned());
            s.prune_closed_editors();
            s.error = None;
            s.preflight = None;
            s.conflict = None;
        });
        return;
    }
    let pool = current_list_pool(&state.peek(), item).cloned();
    match pool {
        Some(pool) => open(run_view::capture(app), state, pool),
        None if state.peek().selected.is_some() => state.with_mut(State::close_editor),
        None => {}
    }
}

/// Saved detail routes can point past the first page, or outlive a failed list read.
#[component]
fn SavedPoolLoad(app: Signal<AppState>, state: Signal<State>, pool_id: String) -> Element {
    let detail = use_detail();
    let mut error = use_signal(|| None::<ClientError>);
    let requested_id = pool_id.clone();
    let mut read = use_future(move || {
        let id = requested_id.clone();
        let source = run_view::capture(app);
        let scope_number = state.peek().scope_number;
        async move {
            let cached = current_list_pool(&state.peek(), &id).cloned();
            let result = match (cached, source.endpoint()) {
                (Some(pool), Ok(_)) => Ok(pool),
                (None, Ok(c)) => c.load_pool(id.clone()).await,
                (_, Err(error)) => Err(error),
            };
            if !reply_current(state, &source)
                || state.peek().scope_number != scope_number
                || detail.item().as_deref() != Some(id.as_str())
                || route_selected(&state.peek(), &id)
            {
                return;
            }
            match result {
                Ok(pool) => open(source, state, pool),
                Err(reason) => error.set(Some(reason)),
            }
        }
    });
    rsx! {
        DetailPage { title: pool_id,
            if let Some(reason) = error() {
                p { class: "sk-note", role: "alert", "{reason}" }
                Button { r#type: "button", class: "sk-btn", onclick: move |_| {
                    error.set(None);
                    read.restart();
                }, "Retry" }
            } else {
                crate::components::shared::loading::Loading { label: "Loading" }
            }
        }
    }
}

/// The list switch: saves the pool with only `paused` flipped.
fn set_paused(
    app: Signal<AppState>,
    mut state: Signal<State>,
    source: run_view::Source,
    pool: PoolView,
    paused: bool,
) {
    if state.peek().pending || !source.current() {
        return;
    }
    let mut draft = pool.configuration.clone();
    draft.paused = paused;
    let request = SavePool {
        pool_id: Some(pool.id.clone()),
        expected_revision: pool.revision,
        draft,
    };
    state.with_mut(|s| s.pending = true);
    source.clone().spawn(async move {
        let result = match source.endpoint() {
            Ok(c) => c.save_pool(request).await,
            Err(error) => Err(error),
        };
        if !reply_current(state, &source) {
            return;
        }
        let latest = if matches!(&result, Err(ClientError::Conflict)) {
            match source.endpoint() {
                Ok(c) => c.load_pool(pool.id).await.ok(),
                Err(_) => None,
            }
        } else {
            None
        };
        if !reply_current(state, &source) {
            return;
        }
        let failure = result.as_ref().err().map(ToString::to_string);
        state.with_mut(|s| {
            s.pending = false;
            match result {
                Ok(view) => s.publish(view),
                Err(_) => {
                    if let Some(view) = latest {
                        s.publish(view);
                    }
                }
            }
            s.prune_closed_editors();
        });
        if let Some(message) = failure {
            crate::features::notice::show(app, message);
        }
    });
}

/// Reads models for a route account that doesn't already have a catalog.
fn load_route_catalog(
    app: Signal<AppState>,
    mut state: Signal<State>,
    key: (String, String),
    retry: bool,
) {
    let s = state.peek();
    if !s.editor().is_some_and(|editor| editor.source.current())
        || app.peek().account_catalogs.contains_key(&key)
        || match s.route_catalogs.get(&key) {
            None => false,
            Some(RouteCatalog::Failed) => !retry,
            Some(_) => true,
        }
    {
        return;
    }
    drop(s);
    let source = run_view::capture(app);
    state.with_mut(|s| {
        s.route_catalogs.insert(key.clone(), RouteCatalog::Loading);
    });
    source.clone().spawn(async move {
        let (provider, account) = key.clone();
        let result = match source.endpoint() {
            Ok(c) => c.list_provider_models(provider, account).await,
            Err(error) => Err(error),
        };
        if !reply_current(state, &source) {
            return;
        }
        state.with_mut(|s| {
            let catalog = match result {
                Ok(catalog) => RouteCatalog::Loaded(catalog),
                Err(_) => RouteCatalog::Failed,
            };
            s.route_catalogs.insert(key, catalog);
        });
    });
}

fn route_catalog<'a>(
    app: &'a AppState,
    state: &'a State,
    key: &(String, String),
) -> Option<&'a AccountCatalog> {
    app.account_catalogs
        .get(key)
        .or_else(|| match state.route_catalogs.get(key) {
            Some(RouteCatalog::Loaded(catalog)) => Some(catalog),
            _ => None,
        })
}

/// After the machine or account changed: keep drafts read-only, read again.
fn rescope(app: Signal<AppState>, mut state: Signal<State>) {
    state.with_mut(|s| {
        s.scope_number = s
            .scope_number
            .checked_add(1)
            .expect("scope epoch exhausted");
        s.source = None;
        s.page = None;
        s.selected = None;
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
        s.route_catalogs.clear();
        s.request = Edit::default();
        s.prune_closed_editors();
    });
    refresh(app, state, false);
}

#[component]
pub(crate) fn DesktopPools(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
) -> Element {
    let mut state = use_signal(State::default);
    let mut confirm = use_signal(|| None::<(PoolRevision, String)>);
    let mut closing = use_signal(|| false);
    let mut query = use_signal(String::new);
    let detail = use_detail();
    // Every connected account's models, for the pool suggestions.
    crate::features::provider_catalog::selection::use_ready_catalogs(app, active);
    // The model rules on the same page open their own items.
    let item = detail
        .item()
        .filter(|item| !item.starts_with(crate::features::model_rules::ROUTE));
    use_effect(move || {
        if active
            && state.peek().page.is_none()
            && !state.peek().loading
            && state.peek().error.is_none()
        {
            refresh(app, state, false);
        }
    });
    let stale = use_memo(move || {
        let _app = app.read();
        state.read().source.as_ref().is_some_and(|s| !s.current())
    });
    let loaded = use_memo(move || !stale() && state.read().page.is_some());
    use_effect(use_reactive!(|item, active| {
        let _ = (stale(), loaded());
        if active {
            follow_route(app, state, item.as_deref());
        }
    }));
    // Save or Delete went through: back to the list.
    use_effect(move || {
        if !closing() {
            return;
        }
        let done = {
            let s = state.read();
            if s.pending {
                return;
            }
            s.error.is_none()
                && s.conflict.is_none()
                && !s.unconfirmed
                && s.editor().is_some_and(|e| e.base.is_some() && !e.dirty())
        };
        closing.set(false);
        if done {
            detail.close();
        }
    });
    let stale = stale();
    let busy = !active || stale || state.read().pending;
    let body = if let Some(item) = item {
        let s = state.read();
        let key = s.selected.clone().filter(|_| route_selected(&s, &item));
        let scope_number = s.scope_number;
        drop(s);
        match key {
            Some(key) => rsx! {
                PoolDetail { key: "{key}", app, state, editor_key: key.clone(), active: active && !stale,
                    on_save: move |_| {
                        save_editor(app, state);
                        if state.peek().pending { closing.set(true); }
                    },
                    on_cancel: move |_| {
                        state.with_mut(|s| {
                            let Some(key) = s.selected.clone() else { return };
                            let Some(e) = s.editors.get_mut(&key) else { return };
                            match e.base.clone() {
                                Some(base) => {
                                    e.draft = base.configuration;
                                    e.activity.composition(false);
                                    e.rekey();
                                }
                                None => {
                                    s.editors.remove(&key);
                                    s.selected = None;
                                }
                            }
                            s.error = None;
                        });
                        detail.close();
                    },
                    on_close: move |_| detail.close(),
                    on_delete: move |request: (PoolRevision, String)| confirm.set(Some(request)),
                }
            },
            None if item.starts_with("draft-") => rsx! {
                DetailPage { title: "New pool",
                    p { class: "sk-note", role: "status", "This draft is gone." }
                }
            },
            None if active && !stale => rsx! {
                SavedPoolLoad { key: "{scope_number}:{item}", app, state, pool_id: item }
            },
            None => rsx! { DetailPage { title: item, children: rsx! {} } },
        }
    } else {
        let needle = query().to_lowercase();
        let pools: Vec<_> = state
            .read()
            .page
            .as_ref()
            .map(|p| p.pools.iter().filter(|p| !p.retired).cloned().collect())
            .unwrap_or_default();
        let searchable = pools.len() > 4;
        let rows: Vec<_> = pools
            .into_iter()
            .filter(|p| {
                p.configuration.label.to_lowercase().contains(&needle)
                    || p.configuration.slug.contains(&needle)
            })
            .collect();
        let kept: Vec<_> = state
            .read()
            .editors
            .iter()
            .filter(|(_, e)| e.base.is_none() || !e.source.current())
            .map(|(key, e)| {
                let title = if e.draft.label.trim().is_empty() {
                    "New pool".to_owned()
                } else {
                    e.draft.label.clone()
                };
                let meta = if e.source.current() {
                    "Not saved yet"
                } else {
                    "Read-only draft"
                };
                (key.clone(), title, meta)
            })
            .collect();
        let empty = loaded() && rows.is_empty() && kept.is_empty();
        let more = state
            .read()
            .page
            .as_ref()
            .is_some_and(|p| p.next_after.is_some());
        let source = state.read().source.clone();
        let suggested = if loaded() {
            suggestions(&app.read(), &state.read())
        } else {
            Vec::new()
        };
        rsx! {
          SkPage { label: "Pools and models",
            crate::features::settings::defaults::DesktopDefaults { app, active }
            SkSection { title: "Pools",
                actions: rsx! {
                    if !loaded() && state.read().error.is_some() {
                        Button { r#type: "button", class: "sk-btn", disabled: busy || state.read().loading,
                            onclick: move |_| refresh(app, state, false), "Retry" }
                    }
                },
                if searchable {
                    Input { class: "sk-input pool-search", r#type: "search", aria_label: "Search pools", placeholder: "Search pools", value: query(), oninput: move |e: FormEvent| query.set(e.value()) }
                }
                SkCard {
                    for pool in rows {
                        SkRow { key: "{pool.id}", title: pool.configuration.label.clone(), icon: "layers", meta: accounts_meta(pool.configuration.members.len()),
                            onclick: { let id = pool.id.clone(); move |_| detail.open(id.clone()) },
                            end: rsx! {
                                SkSwitch { label: "{pool.configuration.label} on", value: !pool.configuration.paused, disabled: busy || source.is_none(),
                                    on_change: { let pool = pool.clone(); let source = source.clone(); move |on: bool| if let Some(source) = source.clone() { set_paused(app, state, source, pool.clone(), !on) } } }
                            },
                        }
                    }
                    for (key, title, meta) in kept {
                        SkRow { key: "{key}", title, meta, icon: "edit", onclick: { let key = key.clone(); move |_| detail.open(draft_route(&key)) } }
                    }
                    if empty { p { class: "sk-empty-line", if needle.is_empty() { "No pools yet" } else { "No pools match" } } }
                    else if !loaded() && state.read().loading { crate::components::shared::loading::Loading { label: "Loading" } }
                    SkAddRow { label: "Add pool", disabled: busy,
                        on_click: move |_| {
                            new_pool(app, state, false);
                            if let Some(key) = state.peek().selected.clone() { detail.open(draft_route(&key)); }
                        } }
                }
                if !suggested.is_empty() {
                    div { class: "sk-card pool-suggestions",
                        for suggestion in suggested {
                            SkRow { key: "{suggestion.family}", title: format!("{} is on {} accounts", suggestion.label, suggestion.routes.len()),
                                end: rsx! {
                                    Button { r#type: "button", class: "sk-btn", disabled: busy,
                                        onclick: { let suggestion = suggestion.clone(); move |_| create_suggestion(app, state, suggestion.clone()) }, "Create" }
                                } }
                        }
                    }
                }
                if more {
                    Button { r#type: "button", class: "sk-btn ghost pool-more", disabled: busy || state.read().loading, onclick: move |_| refresh(app, state, true), "Show more" }
                }
            }
          }
        }
    };
    rsx! {
        style { dangerous_inner_html: include_str!("../../../assets/settings-ai-models.css") }
        if stale {
            p { class: "sk-alert", role: "alert", "The machine or account changed. Drafts here are read-only." }
            Button { r#type: "button", class: "sk-btn", disabled: !active, onclick: move |_| rescope(app, state), "Use current computer" }
        }
        if let Some(error) = state.read().error.clone().filter(|_| detail.item().is_none()) {
            p { class: "sk-alert", role: "alert", "{error}" }
        }
        {body}
        crate::primitives::motion::Presented { open: active && state.read().conflict.is_some() && state.read().conflict_key.is_some(),
            if active { if let (Some(remote), Some(editor_key)) = (state.read().conflict.clone(), state.read().conflict_key.clone()) {
                conflict::PoolConflictDialog { state, remote, editor_key }
            } }
        }
        crate::primitives::motion::Presented { open: active && confirm().is_some(),
            if active { if let Some((request, name)) = confirm() {
                crate::features::dialogs::ConfirmSettingsActionDialog { title: format!("Delete {name}?"), description: "Chats using it pick another model.", action: "Delete",
                    on_cancel: move |_| confirm.set(None),
                    on_confirm: move |_| {
                        confirm.set(None);
                        retire(app, state, request.clone());
                        if state.peek().pending { closing.set(true); }
                    }
                }
            } }
        }
    }
}

/// One pool as its own page, as the mock: the name in the hero, its accounts
/// (drag a row's grip, or focus it and use the arrow keys, to change the
/// order; each has its model and a switch) and how it picks between them. A
/// saved pool saves as you go; a new one waits for Add pool.
#[component]
fn PoolDetail(
    app: Signal<AppState>,
    mut state: Signal<State>,
    editor_key: String,
    active: bool,
    on_save: EventHandler<()>,
    on_cancel: EventHandler<()>,
    on_close: EventHandler<()>,
    on_delete: EventHandler<(PoolRevision, String)>,
) -> Element {
    let cleanup_key = editor_key.clone();
    use_drop(move || settle_composition(state, &cleanup_key));
    let mounted_key = use_signal(|| editor_key.clone());
    use_effect(use_reactive!(|active| {
        if !active {
            settle_composition(state, &mounted_key.peek());
            return;
        }
        let wanted: Vec<_> = state
            .read()
            .editors
            .get(&*mounted_key.peek())
            .filter(|editor| editor.source.current())
            .map(|e| {
                e.draft
                    .aliases
                    .iter()
                    .flat_map(|a| &a.targets)
                    .map(|t| (t.provider_id.clone(), t.account_id.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for key in wanted {
            load_route_catalog(app, state, key, false);
        }
    }));
    let revisions = use_memo(move || {
        let app = app.read();
        let state = state.read();
        state
            .editors
            .get(&*mounted_key.peek())
            .into_iter()
            .flat_map(|editor| &editor.draft.aliases)
            .flat_map(|alias| &alias.targets)
            .filter_map(|target| {
                let key = (target.provider_id.clone(), target.account_id.clone());
                let revision = route_catalog(&app, &state, &key)?.revision;
                Some((key, revision))
            })
            .collect::<BTreeMap<_, _>>()
    });
    let model_options = use_memo(move || {
        let app = app.peek();
        let state = state.peek();
        revisions
            .read()
            .keys()
            .filter_map(|key| {
                let catalog = route_catalog(&app, &state, key)?;
                let provider = provider_label(&key.0);
                let options = catalog.models.iter().map(|model| RuntimePickerOption {
                    value: model.id.clone(),
                    provider_id: Some(key.0.clone()),
                    label: model.label.clone(),
                    detail: provider.clone(),
                    notice: None,
                    group: None,
                });
                Some((key.clone(), Rc::new(options.collect::<Vec<_>>())))
            })
            .collect::<BTreeMap<_, _>>()
    });
    let mut picking = use_signal(|| None::<u64>);
    let mut drag_from = use_signal(|| None::<(usize, usize)>);
    let mut drag_over = use_signal(|| None::<(usize, usize)>);
    let auto = use_autosave(
        move |_| {
            let key = mounted_key
                .try_peek()
                .map(|k| k.clone())
                .unwrap_or_default();
            let invalid = state.try_peek().is_ok_and(|s| {
                s.editors
                    .get(&key)
                    .is_some_and(|e| e.invalid_numbers.contains("concurrency"))
            });
            FieldProblems::default().check(
                "concurrency",
                invalid,
                "Requests at once takes 1 to 256.",
            )
        },
        move |_| {
            let key = mounted_key
                .try_peek()
                .map(|k| k.clone())
                .unwrap_or_default();
            let saved = state
                .try_peek()
                .is_ok_and(|s| s.editors.get(&key).is_some_and(|e| e.base.is_some()));
            if saved {
                autosave::later(autosave_pool(app, state))
            } else {
                autosave::done(false)
            }
        },
    );
    let s = state.read();
    let Some(editor) = s.editors.get(&editor_key).cloned() else {
        return rsx! {};
    };
    let pending = s.pending;
    let editable =
        active && editor.source.current() && !editor.base.as_ref().is_some_and(|p| p.retired);
    let saved_pool = editor.base.is_some();
    let can_add = editable
        && !pending
        && !s.unconfirmed
        && editor.dirty()
        && !editor.draft.slug.is_empty()
        && !editor.activity.composing
        && editor.invalid_numbers.is_empty();
    let draft = editor.draft.clone();
    let title = if draft.label.trim().is_empty() {
        if saved_pool {
            draft.slug.clone()
        } else {
            "New pool".to_owned()
        }
    } else {
        draft.label.clone()
    };
    let picked_as = draft
        .aliases
        .first()
        .map(|a| a.slug.clone())
        .filter(|slug| !slug.is_empty())
        .unwrap_or_else(|| draft.slug.clone());
    let subtitle = if !editor.source.current() {
        "Read-only".to_owned()
    } else if picked_as.is_empty() {
        String::new()
    } else {
        format!("Chats pick it as {picked_as}")
    };
    let app_state = app.read();
    let accounts = account_choices(&app_state, &s);
    // Accounts and models stay within the pool's model family, once a route names one.
    let pool_family = family::pool_family(&draft, None, |key| route_catalog(&app_state, &s, key));
    let account_label = |provider_id: &str, account_id: &str| {
        accounts
            .iter()
            .find(|a| a.provider_id == provider_id && a.id == account_id)
            .map_or_else(|| account_id.to_owned(), |a| a.label.clone())
    };
    let used = |provider_id: &str, account_id: &str| {
        draft.aliases.first().is_some_and(|alias| {
            alias
                .targets
                .iter()
                .any(|t| t.provider_id == provider_id && t.account_id == account_id)
        })
    };
    let addable: Vec<MenuItem> = accounts
        .iter()
        .filter(|a| !used(&a.provider_id, &a.id))
        .filter(|a| {
            let key = (a.provider_id.clone(), a.id.clone());
            pool_family.as_deref().is_none_or(|wanted| {
                route_catalog(&app_state, &s, &key)
                    .is_none_or(|catalog| family::model_in(catalog, wanted, None).is_some())
            })
        })
        .map(|a| {
            MenuItem::new(account_value(&a.provider_id, &a.id), a.label.clone())
                .icon("user")
                .hint(provider_label(&a.provider_id))
        })
        .collect();
    let mut routes = vec![];
    let model_options = model_options.read();
    let no_models = Rc::new(Vec::new());
    for (alias_index, alias) in draft.aliases.iter().enumerate() {
        let several = alias.targets.len() > 1;
        for (target_index, target) in alias.targets.iter().enumerate() {
            let key = (target.provider_id.clone(), target.account_id.clone());
            let models = model_options.get(&key).unwrap_or(&no_models).clone();
            let models =
                match family::pool_family(&draft, Some((alias_index, target_index)), |key| {
                    route_catalog(&app_state, &s, key)
                }) {
                    Some(wanted) => {
                        let catalog = route_catalog(&app_state, &s, &key);
                        Rc::new(
                            models
                                .iter()
                                .filter(|option| {
                                    option.value == target.model_id
                                        || family::family_of(catalog, &option.value)
                                            == Some(wanted.as_str())
                                })
                                .cloned()
                                .collect(),
                        )
                    }
                    None => models,
                };
            let retry = !model_options.contains_key(&key)
                && matches!(s.route_catalogs.get(&key), Some(RouteCatalog::Failed));
            let row_key = editor
                .target_keys
                .get(alias_index)
                .and_then(|k| k.get(target_index))
                .copied()
                .unwrap_or_default();
            let account = account_label(&key.0, &key.1);
            let provider = provider_label(&key.0);
            let model_label = models
                .iter()
                .find(|m| m.value == target.model_id)
                .map(|m| m.label.clone())
                .or_else(|| (!target.model_id.is_empty()).then(|| target.model_id.clone()))
                .unwrap_or_else(|| "Choose a model".to_owned());
            routes.push(Route {
                alias: alias_index,
                index: target_index,
                last: alias.targets.len() - 1,
                movable: several,
                row_key,
                name: format!("{account}, {provider}"),
                account,
                provider,
                model: target.model_id.clone(),
                model_label,
                models,
                enabled: target.enabled,
                key,
                retry,
            });
        }
    }
    let count = routes.len();
    let invalid = editor.invalid_numbers.iter().any(|f| f == "concurrency");
    let unconfirmed = s.unconfirmed;
    let conflict = s.conflict.is_some();
    let menu = editor
        .base
        .clone()
        .filter(|p| !p.retired && editable)
        .map(|base| {
            let name = title.clone();
            vec![DetailAction::new(
                "Delete pool",
                EventHandler::new(move |_| {
                    auto.flush();
                    on_delete.call((
                        PoolRevision {
                            pool_id: base.id.clone(),
                            expected_revision: base.revision,
                        },
                        name.clone(),
                    ));
                }),
            )
            .icon("trash")
            .red()]
        })
        .unwrap_or_default();
    let strategies: Vec<DropdownOption> = ROUTING_STRATEGIES
        .iter()
        .map(|&r| DropdownOption {
            value: strategy_id(r).into(),
            label: routing_strategy_label(r).into(),
        })
        .collect();
    let alternates: Vec<DropdownOption> = (0..=2u8)
        .map(|n| DropdownOption {
            value: n.to_string(),
            label: alternates_label(n).into(),
        })
        .collect();
    let resets: Vec<DropdownOption> = RESET_POLICIES
        .into_iter()
        .map(|(r, id)| DropdownOption {
            value: id.into(),
            label: reset_policy_label(r).into(),
        })
        .collect();
    let slug_field = !saved_pool
        && !draft.label.trim().is_empty()
        && state::slug_from_name(&draft.label).is_empty();
    drop(s);
    // A switch or picker saves a saved pool at once.
    let changed = move || {
        if saved_pool {
            auto.change();
        }
    };
    rsx! {
        DetailPage { title, name: draft.label.clone(), name_placeholder: "Opus 5.5",
            on_name: EventHandler::new(move |value: String| {
                state.with_mut(|s| s.set_name_with_alias(value));
                if saved_pool { auto.typed(); }
            }),
            on_flush: EventHandler::new(move |_| auto.flush()),
            subtitle,
            lead: rsx! { span { class: "sk-hero-icon", SkIcon { name: "layers", size: 20 } } },
            chips: draft.paused.then(|| rsx! { span { class: "sk-chip", "Paused" } }),
            menu, saved: auto.saved(),
            on_close: move |_| { auto.flush(); on_close.call(()); },
            footer: (!saved_pool).then(|| rsx! {
                span { class: "grow" }
                Button { r#type: "button", class: "sk-btn", disabled: pending, onclick: move |_| on_cancel.call(()), "Cancel" }
                Button { r#type: "button", class: "sk-btn primary", disabled: !can_add, onclick: move |_| on_save.call(()),
                    if pending { "Adding…" } else { "Add pool" }
                }
            }),
            fieldset { class: "sk-form sk-fieldset pool-form", disabled: !editable,
                oncompositionstart: move |_| state.with_mut(|s| { if let Some(e) = s.editors.get_mut(&*mounted_key.peek()) { e.activity.composition(true); } }),
                oncompositionend: move |_| settle_composition(state, &mounted_key.peek()),
                if slug_field {
                    label { class: "sk-field",
                        span { "Pool slug" }
                        Input { class: "sk-input", value: draft.slug.clone(), placeholder: "Lowercase letters, numbers, or dashes",
                            oninput: move |e: FormEvent| state.with_mut(|s| s.set_new_slug(e.value(), true)) }
                    }
                }
                section { aria_label: "Accounts",
                    div { class: "sk-section-head", h2 { "Accounts" } }
                    div { class: "sk-card",
                        for route in routes {
                            div { key: "{route.row_key}",
                                class: if drag_over() == Some((route.alias, route.index)) && drag_from() != Some((route.alias, route.index)) { "pool-account over" } else { "pool-account" },
                                role: "group", aria_label: route.name.clone(),
                                ondragover: move |event: DragEvent| {
                                    if drag_from().is_some_and(|(alias, _)| alias == route.alias) {
                                        event.prevent_default();
                                        drag_over.set(Some((route.alias, route.index)));
                                    }
                                },
                                ondrop: move |event: DragEvent| {
                                    event.prevent_default();
                                    if let Some((alias, from)) = drag_from() {
                                        if alias == route.alias && from != route.index {
                                            state.with_mut(|s| s.move_route(alias, from, route.index));
                                            changed();
                                        }
                                    }
                                    drag_from.set(None);
                                    drag_over.set(None);
                                },
                                Button { r#type: "button", class: if route.movable { "pool-grip" } else { "pool-grip hidden" },
                                    draggable: "true", "data-route-handle": "{route.index}",
                                    aria_label: "Reorder {route.name}", title: "Drag, or use the arrow keys", disabled: !editable,
                                    ondragstart: move |_| drag_from.set(Some((route.alias, route.index))),
                                    ondragend: move |_| { drag_from.set(None); drag_over.set(None); },
                                    onkeydown: {
                                        let name = route.name.clone();
                                        move |event: KeyboardEvent| {
                                            let to = match event.key() {
                                                Key::ArrowUp if route.index > 0 => route.index - 1,
                                                Key::ArrowDown if route.index < route.last => route.index + 1,
                                                Key::ArrowUp | Key::ArrowDown => { event.prevent_default(); return; }
                                                _ => return,
                                            };
                                            event.prevent_default();
                                            state.with_mut(|s| s.move_route(route.alias, route.index, to));
                                            changed();
                                            crate::primitives::focus::request(&format!("Reorder {name}"));
                                        }
                                    },
                                    SkIcon { name: "grip", size: 14 }
                                }
                                SkRow { title: route.account.clone(), meta: route.provider.clone(),
                                    leading: rsx! { span { class: "sk-row-icon", ProviderMark { provider_id: route.key.0.clone() } } },
                                    end: rsx! {
                                        if route.retry {
                                            Button { r#type: "button", class: "sk-btn ghost", disabled: !editable,
                                                onclick: { let account = route.key.clone(); move |_| load_route_catalog(app, state, account.clone(), true) }, "Retry models" }
                                        } else {
                                            RuntimePicker { kind: RuntimePickerKind::Model, field: true, label: route.model_label.clone(),
                                                aria_label: format!("{} model", route.name), open: picking() == Some(route.row_key),
                                                disabled: !editable, options: (*route.models).clone(), selected_value: route.model.clone(),
                                                on_toggle: move |_| picking.set(if picking() == Some(route.row_key) { None } else { Some(route.row_key) }),
                                                on_close: move |_| picking.set(None),
                                                on_select: {
                                                    let account = route.key.clone();
                                                    move |id: String| {
                                                        picking.set(None);
                                                        let found = route_catalog(&app.peek(), &state.peek(), &account).and_then(|c| c.models.iter().find(|m| m.id == id)).map(|m| (m.id.clone(), m.protocol));
                                                        if let Some((id, protocol)) = found {
                                                            state.with_mut(|s| s.edit(|d| { if let Some(t) = d.aliases.get_mut(route.alias).and_then(|a| a.targets.get_mut(route.index)) { t.model_id = id; t.protocol = protocol; } }));
                                                            changed();
                                                        }
                                                    }
                                                } }
                                        }
                                        SkSwitch { label: "{route.name} on", value: route.enabled, disabled: !editable,
                                            on_change: move |on: bool| {
                                                state.with_mut(|s| s.edit(|d| { if let Some(t) = d.aliases.get_mut(route.alias).and_then(|a| a.targets.get_mut(route.index)) { t.enabled = on; } }));
                                                changed();
                                            } }
                                        Button { r#type: "button", class: "sk-btn ghost pool-remove", aria_label: "Remove {route.name}", title: "Remove from pool", disabled: !editable,
                                            onclick: move |_| {
                                                state.with_mut(|s| s.remove_route(route.alias, route.index));
                                                changed();
                                            },
                                            SkIcon { name: "x", size: 14 }
                                        }
                                    } }
                            }
                        }
                        if count == 0 { p { class: "sk-empty-line", "No accounts yet" } }
                        MenuButton { row: true, label: "Add account", items: addable, disabled: !editable,
                            empty: if count > 0 { "No other account to add" } else { "No connected accounts" },
                            on_pick: move |value: String| {
                                let Some((provider, account)) = parse_account_value(&value) else { return };
                                let key = (provider.clone(), account.clone());
                                state.with_mut(|s| s.add_route(provider, account));
                                // A loaded catalog gives the new account its first model at once, in the pool's family.
                                let first = {
                                    let app_state = app.peek();
                                    let s = state.peek();
                                    let wanted = s.editor().and_then(|e| family::pool_family(&e.draft, None, |key| route_catalog(&app_state, &s, key)));
                                    route_catalog(&app_state, &s, &key).and_then(|c| match wanted.as_deref() {
                                        Some(wanted) => family::model_in(c, wanted, None),
                                        None => c.models.first(),
                                    }).map(|m| (m.id.clone(), m.protocol))
                                };
                                if let Some((id, protocol)) = first {
                                    state.with_mut(|s| s.edit(|d| { if let Some(t) = d.aliases.first_mut().and_then(|a| a.targets.last_mut()) { t.model_id = id; t.protocol = protocol; } }));
                                    changed();
                                } else {
                                    load_route_catalog(app, state, key, false);
                                }
                            } }
                    }
                }
                section { aria_label: "Routing",
                    div { class: "sk-section-head", h2 { "Routing" } }
                    SkCard {
                        SkRow { title: "Pick accounts by", icon: "layers",
                            end: rsx! { div { class: "sk-control",
                                Dropdown { value: strategy_id(draft.strategy), options: strategies, aria_label: "Pick accounts by",
                                    on_change: move |v: String| { state.with_mut(|s| s.edit(|d| d.strategy = parse_strategy(&v))); changed(); } }
                            } }
                        }
                        SkRow { title: "Try other accounts", icon: "repeat",
                            end: rsx! { div { class: "sk-control",
                                Dropdown { value: draft.max_alternates.min(2).to_string(), options: alternates, aria_label: "Try other accounts",
                                    on_change: move |v: String| if let Ok(n) = v.parse::<u8>() { state.with_mut(|s| s.edit(|d| d.max_alternates = n)); changed(); } }
                            } }
                        }
                        SkRow { title: "Requests at once", icon: "activity",
                            end: rsx! { div { class: "sk-control",
                                RoutingNumber { state, field: "concurrency", label: "Requests at once", value: u64::from(draft.limits.concurrent_operations), min: 1, max: 256,
                                    on_value: move |n: u64| {
                                        state.with_mut(|s| s.edit(|d| d.limits.concurrent_operations = n as u16));
                                        if saved_pool { auto.typed(); }
                                    } }
                            } }
                        }
                        SkRow { title: "Use a saved reset", icon: "refresh",
                            end: rsx! { div { class: "sk-control",
                                Dropdown { value: reset_policy_id(draft.reset_policy), options: resets, aria_label: "Use a saved reset",
                                    on_change: move |v: String| { state.with_mut(|s| s.edit(|d| d.reset_policy = parse_reset_policy(&v))); changed(); } }
                            } }
                        }
                    }
                    if invalid { p { class: "sk-alert pool-alert", role: "alert", "Requests at once takes 1 to 256." } }
                }
            }
            if !editor.source.current() { p { class: "sk-note", role: "status", "Draft from another machine. It's read-only here." } }
            if conflict { p { class: "sk-note", role: "status", "This pool changed elsewhere. Review the comparison." } }
            if unconfirmed {
                Button { r#type: "button", class: "sk-btn", disabled: !active, onclick: move |_| refresh(app, state, false), "Check saved pools" }
            }
        }
    }
}

/// Pools to suggest: one model on several connected accounts that no pool
/// covers yet.
fn suggestions(app: &AppState, state: &State) -> Vec<family::Suggestion> {
    use crate::features::provider_catalog::state::ProviderAccountStatus;
    let ready = app
        .auth
        .accounts
        .iter()
        .filter(|account| account.status == ProviderAccountStatus::Ready)
        .filter_map(|account| {
            app.account_catalogs
                .get(&(account.provider_id.clone(), account.id.clone()))
        });
    let covered: BTreeSet<String> = state
        .page
        .iter()
        .flat_map(|page| page.pools.iter().filter(|pool| !pool.retired))
        .flat_map(|pool| pool.configuration.aliases.iter())
        .flat_map(|alias| alias.targets.iter())
        .filter_map(|target| {
            let key = (target.provider_id.clone(), target.account_id.clone());
            family::family_of(route_catalog(app, state, &key), &target.model_id).map(str::to_owned)
        })
        .collect();
    family::suggestions(ready, &covered)
}

/// Create on a suggestion: a pool named after the model, one route per
/// account, saved at once.
fn create_suggestion(
    app: Signal<AppState>,
    mut state: Signal<State>,
    suggestion: family::Suggestion,
) {
    new_pool(app, state, false);
    state.with_mut(|s| {
        s.set_name_with_alias(suggestion.label);
        for (provider, account, model, protocol) in suggestion.routes {
            s.add_route(provider, account);
            s.edit(|d| {
                if let Some(t) = d.aliases.first_mut().and_then(|a| a.targets.last_mut()) {
                    t.model_id = model;
                    t.protocol = protocol;
                }
            });
        }
    });
    save_editor(app, state);
}

/// One account row of a pool page.
#[derive(Clone)]
struct Route {
    alias: usize,
    index: usize,
    last: usize,
    movable: bool,
    row_key: u64,
    name: String,
    account: String,
    provider: String,
    model: String,
    model_label: String,
    models: Rc<Vec<RuntimePickerOption>>,
    enabled: bool,
    key: (String, String),
    retry: bool,
}

/// A saved pool's instant save: waits out a save in flight, sends the page,
/// then waits for its answer. A route with no model yet waits for one.
async fn autosave_pool(app: Signal<AppState>, state: Signal<State>) -> bool {
    async fn settled(state: Signal<State>) -> bool {
        loop {
            match state.try_peek() {
                Ok(s) if s.pending => {}
                Ok(_) => return true,
                Err(_) => return false,
            }
            futures_timer::Delay::new(std::time::Duration::from_millis(80)).await;
        }
    }
    if !settled(state).await {
        return false;
    }
    let complete = state.try_peek().is_ok_and(|s| {
        s.editor().is_some_and(|e| {
            e.draft
                .aliases
                .iter()
                .flat_map(|a| &a.targets)
                .all(|t| !t.model_id.is_empty())
        })
    });
    if !complete || !autosave_editor(app, state) {
        return false;
    }
    settled(state).await
        && state
            .try_peek()
            .is_ok_and(|s| s.error.is_none() && s.conflict.is_none() && !s.unconfirmed)
}

/// A provider's logo, or nothing for one Kanto doesn't know.
#[component]
fn ProviderMark(provider_id: String) -> Element {
    match kanto_contracts::providers::inventory::find_provider(&provider_id) {
        Some(provider) => {
            rsx! { crate::features::provider_settings::ProviderLogo { logo_svg: provider.logo_svg } }
        }
        None => rsx! {},
    }
}

/// A whole-number routing field. What was typed stays as typed; only a valid
/// number reaches the draft, and an invalid one blocks Save.
#[component]
fn RoutingNumber(
    mut state: Signal<State>,
    field: String,
    label: String,
    value: u64,
    min: u64,
    max: u64,
    on_value: EventHandler<u64>,
) -> Element {
    let text = state
        .read()
        .editor()
        .and_then(|e| e.numbers.get(&field))
        .cloned()
        .unwrap_or_else(|| value.to_string());
    let invalid = number(&text, min, max).is_none();
    rsx! {
        Input { class: "sk-input", r#type: "text", inputmode: "numeric", aria_label: label, aria_invalid: invalid, value: text,
            oninput: move |event: FormEvent| {
                let text = event.value();
                let parsed = number(&text, min, max);
                state.with_mut(|s| {
                    let Some(key) = s.selected.clone() else { return };
                    if let Some(editor) = s.editors.get_mut(&key) {
                        editor.numbers.insert(field.clone(), text);
                        editor.activity.edited();
                        if parsed.is_some() { editor.invalid_numbers.remove(&field); } else { editor.invalid_numbers.insert(field.clone()); }
                    }
                });
                if let Some(value) = parsed { on_value.call(value); }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Editors hold a run source, which needs a Dioxus scope to capture.
    fn with_source(test: impl FnOnce(run_view::Source)) {
        let mut dom = VirtualDom::new(|| rsx! {});
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::ROOT, || {
            let app = Signal::new(AppState::default());
            test(run_view::capture(app));
        });
    }

    fn editing(draft: PoolDraft, source: run_view::Source) -> State {
        let mut state = State::default();
        state
            .editors
            .insert("scope-0:unsaved-0".into(), Editor::new(None, draft, source));
        state.selected = Some("scope-0:unsaved-0".into());
        state
    }

    #[test]
    fn route_items_and_account_values_round_trip() {
        assert_eq!(draft_route("scope-3:pool-42"), "draft-scope-3:pool-42");
        assert_eq!(draft_route("scope-0:unsaved-7"), "draft-scope-0:unsaved-7");
        let value = account_value("openai", "work account");
        assert_eq!(
            parse_account_value(&value),
            Some(("openai".into(), "work account".into()))
        );
        assert_eq!(parse_account_value("openai"), None);
        assert_eq!(accounts_meta(1), "1 account");
        assert_eq!(accounts_meta(3), "3 accounts");
    }

    #[test]
    fn accounts_are_routes_of_one_alias_and_members_follow_them() {
        with_source(|source| {
            let mut state = editing(PoolDraft::default(), source);
            state.set_name_with_alias("Opus 5.5".into());
            state.add_route("anthropic".into(), "work".into());
            state.add_route("anthropic".into(), "home".into());
            let draft = &state.editor().unwrap().draft;
            assert_eq!(draft.slug, "opus-5-5");
            assert_eq!(draft.aliases.len(), 1);
            assert_eq!(draft.aliases[0].slug, "opus-5-5");
            assert_eq!(draft.aliases[0].label, "Opus 5.5");
            assert_eq!(draft.aliases[0].targets.len(), 2);
            assert_eq!(draft.members.len(), 2);

            assert!(draft.aliases[0].declared_identity.is_empty());

            // Renaming keeps the alias's label and slug in step, not its model.
            state.edit(|draft| draft.aliases[0].declared_identity = "Opus 5.5".into());
            state.set_name_with_alias("Opus".into());
            let draft = &state.editor().unwrap().draft;
            assert_eq!(
                (
                    draft.aliases[0].label.as_str(),
                    draft.aliases[0].slug.as_str()
                ),
                ("Opus", "opus")
            );
            assert_eq!(draft.aliases[0].declared_identity, "Opus 5.5");

            // Moving a route to an account already used drops the one left unrouted.
            state.set_route_account(0, 1, "anthropic".into(), "work".into());
            let draft = &state.editor().unwrap().draft;
            assert_eq!(draft.members.len(), 1);
            assert_eq!(draft.members[0].account_id, "work");
            assert!(draft.aliases[0].targets[1].model_id.is_empty());

            state.remove_route(0, 0);
            assert_eq!(state.editor().unwrap().draft.members.len(), 1);
            state.remove_route(0, 0);
            let editor = state.editor().unwrap();
            assert!(editor.draft.members.is_empty());
            assert_eq!(editor.target_keys[0].len(), 0);
        });
    }

    #[test]
    fn a_saved_pool_keeps_its_slugs_when_renamed() {
        with_source(|source| {
            let mut draft = PoolDraft::default();
            draft.slug = "team".into();
            draft.label = "Team".into();
            let mut state = editing(draft.clone(), source.clone());
            state.add_route("openai".into(), "a".into());
            let draft = state.editor().unwrap().draft.clone();
            let base = PoolView {
                id: "p1".into(),
                revision: 1,
                retired: false,
                default_provider: None,
                configuration: draft.clone(),
            };
            state
                .editors
                .insert("scope-0:p1".into(), Editor::new(Some(base), draft, source));
            state.selected = Some("scope-0:p1".into());
            state.set_name_with_alias("Team two".into());
            let draft = &state.editor().unwrap().draft;
            assert_eq!(draft.slug, "team");
            assert_eq!(draft.aliases[0].slug, "team");
            assert_eq!(draft.aliases[0].label, "Team two");
        });
    }
}
