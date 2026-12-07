//! Disposable interactive fixture: the production editors and root picker, no APIs.
use crate::{
    features::agents::state::agent_from_store,
    features::bots::state::BotDraft,
    features::provider_catalog::state::{ProviderAccount, ProviderAccountStatus},
    models::*,
    primitives::{controls::*, focus},
};
use dioxus::prelude::*;
use kanto_contracts::{
    configuration::{Configuration, StoredAgent},
    providers::{
        catalog::{AccountCatalog, CatalogModelView, ModelProtocol},
        ThinkingVariant,
    },
};

fn state() -> AppState {
    let mut state = AppState::default();
    let agent = StoredAgent {
        tools: None,
        id: "fixture".into(),
        name: "Fixture agent".into(),
        is_main_agent: true,
        is_subagent: true,
        description: "Disposable editor acceptance".into(),
        icon: "agent".into(),
        provider: "opencode-zen".into(),
        model: "model-0".into(),
        default_thinking_variant: "Default".into(),
        prompt: "Preserve this draft".into(),
        tail: None,
        model_selection: None,
    };
    state.agents.items = vec![agent_from_store(agent.clone())];
    state.configuration = Some(Configuration {
        revision: 1,
        agents: vec![agent],
        ..Default::default()
    });
    state.auth.accounts = vec![ProviderAccount {
        id: "fixture-account".into(),
        provider_id: "opencode-zen".into(),
        label: "Fixture account".into(),
        credential_present: true,
        status: ProviderAccountStatus::Ready,
        detail: None,
        method: String::new(),
        region: String::new(),
    }];
    state.account_catalogs.insert(
        ("opencode-zen".into(), "fixture-account".into()),
        AccountCatalog {
            provider_id: "opencode-zen".into(),
            account_id: "fixture-account".into(),
            revision: 1,
            usage: None,
            models: (0..36)
                .map(|i| CatalogModelView {
                    family: None,
                    id: format!("model-{i}"),
                    label: format!("Fixture model {i:02}"),
                    protocol: ModelProtocol::OpenAiResponses,
                    speed_variants: vec![],
                    supports_forced_tool_choice: false,
                    operations: vec![
                        kanto_contracts::providers::operations::ProviderOperation::Conversation,
                    ],
                    capabilities: Default::default(),
                    selection_notice: None,
                    cached_at: 1,
                })
                .collect(),
        },
    );
    state.bots.draft = BotDraft {
        name: "Fixture bot".into(),
        agent_id: "fixture".into(),
        provider: "opencode-zen".into(),
        model: "model-0".into(),
        instructions: "Keep bot instructions".into(),
        ..Default::default()
    };
    state
}

#[component]
pub(super) fn Fixture() -> Element {
    let focus = focus::provide();
    crate::features::back::provide();
    let appearance = crate::features::appearance::provide();
    crate::platform::viewport::provide_viewport(appearance.scale);
    crate::components::shared::dropdown::mobile::provide();
    let mut app = use_signal(state);
    crate::features::identity::provide(app);
    let mut page = use_signal(|| 0u8);
    let mut value = use_signal(|| "model-0".to_owned());
    rsx! {
        document::Meta { name: "viewport", content: "width=device-width,initial-scale=1,viewport-fit=cover,interactive-widget=resizes-content" }
        style { dangerous_inner_html: super::CSS }
        crate::features::appearance::AppearanceStyle {}
        Div { id: "kanto-focus-root", tabindex: "-1", onkeydown: move |event: KeyboardEvent| {
                if event.key() == Key::F2 { page.set(0); } else { focus.dispatch(event); }
            },
            Div { class: "grid gap-3 p-4", style: "padding-top:calc(40px / var(--ui-scale))",
                Button { onclick: move |_| page.set(1), "Open bot" }
                Button { onclick: move |_| page.set(2), "Open agents" }
                // The actual dropdown inside an intentionally clipped settings group.
                Div { class: "mobile-settings-shell overflow-hidden rounded-xl", style: "height:100px",
                    crate::components::shared::dropdown::Dropdown { aria_label: "Model".to_owned(), searchable: true, value: value(),
                        options: (0..36).map(|i| crate::components::shared::dropdown::DropdownOption { value: format!("model-{i}"), label: format!("Fixture model {i:02} · Fixture provider") }).collect(),
                        on_change: move |next| value.set(next) }
                }
                output { id: "choice", "{value}" }
                crate::features::identity::ThisDeviceRow {}
                crate::components::shared::dropdown::Dropdown { aria_label: "Select machine", searchable: true, value: value(),
                    options: (0..2).map(|i| crate::components::shared::dropdown::DropdownOption { value: format!("model-{i}"), label: format!("Machine {i}") }).collect(),
                    on_change: move |next| value.set(next) }
                Input { aria_label: "Preserved draft", value: "Keep my unsent draft" }
                Button { onclick: move |_| { app.write().bots.saving = true; }, "Disable bot edits" }
            }
            if page() == 1 { crate::components::shared::bots::BotPage { app, on_close: move |_| page.set(0) } }
            if page() == 2 { crate::components::mobile::MobileAgentDrawer { app, open: true, on_close: move |_| page.set(0) } }
            crate::components::shared::dropdown::mobile::Host {}
            crate::features::identity::Host { app }
        }
    }
}
