//! Versioned network form; saves accepted configuration, never connectivity.
mod desktop;
mod phone;
use crate::{
    features::{draft::Activity, run_view, session},
    models::AppState,
    primitives::controls::{Button, Div, Section},
};
use dioxus::prelude::*;
use kanto_client::{network_settings::NetworkSettingsConnection, secrets::SecretsConnection};
use kanto_contracts::{network_settings::*, secrets::*};

#[derive(Clone, PartialEq)]
pub(crate) struct NetworkScopeOption {
    pub scope: NetworkScope,
    pub label: String,
    pub unavailable_reason: Option<String>,
}
/// Composition supplies actual account/provider/connector/MCP IDs, not a free
/// text target editor. This UI catalog is NOT backend execution authority.
#[derive(Clone)]
pub(crate) struct NetworkTargetInventory {
    pub source: run_view::Source,
    pub options: Vec<NetworkScopeOption>,
}
#[derive(Clone, Copy)]
pub(crate) struct NetworkTargetCatalog(pub Signal<Option<NetworkTargetInventory>>);
#[derive(Clone)]
struct Draft {
    revision: i64,
    configuration: NetworkConfiguration,
    baseline: NetworkConfiguration,
    activity: Activity,
    source: super::settings_services::RequestOwner,
}
impl Draft {
    fn dirty(&self) -> bool {
        self.configuration != self.baseline
    }
}

#[component]
pub(crate) fn NetworkSettingsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default)] compact: bool,
) -> Element {
    session::provide();
    let mut saved = use_signal(|| None::<NetworkSettingsView>);
    let mut draft = use_signal(|| None::<Draft>);
    let mut refs = use_signal(Vec::<SecretView>::new);
    let mut user_agent = use_signal(|| None::<UserAgentView>);
    let mut error = use_signal(|| None::<String>);
    let notices = crate::features::notice::use_notices();
    let mut check = use_signal(|| None::<NetworkCheck>);
    let mut checking = use_signal(|| false);
    let mut pending = use_signal(|| false);
    let mut refresh = use_signal(|| 0u64);
    let mut load_generation = use_signal(crate::features::draft::Edit::default);
    let mut flight = use_signal(crate::features::draft::Edit::default);
    let mut support_open = use_signal(|| false);
    let targets = try_consume_context::<NetworkTargetCatalog>()
        .and_then(|c| {
            c.0.read()
                .as_ref()
                .filter(|v| v.source.current())
                .map(|v| v.options.clone())
        })
        .unwrap_or_default();
    let identity = use_memo(move || {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.chat_sessions.authority.clone(),
        )
    });
    use_effect(use_reactive!(|active, compact| {
        let _ = refresh();
        let _context = identity.read().clone();
        if !active {
            return;
        }
        let source = run_view::capture(app);
        let generation = crate::features::draft::Edit::default();
        load_generation.set(generation.clone());
        let owner = super::settings_services::RequestOwner::machine(source);
        spawn(async move {
            let result = async {
                owner.revalidate().await?;
                if *load_generation.peek() != generation {
                    return Err(kanto_client::connection::ClientError::StaleContext);
                }
                owner.endpoint()?.load_network_settings().await
            }
            .await;
            if owner.revalidate().await.is_err()
                || !owner.current()
                || *load_generation.peek() != generation
            {
                return;
            }
            match result {
                Ok(view) => {
                    if !*pending.peek()
                        && draft
                            .peek()
                            .as_ref()
                            .is_none_or(|d| !d.dirty() && !d.activity.composing)
                    {
                        draft.set(Some(Draft {
                            revision: view.revision,
                            configuration: view.configuration.clone(),
                            baseline: view.configuration.clone(),
                            activity: Activity::default(),
                            source: owner.clone(),
                        }));
                    }
                    saved.set(Some(view));
                    if !*pending.peek() {
                        error.set(None);
                    }
                }
                Err(e) => error.set(Some(e.to_string())),
            }
            let result = async {
                owner.revalidate().await?;
                if *load_generation.peek() != generation {
                    return Err(kanto_client::connection::ClientError::StaleContext);
                }
                owner.endpoint()?.list_secrets(None, None).await
            }
            .await;
            if owner.revalidate().await.is_err()
                || !owner.current()
                || *load_generation.peek() != generation
            {
                return;
            }
            match result {
                Ok(page) => {
                    refs.set(page.items);
                }
                Err(e) => {
                    refs.set(vec![]);
                    error.set(Some(format!("Couldn't load secrets: {e}")));
                }
            }
            if compact {
                return;
            }
            let result = async {
                owner.revalidate().await?;
                if *load_generation.peek() != generation {
                    return Err(kanto_client::connection::ClientError::StaleContext);
                }
                owner.endpoint()?.load_user_agent_settings().await
            }
            .await;
            if owner.revalidate().await.is_err()
                || !owner.current()
                || *load_generation.peek() != generation
            {
                return;
            }
            match result {
                Ok(view) => user_agent.set(Some(view)),
                Err(e) => error.set(Some(format!("Couldn't load the user agent: {e}"))),
            }
        });
    }));
    let current = draft.read().clone();
    let stale = current.as_ref().is_some_and(|d| !d.source.current());
    let busy = pending();
    let blocked = busy || stale;
    let mut submit = move |_: ()| {
        let Some(d) = draft.peek().clone() else {
            return;
        };
        if pending() || !d.dirty() || d.activity.composing || !d.source.current() {
            return;
        }
        let source = d.source.clone();
        let submitted = d.activity.edit.clone();
        pending.set(true);
        check.set(None);
        let operation = crate::features::draft::Edit::default();
        flight.set(operation.clone());
        spawn(async move {
            let request = SaveNetworkSettingsRequest {
                expected_revision: d.revision,
                configuration: d.configuration.clone(),
            };
            let unchanged = || {
                *flight.peek() == operation
                    && draft.peek().as_ref().is_some_and(|current| {
                        current.revision == d.revision && current.activity.accepts(&submitted)
                    })
            };
            if source.revalidate().await.is_err() || !source.current() || !unchanged() {
                // Nothing was sent: release the save for this operation only.
                if *flight.peek() == operation {
                    pending.set(false);
                }
                return;
            }
            let result = match source.endpoint() {
                Ok(endpoint) => endpoint.save_network_settings(request).await,
                Err(e) => Err(e),
            };
            if source.revalidate().await.is_err() || !source.current() || !unchanged() {
                return;
            }
            if super::settings_services::write_settled(&result) {
                pending.set(false);
            }
            match result {
                Ok(view) => {
                    draft.set(Some(Draft {
                        revision: view.revision,
                        configuration: view.configuration.clone(),
                        baseline: view.configuration.clone(),
                        activity: Activity::default(),
                        source,
                    }));
                    saved.set(Some(view));
                    error.set(None);
                }
                Err(e) => notices.show(format!(
                    "{e} Your edits were kept. Compare before saving again."
                )),
            }
        });
    };
    if !compact {
        let changed_elsewhere = current
            .as_ref()
            .zip(saved())
            .is_some_and(|(d, view)| view.revision != d.revision);
        return rsx! {
            style { dangerous_inner_html: crate::features::settings::MACHINE_DATA_STYLE }
            div { inert: if active { None } else { Some("") }, aria_hidden: (!active).to_string(),
                oncompositionstart: move |_| if let Some(d) = draft.write().as_mut() { d.activity.composition(true); },
                oncompositionend: move |_| if let Some(d) = draft.write().as_mut() { d.activity.composition(false); },
                desktop::DesktopNetwork { draft, user_agent, references: refs(), targets: targets.clone(), blocked, changed_elsewhere,
                    error: error().or_else(|| stale.then(|| "The machine or session changed. Discard your edits to continue.".to_owned())),
                    on_save: move |_| submit(()),
                    on_reload: move |_| {
                        if pending() { return; }
                        flight.set(Default::default());
                        draft.set(None); saved.set(None); check.set(None); refresh += 1;
                    } }
            }
        };
    }
    rsx! {
           Section { class: "grid gap-2", inert: if active { None } else { Some("") }, aria_hidden: (!active).to_string(),
               oncompositionstart: move |_| if let Some(d) = draft.write().as_mut() { d.activity.composition(true); },
               oncompositionend: move |_| if let Some(d) = draft.write().as_mut() { d.activity.composition(false); },
               if let Some(message) = error() { p { role: "alert", class: "text-xs text-kanto-danger", "{message}" } }
               if stale { p { role: "alert", "The machine or session changed. Discard your edits to continue." } }
               if let Some(d) = current {
                   if saved().is_some_and(|view| view.revision != d.revision) { p { role: "alert", "Settings changed elsewhere. Compare below or discard your edits." } }
                   phone::PhoneNetworkSettings { draft, revision: d.revision, configuration: d.configuration.clone(), references: refs(), targets: targets.clone(), disabled: blocked,
                       changed_elsewhere: saved().is_some_and(|view| view.revision != d.revision) }
                   Button { class: "settings-release-action", onclick: move |_| support_open.set(true), "More settings" }
                   if d.dirty() || busy || stale {
                   Div { class: "flex flex-wrap gap-2",
                       Button { class: "kanto-button", disabled: busy, onclick: move |_| {
                           if pending() { return; } flight.set(Default::default());
                           draft.set(None); saved.set(None); check.set(None); refresh += 1;
                       }, "Discard changes" }
                       Button { class: "kanto-button", disabled: blocked || !d.dirty() || d.activity.composing, onclick: move |_| submit(()), "Save configuration" }
                   }
                   }
                   if active && support_open() {
                   crate::features::dialogs::SettingsDialog { title: "Connection support", on_close: move |_| support_open.set(false),
                       p { class: "text-xs text-kanto-muted", "Applies to new connections. SOCKS and custom certificates aren't supported. If the proxy fails, the request fails." }
                       Button { class: "kanto-button", disabled: stale, onclick: move |_| refresh += 1, "Reload saved settings" }
                       Button { class: "kanto-button", disabled: blocked || d.dirty() || checking(), onclick: move |_| {
                           let source = d.source.clone();
                           let revision = d.revision;
                           let edit = d.activity.edit.clone();
                           if *checking.peek() || !source.current() { return; }
                           checking.set(true);
                           check.set(None);
                           spawn(async move {
                               let unchanged = || draft.peek().as_ref().is_some_and(|d| {
                                   d.revision == revision && d.activity.accepts(&edit)
                               });
                               let result = async {
                                   source.revalidate().await?;
                                   if !unchanged() { return Err(kanto_client::connection::ClientError::StaleContext); }
                                   source.endpoint()?.check_network_settings(revision).await
                               }.await;
                               let verified = source.revalidate().await.is_ok();
                               checking.set(false);
                               if !verified || !source.current() || !unchanged() { return; }
                               match result { Ok(value) => check.set(Some(value)), Err(e) => notices.show(e.to_string()) }
                           });
                       }, if checking()
    { "Checking…" } else { "Check settings" } }
                       if let Some(result) = check() { p { role: "status", class: "text-xs", "{result.explanation}" } }
                       if let Some(view) = saved() {
                           p { class: "text-xs", "Saved version {view.revision}" }
                           for proxy in view.configuration.proxies { p { class: "text-xs", "{proxy.label}: {proxy.url}" } }
                           for row in view.applicability { p { class: "text-xs text-kanto-muted", "{row.transport} — {row.reason}" } }
                       }
                   }}
               } else if error().is_some() { Button { class: "kanto-button", onclick: move |_| refresh += 1, "Retry" } }
           }
       }
}
fn proxy_edit_current(draft: Signal<Option<Draft>>, revision: i64, id: &str, new: bool) -> bool {
    draft.peek().as_ref().is_some_and(|d| {
        d.source.current()
            && d.revision == revision
            && if new {
                d.configuration.proxies.len() < 32
                    && !d.configuration.proxies.iter().any(|p| p.id == id)
            } else {
                d.configuration.proxies.iter().any(|p| p.id == id)
            }
    })
}

fn binding_uses(binding: &EgressBinding, id: &str) -> bool {
    matches!(binding, EgressBinding::Proxy(p) if p == id)
}
fn mutate(mut draft: Signal<Option<Draft>>, update: impl FnOnce(&mut Draft)) {
    if let Some(draft) = draft.write().as_mut() {
        update(draft);
        draft.activity.edited();
    }
}
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    #[derive(Default)]
    struct Probe {
        app: Option<Signal<AppState>>,
        scope: Option<ScopeId>,
    }
    impl PartialEq for Probe {
        fn eq(&self, other: &Self) -> bool {
            std::ptr::eq(self, other)
        }
    }
    fn root(probe: Rc<RefCell<Probe>>) -> Element {
        let app = use_signal(AppState::default);
        let owner = dioxus::core::current_scope_id();
        use_context_provider(|| session::Connection {
            endpoint: Err(kanto_client::connection::ClientError::Offline),
            owner,
            run_observer: Default::default(),
        });
        use_hook(|| {
            let mut p = probe.borrow_mut();
            p.app = Some(app);
            p.scope = Some(owner);
        });
        rsx! {}
    }
    #[test]
    fn metadata_refresh_and_runtime_aba_do_not_replace_retained_network_draft_or_chat_bytes() {
        let probe = Rc::new(RefCell::new(Probe::default()));
        let mut dom = VirtualDom::new_with_props(root, probe.clone());
        dom.rebuild_in_place();
        let mut app = probe.borrow().app.unwrap();
        let scope = probe.borrow().scope.unwrap();
        dom.in_scope(scope, || {
            app.write().chat.input = "draft🦀\r\nkeep\n".into();
            let mut d = Draft {
                revision: 1,
                configuration: NetworkConfiguration::default(),
                baseline: NetworkConfiguration::default(),
                activity: Activity::default(),
                source: crate::features::settings_services::RequestOwner::machine(
                    run_view::capture(app),
                ),
            };
            let submitted = d.activity.edit.clone();
            d.configuration.default_egress = EgressBinding::Direct;
            d.activity.edited();
            let refreshed = NetworkSettingsView {
                revision: 2,
                configuration: NetworkConfiguration::default(),
                applicability: vec![],
            };
            // The production load guard only installs metadata when !dirty.
            if !d.dirty() {
                d.configuration = refreshed.configuration;
            }
            assert_eq!(d.configuration.default_egress, EgressBinding::Direct);
            assert_eq!(d.revision, 1);
            assert!(!d.activity.accepts(&submitted));
            app.write().runtime.selection_epoch = Default::default();
            app.write().runtime.selection_epoch = Default::default();
            assert!(!d.source.current());
            assert_eq!(app.peek().chat.input, "draft🦀\r\nkeep\n");
        });
    }
    #[test]
    fn removal_detects_reference_without_rebinding_any_selection() {
        assert!(binding_uses(&EgressBinding::Proxy("id".into()), "id"));
        assert!(!binding_uses(&EgressBinding::Inherit, "id"));
        assert!(!binding_uses(&EgressBinding::Direct, "id"));
    }
}
