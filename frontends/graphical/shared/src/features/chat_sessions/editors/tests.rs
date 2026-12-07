//! Production shell/composer mutation fixtures, not stand-in textarea markup.
//! These cannot establish physical browser Undo, IME, selection or frame pacing.
use super::*;
use dioxus::core::{AttributeValue, ElementId, Mutation, Mutations};
use std::collections::BTreeMap;

#[derive(Default)]
struct Probe {
    app: Option<Signal<AppState>>,
    active: Option<Signal<bool>>,
    viewport: Option<Signal<(f64, f64)>>,
    back: Option<crate::features::back::Back>,
    sends: Rc<Cell<usize>>,
}
fn root((phone, probe): (bool, Rc<RefCell<Probe>>)) -> Element {
    let relay = crate::features::authority_retirement::provide();
    crate::features::authority_retirement::provide_root_authority(&relay.capture());
    focus::provide();
    let back = crate::features::back::provide();
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            session_id: "b".repeat(64),
        });
        state.auth.principal_id = Some("owner".into());
        state.chat.input = "A: 雪 draft".into();
        state.projects.selected_id = Some("fixture-project".into());
        state
            .projects
            .registered
            .push(kanto_contracts::projects::ProjectDirectory {
                id: "fixture-project".into(),
                label: "Project".into(),
                path: "/fixture/not-opened".into(),
                record_id: Some(1),
            });
        state::synchronize(&mut state);
        state
    });
    let active = use_signal(|| true);
    let viewport = use_signal(move || (if phone { 390.0 } else { 1200.0 }, 844.0));
    use_context_provider(|| crate::Viewport(viewport.into()));
    use_context_provider(|| app);
    use_context_provider(|| crate::features::session::Connection {
        endpoint: Err(kanto_client::connection::ClientError::Unauthorized),
        owner: dioxus::core::current_scope_id(),
        run_observer: Default::default(),
    });
    crate::features::goal::provide(
        Err(kanto_client::connection::ClientError::Unauthorized),
        String::new(),
    );
    crate::features::conversations::transcript::provide(app);
    crate::platform::clipboard::provide();
    crate::features::chat_sessions::provide(app);
    crate::features::conversations::composer::access::provide();
    crate::features::workspace::provide(app);
    let sends = probe.borrow().sends.clone();
    use_hook(|| {
        let mut p = probe.borrow_mut();
        p.app = Some(app);
        p.active = Some(active);
        p.viewport = Some(viewport);
        p.back = Some(back);
    });
    rsx! {
        Div { class: "application-chat-surface", inert: (!active()).then_some(""), aria_hidden: (!active()).to_string(),
            crate::routes::RetainedShell { app, active: active(), compact: viewport().0 <= 768.0, has_messages: false,
                on_send: move |_| sends.set(sends.get() + 1), on_new_chat: |_| false, on_load_chat: |_| false,
                on_open_modal: |_| {}, on_close_sidebar: |_| {}, on_toggle_sidebar: |_| {} }
        }
        crate::features::workspace::OperationHost { app, suspended: !active(), phone: viewport().0 <= 768.0 }
    }
}

#[derive(Default)]
struct Receivers(BTreeMap<EditorOwner, ElementId>);
impl Receivers {
    fn observe(&mut self, mutations: Mutations) {
        let existing: Vec<_> = self.0.values().copied().collect();
        for mutation in mutations.edits {
            match mutation {
                Mutation::SetAttribute {
                    name: "data-message-editor-owner",
                    value: AttributeValue::Text(owner),
                    id,
                    ..
                } => {
                    let owner = owner.parse().unwrap();
                    if let Some(previous) = self.0.insert(owner, id) {
                        assert_eq!(previous, id, "native receiver was replaced");
                    }
                }
                Mutation::Remove { id } => {
                    assert!(
                        !existing.contains(&id),
                        "retained native editor was removed"
                    );
                }
                Mutation::RemoveEventListener { id, name } if name == "input" => {
                    assert!(
                        !existing.contains(&id),
                        "retained native editor listener was removed"
                    );
                }
                Mutation::NewEventListener { id, name } if name == "input" => {
                    assert!(
                        !existing.contains(&id),
                        "retained native editor listener was recreated"
                    );
                }
                _ => {}
            }
        }
    }
    fn receiver(&self, owner: EditorOwner) -> ElementId {
        self.0[&owner]
    }
}
fn settle(dom: &mut VirtualDom, receivers: &mut Receivers) {
    for _ in 0..16 {
        receivers.observe(dom.render_immediate_to_vec());
    }
}
fn mount(phone: bool) -> (VirtualDom, Rc<RefCell<Probe>>, Receivers) {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, (phone, probe.clone()));
    let mut receivers = Receivers::default();
    receivers.observe(dom.rebuild_to_vec());
    settle(&mut dom, &mut receivers);
    (dom, probe, receivers)
}
fn textarea_tag(dom: &VirtualDom, owner: EditorOwner) -> String {
    let html = dioxus::ssr::render(dom);
    html.split('>')
        .find(|tag| tag.contains(&format!("id=\"chat-message-editor-{owner}\"")))
        .unwrap()
        .into()
}

#[test]
fn recovered_multiline_text_reserves_rows_without_replacing_native_receiver() {
    for phone in [false, true] {
        let (mut dom, probe, mut receivers) = mount(phone);
        let mut app = probe.borrow().app.unwrap();
        let owner = super::super::active_owner(&app.peek()).unwrap();
        let receiver = receivers.receiver(owner);
        for (text, rows) in [
            ("café menu\nnaïve", 2),
            ("café menu\nnaïve\n", 3),
            ("one line", 1),
        ] {
            app.with_mut(|state| {
                state::edit(state, owner, text.into());
            });
            settle(&mut dom, &mut receivers);
            assert_eq!(app.peek().chat.input, text);
            assert!(
                textarea_tag(&dom, owner).contains(&format!("rows=\"{rows}\"")),
                "explicit draft lines must reserve fallback rows"
            );
            assert_eq!(receivers.receiver(owner), receiver);
        }
    }
}

#[test]
fn actual_platform_composers_retain_a_b_a_and_accepted_draft_receivers() {
    for phone in [false, true] {
        let (mut dom, probe, mut receivers) = mount(phone);
        let mut app = probe.borrow().app.unwrap();
        let owner_a = super::super::active_owner(&app.peek()).unwrap();
        let native_a = receivers.receiver(owner_a);
        let original_edit = app.peek().chat.draft_activity.edit.clone();
        app.with_mut(|s| {
            assert!(state::activate(s, 7).unwrap());
            s.chat.input = "B draft".into();
        });
        settle(&mut dom, &mut receivers);
        let owner_b = super::super::active_owner(&app.peek()).unwrap();
        assert_ne!(owner_a, owner_b);
        assert_ne!(native_a, receivers.receiver(owner_b));
        let html = dioxus::ssr::render(&dom);
        let hidden = html
            .split('>')
            .find(|tag| tag.contains("class=\"chat-message-editor-owner\""))
            .unwrap();
        assert!(
            hidden.contains("hidden")
                && hidden.contains("inert")
                && hidden.contains("aria-hidden=\"true\""),
            "{hidden}"
        );
        assert!(textarea_tag(&dom, owner_a).contains("tabindex=\"-1\""));
        app.with_mut(|s| {
            assert!(state::activate(s, 0).unwrap());
        });
        let mutations = dom.render_immediate_to_vec();
        assert!(
            mutations.edits.iter().any(|mutation| matches!(
                mutation,
                Mutation::SetAttribute {
                    name: "inert",
                    value: AttributeValue::None,
                    ..
                }
            )),
            "reactivating the retained editor must remove inert, not set inert=false"
        );
        receivers.observe(mutations);
        settle(&mut dom, &mut receivers);
        assert_eq!(app.peek().chat.input, "A: 雪 draft");
        assert_eq!(app.peek().chat.draft_activity.edit, original_edit);
        let ticket = crate::features::draft::Edit::default();
        app.write().chat.pending_submission = Some(ticket.clone());
        let send = super::super::pending_send::Send {
            source: dom.in_scope(dioxus::core::ScopeId::ROOT, || {
                crate::features::run_view::capture(app)
            }),
            owner: owner_a,
            ticket,
            edit: original_edit.clone(),
            epoch: app.peek().chat.attachment_epoch,
            retained: crate::features::run_view::RetainedSubmission {
                binding: app.peek().auth.owner_identity(),
                chat_id: 0,
                project_directory_id: app.peek().projects.selected_id.clone(),
                prompt: app.peek().chat.input.clone(),
                attachments: app.peek().chat.attachments.clone(),
            },
            composer: None,
            clears: true,
            old_workspace: None,
            project_view: app.peek().ui.project_selection_view.clone(),
            pinned_project: None,
        };
        let admission = kanto_contracts::runs::submissions::ComposerAdmission {
            receipt: kanto_contracts::runs::submissions::ComposerSubmissionReceipt {
                reference: kanto_contracts::runs::submissions::ComposerSubmissionReference {
                    runtime_id: "a".repeat(32),
                    nonce: "mounted-original-nonce-108".into(),
                },
                run: kanto_contracts::runs::StartedAgentRun {
                    run_id: "accepted-fixture-run".into(),
                    chat_id: 11,
                    title: "Accepted".into(),
                },
                user_message_id: 12,
                accepted_at: 42,
                draft: kanto_contracts::runs::submissions::ComposerDraftDisposition::Consumed {
                    chat_id: 0,
                    submitted_revision: 4,
                    resulting_revision: 5,
                },
            },
            startup: kanto_contracts::runs::submissions::ComposerStartup::BoundaryReturned,
        };
        app.with_mut(|s| assert!(state::finish_send(s, &send, &admission)));
        assert!(
            app.peek().chat.input.is_empty(),
            "Only the matched ORIGINAL draft was consumed"
        );
        settle(&mut dom, &mut receivers);
        assert_eq!(super::super::active_owner(&app.peek()), Some(owner_a));
        assert_eq!(receivers.receiver(owner_a), native_a);
        assert_eq!(dioxus::ssr::render(&dom).matches("<textarea").count(), 2);
        // A fresh unsent owner must not inherit the admitted owner's DOM/Undo.
        app.with_mut(|s| {
            state::activate(s, 0).unwrap();
        });
        settle(&mut dom, &mut receivers);
        let fresh = super::super::active_owner(&app.peek()).unwrap();
        assert_ne!(fresh, owner_a);
        assert_ne!(receivers.receiver(fresh), native_a);
        assert!(app.peek().chat.input.is_empty());
    }
}

#[test]
fn settings_workspace_loading_and_breakpoints_keep_actual_native_receivers() {
    for phone in [false, true] {
        let (mut dom, probe, mut receivers) = mount(phone);
        let mut app = probe.borrow().app.unwrap();
        let mut active = probe.borrow().active.unwrap();
        let mut viewport = probe.borrow().viewport.unwrap();
        let owner = super::super::active_owner(&app.peek()).unwrap();
        let native = receivers.receiver(owner);
        let scope = crate::features::workspace::Scope::capture(&app.peek()).unwrap();
        for (width, shown, workspace, loading) in [
            (390.0, true, false, false),
            (390.0, false, false, false),
            (390.0, true, true, false),
            (1200.0, true, true, false),
            (1200.0, false, false, true),
            (1200.0, true, false, false),
        ] {
            active.set(shown);
            viewport.set((width, 844.0));
            app.with_mut(|s| {
                s.chat.loading_chat = loading;
                if crate::features::workspace::is_open(s) != workspace {
                    s.workspace.toggle(scope.clone());
                }
            });
            settle(&mut dom, &mut receivers);
            assert_eq!(receivers.receiver(owner), native);
            assert_eq!(dioxus::ssr::render(&dom).matches("<textarea").count(), 1);
            assert_eq!(app.peek().chat.input, "A: 雪 draft");
        }
    }
}

#[test]
fn a_new_principal_never_mirrors_its_draft_into_the_old_receiver() {
    let (mut dom, probe, mut receivers) = mount(false);
    let mut app = probe.borrow().app.unwrap();
    let old = super::super::active_owner(&app.peek()).unwrap();
    app.with_mut(|s| {
        s.auth.binding.as_mut().unwrap().principal_id = "other".into();
        state::synchronize(s);
        s.chat.input = "private other-principal text".into();
    });
    settle(&mut dom, &mut receivers);
    let new = super::super::active_owner(&app.peek()).unwrap();
    assert_ne!(old, new);
    let old_tag = textarea_tag(&dom, old);
    assert!(!old_tag.contains("private other-principal"));
    assert!(old_tag.contains("tabindex=\"-1\""));
    assert_eq!(
        app.peek()
            .chat_sessions
            .editor(old, &app.peek().chat)
            .unwrap()
            .0,
        "A: 雪 draft"
    );
}
