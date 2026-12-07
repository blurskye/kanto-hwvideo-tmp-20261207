//! Mounted production owner/observation/dispatch with controlled transport I/O.
use super::*;
use crate::primitives::controls::Div;
use kanto_contracts::events::{AppEvent, ChangeDomain};
use tokio::sync::oneshot;

type Completion = oneshot::Sender<Result<ChatGoal, ClientError>>;
#[derive(Clone, Default)]
struct Controlled(Rc<RefCell<Vec<(String, Option<Completion>)>>>);
impl Controlled {
    async fn request(&self, name: String) -> Result<ChatGoal, ClientError> {
        let (send, receive) = oneshot::channel();
        self.0.borrow_mut().push((name, Some(send)));
        receive.await.expect("fixture transport completion")
    }
    fn finish(&self, index: usize, result: Result<ChatGoal, ClientError>) {
        self.0.borrow_mut()[index]
            .1
            .take()
            .unwrap()
            .send(result)
            .expect("request remains owned");
    }
    fn count(&self) -> usize {
        self.0.borrow().len()
    }
}
impl GoalConnection for Controlled {
    async fn goal(&self, id: i64) -> Result<ChatGoal, ClientError> {
        self.request(format!("read {id}")).await
    }
    async fn create_goal(&self, value: String) -> Result<ChatGoal, ClientError> {
        self.request(format!("create {value}")).await
    }
    async fn save_goal(
        &self,
        id: i64,
        rev: u64,
        value: Option<String>,
    ) -> Result<ChatGoal, ClientError> {
        self.request(format!("save {id}/{rev} {value:?}")).await
    }
}
#[derive(Default)]
struct Control {
    endpoint: Controlled,
    initial: Option<AppState>,
    app: Option<Signal<AppState>>,
    show: Option<Signal<bool>>,
    child: Option<ScopeId>,
    services: Option<Services<Controlled>>,
    live: Option<crate::features::attention::Live>,
}
fn root(control: Rc<RefCell<Control>>) -> Element {
    let retained = control.borrow().initial.is_some();
    let app = use_signal(|| {
        control.borrow().initial.clone().unwrap_or_else(|| {
            let mut app = AppState::default();
            app.chat.selected_chat = 7;
            app.chat.goal = Some(goal(7, 1, "accepted"));
            app
        })
    });
    let show = use_signal(|| true);
    let services = use_services(
        Ok(control.borrow().endpoint.clone()),
        ResourceContext {
            runtime_id: "fixture".into(),
            principal_id: "fixture-owner".into(),
            project_directory_id: None,
        },
    );
    use_context_provider(|| services.clone());
    // Wire the real Sidebar event handler to the reader's controlled transport.
    use_context_provider(|| Services::<Endpoint> {
        session: Rc::new(RefCell::new(Err(ClientError::Forbidden))),
        owner: services.owner,
        refresh: services.refresh,
    });
    let live = crate::features::attention::provide(app);
    use_context_provider(|| app);
    use_hook(|| {
        let mut c = control.borrow_mut();
        c.app = Some(app);
        c.show = Some(show);
        c.services = Some(services);
        c.live = Some(live);
    });
    rsx! {
        if retained { crate::features::chat_sessions::MessageEditors { app, class: "goal-owner-fixture", placeholder: "Message" } }
        if show() { Observer { on_scope: move |scope| control.borrow_mut().child = Some(scope) } }
    }
}
#[component]
fn Observer(on_scope: EventHandler<ScopeId>) -> Element {
    use_observation(
        use_context::<Signal<AppState>>(),
        use_context::<Services<Controlled>>(),
    );
    use_hook(|| on_scope.call(current_scope_id()));
    rsx! { Div { "Transient goal reader/composer" } }
}
fn goal(id: i64, revision: u64, value: &str) -> ChatGoal {
    ChatGoal {
        chat_id: id,
        revision,
        value: Some(value.into()),
    }
}
struct Fixture {
    dom: VirtualDom,
    control: Rc<RefCell<Control>>,
    app: Signal<AppState>,
    endpoint: Controlled,
    receiver: Option<dioxus::core::ElementId>,
}
impl Fixture {
    fn mount() -> Self {
        Self::mount_state(None)
    }
    fn mount_state(initial: Option<AppState>) -> Self {
        let unsent = initial.is_some();
        let control = Rc::new(RefCell::new(Control {
            initial,
            ..Default::default()
        }));
        let mut dom = VirtualDom::new_with_props(root, control.clone());
        let mutations = dom.rebuild_to_vec();
        let receiver = mutations.edits.iter().find_map(|edit| match edit {
            dioxus::core::Mutation::SetAttribute {
                name: "data-message-editor-owner",
                id,
                ..
            } => Some(*id),
            _ => None,
        });
        dom.render_immediate_to_vec();
        let app = control.borrow().app.unwrap();
        let endpoint = control.borrow().endpoint.clone();
        assert_eq!(endpoint.count(), if unsent { 0 } else { 1 });
        Self {
            dom,
            control,
            app,
            endpoint,
            receiver,
        }
    }
    fn pump(&mut self) {
        // Effects on a newly mounted scope enqueue work after that render pass.
        for _ in 0..3 {
            let mutations = self.dom.render_immediate_to_vec();
            if let Some(receiver) = self.receiver {
                assert!(
                    !mutations.edits.iter().any(|mutation| match mutation {
                        dioxus::core::Mutation::Remove { id } => *id == receiver,
                        dioxus::core::Mutation::RemoveEventListener { id, name }
                        | dioxus::core::Mutation::NewEventListener { id, name } =>
                            *id == receiver && name == "input",
                        _ => false,
                    }),
                    "a genuine goal result must retain its original native receiver"
                );
            }
        }
    }
    /// A `/goal` typed into the composer.
    fn apply(&mut self, command: GoalCommand) {
        self.run(command, true);
    }
    /// A goal strip action, which never touches the composer.
    fn apply_from_strip(&mut self, command: GoalCommand) {
        self.run(command, false);
    }
    fn run(&mut self, command: GoalCommand, typed: bool) {
        let c = self.control.borrow();
        let services = c.services.clone().unwrap();
        self.dom.in_scope(c.child.unwrap(), || {
            apply_with(self.app, command, services, typed)
        });
        drop(c);
        self.pump();
    }
    fn show(&mut self, visible: bool) {
        self.control.borrow().show.unwrap().set(visible);
        self.pump();
    }
}
fn unsent() -> AppState {
    let mut state = AppState::default();
    state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: "fixture-owner".into(),
        session_id: "b".repeat(64),
    });
    state.chat.input = "/goal Submitted 雪".into();
    crate::features::chat_sessions::state::synchronize(&mut state);
    let scope = crate::features::workspace::Scope::capture(&state).unwrap();
    state.workspace.toggle(scope.clone());
    state.workspace.get_mut(&scope).unwrap().width = Some(712.0);
    state
}

#[test]
fn genuine_goal_create_materializes_the_captured_editor_without_a_run_receipt() {
    let mut f = Fixture::mount_state(Some(unsent()));
    let owner = crate::features::chat_sessions::active_owner(&f.app.peek()).unwrap();
    let old_scope = crate::features::workspace::Scope::capture(&f.app.peek()).unwrap();
    let pane_id = f.app.peek().workspace.get(&old_scope).unwrap().id;
    assert!(
        f.receiver.is_some(),
        "fixture must use the actual retained MessageEditors"
    );
    f.apply(GoalCommand::Set("Submitted 雪".into()));
    assert_eq!(f.endpoint.count(), 1);
    assert!(f.endpoint.0.borrow()[0].0.starts_with("create "));
    assert_eq!(f.app.peek().chat.selected_chat, 0);
    f.endpoint.finish(0, Ok(goal(11, 1, "Submitted 雪")));
    f.pump();
    assert_eq!(f.app.peek().chat.selected_chat, 11);
    assert_eq!(
        crate::features::chat_sessions::active_owner(&f.app.peek()),
        Some(owner)
    );
    assert!(f.app.peek().chat.input.is_empty());
    let new_scope = crate::features::workspace::Scope::capture(&f.app.peek()).unwrap();
    assert!(f.app.peek().workspace.get(&old_scope).is_none());
    assert_eq!(f.app.peek().workspace.get(&new_scope).unwrap().id, pane_id);
    assert_eq!(
        f.app.peek().workspace.get(&new_scope).unwrap().width,
        Some(712.0)
    );
    assert!(f.app.peek().workspace.get(&new_scope).unwrap().open);
    assert_eq!(
        f.app
            .peek()
            .projects
            .chats
            .iter()
            .filter(|chat| chat.id == 11)
            .count(),
        1
    );
    assert_eq!(
        f.app
            .peek()
            .projects
            .chats
            .iter()
            .find(|chat| chat.id == 11)
            .unwrap()
            .project_id,
        None
    );
    let state = f.app.peek();
    assert!(state.chat.pending_submission.is_none());
    assert!(!crate::features::chat_sessions::state::matches_admission(
        &state,
        owner,
        &crate::features::draft::Edit::default(),
        state.auth.binding.as_ref().unwrap(),
        0,
        &kanto_contracts::runs::StartedAgentRun {
            chat_id: 11,
            run_id: "not-a-goal-receipt".into(),
            title: String::new()
        }
    ));
    drop(state);
    f.app.with_mut(|state| {
        crate::features::chat_sessions::state::activate(state, 0).unwrap();
    });
    f.pump();
    assert_ne!(
        crate::features::chat_sessions::active_owner(&f.app.peek()),
        Some(owner)
    );
}

#[test]
fn goal_creation_with_pending_uploads_keeps_custody_without_dispatching() {
    let mut initial = unsent();
    initial.chat.attachment_uploads = 1;
    let mut f = Fixture::mount_state(Some(initial));
    let owner = crate::features::chat_sessions::active_owner(&f.app.peek()).unwrap();
    f.apply(GoalCommand::Set("Submitted 雪".into()));
    assert_eq!(f.endpoint.count(), 0);
    assert_eq!(f.app.peek().chat.selected_chat, 0);
    assert_eq!(
        crate::features::chat_sessions::active_owner(&f.app.peek()),
        Some(owner)
    );
    assert_eq!(f.app.peek().chat.attachment_uploads, 1);
    assert_eq!(f.app.peek().chat.input, "/goal Submitted 雪");
    assert!(f.app.peek().chat.goal_pending.is_none());
    assert_eq!(f.app.peek().ui.notice.text(), Some(WAIT_UPLOADS));
}

#[test]
fn goal_creation_without_a_verified_retained_owner_never_dispatches() {
    let mut f = Fixture::mount();
    f.endpoint.finish(0, Ok(goal(7, 1, "accepted")));
    f.pump();
    f.app.with_mut(|state| {
        state.chat.selected_chat = 0;
        state.chat.attachment_epoch += 1;
        state.chat.input = "/goal unsent".into();
    });
    f.pump();
    f.apply(GoalCommand::Set("unsent".into()));
    assert_eq!(f.endpoint.count(), 1);
    assert_eq!(f.app.peek().chat.input, "/goal unsent");
    assert_eq!(f.app.peek().ui.notice.text(), Some(SAVE_FAILURE));
}

#[test]
fn invalid_or_old_owner_goal_results_never_relabel_or_consume_the_draft() {
    for change in [
        "invalid-id",
        "principal",
        "reauth",
        "project-aba",
        "destination-owned",
    ] {
        let mut f = Fixture::mount_state(Some(unsent()));
        let owner = crate::features::chat_sessions::active_owner(&f.app.peek()).unwrap();
        if change == "destination-owned" {
            // A competing retained destination must exist BEFORE dispatch.
            // Navigation while goal admission is pending is honestly blocked.
            f.app.with_mut(|state| {
                crate::features::chat_sessions::state::activate(state, 11).unwrap();
                crate::features::chat_sessions::state::activate(state, 0).unwrap();
            });
            f.pump();
        }
        f.apply(GoalCommand::Set("Submitted 雪".into()));
        f.app.with_mut(|state| match change {
            "principal" => {
                state.auth.binding.as_mut().unwrap().principal_id = "other".into();
            }
            "reauth" => {
                state.auth.binding.as_mut().unwrap().session_id = "c".repeat(64);
            }
            "project-aba" => {
                state.ui.project_selection_view = crate::features::draft::Edit::default();
            }
            "destination-owned" => {
                assert!(crate::features::chat_sessions::state::activate(state, 11).is_err());
                assert_eq!(
                    crate::features::chat_sessions::active_owner(state),
                    Some(owner)
                );
            }
            _ => {}
        });
        f.endpoint.finish(
            0,
            Ok(goal(
                if change == "invalid-id" { 0 } else { 11 },
                1,
                "Submitted 雪",
            )),
        );
        f.pump();
        assert_eq!(f.app.peek().chat.selected_chat, 0, "{change}");
        assert!(f.app.peek().projects.chats.is_empty(), "{change}");
        let retained = f
            .app
            .peek()
            .chat_sessions
            .editor(owner, &f.app.peek().chat)
            .unwrap()
            .0;
        assert_eq!(retained, "/goal Submitted 雪", "{change}");
    }
}

#[test]
fn read_remount_does_not_settle_or_cancel_command_and_old_read_cannot_replace_ack() {
    let mut f = Fixture::mount();
    f.apply(GoalCommand::Set("saved".into()));
    assert_eq!(f.endpoint.count(), 2);
    // The initial observation was already in flight before the write.
    f.endpoint.finish(0, Ok(goal(7, 1, "old")));
    f.pump();
    assert!(f.app.peek().chat.goal_pending.is_some());
    assert_eq!(
        f.app.peek().chat.goal.as_ref().unwrap().value.as_deref(),
        Some("accepted")
    );
    let child = f.control.borrow().child.unwrap();
    f.show(false);
    assert!(f.dom.get_scope(child).is_none());
    f.show(true);
    assert_eq!(
        f.endpoint.count(),
        2,
        "remount cannot observe pre-commit state"
    );
    f.app.write().chat.input = "/goal overlapping draft".into();
    f.apply_from_strip(GoalCommand::Clear);
    assert_eq!(
        f.endpoint.count(),
        2,
        "overlap must not dispatch another command"
    );
    assert_eq!(f.app.peek().chat.input, "/goal overlapping draft");

    // A competing revision is pushed after the local save commits, but before
    // its reply arrives. Process that push while the local command is pending.
    let (live, refresh) = {
        let control = f.control.borrow();
        (
            control.live.unwrap(),
            control.services.as_ref().unwrap().refresh,
        )
    };
    let before = *refresh.peek();
    live.changed(AppEvent::DataChanged {
        domain: ChangeDomain::Sidebar,
    });
    assert_eq!(*refresh.peek(), before + 1);
    f.pump();
    assert!(f.app.peek().chat.goal_pending.is_some());
    assert_eq!(f.endpoint.count(), 2, "the push must wait for settlement");

    f.endpoint.finish(1, Ok(goal(7, 2, "saved")));
    f.pump();
    assert!(f.app.peek().chat.goal_pending.is_none());
    assert_eq!(f.app.peek().chat.goal.as_ref().unwrap().revision, 2);
    assert_eq!(f.endpoint.count(), 3, "settlement must refresh the goal");
    assert_eq!(f.endpoint.0.borrow()[2].0, "read 7");
    let newer = goal(7, 3, "competing");
    f.endpoint.finish(2, Ok(newer.clone()));
    f.pump();
    assert_eq!(f.app.peek().chat.goal.as_ref(), Some(&newer));

    // Start another observation, then complete its newer command first.
    f.show(false);
    f.show(true);
    f.apply(GoalCommand::Set("newest".into()));
    f.endpoint.finish(4, Ok(goal(7, 4, "newest")));
    f.pump();
    // The saved goal then sends its `/plan` follow-up, which this fixture has
    // no access store for. Only the stale read below is under test.
    f.app.write().ui.notice.dismiss();
    f.endpoint.finish(3, Err(ClientError::Unauthorized));
    f.pump();
    assert_eq!(f.app.peek().chat.goal.as_ref().unwrap().revision, 4);
    assert_eq!(f.app.peek().ui.notice.text(), None);
}
#[test]
fn rejected_commands_keep_the_composer_draft_through_remounts() {
    for error in [
        ClientError::Unauthorized,
        ClientError::Forbidden,
        ClientError::Conflict,
        ClientError::Offline,
        ClientError::Rejected(503),
    ] {
        let mut f = Fixture::mount();
        f.endpoint.finish(0, Ok(goal(7, 1, "accepted")));
        f.pump();
        f.app.write().chat.input = "/goal Keep this draft".into();
        f.apply(GoalCommand::Set("Keep this draft".into()));
        assert_eq!(f.app.peek().chat.input, "/goal Keep this draft");
        f.show(false);
        f.show(true);
        f.endpoint.finish(1, Err(error));
        f.pump();
        assert_eq!(f.app.peek().chat.input, "/goal Keep this draft");
        assert_eq!(f.app.peek().chat.goal.as_ref().unwrap().revision, 1);
        assert!(f.app.peek().chat.goal_pending.is_none());
        assert_eq!(f.app.peek().ui.notice.text(), Some(SAVE_FAILURE));
    }
}

#[test]
fn failed_observation_keeps_the_goal_without_feedback() {
    let mut f = Fixture::mount();
    f.endpoint.finish(0, Ok(goal(7, 1, "Keep this goal")));
    f.pump();
    f.show(false);
    f.show(true);
    f.endpoint.finish(1, Err(ClientError::Offline));
    f.pump();
    assert_eq!(f.app.peek().chat.goal.as_ref().unwrap().revision, 1);
    assert_eq!(f.app.peek().ui.notice.text(), None);
}

#[test]
fn acknowledged_goals_start_a_plan_without_overwriting_newer_drafts() {
    for newer in [false, true] {
        let mut f = Fixture::mount();
        f.endpoint.finish(0, Ok(goal(7, 1, "accepted")));
        f.pump();
        f.app.write().chat.input = "/goal Submitted".into();
        f.apply(GoalCommand::Set("Submitted".into()));
        if newer {
            f.app.write().chat.input = "New unsent message".into();
        }
        f.endpoint.finish(1, Ok(goal(7, 2, "Submitted")));
        f.pump();
        assert_eq!(
            f.app.peek().chat.input,
            if newer { "New unsent message" } else { "" }
        );
    }
}

#[test]
fn held_ack_cannot_clear_newer_composition_or_equal_text_edits_after_remount() {
    for failed in [false, true] {
        for composing in [false, true] {
            let mut f = Fixture::mount();
            f.endpoint.finish(0, Ok(goal(7, 1, "accepted")));
            f.pump();
            f.app.write().chat.input = "/goal Submitted".into();
            f.apply(GoalCommand::Set("Submitted".into()));
            // Native preedit is not in chat.input; equality must not clear it.
            f.app.write().chat.draft_activity.composition(true);
            if !composing {
                f.app.write().chat.draft_activity.composition(false);
            }
            f.show(false);
            f.show(true);
            f.endpoint.finish(
                1,
                if failed {
                    Err(ClientError::Rejected(503))
                } else {
                    Ok(goal(7, 2, "Submitted"))
                },
            );
            f.pump();
            assert_eq!(f.app.peek().chat.input, "/goal Submitted");
            assert_eq!(f.app.peek().chat.draft_activity.composing, composing);
        }
    }
}

#[test]
fn chat_project_aba_and_stale_command_errors_refresh_without_wrong_view_publication() {
    for outcome in [
        Ok(goal(7, 2, "stale")),
        Err(ClientError::Unauthorized),
        Err(ClientError::Rejected(503)),
    ] {
        let mut f = Fixture::mount();
        f.endpoint.finish(0, Ok(goal(7, 1, "accepted")));
        f.pump();
        f.apply(GoalCommand::Set("pending".into()));
        f.app.with_mut(|s| {
            s.chat.selected_chat = 8;
            s.chat.attachment_epoch += 1;
            s.chat.pinned_project_id = Some(2);
        });
        f.pump();
        assert_eq!(f.endpoint.count(), 3);
        f.endpoint.finish(2, Ok(goal(8, 1, "other")));
        f.pump();
        f.app.with_mut(|s| {
            s.chat.selected_chat = 7;
            s.chat.attachment_epoch += 1;
            s.chat.pinned_project_id = None;
        });
        f.pump();
        assert_eq!(
            f.endpoint.count(),
            3,
            "return waits for original command settlement"
        );
        f.endpoint.finish(1, outcome);
        f.pump();
        assert_eq!(
            f.app.peek().chat.goal.as_ref().unwrap().chat_id,
            8,
            "stale result never publishes"
        );
        assert!(f.app.peek().chat.goal_pending.is_none());
        assert_eq!(f.app.peek().ui.notice.text(), None);
        assert_eq!(
            f.endpoint.count(),
            4,
            "fresh observation follows stale settlement"
        );
        f.endpoint.finish(3, Ok(goal(7, 2, "reconciled")));
        f.pump();
        assert_eq!(
            f.app.peek().chat.goal.as_ref().unwrap().value.as_deref(),
            Some("reconciled")
        );
    }
}
#[test]
fn failed_commands_retain_accepted_goal_and_failed_creation_does_not_project_chat() {
    let mut f = Fixture::mount();
    f.endpoint.finish(0, Ok(goal(7, 1, "accepted")));
    f.pump();
    for error in [ClientError::Conflict, ClientError::Rejected(503)] {
        f.apply_from_strip(GoalCommand::Clear);
        f.endpoint
            .finish(f.endpoint.count() - 1, Err(error.clone()));
        f.pump();
        assert_eq!(f.app.peek().chat.goal.as_ref().unwrap().revision, 1);
        assert_eq!(f.app.peek().ui.notice.text(), Some(SAVE_FAILURE));
        assert!(f.app.peek().chat.goal_pending.is_none());
    }
    f.app.with_mut(|s| {
        s.auth.binding = unsent().auth.binding;
        crate::features::chat_sessions::state::synchronize(s);
        crate::features::chat_sessions::state::activate(s, 0).unwrap();
    });
    f.pump();
    let chats = f.app.peek().projects.chats.len();
    for error in [ClientError::InvalidRequest, ClientError::Rejected(503)] {
        f.apply(GoalCommand::Set("new".into()));
        f.endpoint.finish(f.endpoint.count() - 1, Err(error));
        f.pump();
        assert_eq!(f.app.peek().chat.selected_chat, 0);
        assert_eq!(f.app.peek().projects.chats.len(), chats);
    }
}
fn completed_goal_fixture(initial: AppState) -> Element {
    let app = use_signal(|| initial);
    // No live backend: failed observation cannot create achievement evidence.
    provide(Err(ClientError::Forbidden), "goal-render-fixture".into());
    rsx! { GoalContext { app } }
}

#[test]
fn completed_run_does_not_hide_goal_or_claim_achievement() {
    for plan in [false, true] {
        let mut state = AppState::default();
        state.chat.selected_chat = 7;
        state.chat.goal = Some(goal(7, 3, "Verify the entire migration"));
        state.chat.last_run_ending = Some((
            7,
            crate::features::conversations::state::RunEnding::Completed,
        ));
        state.chat.active_run_plan = plan;
        let mut dom = VirtualDom::new_with_props(completed_goal_fixture, state);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(
            html.contains("Verify the entire migration"),
            "A finished response does not settle the explicit goal: {html}"
        );
        assert!(!html.contains("Goal achieved"), "{html}");
        assert!(!html.contains("Pursuing goal"), "{html}");
    }
}

#[test]
fn empty_missing_and_other_chat_goals_never_start_pursuit_or_render_a_strip() {
    for value in [None, Some(String::new()), Some("  \n ".into())] {
        let mut state = AppState::default();
        state.chat.selected_chat = 7;
        state.chat.pending_run_chat_id = Some(7);
        state.chat.goal = Some(ChatGoal {
            chat_id: 7,
            revision: 4,
            value,
        });
        assert!(pursuit(&state).is_none());
        let mut dom = VirtualDom::new_with_props(completed_goal_fixture, state);
        dom.rebuild_in_place();
        assert!(!dioxus::ssr::render(&dom).contains("Chat goal"));
    }
    let mut state = AppState::default();
    state.chat.selected_chat = 7;
    state.chat.pending_run_chat_id = Some(7);
    assert!(pursuit(&state).is_none());
    state.chat.goal = Some(goal(8, 1, "Another chat's goal"));
    assert!(pursuit(&state).is_none());
    assert!(current_goal(&state).is_none());
}

#[test]
fn pursuit_tracks_explicit_goal_revision_and_stops_without_settling_the_goal() {
    let mut state = AppState::default();
    state.chat.selected_chat = 7;
    state.chat.pending_run_chat_id = Some(7);
    state.chat.goal = Some(goal(7, 1, "First goal"));
    assert_eq!(pursuit(&state), Some((7, 1)));
    state.chat.goal = Some(goal(7, 2, "Revised goal"));
    assert_eq!(pursuit(&state), Some((7, 2)));
    state.chat.active_run_plan = true;
    assert!(pursuit(&state).is_none(), "planning is not execution");
    state.chat.active_run_plan = false;
    state.chat.pending_run_chat_id = None;
    for ending in [
        crate::features::conversations::state::RunEnding::Completed,
        crate::features::conversations::state::RunEnding::Failed,
        crate::features::conversations::state::RunEnding::Interrupted,
    ] {
        state.chat.last_run_ending = Some((7, ending));
        assert!(pursuit(&state).is_none());
        assert_eq!(
            current_goal(&state).unwrap().value.as_deref(),
            Some("Revised goal")
        );
    }
}

fn idle_goal_fixture() -> Element {
    rsx! {
        GoalStrip {
            phase: GoalPhase::Idle,
            value: Some("type hello 10 times".to_owned()),
            elapsed: 0,
            on_clear: |_| {},
        }
    }
}
fn active_goal_fixture() -> Element {
    rsx! {
        GoalStrip {
            phase: GoalPhase::Pursuing,
            value: Some("type hello 10 times".to_owned()),
            elapsed: 14,
            on_clear: |_| {},
        }
    }
}
#[test]
fn goal_renders_as_a_compact_strip_above_the_composer() {
    let mut dom = VirtualDom::new(idle_goal_fixture);
    dom.rebuild_in_place();
    let idle = dioxus::ssr::render(&dom);
    assert!(idle.contains("aria-label=\"Chat goal\""), "{idle}");
    assert!(idle.contains(">Goal<"), "{idle}");
    assert!(idle.contains("type hello 10 times"), "{idle}");
    assert!(idle.contains("aria-expanded=false"), "{idle}");
    assert!(idle.contains("aria-label=\"Clear goal\""), "{idle}");
    assert!(!idle.contains("Pursuing goal"), "{idle}");
    let mut dom = VirtualDom::new(active_goal_fixture);
    dom.rebuild_in_place();
    let active = dioxus::ssr::render(&dom);
    assert!(active.contains("Pursuing goal"), "{active}");
    assert!(active.contains("• 14s"), "{active}");
    assert!(
        !active.contains("Goal applies to subsequent runs."),
        "{active}"
    );
    assert!(!active.contains("role=\"alert\""), "{active}");
}
#[test]
fn strip_clear_keeps_an_unrelated_composer_draft() {
    let mut f = Fixture::mount_state(Some(unsent()));
    f.apply(GoalCommand::Set("Submitted 雪".into()));
    f.endpoint.finish(0, Ok(goal(11, 1, "Submitted 雪")));
    f.pump();
    assert_eq!(f.app.peek().chat.selected_chat, 11);
    assert!(f.app.peek().chat.input.is_empty());
    f.app.write().chat.input = "unrelated draft".into();
    f.apply_from_strip(GoalCommand::Clear);
    let index = f.endpoint.count() - 1;
    f.endpoint.finish(
        index,
        Ok(ChatGoal {
            chat_id: 11,
            revision: 2,
            value: None,
        }),
    );
    f.pump();
    assert!(f.app.peek().chat.goal.as_ref().unwrap().value.is_none());
    assert_eq!(f.app.peek().chat.input, "unrelated draft");
}

#[test]
fn root_disposal_drops_continuation_but_transient_child_disposal_does_not() {
    let mut f = Fixture::mount();
    f.endpoint.finish(0, Ok(goal(7, 1, "accepted")));
    f.pump();
    f.apply_from_strip(GoalCommand::Clear);
    f.show(false);
    f.endpoint.finish(1, Err(ClientError::Forbidden));
    f.pump();
    assert_eq!(f.app.peek().ui.notice.text(), Some(SAVE_FAILURE));
    f.show(true);
    f.endpoint.finish(2, Ok(goal(7, 1, "accepted")));
    f.pump();
    f.apply_from_strip(GoalCommand::Clear);
    drop(f.dom);
    let sender = f.endpoint.0.borrow_mut()[3].1.take().unwrap();
    assert!(sender.send(Ok(goal(7, 2, "never published"))).is_err());
}
