use super::*;

fn state() -> AppState {
    let mut state = AppState::default();
    state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: "owner".into(),
        session_id: "b".repeat(64),
    });
    state.projects.selected_id = Some("project".into());
    state.attachment_state.scope = scope(&state);
    state.attachment_state.library.push(Attachment {
        file: StoredAttachment {
            id: "one".into(),
            name: "one.png".into(),
            content_type: "image/png".into(),
            size: 3,
        },
        project_directory_id: "project".into(),
        chat_id: None,
        sha256: "hash".into(),
        retired: false,
    });
    state.attachment_state.cache.loaded = true;
    state
        .attachment_state
        .cache
        .insert("one".into(), selection::Image::data("image/png", b"png"));
    state
}

#[cfg(target_os = "linux")]
mod transport {
    use super::*;
    use crate::features::{
        authority_retirement::fixtures as root_fixture,
        session::{fixtures, verify_paired_owner, Connection, Endpoint},
    };
    use kanto_client::in_process::{InProcessBody, InProcessConnection};
    use serde_json::{json, Value};
    use std::cell::RefCell;

    type AppSlot = Rc<RefCell<Option<Signal<AppState>>>>;

    fn root((state, endpoint, slot): (AppState, Endpoint, AppSlot)) -> Element {
        let app = use_signal(|| state);
        use_context_provider(|| Connection {
            endpoint: Ok(endpoint),
            owner: dioxus::core::current_scope_id(),
            run_observer: Default::default(),
        });
        root_fixture::provide(app);
        use_hook(|| *slot.borrow_mut() = Some(app));
        rsx! {}
    }

    fn mount(state: AppState, endpoint: Endpoint) -> (VirtualDom, Signal<AppState>) {
        let paired = state.auth.paired_owner.clone();
        let slot = AppSlot::default();
        let mut dom = VirtualDom::new_with_props(root, (state, endpoint, slot.clone()));
        if let Some(owner) = paired {
            dom.provide_root_context(owner);
        }
        dom.rebuild_in_place();
        root_fixture::settle(&mut dom);
        let app = slot.borrow().unwrap();
        (dom, app)
    }

    fn settle_load(dom: &mut VirtualDom, app: Signal<AppState>) {
        for _ in 0..16 {
            dom.render_immediate_to_vec();
            if !app.peek().attachment_state.library_loading {
                return;
            }
        }
        panic!("the in-process list request did not finish");
    }

    fn reply<T: serde::Serialize + ?Sized>(value: &T) -> Result<InProcessBody, ClientError> {
        Ok(InProcessBody::from_bytes(
            serde_json::to_vec(value).unwrap(),
        ))
    }

    #[test]
    fn saved_library_can_advance_past_four_pages_with_a_bounded_window() {
        let mut initial = state();
        let template = initial.attachment_state.library.pop().unwrap();
        let pages = (0..5 * ATTACHMENT_PAGE_ROWS)
            .map(|index| {
                let mut row = template.clone();
                row.file.id = format!("{index:04}");
                row.file.content_type = if index < MAX_ROWS {
                    "text/plain".into()
                } else {
                    "audio/wav".into()
                };
                row
            })
            .collect::<Vec<_>>();
        let calls = Rc::new(RefCell::new(Vec::<Value>::new()));
        let called = calls.clone();
        let bad_page = Rc::new(RefCell::new(None::<Vec<Attachment>>));
        let malformed = bad_page.clone();
        let endpoint = InProcessConnection::from_dispatch(move |path, body, streaming| {
            let result = if path == "/api/attachments/list" {
                assert!(!streaming);
                assert_eq!(body["project_directory_id"], "project");
                called.borrow_mut().push(body.clone());
                if let Some(rows) = malformed.borrow_mut().take() {
                    reply(&rows)
                } else {
                    let after = body["after"].as_str().unwrap_or("");
                    let start = pages.partition_point(|row| row.file.id.as_str() <= after);
                    let end = pages.len().min(start + ATTACHMENT_PAGE_ROWS);
                    reply(&pages[start..end])
                }
            } else {
                Err(ClientError::Incompatible)
            };
            Box::pin(async move { result })
        });
        let (mut dom, mut app) = mount(initial, endpoint);
        for page in 0..5 {
            dom.in_scope(ScopeId::APP, || load(app, page != 0));
            settle_load(&mut dom, app);
            let snapshot = snapshot(&app.peek());
            assert_eq!(
                snapshot.library.len(),
                ((page + 1) * ATTACHMENT_PAGE_ROWS).min(MAX_ROWS)
            );
            assert!(snapshot.cache.error.is_none());
        }
        let advanced = snapshot(&app.peek());
        assert_eq!(advanced.library_start.as_deref(), Some("0255"));
        assert_eq!(advanced.library.last().unwrap().file.id, "1279");
        assert!(advanced
            .library
            .iter()
            .any(|row| row.file.content_type == "audio/wav"));

        dom.in_scope(ScopeId::APP, || load(app, true));
        settle_load(&mut dom, app);
        assert!(!app.peek().attachment_state.library_more);
        assert_eq!(
            app.peek().attachment_state.library_start,
            advanced.library_start
        );

        dom.in_scope(ScopeId::APP, || restart(app));
        settle_load(&mut dom, app);
        let first = snapshot(&app.peek());
        assert!(first.library_start.is_none());
        assert_eq!(first.library.first().unwrap().file.id, "0000");
        assert_eq!(first.library.last().unwrap().file.id, "1023");
        assert_eq!(
            calls
                .borrow()
                .iter()
                .map(|body| body["after"].clone())
                .collect::<Vec<_>>(),
            [
                Value::Null,
                json!("0255"),
                json!("0511"),
                json!("0767"),
                json!("1023"),
                json!("1279"),
                Value::Null,
                json!("0255"),
                json!("0511"),
                json!("0767"),
            ]
        );

        let row = |id: String| {
            let mut file = template.clone();
            file.file.id = id;
            file
        };
        for invalid in [
            vec![row("1023".into())],
            vec![row("1025".into()), row("1025".into())],
            vec![row("1025".into()), row("1023".into())],
            (1024..=1280).map(|id| row(format!("{id:04}"))).collect(),
        ] {
            *bad_page.borrow_mut() = Some(invalid);
            dom.in_scope(ScopeId::APP, || load(app, true));
            settle_load(&mut dom, app);
            let state = snapshot(&app.peek());
            assert!(state.cache.error.is_some());
            assert_eq!(state.library, first.library);
            assert_eq!(state.library_start, first.library_start);
            assert_eq!(calls.borrow().last().unwrap()["after"], "1023");
        }
        // The daemon sorts by creation time and uses the ID only as an opaque cursor.
        *bad_page.borrow_mut() = Some(vec![row("1025".into()), row("1024".into())]);
        dom.in_scope(ScopeId::APP, || load(app, true));
        settle_load(&mut dom, app);
        let state = snapshot(&app.peek());
        assert!(state.cache.error.is_none());
        assert_eq!(state.library.len(), MAX_ROWS);
        assert_eq!(state.library[MAX_ROWS - 2].file.id, "1025");
        assert_eq!(state.library[MAX_ROWS - 1].file.id, "1024");
        app.write().auth.binding = None;
        assert!(snapshot(&app.peek()).library.is_empty());
    }

    #[test]
    fn native_root_without_http_binding_still_prefetches_and_isolates_its_cache() {
        let runtime = "a".repeat(32);
        let principal = "native-owner";
        let status = fixtures::paired_status(&runtime, principal);
        let mut initial = state();
        let mut row = initial.attachment_state.library[0].clone();
        row.file = StoredAttachment {
            id: "pair-only".into(),
            name: "notes.txt".into(),
            content_type: "text/plain".into(),
            size: 3,
        };
        let calls = Rc::new(RefCell::new(Vec::<Value>::new()));
        let called = calls.clone();
        let list = vec![row.clone()];
        let endpoint = InProcessConnection::from_dispatch(move |path, body, streaming| {
            assert!(!streaming);
            let result = match path {
                "/api/auth/status" => reply(&status),
                "/api/attachments/list" => {
                    called.borrow_mut().push(body);
                    reply(&list)
                }
                _ => Err(ClientError::Incompatible),
            };
            Box::pin(async move { result })
        });
        let session = fixtures::session(endpoint.clone(), &runtime, principal);
        let owner = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(verify_paired_owner(session))
            .unwrap();
        initial.auth.set_paired_owner(owner);
        initial.attachment_state.scope = scope(&initial);
        let (mut dom, app) = mount(initial, endpoint);
        dom.in_scope(ScopeId::APP, || {
            assert!(app.peek().auth.binding.is_none());
            assert!(run_view::capture(app).authority_current());
            assert!(cached(&app.peek(), "one").is_some());
            load(app, false);
            assert!(app.peek().attachment_state.library_loading);
        });
        settle_load(&mut dom, app);
        assert_eq!(
            *calls.borrow(),
            [json!({"project_directory_id": "project", "after": null})]
        );
        assert_eq!(snapshot(&app.peek()).library, vec![row]);
        assert!(app.peek().attachment_state.cache.error.is_none());
        let mut other = app.peek().clone();
        other.attachment_state.library_owner = Edit::default();
        assert!(snapshot(&other).library.is_empty());
        other = app.peek().clone();
        other.auth.clear_owner_identity();
        assert!(snapshot(&other).library.is_empty());
    }
}

#[test]
fn warm_reopen_keeps_cached_content_and_requests_background_refresh() {
    fn fixture() -> Element {
        let app = use_signal(state);
        crate::features::authority_retirement::fixtures::provide(app);
        use_hook(move || {
            load(app, false);
            assert!(app.peek().attachment_state.library_loading);
            assert_eq!(app.peek().attachment_state.library.len(), 1);
            let image = cached(&app.peek(), "one").unwrap();
            let scope = scope(&app.peek());
            let source = run_view::capture(app);
            assert!(source.authority_current());
            for content_type in ["image/png", "video/mp4"] {
                let mut file = app.peek().attachment_state.library[0].file.clone();
                file.content_type = content_type.into();
                let mut future =
                    std::pin::pin!(thumbnail(app, source.clone(), scope.clone(), file));
                let mut context = std::task::Context::from_waker(std::task::Waker::noop());
                let std::task::Poll::Ready(Some(hit)) =
                    std::future::Future::poll(future.as_mut(), &mut context)
                else {
                    panic!("cached thumbnail waited for I/O");
                };
                assert!(Rc::ptr_eq(&hit, &image));
            }
        });
        rsx! {}
    }
    VirtualDom::new(fixture).rebuild_in_place();
}

#[test]
fn saved_video_composer_uses_cached_frame_without_mounting_a_player() {
    fn fixture() -> Element {
        let app = use_signal(|| {
            let mut state = state();
            let mut file = state.attachment_state.library[0].file.clone();
            file.content_type = "video/mp4".into();
            state.chat.attachments.push(file);
            state
        });
        rsx! { super::super::previews::AttachmentStrip { app, attachments: app.read().chat.attachments.clone() } }
    }
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("attachment-thumbnail"));
    assert!(html.contains("attachment-video-badge"));
    assert!(!html.contains("attachment-video-poster"));
    assert!(!html.contains("<video"));
}

#[test]
fn expired_metadata_stays_visible_while_refreshing() {
    fn fixture() -> Element {
        let mut app = use_signal(state);
        use_hook(move || {
            app.write().attachment_state.cache.loaded = false;
            load(app, false);
            assert!(app.peek().attachment_state.library_loading);
            assert_eq!(app.peek().attachment_state.library.len(), 1);
            assert!(cached(&app.peek(), "one").is_some());
        });
        rsx! {}
    }
    VirtualDom::new(fixture).rebuild_in_place();
}

#[test]
fn thumbnail_cache_is_bounded_and_bound_to_runtime_principal_session_project_not_chat() {
    let mut state = state();
    state.chat.selected_chat += 1;
    assert!(cached(&state, "one").is_some());
    for field in ["runtime", "principal", "session", "project"] {
        let mut other = state.clone();
        let binding = other.auth.binding.as_mut().unwrap();
        match field {
            "runtime" => binding.runtime_id.push('x'),
            "principal" => binding.principal_id.push('x'),
            "session" => binding.session_id.push('x'),
            _ => other.projects.selected_id = Some("other".into()),
        }
        assert!(cached(&other, "one").is_none(), "{field}");
    }
    for id in 0..100 {
        state
            .attachment_state
            .cache
            .insert(id.to_string(), selection::Image::data("image/png", b"png"));
    }
    assert_eq!(state.attachment_state.cache.thumbnails.len(), THUMBNAILS);
    assert!(cached(&state, "one").is_none());
    assert!(cached(&state, "99").is_some());
}

#[test]
fn authorization_failure_discards_cached_content_but_offline_preserves_it() {
    let mut offline = state();
    discard_denied(&mut offline.attachment_state, &ClientError::Offline);
    assert!(cached(&offline, "one").is_some());
    for error in [
        ClientError::Unauthorized,
        ClientError::Forbidden,
        ClientError::StaleContext,
    ] {
        let mut denied = state();
        discard_denied(&mut denied.attachment_state, &error);
        assert!(cached(&denied, "one").is_none());
        assert!(denied.attachment_state.library.is_empty());
    }
}

#[test]
fn upload_queues_first_page_refresh_and_publishes_without_waiting_for_next_list() {
    let mut state = state();
    state.attachment_state.library_loading = true;
    let old = state.attachment_state.operation.clone();
    let mut attachment = state.attachment_state.library[0].clone();
    attachment.file.id = "two".into();
    assert!(upload_needs_refresh(&mut state, &attachment));
    assert!(state.attachment_state.operation == old);
    assert!(state.attachment_state.library_loading);
    assert!(state.attachment_state.library_restart);
    assert!(state.attachment_state.cache.loaded);
    assert_eq!(state.attachment_state.library.len(), 1);
    assert_eq!(state.attachment_state.library[0].file.id, "one");
    assert!(cached(&state, "one").is_some());
}

#[test]
fn scratch_saved_uses_the_chat_binding_and_never_selects_a_hidden_project() {
    let mut state = state();
    state.projects.selected_id = None;
    state.chat.selected_chat = 7;
    state.attachment_state.workspace = Some(workspace::Binding {
        target: Target::capture(&state),
        view: kanto_contracts::projects::ChatWorkspace {
            chat_id: 7,
            directory_id: "scratch".into(),
            path: "/owned/chat-files".into(),
        },
    });
    state.attachment_state.library[0].project_directory_id = "scratch".into();
    state.attachment_state.scope = scope(&state);
    assert_eq!(scope(&state).unwrap().project, "scratch");
    assert!(cached(&state, "one").is_some());
    let original = state.attachment_state.library[0].clone();
    assert!(upload_needs_refresh(&mut state, &original));
    assert_eq!(state.attachment_state.library[0], original);
    assert_eq!(state.projects.selected_id, None);
    state.chat.selected_chat = 9;
    state.chat.attachment_epoch += 1;
    assert!(scope(&state).is_none());
    assert!(cached(&state, "one").is_none());
    assert_eq!(
        state.attachment_state.library[0].project_directory_id,
        "scratch"
    );
}
