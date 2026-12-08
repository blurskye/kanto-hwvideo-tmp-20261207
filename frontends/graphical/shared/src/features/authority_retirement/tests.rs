//! Real VirtualDom ancestor/descendant ownership and physical Permit fixtures.
//! No OS API, protected device record, provider, connector or canonical data.
use super::*;
use crate::{
    features::{bootstrap::AppBootstrap, notifications, run_view},
    platform::notifications::Permit,
};
use kanto_contracts::identity::SessionBinding;

#[derive(Clone)]
struct Mounted {
    app: Signal<AppState>,
    device: DeviceExperience,
    notifications: Notifications,
    registration: Registration,
    source: run_view::Source,
    authority: RootAuthority,
}
#[derive(Default)]
struct Probe {
    relay: Option<Relay>,
    ancestor: Option<ScopeId>,
    label: Option<Signal<String>>,
    epoch: Option<Signal<Epoch>>,
    show: Option<Signal<bool>>,
    current: Option<Mounted>,
}
impl PartialEq for Probe {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
fn state(label: &str) -> AppState {
    let mut state = AppState::default();
    state.auth.principal_id = Some("owner".into());
    state.auth.binding = Some(SessionBinding {
        runtime_id: if label == "a" { "a" } else { "c" }.repeat(32),
        principal_id: "owner".into(),
        session_id: "b".repeat(64),
    });
    state
}
fn ancestor((probe, guard, duplicate_reader): (Rc<RefCell<Probe>>, bool, bool)) -> Element {
    let relay = provide();
    let label = use_signal(|| "a".to_owned());
    let epoch = use_signal(|| relay.capture());
    let show = use_signal(|| true);
    use_hook(|| {
        let mut p = probe.borrow_mut();
        p.relay = Some(relay);
        p.ancestor = Some(dioxus::core::current_scope_id());
        p.label = Some(label);
        p.epoch = Some(epoch);
        p.show = Some(show);
    });
    rsx! { if show() { MountedRoot { key: "{label}", label: label(), epoch: epoch(), probe, guard, duplicate_reader } } }
}
#[component]
fn MountedRoot(
    label: String,
    epoch: Epoch,
    probe: Rc<RefCell<Probe>>,
    guard: bool,
    duplicate_reader: bool,
) -> Element {
    let paired = try_consume_context::<crate::features::session::VerifiedPairedOwner>();
    let paired_mount = paired.is_some();
    let app = use_signal(|| {
        let mut state = state(&label);
        if let Some(owner) = paired {
            state.auth.set_paired_owner(owner);
            crate::features::chat_sessions::state::synchronize(&mut state);
        }
        state
    });
    let authority = provide_root_authority(&epoch);
    use_context_provider(|| app);
    let notifications = notifications::retained_state_for_test();
    // cfg on this test module excludes native file-backed stores. This is the
    // ACTUAL device owner and real retained permit vector, not a shadow owner.
    let device = crate::features::device_preferences::provide(app);
    crate::features::conversations::composer::access::provide();
    if guard {
        workspace::provide(app);
    }
    if paired_mount || duplicate_reader {
        notifications::follow(app, device);
        if duplicate_reader {
            notifications::follow(app, device);
        }
    }
    let registration = register(&epoch, app, notifications.clone(), device)
        .expect("current actual root registration");
    use_hook(move || {
        probe.borrow_mut().current = Some(Mounted {
            app,
            device,
            source: run_view::capture(app),
            notifications,
            registration,
            authority,
        });
    });
    rsx! { p { "Mounted root {label}" } }
}
fn mount(guard: bool, duplicate_reader: bool) -> (VirtualDom, Rc<RefCell<Probe>>, Mounted, Relay) {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(ancestor, (probe.clone(), guard, duplicate_reader));
    dom.rebuild_in_place();
    let mounted = probe.borrow().current.clone().unwrap();
    let relay = probe.borrow().relay.clone().unwrap();
    (dom, probe, mounted, relay)
}
fn permits(dom: &VirtualDom, mounted: &Mounted) -> (Permit, Permit) {
    dom.in_scope(mounted.source.connection.owner, || {
        let mut device = mounted.device;
        device.ready.set(true); // controlled loaded-choice fixture, no store
        mounted
            .notifications
            .begin(run_view::capture(mounted.app), 7);
        (
            mounted.notifications.held_permit_for_test().unwrap(),
            device.effect_permit().unwrap(),
        )
    })
}
fn replace(
    dom: &mut VirtualDom,
    probe: &Rc<RefCell<Probe>>,
    relay: &Relay,
    label: &str,
) -> Mounted {
    let next = relay.retire(&relay.capture()).unwrap();
    let mut epoch = probe.borrow().epoch.unwrap();
    let mut selected = probe.borrow().label.unwrap();
    epoch.set(next);
    selected.set(label.into());
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    probe.borrow().current.clone().unwrap()
}

#[test]
fn actual_ancestor_cannot_consume_descendants_but_relay_retires_both_physical_owners_before_binding_mutation(
) {
    let (dom, probe, mut mounted, relay) = mount(true, false);
    let (notification, device) = permits(&dom, &mounted);
    assert!(mounted.source.root_current());
    assert!(mounted.source.runtime_current());
    let binding = mounted.app.peek().auth.binding.clone();
    let auth_epoch = mounted.app.peek().auth.selection_epoch.clone();
    dom.in_scope(probe.borrow().ancestor.unwrap(), || {
        assert!(try_consume_context::<Notifications>().is_none());
        assert!(try_consume_context::<DeviceExperience>().is_none());
        let next = relay.retire(&relay.capture()).unwrap();
        assert!(!notification.current());
        assert!(!device.current());
        assert_eq!(
            mounted.app.peek().auth.binding,
            binding,
            "physical permits retire BEFORE identity replacement"
        );
        assert_ne!(mounted.app.peek().auth.selection_epoch, auth_epoch);
        assert!(next.current());
        assert!(
            !mounted.authority.current(),
            "new leaf effects retain the original root fence, not a recaptured grant"
        );
        let mut device_owner = mounted.device;
        device_owner.ready.set(true); // a late saved-choice read is not root recovery
        assert!(
            device_owner.effect_permit().is_none(),
            "retirement denies NEW physical permits too"
        );
        assert!(
            !run_view::capture(mounted.app).root_current(),
            "a fresh leaf capture cannot bless a retired root"
        );
        assert!(
            mounted.source.authority_current(),
            "original receipt reconciliation is not a new-send grant"
        );
        mounted.app.write().auth.binding = None;
    });
    assert!(!mounted.source.runtime_current());
}

#[test]
fn blocked_retirement_preserves_exact_unicode_crlf_ime_and_all_authority_and_permits_without_effect_tick(
) {
    let (dom, _probe, mut mounted, relay) = mount(true, false);
    let (notification, device) = permits(&dom, &mounted);
    mounted.app.write().chat.input = "Ω\r\n你好\n\n".into();
    mounted.app.write().chat.draft_activity.composition(true);
    mounted.app.write().chat.attachment_uploads = 1;
    let before = mounted.app.peek().clone();
    let captured = relay.capture();
    assert!(matches!(
        relay.retire(&captured),
        Err(Refusal::RetainedCustody)
    ));
    assert!(captured.current());
    assert!(notification.current());
    assert!(device.current());
    assert!(*mounted.app.peek() == before);
    assert_eq!(mounted.app.peek().chat.input, "Ω\r\n你好\n\n");
    assert_eq!(
        mounted.app.peek().chat.draft_activity,
        before.chat.draft_activity
    );
    assert_eq!(mounted.app.peek().preferences, before.preferences);
}

#[test]
fn registered_root_without_actual_guard_fails_closed() {
    let (dom, _probe, mounted, relay) = mount(false, false);
    let (notification, device) = permits(&dom, &mounted);
    let captured = relay.capture();
    assert!(matches!(
        relay.retire(&captured),
        Err(Refusal::MissingGuard)
    ));
    assert!(captured.current());
    assert!(notification.current());
    assert!(device.current());
}

#[test]
fn failed_or_unknown_logout_retains_custody_and_cannot_rearm_from_error_or_baseline_or_equal_labels(
) {
    for failure in ["rejected", "outcome unknown"] {
        let (mut dom, probe, mut mounted, relay) = mount(true, false);
        let (notification, device) = permits(&dom, &mounted);
        let pending = dom.in_scope(probe.borrow().ancestor.unwrap(), || {
            relay.retire(&relay.capture()).unwrap()
        });
        let (finish, wait) = futures_channel::oneshot::channel::<Result<(), String>>();
        let source = pending.clone();
        let notifications = mounted.notifications.clone();
        dom.in_scope(probe.borrow().ancestor.unwrap(), || {
            spawn(async move {
                let result = wait.await.unwrap();
                assert!(result.is_err());
                assert!(source.current());
                notifications.resubscribe(); // production button cannot clear retirement
            })
        });
        dom.render_immediate_to_vec();
        // New edits while the ACK is pending remain on their original owner.
        mounted.app.write().chat.input = "Ω\r\n你好\n\n".into();
        mounted.app.write().chat.draft_activity.composition(true);
        let preserved = mounted.app.peek().clone();
        finish.send(Err(failure.into())).unwrap();
        for _ in 0..4 {
            dom.render_immediate_to_vec();
        }
        assert!(!notification.current());
        assert!(!device.current());
        assert!(*mounted.app.peek() == preserved);
        mounted.notifications.begin(
            dom.in_scope(mounted.source.connection.owner, || {
                run_view::capture(mounted.app)
            }),
            8,
        );
        assert!(!mounted.notifications.feed_current());
        assert!(
            matches!(relay.check(&pending), Err(Refusal::RetainedCustody)),
            "the ORIGINAL guard survives an error"
        );
    }
}

#[test]
fn unmounted_old_registration_and_late_publish_cannot_retire_newer_root_including_a_b_a() {
    let (mut dom, probe, first, relay) = mount(true, false);
    let first_epoch = relay.capture();
    let first_registration = first.registration.clone();
    let (old_notification, old_device) = permits(&dom, &first);
    let second = replace(&mut dom, &probe, &relay, "b");
    assert!(!old_notification.current());
    assert!(!old_device.current());
    let third = replace(&mut dom, &probe, &relay, "a");
    let current_epoch = relay.capture();
    let (current_notification, current_device) = permits(&dom, &third);
    assert!(!first_epoch.current());
    assert!(current_epoch.current());
    assert_eq!(
        first.app.try_peek().is_ok(),
        false,
        "outgoing scope really unmounted"
    );
    assert!(matches!(
        first_registration.publish(&current_epoch),
        Err(Refusal::Stale)
    ));
    first_registration.dispose();
    second.registration.dispose();
    assert!(current_epoch.current());
    assert!(current_notification.current());
    assert!(current_device.current());
    assert!(relay.check(&current_epoch).is_ok());
}

#[test]
fn stale_publication_for_same_retained_scope_cannot_retire_its_newer_registered_generation() {
    let (mut dom, probe, mounted, relay) = mount(true, false);
    let old = relay.capture();
    let next = relay.retire(&old).unwrap();
    probe.borrow().epoch.unwrap().set(next.clone());
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    assert!(mounted.authority.current());
    let mut device = mounted.device;
    device.ready.set(true);
    let held = device.effect_permit().unwrap();
    assert!(matches!(
        mounted.registration.publish(&old),
        Err(Refusal::Stale)
    ));
    assert!(next.current());
    assert!(held.current());
    assert!(mounted.authority.current());
}

#[test]
fn unexpected_root_unmount_revokes_held_permits_and_invalidates_captured_callbacks_even_with_retained_clones(
) {
    let (mut dom, probe, mounted, relay) = mount(true, false);
    let captured = relay.capture();
    let (notification, device) = permits(&dom, &mounted);
    let held = mounted.registration.clone();
    probe.borrow().show.unwrap().set(false);
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    assert!(!notification.current());
    assert!(!device.current());
    assert!(!captured.current());
    assert!(matches!(
        held.publish(&relay.capture()),
        Err(Refusal::Stale)
    ));
    drop(dom);
    assert!(!relay.capture().current());
}

#[test]
fn stale_verified_bootstrap_after_selection_aba_cannot_change_current_root_or_revive_old_source() {
    let (mut dom, probe, first, relay) = mount(true, false);
    let captured = relay.capture();
    let reply = AppBootstrap {
        principal_id: Some("owner".into()),
        binding: first.app.peek().auth.binding.clone(),
        username: Some("late old reply".into()),
        ..Default::default()
    };
    replace(&mut dom, &probe, &relay, "b");
    let current = replace(&mut dom, &probe, &relay, "a");
    let before = current.app.peek().clone();
    assert!(matches!(
        bootstrap::apply(current.app, &before, reply, &captured),
        Err(Refusal::Stale)
    ));
    assert!(*current.app.peek() == before);
    assert!(relay.capture().current());
}

#[test]
fn unchanged_verified_metadata_preserves_callback_generation_and_mounted_settings_drafts() {
    let (dom, _probe, mut mounted, relay) = mount(true, false);
    let captured = relay.capture();
    let (notification, device) = permits(&dom, &mounted);
    let initial = mounted.app.peek().clone();
    mounted.app.write().chat.input = "Ω\r\n你好\n\n".into();
    mounted.app.write().chat.draft_activity.composition(true);
    mounted.app.write().ui.active_modal = Some(crate::models::ModalView::Settings);
    let before = mounted.app.peek().clone();
    let reply = AppBootstrap {
        principal_id: before.auth.principal_id.clone(),
        binding: before.auth.binding.clone(),
        username: Some("Verified display name".into()),
        ..Default::default()
    };
    let result = bootstrap::apply(mounted.app, &initial, reply, &captured).unwrap();
    assert!(result == captured);
    assert!(captured.current());
    assert!(mounted.source.runtime_current());
    assert!(notification.current());
    assert!(device.current());
    assert!(mounted.app.peek().chat == before.chat);
    assert!(mounted.app.peek().ui == before.ui);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn first_saved_model_preserves_paired_root_recovered_editor_and_one_notification_reader() {
    use crate::features::session::{fixtures, verify_paired_owner};
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "owner")));
    let session = fixtures::session(
        fixtures::endpoint(status, Default::default()),
        &runtime,
        "owner",
    );
    let verified = verify_paired_owner(session.clone()).await.unwrap();
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(ancestor, (probe.clone(), true, false));
    dom.provide_root_context(verified.clone());
    dom.rebuild_in_place();
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    let mut mounted = probe.borrow().current.clone().unwrap();
    let relay = probe.borrow().relay.clone().unwrap();
    let captured = relay.capture();
    let initial = mounted.app.peek().clone();
    let editor = crate::features::chat_sessions::active_owner(&initial).unwrap();
    mounted.app.with_mut(|state| {
        // The same reducer used by private text recovery, after the root mounted.
        crate::features::chat_sessions::state::edit(state, editor, "未送信 👩‍💻\r\n draft \n".into());
        state
            .chat
            .attachments
            .push(kanto_contracts::attachments::StoredAttachment {
                id: "owned-file".into(),
                name: "notes.txt".into(),
                content_type: "text/plain".into(),
                size: 12,
            });
        state.chat.attachment_uploads = 1;
        state.chat.submission_notice = Some("Protected device record operation failed".into());
    });
    let before = mounted.app.peek().clone();
    assert!(matches!(
        relay.retire(&captured),
        Err(Refusal::RetainedCustody)
    ));
    assert_eq!(mounted.notifications.reader_starts_for_test(), 1);
    let reply = crate::features::bootstrap::saved_model_bootstrap_fixture();
    let current = bootstrap::apply(mounted.app, &initial, reply, &captured).unwrap();
    assert!(current == captured && current.current());
    assert!(mounted.authority.current() && mounted.source.root_current());
    assert!(mounted.source.authority_current());
    assert!(
        !mounted.source.runtime_current(),
        "placeholder model callbacks are fenced"
    );
    let after = mounted.app.peek();
    assert!(after.chat == before.chat);
    assert!(after.chat_sessions == before.chat_sessions);
    assert!(after.auth.paired_owner.as_ref() == Some(&verified));
    assert!(after
        .auth
        .paired_owner
        .as_ref()
        .unwrap()
        .matches_session(&session));
    assert_eq!(after.effective_provider(), "custom");
    assert_eq!(after.effective_model(), "kqa-echo-model");
    assert_eq!(
        after.auth.active_account_id.as_deref(),
        Some("kqa-loopback")
    );
    drop(after);
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    assert_eq!(mounted.notifications.reader_starts_for_test(), 1);
    assert!(matches!(
        relay.retire(&captured),
        Err(Refusal::RetainedCustody)
    ));
}

#[test]
fn actual_binding_change_is_guarded_and_retires_physical_permits_before_source_publication() {
    let (dom, _probe, mut mounted, relay) = mount(true, false);
    let captured = relay.capture();
    let (notification, device) = permits(&dom, &mounted);
    let initial = mounted.app.peek().clone();
    let mut binding = initial.auth.binding.clone().unwrap();
    binding.session_id = "d".repeat(64);
    let reply = AppBootstrap {
        principal_id: initial.auth.principal_id.clone(),
        binding: Some(binding.clone()),
        ..Default::default()
    };
    mounted.app.write().chat.input = "new edit".into();
    let preserved = mounted.app.peek().clone();
    assert!(matches!(
        bootstrap::apply(mounted.app, &initial, reply.clone(), &captured),
        Err(Refusal::RetainedCustody)
    ));
    assert!(*mounted.app.peek() == preserved);
    assert!(notification.current());
    assert!(device.current());
    mounted.app.write().chat.input.clear();
    let current = bootstrap::apply(mounted.app, &initial, reply, &captured).unwrap();
    assert!(!notification.current());
    assert!(!device.current());
    assert!(!captured.current());
    assert!(current.current());
    assert_eq!(mounted.app.peek().auth.binding, Some(binding));
    assert!(!mounted.source.runtime_current());
}

#[test]
fn duplicate_follow_is_refused_and_navigation_rerenders_keep_one_existing_reader() {
    let (mut dom, probe, mut mounted, _relay) = mount(true, true);
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    assert_eq!(mounted.notifications.reader_starts_for_test(), 1);
    assert!(mounted
        .notifications
        .error
        .peek()
        .as_ref()
        .is_some_and(|error| error.contains("already open")));
    mounted.app.write().ui.active_modal = Some(crate::models::ModalView::Settings);
    mounted.app.write().ui.active_modal = None;
    for _ in 0..4 {
        dom.render_immediate_to_vec();
    }
    assert_eq!(mounted.notifications.reader_starts_for_test(), 1);
    probe.borrow().show.unwrap().set(false);
    dom.render_immediate_to_vec();
    assert!(mounted.notifications.held_permit_for_test().is_none());
}

#[test]
fn bootstrap_scope_rejects_another_runtime_principal_and_cookie_fabrication_for_paired_transport() {
    let context = kanto_client::connection::ResourceContext {
        runtime_id: "a".repeat(32),
        principal_id: "owner".into(),
        project_directory_id: None,
    };
    let mut bootstrap = AppBootstrap {
        principal_id: Some("owner".into()),
        ..Default::default()
    };
    assert!(bootstrap::matches(&bootstrap, &context, false));
    assert!(!bootstrap::matches(&bootstrap, &context, true));
    bootstrap.binding = state("a").auth.binding;
    assert!(bootstrap::matches(&bootstrap, &context, true));
    assert!(!bootstrap::matches(&bootstrap, &context, false));
    bootstrap.binding.as_mut().unwrap().runtime_id = "c".repeat(32);
    assert!(!bootstrap::matches(&bootstrap, &context, true));
    bootstrap.principal_id = Some("other".into());
    assert!(!bootstrap::matches(&bootstrap, &context, true));
}
