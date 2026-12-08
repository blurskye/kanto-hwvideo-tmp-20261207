//! Model-picker discovery owns its task and publishes only to its captured
//! connection context. Opening the menu refreshes; rendering it never polls.
pub(crate) mod pool_picker;
mod refresh;
pub(crate) mod selection;
pub(crate) mod state;
use crate::features::provider_catalog::state::AuthStore;
#[cfg(all(test, target_os = "linux"))]
use crate::features::provider_catalog::state::{ProviderAccount, ProviderAccountStatus};
use crate::models::AppState;
#[cfg(test)]
use crate::primitives::controls::Div;
use dioxus::prelude::*;
use futures_util::{stream, StreamExt};
use kanto_contracts::providers::catalog::AccountCatalog;
use kanto_contracts::providers::catalog::CatalogModelView;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

pub(crate) fn use_picker_refresh(open: Memo<bool>, app: Signal<AppState>) {
    let live = try_consume_context::<crate::features::attention::Live>();
    let changes = use_memo(move || live.map(|live| ((live.accounts)(), (live.catalog)())));
    let retained = use_hook(|| Rc::new(RefCell::new(refresh::Retained::default())));
    use_picker_refresh_with(
        open,
        changes,
        app,
        move |provider, account, observe, current| {
            let operation = crate::features::connections::capture(app);
            let retained = retained.clone();
            let identity = app.peek().auth.owner_identity();
            async move {
                refresh::refresh(
                    operation, retained, identity, provider, account, observe, current,
                )
                .await
            }
        },
    );
}

type StillCurrent = Rc<dyn Fn() -> bool>;

fn use_picker_refresh_with<F, Fut>(
    open: Memo<bool>,
    changes: Memo<Option<(u64, u64)>>,
    mut app: Signal<AppState>,
    refresh: F,
) -> Signal<bool>
where
    F: Fn(String, String, bool, StillCurrent) -> Fut + Clone + 'static,
    Fut: std::future::Future<Output = Option<AccountCatalog>> + 'static,
{
    let mut busy = use_signal(|| false);
    let was_open = use_hook(|| Rc::new(Cell::new(false)));
    let last_change = use_hook(|| Rc::new(Cell::new(None)));
    let pending_open = use_hook(|| Rc::new(Cell::new(false)));
    let active_pass = use_hook(|| Rc::new(RefCell::new(None::<(bool, StillCurrent)>)));
    use_effect(move || {
        let opened = open();
        if !was_open.replace(opened) && opened {
            let covered = active_pass
                .borrow()
                .as_ref()
                .is_some_and(|(observe, current)| current() && *observe);
            pending_open.set(!covered);
        }
        if !opened {
            pending_open.set(false);
            return;
        }
        let change = changes();
        if busy() || (!pending_open.get() && last_change.get() == change) {
            return;
        }
        let observe = pending_open.replace(false);
        last_change.set(change);
        let auth = app.peek().auth.clone();
        let view = picker_view(&app.peek());
        let accounts = targets(&app.peek(), &auth);
        let current: StillCurrent = {
            let accounts = accounts.clone();
            let valid = Cell::new(true);
            Rc::new(move || {
                let matches = valid.get()
                    && app.try_peek().is_ok_and(|app| {
                        app.auth == auth
                            && picker_view(&app) == view
                            && targets(&app, &auth) == accounts
                    });
                valid.set(matches);
                matches
            })
        };
        // Work started by an opening still covers the same context if the menu
        // briefly closes. A context change retires the pass, not a close.
        *active_pass.borrow_mut() = Some((observe, current.clone()));
        busy.set(true);
        let refresh = refresh.clone();
        let active_pass = active_pass.clone();
        spawn(async move {
            const CONCURRENT_ACCOUNTS: usize = 4;
            let mut results = stream::iter(accounts)
                .map(|(provider, account)| {
                    let refresh = refresh.clone();
                    let current = current.clone();
                    async move {
                        let result = if current() {
                            // Push changes re-read; opening may start one observation per account.
                            refresh(provider.clone(), account.clone(), observe, current).await
                        } else {
                            None
                        };
                        (provider, account, result)
                    }
                })
                .buffer_unordered(CONCURRENT_ACCOUNTS);
            while let Some((provider, account, result)) = results.next().await {
                if !current() {
                    // Let already dispatched work settle before starting a new opening.
                    continue;
                }
                let Some(mut catalog) =
                    result.filter(|c| c.provider_id == provider && c.account_id == account)
                else {
                    continue;
                };
                app.with_mut(|app| {
                    let old = app
                        .account_catalogs
                        .get(&(provider, account))
                        .map(|c| c.models.as_slice())
                        .unwrap_or(&[]);
                    let (models, _) = reconcile(old, catalog.models);
                    catalog.models = models;
                    selection::publish_catalog(app, catalog);
                });
            }
            *active_pass.borrow_mut() = None;
            busy.set(false);
        });
    });
    busy
}

fn picker_view(app: &AppState) -> (usize, u64, Option<String>, crate::features::draft::Edit) {
    (
        app.chat.selected_chat,
        app.chat.attachment_epoch,
        app.projects.selected_id.clone(),
        app.runtime.selection_epoch.clone(),
    )
}

fn targets(app: &AppState, auth: &AuthStore) -> Vec<(String, String)> {
    use kanto_contracts::providers::pools::ModelSelection;
    let mut groups = BTreeMap::<String, Vec<String>>::new();
    for account in &auth.accounts {
        if account.usable() {
            groups
                .entry(account.provider_id.clone())
                .or_default()
                .push(account.id.clone());
        }
    }
    let effective_provider = app.effective_provider();
    groups
        .into_iter()
        .filter_map(|(provider, accounts)| {
            let pinned = match &app.runtime.model_selection {
                Some(ModelSelection::Direct {
                    provider_id,
                    account_id,
                    ..
                }) if provider_id == &provider => Some(account_id),
                _ if provider == effective_provider => auth
                    .active_account_id
                    .as_ref()
                    .filter(|id| accounts.contains(id)),
                _ => None,
            };
            let selected = match pinned {
                Some(id) => accounts.contains(id).then(|| id.clone()),
                None => (accounts.len() == 1).then(|| accounts[0].clone()),
            };
            selected.map(|account| (provider, account))
        })
        .collect()
}

/// Keep surviving rows in place; only a successful snapshot establishes removal.
/// Cached timestamps alone are not a user-visible metadata change.
fn reconcile(
    old: &[CatalogModelView],
    fresh: Vec<CatalogModelView>,
) -> (Vec<CatalogModelView>, String) {
    let mut remaining: BTreeMap<_, _> = fresh
        .iter()
        .cloned()
        .map(|model| (model.id.clone(), model))
        .collect();
    let mut merged = Vec::with_capacity(fresh.len());
    let mut removed = 0;
    let mut changed = 0;
    for previous in old {
        if let Some(next) = remaining.remove(&previous.id) {
            let mut comparable = previous.clone();
            comparable.cached_at = next.cached_at;
            changed += usize::from(comparable != next);
            merged.push(next);
        } else {
            removed += 1;
        }
    }
    let added = remaining.len();
    for model in fresh {
        if remaining.remove(&model.id).is_some() {
            merged.push(model);
        }
    }
    let report = if added + removed + changed == 0 {
        "Up to date".into()
    } else {
        format!("{added} added, {removed} removed, {changed} updated")
    };
    (merged, report)
}

// The controlled native executor uses the Linux-only Tokio dev dependency.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    fn model(id: &str, at: i64) -> CatalogModelView {
        CatalogModelView {
            family: None,
            id: id.into(),
            label: id.into(),
            protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiResponses,
            speed_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![
                kanto_contracts::providers::operations::ProviderOperation::Conversation,
            ],
            capabilities: Default::default(),
            selection_notice: None,
            cached_at: at,
        }
    }
    #[test]
    fn fresh_catalog_adds_new_models_without_reordering_survivors() {
        let old = vec![model("5.4", 1), model("5.5", 1)];
        let fresh = vec![
            model("astra", 2),
            model("5.5", 2),
            model("5.4", 2),
            model("astra-fast", 2),
        ];
        let (rows, report) = reconcile(&old, fresh);
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            ["5.4", "5.5", "astra", "astra-fast"]
        );
        assert_eq!(report, "2 added, 0 removed, 0 updated");
        let (rows, report) = reconcile(&rows, vec![model("5.5", 3)]);
        assert_eq!(rows.len(), 1);
        assert_eq!(report, "0 added, 3 removed, 0 updated");
    }
    #[derive(Default)]
    struct Control {
        app: Option<Signal<AppState>>,
        open: Option<Signal<bool>>,
        busy: Option<Signal<bool>>,
        push: Option<Signal<u64>>,
        pending: std::collections::VecDeque<
            tokio::sync::oneshot::Receiver<Result<Vec<CatalogModelView>, String>>,
        >,
        calls: Vec<(String, String, bool)>,
    }
    fn fixture(control: Rc<std::cell::RefCell<Control>>) -> Element {
        let app = use_signal(|| {
            let mut app = AppState::default();
            for provider in ["openai", "opencode-free"] {
                app.auth.accounts.push(ProviderAccount {
                    id: provider.into(),
                    provider_id: provider.into(),
                    label: provider.into(),
                    credential_present: true,
                    status: ProviderAccountStatus::Ready,
                    detail: None,
                    method: String::new(),
                    region: String::new(),
                });
                app.account_catalogs.insert(
                    (provider.into(), provider.into()),
                    AccountCatalog {
                        provider_id: provider.into(),
                        account_id: provider.into(),
                        revision: 1,
                        models: vec![model("5.5", 1)],
                        usage: None,
                    },
                );
            }
            app.runtime.provider = "openai".into();
            app.runtime.selected_model = "5.5".into();
            app.chat.input = "Keep this draft".into();
            app
        });
        let open = use_signal(|| false);
        let opened = use_memo(move || open());
        let push = use_signal(|| 0);
        let changes = use_memo(move || Some((0, push())));
        let executor = control.clone();
        let busy = use_picker_refresh_with(
            opened,
            changes,
            app,
            move |provider, account, observe, _| {
                let mut executor = executor.borrow_mut();
                executor
                    .calls
                    .push((provider.clone(), account.clone(), observe));
                let pending = executor
                    .pending
                    .pop_front()
                    .expect("unexpected refresh/poll");
                async move {
                    pending.await.unwrap().ok().map(|models| AccountCatalog {
                        revision: models.iter().map(|m| m.cached_at).max().unwrap_or(1),
                        provider_id: provider,
                        account_id: account,
                        models,
                        usage: None,
                    })
                }
            },
        );
        use_hook(|| {
            let mut control = control.borrow_mut();
            control.app = Some(app);
            control.open = Some(open);
            control.busy = Some(busy);
            control.push = Some(push);
        });
        rsx! { Div { "Picker fixture" } }
    }
    #[test]
    fn picker_open_dispatches_all_providers_retains_failures_and_rejects_late_account_replies() {
        let control = Rc::new(std::cell::RefCell::new(Control::default()));
        let (first, wait) = tokio::sync::oneshot::channel();
        control.borrow_mut().pending.push_back(wait);
        let (second, wait) = tokio::sync::oneshot::channel();
        control.borrow_mut().pending.push_back(wait);
        let mut dom = VirtualDom::new_with_props(fixture, control.clone());
        dom.rebuild_in_place();
        dom.render_immediate_to_vec();
        assert!(
            control.borrow().calls.is_empty(),
            "closed picker must not poll"
        );
        let mut open = control.borrow().open.unwrap();
        let mut app = control.borrow().app.unwrap();
        let busy = control.borrow().busy.unwrap();
        let mut push = control.borrow().push.unwrap();
        open.set(true);
        dom.render_immediate_to_vec();
        assert_eq!(
            control.borrow().calls.len(),
            2,
            "a slow provider must not block the other provider"
        );
        open.set(false);
        dom.render_immediate_to_vec();
        open.set(true);
        dom.render_immediate_to_vec();
        assert_eq!(
            control.borrow().calls.len(),
            2,
            "overlapping opens must deduplicate"
        );
        first
            .send(Ok(vec![model("astra", 2), model("5.5", 2)]))
            .unwrap();
        dom.render_immediate_to_vec();
        second.send(Err("fixture offline".into())).unwrap();
        dom.render_immediate_to_vec();
        assert_eq!(
            control.borrow().calls.len(),
            2,
            "no second pass after reopening"
        );
        assert_eq!(app.peek().model_catalogs()["openai"].len(), 2);
        assert_eq!(app.peek().model_catalogs()["opencode-free"].len(), 1);
        assert_eq!(app.peek().effective_model(), "5.5");
        assert_eq!(app.peek().chat.input, "Keep this draft");
        assert!(!*busy.peek());
        let (first_read, wait) = tokio::sync::oneshot::channel();
        control.borrow_mut().pending.push_back(wait);
        let (second_read, wait) = tokio::sync::oneshot::channel();
        control.borrow_mut().pending.push_back(wait);
        push.set(1);
        dom.render_immediate_to_vec();
        assert_eq!(control.borrow().calls.len(), 4);
        assert!(control.borrow().calls[2..4]
            .iter()
            .all(|(_, _, observe)| !observe));
        let (late, wait) = tokio::sync::oneshot::channel();
        let (other, other_wait) = tokio::sync::oneshot::channel();
        control.borrow_mut().pending.extend([wait, other_wait]);
        open.set(false);
        dom.render_immediate_to_vec();
        open.set(true);
        dom.render_immediate_to_vec();
        assert_eq!(control.borrow().calls.len(), 4, "wait for the cache read");
        first_read.send(Ok(vec![model("5.5", 3)])).unwrap();
        dom.render_immediate_to_vec();
        second_read
            .send(Ok(vec![model("recovered", 3), model("5.5", 3)]))
            .unwrap();
        dom.render_immediate_to_vec();
        assert_eq!(control.borrow().calls.len(), 6, "reopening starts a pass");
        assert!(control.borrow().calls[4..6]
            .iter()
            .all(|(_, _, observe)| *observe));
        assert_eq!(app.peek().model_catalogs()["opencode-free"].len(), 2);
        assert_eq!(app.peek().effective_model(), "5.5");
        app.write()
            .auth
            .accounts
            .retain(|row| row.provider_id != "openai");
        open.set(false);
        dom.render_immediate_to_vec();
        open.set(true);
        dom.render_immediate_to_vec();
        assert_eq!(control.borrow().calls.len(), 6, "wait for in-flight work");
        let (reopened, wait) = tokio::sync::oneshot::channel();
        control.borrow_mut().pending.push_back(wait);
        late.send(Ok(vec![model("wrong-account", 4)])).unwrap();
        other.send(Ok(vec![model("wrong-view", 4)])).unwrap();
        dom.render_immediate_to_vec();
        assert_eq!(
            control.borrow().calls.last().unwrap(),
            &("opencode-free".into(), "opencode-free".into(), true)
        );
        reopened.send(Ok(vec![model("new-view", 5)])).unwrap();
        dom.render_immediate_to_vec();
        assert_eq!(
            app.peek().model_catalogs()["opencode-free"][0].id,
            "new-view"
        );
        assert!(
            !app.peek().account_catalogs[&("openai".into(), "openai".into())]
                .models
                .iter()
                .any(|model| model.id == "wrong-account")
        );
        assert!(!*busy.peek());
    }

    #[test]
    fn account_projection_rejects_older_snapshots_and_keeps_unavailable_pins() {
        let mut app = AppState::default();
        app.runtime.provider = "custom".into();
        app.runtime.model_override = Some("unavailable-pin".into());
        app.chat.input = "newer draft".into();
        for account in ["a", "b"] {
            app.auth.accounts.push(ProviderAccount {
                id: account.into(),
                provider_id: "custom".into(),
                label: account.into(),
                credential_present: true,
                status: ProviderAccountStatus::Ready,
                detail: None,
                method: String::new(),
                region: String::new(),
            });
        }
        let snapshot = |account: &str, revision, id: &str| AccountCatalog {
            provider_id: "custom".into(),
            account_id: account.into(),
            revision,
            models: vec![model(id, revision)],
            usage: None,
        };
        crate::features::provider_catalog::selection::publish_catalog(
            &mut app,
            snapshot("a", 2, "a-model"),
        );
        crate::features::provider_catalog::selection::publish_catalog(
            &mut app,
            snapshot("b", 4, "b-model"),
        );
        assert!(
            app.model_catalogs().is_empty(),
            "multiple accounts need an explicit choice"
        );
        app.auth.active_account_id = Some("a".into());
        assert_eq!(app.model_catalogs()["custom"][0].id, "a-model");
        app.auth.active_account_id = Some("b".into());
        crate::features::provider_catalog::selection::publish_catalog(
            &mut app,
            snapshot("a", 1, "stale-a"),
        );
        crate::features::provider_catalog::selection::publish_catalog(
            &mut app,
            snapshot("b", 3, "stale-b"),
        );
        assert_eq!(app.model_catalogs()["custom"][0].id, "b-model");
        app.auth.active_account_id = Some("a".into());
        assert_eq!(app.model_catalogs()["custom"][0].id, "a-model");
        assert_eq!(app.effective_model(), "unavailable-pin");
        assert_eq!(app.chat.input, "newer draft");
    }
    #[test]
    fn timestamp_only_is_not_metadata_change() {
        assert_eq!(
            reconcile(&[model("a", 1)], vec![model("a", 2)]).1,
            "Up to date"
        );
        let mut next = model("a", 2);
        next.label = "Updated".into();
        assert_eq!(
            reconcile(&[model("a", 1)], vec![next]).1,
            "0 added, 0 removed, 1 updated"
        );
    }
}
