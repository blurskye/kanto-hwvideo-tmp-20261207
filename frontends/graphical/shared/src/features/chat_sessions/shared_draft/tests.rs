//! Pure concurrency/source reducers plus mounted production textarea mutations.
//! These are fixtures, not physical browser IME/Undo or transport acceptance.
use super::*;
use kanto_contracts::identity::SessionBinding;

fn binding(principal: &str) -> SessionBinding {
    SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: principal.into(),
        session_id: "b".repeat(64),
    }
}
fn token(chat: usize) -> Token {
    Token {
        owner: 1,
        key: Key {
            runtime: "a".repeat(32),
            principal: "alice".into(),
            chat,
        },
        binding: binding("alice").into(),
        generation: Edit::default(),
    }
}
fn local(text: &str) -> Local {
    Local {
        text: text.into(),
        edit: Edit::default(),
        composing: false,
        blocked: false,
    }
}
fn snapshot(chat: i64, revision: u64, text: &str) -> ComposerDraft {
    ComposerDraft {
        chat_id: chat,
        revision,
        text: text.into(),
    }
}
fn loaded(text: &str) -> Slot {
    let mut slot = Slot::new(token(7), local(text));
    slot.receive(snapshot(7, 4, text)).unwrap();
    slot.dirty = false;
    slot
}
fn edit(slot: &mut Slot, text: &str) {
    slot.observe(local(text));
}
fn due(slot: &mut Slot) {
    for _ in 0..DEBOUNCE_TICKS {
        slot.tick();
    }
}

#[test]
fn clean_large_slots_need_no_write_or_hydration_work() {
    let slots: Vec<_> = (0..32).map(|_| loaded(&"x".repeat(256 * 1024))).collect();
    for slot in &slots {
        assert!(!slot.can_write());
        assert!(slot.hydration.is_none());
        assert!(!slot.dirty);
    }
}

#[test]
fn initial_empty_cannot_publish_a_clear_before_canonical_hydration() {
    let mut slot = Slot::new(token(0), local(""));
    due(&mut slot);
    assert!(slot.begin_write().is_none());
    slot.receive(snapshot(0, 3, " \r\n雪🙂\n")).unwrap();
    assert_eq!(slot.hydration.as_ref().unwrap().text, " \r\n雪🙂\n");
    assert!(slot.begin_write().is_none());
    assert_eq!(
        slot.local.text, "",
        "only the guarded native adapter applies hydration"
    );
}
#[test]
fn typing_while_loading_keeps_all_bytes_and_saves_over_the_latest_revision() {
    let exact = " \t\r\n雪 e\u{301} 👩‍💻\0\r\n";
    let mut slot = Slot::new(token(0), local(""));
    edit(&mut slot, exact);
    slot.receive(snapshot(0, 8, "")).unwrap();
    assert!(slot.hydration.is_none());
    due(&mut slot);
    let write = slot.begin_write().unwrap();
    assert_eq!(write.request.text, exact);
    assert_eq!(write.request.expected_revision, 8);
    let mut divergent = Slot::new(token(0), local(""));
    edit(&mut divergent, exact);
    divergent
        .receive(snapshot(0, 8, "other connected session"))
        .unwrap();
    assert!(divergent.hydration.is_none());
    due(&mut divergent);
    let write = divergent.begin_write().unwrap();
    assert_eq!(write.request.expected_revision, 8);
    assert_eq!(write.request.text, exact);
    assert_eq!(divergent.local.text, exact);
}
#[test]
fn unsaved_buffer_uses_the_latest_saved_revision() {
    let mut slot = Slot::new(token(0), local("typed draft"));
    slot.receive(snapshot(0, 9, "")).unwrap();
    due(&mut slot);
    let write = slot.begin_write().unwrap();
    assert_eq!(write.request.expected_revision, 9);
    assert_eq!(write.request.text, "typed draft");
}
#[test]
fn debounce_is_reset_by_text_not_background_observation_and_has_one_writer() {
    let mut slot = loaded("base");
    edit(&mut slot, "A");
    for _ in 0..2 {
        slot.tick();
        slot.observe(slot.local.clone());
        assert!(slot.begin_write().is_none());
    }
    edit(&mut slot, "AB");
    for _ in 0..2 {
        slot.tick();
        assert!(slot.begin_write().is_none());
    }
    slot.tick();
    let write = slot.begin_write().unwrap();
    assert_eq!(write.request.text, "AB");
    assert!(slot.begin_write().is_none());
}
#[test]
fn delayed_matching_ack_does_not_clear_newer_edits_or_rebase_on_old_cas() {
    let mut slot = loaded("base");
    edit(&mut slot, "A\r\n");
    due(&mut slot);
    let write = slot.begin_write().unwrap();
    edit(&mut slot, "AB🙂\r\n");
    let newer = slot.local.edit.clone();
    slot.acknowledge(&write, snapshot(7, 5, "A\r\n")).unwrap();
    assert!(slot.dirty);
    assert_eq!(slot.local.edit, newer);
    assert_eq!(slot.local.text, "AB🙂\r\n");
    due(&mut slot);
    let next = slot.begin_write().unwrap();
    assert_eq!(next.request.expected_revision, 5);
    assert_eq!(next.request.text, "AB🙂\r\n");
}
#[test]
fn equal_bytes_after_new_native_edit_do_not_reuse_ack_identity() {
    let mut slot = loaded("base");
    edit(&mut slot, "A");
    due(&mut slot);
    let write = slot.begin_write().unwrap();
    edit(&mut slot, "A");
    slot.acknowledge(&write, snapshot(7, 5, "A")).unwrap();
    assert!(
        slot.dirty,
        "equal text does not acknowledge a newer input identity"
    );
}
#[test]
fn clean_live_update_and_empty_tombstone_are_full_snapshots_not_appended_text() {
    let mut slot = loaded("old");
    slot.receive(snapshot(7, 5, " \r\nnew界🙂\n")).unwrap();
    assert_eq!(slot.hydration.as_ref().unwrap().text, " \r\nnew界🙂\n");
    slot.local = local(" \r\nnew界🙂\n");
    slot.hydration = None;
    slot.receive(snapshot(7, 6, "")).unwrap();
    assert_eq!(slot.hydration.as_ref().unwrap().text, "");
    assert!(!slot.dirty);
    assert!(slot.begin_write().is_none());
}
#[test]
fn simultaneous_edits_save_the_latest_local_text_without_a_conflict_prompt() {
    let mut slot = loaded("base");
    edit(&mut slot, "local\r\n雪\n");
    slot.receive(snapshot(7, 5, "remote\r\n🙂\n")).unwrap();
    assert!(slot.hydration.is_none());
    due(&mut slot);
    let write = slot.begin_write().unwrap();
    assert_eq!(write.request.expected_revision, 5);
    assert_eq!(write.request.text, "local\r\n雪\n");
    assert_eq!(slot.canonical.as_ref().unwrap().text, "remote\r\n🙂\n");
    assert_eq!(slot.local.text, "local\r\n雪\n");
}
#[test]
fn a_save_conflict_reloads_and_retries_the_latest_edit() {
    let mut slot = loaded("base");
    edit(&mut slot, "first edit");
    due(&mut slot);
    let write = slot.begin_write().unwrap();
    edit(&mut slot, "latest edit");
    slot.failed(&write, ClientError::Conflict);
    assert!(slot.begin_write().is_none());
    slot.receive(snapshot(7, 5, "other window")).unwrap();
    due(&mut slot);
    let retry = slot.begin_write().unwrap();
    assert_eq!(retry.request.expected_revision, 5);
    assert_eq!(retry.request.text, "latest edit");
    slot.acknowledge(&retry, snapshot(7, 6, "latest edit"))
        .unwrap();
    assert!(!slot.dirty);
    assert_eq!(slot.canonical.unwrap().text, "latest edit");
}

#[test]
fn newer_stream_branch_beating_an_old_save_ack_never_rolls_back() {
    let mut slot = loaded("base");
    edit(&mut slot, "A");
    due(&mut slot);
    let write = slot.begin_write().unwrap();
    slot.receive(snapshot(7, 6, "B from second session"))
        .unwrap();
    slot.acknowledge(&write, snapshot(7, 5, "A")).unwrap();
    assert_eq!(slot.canonical.as_ref().unwrap().revision, 6);
    assert_eq!(
        slot.canonical.as_ref().unwrap().text,
        "B from second session"
    );
    assert_eq!(slot.local.text, "A");
    assert!(!slot.dirty);
    assert_eq!(
        slot.hydration.as_ref().unwrap().text,
        "B from second session"
    );
    slot.receive(snapshot(7, 5, "late frame")).unwrap();
    assert_eq!(slot.canonical.as_ref().unwrap().revision, 6);
}
#[test]
fn ime_pending_and_unconfirmed_buffers_are_not_writes_or_hydration_permission() {
    for (composing, blocked) in [(true, false), (false, true), (true, true)] {
        let mut slot = loaded("base");
        let mut input = local("preedit雪");
        input.composing = composing;
        input.blocked = blocked;
        slot.observe(input);
        due(&mut slot);
        assert!(slot.begin_write().is_none());
        slot.receive(snapshot(7, 5, "remote")).unwrap();
        assert!(slot.hydration.is_none());
        assert_eq!(slot.local.text, "preedit雪");
    }
}
#[test]
fn accepted_prompt_is_not_saved_again_and_a_newer_edit_is_saved() {
    let mut slot = loaded("accepted\r\n");
    let sent = Submission {
        token: slot.token.clone(),
        edit: slot.local.edit.clone(),
        text: slot.local.text.clone(),
        revision: None,
    };
    slot.accepted = Some(sent);
    slot.dirty = true;
    assert!(slot.begin_write().is_none());
    edit(&mut slot, "new local follow-up🙂");
    due(&mut slot);
    let next = slot.begin_write().unwrap();
    assert_eq!(next.request.expected_revision, 4);
    assert_eq!(next.request.text, "new local follow-up🙂");
    slot.acknowledge(&next, snapshot(7, 5, "new local follow-up🙂"))
        .unwrap();
    assert_eq!(slot.local.text, "new local follow-up🙂");
    assert!(!slot.dirty);
}
#[test]
fn same_accepted_text_at_a_newer_revision_is_not_permission_to_clear_it() {
    let mut slot = loaded("accepted");
    slot.accepted = Some(Submission {
        token: slot.token.clone(),
        edit: slot.local.edit.clone(),
        text: "accepted".into(),
        revision: Some(4),
    });
    slot.receive(snapshot(7, 6, "accepted")).unwrap();
    assert!(slot.begin_write().is_none());
    assert!(slot.hydration.is_none());
    assert_eq!(slot.canonical.as_ref().unwrap().revision, 6);
}
#[test]
fn byte_limit_refuses_oversized_local_draft_without_truncating_or_saving_empty() {
    let mut slot = loaded("base");
    let text = "界".repeat(MAX_COMPOSER_DRAFT_BYTES / 3 + 1);
    edit(&mut slot, &text);
    due(&mut slot);
    assert!(slot.begin_write().is_none());
    assert_eq!(slot.local.text, text);
    assert_eq!(slot.canonical.as_ref().unwrap().text, "base");
}
#[test]
fn protocol_failures_and_authority_denials_remain_distinct_from_empty_success() {
    let mut slot = loaded("private");
    assert_eq!(
        slot.receive(snapshot(8, 5, "foreign")),
        Err(ClientError::InvalidResponse)
    );
    assert_eq!(
        slot.receive(snapshot(7, 4, "changed same revision")),
        Err(ClientError::InvalidResponse)
    );
    assert_eq!(
        slot.receive(snapshot(7, 0, "impossible")),
        Err(ClientError::InvalidResponse)
    );
    for error in [
        ClientError::Unauthorized,
        ClientError::Forbidden,
        ClientError::StaleContext,
    ] {
        assert!(terminal(&error));
    }
    assert!(!terminal(&ClientError::Offline));
    assert!(!terminal(&ClientError::Conflict));
    assert_eq!(slot.local.text, "private");
}
fn app() -> AppState {
    let mut app = AppState::default();
    app.auth.binding = Some(binding("alice"));
    super::super::state::synchronize(&mut app);
    app
}
#[test]
fn closed_retained_owner_keeps_its_pending_writer_and_reconnect_revalidates() {
    let mut app = app();
    let mut bank = Bank::default();
    bank.synchronize(&app);
    let original = bank.slots[0].token.clone();
    bank.slots[0].receive(snapshot(0, 0, "")).unwrap();
    super::super::state::edit(&mut app, original.owner, "saved after Close\r\n".into());
    bank.synchronize(&app);
    super::super::state::activate(&mut app, 7).unwrap();
    super::super::state::close(&mut app, original.owner).unwrap();
    bank.synchronize(&app);
    assert!(
        bank.slot(&original).is_some(),
        "tab selection keeps the same writer and pending send"
    );
    let old = bank
        .slots
        .iter_mut()
        .find(|slot| slot.token.owner == original.owner)
        .unwrap();
    old.receive(snapshot(0, 0, "")).unwrap();
    due(old);
    assert_eq!(
        old.begin_write().unwrap().request.text,
        "saved after Close\r\n"
    );
    app.auth.binding.as_mut().unwrap().session_id = "c".repeat(64);
    super::super::state::synchronize(&mut app);
    bank.synchronize(&app);
    assert!(bank.slot(&original).is_none());
    let resumed = bank
        .slots
        .iter()
        .find(|s| s.token.owner == original.owner)
        .unwrap();
    assert_eq!(resumed.local.text, "saved after Close\r\n");
    assert!(!resumed.ready);
    assert!(resumed.writing.is_none());
}
#[test]
fn a_b_a_even_reusing_the_binding_rejects_old_owner_generation() {
    let mut app = app();
    let mut bank = Bank::default();
    bank.synchronize(&app);
    let a = bank.slots[0].token.clone();
    app.auth.binding = Some(binding("bob"));
    super::super::state::synchronize(&mut app);
    bank.synchronize(&app);
    app.auth.binding = Some(binding("alice"));
    super::super::state::synchronize(&mut app);
    bank.synchronize(&app);
    assert!(bank.slot(&a).is_none());
    let fresh = bank
        .slots
        .iter()
        .find(|s| s.token.owner == a.owner)
        .unwrap();
    assert!(fresh.token.generation != a.generation);
    assert!(!fresh.ready);
    app.auth.binding = None;
    bank.synchronize(&app);
    assert!(
        bank.binding.is_none(),
        "anonymous scope cannot claim a draft target"
    );
}

#[test]
fn lost_draft_reply_reloads_and_saves_the_latest_keystrokes() {
    let mut slot = loaded("base");
    edit(&mut slot, "A\r\n");
    due(&mut slot);
    let write = slot.begin_write().unwrap();
    edit(&mut slot, "AB雪\r\n");
    slot.failed(&write, ClientError::Offline);
    assert!(!slot.ready);
    assert_eq!(slot.local.text, "AB雪\r\n");
    assert!(slot.begin_write().is_none());
    slot.receive(snapshot(7, 5, "A\r\n")).unwrap();
    due(&mut slot);
    let retry = slot.begin_write().unwrap();
    assert_eq!(retry.request.expected_revision, 5);
    assert_eq!(retry.request.text, "AB雪\r\n");
    slot.acknowledge(&retry, snapshot(7, 6, "AB雪\r\n"))
        .unwrap();
    assert!(!slot.dirty);
    assert_eq!(slot.local.text, "AB雪\r\n");
}
#[test]
fn reconnect_reloads_before_saving_and_refuses_revision_regression() {
    let mut slot = loaded("base");
    edit(&mut slot, "A");
    due(&mut slot);
    let _write = slot.begin_write().unwrap();
    edit(&mut slot, "AB");
    let mut new_binding = slot.token.binding.cookie().unwrap().clone();
    new_binding.session_id = "c".repeat(64);
    slot.resume(new_binding.into());
    assert!(slot.writing.is_none());
    assert!(!slot.ready);
    slot.receive(snapshot(7, 5, "A")).unwrap();
    assert_eq!(slot.local.text, "AB");
    slot.resume(binding("alice").into());
    assert_eq!(
        slot.receive(snapshot(7, 0, "")),
        Err(ClientError::InvalidResponse)
    );
    assert_eq!(slot.local.text, "AB");
}
#[test]
fn materialized_owner_still_has_one_writer_across_old_and_new_chat() {
    let mut old = loaded("typed");
    old.token.key.chat = 0;
    old.canonical.as_mut().unwrap().chat_id = 0;
    edit(&mut old, "typed more");
    due(&mut old);
    let mut new = loaded("base");
    edit(&mut new, "follow-up");
    due(&mut new);
    let old_token = old.token.clone();
    let new_token = new.token.clone();
    let mut bank = Bank {
        slots: vec![old, new],
        binding: Some(binding("alice").into()),
        ..Default::default()
    };
    let old_write = bank.begin_write(&old_token).unwrap();
    assert_eq!(old_write.request.text, "typed more");
    assert!(bank.begin_write(&new_token).is_none());
    bank.slot_mut(&old_token)
        .unwrap()
        .acknowledge(&old_write, snapshot(0, 5, "typed more"))
        .unwrap();
    assert_eq!(
        bank.begin_write(&new_token).unwrap().request.text,
        "follow-up"
    );
}

mod mounted {
    use super::*;
    use dioxus::core::{AttributeValue, ElementId, Mutation, Mutations};
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Probe {
        app: Option<Signal<AppState>>,
        bank: Option<Signal<Bank>>,
        owner: Option<ScopeId>,
    }
    fn root(probe: Rc<RefCell<Probe>>) -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        crate::primitives::focus::provide();
        let app = use_signal(|| {
            let mut state = super::app();
            state.runtime.model_override = Some("exact-pin".into());
            state.projects.selected_id = Some("explicit-project".into());
            state
        });
        let bank = use_signal(|| {
            let mut b = Bank::default();
            b.synchronize(&app.peek());
            b
        });
        use_context_provider(|| app);
        use_context_provider(|| Controller { bank });
        use_hook(|| {
            *probe.borrow_mut() = Probe {
                app: Some(app),
                bank: Some(bank),
                owner: Some(dioxus::core::current_scope_id()),
            };
        });
        rsx! { super::super::super::MessageEditors { app, class: "actual-native-editor", placeholder: "Message" } }
    }
    #[derive(Default)]
    struct Receivers(BTreeMap<EditorOwner, ElementId>);
    impl Receivers {
        fn observe(&mut self, mutations: Mutations) {
            let old = self.0.values().copied().collect::<Vec<_>>();
            for change in mutations.edits {
                match change {
                    Mutation::SetAttribute {
                        name: "data-message-editor-owner",
                        value: AttributeValue::Text(owner),
                        id,
                        ..
                    } => {
                        if let Some(before) = self.0.insert(owner.parse().unwrap(), id) {
                            assert_eq!(before, id);
                        }
                    }
                    Mutation::Remove { id } => {
                        assert!(!old.contains(&id), "hydration remounted the native editor")
                    }
                    Mutation::NewEventListener { name, id }
                    | Mutation::RemoveEventListener { name, id }
                        if name == "input" =>
                    {
                        assert!(!old.contains(&id), "hydration replaced its input receiver")
                    }
                    _ => {}
                }
            }
        }
    }
    fn mount() -> (VirtualDom, Rc<RefCell<Probe>>, Receivers) {
        let probe = Rc::new(RefCell::new(Probe::default()));
        let mut dom = VirtualDom::new_with_props(root, probe.clone());
        let mut receivers = Receivers::default();
        receivers.observe(dom.rebuild_to_vec());
        for _ in 0..8 {
            receivers.observe(dom.render_immediate_to_vec());
        }
        (dom, probe, receivers)
    }
    #[test]
    fn canonical_hydration_and_tombstone_keep_mounted_receiver_and_explicit_choices() {
        let (mut dom, probe, mut receivers) = mount();
        let app = probe.borrow().app.unwrap();
        let mut bank = probe.borrow().bank.unwrap();
        let token = bank.peek().slots[0].token.clone();
        let receiver = receivers.0[&token.owner];
        let exact = " \r\n雪🙂 e\u{301}\n";
        bank.with_mut(|b| {
            b.slot_mut(&token)
                .unwrap()
                .receive(snapshot(0, 3, exact))
                .unwrap()
        });
        hydrate(app, bank, &token);
        for _ in 0..8 {
            receivers.observe(dom.render_immediate_to_vec());
        }
        assert_eq!(app.peek().chat.input, exact);
        assert_eq!(
            app.peek().runtime.model_override.as_deref(),
            Some("exact-pin")
        );
        assert_eq!(
            app.peek().projects.selected_id.as_deref(),
            Some("explicit-project")
        );
        assert_eq!(receivers.0[&token.owner], receiver);
        bank.with_mut(|b| {
            b.slot_mut(&token)
                .unwrap()
                .receive(snapshot(0, 4, ""))
                .unwrap()
        });
        hydrate(app, bank, &token);
        for _ in 0..8 {
            receivers.observe(dom.render_immediate_to_vec());
        }
        assert_eq!(app.peek().chat.input, "");
        assert_eq!(receivers.0[&token.owner], receiver);
        assert_eq!(dioxus::ssr::render(&dom).matches("<textarea").count(), 1);
    }
    #[test]
    fn awaited_hydration_cannot_replace_new_input_ime_or_unconfirmed_submission() {
        for mode in 0..3 {
            let (_dom, probe, _receivers) = mount();
            let mut app = probe.borrow().app.unwrap();
            let mut bank = probe.borrow().bank.unwrap();
            let token = bank.peek().slots[0].token.clone();
            bank.with_mut(|b| {
                b.slot_mut(&token)
                    .unwrap()
                    .receive(snapshot(0, 3, "remote"))
                    .unwrap()
            });
            app.with_mut(|a| match mode {
                0 => super::super::super::state::edit(a, token.owner, "new local\r\n".into()),
                1 => a.chat.draft_activity.composition(true),
                _ => a.chat.pending_submission = Some(Edit::default()),
            });
            hydrate(app, bank, &token);
            assert_ne!(app.peek().chat.input, "remote");
            if mode == 0 {
                assert_eq!(app.peek().chat.input, "new local\r\n");
            }
        }
    }
    #[test]
    fn send_is_cas_bound_to_the_canonical_revision() {
        let (dom, probe, _receivers) = mount();
        let mut app = probe.borrow().app.unwrap();
        let mut bank = probe.borrow().bank.unwrap();
        let scope = probe.borrow().owner.unwrap();
        let token = bank.peek().slots[0].token.clone();
        bank.with_mut(|b| {
            b.slot_mut(&token)
                .unwrap()
                .receive(snapshot(0, 0, ""))
                .unwrap()
        });
        bank.with_mut(|b| {
            b.slot_mut(&token)
                .unwrap()
                .receive(snapshot(0, 5, ""))
                .unwrap()
        });
        app.with_mut(|a| super::super::super::state::edit(a, token.owner, "send\r\n".into()));
        refresh_local(app, bank);
        let mut ticket = dom.in_scope(scope, || capture_send(app)).unwrap();
        app.with_mut(|a| a.chat.pending_submission = Some(Edit::default()));
        refresh_local(app, bank);
        let write = bank
            .with_mut(|b| b.slot_mut(&token).unwrap().begin_write())
            .unwrap();
        assert_eq!(
            write.request.text, "send\r\n",
            "own send may flush while pending, other saves cannot"
        );
        bank.with_mut(|b| {
            b.slot_mut(&token)
                .unwrap()
                .acknowledge(&write, snapshot(0, 6, "send\r\n"))
                .unwrap()
        });
        ticket.input.revision = Some(6);
        assert_eq!(ticket.snapshot().unwrap().text, "send\r\n");
        // Acceptance runs from Source's ancestor task, outside this feature's
        // context. The ticket carries its exact bank instead of looking it up.
        dom.in_runtime(|| {
            accepted_send(
                app,
                &ticket,
                &kanto_contracts::runs::submissions::ComposerDraftDisposition::Consumed {
                    chat_id: 0,
                    submitted_revision: 6,
                    resulting_revision: 7,
                },
            )
        });
        assert!(
            bank.with_mut(|b| b.slot_mut(&token).unwrap().begin_write())
                .is_none(),
            "The runtime already consumed the original snapshot; ACK cannot send another clear CAS"
        );
        assert_eq!(
            bank.peek()
                .slot(&token)
                .unwrap()
                .canonical
                .as_ref()
                .unwrap(),
            &snapshot(0, 7, "")
        );
        assert_eq!(
            app.peek().chat.input,
            "send\r\n",
            "Bank ACK is not permission to clear a native editor"
        );
    }
    #[test]
    fn empty_retained_drafts_do_not_block_successive_attachment_sends() {
        let (dom, probe, _receivers) = mount();
        let app = probe.borrow().app.unwrap();
        let mut bank = probe.borrow().bank.unwrap();
        let scope = probe.borrow().owner.unwrap();
        let token = bank.peek().slots[0].token.clone();
        bank.with_mut(|b| {
            b.slot_mut(&token)
                .unwrap()
                .receive(snapshot(0, 0, ""))
                .unwrap()
        });
        for _ in 0..2 {
            let mut ticket = dom.in_scope(scope, || capture_send(app)).unwrap();
            ticket.input.revision = Some(0);
            dom.in_runtime(|| {
                accepted_send(
                    app,
                    &ticket,
                    &kanto_contracts::runs::submissions::ComposerDraftDisposition::Retained {
                        chat_id: 0,
                        submitted_revision: 0,
                    },
                )
            });
            assert!(bank.peek().slot(&token).unwrap().accepted.is_none());
            assert!(bank.peek().slot(&token).unwrap().submission.is_none());
        }
    }

    #[test]
    fn repeated_accepted_sends_stay_admissible_past_the_original_limit() {
        let (dom, probe, _receivers) = mount();
        let mut app = probe.borrow().app.unwrap();
        let mut bank = probe.borrow().bank.unwrap();
        let scope = probe.borrow().owner.unwrap();
        let token = bank.peek().slots[0].token.clone();
        bank.with_mut(|b| {
            b.slot_mut(&token)
                .unwrap()
                .receive(snapshot(0, 0, ""))
                .unwrap()
        });
        // Two sends, then well past the 128 pending_sends the device record may hold.
        for n in 0..152 {
            let text = format!("message {n}\r\n");
            app.with_mut(|a| super::super::super::state::edit(a, token.owner, text.clone()));
            refresh_local(app, bank);
            let mut ticket = dom
                .in_scope(scope, || capture_send(app))
                .unwrap_or_else(|error| panic!("send {n} was refused: {error:?}"));
            app.with_mut(|a| a.chat.pending_submission = Some(Edit::default()));
            refresh_local(app, bank);
            // The writer saves the exact submitted text before the run is admitted.
            while let Some(write) = bank.with_mut(|b| b.begin_write(&token)) {
                let draft = snapshot(0, write.request.expected_revision + 1, &write.request.text);
                bank.with_mut(|b| {
                    b.slot_mut(&token)
                        .unwrap()
                        .acknowledge(&write, draft)
                        .unwrap()
                });
            }
            let canonical = bank.peek().slot(&token).unwrap().canonical.clone().unwrap();
            assert_eq!(canonical.text, text);
            ticket.input.revision = Some(canonical.revision);
            dom.in_runtime(|| {
                accepted_send(
                    app,
                    &ticket,
                    &kanto_contracts::runs::submissions::ComposerDraftDisposition::Consumed {
                        chat_id: 0,
                        submitted_revision: canonical.revision,
                        resulting_revision: canonical.revision + 1,
                    },
                )
            });
            // The send owner then clears the native editor.
            app.with_mut(|a| {
                a.chat.input.clear();
                a.chat.pending_submission = None;
            });
            refresh_local(app, bank);
        }
    }
}
