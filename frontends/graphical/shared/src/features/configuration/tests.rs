use super::*;
use crate::primitives::controls::Div;
use std::{cell::RefCell, rc::Rc};
#[derive(Default)]
struct Control {
    app: Option<Signal<AppState>>,
    show: Option<Signal<bool>>,
    child: Option<ScopeId>,
}
impl PartialEq for Control {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
fn root(control: Rc<RefCell<Control>>) -> Element {
    let app = use_signal(|| {
        let mut app = AppState::default();
        app.configuration = Some(Configuration {
            revision: 1,
            ..Default::default()
        });
        app
    });
    let show = use_signal(|| true);
    let owner = dioxus::core::current_scope_id();
    use_context_provider(|| crate::features::session::Connection {
        endpoint: Err(ClientError::Offline),
        owner,
        run_observer: Default::default(),
    });
    use_hook(|| {
        let mut c = control.borrow_mut();
        c.app = Some(app);
        c.show = Some(show);
    });
    rsx! { if show() { Child { control } } }
}
#[component]
fn Child(control: Rc<RefCell<Control>>) -> Element {
    use_hook(|| control.borrow_mut().child = Some(dioxus::core::current_scope_id()));
    rsx! { Div { "Transient configuration editor" } }
}
fn machine_fixture(_: ()) -> Element {
    let app = use_signal(|| {
        let mut bootstrap = crate::features::bootstrap::AppBootstrap::default();
        bootstrap.configuration = Some(Configuration {
            revision: 3,
            machine_name: Some("Remote workstation".into()),
            ..Default::default()
        });
        bootstrap.into_app_state()
    });
    rsx! { MachineNameSettings { app } }
}

#[test]
fn machine_profile_displays_selected_daemon_configuration() {
    let mut dom = VirtualDom::new_with_props(machine_fixture, ());
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("Rename machine"), "{html}");
    assert!(html.contains("Remote workstation"), "{html}");
    assert!(!html.contains("settings-identity-editor"));
    assert!(!html.contains("Display name"));
}

#[test]
fn invalid_machine_name_is_rejected_before_spawning_a_save() {
    let control = Rc::new(RefCell::new(Control::default()));
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    let mut app = control.borrow().app.unwrap();
    app.write().machine_name = " ".into();
    dom.in_scope(control.borrow().child.unwrap(), || {
        drop(save_machine_name(app))
    });
    assert!(!app.peek().configuration_pending);
    assert!(app.peek().configuration_status.contains("1–64"));
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 1);
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
#[tokio::test]
async fn disposed_editor_does_not_abandon_save_or_erase_newer_composition() {
    use operations::tests::{mount, pump, Transport};
    let mut transport = Transport::new();
    transport.lost_ack = true;
    let (mut dom, control) = mount(transport.owner().await);
    let mut app = control.borrow().app.unwrap();
    app.write().machine_name = "submitted draft".into();
    app.write().chat.input = "separate composer draft".into();
    app.write().chat.attachment_uploads = 1;
    let release = transport.delay(kanto_contracts::configuration::operations::SUBMIT);
    dom.in_scope(control.borrow().child.unwrap(), || {
        drop(save_machine_name(app))
    });
    pump(&mut dom);
    assert_eq!(
        transport.submit_count(),
        1,
        "actual typed dispatch under genuine registered root"
    );
    app.write().machine_name = "newer composing draft".into();
    app.write().configuration_edit.composition(true);
    control.borrow().show.unwrap().set(false);
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(
        app.peek().configuration_pending,
        "lost ACK retains exact flight even after editor/receiver disposal"
    );
    assert_eq!(app.peek().machine_name, "newer composing draft");
    assert!(app.peek().configuration_edit.composing);
    dom.in_scope(ScopeId::APP, || reload(app));
    pump(&mut dom);
    assert!(
        !app.peek().configuration_pending,
        "only original matching status settles custody"
    );
    assert_eq!(transport.submit_count(), 1);
    assert_eq!(*transport.writes.borrow(), 1);
    assert_eq!(app.peek().machine_name, "newer composing draft");
    assert_eq!(app.peek().chat.input, "separate composer draft");
    assert_eq!(app.peek().chat.attachment_uploads, 1);
    assert_eq!(app.peek().configuration.as_ref().unwrap().revision, 5);
    control.borrow().show.unwrap().set(true);
    pump(&mut dom);
    assert_eq!(app.peek().machine_name, "newer composing draft");
}

#[test]
fn accepted_load_is_quiet_and_clears_the_previous_settings_error() {
    let mut state = AppState::default();
    state.configuration_status = "Could not load saved settings".into();
    state.settings.error = Some(state.configuration_status.clone());
    let saved = Configuration {
        revision: 4,
        machine_name: Some("Remote workstation".into()),
        ..Default::default()
    };
    accept_loaded(&mut state, saved.clone());
    assert!(state.configuration_status.is_empty());
    assert!(state.settings.error.is_none());
    assert_eq!(state.machine_name, "Remote workstation");
    assert_eq!(state.configuration.as_ref(), Some(&saved));
    assert_eq!(state.preferences, saved.preferences);
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
#[tokio::test]
async fn failed_internal_load_keeps_drafts_and_publishes_to_the_settings_error_owner() {
    use operations::tests::{mount, pump, Transport};
    let mut transport = Transport::new();
    transport.load_error = true;
    let (mut dom, control) = mount(transport.owner().await);
    let mut app = control.borrow().app.unwrap();
    app.write().machine_name = "Unsaved machine draft".into();
    app.write().chat.input = "Separate composer draft".into();
    let preferences = app.peek().preferences.clone();
    dom.in_scope(ScopeId::APP, || reload(app));
    assert!(app.peek().configuration_pending);
    assert!(app
        .peek()
        .configuration_status
        .contains("Loading machine configuration"));
    pump(&mut dom);
    assert!(transport
        .calls
        .borrow()
        .iter()
        .any(|path| path == "/api/app/configuration/load"));
    assert!(!app.peek().configuration_pending);
    let state = app.peek();
    let message = state.settings.error.as_deref().unwrap();
    assert!(message.contains("Could not load saved settings"));
    assert!(message.contains("Your edits were kept"));
    assert!(!message.contains("Reload"));
    assert_eq!(state.configuration_status, message);
    assert_eq!(state.machine_name, "Unsaved machine draft");
    assert_eq!(state.chat.input, "Separate composer draft");
    assert_eq!(state.preferences, preferences);
    assert_eq!(state.configuration.as_ref().unwrap().revision, 4);
}

fn actions_fixture((status, error, pending): (String, Option<String>, bool)) -> Element {
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.configuration = Some(Configuration {
            revision: 1,
            ..Default::default()
        });
        state.configuration_status = status;
        state.settings.error = error;
        state.configuration_pending = pending;
        state
    });
    rsx! { ConfigurationActions { app, agents: true } }
}

#[test]
fn explicit_form_actions_keep_save_and_unsaved_feedback_without_reload_or_duplicate_errors() {
    for (status, error, pending, visible) in [
        ("", None, false, false),
        ("Unsaved changes", None, false, true),
        ("Saving machine configuration…", None, true, true),
        (
            "Saving machine configuration…",
            Some("Previous save not confirmed".to_owned()),
            true,
            true,
        ),
        (
            "Save not confirmed",
            Some("Save not confirmed".to_owned()),
            false,
            false,
        ),
    ] {
        let mut dom =
            VirtualDom::new_with_props(actions_fixture, (status.to_owned(), error, pending));
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("Save configuration"));
        assert!(!html.contains("Reload saved"));
        assert_eq!(html.contains("role=\"status\""), visible, "{html}");
        if !status.is_empty() {
            assert_eq!(html.contains(status), visible, "{html}");
        }
    }
}

#[test]
fn runtime_saves_without_a_pending_notice_or_loaded_or_reload_rows() {
    fn fixture(pending: bool) -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            state.configuration = Some(Configuration {
                revision: 1,
                ..Default::default()
            });
            state.configuration_status = "Saved settings loaded".into();
            state.configuration_pending = pending;
            state
        });
        rsx! {
            crate::features::codemode::ToolCallingSettings { app }
            crate::features::compaction::CompactionSettings { app }
            ConfigurationPending { app }
        }
    }
    for pending in [false, true] {
        let mut dom = VirtualDom::new_with_props(fixture, pending);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(!html.contains("Saved settings loaded"));
        assert!(!html.contains("Reload saved"));
        assert_eq!(html.matches("role=\"status\"").count(), 0, "{html}");
        assert!(!html.contains("Updating machine settings"), "{html}");
        assert_eq!(
            html.matches(" disabled").count(),
            if pending { 2 } else { 0 },
            "{html}"
        );
    }
    // The assembled Settings feedback owner has its own rendered single-notice
    // and error-redaction regression; source spelling is not behavior proof.
}

#[test]
fn immediate_switches_keep_existing_load_pending_and_ime_guards() {
    let control = Rc::new(RefCell::new(Control::default()));
    let mut dom = VirtualDom::new_with_props(root, control.clone());
    dom.rebuild_in_place();
    let mut app = control.borrow().app.unwrap();
    for blocked in ["pending", "composing", "not loaded"] {
        app.write().configuration_pending = blocked == "pending";
        app.write().configuration_edit.composing = blocked == "composing";
        app.write().configuration = if blocked == "not loaded" {
            None
        } else {
            Some(Configuration {
                revision: 1,
                ..Default::default()
            })
        };
        let preferences = app.peek().preferences.clone();
        let edit = app.peek().configuration_edit.edit.clone();
        dom.in_scope(ScopeId::ROOT, || {
            set_codemode(app, kanto_contracts::configuration::Codemode::Only);
            set_compaction(app, kanto_contracts::configuration::CompactionMode::Kanto);
        });
        assert_eq!(app.peek().preferences, preferences, "{blocked}");
        assert_eq!(app.peek().configuration_edit.edit, edit, "{blocked}");
        assert_eq!(app.peek().configuration_pending, blocked == "pending");
    }
}
