//! Same retained native receipt owner for a verified paired mount.
use super::*;
use crate::features::session::{fixtures, verify_paired_owner, VerifiedPairedOwner};

fn mounted(
    (owner, probe): (VerifiedPairedOwner, Rc<RefCell<Option<Signal<AppState>>>>),
) -> Element {
    let relay = crate::features::authority_retirement::provide();
    crate::features::authority_retirement::provide_root_authority(&relay.capture());
    use_context_provider(|| owner.clone());
    let app = use_signal(|| {
        let mut s = AppState::default();
        s.auth.set_paired_owner(owner);
        state::synchronize(&mut s);
        s.chat.input = prompt_text();
        s.chat
            .attachments
            .push(kanto_contracts::attachments::StoredAttachment {
                id: "original-attachment".into(),
                name: "雪.txt".into(),
                content_type: "text/plain".into(),
                size: 7,
            });
        s.chat.pending_submission = Some(Edit::default());
        s
    });
    use_hook(|| *probe.borrow_mut() = Some(app));
    rsx! {}
}
#[tokio::test]
async fn paired_receipt_settles_same_retained_native_owner_only_and_preserves_ime_uploads_selectors(
) {
    let status = Rc::new(RefCell::new(fixtures::paired_status(
        &"a".repeat(32),
        "alice",
    )));
    let session = fixtures::session(
        fixtures::endpoint(status, Default::default()),
        &"a".repeat(32),
        "alice",
    );
    let paired = verify_paired_owner(session).await.unwrap();
    let probe = Rc::new(RefCell::new(None));
    let mut dom = VirtualDom::new_with_props(mounted, (paired, probe.clone()));
    dom.rebuild_in_place();
    let mut app = probe.borrow().unwrap();
    dom.in_scope(ScopeId::APP, || {
        let send = capture(app);
        assert!(send.source.current());
        app.with_mut(|s| {
            state::edit(s, send.owner, "newer\r\n\r▎\n".into());
            state::composition(s, send.owner, true);
            s.chat.attachment_uploads = 1;
            s.runtime.model_override = Some("newer-exact-model".into());
        });
        let activity = app.peek().chat.draft_activity.clone();
        let epoch = app.peek().chat.attachment_epoch;
        let admission = ComposerAdmission {
            receipt: receipt(&submitted()),
            startup: ComposerStartup::NotAttemptedForObservedAcceptance,
        };
        assert!(app.with_mut(|s| state::finish_send(s, &send, &admission)));
        assert_eq!(app.peek().chat.input, "newer\r\n\r▎\n");
        assert_eq!(app.peek().chat.draft_activity, activity);
        assert_eq!(app.peek().chat.attachment_epoch, epoch);
        assert_eq!(app.peek().chat.attachment_uploads, 1);
        assert_eq!(
            app.peek().runtime.model_override.as_deref(),
            Some("newer-exact-model")
        );
        assert!(!app.with_mut(|s| state::finish_send(s, &send, &admission)));
    });
}

#[tokio::test]
async fn unobserved_send_stays_pending_until_the_user_retries_it() {
    retry_send(false, false).await;
}
#[tokio::test]
async fn lost_reply_observes_the_original_without_resubmitting() {
    retry_send(true, false).await;
}
#[tokio::test]
async fn model_refusal_on_retry_keeps_observing_the_original_send() {
    retry_send(false, true).await;
}

async fn retry_send(server_saw_first: bool, model_removed: bool) {
    use kanto_client::in_process::{InProcessBody, InProcessConnection};
    let submits = Rc::new(RefCell::new(Vec::new()));
    let seen = submits.clone();
    let status = Rc::new(RefCell::new(fixtures::paired_status(
        &"a".repeat(32),
        "alice",
    )));
    let answer = status.clone();
    let runs = Rc::new(std::cell::Cell::new(0));
    let started = runs.clone();
    let mut_record = Rc::new(RefCell::new(None::<ComposerAdmission>));
    let reads = Rc::new(std::cell::Cell::new(0));
    let observed = reads.clone();
    let endpoint = InProcessConnection::from_dispatch(move |path, body, _| {
        let result = match path {
            "/api/auth/status" => Ok(serde_json::to_vec(&*answer.borrow()).unwrap()),
            kanto_contracts::daemon::admission::SUBMIT_COMPOSER => {
                let request: SubmitComposerRun =
                    serde_json::from_value(body["submitted"].clone()).unwrap();
                seen.borrow_mut().push(body);
                let first = seen.borrow().len() == 1;
                if !first && model_removed {
                    Err(MODEL_UNAVAILABLE)
                } else if !first || server_saw_first {
                    assert!(mut_record.borrow().is_none(), "only one run is admitted");
                    started.set(started.get() + 1);
                    let mut receipt = receipt(&request);
                    receipt.draft = ComposerDraftDisposition::NotSubmitted;
                    let admission = ComposerAdmission {
                        receipt,
                        startup: ComposerStartup::BoundaryReturned,
                    };
                    *mut_record.borrow_mut() = Some(admission.clone());
                    if first {
                        Err(ClientError::Offline)
                    } else {
                        Ok(serde_json::to_vec(&admission).unwrap())
                    }
                } else {
                    Err(ClientError::Offline)
                }
            }
            kanto_contracts::daemon::admission::COMPOSER_STATUS => {
                observed.set(observed.get() + 1);
                let status = mut_record
                    .borrow()
                    .as_ref()
                    .map_or(ComposerSubmissionStatus::NotObserved, |admission| {
                        ComposerSubmissionStatus::Accepted(admission.receipt.clone())
                    });
                Ok(serde_json::to_vec(&status).unwrap())
            }
            _ => Err(ClientError::Incompatible),
        };
        Box::pin(async move { result.map(InProcessBody::from_bytes) })
    });
    let session = fixtures::session(endpoint, &"a".repeat(32), "alice");
    let paired = verify_paired_owner(session).await.unwrap();
    let probe = Rc::new(RefCell::new(None));
    let mut dom = VirtualDom::new_with_props(mounted, (paired, probe.clone()));
    dom.rebuild_in_place();
    let app = probe.borrow().unwrap();
    let send = dom.in_scope(ScopeId::APP, || {
        let send = capture(app);
        start(app, send.clone(), submitted().intent, submitted().reference);
        send
    });
    assert!(pending_message(&app.peek()).is_some());
    for attempt in 1..=2 {
        dom.in_scope(ScopeId::APP, || {
            let item = app.peek().chat_sessions.pending_sends.items[0].clone();
            let source = crate::features::run_view::capture(app);
            source.clone().spawn(async move {
                super::super::retry(app, &source, item).await;
            });
        });
        for _ in 0..100 {
            dom.render_immediate_to_vec();
            if (attempt == 1 && submits.borrow().len() == 1)
                || (attempt == 2
                    && reads.get() == 1
                    && (!server_saw_first || !has_pending(&app.peek())))
            {
                break;
            }
            let _ = tokio::time::timeout(Duration::from_millis(20), dom.wait_for_work()).await;
        }
        assert_eq!(submits.borrow().len(), 1);
        if attempt == 1 {
            assert!(has_pending(&app.peek()));
            assert!(app.peek().chat.pending_submission.is_some());
            let mut app = app;
            app.with_mut(|s| {
                state::activate(s, 8).unwrap();
                state::edit(s, s.chat_sessions.active.unwrap(), "New chat draft".into());
            });
        }
    }
    assert_eq!(reads.get(), 1);
    assert_eq!(
        runs.get(),
        usize::from(server_saw_first),
        "no new run on read"
    );
    assert_eq!(app.peek().chat.input, "New chat draft");
    let mut app = app;
    app.with_mut(|s| {
        state::activate(s, if server_saw_first { 7 } else { 0 }).unwrap();
    });
    assert_eq!(app.peek().chat_sessions.active, Some(send.owner));
    assert_eq!(submits.borrow().len(), 1);
    assert_eq!(
        submits.borrow()[0]["submitted"]["intent"]["attachment_ids"],
        serde_json::json!(["original-attachment"])
    );
    assert_eq!(
        app.peek().chat_sessions.pending_sends.items.is_empty(),
        server_saw_first
    );
    assert_eq!(
        app.peek().chat.pending_submission.is_none(),
        server_saw_first
    );
    assert_eq!(
        app.peek().chat.input,
        prompt_text(),
        "a draft not submitted stays in the composer"
    );
    assert_eq!(
        app.peek().chat.attachments.is_empty(),
        server_saw_first,
        "only accepted files leave the composer"
    );
    assert_eq!(pending_message(&app.peek()).is_none(), server_saw_first);

    if !server_saw_first {
        let item = app.peek().chat_sessions.pending_sends.items[0].clone();
        assert!(
            item.retry == Retry::Available,
            "verified absence allows a manual retry"
        );
        assert!(set_retry(app, &item, Retry::Requested));
        if model_removed {
            app.with_mut(|s| state::activate(s, 8).unwrap());
        }
        dom.in_scope(ScopeId::APP, || {
            let item = app.peek().chat_sessions.pending_sends.items[0].clone();
            let source = crate::features::run_view::capture(app);
            source.clone().spawn(async move {
                super::super::retry(app, &source, item).await;
            });
        });
        dom.render_immediate_to_vec();
        let sent = submits.borrow();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0], sent[1], "retry must send the identical original");
        assert_eq!(runs.get(), usize::from(!model_removed));
        if model_removed {
            assert!(app.peek().chat.model_unavailable.is_none());
            app.with_mut(|s| state::activate(s, 0).unwrap());
        }
        let state = app.peek();
        assert_eq!(has_pending(&state), model_removed);
        if model_removed {
            assert!(blocked(&state));
            assert!(state.chat.pending_submission.is_some());
            assert!(state.chat.model_unavailable.is_none());
            assert!(state.chat_sessions.pending_sends.items[0].retry == Retry::Observe);
            assert_eq!(state.chat.input, prompt_text());
            assert_eq!(state.chat.attachments.len(), 1);
        }
    }
}
