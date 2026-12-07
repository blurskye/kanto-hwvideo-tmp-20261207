use super::*;
use crate::{
    identity::IdentityService, storage::db::queries::conversations::drafts::tests::Fixture,
};

fn request(chat_id: i64, expected_revision: u64, text: &str) -> SaveComposerDraft {
    SaveComposerDraft {
        chat_id,
        expected_revision,
        text: text.into(),
    }
}
fn failure(error: anyhow::Error) -> DraftFailure {
    *error.downcast_ref::<DraftFailure>().unwrap()
}

#[tokio::test]
async fn exact_bytes_reopen_and_empty_tombstone_block_delayed_prompt_replay() {
    let mut f = Fixture::new().await;
    let text = " \t\r\n雪 e\u{301} 👩‍💻\0\r\n";
    assert_eq!(
        load(&f.db, &f.owner, 0, &f.guard()).await.unwrap().revision,
        0
    );
    let saved = save(&f.caller, request(0, 0, text)).await.unwrap();
    assert_eq!(saved.text.as_bytes(), text.as_bytes());
    assert_eq!(save(&f.caller, request(0, 0, text)).await.unwrap(), saved);
    f.reopen().await;
    assert_eq!(load(&f.db, &f.owner, 0, &f.guard()).await.unwrap(), saved);
    let cleared = save(&f.caller, request(0, 1, "")).await.unwrap();
    assert_eq!(
        cleared,
        ComposerDraft {
            chat_id: 0,
            revision: 2,
            text: String::new()
        }
    );
    assert_eq!(
        failure(save(&f.caller, request(0, 1, text)).await.unwrap_err()),
        DraftFailure::Conflict
    );
    f.reopen().await;
    assert_eq!(load(&f.db, &f.owner, 0, &f.guard()).await.unwrap(), cleared);
    // The losing text is kept for recovery; the draft itself stays cleared.
    assert_eq!(f.branches("owner", 0).await, vec![text.to_string()]);
    assert_eq!(f.counts("owner").await, (1, 1));
}

#[tokio::test]
async fn concurrent_writers_return_one_success_and_keep_the_loser_once() {
    let mut f = Fixture::new().await;
    let (a, b) = tokio::join!(
        save(&f.caller, request(1, 0, "A\r\n")),
        save(&f.caller, request(1, 0, "B 雪\n")),
    );
    let (winner, loser) = match (a, b) {
        (Ok(winner), Err(error)) => {
            assert_eq!(failure(error), DraftFailure::Conflict);
            (winner, "B 雪\n")
        }
        (Err(error), Ok(winner)) => {
            assert_eq!(failure(error), DraftFailure::Conflict);
            (winner, "A\r\n")
        }
        other => panic!("Expected exactly one CAS winner: {other:?}"),
    };
    assert_eq!(winner.revision, 1);
    // Retrying the same losing save keeps one copy.
    assert_eq!(
        failure(save(&f.caller, request(1, 0, loser)).await.unwrap_err()),
        DraftFailure::Conflict
    );
    assert_eq!(f.branches("owner", 1).await, vec![loser.to_string()]);
    f.reopen().await;
    assert_eq!(load(&f.db, &f.owner, 1, &f.guard()).await.unwrap(), winner);
    assert_eq!(f.branches("owner", 1).await, vec![loser.to_string()]);
}

#[tokio::test]
async fn privacy_and_current_chat_project_bot_task_authority_are_not_role_labels() {
    let f = Fixture::new().await;
    save(&f.caller, request(0, 0, "owner private"))
        .await
        .unwrap();
    save(&f.caller, request(1, 0, "owner chat private"))
        .await
        .unwrap();
    let token = f
        .identity
        .issue_session("other", auth_now().unwrap())
        .await
        .unwrap()
        .token;
    let other = f
        .identity
        .authenticate(&token, auth_now().unwrap())
        .await
        .unwrap()
        .unwrap();
    let guard = || {
        let identity = f.identity.clone();
        let token = token.clone();
        let expected = other.clone();
        async move {
            anyhow::ensure!(
                identity.authenticate(&token, auth_now()?).await?.as_ref() == Some(&expected),
                "revoked"
            );
            Ok(())
        }
    };
    assert_eq!(load(&f.db, &other, 0, &guard).await.unwrap().text, "");
    assert_eq!(load(&f.db, &other, 1, &guard).await.unwrap().text, "");
    let other_caller = AuthenticatedCaller::from_session(f.resources(), token.clone())
        .await
        .unwrap();
    save(&other_caller, request(1, 0, "other private"))
        .await
        .unwrap();
    assert_eq!(
        load(&f.db, &f.owner, 1, &f.guard()).await.unwrap().text,
        "owner chat private"
    );
    f.foreign_task().await;
    for chat in [2, 3, 4, 999] {
        assert_eq!(
            failure(load(&f.db, &f.owner, chat, &f.guard()).await.unwrap_err()),
            DraftFailure::Unavailable
        );
        assert_eq!(
            failure(
                save(&f.caller, request(chat, 0, "denied"))
                    .await
                    .unwrap_err()
            ),
            DraftFailure::Unavailable
        );
    }
    let anonymous = || async { anyhow::bail!("no verified session") };
    assert_eq!(
        failure(load(&f.db, &f.owner, 0, &anonymous).await.unwrap_err()),
        DraftFailure::Unauthorized
    );
    assert!(
        AuthenticatedCaller::from_session(f.resources(), "invalid".into())
            .await
            .is_err()
    );
    assert_eq!(f.branches("owner", 2).await.len(), 0);
}

#[tokio::test]
async fn session_revoke_and_user_disable_deny_new_writes_and_existing_streams() {
    let f = Fixture::new().await;
    let mut stream = DraftSubscription::open(f.db.clone(), f.owner.clone(), 0, 0, f.guard())
        .await
        .unwrap();
    assert_eq!(stream.next().await.unwrap().text, "");
    f.identity.revoke_session(&f.token).await.unwrap();
    assert!(stream.next().await.is_none());
    assert_eq!(
        failure(save(&f.caller, request(0, 0, "revoked")).await.unwrap_err()),
        DraftFailure::Unauthorized
    );
    let token = f
        .identity
        .issue_session("owner", auth_now().unwrap())
        .await
        .unwrap()
        .token;
    let identity = f.identity.clone();
    let expected = f.owner.clone();
    let guard = move || {
        let identity = identity.clone();
        let token = token.clone();
        let expected = expected.clone();
        async move {
            anyhow::ensure!(
                identity.authenticate(&token, auth_now()?).await?.as_ref() == Some(&expected),
                "disabled"
            );
            Ok(())
        }
    };
    let mut stream = DraftSubscription::open(f.db.clone(), f.owner.clone(), 0, 0, guard)
        .await
        .unwrap();
    f.disable_owner().await;
    assert!(
        stream.next().await.is_none(),
        "even an unpolled initial snapshot requires current authority"
    );
    assert_eq!(f.counts("owner").await, (0, 0));
}

#[tokio::test]
async fn revoked_while_waiting_for_writer_reservation_cannot_save() {
    let f = Fixture::new().await;
    let bound = Duration::from_secs(5);
    let (caller, waiting) = f.caller_waiting_for_sqlite(bound).await;
    let mut blocker = f.db.write_transaction().await.unwrap();
    let writer = tokio::spawn(async move { save(&caller, request(0, 0, "must not commit")).await });
    tokio::time::timeout(bound, waiting)
        .await
        .expect("draft save never reached SQLite's writer wait")
        .unwrap();
    f.revoke_in_transaction(&mut blocker).await;
    blocker.commit().await.unwrap();
    assert_eq!(
        failure(writer.await.unwrap().unwrap_err()),
        DraftFailure::Unauthorized
    );
    assert_eq!(f.counts("owner").await, (0, 0));
}

#[tokio::test]
async fn streaming_initial_empty_newer_snapshots_reconnect_and_close_have_no_effects() {
    let f = Fixture::new().await;
    let mut first = DraftSubscription::open(f.db.clone(), f.owner.clone(), 1, 99, f.guard())
        .await
        .unwrap();
    assert_eq!(
        first.next().await.unwrap(),
        ComposerDraft {
            chat_id: 1,
            revision: 0,
            text: "".into()
        }
    );
    let one = save(&f.caller, request(1, 0, "one\r\n")).await.unwrap();
    assert_eq!(first.next().await.unwrap(), one);
    // Slow consumers get the complete latest state, not a partial delta/gap.
    save(&f.caller, request(1, 1, "two")).await.unwrap();
    let three = save(&f.caller, request(1, 2, "三\n")).await.unwrap();
    assert_eq!(first.next().await.unwrap(), three);
    drop(first);
    let mut reconnect =
        DraftSubscription::open(f.db.clone(), f.owner.clone(), 1, three.revision, f.guard())
            .await
            .unwrap();
    assert_eq!(
        reconnect.next().await.unwrap(),
        three,
        "initial snapshot even with up-to-date cursor"
    );
    let cleared = save(&f.caller, request(1, 3, "")).await.unwrap();
    assert_eq!(reconnect.next().await.unwrap(), cleared);
    reconnect.deadline = Instant::now();
    assert!(reconnect.next().await.is_none());
    assert_eq!(load(&f.db, &f.owner, 1, &f.guard()).await.unwrap(), cleared);
}

#[tokio::test]
async fn deletion_ends_stream_and_cascades_only_matching_chat_drafts_and_branches() {
    let f = Fixture::new().await;
    save(&f.caller, request(0, 0, "New chat retained"))
        .await
        .unwrap();
    save(&f.caller, request(1, 0, "chat text")).await.unwrap();
    assert!(save(&f.caller, request(1, 0, "losing")).await.is_err());
    let mut stream = DraftSubscription::open(f.db.clone(), f.owner.clone(), 1, 0, f.guard())
        .await
        .unwrap();
    f.delete_chat(1).await;
    assert!(stream.next().await.is_none());
    assert_eq!(f.counts("owner").await, (1, 0));
    assert_eq!(
        failure(load(&f.db, &f.owner, 1, &f.guard()).await.unwrap_err()),
        DraftFailure::Unavailable
    );
    assert_eq!(
        load(&f.db, &f.owner, 0, &f.guard()).await.unwrap().text,
        "New chat retained"
    );
}

#[tokio::test]
async fn unchanged_revision_emits_no_duplicate_and_changed_ownership_discloses_no_empty_frame() {
    let f = Fixture::new().await;
    let mut stream = DraftSubscription::open(f.db.clone(), f.owner.clone(), 1, 0, f.guard())
        .await
        .unwrap();
    assert_eq!(stream.next().await.unwrap().revision, 0);
    save(&f.caller, request(1, 0, "")).await.unwrap();
    assert!(
        stream.poll_snapshot().await.unwrap().is_none(),
        "unchanged empty state is not repeatedly published"
    );
    save(&f.caller, request(1, 0, "private")).await.unwrap();
    let mut stream = DraftSubscription::open(f.db.clone(), f.owner.clone(), 1, 0, f.guard())
        .await
        .unwrap();
    f.change_chat_to_foreign_project(1).await;
    assert!(stream.next().await.is_none());
    assert_eq!(
        failure(load(&f.db, &f.owner, 1, &f.guard()).await.unwrap_err()),
        DraftFailure::Unavailable
    );
    assert_eq!(
        failure(save(&f.caller, request(1, 1, "denied")).await.unwrap_err()),
        DraftFailure::Unavailable
    );
    assert_eq!(
        f.counts("owner").await,
        (1, 0),
        "authority loss never deletes private text"
    );
}

#[tokio::test]
async fn byte_bound_invalid_scope_revision_and_revision_exhaustion_fail_closed() {
    let f = Fixture::new().await;
    let text = "雪".repeat(MAX_COMPOSER_DRAFT_BYTES / 3) + "x";
    assert_eq!(text.len(), MAX_COMPOSER_DRAFT_BYTES);
    let saved = save(&f.caller, request(0, 0, &text)).await.unwrap();
    for invalid in [
        request(0, 1, &(text + "x")),
        request(-1, 0, "x"),
        request(0, u64::MAX, "x"),
    ] {
        assert_eq!(
            failure(save(&f.caller, invalid).await.unwrap_err()),
            DraftFailure::Invalid
        );
    }
    assert_eq!(load(&f.db, &f.owner, 0, &f.guard()).await.unwrap(), saved);
    f.set_revision(i64::MAX).await;
    assert_eq!(
        failure(
            save(&f.caller, request(0, i64::MAX as u64, "changed"),)
                .await
                .unwrap_err()
        ),
        DraftFailure::Capacity
    );
}

#[tokio::test]
async fn repeated_conflicts_keep_only_the_newest_losing_texts() {
    let f = Fixture::new().await;
    let mut revision = 0;
    for index in 0..80 {
        let winner = save(&f.caller, request(0, revision, &format!("winner {index}")))
            .await
            .unwrap();
        assert_eq!(
            failure(
                save(&f.caller, request(0, revision, &format!("loser {index}")),)
                    .await
                    .unwrap_err()
            ),
            DraftFailure::Conflict
        );
        assert_eq!(load(&f.db, &f.owner, 0, &f.guard()).await.unwrap(), winner);
        revision = winner.revision;
    }
    let kept = f.branches("owner", 0).await;
    assert_eq!(kept.len(), MAX_RECOVERED_DRAFTS as usize);
    assert_eq!(kept.first().unwrap(), "loser 48");
    assert_eq!(kept.last().unwrap(), "loser 79");
}

#[tokio::test]
async fn a_draft_sent_while_another_save_was_out_carries_the_sent_text_and_the_chat_model() {
    let f = Fixture::new().await;
    let pool = f.db.sqlite_pool().unwrap();
    let sent = save(&f.caller, request(1, 0, "first ask")).await.unwrap();
    // The draft is sent: its user message, the receipt that consumed it, the clear.
    let message: i64 = sqlx::query_scalar(
        "insert into messages(chat_id,role,content) values(1,'user','first ask') returning id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("insert into composer_submission_receipts(runtime_id,principal_id,nonce,fingerprint_version,intent_fingerprint,original_chat_id,run_id,chat_id,user_message_id,original_title,accepted_at,draft_disposition,draft_chat_id,draft_revision,resulting_draft_revision) values('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','owner','submission-nonce-01',1,zeroblob(32),1,'sent-run',1,$1,'ordinary',1,'consumed',1,$2,$3)")
        .bind(message)
        .bind(sent.revision as i64)
        .bind(sent.revision as i64 + 1)
        .execute(pool)
        .await
        .unwrap();
    let cleared = save(&f.caller, request(1, sent.revision, ""))
        .await
        .unwrap();
    sqlx::query("insert into chat_runtime_selections(chat_id,agent_id,provider_id,model_id,thinking_variant) values(1,'lead','custom','model-a','default')")
        .execute(pool)
        .await
        .unwrap();
    // A device still on the sent revision saves its edit and loses.
    save(&f.caller, request(1, sent.revision, "first ask, edited"))
        .await
        .unwrap_err();
    // A later loss crosses no submission.
    save(&f.caller, request(1, cleared.revision, "newer"))
        .await
        .unwrap();
    save(&f.caller, request(1, cleared.revision, "plain loser"))
        .await
        .unwrap_err();
    // A New chat draft that was never sent has no model.
    save(&f.caller, request(0, 0, "home")).await.unwrap();
    save(&f.caller, request(0, 0, "home lost"))
        .await
        .unwrap_err();
    let page = recovered(&f.caller, None).await.unwrap();
    let [home, plain, edited] = &page.drafts[..] else {
        panic!("three recovered drafts: {:?}", page.drafts);
    };
    assert_eq!(
        (
            edited.text.as_str(),
            edited.interrupted,
            edited.unconfirmed_text.as_deref()
        ),
        ("first ask, edited", true, Some("first ask"))
    );
    assert_eq!(
        (
            plain.text.as_str(),
            plain.interrupted,
            plain.unconfirmed_text.as_deref()
        ),
        ("plain loser", false, None)
    );
    for draft in [plain, edited] {
        assert_eq!(
            (draft.provider_id.as_deref(), draft.model_id.as_deref()),
            (Some("custom"), Some("model-a"))
        );
    }
    assert_eq!(
        (home.text.as_str(), home.interrupted, &home.model_id),
        ("home lost", false, &None)
    );
}

#[tokio::test]
async fn recovered_drafts_page_newest_first_and_discard_only_the_owners() {
    let f = Fixture::new().await;
    let mut revision = 0;
    for index in 0..10 {
        let winner = save(&f.caller, request(0, revision, &format!("winner {index}")))
            .await
            .unwrap();
        save(&f.caller, request(0, revision, &format!("lost {index}")))
            .await
            .unwrap_err();
        revision = winner.revision;
    }
    save(&f.caller, request(1, 0, "chat text")).await.unwrap();
    save(&f.caller, request(1, 0, "chat lost"))
        .await
        .unwrap_err();
    let first = recovered(&f.caller, None).await.unwrap();
    assert_eq!(first.total, 11);
    assert_eq!(first.drafts.len(), RECOVERED_DRAFT_PAGE);
    assert_eq!(first.drafts[0].text, "chat lost");
    assert_eq!(first.drafts[0].chat_id, 1);
    assert!(first.drafts[0].chat_title.is_some());
    assert_eq!(first.drafts[1].text, "lost 9");
    assert_eq!(
        (first.drafts[1].chat_id, &first.drafts[1].chat_title),
        (0, &None)
    );
    let second = recovered(&f.caller, first.next).await.unwrap();
    assert_eq!(
        second
            .drafts
            .iter()
            .map(|d| d.text.as_str())
            .collect::<Vec<_>>(),
        ["lost 2", "lost 1", "lost 0"]
    );
    assert_eq!(second.next, None);
    discard_recovered(&f.caller, first.drafts[0].id)
        .await
        .unwrap();
    assert_eq!(
        failure(
            discard_recovered(&f.caller, first.drafts[0].id)
                .await
                .unwrap_err()
        ),
        DraftFailure::Unavailable
    );
    assert_eq!(recovered(&f.caller, None).await.unwrap().total, 10);
    assert_eq!(
        failure(recovered(&f.caller, Some(0)).await.unwrap_err()),
        DraftFailure::Invalid
    );
}

#[tokio::test]
async fn draft_slot_and_aggregate_byte_limits_preserve_existing_rows() {
    let f = Fixture::new().await;
    f.fill_draft_slots(MAX_DRAFT_SLOTS).await;
    assert_eq!(
        failure(
            save(&f.caller, request(0, 0, "overflow"))
                .await
                .unwrap_err()
        ),
        DraftFailure::Capacity
    );
    assert_eq!(f.counts("owner").await, (MAX_DRAFT_SLOTS, 0));
    // A full slot quota still permits saving/clearing an existing slot.
    assert_eq!(
        save(&f.caller, request(10, 1, "retained"))
            .await
            .unwrap()
            .revision,
        2
    );
    for chat in 10..10 + MAX_DRAFT_SLOTS {
        save(&f.caller, request(chat, if chat == 10 { 2 } else { 1 }, ""))
            .await
            .unwrap();
    }
    assert!(save(&f.caller, request(0, 0, "reused")).await.is_ok());
    assert_eq!(
        failure(save(&f.caller, request(11, 1, "stale")).await.unwrap_err()),
        DraftFailure::Conflict
    );
    let f = Fixture::new().await;
    f.owned_chats(42).await;
    let text = "x".repeat(MAX_COMPOSER_DRAFT_BYTES);
    for chat in 10..42 {
        save(&f.caller, request(chat, 0, &text)).await.unwrap();
    }
    assert_eq!(
        failure(
            save(&f.caller, request(42, 0, "overflow"))
                .await
                .unwrap_err()
        ),
        DraftFailure::Capacity
    );
    assert_eq!(
        load(&f.db, &f.owner, 10, &f.guard()).await.unwrap().text,
        text
    );
    save(&f.caller, request(10, 1, "")).await.unwrap();
    assert!(save(&f.caller, request(42, 0, "now fits")).await.is_ok());
}

#[tokio::test]
async fn stale_clear_cannot_erase_newer_keystrokes_and_future_same_text_is_not_a_valid_ack() {
    let f = Fixture::new().await;
    let accepted = save(&f.caller, request(0, 0, "submitted")).await.unwrap();
    let newer = save(&f.caller, request(0, 1, "new keystrokes"))
        .await
        .unwrap();
    assert_eq!(
        accepted.revision, 1,
        "an earlier ack remains bound to its own bytes"
    );
    assert_eq!(
        failure(save(&f.caller, request(0, 1, "")).await.unwrap_err()),
        DraftFailure::Conflict
    );
    assert_eq!(
        failure(
            save(&f.caller, request(0, 99, &newer.text))
                .await
                .unwrap_err()
        ),
        DraftFailure::Conflict
    );
    assert_eq!(load(&f.db, &f.owner, 0, &f.guard()).await.unwrap(), newer);
    assert!(
        f.branches("owner", 0).await.is_empty(),
        "empty clears/same canonical text create no visible empty branch"
    );
}

#[tokio::test]
async fn enabled_viewer_session_cannot_use_legacy_installation_chat_policy() {
    let f = Fixture::new().await;
    let token = f
        .identity
        .issue_session("viewer", auth_now().unwrap())
        .await
        .unwrap()
        .token;
    let viewer = f
        .identity
        .authenticate(&token, auth_now().unwrap())
        .await
        .unwrap()
        .unwrap();
    let guard = || {
        let identity = f.identity.clone();
        let token = token.clone();
        let expected = viewer.clone();
        async move {
            anyhow::ensure!(
                identity.authenticate(&token, auth_now()?).await?.as_ref() == Some(&expected),
                "revoked"
            );
            Ok(())
        }
    };
    assert_eq!(
        failure(load(&f.db, &viewer, 1, &guard).await.unwrap_err()),
        DraftFailure::Unavailable
    );
    assert!(AuthenticatedCaller::from_session(f.resources(), token)
        .await
        .is_err());
    assert_eq!(f.counts("viewer").await, (0, 0));
}

#[tokio::test]
async fn exact_device_proof_revocation_stops_stream_and_write() {
    let f = Fixture::new().await;
    let machines =
        crate::machines::MachineService::new(f.db.clone(), IdentityService::new(f.db.clone()));
    let now = auth_now().unwrap();
    let root = crate::storage::db::test_support::TestDirectory::new();
    let path = root.to_path_buf();
    let store =
        crate::storage::installed::DurableStore::from_test_database(f.db.clone(), path.clone());
    let resources = crate::resources::RuntimeResources::from_store(store, &path).unwrap();
    let pairing_caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    let invite = "invite_AAAAAAAAAAAAAAAAAAAA";
    let device = "dev_AAAAAAAAAAAAAAAAAAAA";
    let endpoint = "a".repeat(64);
    machines
        .create_pairing_invitation(
            &pairing_caller,
            invite,
            &crate::machines::secret_hash(&[1; 32]),
            now + 60,
            now,
        )
        .await
        .unwrap();
    machines
        .pair_device(
            invite, &[1; 32], &endpoint, device, "Fixture", &[3; 32], now,
        )
        .await
        .unwrap();
    let proof = machines
        .authenticate_device_authority(&endpoint, device, &[3; 32], now)
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_device(f.resources(), proof.clone())
        .await
        .unwrap();
    let guard = move || {
        let proof = proof.clone();
        async move { proof.revalidate().await }
    };
    let mut stream = DraftSubscription::open(f.db.clone(), f.owner.clone(), 0, 0, &guard)
        .await
        .unwrap();
    assert_eq!(stream.next().await.unwrap().revision, 0);
    machines
        .revoke_device(&pairing_caller, device)
        .await
        .unwrap();
    assert!(stream.next().await.is_none());
    assert_eq!(
        failure(
            save(&caller, request(0, 0, "revoked device"))
                .await
                .unwrap_err()
        ),
        DraftFailure::Unauthorized
    );
}
