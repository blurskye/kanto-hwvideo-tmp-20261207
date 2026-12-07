use super::*;
use crate::features::provider_catalog::state::ProviderAccount;
use dioxus::prelude::*;
use kanto_contracts::{
    configuration::{Configuration, StoredAgent},
    providers::catalog::{
        AccountCatalog, CapabilityStatus, CatalogModelView, ModelLifecycleStatus, ModelProtocol,
    },
};

fn state() -> AppState {
    let mut state = AppState::default();
    let profile = |id: &str| StoredAgent {
        tools: None,
        id: id.into(),
        name: id.into(),
        is_main_agent: true,
        is_subagent: false,
        description: "Specialist".into(),
        icon: "agent".into(),
        provider: "other".into(),
        model: "agent-default".into(),
        default_thinking_variant: "Low".into(),
        prompt: "Agent instructions".into(),
        tail: None,
        model_selection: None,
    };
    let configuration = Configuration {
        revision: 1,
        agents: vec![profile("first"), profile("second")],
        ..Default::default()
    };
    state.agents.items = configuration
        .agents
        .iter()
        .cloned()
        .map(crate::features::agents::state::agent_from_store)
        .collect();
    state.configuration = Some(configuration);
    state.auth.accounts = vec![ProviderAccount {
        id: "account".into(),
        provider_id: "provider".into(),
        label: "Account".into(),
        credential_present: true,
        status: ProviderAccountStatus::Ready,
        detail: None,
        method: String::new(),
        region: String::new(),
    }];
    state.auth.active_account_id = None;
    state.account_catalogs.clear();
    state.account_catalogs.insert(
        ("provider".into(), "account".into()),
        AccountCatalog {
            provider_id: "provider".into(),
            account_id: "account".into(),
            revision: 1,
            usage: None,
            models: vec![CatalogModelView {
                family: None,
                id: "model".into(),
                label: "Fixture model".into(),
                protocol: ModelProtocol::OpenAiResponses,
                speed_variants: vec![],
                supports_forced_tool_choice: false,
                operations: vec![
                    kanto_contracts::providers::operations::ProviderOperation::Conversation,
                ],
                capabilities: kanto_contracts::providers::catalog::ModelCapabilities {
                    reasoning: CapabilityStatus::available(kanto_contracts::providers::catalog::ReasoningCapabilities {
                        supported: true, variants: vec![ThinkingVariant::High],
                        wire_format: CapabilityStatus::available(kanto_contracts::providers::catalog::ReasoningWireFormat::OpenAiResponsesEffort),
                    }),
                    ..Default::default()
                },
                selection_notice: None,
                cached_at: 1,
            }],
        },
    );
    state.bots.draft = BotDraft {
        name: "Teammate".into(),
        agent_id: "first".into(),
        provider: "provider".into(),
        model: "model".into(),
        thinking_variant: "High".into(),
        ..Default::default()
    };
    state
}

#[test]
fn model_status_distinguishes_configuration_from_verified_live_access() {
    let original = state();
    assert_eq!(
        model_status(&original, &original.bots.draft),
        ModelStatus::Configured
    );
    assert!(ModelStatus::Configured.detail().is_empty());
    let cases: Vec<(ModelStatus, Box<dyn Fn(&mut AppState)>)> = vec![
        (
            ModelStatus::MissingAgent,
            Box::new(|s| s.configuration.as_mut().unwrap().agents[0].is_main_agent = false),
        ),
        (
            ModelStatus::MissingAgent,
            Box::new(|s| s.configuration = None),
        ),
        (
            ModelStatus::MissingModel,
            Box::new(|s| s.bots.draft.model.clear()),
        ),
        (
            ModelStatus::MissingConnection,
            Box::new(|s| s.auth.accounts[0].credential_present = false),
        ),
        (
            ModelStatus::MissingConnection,
            Box::new(|s| s.auth.accounts[0].status = ProviderAccountStatus::Disabled),
        ),
        (
            ModelStatus::MissingConnection,
            Box::new(|s| s.auth.accounts[0].status = ProviderAccountStatus::ClaimRequired),
        ),
        (
            ModelStatus::UnavailableModel,
            Box::new(|s| s.account_catalogs.clear()),
        ),
        (
            ModelStatus::UnavailableModel,
            Box::new(|s| s.bots.draft.model = "missing-pin".into()),
        ),
        (
            ModelStatus::UnavailableReasoning,
            Box::new(|s| s.bots.draft.thinking_variant = "Max".into()),
        ),
        (
            ModelStatus::AmbiguousAccount,
            Box::new(|s| {
                let mut second = s.auth.accounts[0].clone();
                second.id = "another-account".into();
                s.auth.accounts.push(second);
            }),
        ),
    ];
    for (expected, change) in cases {
        let mut app = state();
        change(&mut app);
        let draft = app.bots.draft.clone();
        assert_eq!(model_status(&app, &draft), expected);
        assert!(
            app.bots.draft == draft,
            "status checks must not replace pins"
        );
    }
}

#[test]
fn retained_variants_do_not_override_unavailable_reasoning() {
    let mut app = state();
    for reasoning in [
        CapabilityStatus::Unavailable,
        CapabilityStatus::available(kanto_contracts::providers::catalog::ReasoningCapabilities {
            supported: false,
            variants: vec![ThinkingVariant::High],
            wire_format: CapabilityStatus::available(
                kanto_contracts::providers::catalog::ReasoningWireFormat::OpenAiResponsesEffort,
            ),
        }),
        CapabilityStatus::available(kanto_contracts::providers::catalog::ReasoningCapabilities {
            supported: true,
            variants: vec![ThinkingVariant::High],
            wire_format: CapabilityStatus::Unavailable,
        }),
    ] {
        app.account_catalogs.values_mut().next().unwrap().models[0]
            .capabilities
            .reasoning = reasoning;
        assert_eq!(
            model_status(&app, &app.bots.draft),
            ModelStatus::UnavailableReasoning
        );
        assert!(thinking_options_for_model(&app, "provider", "model").is_empty());
    }
}

#[test]
fn retired_catalog_entries_are_not_offered_as_ready_or_selected_implicitly() {
    let mut app = state();
    app.account_catalogs.values_mut().next().unwrap().models[0]
        .capabilities
        .lifecycle_status = CapabilityStatus::available(ModelLifecycleStatus::Retired);
    assert_eq!(
        model_status(&app, &app.bots.draft),
        ModelStatus::UnavailableModel
    );
    app.bots.draft.model = "keep-unavailable".into();
    select_model(&mut app, "provider", "model");
    assert_eq!(app.bots.draft.model, "keep-unavailable");
}

#[test]
fn specialist_changes_preserve_explicit_model_and_reasoning_pins() {
    let mut app = state();
    let original = app.bots.draft.clone();
    select_agent(&mut app, "second");
    assert_eq!(app.bots.draft.agent_id, "second");
    assert_eq!(app.bots.draft.provider, original.provider);
    assert_eq!(app.bots.draft.model, original.model);
    assert_eq!(app.bots.draft.thinking_variant, original.thinking_variant);
    select_agent(&mut app, "unsaved-profile");
    assert_eq!(app.bots.draft.agent_id, "second");
    app.bots.saving = true;
    select_agent(&mut app, "first");
    assert_eq!(app.bots.draft.agent_id, "second");
}

#[test]
fn model_selection_holds_effort_to_a_level_the_model_offers() {
    let mut app = state();
    app.bots.draft.thinking_variant = "Max".into();
    app.bots.draft.model = "old-model".into();
    select_model(&mut app, "provider", "model");
    assert_eq!(app.bots.draft.model, "model");
    // The model offers High only: Max isn't kept, and effort is never empty.
    assert_eq!(app.bots.draft.thinking_variant, "High");
    assert_eq!(model_status(&app, &app.bots.draft), ModelStatus::Configured);
    select_model(&mut app, "provider", "not-in-catalog");
    assert_eq!(app.bots.draft.model, "model");
    // Only offered levels can be picked.
    select_effort(&mut app, "Max".into());
    assert_eq!(app.bots.draft.thinking_variant, "High");
    app.bots.draft.thinking_variant = "Low".into();
    select_effort(&mut app, "High".into());
    assert_eq!(app.bots.draft.thinking_variant, "High");
    // A model whose levels aren't known yet keeps what was chosen.
    app.account_catalogs.clear();
    app.bots.draft.thinking_variant = "Max".into();
    assert_eq!(effort(&app, &app.bots.draft), "Max");
    app.bots.draft.thinking_variant = ThinkingVariant::Default.label().into();
    assert_eq!(effort(&app, &app.bots.draft), "");
}

#[test]
fn identity_can_be_saved_offline_but_new_bots_require_a_saved_main_agent() {
    let mut app = state();
    app.auth.accounts.clear();
    assert!(validation(&app).is_none());
    app.bots.draft.name = " ".into();
    assert_eq!(validation(&app), Some("Give this bot a name."));
    app.bots.draft.name = "界".repeat(64);
    assert!(validation(&app).is_none());
    app.bots.draft.name.push('界');
    assert!(validation(&app).unwrap().contains("64"));
    app.bots.draft.name = "Teammate".into();
    app.bots.draft.instructions = "界".repeat(6000);
    assert!(validation(&app).unwrap().contains("16 KiB"));
    app.bots.draft.instructions.clear();
    app.configuration.as_mut().unwrap().agents[0].is_main_agent = false;
    assert!(validation(&app).unwrap().contains("enabled main agent"));
    app.bots.editing = Some("existing-bot".into());
    assert!(
        validation(&app).is_none(),
        "editing identity must not replace an unavailable agent pin"
    );
}

/// The phone's bot page: every section on one page.
fn scene() -> Element {
    let app = use_signal(state);
    rsx! { crate::components::shared::bots::BotPage { app, on_close: |_| {} } }
}

fn render(component: fn() -> Element) -> String {
    let mut dom = VirtualDom::new(component);
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

fn phone(initial: AppState) -> Element {
    let app = use_signal(move || initial.clone());
    rsx! { crate::components::shared::bots::BotPage { app, on_close: |_| {} } }
}

fn render_phone(initial: AppState) -> String {
    let mut dom = VirtualDom::new_with_props(phone, initial);
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

/// The wide layout's bot page in Settings › Bots, holding the draft as
/// `bots::open_page` leaves it. It opens on Overview.
fn desktop(initial: AppState) -> Element {
    let app = use_signal(move || {
        let mut state = initial.clone();
        state.bots.page_open = true;
        state
    });
    let connections = crate::features::connectors::desktop::use_connections(app);
    rsx! { crate::features::settings::bots::BotPage { app, connections, compact: false, on_close: |_| {}, on_link: |_| {} } }
}

fn render_desktop(initial: AppState) -> String {
    let mut dom = VirtualDom::new_with_props(desktop, initial);
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

fn in_order(html: &str, texts: &[&str]) {
    let mut from = 0;
    for text in texts {
        let at = html[from..]
            .find(text)
            .unwrap_or_else(|| panic!("Missing {text} after byte {from}: {html}"));
        from += at + text.len();
    }
}

#[test]
fn phone_bot_page_shows_every_section_in_the_mock_order() {
    let html = render(scene);
    for text in [
        "aria-label=\"New bot\"",
        "<h1>New bot</h1>",
        "avatar-camera",
        "image/*,.svg",
        "Name your bot",
        "What Teammate does and how it works.",
        "aria-label=\"Bot agent\"",
        "aria-label=\"Bot model\"",
        "aria-label=\"Bot effort\"",
        "aria-label=\"Any project\"",
        "Copies any project it needs",
        "No secrets yet",
        "Uses its browser",
        "Ask before risky commands",
        ">Add bot<",
    ] {
        assert!(html.contains(text), "Missing {text}: {html}");
    }
    assert_eq!(html.matches("aria-label=\"Any project\"").count(), 1);
    assert!(!html.contains("All other projects"), "{html}");
    in_order(
        &html,
        &[
            "Instructions",
            "Model",
            "Projects",
            "Secrets",
            "Browser",
            "Where it runs",
        ],
    );
    for text in [
        "<select",
        ">Cancel<",
        "Schedules",
        "Runs it on a timer",
        "class=\"sk-note bot-problem\"",
        "class=\"settings-modal-backdrop",
        "Model default",
    ] {
        assert!(!html.contains(text), "Unexpected {text}: {html}");
    }
}

fn bot(app: &AppState) -> kanto_contracts::bots::Bot {
    let draft = app.bots.draft.request();
    kanto_contracts::bots::Bot {
        id: "saved-bot".into(),
        name: draft.name,
        icon: draft.icon,
        avatar_seed: draft.avatar_seed,
        instructions: draft.instructions,
        agent_id: draft.agent_id,
        provider: draft.provider,
        model: draft.model,
        model_selection: draft.model_selection,
        thinking_variant: draft.thinking_variant,
        engine: draft.engine,
        ask_first: draft.ask_first,
        tag: draft.tag.clone(),
        browser: draft.browser,
        secrets: draft.secrets,
        projects: draft.projects,
        memory: draft
            .memory
            .unwrap_or_else(kanto_contracts::memory::MemoryLayers::bot_default),
        revision: 1,
        created_at: 1,
    }
}

fn editing_state() -> AppState {
    let mut app = state();
    let mut opened = bot(&app);
    // New bots start with nothing; the saved bot asks first so newer copies differ.
    opened.ask_first = vec![kanto_contracts::bots::BotScope::Commands];
    app.bots.draft = BotDraft::from_bot(&opened);
    app.bots.editing = Some(opened.id.clone());
    app.bots.items = vec![opened];
    app.bots.draft_epoch = 7;
    app.ui.active_modal = Some(crate::models::ModalView::CreateBot);
    app
}

#[test]
fn an_edit_preserves_the_bots_memory_and_machine_secret_grants() {
    use kanto_contracts::{bots::SecretGrant, memory::MemoryLayers};

    let mut saved = bot(&state());
    saved.memory = MemoryLayers::OFF;
    saved.secrets = vec![SecretGrant {
        id: "team-key".into(),
    }];
    let mut draft = BotDraft::from_bot(&saved);
    draft.name = "Renamed".into();
    let request = draft.update_request(saved.id.clone()).unwrap();
    assert_eq!(request.draft.id, None);
    assert_eq!(request.draft.memory, Some(saved.memory));
    assert_eq!(request.draft.secrets, saved.secrets);
}

#[test]
fn stale_bot_editor_keeps_original_revision_and_unsaved_fields_on_conflict() {
    let mut app = editing_state();
    app.bots.draft.instructions = "Unsaved local instructions".into();
    let submitted = app.bots.draft.clone();
    let mut newer = app.bots.items[0].clone();
    newer.revision = 2;
    newer.instructions = "Newer saved instructions".into();
    newer.ask_first = vec![];
    app.bots.items[0] = newer;
    // A roster refresh must not silently rebase an already-open editor.
    let request = app.bots.draft.update_request("saved-bot".into()).unwrap();
    assert_eq!(request.expected_revision, 1);
    assert_eq!(request.draft.instructions, "Unsaved local instructions");
    assert_eq!(
        request.draft.ask_first,
        vec![kanto_contracts::bots::BotScope::Commands]
    );
    app.bots.saving = true;
    let failure = super::super::publish_save_error(
        &mut app,
        kanto_client::connection::ClientError::Conflict,
        &Some("saved-bot".into()),
        7,
    );
    assert!(app.bots.draft == submitted);
    assert_eq!(app.bots.draft.revision, Some(1));
    assert!(app.bots.save_conflict);
    assert!(!app.bots.saving);
    // The page shows the conflict with its Reload button, not a notice.
    assert!(failure.is_none());
    assert!(app.ui.active_modal == Some(crate::models::ModalView::CreateBot));
}

#[test]
fn explicit_bot_reload_replaces_conflicted_fields_and_revision() {
    let mut app = editing_state();
    app.bots.draft.instructions = "Unsaved local instructions".into();
    app.bots.save_conflict = true;
    app.bots.reloading = true;
    let draft = app.bots.draft.clone();
    let mut newer = app.bots.items[0].clone();
    newer.revision = 2;
    newer.instructions = "Newer saved instructions".into();
    newer.ask_first = vec![];
    assert!(!super::super::publish_reloaded(
        &mut app,
        Ok(vec![newer.clone()]),
        "saved-bot",
        7,
        &draft
    ));
    assert!(app.bots.draft == BotDraft::from_bot(&newer));
    assert_eq!(app.bots.draft_epoch, 8);
    assert_eq!(
        app.bots
            .draft
            .update_request("saved-bot".into())
            .unwrap()
            .expected_revision,
        2
    );
    assert!(!app.bots.save_conflict);
    assert!(!app.bots.reloading);
    assert!(app.ui.active_modal == Some(crate::models::ModalView::CreateBot));
}

#[test]
fn failed_or_missing_bot_reload_preserves_unsaved_fields() {
    for result in [
        Err(kanto_client::connection::ClientError::Offline),
        Ok(vec![]),
    ] {
        let mut app = editing_state();
        app.bots.draft.instructions = "Keep my unsaved instructions".into();
        app.bots.save_conflict = true;
        app.bots.reloading = true;
        let draft = app.bots.draft.clone();
        let failed = super::super::publish_reloaded(&mut app, result, "saved-bot", 7, &draft);
        assert!(failed);
        assert!(app.bots.draft == draft);
        assert_eq!(app.bots.draft.revision, Some(1));
        assert!(app.bots.save_conflict);
        assert!(!app.bots.reloading);
    }
}

fn refused() -> kanto_client::connection::ClientError {
    kanto_client::connection::ClientError::Refused {
        status: 503,
        message: "PRIVATE-SENTINEL".into(),
    }
}

#[test]
fn failed_bot_list_retains_the_roster_without_feedback() {
    let mut app = editing_state();
    app.bots.loading = true;
    super::super::publish_list(&mut app, Err(refused()));
    assert_eq!(app.bots.items[0].id, "saved-bot");
    assert!(!app.bots.loaded && !app.bots.loading && app.bots.read_failed);
    assert!(app.ui.notice.text().is_none());
}

#[test]
fn failed_bot_save_returns_only_the_safe_message_for_the_notice() {
    let mut app = editing_state();
    let draft = app.bots.draft.clone();
    let failure =
        super::super::publish_save_error(&mut app, refused(), &Some("saved-bot".into()), 7);
    assert!(app.bots.draft == draft);
    assert_eq!(failure.as_deref(), Some("Couldn't save this bot."));
    let html = render_desktop(app);
    assert!(!html.contains("Couldn&#39;t save this bot."), "{html}");
    assert!(!html.contains("PRIVATE-SENTINEL"));
}

#[test]
fn failed_bot_delete_uses_the_toast_and_keeps_the_roster() {
    render(|| {
        let app = use_signal(editing_state);
        use_hook(move || {
            super::super::publish_removed(app, "saved-bot", Err(refused()));
            assert_eq!(app.peek().bots.items[0].id, "saved-bot");
            assert!(!app.peek().bots.read_failed);
            assert_eq!(
                app.peek().ui.notice.text(),
                Some("Couldn't delete the bot.")
            );
        });
        rsx! { crate::features::notice::NoticeHost { app } }
    });
}

#[test]
fn bot_reload_does_not_replace_a_reopened_editor() {
    let mut app = editing_state();
    let old_draft = app.bots.draft.clone();
    let mut newer = app.bots.items[0].clone();
    newer.revision = 2;
    newer.instructions = "Server copy".into();
    app.bots.draft_epoch += 1;
    app.bots.draft.instructions = "Reopened editor's unsaved copy".into();
    let current = app.bots.draft.clone();
    super::super::publish_reloaded(&mut app, Ok(vec![newer]), "saved-bot", 7, &old_draft);
    assert!(app.bots.draft == current);
    let failure = super::super::publish_save_error(
        &mut app,
        kanto_client::connection::ClientError::Conflict,
        &Some("saved-bot".into()),
        7,
    );
    assert!(!app.bots.save_conflict);
    assert!(failure.is_none());
}

fn conflicted() -> AppState {
    let mut app = editing_state();
    app.bots.draft.instructions = "Unsaved instructions stay visible".into();
    super::super::publish_save_error(
        &mut app,
        kanto_client::connection::ClientError::Conflict,
        &Some("saved-bot".into()),
        7,
    );
    app
}

fn conflict_scene() -> Element {
    let app = use_signal(conflicted);
    rsx! { crate::components::shared::bots::BotPage { app, on_close: |_| {} } }
}

#[test]
fn conflicted_bot_layouts_offer_reload_and_show_unsaved_instructions() {
    // An added bot's own words sit in its prompt stack, which loads from the
    // backend; the draft keeps them (see the stale editor test above).
    let html = render(conflict_scene);
    assert!(html.contains("Reload to see the latest version"), "{html}");
    assert!(html.contains("Reload saved bot"));
    assert!(html.contains(&format!("<h1>{}</h1>", conflicted().bots.items[0].name)));
    assert_eq!(
        conflicted().bots.draft.instructions,
        "Unsaved instructions stay visible"
    );

    let mut app = conflicted();
    app.bots.page_open = true;
    let html = render_desktop(app);
    assert!(html.contains("Reload to see the latest version"), "{html}");
    assert!(html.contains("Reload saved bot"));
}

#[test]
fn a_new_bots_own_words_show_in_its_stack() {
    let mut app = state();
    app.bots.draft.instructions = "Unsaved instructions stay visible".into();
    for html in [render_phone(app.clone()), render_desktop(app)] {
        assert!(html.contains("Unsaved instructions stay visible"), "{html}");
        assert!(
            html.contains("System prompt") && html.contains("Reminder prompt"),
            "{html}"
        );
    }
}

#[test]
fn rebinding_a_bot_keeps_the_unsent_draft_and_its_runtime() {
    let mut app = state();
    app.auth.binding = Some(kanto_contracts::identity::SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: "owner".into(),
        session_id: "b".repeat(64),
    });
    crate::features::chat_sessions::state::synchronize(&mut app);
    let mut first = bot(&app);
    first.id = "first-bot".into();
    assert!(super::super::bind_new_chat(&mut app, &first));
    app.chat.input = "Unsent message".into();
    let mut second = first.clone();
    second.id = "second-bot".into();
    second.model = "other-model".into();

    assert!(super::super::bind_new_chat(&mut app, &first));
    assert!(!super::super::bind_new_chat(&mut app, &second));
    assert_eq!(app.chat.input, "Unsent message");
    assert_eq!(app.bots.pending_chat_bot.as_deref(), Some("first-bot"));
    assert_eq!(app.effective_model(), first.model);
}

#[test]
fn opening_a_bot_applies_provider_model_and_explicit_reasoning_as_one_selection() {
    let mut app = state();
    let selected = bot(&app);
    app.runtime.provider = "previous-provider".into();
    app.runtime.model_override = Some("previous-model".into());
    super::super::select_runtime(&mut app, &selected);
    assert_eq!(app.effective_provider(), "provider");
    assert_eq!(app.effective_model(), "model");
    assert_eq!(app.effective_thinking(), ThinkingVariant::High);
    assert_eq!(app.auth.active_account_id.as_deref(), Some("account"));
    let mut default = selected;
    default.thinking_variant.clear();
    super::super::select_runtime(&mut app, &default);
    assert_eq!(app.effective_thinking(), ThinkingVariant::Default);
}

#[test]
fn opening_a_bot_keeps_an_explicit_account_when_its_provider_does_not_change() {
    let mut app = state();
    let selected = bot(&app);
    app.runtime.provider = "provider".into();
    let mut second = app.auth.accounts[0].clone();
    second.id = "explicit-account".into();
    app.auth.accounts.push(second);
    app.auth.active_account_id = Some("explicit-account".into());
    super::super::select_runtime(&mut app, &selected);
    assert_eq!(
        app.auth.active_account_id.as_deref(),
        Some("explicit-account")
    );
}

#[test]
fn opening_an_unavailable_bot_keeps_its_identity_instead_of_the_previous_agent() {
    let mut app = state();
    let mut selected = bot(&app);
    selected.agent_id = "removed-profile".into();
    selected.provider = "disconnected-provider".into();
    super::super::select_runtime(&mut app, &selected);
    assert_eq!(app.runtime.selected_agent_id, "removed-profile");
    assert_eq!(app.effective_provider(), "disconnected-provider");
    assert_eq!(app.effective_model(), "model");
    assert!(app.auth.active_account_id.is_none());
}

#[test]
fn acknowledged_edit_updates_one_roster_row_without_closing_another_surface() {
    let mut app = state();
    let mut saved = bot(&app);
    app.bots.items.push(saved.clone());
    saved.name = "Updated bot".into();
    app.bots.read_failed = true;
    app.bots.saving = true;
    // The user has closed the edit form and opened search.
    app.ui.active_modal = Some(crate::models::ModalView::Search);
    app.bots.editing = None;
    let draft = app.bots.draft.clone();
    super::super::publish_saved(&mut app, saved, &Some("saved-bot".into()), &draft);
    assert_eq!(app.bots.items.len(), 1);
    assert_eq!(app.bots.items[0].name, "Updated bot");
    assert!(app.ui.active_modal == Some(crate::models::ModalView::Search));
    assert!(app.bots.read_failed);
    assert!(!app.bots.saving);
}

#[test]
fn acknowledged_creation_does_not_consume_a_newer_draft() {
    let mut app = state();
    let saved = bot(&app);
    let submitted = app.bots.draft.clone();
    app.ui.active_modal = Some(crate::models::ModalView::CreateBot);
    app.bots.draft.instructions = "Newer instructions".into();
    super::super::publish_saved(&mut app, saved.clone(), &None, &submitted);
    assert!(app.ui.active_modal == Some(crate::models::ModalView::CreateBot));
    assert_eq!(app.bots.draft.instructions, "Newer instructions");
    let current = app.bots.draft.clone();
    super::super::publish_saved(&mut app, saved, &None, &current);
    assert!(app.ui.active_modal.is_none());
    assert_eq!(app.bots.items.len(), 1);
}

#[test]
fn opening_bot_setup_does_not_clear_a_failed_roster_fetch() {
    let mut dom = VirtualDom::new(|| {
        let app = use_signal(|| {
            let mut s = state();
            s.bots.read_failed = true;
            s
        });
        use_hook(move || {
            super::super::open_create(app, Some("first".into()));
            assert!(app.peek().bots.read_failed);
        });
        rsx! {}
    });
    dom.rebuild_in_place();
}

#[test]
fn phone_bot_page_is_its_own_modal_layer_over_the_drawer() {
    // The open navigation drawer is aria-modal too; this page must stack above
    // it (and leave it inert), as the mock's BotPage covers the drawer.
    let html = render(scene);
    let page = html
        .split('>')
        .find(|tag| tag.contains("class=\"settings-release kanto-bot-page"))
        .expect("the phone bot page");
    for attribute in [
        "role=\"dialog\"",
        "aria-modal=\"true\"",
        "aria-label=\"New bot\"",
    ] {
        assert!(page.contains(attribute), "Missing {attribute}: {page}");
    }
    let back = html
        .split('>')
        .find(|tag| tag.contains("class=\"phone-settings-back"))
        .expect("the Back button");
    assert!(
        back.contains("autofocus"),
        "Escape needs focus inside: {back}"
    );
}

#[test]
fn bot_page_shows_its_face_until_a_picture_is_chosen() {
    for html in [render(scene), render_desktop(state())] {
        assert!(html.contains("avatar-editor square"), "{html}");
        assert!(
            html.contains("class=\"bot-avatar"),
            "the bot's face: {html}"
        );
        assert!(!html.contains("New look"), "{html}");
        assert!(!html.contains(">Gradient<"), "{html}");
    }
}

#[test]
fn wide_new_bot_page_opens_on_overview_with_add_and_cancel() {
    let html = render_desktop(state());
    for text in [
        "aria-label=\"New bot\"",
        ">Overview<",
        ">Access<",
        ">Runs<",
        "Name your bot",
        "Instructions",
        "What Teammate does and how it works.",
        "Runs with",
        "aria-label=\"Bot agent\"",
        "aria-label=\"Bot model\"",
        "aria-label=\"Bot effort\"",
        ">Add bot<",
        ">Cancel<",
    ] {
        assert!(html.contains(text), "Missing {text}: {html}");
    }
    for text in [
        "<select",
        "class=\"sk-note bot-problem\"",
        "Where it runs",
        "All other projects",
        "See full prompt",
        "Model default",
    ] {
        assert!(!html.contains(text), "Unexpected {text}: {html}");
    }
}

#[test]
fn an_added_bot_saves_as_it_goes_and_links_its_schedules() {
    let html = render_desktop(editing_state());
    for text in ["aria-label=\"Teammate\"", "Instructions", ">Overview<"] {
        assert!(html.contains(text), "Missing {text}: {html}");
    }
    for text in [
        "<select",
        ">Add bot<",
        ">Cancel<",
        "Memory",
        "Export transcripts",
    ] {
        assert!(!html.contains(text), "Unexpected {text}: {html}");
    }
    let html = render_phone(editing_state());
    for text in [
        "Connections",
        "aria-label=\"Schedules\"",
        ">Add schedule<",
        "Where it runs",
    ] {
        assert!(html.contains(text), "Missing {text}: {html}");
    }
    assert!(!html.contains(">Add bot<"), "{html}");
}

#[test]
fn bot_page_shows_only_the_chosen_engines_fields() {
    let with = |kind: &str| {
        let mut app = state();
        app.bots.draft.engine = new_engine(kind);
        render_phone(app)
    };
    let html = with("sandbox");
    assert!(
        html.contains("Sandbox") && html.contains("aria-label=\"Network\""),
        "{html}"
    );
    assert!(!html.contains("debian:stable") && !html.contains("Disk image"));

    let html = with("container");
    for text in [
        "Podman",
        "aria-label=\"Network\"",
        "Desktop starts when needed, stops when idle",
    ] {
        assert!(html.contains(text), "Missing {text}: {html}");
    }
    assert!(!html.contains("Disk image"));

    let html = with("virtual_machine");
    assert!(html.contains("Virtual machine"));
    for removed in [
        "Disk image",
        "CPUs",
        "In MB",
        "Remote port",
        "SSH key secret",
    ] {
        assert!(
            !html.contains(removed),
            "{removed} is not an engine setting"
        );
    }
    assert!(!html.contains("aria-label=\"Network\""));
    // Asking before risky commands is one switch for every engine.
    assert!(html.contains("Ask before risky commands"));
}

#[test]
fn wide_bot_page_names_what_stops_the_bot_from_running() {
    let mut app = state();
    app.bots.draft.model.clear();
    assert!(render_desktop(app).contains("Choose a model."));
    let mut app = state();
    for agent in &mut app.configuration.as_mut().unwrap().agents {
        agent.is_main_agent = false;
    }
    assert!(render_desktop(app).contains("Turn on a main agent under Agents first."));
}

#[test]
fn engine_picker_has_the_four_supported_settings_shapes() {
    assert_eq!(
        ENGINE_KINDS,
        ["sandbox", "host", "container", "virtual_machine"]
    );
    for kind in ENGINE_KINDS {
        assert_eq!(new_engine(kind).kind(), kind);
    }
    assert_eq!(
        new_engine("container"),
        EngineConfig::Container {
            network: true,
            desktop: true
        }
    );
    assert_eq!(
        new_engine("virtual_machine"),
        EngineConfig::VirtualMachine {}
    );
}

#[test]
fn the_wide_page_owns_the_draft_until_saved_or_closed() {
    let mut dom = VirtualDom::new(|| {
        let app = use_signal(|| {
            let mut app = editing_state();
            app.ui.active_modal = None;
            app.bots.editing = None;
            app
        });
        use_hook(move || {
            let mut app = app;
            assert!(!super::super::open_page(app, Some("missing-bot")));
            assert!(super::super::open_page(app, Some("saved-bot")));
            assert!(app.peek().bots.page_open);
            assert_eq!(app.peek().bots.editing.as_deref(), Some("saved-bot"));
            assert!(
                app.peek().ui.active_modal.is_none(),
                "the wide page is not a modal"
            );
            super::super::close_page(app);
            assert!(!app.peek().bots.page_open);
            assert!(app.peek().bots.editing.is_none());

            assert!(super::super::open_page(app, None));
            let draft = app.peek().bots.draft.clone();
            let saved = bot(&app.peek());
            app.with_mut(|state| super::super::publish_saved(state, saved, &None, &draft));
            assert!(!app.peek().bots.page_open, "a save goes back to the list");

            app.write().bots.saving = true;
            assert!(
                !super::super::open_page(app, Some("saved-bot")),
                "not while saving"
            );
        });
        rsx! {}
    });
    dom.rebuild_in_place();
}

#[test]
fn the_delete_confirm_names_what_goes_with_the_bot() {
    use crate::features::bots::removal_text;
    use kanto_contracts::bots::BotBelongings;
    let goes = |schedules, channels, secrets| BotBelongings {
        schedules,
        channels,
        secrets,
        projects: 0,
    };
    assert_eq!(
        removal_text(&goes(0, 0, 0)),
        "Its chats stay. It stops answering."
    );
    assert_eq!(
        removal_text(&goes(1, 0, 0)),
        "Its chats stay. Deleted with it: 1 schedule."
    );
    assert_eq!(
        removal_text(&goes(2, 1, 3)),
        "Its chats stay. Deleted with it: 2 schedules, 1 channel link and 3 secrets."
    );
}

#[test]
fn projects_a_bot_made_lead_its_projects_with_made_by() {
    use crate::features::projects::state::SidebarItem;
    let mut app = editing_state();
    app.projects.items = vec![
        SidebarItem {
            id: 3,
            directory_id: None,
            title: "Garden log".into(),
            location: None,
            made_by: Some("saved-bot".into()),
        },
        SidebarItem {
            id: 4,
            directory_id: None,
            title: "Taxes".into(),
            location: None,
            made_by: None,
        },
    ];
    app.projects.registered = vec![
        kanto_contracts::projects::ProjectDirectory {
            id: "dir-3".into(),
            label: "Garden log".into(),
            path: "/p/garden".into(),
            record_id: Some(3),
        },
        kanto_contracts::projects::ProjectDirectory {
            id: "dir-given".into(),
            label: "Reading list".into(),
            path: "/p/reading".into(),
            record_id: None,
        },
    ];
    use kanto_contracts::bots::ProjectGrant;
    // Even a redundant explicit grant must leave the maker row visible once.
    app.bots.draft.projects.rows = vec![
        ProjectGrant::new("dir-given".into()),
        ProjectGrant::new("dir-3".into()),
    ];
    assert_eq!(
        crate::features::settings::bots::made_projects(&app, "saved-bot"),
        vec![(Some("dir-3".to_owned()), "Garden log".to_owned())]
    );
    let html = render_phone(app);
    in_order(
        &html,
        &[
            "Projects",
            "Garden log",
            "Made by Teammate",
            "Reading list",
            "Works in its own copy",
            "aria-label=\"Any project\"",
        ],
    );
    assert_eq!(html.matches(">Garden log<").count(), 1, "{html}");
    assert!(
        html.contains("badged-icon"),
        "the folder with the bot's face: {html}"
    );
    assert!(!html.contains("Taxes"), "{html}");
}
