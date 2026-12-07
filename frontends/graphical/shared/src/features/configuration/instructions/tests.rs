use super::*;
use kanto_contracts::configuration::StoredAgent;

fn configuration() -> Configuration {
    let profile = |id: &str, prompt: &str| StoredAgent {
        tools: None,
        id: id.into(),
        name: id.into(),
        is_main_agent: true,
        is_subagent: false,
        description: String::new(),
        icon: "agent".into(),
        provider: "pinned-provider".into(),
        model: "pinned-model".into(),
        default_thinking_variant: "High".into(),
        prompt: prompt.into(),
        tail: None,
        model_selection: None,
    };
    let mut configuration = Configuration {
        revision: 7,
        agents: vec![
            profile("research", "Cite primary sources."),
            profile("code", "Verify changes."),
        ],
        ..Default::default()
    };
    configuration.set_primary_agent_prompt_text("Keep answers concise.".into());
    configuration.preferences.display_name = "Owner".into();
    configuration
}

#[test]
fn move_preserves_other_settings_and_combines_in_existing_prompt_order() {
    let mut original = configuration();
    original.set_primary_agent_prompt_text("    Keep answers concise. ".into());
    original.agents[0].prompt = " Cite primary sources.\n".into();
    let proposal = InstructionMove::prepare(&original, "research").unwrap();
    assert_eq!(
        proposal.prompt,
        "    Keep answers concise. \n\n Cite primary sources.\n"
    );
    let mut moved = original.clone();
    assert!(proposal.apply(&mut moved));
    assert!(moved.primary_agent_prompt_text().is_empty());
    assert_eq!(moved.agents[0].prompt, proposal.prompt);
    // Restoring just the two intended fields must recover the exact original.
    moved.set_primary_agent_prompt_text(original.primary_agent_prompt_text().to_owned());
    moved.agents[0].prompt = original.agents[0].prompt.clone();
    assert_eq!(moved, original);
}

#[test]
fn stale_or_missing_targets_fail_without_partial_mutation() {
    let original = configuration();
    let proposal = InstructionMove::prepare(&original, "research").unwrap();
    let mut cases = vec![original.clone(); 4];
    cases[0].revision += 1;
    cases[1].set_primary_agent_prompt_text("New source".into());
    cases[2].agents[0].prompt = "New target".into();
    cases[3].agents.remove(0);
    for mut configuration in cases {
        let before = configuration.clone();
        assert!(!proposal.apply(&mut configuration));
        assert_eq!(configuration, before);
    }
    assert!(InstructionMove::prepare(&original, "missing").is_none());
}

#[test]
fn a_confirmed_move_cannot_be_applied_twice() {
    let mut configuration = configuration();
    let proposal = InstructionMove::prepare(&configuration, "research").unwrap();
    assert!(proposal.apply(&mut configuration));
    let saved = configuration.clone();
    assert!(!proposal.apply(&mut configuration));
    assert_eq!(configuration, saved);
    assert!(InstructionMove::prepare(&configuration, "research").is_none());
}

#[test]
fn empty_or_identical_agent_prompt_does_not_duplicate_the_shared_text() {
    for target in ["", "  ", "Keep answers concise."] {
        let mut configuration = configuration();
        configuration.agents[0].prompt = target.into();
        let proposal = InstructionMove::prepare(&configuration, "research").unwrap();
        assert_eq!(proposal.prompt, "Keep answers concise.");
    }
    let mut spaced = configuration();
    spaced.agents[0].prompt = " Keep answers concise. ".into();
    let proposal = InstructionMove::prepare(&spaced, "research").unwrap();
    assert_eq!(
        proposal.prompt,
        "Keep answers concise.\n\n Keep answers concise. "
    );

    for source in ["", " \n "] {
        let mut configuration = configuration();
        configuration.set_primary_agent_prompt_text(source.into());
        assert!(InstructionMove::prepare(&configuration, "research").is_none());
    }
    let mut unloaded = configuration();
    unloaded.revision = 0;
    assert!(InstructionMove::prepare(&unloaded, "research").is_none());
}

fn app_state(configuration: Configuration) -> AppState {
    let mut app = AppState::default();
    app.preferences = configuration.preferences.clone();
    app.agents.items = configuration
        .agents
        .iter()
        .cloned()
        .map(crate::features::agents::state::agent_from_store)
        .collect();
    app.configuration = Some(configuration);
    app
}

#[test]
fn migration_does_not_overwrite_instruction_drafts_or_unrelated_fields() {
    let configuration = configuration();
    let proposal = InstructionMove::prepare(&configuration, "research").unwrap();
    let mut app = app_state(configuration);
    assert!(proposal.matches_draft(&app));
    app.agents.items[0].prompt = "Unfinished edit".into();
    assert!(!proposal.matches_draft(&app));
    app.agents.items[0].prompt = proposal.previous_prompt.clone();
    app.preferences
        .prompts
        .set_personal_text("research", "New shared draft".into());
    assert!(!proposal.matches_draft(&app));
    app.preferences
        .prompts
        .set_personal_text("research", proposal.source.clone());
    app.agents.items[1].prompt = "Unrelated draft".into();
    app.preferences.display_name = "Unsaved name".into();
    assert!(proposal.matches_draft(&app));
    proposal.accept(&mut app);
    assert_eq!(app.agents.items[0].prompt, proposal.prompt);
    assert!(app.preferences.prompts.personal_text("research").is_empty());
    assert_eq!(app.agents.items[1].prompt, "Unrelated draft");
    assert_eq!(app.preferences.display_name, "Unsaved name");
}

fn fixture(configuration: Configuration) -> Element {
    let app = use_signal(|| app_state(configuration));
    rsx! { InstructionMigration { app } }
}

#[derive(Clone, Default)]
struct Control(std::rc::Rc<std::cell::RefCell<Option<Signal<AppState>>>>);

fn mounted(control: Control) -> Element {
    let app = use_signal(|| app_state(configuration()));
    let owner = dioxus::core::current_scope_id();
    use_context_provider(|| crate::features::session::Connection {
        endpoint: Err(kanto_client::connection::ClientError::Offline),
        owner,
        run_observer: Default::default(),
    });
    use_hook(|| *control.0.borrow_mut() = Some(app));
    rsx! { InstructionMigration { app } }
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
#[tokio::test]
async fn rejected_save_preserves_both_copies_and_does_not_retry() {
    use super::super::operations::tests::{mount, pump, Transport};
    use kanto_contracts::configuration::operations::ConfigurationOperationRejection;
    let transport = Transport::new();
    *transport.rejection.borrow_mut() = Some(ConfigurationOperationRejection::Invalid);
    let (mut dom, control) = mount(transport.owner().await);
    let mut app = control.borrow().app.unwrap();
    let value = configuration();
    app.with_mut(|state| {
        state.preferences = value.preferences.clone();
        state.agents.items = value
            .agents
            .iter()
            .cloned()
            .map(crate::features::agents::state::agent_from_store)
            .collect();
        state.configuration = Some(value);
    });
    let proposal =
        InstructionMove::prepare(app.peek().configuration.as_ref().unwrap(), "research").unwrap();
    let edit = app.peek().configuration_edit.edit.clone();
    dom.in_scope(control.borrow().child.unwrap(), || {
        drop(super::super::submit(
            app,
            super::super::Change::MoveInstructions(proposal, edit),
        ));
    });
    assert!(app.peek().configuration_pending);
    pump(&mut dom);
    assert_eq!(
        transport.submit_count(),
        1,
        "a genuine registered owner reached the typed original route"
    );
    assert_eq!(
        *transport.writes.borrow(),
        0,
        "actual original Invalid receipt, not a transport-failure waiver"
    );
    assert!(!app.peek().configuration_pending);
    assert!(app.peek().configuration_status.contains("aren't valid"));
    pump(&mut dom);
    assert_eq!(
        transport.submit_count(),
        1,
        "no replay after a definitive original refusal"
    );
    assert_eq!(app.peek().configuration.as_ref().unwrap(), &configuration());
    assert_eq!(
        app.peek().preferences.prompts.personal_text("research"),
        "Keep answers concise."
    );
    assert_eq!(app.peek().agents.items[0].prompt, "Cite primary sources.");
}

#[test]
fn an_equal_text_edit_invalidates_the_review_before_transport() {
    let control = Control::default();
    let mut dom = VirtualDom::new_with_props(mounted, control.clone());
    dom.rebuild_in_place();
    let mut app = control.0.borrow().unwrap();
    let proposal =
        InstructionMove::prepare(app.peek().configuration.as_ref().unwrap(), "research").unwrap();
    let edit = app.peek().configuration_edit.edit.clone();
    app.write().configuration_edit.edited();
    dom.in_scope(ScopeId::ROOT, || {
        drop(super::super::submit(
            app,
            super::super::Change::MoveInstructions(proposal, edit),
        ));
    });
    assert!(!app.peek().configuration_pending);
    assert!(app
        .peek()
        .configuration_status
        .contains("Preview the instruction move again"));
    assert_eq!(app.peek().configuration.as_ref().unwrap(), &configuration());
}

#[test]
fn migration_is_explicit_and_does_not_render_when_there_is_nothing_to_move() {
    let mut dom = VirtualDom::new_with_props(fixture, configuration());
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("Review existing shared instructions"));
    assert!(html.contains("readonly"));
    assert!(html.contains("Choose an agent"));
    assert!(html.contains("Move them to one agent to limit them"));
    assert!(html.contains("Preview move"));
    assert!(
        !html.contains("Confirm move to agent"),
        "confirmation requires a separate preview action"
    );
    let mut empty = configuration();
    empty.set_primary_agent_prompt_text(String::new());
    let mut dom = VirtualDom::new_with_props(fixture, empty);
    dom.rebuild_in_place();
    assert!(!dioxus::ssr::render(&dom).contains("Move shared instructions"));
}
