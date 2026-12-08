use super::*;
use crate::primitives::controls::Div;
use futures_util::FutureExt;
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct ReadWire {
    calls: Vec<(String, serde_json::Value)>,
    account: Option<AccountOperationView>,
    oauth: Option<OAuthAttemptView>,
    rows: Vec<ProviderAccountView>,
}
#[derive(Default)]
struct Control {
    app: Option<Signal<AppState>>,
    show: Option<Signal<bool>>,
    child: Option<ScopeId>,
    relay: Option<crate::features::authority_retirement::Relay>,
    reads: Rc<RefCell<ReadWire>>,
}
fn root(control: Rc<RefCell<Control>>) -> Element {
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner-a".into(),
            session_id: "a".repeat(64),
        });
        state.auth.principal_id = Some("owner-a".into());
        state
    });
    let show = use_signal(|| true);
    // This exact disposable caller can be revalidated, while unrelated typed
    // routes fail. Held effects below never contact a runtime/provider.
    let binding = app.peek().auth.binding.clone().unwrap();
    let reads = control.borrow().reads.clone();
    use_context_provider(|| crate::features::session::Connection {
        endpoint: Ok(
            kanto_client::in_process::InProcessConnection::from_dispatch(move |path, body, _| {
                reads.borrow_mut().calls.push((path.into(), body));
                let result = match path {
                    "/api/auth/status" => {
                        serde_json::to_vec(&kanto_contracts::identity::AuthStatus {
                            has_password: false,
                            authenticated: true,
                            setup_required: false,
                            runtime_id: binding.runtime_id.clone(),
                            principal_id: Some(binding.principal_id.clone()),
                            binding: Some(binding.clone()),
                            username: None,
                        })
                        .map_err(|_| ClientError::InvalidResponse)
                    }
                    "/api/provider/accounts/operation" => reads
                        .borrow()
                        .account
                        .as_ref()
                        .map(|row| {
                            serde_json::to_vec(row).map_err(|_| ClientError::InvalidResponse)
                        })
                        .unwrap_or(Err(ClientError::Offline)),
                    "/api/provider/oauth/status" => reads
                        .borrow()
                        .oauth
                        .as_ref()
                        .map(|row| {
                            serde_json::to_vec(row).map_err(|_| ClientError::InvalidResponse)
                        })
                        .unwrap_or(Err(ClientError::Offline)),
                    "/api/provider/accounts/list" => serde_json::to_vec(&reads.borrow().rows)
                        .map_err(|_| ClientError::InvalidResponse),
                    _ => Err(ClientError::Offline),
                };
                Box::pin(
                    async move { result.map(kanto_client::in_process::InProcessBody::from_bytes) },
                )
            }),
        ),
        owner: current_scope_id(),
        run_observer: Default::default(),
    });
    let relay = crate::features::authority_retirement::provide_test_root(app);
    provide();
    use_hook(|| {
        control.borrow_mut().app = Some(app);
        control.borrow_mut().show = Some(show);
        control.borrow_mut().relay = Some(relay);
    });
    rsx! { if show() { Child { control } } }
}
#[component]
fn Child(control: Rc<RefCell<Control>>) -> Element {
    use_hook(|| control.borrow_mut().child = Some(current_scope_id()));
    rsx! { Div { "Transient account form" } }
}
impl PartialEq for Control {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
fn account() -> ProviderAccountView {
    ProviderAccountView {
        region: String::new(),
        connection_message: None,
        method: String::new(),
        revision: None,
        operation_id: None,
        claim_required: false,
        id: "new-account".into(),
        provider_id: "fixture".into(),
        label: "Owned fixture".into(),
        enabled: true,
        credential_present: true,
        signed_in_as: None,
        plan: None,
    }
}
fn pump(dom: &mut VirtualDom) {
    for _ in 0..3 {
        dom.render_immediate_to_vec();
    }
}

#[test]
fn root_projects_accepted_account_after_form_and_receiver_disposal() {
    let control = Rc::new(RefCell::new(Control::default()));
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    pump(&mut dom);
    let app = control.borrow().app.unwrap();
    let (send, receive) = futures_channel::oneshot::channel();
    dom.in_scope(control.borrow().child.unwrap(), || {
        let operation = capture(app);
        drop(operation.run(
            |_| async move { receive.await.unwrap() },
            |app, account| {
                upsert(app, account);
                Ok(())
            },
        ));
    });
    control.borrow().show.unwrap().set(false);
    pump(&mut dom);
    assert!(send.send(Ok(account())).is_ok());
    pump(&mut dom);
    assert_eq!(app.peek().auth.accounts.len(), 1);
    assert_eq!(app.peek().auth.accounts[0].id, "new-account");
    assert!(
        app.peek().auth.active_account_id.is_none(),
        "connecting does not silently replace a pin"
    );
}

#[test]
fn held_account_results_reject_account_and_project_aba_and_root_disposal() {
    for project_directory in [false, true] {
        for failed in [false, true] {
            let control = Rc::new(RefCell::new(Control::default()));
            let mut dom = VirtualDom::new_with_props(root, control.clone());
            dom.rebuild_in_place();
            pump(&mut dom);
            let mut app = control.borrow().app.unwrap();
            let (send, receive) = futures_channel::oneshot::channel();
            dom.in_scope(control.borrow().child.unwrap(), || {
                drop(capture(app).run(
                    |_| async move { receive.await.unwrap() },
                    |app, account| {
                        upsert(app, account);
                        Ok(())
                    },
                ));
            });
            pump(&mut dom);
            app.with_mut(|app| {
                if project_directory {
                    app.chat.pinned_project_id = Some(9);
                    app.chat.attachment_epoch += 1;
                    app.chat.pinned_project_id = None;
                    app.chat.attachment_epoch += 1;
                } else {
                    app.auth.active_account_id = Some("other".into());
                    app.auth.selection_epoch = Default::default();
                    app.auth.active_account_id = None;
                    app.auth.selection_epoch = Default::default();
                }
            });
            assert!(send
                .send(if failed {
                    Err(ClientError::Forbidden)
                } else {
                    Ok(account())
                })
                .is_ok());
            pump(&mut dom);
            assert!(app.peek().auth.accounts.is_empty());
            let (send, receive) = futures_channel::oneshot::channel();
            dom.in_scope(control.borrow().child.unwrap(), || {
                drop(capture(app).run(
                    |_| async move { receive.await.unwrap() },
                    |app, account| {
                        upsert(app, account);
                        Ok(())
                    },
                ));
            });
            pump(&mut dom);
            drop(dom);
            assert!(send.send(Ok(account())).is_err());
        }
    }
}

#[test]
fn captured_account_operation_rejects_runtime_principal_session_and_model_aba() {
    let control = Rc::new(RefCell::new(Control::default()));
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    let mut app = control.borrow().app.unwrap();
    let a = kanto_contracts::identity::SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: "owner-a".into(),
        session_id: "a".repeat(64),
    };
    app.write().auth.binding = Some(a.clone());
    let source = dom.in_scope(control.borrow().child.unwrap(), || capture(app));
    assert!(source.current());
    app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
        runtime_id: "b".repeat(32),
        principal_id: "owner-b".into(),
        session_id: "b".repeat(64),
    });
    assert!(!source.current());
    app.with_mut(|s| {
        s.auth.binding = Some(a);
        s.auth.selection_epoch = Default::default();
    });
    assert!(
        !source.current(),
        "same public identity cannot revive the earlier selection generation"
    );
    let model_source = dom.in_scope(control.borrow().child.unwrap(), || capture(app));
    app.with_mut(|s| {
        let model = s.runtime.selected_model.clone();
        s.runtime.selected_model = "other".into();
        s.runtime.selection_epoch = Default::default();
        s.runtime.selected_model = model;
        s.runtime.selection_epoch = Default::default();
    });
    assert!(
        !model_source.current(),
        "equal model labels are not an unchanged runtime generation"
    );
}

#[test]
fn retired_root_reads_only_the_exact_original_account_and_oauth_references() {
    let control = Rc::new(RefCell::new(Control::default()));
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    let mut app = control.borrow().app.unwrap();
    let reads = control.borrow().reads.clone();
    reads.borrow_mut().account = Some(AccountOperationView {
        kind: AccountOperationKind::CredentialReplacement,
        id: "credential-edit:original".into(),
        provider_id: "fixture".into(),
        account_id: Some("allocated".into()),
        status: "outcome_unknown".into(),
        error: None,
    });
    reads.borrow_mut().oauth = Some(OAuthAttemptView {
        id: "oauth-original".into(),
        provider_id: "fixture".into(),
        status: "outcome_unknown".into(),
        verification_uri: None,
        user_code: None,
        account_id: None,
        error: None,
    });
    let source = dom.in_scope(control.borrow().child.unwrap(), || {
        super::super::run_view::capture(app)
    });
    let relay = control.borrow().relay.clone().unwrap();
    relay.suspend(&relay.capture()).unwrap();
    assert!(!source.current());
    app.write().chat.input = "newer 字\r\n\rlast\n".into();
    app.write().chat.draft_activity.composition(true);
    assert_eq!(
        read_account_operation(source.clone(), "credential-edit:original".into())
            .now_or_never()
            .unwrap()
            .unwrap()
            .id,
        "credential-edit:original"
    );
    assert_eq!(
        read_oauth_status(source.clone(), "oauth-original".into())
            .now_or_never()
            .unwrap()
            .unwrap()
            .id,
        "oauth-original"
    );
    assert!(reads.borrow().calls.iter().all(|(path, _)| matches!(
        path.as_str(),
        "/api/auth/status" | "/api/provider/accounts/operation" | "/api/provider/oauth/status"
    )));
    assert!(reads
        .borrow()
        .calls
        .iter()
        .any(|(path, body)| path == "/api/provider/accounts/operation"
            && body["id"] == "credential-edit:original"));
    assert!(reads
        .borrow()
        .calls
        .iter()
        .any(|(path, body)| path == "/api/provider/oauth/status"
            && body["attempt_id"] == "oauth-original"));
    reads.borrow_mut().account.as_mut().unwrap().id = "credential-edit:other".into();
    assert!(matches!(
        read_account_operation(source.clone(), "credential-edit:original".into())
            .now_or_never()
            .unwrap(),
        Err(ClientError::InvalidResponse)
    ));
    reads.borrow_mut().oauth.as_mut().unwrap().id = "oauth-other".into();
    assert!(matches!(
        read_oauth_status(source.clone(), "oauth-original".into())
            .now_or_never()
            .unwrap(),
        Err(ClientError::InvalidResponse)
    ));
    let calls = reads.borrow().calls.len();
    app.write().chat_sessions.authority = Default::default();
    app.write().chat_sessions.authority = Default::default();
    assert!(matches!(
        read_account_operation(source, "credential-edit:original".into())
            .now_or_never()
            .unwrap(),
        Err(ClientError::StaleContext)
    ));
    assert_eq!(reads.borrow().calls.len(), calls);
    assert!(app.peek().auth.accounts.is_empty());
    assert_eq!(app.peek().chat.input, "newer 字\r\n\rlast\n");
    assert!(app.peek().chat.draft_activity.composing);
}

#[test]
fn allocated_account_read_is_original_verified_private_and_cannot_project_or_restore_authority() {
    let control = Rc::new(RefCell::new(Control::default()));
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    let mut app = control.borrow().app.unwrap();
    let reads = control.borrow().reads.clone();
    reads.borrow_mut().rows = vec![ProviderAccountView {
        region: String::new(),
        connection_message: None,
        method: String::new(),
        id: "allocated".into(),
        provider_id: "fixture".into(),
        label: "original 字\r\n".into(),
        revision: Some(4),
        operation_id: None,
        claim_required: false,
        enabled: false,
        credential_present: true,
        signed_in_as: None,
        plan: None,
    }];
    let source = dom.in_scope(control.borrow().child.unwrap(), || {
        super::super::run_view::capture(app)
    });
    let relay = control.borrow().relay.clone().unwrap();
    relay.suspend(&relay.capture()).unwrap();
    app.write().chat.input = "newer 字\r\n\rlast\n".into();
    app.write().chat.draft_activity.composition(true);
    let edit = app.peek().chat.draft_activity.edit.clone();
    let row = read_original_account(source.clone(), "fixture".into(), "allocated".into())
        .now_or_never()
        .unwrap()
        .unwrap();
    assert_eq!(row.id, "allocated");
    assert_eq!(row.revision, Some(4));
    assert!(!row.enabled);
    assert!(!source.current() && app.peek().auth.accounts.is_empty());
    assert_eq!(app.peek().chat.input, "newer 字\r\n\rlast\n");
    assert!(
        app.peek().chat.draft_activity.composing && app.peek().chat.draft_activity.edit == edit
    );
    let calls = reads.borrow().calls.clone();
    assert_eq!(
        calls
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        vec![
            "/api/auth/status",
            "/api/provider/accounts/list",
            "/api/auth/status"
        ]
    );
    assert_eq!(calls[1].1["provider_id"], "fixture");
    assert!(matches!(
        read_original_account(source.clone(), "fixture".into(), "other".into())
            .now_or_never()
            .unwrap(),
        Err(ClientError::InvalidResponse)
    ));
    reads.borrow_mut().rows[0].revision = None;
    assert!(matches!(
        read_original_account(source.clone(), "fixture".into(), "allocated".into())
            .now_or_never()
            .unwrap(),
        Err(ClientError::InvalidResponse)
    ));
    let calls = reads.borrow().calls.len();
    app.write().chat_sessions.authority = Default::default();
    app.write().chat_sessions.authority = Default::default();
    assert!(matches!(
        read_original_account(source, "fixture".into(), "allocated".into())
            .now_or_never()
            .unwrap(),
        Err(ClientError::StaleContext)
    ));
    assert_eq!(reads.borrow().calls.len(), calls);
    assert!(app.peek().auth.active_account_id.is_none());
}

#[test]
fn metadata_publication_preserves_direct_pins_disabled_profiles_and_composer_bytes() {
    let mut state = AppState::default();
    state.chat.input = "日本語\r\n👩‍💻\n\n".into();
    state.auth.active_account_id = Some("exact-pin".into());
    state.runtime.provider = "exact-provider".into();
    state.runtime.selected_model = "exact-model".into();
    state
        .agents
        .items
        .push(crate::features::agents::state::AgentConfig {
            tools: None,
            id: "off".into(),
            name: "Disabled".into(),
            is_main_agent: false,
            is_subagent: false,
            description: String::new(),
            icon: "agent".into(),
            provider: "fixture".into(),
            model: String::new(),
            model_selection: None,
            default_thinking_variant: Default::default(),
            prompt: " 原\r\n ".into(),
            tail: None,
        });
    let profiles = state.agents.clone();
    let default = state.empty_runtime.clone();
    upsert(&mut state, &account());
    assert_eq!(state.auth.active_account_id.as_deref(), Some("exact-pin"));
    assert_eq!(state.runtime.provider, "exact-provider");
    assert_eq!(state.runtime.selected_model, "exact-model");
    assert_eq!(state.chat.input, "日本語\r\n👩‍💻\n\n");
    assert!(state.agents == profiles);
    assert_eq!(state.empty_runtime, default);
}

#[test]
fn sign_in_start_sends_the_method_it_was_given() {
    let control = Rc::new(RefCell::new(Control::default()));
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    pump(&mut dom);
    let app = control.borrow().app.unwrap();
    let reads = control.borrow().reads.clone();
    dom.in_scope(control.borrow().child.unwrap(), || {
        drop(capture(app).oauth_start(OAuthStartIntent {
            provider_id: "claude".into(),
            method: "agent_sdk".into(),
            attempt_id: "attempt-1".into(),
            flow: OAuthFlow::Browser,
            target: None,
        }));
    });
    pump(&mut dom);
    let calls = reads.borrow().calls.clone();
    let (_, body) = calls
        .iter()
        .find(|(path, _)| path.as_str() == "/api/provider/oauth/start")
        .expect("the sign-in start is sent");
    assert_eq!(body["request"]["provider_id"], "claude");
    assert_eq!(body["request"]["method"], "agent_sdk");
}

#[test]
fn connect_sends_the_chosen_method_and_region() {
    let control = Rc::new(RefCell::new(Control::default()));
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    pump(&mut dom);
    let app = control.borrow().app.unwrap();
    let reads = control.borrow().reads.clone();
    dom.in_scope(control.borrow().child.unwrap(), || {
        drop(capture(app).connect(ConnectProviderAccountRequest {
            region: "cn".into(),
            method: "coding_plan".into(),
            operation_id: kanto_frontend_shared::presentation::provider_accounts::operation_id(1),
            expected_revision: None,
            id: String::new(),
            provider_id: "zai".into(),
            label: "Work".into(),
            credential: "synthetic-key".into(),
        }));
    });
    pump(&mut dom);
    let calls = reads.borrow().calls.clone();
    let (_, body) = calls
        .iter()
        .find(|(path, _)| path.as_str() == "/api/provider/accounts/connect")
        .expect("the connection is sent");
    assert_eq!(body["request"]["method"], "coding_plan");
    assert_eq!(body["request"]["region"], "cn");
}
