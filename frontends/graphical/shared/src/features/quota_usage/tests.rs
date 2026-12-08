use super::*;

#[test]
fn sdk_history_labels_session_turns_without_inventing_attempt_counts() {
    fn history() -> Element {
        use kanto_contracts::providers::usage::reporting::*;
        let row: AttemptView = serde_json::from_value(serde_json::json!({
            "logical_id":"sdk:fixture:1", "attempt_id":"sdk:fixture:1", "revision":0,
            "logical_started_at":100, "started_at":100, "observed_at":100,
            "run_id":"fixture", "project_id":null, "agent_id":null,
            "operation":"sdk_session", "origin":"chat", "outcome":"succeeded",
            "duration_ms":null, "first_token_ms":null, "generation_ms":null,
            "failover_reason":null,
            "route":{"provider_id":"claude", "account_id":"account", "account_label":"SDK account",
                "model_id":"model", "protocol":"claude_agent_sdk", "pool_id":null,
                "alias_id":null, "pool_revision":null, "requested_tier":null, "observed_tier":null},
            "tokens":{"input":100, "output":20, "cached_input":30, "cache_write":40,
                "reasoning":null, "total":null, "cached_input_semantics":"additional",
                "cache_write_semantics":"additional", "reasoning_semantics":"unknown",
                "source":"Claude Agent SDK result"},
            "costs":[]
        }))
        .unwrap();
        let request = LogicalRequest {
            id: row.logical_id.clone(),
            attempts: vec![row],
        };
        rsx! {
            desktop::RequestRow { request: request.clone(), offset: 0, on_open: |_| {} }
            desktop::RequestDetail { request, projects: vec![] }
        }
    }

    let mut dom = VirtualDom::new(history);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert_eq!(html.matches("SDK session turn").count(), 2, "{html}");
    assert!(
        html.contains("Cache write</span><span class=\"sk-note\">40</span>"),
        "{html}"
    );
    assert!(
        !html.contains("1 attempts") && !html.contains("1 tries"),
        "{html}"
    );
}

#[test]
fn monitoring_state_never_normalizes_unicode_filter_bytes() {
    let mut query = initial_query();
    query.search = "λ漢字e\u{301}\r\n".into();
    let saved = query.clone();
    query.account_id = Some("account".into());
    assert_eq!(query.search.as_bytes(), saved.search.as_bytes());
}
#[cfg(not(target_arch = "wasm32"))]
mod mounted {
    use super::*;
    use crate::features::{authority_retirement, session::Connection};
    use dioxus::core::current_scope_id;
    use futures_channel::oneshot;
    use kanto_client::{
        connection::ClientError,
        in_process::{InProcessBody, InProcessConnection},
    };
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};

    const DRAFT: &str = "λ漢字\r\n\n";

    #[derive(Default)]
    struct Fixture {
        app: Option<Signal<AppState>>,
        active: Option<Signal<bool>>,
        state: Option<Signal<State>>,
        fail_accounts: bool,
        replies: VecDeque<oneshot::Receiver<i64>>,
        filtered_reads: Vec<String>,
    }

    fn provide(fixture: &Rc<RefCell<Fixture>>) -> (Signal<AppState>, Signal<bool>) {
        let app = use_signal(|| {
            let mut app = AppState::default();
            app.chat.input = DRAFT.into();
            app.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "owner".into(),
                session_id: "b".repeat(64),
            });
            app
        });
        let active = use_signal(|| false);
        use_hook(|| {
            let mut fixture = fixture.borrow_mut();
            fixture.app = Some(app);
            fixture.active = Some(active);
        });
        use_context_provider(|| {
            let fixture = fixture.clone();
            Connection {
                endpoint: Ok(InProcessConnection::from_dispatch(move |path, body, _| {
                    let fixture = fixture.clone();
                    let path = path.to_owned();
                    Box::pin(async move {
                        let value = match path.as_str() {
                            "/api/provider/usage/accounts" => {
                                if std::mem::take(&mut fixture.borrow_mut().fail_accounts) {
                                    return Err(ClientError::Offline);
                                }
                                serde_json::json!([])
                            }
                            "/api/provider/usage/requests" => {
                                serde_json::json!({"requests": [], "next": null, "partial": false, "observed_at": 1})
                            }
                            "/api/provider/usage/report" => {
                                let query: UsageQuery =
                                    serde_json::from_value(body["query"].clone()).unwrap();
                                let observed_at = if let Some(account) = &query.account_id {
                                    // Held reads answer when the test says. The
                                    // period-before comparison a shown report asks
                                    // for afterwards answers at once.
                                    let reply = {
                                        let mut fixture = fixture.borrow_mut();
                                        let reply = fixture.replies.pop_front();
                                        if reply.is_some() {
                                            fixture.filtered_reads.push(account.clone());
                                        }
                                        reply
                                    };
                                    match reply {
                                        Some(reply) => reply.await.unwrap(),
                                        None => 0,
                                    }
                                } else {
                                    1
                                };
                                serde_json::to_value(UsageReport {
                                    query,
                                    summary: Statistics::default(),
                                    buckets: vec![],
                                    breakdowns: vec![],
                                    observed_at,
                                    collection_started_at: None,
                                    truncated: false,
                                    scanned_attempts: 0,
                                    source: "fixture".into(),
                                })
                                .unwrap()
                            }
                            _ => return Err(ClientError::InvalidRequest),
                        };
                        Ok(InProcessBody::from_bytes(
                            serde_json::to_vec(&value).unwrap(),
                        ))
                    })
                })),
                owner: current_scope_id(),
                run_observer: Default::default(),
            }
        });
        authority_retirement::provide_test_root(app);
        (app, active)
    }

    fn pump(dom: &mut VirtualDom) {
        for _ in 0..16 {
            dom.render_immediate_to_vec();
        }
    }

    #[test]
    fn request_identity_rejects_same_filter_a_b_a() {
        fn scene(fixture: Rc<RefCell<Fixture>>) -> Element {
            let (app, _) = provide(&fixture);
            let state = use_usage(app, true);
            use_hook(|| fixture.borrow_mut().state = Some(state));
            rsx! {}
        }
        let fixture = Rc::new(RefCell::new(Fixture::default()));
        let (first, first_reply) = oneshot::channel();
        let (middle, middle_reply) = oneshot::channel();
        let (last, last_reply) = oneshot::channel();
        fixture
            .borrow_mut()
            .replies
            .extend([first_reply, middle_reply, last_reply]);
        let mut dom = VirtualDom::new_with_props(scene, fixture.clone());
        dom.rebuild_in_place();
        pump(&mut dom);
        let state = fixture.borrow().state.unwrap();
        for account in ["A", "B", "A"] {
            update_query(state, |query| query.account_id = Some(account.into()));
            pump(&mut dom);
        }
        assert_eq!(fixture.borrow().filtered_reads.as_slice(), ["A", "B", "A"]);

        let shown_at = || state.peek().loaded.as_ref().unwrap().report.observed_at;
        middle.send(2).unwrap();
        pump(&mut dom);
        assert_eq!(shown_at(), 1);
        last.send(3).unwrap();
        pump(&mut dom);
        assert_eq!(shown_at(), 3);
        first.send(4).unwrap();
        pump(&mut dom);
        assert_eq!(shown_at(), 3);
    }

    #[test]
    fn mounted_render_distinguishes_unknown_from_empty_and_retains_composer_bytes() {
        fn scene(fixture: Rc<RefCell<Fixture>>) -> Element {
            let (app, active) = provide(&fixture);
            rsx! { QuotaUsagePanel { app, active: active() } }
        }
        let fixture = Rc::new(RefCell::new(Fixture {
            fail_accounts: true,
            ..Default::default()
        }));
        let mut dom = VirtualDom::new_with_props(scene, fixture.clone());
        dom.rebuild_in_place();
        let (app, mut active) = {
            let fixture = fixture.borrow();
            (fixture.app.unwrap(), fixture.active.unwrap())
        };
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("aria-label=\"Quota and usage\""), "{html}");
        assert!(html.contains("Usage not loaded"), "{html}");
        assert!(!html.contains("0 tokens"), "{html}");
        assert_eq!(app.peek().chat.input.as_bytes(), DRAFT.as_bytes());

        active.set(true);
        pump(&mut dom);
        let failed = dioxus::ssr::render(&dom);
        assert!(failed.contains("Usage not loaded"), "{failed}");
        assert!(failed.contains("load usage"), "{failed}");
        assert!(!failed.contains(">No usage yet<"), "{failed}");
        assert_eq!(app.peek().chat.input.as_bytes(), DRAFT.as_bytes());

        active.set(false);
        pump(&mut dom);
        active.set(true);
        pump(&mut dom);
        let loaded = dioxus::ssr::render(&dom);
        assert!(loaded.contains(">No usage yet<"), "{loaded}");
        assert!(!loaded.contains("Usage not loaded"), "{loaded}");
        assert_eq!(app.peek().chat.input.as_bytes(), DRAFT.as_bytes());
    }

    #[test]
    fn authority_epoch_rejects_a_b_a_without_touching_draft() {
        fn scene(fixture: Rc<RefCell<Fixture>>) -> Element {
            let (mut app, _) = provide(&fixture);
            use_hook(move || {
                let source = run_view::capture(app);
                assert!(source.runtime_current());
                app.write().auth.selection_epoch = Edit::default();
                assert!(!source.runtime_current());
                app.write().auth.selection_epoch = Edit::default();
                assert!(!source.runtime_current());
                assert_eq!(app.peek().chat.input.as_bytes(), DRAFT.as_bytes());
            });
            rsx! {}
        }
        let mut dom = VirtualDom::new_with_props(scene, Rc::new(RefCell::new(Fixture::default())));
        dom.rebuild_in_place();
    }
}
