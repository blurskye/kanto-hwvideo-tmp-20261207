//! Pending sends, matching answers and retained drafts.
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
mod paired;
use super::*;
use crate::features::chat_sessions::state;
use kanto_contracts::identity::SessionBinding;
use kanto_contracts::{
    conversations::drafts::ComposerDraft,
    runs::{AgentChatIntent, StartedAgentRun},
};

fn binding(principal: &str) -> SessionBinding {
    SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: principal.into(),
        session_id: "b".repeat(64),
    }
}
fn submitted() -> SubmitComposerRun {
    SubmitComposerRun {
        reference: ComposerSubmissionReference {
            runtime_id: "a".repeat(32),
            nonce: "original-fixture-nonce-108".into(),
        },
        intent: AgentChatIntent {
            codemode: None,
            prompt: "雪🙂 e\u{301}\r\n\r▎\n".into(),
            chat_id: 0,
            preferred_account_id: Some("exact-account".into()),
            preferred_provider_id: Some("exact-provider".into()),
            preferred_model_id: Some("exact-model".into()),
            attachment_ids: vec!["original-attachment".into()],
            project_directory_id: None,
            model_selection: None,
            bot_id: None,
            access_scope: kanto_contracts::runs::access::AccessScope::WorkspaceWrite,
            mode: kanto_contracts::runs::AgentRunMode::Plan,
            agent_id: None,
            thinking_variant: None,
            speed_variant: None,
            worktree: None,
        },
        composer_draft: Some(ComposerDraft {
            chat_id: 0,
            revision: 4,
            text: "/plan 雪🙂 e\u{301}\r\n\r▎\n".into(),
        }),
    }
}
fn receipt(s: &SubmitComposerRun) -> ComposerSubmissionReceipt {
    ComposerSubmissionReceipt {
        reference: s.reference.clone(),
        run: StartedAgentRun {
            run_id: "original-run".into(),
            chat_id: 7,
            title: "Original".into(),
        },
        user_message_id: 10,
        accepted_at: 42,
        draft: ComposerDraftDisposition::Consumed {
            chat_id: 0,
            submitted_revision: 4,
            resulting_revision: 5,
        },
    }
}
fn prompt_text() -> String {
    "/plan 雪🙂 e\u{301}\r\n\r▎\n".into()
}

#[test]
fn matching_original_requires_nonce_turn_and_exact_draft_disposition() {
    let s = submitted();
    let r = receipt(&s);
    assert!(matches_receipt(&s, &r));
    let mut changed = r.clone();
    changed.reference.nonce.push('x');
    assert!(!matches_receipt(&s, &changed));
    changed = r.clone();
    changed.run.chat_id = 0;
    assert!(!matches_receipt(&s, &changed));
    changed = r.clone();
    changed.user_message_id = 0;
    assert!(!matches_receipt(&s, &changed));
    changed = r.clone();
    changed.accepted_at = 0;
    assert!(!matches_receipt(&s, &changed));
    changed = r.clone();
    changed.draft = ComposerDraftDisposition::NotSubmitted;
    assert!(!matches_receipt(&s, &changed));
    changed = r.clone();
    changed.draft = ComposerDraftDisposition::Consumed {
        chat_id: 0,
        submitted_revision: 5,
        resulting_revision: 6,
    };
    assert!(!matches_receipt(&s, &changed));
    changed.draft = ComposerDraftDisposition::Retained {
        chat_id: 0,
        submitted_revision: 4,
    };
    assert!(matches_receipt(&s, &changed));
    let mut existing = s.clone();
    existing.intent.chat_id = 8;
    assert!(!matches_receipt(&existing, &r));
}

fn capture(app: Signal<AppState>) -> Send {
    let state = app.peek();
    Send {
        source: crate::features::run_view::capture(app),
        owner: state.chat_sessions.active.unwrap(),
        ticket: state.chat.pending_submission.clone().unwrap(),
        edit: state.chat.draft_activity.edit.clone(),
        epoch: state.chat.attachment_epoch,
        retained: RetainedSubmission {
            binding: state.auth.owner_identity(),
            chat_id: state.chat.selected_chat as i64,
            project_directory_id: state.projects.selected_id.clone(),
            prompt: state.chat.input.clone(),
            attachments: state.chat.attachments.clone(),
        },
        composer: None,
        clears: true,
        old_workspace: crate::features::workspace::Scope::capture(&state),
        project_view: state.ui.project_selection_view.clone(),
        pinned_project: None,
    }
}
pub(crate) fn retain_pending_for_test(
    mut app: Signal<AppState>,
) -> (Send, ComposerSubmissionReference) {
    let mut send = capture(app);
    send.clears = false;
    let mut request = submitted();
    request.intent.chat_id = send.retained.chat_id;
    request.composer_draft = None;
    let reference = request.reference.clone();
    app.with_mut(|s| {
        s.chat_sessions.pending_sends.items.push(PendingSend {
            principal: send.retained.binding.as_ref().unwrap().principal_id.clone(),
            submitted: request,
            send: Rc::new(send.clone()),
            prepared: true,
            dispatched: true,
            retry: Retry::Observe,
        })
    });
    (send, reference)
}
pub(crate) fn settle_pending_for_test(
    mut app: Signal<AppState>,
    send: &Send,
    reference: &ComposerSubmissionReference,
    admission: &ComposerAdmission,
) -> bool {
    let found = app
        .peek()
        .chat_sessions
        .pending_sends
        .items
        .iter()
        .any(|i| {
            i.submitted.reference == *reference && matches_receipt(&i.submitted, &admission.receipt)
        });
    if !found {
        return false;
    }
    remove(
        app,
        reference,
        &send.retained.binding.as_ref().unwrap().principal_id,
    );
    app.with_mut(|s| state::finish_send(s, send, admission))
}

fn initial() -> AppState {
    let mut app = AppState::default();
    app.auth.binding = Some(binding("alice"));
    state::synchronize(&mut app);
    app.chat.input = prompt_text();
    app.chat
        .attachments
        .push(kanto_contracts::attachments::StoredAttachment {
            id: "original-attachment".into(),
            name: "雪.txt".into(),
            content_type: "text/plain".into(),
            size: 7,
        });
    app.chat.pending_submission = Some(Edit::default());
    app
}

#[test]
fn acceptance_only_settles_matching_native_edit_and_attachment_epoch() {
    for change in 0..7 {
        fn root(change: usize) -> Element {
            let relay = crate::features::authority_retirement::provide();
            crate::features::authority_retirement::provide_root_authority(&relay.capture());
            let mut app = use_signal(initial);
            use_hook(move || {
                let scope = crate::features::workspace::Scope::capture(&app.peek()).unwrap();
                app.write().workspace.toggle(scope.clone());
                let pane = app.peek().workspace.get(&scope).unwrap().clone();
                let send = capture(app);
                assert!(
                    send.source.current(),
                    "positive original fixture starts at a real root authority"
                );
                app.with_mut(|s| match change {
                    1 => state::edit(s, send.owner, "newer\r\n雪\r▎\n".into()),
                    2 => state::composition(s, send.owner, true),
                    3 => {
                        state::composition(s, send.owner, true);
                        state::composition(s, send.owner, false);
                    }
                    4 => {
                        s.chat.clear_attachments();
                        s.chat.attachments = send.retained.attachments.clone();
                    }
                    6 => state::edit(s, send.owner, send.retained.prompt.clone()), // equal-text native Undo/input is a new ticket
                    _ => {}
                });
                let before = (
                    app.peek().chat.input.clone(),
                    app.peek().chat.draft_activity.clone(),
                    app.peek().chat.attachments.clone(),
                    app.peek().chat.attachment_epoch,
                );
                let mut r = receipt(&submitted());
                if change == 5 {
                    r.draft = ComposerDraftDisposition::Retained {
                        chat_id: 0,
                        submitted_revision: 4,
                    };
                }
                let admission = ComposerAdmission {
                    receipt: r,
                    startup: ComposerStartup::BoundaryReturned,
                };
                assert!(app.with_mut(|s| state::finish_send(s, &send, &admission)));
                // The sent message and its run stay visible until the transcript loads.
                {
                    let state = app.peek();
                    assert_eq!(
                        state
                            .chat
                            .messages
                            .last()
                            .map(|m| (m.content.clone(), m.persisted)),
                        Some((send.retained.prompt.clone(), false))
                    );
                    assert_eq!(
                        state.chat.pending_run_chat_id,
                        Some(state.chat.selected_chat as i64)
                    );
                }
                // No project lookup or UI effect has run: the acknowledgement itself
                // must preserve the open pane across draft -> saved chat.
                let saved = crate::features::workspace::Scope::capture(&app.peek()).unwrap();
                let saved_pane = app.peek().workspace.get(&saved).unwrap().clone();
                assert!(saved_pane.open);
                assert_eq!(saved_pane.id, pane.id);
                assert_eq!(saved_pane.tabs, pane.tabs);
                if change == 0 {
                    assert!(app.peek().chat.input.is_empty());
                    assert!(app.peek().chat.attachments.is_empty());
                } else {
                    assert_eq!(app.peek().chat.input, before.0);
                    assert_eq!(app.peek().chat.draft_activity, before.1);
                    if change == 5 {
                        assert!(app.peek().chat.attachments.is_empty());
                        assert!(app.peek().chat.attachment_epoch > before.3);
                    } else {
                        assert_eq!(app.peek().chat.attachments, before.2);
                        assert_eq!(app.peek().chat.attachment_epoch, before.3);
                    }
                }
                assert!(
                    !app.with_mut(|s| state::finish_send(s, &send, &admission)),
                    "ACK settles original ticket only once"
                );
                assert_eq!(app.peek().chat.selected_chat, 7);
            });
            rsx! {}
        }
        VirtualDom::new_with_props(root, change).rebuild_in_place();
    }
}

#[test]
fn attachment_only_acceptance_clears_sent_files_in_new_and_existing_chats() {
    for existing in [false, true] {
        fn root(existing: bool) -> Element {
            let relay = crate::features::authority_retirement::provide();
            crate::features::authority_retirement::provide_root_authority(&relay.capture());
            let mut app = use_signal(initial);
            use_hook(move || {
                if existing {
                    app.with_mut(|s| {
                        state::activate(s, 7).unwrap();
                    });
                }
                for n in 0..2 {
                    app.with_mut(|s| {
                        s.chat.input.clear();
                        s.chat.attachments = vec![kanto_contracts::attachments::StoredAttachment {
                            id: format!("file-{n}"),
                            name: "file.txt".into(),
                            content_type: "text/plain".into(),
                            size: 1,
                        }];
                        s.chat.pending_submission = Some(Edit::default());
                    });
                    let send = capture(app);
                    let mut r = receipt(&submitted());
                    r.draft = ComposerDraftDisposition::Retained {
                        chat_id: send.retained.chat_id,
                        submitted_revision: 4,
                    };
                    let admission = ComposerAdmission {
                        receipt: r,
                        startup: ComposerStartup::BoundaryReturned,
                    };
                    assert!(app.with_mut(|s| state::finish_send(s, &send, &admission)));
                    assert!(app.peek().chat.input.is_empty());
                    assert!(app.peek().chat.attachments.is_empty());
                    assert!(app.peek().chat.pending_submission.is_none());
                }
            });
            rsx! {}
        }
        VirtualDom::new_with_props(root, existing).rebuild_in_place();
    }
}

#[test]
fn closed_tab_lost_ack_settles_original_send_not_active_newer_owner() {
    fn root() -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let mut app = use_signal(initial);
        use_hook(move || {
            let send = capture(app);
            assert!(send.source.current());
            app.write()
                .chat_sessions
                .pending_sends
                .items
                .push(pending_send(&send));
            app.with_mut(|s| {
                state::activate(s, 8).unwrap();
                s.chat.input = "other tab\r\n".into();
            });
            let active = app.peek().chat_sessions.active;
            app.with_mut(|s| {
                state::close(s, send.owner).unwrap();
            });
            assert!(
                !app.peek()
                    .chat_sessions
                    .entries
                    .iter()
                    .find(|e| e.owner == send.owner)
                    .unwrap()
                    .open
            );
            let admission = ComposerAdmission {
                receipt: receipt(&submitted()),
                startup: ComposerStartup::NotAttemptedForObservedAcceptance,
            };
            assert!(app.with_mut(|s| state::finish_send(s, &send, &admission)));
            assert_eq!(app.peek().chat.input, "other tab\r\n");
            assert_eq!(app.peek().chat_sessions.active, active);
            assert_eq!(app.peek().chat.selected_chat, 8);
            assert_eq!(
                app.peek()
                    .chat_sessions
                    .editor(send.owner, &app.peek().chat)
                    .unwrap()
                    .0,
                ""
            );
            app.with_mut(|s| {
                state::activate(s, 7).unwrap();
            });
            assert_eq!(app.peek().chat_sessions.active, Some(send.owner));
            assert!(
                !send.source.current(),
                "Returning to the same owner does not revive source publication"
            );
        });
        rsx! {}
    }
    VirtualDom::new(root).rebuild_in_place();
}

#[test]
fn auth_aba_and_reconnect_cannot_publish_old_response_or_clear_new_ime() {
    fn root() -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let mut app = use_signal(initial);
        use_hook(move || {
            let send = capture(app);
            assert!(send.source.current());
            let original = app.peek().auth.binding.clone();
            app.with_mut(|s| {
                s.auth.binding = Some(binding("bob"));
                state::synchronize(s);
                s.chat.input = "Bob private".into();
            });
            app.with_mut(|s| {
                s.auth.binding = original;
                state::synchronize(s);
                state::composition(s, send.owner, true);
            });
            assert!(
                !send.source.authority_current(),
                "Equal A session labels cannot revive an old callback"
            );
            let text = app.peek().chat.input.clone();
            let activity = app.peek().chat.draft_activity.clone();
            let epoch = app.peek().chat.attachment_epoch;
            let admission = ComposerAdmission {
                receipt: receipt(&submitted()),
                startup: ComposerStartup::BoundaryFailed,
            };
            assert!(app.with_mut(|s| state::finish_send(s, &send, &admission)));
            assert_eq!(app.peek().chat.input, text);
            assert_eq!(app.peek().chat.draft_activity, activity);
            assert_eq!(app.peek().chat.attachment_epoch, epoch);
            assert!(app.peek().chat.messages.is_empty());
            assert!(app
                .peek()
                .chat
                .submission_notice
                .as_ref()
                .unwrap()
                .contains("run is waiting to start"));
        });
        rsx! {}
    }
    VirtualDom::new(root).rebuild_in_place();
}

fn pending_send(send: &Send) -> PendingSend {
    PendingSend {
        principal: "alice".into(),
        submitted: submitted(),
        send: Rc::new(send.clone()),
        prepared: true,
        dispatched: false,
        retry: Retry::Observe,
    }
}

#[test]
fn send_is_visible_before_network_work_without_consuming_the_draft_or_attachments() {
    fn root() -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let app = use_signal(initial);
        use_hook(move || {
            let send = capture(app);
            start(app, send, submitted().intent, submitted().reference);
            let row =
                pending_message(&app.peek()).expect("send is visible before awaiting the server");
            assert_eq!(row.content, prompt_text());
            assert_eq!(row.attachments, app.peek().chat.attachments);
            assert!(!row.persisted);
            assert_eq!(app.peek().chat.input, prompt_text());
            assert!(
                app.peek().chat.messages.is_empty(),
                "pending is not received history"
            );
            crate::features::conversations::run::send_message(app);
            crate::features::conversations::run::send_message(app);
            assert_eq!(
                app.peek().chat_sessions.pending_sends.items.len(),
                1,
                "double-tap send keeps one submission"
            );
        });
        rsx! {}
    }
    VirtualDom::new(root).rebuild_in_place();
}

#[test]
fn known_unsent_failure_releases_the_pending_identity_and_keeps_text_for_another_send() {
    fn root() -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let mut app = use_signal(initial);
        use_hook(move || {
            let send = capture(app);
            app.write()
                .chat_sessions
                .pending_sends
                .items
                .push(pending_send(&send));
            assert!(has_pending(&app.peek()));
            assert!(unresolved_for_chat(&app.peek(), 0));
            rejected(app, &pending_send(&send), ClientError::Forbidden);
            let state = app.peek();
            assert!(state.chat_sessions.pending_sends.items.is_empty());
            assert!(!has_pending(&state));
            assert!(pending_message(&state).is_none());
            assert!(!unresolved_for_chat(&state, 0));
            assert!(
                state.chat.pending_submission.is_none(),
                "the composer may send again"
            );
            assert_eq!(state.chat.input, prompt_text());
            assert_eq!(state.chat.attachments.len(), 1);
            assert_eq!(state.chat.submission_notice, None, "no line in the layout");
            assert!(state.ui.notice.text().is_some(), "one toast says why");
        });
        rsx! {}
    }
    VirtualDom::new(root).rebuild_in_place();
}

#[test]
fn a_signed_out_refusal_the_runtime_kept_opens_its_chat_without_a_toast() {
    fn root() -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let mut app = use_signal(initial);
        use_hook(move || {
            let send = capture(app);
            app.write()
                .chat_sessions
                .pending_sends
                .items
                .push(pending_send(&send));
            let refusal = ClientError::ProviderSignInRequired(
                kanto_client::connection::ProviderSignInRequired {
                    provider_id: "openai".into(),
                    account_id: "acct-1".into(),
                    provider_label: "OpenAI".into(),
                    saved: Some(UnsentMessage {
                        chat_id: 7,
                        message_id: 9,
                    }),
                },
            );
            rejected(app, &pending_send(&send), refusal);
            let state = app.peek();
            assert!(pending_message(&state).is_none());
            assert!(state.chat.pending_submission.is_none());
            assert_eq!(
                state.ui.notice.text(),
                None,
                "the chat shows the line, no toast"
            );
            assert_eq!(state.chat.submission_notice, None, "no line in the layout");
            assert_eq!(
                state.chat.selected_chat, 7,
                "the new chat the runtime made opens"
            );
            assert!(state.projects.chats.iter().any(|chat| chat.id == 7));
            if send.clears {
                assert!(state.chat.input.is_empty(), "the message left the composer");
            }
        });
        rsx! {}
    }
    VirtualDom::new(root).rebuild_in_place();
}

#[test]
fn a_signed_out_refusal_with_files_stays_in_the_composer_with_one_toast() {
    fn root() -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let mut app = use_signal(initial);
        use_hook(move || {
            let send = capture(app);
            app.write()
                .chat_sessions
                .pending_sends
                .items
                .push(pending_send(&send));
            let refusal = ClientError::ProviderSignInRequired(
                kanto_client::connection::ProviderSignInRequired {
                    provider_id: "openai".into(),
                    account_id: "acct-1".into(),
                    provider_label: "OpenAI".into(),
                    saved: None,
                },
            );
            rejected(app, &pending_send(&send), refusal);
            let state = app.peek();
            assert!(pending_message(&state).is_none());
            assert!(state.chat.pending_submission.is_none());
            assert_eq!(state.chat.input, prompt_text());
            assert_eq!(state.chat.attachments.len(), 1);
            assert_eq!(state.chat.selected_chat, 0);
            assert!(state
                .ui
                .notice
                .text()
                .is_some_and(|text| text.contains("OpenAI is signed out")));
        });
        rsx! {}
    }
    VirtualDom::new(root).rebuild_in_place();
}

#[test]
fn unavailable_model_releases_only_the_original_editor() {
    fn root() -> Element {
        let mut app = use_signal(initial);
        use_hook(move || {
            let send = capture(app);
            let item = pending_send(&send);
            app.with_mut(|s| {
                s.chat.pending_run_chat_id = Some(0);
                s.chat.run_activity = Some("Thinking".into());
                s.chat_sessions.pending_sends.items.push(item.clone());
                state::activate(s, 7).unwrap();
            });
            rejected(app, &item, MODEL_UNAVAILABLE);
            assert!(app.peek().chat.model_unavailable.is_none());
            app.with_mut(|s| state::activate(s, 0).unwrap());
            let state = app.peek();
            assert!(state.chat.pending_submission.is_none());
            assert!(state.chat.pending_run_chat_id.is_none());
            assert!(state.chat.run_activity.is_none());
            assert_eq!(
                state.chat.model_unavailable,
                Some(("exact-provider".into(), "exact-model".into()))
            );
            assert_eq!(state.chat.input, prompt_text());
        });
        rsx! {}
    }
    VirtualDom::new(root).rebuild_in_place();
}

#[test]
fn sent_without_an_answer_stays_pending_until_the_original_is_observed() {
    fn root() -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let mut app = use_signal(initial);
        use_hook(move || {
            let send = capture(app);
            app.write()
                .chat_sessions
                .pending_sends
                .items
                .push(pending_send(&send));
            let reference = submitted().reference;
            assert!(has_pending(&app.peek()));
            assert!(unresolved_for_chat(&app.peek(), 0));
            assert!(app.peek().chat.pending_submission.is_some());
            assert_eq!(
                app.peek().chat.submission_notice,
                None,
                "the unresolved-send line reports it, not a second notice"
            );
            let mut uncertain = pending_send(&send);
            uncertain.dispatched = true;
            for error in [
                ClientError::Unauthorized,
                ClientError::StaleContext,
                ClientError::Forbidden,
            ] {
                rejected(app, &uncertain, error);
                assert!(
                    has_pending(&app.peek()),
                    "later refusals preserve the original identity"
                );
            }
            // Observing acceptance removes the pending display row.
            let admission = ComposerAdmission {
                receipt: receipt(&submitted()),
                startup: ComposerStartup::NotAttemptedForObservedAcceptance,
            };
            assert!(settle_pending_for_test(app, &send, &reference, &admission));
            assert!(!has_pending(&app.peek()));
            assert!(app.peek().chat.pending_submission.is_none());
        });
        rsx! {}
    }
    VirtualDom::new(root).rebuild_in_place();
}

#[test]
fn only_definite_refusals_release_a_submission_identity() {
    assert!(refused_before_acceptance(&ClientError::InvalidRequest));
    assert!(refused_before_acceptance(&ClientError::Forbidden));
    for error in [
        ClientError::Offline,
        ClientError::Conflict,
        ClientError::Rejected(500),
        ClientError::InvalidResponse,
    ] {
        assert!(!refused_before_acceptance(&error));
    }
}
