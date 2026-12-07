//! Real injected-clock occurrence consumer; callback deliberately fails before
//! any effect to test a refused admission, never fabricates a work receipt.
use super::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};

async fn tick_at(
    database: &Database,
    lifecycle: &Arc<RuntimeLifecycle>,
    calendar: &dyn Calendar,
    admission: &ScheduleAdmission,
    due_after: &str,
    ready_after: i64,
    now: i64,
) -> anyhow::Result<(String, i64)> {
    q::recover(database, 0).await?;
    q::resolve_absent_after_restart(database).await?;
    let due = observe_due_at(database, lifecycle, calendar, due_after, now, 0).await?;
    let ready = admit_ready(database, lifecycle, admission, ready_after).await?;
    Ok((due, ready))
}

fn admission(
    calls: Arc<AtomicUsize>,
    seen: Arc<Mutex<Vec<kanto_contracts::tasks::SubmitTask>>>,
) -> ScheduleAdmission {
    Arc::new(move |principal, submission| {
        let calls = calls.clone();
        let seen = seen.clone();
        Box::pin(async move {
            assert_eq!(principal.user_id(), "owner");
            assert!(principal.is_admin());
            seen.lock().unwrap().push(submission.intent().clone());
            calls.fetch_add(1, Ordering::SeqCst);
            anyhow::bail!("Deliberate test-only refusal before any effects")
        })
    })
}
#[tokio::test]
async fn due_occurrence_admits_at_saved_access_and_never_replays_a_refusal() {
    let db = q::tests::fixture().await;
    let row = q::tests::runnable(&db).await;
    let mut definition = row.definition.clone();
    definition.access_scope = kanto_contracts::runs::access::AccessScope::AutoReview;
    let mut tx = db.write_transaction().await.unwrap();
    q::save(
        &mut tx,
        "owner",
        &kanto_contracts::schedules::SaveSchedule {
            id: row.id.clone(),
            expected_revision: row.revision,
            definition: definition.clone(),
        },
        row.next_at,
        0,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let admit = admission(calls.clone(), seen.clone());
    let lifecycle = RuntimeLifecycle::new_shared();
    // The due run needs no manual action, even with tool calls and write access.
    tick_at(
        &db,
        &lifecycle,
        &super::super::calendar::FixedCalendar,
        &admit,
        "",
        0,
        32400,
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let input = seen.lock().unwrap()[0].clone();
    assert_eq!(
        input.request.prompt.as_bytes(),
        row.definition.prompt.as_bytes()
    );
    assert_eq!(input.limits, definition.limits);
    assert_eq!(input.request.access_scope, definition.access_scope);
    for now in [32401, 32402, 32403] {
        tick_at(
            &db,
            &lifecycle,
            &super::super::calendar::FixedCalendar,
            &admit,
            "",
            0,
            now,
        )
        .await
        .unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let mut tx = db.transaction().await.unwrap();
    let o = q::find_occurrence(
        &mut tx,
        "owner",
        &super::super::stable_id(&row.id, row.revision + 1, "timed/32400"),
    )
    .await
    .unwrap()
    .unwrap();
    // No task receipt exists; a failed admission is not a human blocker.
    assert_eq!(o.view.state, OccurrenceState::Blocked);
    tx.commit().await.unwrap();
    let activity = q::activity_page(&db, "owner", &row.id, None).await.unwrap();
    assert_eq!(activity[0].1.outcome, Some(ScheduleOutcome::Failed));
}
#[tokio::test]
async fn due_bot_schedule_leaves_bot_asks_to_the_run() {
    let db = q::tests::fixture().await;
    let row = q::tests::runnable(&db).await;
    use crate::storage::db::test_support::execute;
    execute(&db, "insert into bots(id,principal_id,name,icon,agent_id,ask_first,created_at) values('bot','owner','Bot','bot','coding','[\"commands\"]',0)")
        .await.unwrap();
    let mut definition = row.definition.clone();
    definition.bot_id = Some("bot".into());
    let mut tx = db.write_transaction().await.unwrap();
    q::save(
        &mut tx,
        "owner",
        &kanto_contracts::schedules::SaveSchedule {
            id: row.id.clone(),
            expected_revision: row.revision,
            definition,
        },
        row.next_at,
        0,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let admit = admission(calls.clone(), Arc::new(Mutex::new(Vec::new())));
    let lifecycle = RuntimeLifecycle::new_shared();
    tick_at(
        &db,
        &lifecycle,
        &super::super::calendar::FixedCalendar,
        &admit,
        "",
        0,
        32400,
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn completed_attempt_with_unconfirmed_lookup_is_resolved_on_the_next_tick() {
    let db = q::tests::fixture().await;
    let row = q::tests::runnable(&db).await;
    super::super::claim_due(&db, &super::super::calendar::FixedCalendar, &row, 32400, 0)
        .await
        .unwrap();
    let id = super::super::stable_id(&row.id, row.revision, "timed/32400");
    let mut tx = db.write_transaction().await.unwrap();
    let occurrence = q::find_occurrence(&mut tx, "owner", &id)
        .await
        .unwrap()
        .unwrap();
    assert!(q::begin_admission(&mut tx, &occurrence).await.unwrap());
    tx.commit().await.unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let admit = admission(calls.clone(), Arc::new(Mutex::new(vec![])));
    tick_at(
        &db,
        &RuntimeLifecycle::new_shared(),
        &super::super::calendar::FixedCalendar,
        &admit,
        "",
        0,
        32401,
    )
    .await
    .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        q::find_occurrence(&mut tx, "owner", &id)
            .await
            .unwrap()
            .unwrap()
            .view
            .state,
        OccurrenceState::Blocked
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn stopped_lifecycle_and_revoked_owner_never_invoke_common_acceptance() {
    use super::super::calendar::FixedCalendar;
    use crate::storage::db::test_support::execute;

    for (stopped, revoked, expected_calls, expected_state) in [
        (true, false, 0, OccurrenceState::Queued),
        (false, true, 0, OccurrenceState::Blocked),
        (false, false, 1, OccurrenceState::Blocked),
    ] {
        let db = q::tests::fixture().await;
        let row = q::tests::runnable(&db).await;
        assert!(super::super::claim_due(&db, &FixedCalendar, &row, 32400, 0)
            .await
            .unwrap());
        let activity = q::activity_page(&db, "owner", &row.id, None).await.unwrap();
        assert_eq!(activity.len(), 1);
        assert_eq!(activity[0].1.state, OccurrenceState::Queued);
        let calls = Arc::new(AtomicUsize::new(0));
        let admit = admission(calls.clone(), Arc::new(Mutex::new(Vec::new())));
        let lifecycle = RuntimeLifecycle::new_shared();
        if revoked {
            execute(&db, "update users set role='user' where id='owner'")
                .await
                .unwrap();
        }
        if stopped {
            lifecycle.request_stop();
        }
        tick_at(&db, &lifecycle, &FixedCalendar, &admit, "", 0, 32401)
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), expected_calls);
        let mut tx = db.transaction().await.unwrap();
        let occurrence = q::find_occurrence(&mut tx, "owner", &activity[0].1.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(occurrence.view.state, expected_state);
    }
}

#[tokio::test]
async fn pending_confirmation_survives_overlap_and_only_the_owner_can_settle_it() {
    use kanto_contracts::schedules::{
        DecideScheduleOccurrence, SaveSchedule, ScheduleApproval, ScheduleDecision,
        ScheduleMutation,
    };
    let db = q::tests::fixture().await;
    let mut definition = q::tests::definition();
    definition.selection = q::tests::available_direct_selection(&db).await;
    definition.approval = ScheduleApproval::AskEachTime;
    let row = q::tests::insert_definition(&db, definition).await;
    let owner = db.owner().await;
    let other = db.caller("other").await;
    let life = RuntimeLifecycle::new_shared();
    let calls = Arc::new(AtomicUsize::new(0));
    let admit = admission(calls.clone(), Arc::new(Mutex::new(Vec::new())));
    let calendar = &super::super::calendar::FixedCalendar;
    for now in [32400, 118800] {
        tick_at(&db, &life, calendar, &admit, "", 0, now)
            .await
            .unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let history = q::activity_page(&db, "owner", &row.id, None).await.unwrap();
    assert_eq!(history[0].1.state, OccurrenceState::Skipped);
    let pending = &history[1].1;
    assert_eq!(pending.state, OccurrenceState::PendingConfirmation);
    let attention = q::pending_attention(&db, "owner").await.unwrap();
    assert_eq!(attention.len(), 1);
    assert_eq!(attention[0].2, pending.id);
    assert!(q::pending_attention(&db, "other").await.unwrap().is_empty());
    let input = DecideScheduleOccurrence {
        target: ScheduleMutation {
            id: row.id.clone(),
            expected_revision: row.revision,
        },
        occurrence_id: pending.id.clone(),
        decision: ScheduleDecision::Confirm,
    };
    assert!(super::super::decide_occurrence(&other, input.clone())
        .await
        .is_err());
    for _ in 0..2 {
        let response = super::super::decide_occurrence(&owner, input.clone())
            .await
            .unwrap();
        assert_eq!(response.state, OccurrenceState::Queued);
    }
    tick_at(&db, &life, calendar, &admit, "", 0, 118801)
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(q::pending_attention(&db, "owner").await.unwrap().is_empty());

    let mut tx = db.write_transaction().await.unwrap();
    q::save(
        &mut tx,
        "owner",
        &SaveSchedule {
            id: row.id.clone(),
            expected_revision: row.revision,
            definition: row.definition.clone(),
        },
        Some(205200),
        118802,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    tick_at(&db, &life, calendar, &admit, "", 0, 205200)
        .await
        .unwrap();
    let pending = q::activity_page(&db, "owner", &row.id, None)
        .await
        .unwrap()
        .remove(0)
        .1;
    let skip = DecideScheduleOccurrence {
        target: ScheduleMutation {
            id: row.id,
            expected_revision: row.revision + 1,
        },
        occurrence_id: pending.id,
        decision: ScheduleDecision::Skip,
    };
    for _ in 0..2 {
        assert_eq!(
            super::super::decide_occurrence(&owner, skip.clone())
                .await
                .unwrap()
                .state,
            OccurrenceState::Skipped
        );
    }
    tick_at(&db, &life, calendar, &admit, "", 0, 205201)
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
