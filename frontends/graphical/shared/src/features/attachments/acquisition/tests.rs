use super::*;
use dioxus::html::bytes::Bytes;
use std::{future::Future, path::PathBuf, pin::Pin};

// `SerializedFileData` is feature-gated in Dioxus 0.7.10. This fixture
// implements its public file contract without enabling serialization or reading
// host files. A stale descriptor panics on every access, not just name().
struct FixtureFile {
    name: Option<&'static str>,
}
impl FixtureFile {
    fn name(&self) -> &'static str {
        self.name
            .expect("stale file metadata must not be inspected")
    }
}
impl dioxus::html::NativeFileData for FixtureFile {
    fn name(&self) -> String {
        self.name().into()
    }
    fn size(&self) -> u64 {
        self.name();
        3
    }
    fn last_modified(&self) -> u64 {
        self.name();
        0
    }
    fn path(&self) -> PathBuf {
        self.name().into()
    }
    fn content_type(&self) -> Option<String> {
        self.name();
        None
    }
    fn read_bytes(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Bytes, dioxus::core::CapturedError>> + 'static>> {
        self.name();
        panic!("this descriptor fixture must not read content")
    }
    fn byte_stream(
        &self,
    ) -> Pin<
        Box<
            dyn futures_util::Stream<Item = Result<Bytes, dioxus::core::CapturedError>>
                + Send
                + 'static,
        >,
    > {
        self.name();
        panic!("this descriptor fixture must not stream content")
    }
    fn read_string(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<String, dioxus::core::CapturedError>> + 'static>> {
        self.name();
        panic!("this descriptor fixture must not read content")
    }
    fn inner(&self) -> &dyn std::any::Any {
        self.name();
        self
    }
}

fn state() -> AppState {
    let mut state = AppState::default();
    state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: "owner-a".into(),
        session_id: "a".repeat(64),
    });
    state.auth.principal_id = Some("owner-a".into());
    state.projects.selected_id = Some("project-a".into());
    state.chat.selected_chat = 7;
    state.chat.input = "retain draft and IME".into();
    state
}

#[derive(Default)]
struct Control {
    app: Option<Signal<AppState>>,
}
fn root(control: Rc<RefCell<Control>>) -> Element {
    let app = use_signal(state);
    crate::features::authority_retirement::fixtures::provide(app);
    use_hook(|| control.borrow_mut().app = Some(app));
    rsx! {}
}
fn setup() -> (VirtualDom, Signal<AppState>) {
    let control = Rc::new(RefCell::new(Control::default()));
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    crate::features::authority_retirement::fixtures::settle(&mut dom);
    let app = control.borrow().app.unwrap();
    (dom, app)
}

fn navigate(app: &mut AppState, field: &str, aba: bool) {
    match field {
        "chat" => {
            app.chat.selected_chat = 8;
            app.chat.attachment_epoch += 1;
            if aba {
                app.chat.selected_chat = 7;
                app.chat.attachment_epoch += 1;
            }
        }
        "project" => {
            app.projects.selected_id = Some("project-b".into());
            app.chat.attachment_epoch += 1;
            if aba {
                app.projects.selected_id = Some("project-a".into());
                app.chat.attachment_epoch += 1;
            }
        }
        "runtime" => {
            app.runtime.selection_epoch = Edit::default();
            app.auth.binding.as_mut().unwrap().runtime_id = "b".repeat(32);
            if aba {
                app.runtime.selection_epoch = Edit::default();
                app.auth.binding.as_mut().unwrap().runtime_id = "a".repeat(32);
            }
        }
        "principal" => {
            app.auth.selection_epoch = Edit::default();
            app.auth.principal_id = Some("owner-b".into());
            app.auth.binding.as_mut().unwrap().principal_id = "owner-b".into();
            if aba {
                app.auth.selection_epoch = Edit::default();
                app.auth.principal_id = Some("owner-a".into());
                app.auth.binding.as_mut().unwrap().principal_id = "owner-a".into();
            }
        }
        _ => panic!("unknown fixture navigation"),
    }
    app.chat.input = "newer chat draft".into();
    app.chat.attachments.clear();
    app.ui.notice.show("keep newer error".into());
}

#[test]
fn preopen_owner_rejects_every_scope_change_and_aba_before_metadata_or_preview() {
    for field in ["chat", "project", "runtime", "principal"] {
        for aba in [false, true] {
            let (dom, mut app) = setup();
            dom.in_scope(ScopeId::APP, || {
                let mut dialog = Dialog::default();
                assert!(dialog.open(app));
                let owner = dialog.owner.clone().unwrap();
                app.with_mut(|state| navigate(state, field, aba));
                assert!(dialog.take().is_none(), "{field}, ABA={aba}");
                // Stale returns must be rejected before any descriptor access.
                super::super::attach_file(app, &owner, FileData::new(FixtureFile { name: None }));
                assert_eq!(app.peek().attachment_state.pending, 0);
                assert!(app.peek().attachment_state.previews.is_empty());
                assert!(app.peek().chat.attachments.is_empty());
                assert_eq!(app.peek().chat.input, "newer chat draft");
                assert_eq!(app.peek().ui.notice.text(), Some("keep newer error"));
            });
        }
    }
}

#[test]
fn retired_original_root_refuses_picker_and_descriptor_without_erasing_newer_input() {
    let (dom, mut app) = setup();
    dom.in_scope(ScopeId::APP, || {
        let mut dialog = Dialog::default();
        assert!(dialog.open(app));
        let owner = dialog.owner.clone().unwrap();
        assert!(owner.current());
        let relay = consume_context::<crate::features::authority_retirement::Relay>();
        relay.suspend(&relay.capture()).unwrap();
        app.write().chat.input = "newer 字\r\n\rlast\n".into();
        app.write().chat.draft_activity.composition(true);
        assert!(dialog.take().is_none());
        super::super::attach_file(app, &owner, FileData::new(FixtureFile { name: None }));
        let mut fresh = Dialog::default();
        assert!(!fresh.open(app), "recapture cannot bless the retired root");
        assert_eq!(app.peek().attachment_state.pending, 0);
        assert!(app.peek().chat.attachments.is_empty());
        assert_eq!(app.peek().chat.input, "newer 字\r\n\rlast\n");
        assert!(app.peek().chat.draft_activity.composing);
    });
}

#[test]
fn chat_zero_goal_waits_for_picker_custody_without_a_phantom_dialog() {
    let (dom, mut app) = setup();
    dom.in_scope(ScopeId::APP, || {
        app.with_mut(|state| {
            state.chat.selected_chat = 0;
            state.chat.goal_pending = Some((0, state.chat.attachment_epoch));
        });
        let before = app.peek().attachment_state.clone();
        let mut dialog = Dialog::default();
        assert!(!dialog.open(app));
        assert!(!dialog.opened && dialog.owner.is_none());
        assert!(app.peek().attachment_state == before);
        assert_eq!(app.peek().chat.input, "retain draft and IME");
        app.write().chat.goal_pending = None;
        assert!(
            dialog.open(app),
            "a rejected activation did not open a native picker"
        );
        assert!(dialog.take().is_some());
    });
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
#[tokio::test]
async fn native_principal_without_http_binding_is_still_part_of_the_capture() {
    use crate::features::{
        session::{fixtures, verify_paired_owner},
        workspace::paired_fixtures,
    };
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(
        &runtime,
        "attachment-owner",
    )));
    let verified = verify_paired_owner(fixtures::session(
        fixtures::endpoint(status, Default::default()),
        &runtime,
        "attachment-owner",
    ))
    .await
    .unwrap();
    let probe = Rc::new(RefCell::new(paired_fixtures::Probe::default()));
    let mut dom = VirtualDom::new_with_props(paired_fixtures::root, (verified, probe.clone()));
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    dom.in_scope(ScopeId::APP, || {
        assert!(app.peek().auth.binding.is_none());
        let owner = capture(app).unwrap();
        assert!(
            owner.current(),
            "genuine verified paired custody needs no forged HTTP binding"
        );
        app.write().auth.principal_id = Some("other-owner".into());
        assert!(!owner.current());
        super::super::attach_file(app, &owner, FileData::new(FixtureFile { name: None }));
        assert_eq!(app.peek().attachment_state.pending, 0);
    });
}

#[test]
fn principal_labels_without_an_authenticated_owner_do_not_open_a_picker() {
    let (dom, mut app) = setup();
    dom.in_scope(ScopeId::APP, || {
        app.write().auth.binding = None;
        let before = app.peek().attachment_state.clone();
        let mut dialog = Dialog::default();
        assert!(!dialog.open(app));
        assert!(capture(app).is_none());
        assert!(app.peek().attachment_state == before);
        assert_eq!(app.peek().chat.input, "retain draft and IME");
    });
}

#[test]
fn cancellation_duplicate_activation_and_other_picker_invalidate_old_tokens() {
    let (dom, app) = setup();
    dom.in_scope(ScopeId::APP, || {
        let mut old = Dialog::default();
        assert!(old.open(app));
        let token = old.owner.clone().unwrap();
        old.cancel();
        assert!(!token.current());
        assert!(old.take().is_none());
        let mut reopened = Dialog::default();
        assert!(reopened.open(app));
        assert!(!token.current());
        assert!(
            !reopened.open(app),
            "a second outstanding dialog cannot replace its owner"
        );
        assert!(reopened.take().is_none());
        let mut first = Dialog::default();
        let mut second = Dialog::default();
        assert!(first.open(app));
        assert!(second.open(app));
        assert!(first.take().is_none());
        assert!(second.take().is_some());
        assert!(second.take().is_none(), "one return consumes one token");
    });
}

#[test]
fn pending_navigation_and_loading_block_saved_open_without_changing_drafts() {
    let (dom, mut app) = setup();
    dom.in_scope(ScopeId::APP, || {
        for blocker in ["loading", "chat", "project"] {
            app.with_mut(|state| {
                state.chat.loading_chat = blocker == "loading";
                state.chat.conversation_pending = blocker == "chat";
                state.projects.pending = (blocker == "project").then(Edit::default);
            });
            super::super::open_library(app);
            assert!(!app.peek().attachment_state.library_open);
            assert!(capture(app).is_none());
            assert_eq!(app.peek().chat.input, "retain draft and IME");
        }
        app.with_mut(|state| {
            state.chat.loading_chat = false;
            state.chat.conversation_pending = false;
            state.projects.pending = None;
            state.projects.selected_id = None;
        });
        super::super::open_library(app);
        assert!(
            app.peek().attachment_state.library_open,
            "Auto may open the existing gallery's project picker"
        );
        assert!(app.peek().chat.attachments.is_empty());
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn old_native_input_name_cannot_consume_a_reopened_dialog_even_if_element_id_is_reused() {
    struct Returned(Vec<(String, dioxus::html::FormValue)>);
    impl dioxus::html::HasFileData for Returned {
        fn files(&self) -> Vec<FileData> {
            panic!("generic files loses input provenance")
        }
    }
    impl dioxus::html::HasFormData for Returned {
        fn value(&self) -> String {
            "do not interpret native filename/value as authority".into()
        }
        fn valid(&self) -> bool {
            true
        }
        fn values(&self) -> Vec<(String, dioxus::html::FormValue)> {
            self.0.clone()
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }
    let old = input_name();
    let new = input_name();
    assert_ne!(old, new);
    let file = || {
        FileData::new(FixtureFile {
            name: Some("spaces λ and 雪.txt"),
        })
    };
    let event = Event::new(
        Rc::new(dioxus::html::FormData::new(Returned(vec![
            (
                RETURN_TICKET.into(),
                dioxus::html::FormValue::Text(old.clone()),
            ),
            (old.clone(), dioxus::html::FormValue::File(Some(file()))),
            (old.clone(), dioxus::html::FormValue::File(Some(file()))),
        ]))),
        true,
    );
    assert!(returned_files(&event, &new).is_none());
    let files = returned_files(&event, &old).unwrap();
    assert_eq!(
        files.len(),
        2,
        "multiple files are not collapsed by filename"
    );
    assert_eq!(files[0].name(), "spaces λ and 雪.txt");
    let cancellation = Event::new(
        Rc::new(dioxus::html::FormData::new(Returned(vec![(
            RETURN_TICKET.into(),
            dioxus::html::FormValue::Text(old.clone()),
        )]))),
        true,
    );
    assert!(
        returned_files(&cancellation, &new).is_none(),
        "old cancel cannot consume a reopened owner"
    );
    assert!(returned_files(&cancellation, &old).unwrap().is_empty());
    let untagged = Event::new(
        Rc::new(dioxus::html::FormData::new(Returned(Vec::new()))),
        true,
    );
    assert!(
        returned_files(&untagged, &new).is_none(),
        "no proof must fail closed"
    );
}

#[test]
fn initial_ssr_picker_markup_is_identical_without_process_nonce_or_authority_values() {
    fn fixture() -> Element {
        let app = use_signal(AppState::default);
        rsx! { super::super::FilePicker { app, class: "", "Choose file" } }
    }
    let render = || {
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    };
    let first = render();
    assert_eq!(first, render());
    assert!(first.contains("type=\"file\""));
    assert!(!first.contains("kanto-attachment-picker-"));
    assert!(!first.contains("runtime-a"));
}

// These tests drive the production upload owner through its typed in-process
// connection. The dispatcher is a disposable protocol fixture, not backend
// authority and not a change to production successful responses.
#[cfg(all(feature = "server", not(target_arch = "wasm32")))]
mod asynchronous {
    use super::*;
    use crate::features::session::Connection;
    use kanto_client::in_process::{InProcessBody, InProcessConnection};
    use serde_json::{json, Value};

    #[derive(Default)]
    struct Wire {
        calls: Vec<(String, Value)>,
        metadata: Option<UploadStart>,
        bytes: Vec<u8>,
    }
    #[derive(Default)]
    struct Fixture {
        app: Option<Signal<AppState>>,
        wire: Rc<RefCell<Wire>>,
    }
    fn root(fixture: Rc<RefCell<Fixture>>) -> Element {
        let app = use_signal(state);
        let wire = fixture.borrow().wire.clone();
        let endpoint = use_hook(move || {
            InProcessConnection::from_dispatch(move |path, body, _| {
                let wire = wire.clone();
                let path = path.to_owned();
                Box::pin(async move {
                    let mut wire = wire.borrow_mut();
                    wire.calls.push((path.clone(), body.clone()));
                    let response = match path.as_str() {
                        "/api/auth/status" => {
                            serde_json::to_value(kanto_contracts::identity::AuthStatus {
                                has_password: false,
                                setup_required: false,
                                authenticated: true,
                                principal_id: Some("owner-a".into()),
                                username: Some("owner-a".into()),
                                runtime_id: "a".repeat(32),
                                binding: state().auth.binding,
                            })
                            .unwrap()
                        }
                        "/api/attachments/start" => {
                            wire.metadata =
                                Some(serde_json::from_value(body["request"].clone()).unwrap());
                            json!({"id":"fixture-upload", "offset":0})
                        }
                        "/api/attachments/append" => {
                            assert_eq!(body["offset"].as_u64().unwrap(), wire.bytes.len() as u64);
                            wire.bytes.extend(
                                STANDARD
                                    .decode(body["data_base64"].as_str().unwrap())
                                    .unwrap(),
                            );
                            json!({"id":"fixture-upload", "offset":wire.bytes.len()})
                        }
                        "/api/attachments/finish" => {
                            let metadata = wire.metadata.as_ref().unwrap();
                            serde_json::to_value(Attachment {
                                file: StoredAttachment {
                                    id: "fixture-file".into(),
                                    name: metadata.name.clone(),
                                    content_type: metadata.content_type.clone(),
                                    size: wire.bytes.len() as u64,
                                },
                                project_directory_id: metadata.project_directory_id.clone(),
                                chat_id: metadata.chat_id,
                                sha256: "fixture-hash".into(),
                                retired: false,
                            })
                            .unwrap()
                        }
                        _ => return Err(ClientError::InvalidRequest),
                    };
                    Ok(InProcessBody::from_bytes(
                        serde_json::to_vec(&response).unwrap(),
                    ))
                })
            })
        });
        use_context_provider(|| Connection {
            endpoint: Ok(endpoint),
            owner: dioxus::core::current_scope_id(),
            run_observer: Default::default(),
        });
        crate::features::authority_retirement::fixtures::provide(app);
        use_hook(|| fixture.borrow_mut().app = Some(app));
        rsx! {}
    }
    fn setup() -> (VirtualDom, Signal<AppState>, Rc<RefCell<Wire>>) {
        let fixture = Rc::new(RefCell::new(Fixture::default()));
        let mut dom = VirtualDom::new_with_props(root, fixture.clone());
        dom.rebuild_in_place();
        crate::features::authority_retirement::fixtures::settle(&mut dom);
        let fixture = fixture.borrow();
        (dom, fixture.app.unwrap(), fixture.wire.clone())
    }
    fn pump(dom: &mut VirtualDom) {
        for _ in 0..16 {
            dom.render_immediate_to_vec();
        }
    }
    #[test]
    fn selection_reserves_upload_slots_before_reading_and_preserves_text() {
        let (mut dom, app, wire) = setup();
        let started = Rc::new(std::cell::Cell::new(0));
        dom.in_scope(ScopeId::APP, || {
            assert!(capture(app).is_some(), "authenticated picker");
            for _ in 0..20 {
                let started = started.clone();
                super::super::super::attach_selection(app, selected().file, async move {
                    started.set(started.get() + 1);
                    std::future::pending().await
                });
            }
        });
        pump(&mut dom);
        assert_eq!(started.get(), 4);
        assert_eq!(app.peek().attachment_state.pending, 20);
        assert_eq!(app.peek().chat.attachment_uploads, 20);
        assert_eq!(app.peek().attachment_state.previews.len(), 20);
        assert!(wire.borrow().calls.is_empty());
        assert!(app.peek().ui.notice.text().is_none());
        assert!(blocks_send(&app.peek()));
        assert_eq!(app.peek().chat.input, "retain draft and IME");

        dom.in_scope(ScopeId::APP, || {
            super::super::super::attach_selection(app, selected().file, async {
                panic!("a file beyond the pending limit must not be read");
            });
        });
        pump(&mut dom);
        assert_eq!(app.peek().attachment_state.pending, 20);
        assert!(app.peek().ui.notice.text().is_some());
        assert_eq!(app.peek().chat.input, "retain draft and IME");
    }

    fn selected() -> selection::Selection {
        selection::Selection {
            file: StoredAttachment {
                id: String::new(),
                name: "spaces λ and 雪.txt".into(),
                size: 3,
                content_type: "text/plain".into(),
            },
            image: None,
            video: None,
            read: Box::new(|offset| {
                Box::pin(std::future::ready(Ok(b"abc"[offset as usize..].to_vec())))
            }),
        }
    }
    fn held_return(
        app: Signal<AppState>,
        dialog: Rc<RefCell<Dialog>>,
    ) -> futures_channel::oneshot::Sender<Option<selection::Selection>> {
        let (send, receive) = futures_channel::oneshot::channel::<Option<selection::Selection>>();
        let source = dialog.borrow().owner.as_ref().unwrap().source.clone();
        source.spawn(async move {
            let selection = receive.await.unwrap();
            let Some(owner) = dialog.borrow_mut().take() else {
                return;
            };
            let Some(selection) = selection else {
                owner.invalidate();
                return;
            };
            let metadata = selection.file.clone();
            super::super::super::begin_upload(
                app,
                owner,
                metadata,
                std::future::ready(Ok(Some(selection))),
            );
        });
        send
    }
    #[test]
    fn stale_async_dialog_return_starts_no_upload_and_cannot_mutate_chat_b_or_aba() {
        for field in ["chat", "project", "runtime", "principal"] {
            for aba in [false, true] {
                let (mut dom, mut app, wire) = setup();
                let dialog = Rc::new(RefCell::new(Dialog::default()));
                let send = dom.in_scope(ScopeId::APP, || {
                    assert!(dialog.borrow_mut().open(app));
                    held_return(app, dialog)
                });
                pump(&mut dom);
                app.with_mut(|state| navigate(state, field, aba));
                assert!(send.send(Some(selected())).is_ok());
                pump(&mut dom);
                assert!(wire.borrow().calls.is_empty(), "{field}, ABA={aba}");
                assert!(app.peek().chat.attachments.is_empty());
                assert_eq!(app.peek().attachment_state.pending, 0);
                assert_eq!(app.peek().chat.input, "newer chat draft");
                assert_eq!(app.peek().ui.notice.text(), Some("keep newer error"));
            }
        }
    }
    #[test]
    fn current_return_uploads_exact_bytes_without_overwriting_newer_ime_or_sending_chat() {
        let (mut dom, mut app, wire) = setup();
        let dialog = Rc::new(RefCell::new(Dialog::default()));
        let send = dom.in_scope(ScopeId::APP, || {
            assert!(dialog.borrow_mut().open(app));
            held_return(app, dialog)
        });
        pump(&mut dom);
        app.write().chat.input = "newer 雪🙂 e\u{301}\r\n\rliteral ▎|\n".into();
        app.write().chat.draft_activity.composition(true);
        let edit = app.peek().chat.draft_activity.edit.clone();
        assert!(send.send(Some(selected())).is_ok());
        pump(&mut dom);
        assert_eq!(wire.borrow().bytes, b"abc");
        assert_eq!(app.peek().chat.attachments.len(), 1);
        assert_eq!(
            app.peek().chat.input,
            "newer 雪🙂 e\u{301}\r\n\rliteral ▎|\n"
        );
        assert!(
            app.peek().chat.draft_activity.composing && app.peek().chat.draft_activity.edit != edit,
            "attachment custody is a draft edit, not replacement of the native composition"
        );
        assert!(wire
            .borrow()
            .calls
            .iter()
            .all(|(path, _)| path == "/api/auth/status" || path.starts_with("/api/attachments/")));
        assert_eq!(wire.borrow().calls.first().unwrap().0, "/api/auth/status");
        assert!(app.peek().chat.pending_submission.is_none());
    }
    #[cfg(feature = "server")]
    #[test]
    fn browser_paste_only_acquires_when_enabled_and_uses_the_draft_upload_once() {
        let (mut dom, app, wire) = setup();
        dom.in_scope(ScopeId::APP, || {
            super::super::super::paste_files::<std::iter::Once<_>>(app, false, || {
                panic!("disabled paste must not acquire files")
            });
            assert!(app.peek().chat.attachments.is_empty());
            super::super::super::paste_files(app, true, || Some(std::iter::once(selected())));
        });
        pump(&mut dom);
        assert_eq!(wire.borrow().bytes, b"abc");
        assert_eq!(app.peek().chat.attachments.len(), 1);
    }

    #[cfg(feature = "server")]
    #[test]
    fn browser_paste_read_does_not_attach_after_machine_switch() {
        let (mut dom, mut app, wire) = setup();
        let (send, receive) = futures_channel::oneshot::channel::<Vec<u8>>();
        let receive = RefCell::new(Some(receive));
        dom.in_scope(ScopeId::APP, || {
            super::super::super::paste_files(app, true, || {
                let mut file = selected();
                file.read = Box::new(move |_| {
                    let receive = receive.borrow_mut().take().unwrap();
                    Box::pin(async { Ok(receive.await.unwrap()) })
                });
                Some(std::iter::once(file))
            });
        });
        pump(&mut dom);
        assert!(wire
            .borrow()
            .calls
            .iter()
            .any(|(path, _)| path == "/api/attachments/start"));
        app.with_mut(|state| navigate(state, "runtime", false));
        let _ = send.send(b"abc".to_vec());
        pump(&mut dom);
        assert!(app.peek().chat.attachments.is_empty());
        assert_eq!(app.peek().chat.input, "newer chat draft");
        assert!(wire
            .borrow()
            .calls
            .iter()
            .all(|(path, _)| path != "/api/attachments/finish"));
    }

    #[test]
    fn original_root_disposal_cancels_its_held_picker_without_opening_a_replacement_upload() {
        let (mut dom, app, wire) = setup();
        let dialog = Rc::new(RefCell::new(Dialog::default()));
        let send = dom.in_scope(ScopeId::APP, || {
            assert!(dialog.borrow_mut().open(app));
            held_return(app, dialog)
        });
        pump(&mut dom);
        drop(dom);
        assert!(send.send(Some(selected())).is_err());
        assert!(wire.borrow().calls.is_empty());
    }
    #[test]
    fn cancellation_and_reopen_reject_old_return_then_valid_selection_uses_existing_upload_owner() {
        let (mut dom, app, wire) = setup();
        let old = Rc::new(RefCell::new(Dialog::default()));
        let old_send = dom.in_scope(ScopeId::APP, || {
            assert!(old.borrow_mut().open(app));
            held_return(app, old.clone())
        });
        pump(&mut dom);
        old.borrow_mut().cancel();
        let new = Rc::new(RefCell::new(Dialog::default()));
        let new_send = dom.in_scope(ScopeId::APP, || {
            assert!(new.borrow_mut().open(app));
            held_return(app, new)
        });
        assert!(old_send.send(Some(selected())).is_ok());
        pump(&mut dom);
        assert!(wire.borrow().calls.is_empty());
        assert!(new_send.send(Some(selected())).is_ok());
        pump(&mut dom);
        let wire = wire.borrow();
        assert_eq!(
            wire.calls
                .iter()
                .map(|call| call.0.as_str())
                .collect::<Vec<_>>(),
            [
                "/api/auth/status",
                "/api/attachments/start",
                "/api/attachments/append",
                "/api/attachments/finish",
            ]
        );
        let metadata = wire.metadata.as_ref().unwrap();
        assert_eq!(metadata.project_directory_id, "project-a");
        assert_eq!(metadata.chat_id, Some(7));
        assert_eq!(metadata.name, "spaces λ and 雪.txt");
        assert_eq!(wire.bytes, b"abc");
        assert_eq!(app.peek().chat.attachments.len(), 1);
        assert_eq!(app.peek().chat.input, "retain draft and IME");
        assert_eq!(app.peek().attachment_state.pending, 0);
    }
}
