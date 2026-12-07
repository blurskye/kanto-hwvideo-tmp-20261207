//! Canonical disposable SQL owner probes.
use super::*;
use crate::{
    runs::lifecycle::TerminalStatus,
    storage::db::{
        queries::{
            runs,
            schedules::{self, tests as scheduled},
        },
        Database,
    },
};
use kanto_contracts::{schedules::OccurrenceState, tasks::TaskHandle};

async fn fixture() -> scheduled::Fixture {
    let db = scheduled::fixture().await;
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('alice','Alice','admin',true,1,1),('bob','Bob','user',true,1,1)").execute(db.pool()).await.unwrap();
    db
}
async fn events(db: &Database, principal: &str) -> NotificationPage {
    let mut tx = db.transaction().await.unwrap();
    let p = page(&mut tx, principal, "r", Some(0), 32).await.unwrap();
    tx.commit().await.unwrap();
    p
}
async fn accepted(db: &Database, occurrence: &str, with_capture: bool) -> TaskHandle {
    let row = scheduled::inserted(db).await;
    let mut tx = db.write_transaction().await.unwrap();
    let hash = crate::schedules::request_hash(&row.definition).unwrap();
    assert!(schedules::insert_occurrence(
        &mut tx,
        &row,
        &schedules::NewOccurrence {
            id: occurrence,
            operation: occurrence,
            intent_hash: &hash,
            due: 1,
            now: 1,
            omitted: 0,
            state: OccurrenceState::Admitting,
            reason: None,
            manual_key: None,
        }
    )
    .await
    .unwrap());
    let o = schedules::find_occurrence(&mut tx, "owner", occurrence)
        .await
        .unwrap()
        .unwrap();
    scheduled::accepted_task_in(&mut tx, &o, "accepted-run", 7, 9, with_capture).await;
    tx.commit().await.unwrap();
    TaskHandle {
        task_id: 7,
        chat_id: 9,
        run_id: "accepted-run".into(),
    }
}
#[tokio::test]
async fn publication_rolls_back_with_settlement_and_deduplicates_same_fact() {
    let db = fixture().await;
    let mut signals = db.signals().subscribe();
    let mut tx = db.write_transaction().await.unwrap();
    enqueue(&mut tx, "alice", "run:1", NotificationKind::Completion)
        .await
        .unwrap();
    assert!(signals.try_recv().is_err());
    tx.rollback().await.unwrap();
    assert!(signals.try_recv().is_err());
    assert!(events(&db, "alice").await.events.is_empty());
    let mut tx = db.write_transaction().await.unwrap();
    enqueue(&mut tx, "alice", "run:1", NotificationKind::Completion)
        .await
        .unwrap();
    enqueue(&mut tx, "alice", "run:1", NotificationKind::Completion)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let p = events(&db, "alice").await;
    assert_eq!(p.events.len(), 1);
    let signal = signals.try_recv().unwrap();
    assert_eq!(signal.principal, "alice");
    assert_eq!(
        signal.event,
        AppEvent::DataChanged {
            domain: ChangeDomain::Notifications
        }
    );
    assert!(signals.try_recv().is_err());
    let mut tx = db.write_transaction().await.unwrap();
    enqueue(&mut tx, "alice", "run:1", NotificationKind::Completion)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(signals.try_recv().is_err());
    assert!(p.valid_for(Some(0), 32));
    assert!(events(&db, "bob").await.events.is_empty());
    let mut tx = db.transaction().await.unwrap();
    let baseline = page(&mut tx, "alice", "r", None, 32).await.unwrap();
    assert!(baseline.events.is_empty());
    assert_eq!(baseline.next, p.next);
}
#[tokio::test]
async fn winning_terminal_and_late_schedule_binding_publish_only_factual_once() {
    let db = fixture().await;
    let handle = accepted(&db, "occurrence", true).await;
    let mut signals = db.signals().subscribe();
    // Completion wins before the schedule dispatcher receives its task ACK.
    assert!(
        runs::finish_agent_run(&db, &handle.run_id, TerminalStatus::Completed, None, &[])
            .await
            .unwrap()
    );
    let p = events(&db, "owner").await;
    assert_eq!(p.events.len(), 1);
    assert_eq!(p.events[0].kind, NotificationKind::Completion);
    schedules::bind_work(&db, "occurrence", &handle)
        .await
        .unwrap();
    schedules::bind_work(&db, "occurrence", &handle)
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    publish_run_settlement(&mut tx, &handle.run_id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(
        !runs::finish_agent_run(&db, &handle.run_id, TerminalStatus::Failed, None, &[])
            .await
            .unwrap()
    );
    let p = events(&db, "owner").await;
    assert_eq!(p.events.len(), 2);
    assert_eq!(p.events[1].kind, NotificationKind::Schedule);
    assert_eq!(p.events[1].event_id, "schedule-result:occurrence");
    let pages = std::iter::from_fn(|| signals.try_recv().ok())
        .filter(|signal| {
            signal.event
                == (AppEvent::DataChanged {
                    domain: ChangeDomain::Notifications,
                })
        })
        .map(|signal| signal.principal)
        .collect::<Vec<_>>();
    assert_eq!(pages, ["owner", "owner"]);
    let results: i64 =
        sqlx::query_scalar("select count(*) from task_results where run_id='accepted-run'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(results, 1);
}
#[tokio::test]
async fn notification_or_result_rejection_rolls_back_actual_winning_finish_writer() {
    let db = fixture().await;
    let handle = accepted(&db, "occurrence", true).await;
    // Literal destructive rollback probes must stay real, not source assertions.
    sqlx::query("create trigger reject_notification before insert on device_committed_notifications begin select raise(abort,'fixture rejection'); end").execute(db.pool()).await.unwrap();
    assert!(runs::finish_agent_run(
        &db,
        &handle.run_id,
        TerminalStatus::Completed,
        None,
        &["{\"type\":\"run_completed\"}".into()]
    )
    .await
    .is_err());
    for query in [
        "select count(*) from task_results",
        "select count(*) from device_committed_notifications",
        "select count(*) from agent_run_events",
    ] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(query)
                .fetch_one(db.pool())
                .await
                .unwrap(),
            0
        );
    }
    assert_eq!(
        runs::agent_run_status(&db, &handle.run_id)
            .await
            .unwrap()
            .as_deref(),
        Some("running")
    );
    sqlx::query("drop trigger reject_notification")
        .execute(db.pool())
        .await
        .unwrap();
    crate::storage::db::test_support::reject_task_results(&db).await;
    assert!(
        runs::finish_agent_run(&db, &handle.run_id, TerminalStatus::Completed, None, &[])
            .await
            .is_err()
    );
    assert!(events(&db, "owner").await.events.is_empty());
    assert_eq!(
        runs::agent_run_status(&db, &handle.run_id)
            .await
            .unwrap()
            .as_deref(),
        Some("running")
    );
    sqlx::query("drop trigger reject_result")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(
        runs::finish_agent_run(&db, &handle.run_id, TerminalStatus::Completed, None, &[])
            .await
            .unwrap()
    );
}
#[tokio::test]
async fn restart_reconciliation_publishes_fast_terminal_once_but_baseline_never_replays_history() {
    let db = fixture().await;
    let handle = accepted(&db, "lost-ack", true).await;
    assert!(
        runs::finish_agent_run(&db, &handle.run_id, TerminalStatus::Failed, None, &[])
            .await
            .unwrap()
    );
    schedules::recover(&db, 0).await.unwrap();
    schedules::recover(&db, 0).await.unwrap();
    let p = events(&db, "owner").await;
    assert_eq!(p.events.len(), 2);
    assert_eq!(p.events[1].kind, NotificationKind::Schedule);
    let mut tx = db.transaction().await.unwrap();
    let initial = page(&mut tx, "owner", "r", None, 32).await.unwrap();
    assert!(initial.events.is_empty());
    assert_eq!(initial.baseline, p.next);
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    enqueue(&mut tx, "owner", "question:new", NotificationKind::Question)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    let reconnect = page(&mut tx, "owner", "r", Some(initial.next), 32)
        .await
        .unwrap();
    assert_eq!(reconnect.events.len(), 1);
    assert_eq!(reconnect.events[0].event_id, "question:new");
}
#[tokio::test]
async fn ordinary_operation_match_without_atomic_capture_never_publishes_schedule_result() {
    let db = fixture().await;
    let handle = accepted(&db, "ordinary-collision", false).await;
    assert!(
        runs::finish_agent_run(&db, &handle.run_id, TerminalStatus::Completed, None, &[])
            .await
            .unwrap()
    );
    // Model a historical/untrusted binding, without legitimizing it via recovery.
    sqlx::query("update prompt_schedule_occurrences set state='submitted',task_id=7,chat_id=9,run_id='accepted-run' where id='ordinary-collision'").execute(db.pool()).await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    publish_schedule_result_in(&mut tx, "ordinary-collision")
        .await
        .unwrap();
    publish_run_settlement(&mut tx, &handle.run_id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let p = events(&db, "owner").await;
    assert_eq!(p.events.len(), 1);
    assert_eq!(p.events[0].kind, NotificationKind::Completion);
}
#[tokio::test]
async fn cancellation_interruption_legacy_and_revoked_principal_never_become_completion() {
    let db = fixture().await;
    for (id, terminal) in [
        ("cancelled", TerminalStatus::Cancelled),
        ("interrupted", TerminalStatus::Interrupted),
    ] {
        runs::submissions::fixture::insert_agent_run(
            &db,
            id,
            1,
            r#"{"execution_principal":"alice"}"#,
        )
        .await
        .unwrap();
        assert!(runs::finish_agent_run(&db, id, terminal, None, &[])
            .await
            .unwrap());
        assert!(
            !runs::finish_agent_run(&db, id, TerminalStatus::Completed, None, &[])
                .await
                .unwrap()
        );
    }
    for (id, json) in [
        ("legacy", "{}"),
        ("invalid-legacy", "not JSON"),
        ("non-text", r#"{"execution_principal":7}"#),
    ] {
        runs::submissions::fixture::insert_agent_run(&db, id, 1, json)
            .await
            .unwrap();
        assert!(
            runs::finish_agent_run(&db, id, TerminalStatus::Completed, None, &[])
                .await
                .unwrap()
        );
    }
    runs::submissions::fixture::insert_agent_run(
        &db,
        "revoked",
        1,
        r#"{"execution_principal":"alice"}"#,
    )
    .await
    .unwrap();
    sqlx::query("update users set enabled=false where id='alice'")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(
        runs::finish_agent_run(&db, "revoked", TerminalStatus::Completed, None, &[])
            .await
            .unwrap()
    );
    assert!(events(&db, "bob").await.events.is_empty());
    let count: i64 = sqlx::query_scalar("select count(*) from device_committed_notifications")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}
#[tokio::test]
async fn page_bound_and_current_revocation_are_real_database_predicates() {
    let db = fixture().await;
    let mut tx = db.write_transaction().await.unwrap();
    for i in 0..40 {
        enqueue(
            &mut tx,
            "bob",
            &format!("attention:{i}"),
            NotificationKind::Question,
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    authorize(&mut tx, "bob").await.unwrap();
    let p = page(&mut tx, "bob", "r", Some(0), 32).await.unwrap();
    assert_eq!(p.events.len(), 32);
    assert!(p.more);
    assert!(p.valid_for(Some(0), 32));
    let next = page(&mut tx, "bob", "r", Some(p.next), 32).await.unwrap();
    assert_eq!(next.events.len(), 8);
    assert!(!next.more);
    for (after, limit, runtime) in [
        (Some(0), 0, "r"),
        (Some(0), 33, "r"),
        (Some(u64::MAX), 32, "r"),
        (Some(next.baseline + 1), 32, "r"),
        (Some(0), 32, ""),
    ] {
        assert!(page(&mut tx, "bob", runtime, after, limit).await.is_err());
    }
    tx.rollback().await.unwrap();
    sqlx::query("update users set enabled=false where id='bob'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(authorize(&mut tx, "bob").await.is_err());
    assert!(page(&mut tx, "bob", "r", Some(0), 32).await.is_err());
    enqueue(&mut tx, "bob", "after-revoke", NotificationKind::Failure)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "select count(*) from device_committed_notifications where event_id='after-revoke'"
        )
        .fetch_one(db.pool())
        .await
        .unwrap(),
        0
    );
}

#[tokio::test]
async fn scheduled_outcomes_use_committed_facts_even_when_binding_loses_the_race() {
    use kanto_contracts::{
        providers::ProviderFailureReason,
        runs::AgentEvent,
        schedules::{ResultDelivery, ScheduleOutcome},
    };
    for (report, event, terminal, expected) in [
        (
            false,
            None,
            TerminalStatus::Completed,
            ScheduleOutcome::Done,
        ),
        (
            true,
            None,
            TerminalStatus::Completed,
            ScheduleOutcome::NothingChanged,
        ),
        (
            true,
            Some(AgentEvent::RetryScheduled {
                turn: 0,
                attempt: 1,
                max: 2,
                delay_ms: 100,
                reason: ProviderFailureReason::Overloaded,
                user_started: false,
            }),
            TerminalStatus::Completed,
            ScheduleOutcome::Failed,
        ),
        (
            false,
            Some(AgentEvent::ToolResult {
                call_id: "broken".into(),
                name: "fixture".into(),
                target: None,
                presentation_json: None,
                output: "tool error".into(),
                ok: false,
                outcome: None,
                duration_ms: None,
            }),
            TerminalStatus::Completed,
            ScheduleOutcome::Failed,
        ),
        (
            true,
            Some(AgentEvent::Error {
                message: "503".into(),
            }),
            TerminalStatus::Failed,
            ScheduleOutcome::Failed,
        ),
    ] {
        let db = fixture().await;
        let handle = accepted(&db, "outcome", true).await;
        let result: i64 = sqlx::query_scalar(
            "insert into messages(chat_id,role,content) values(9,'assistant','Done') returning id",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        if report {
            assert!(schedules::report_no_change(&db, &handle.run_id)
                .await
                .unwrap());
        }
        if let Some(event) = event {
            crate::runs::events::append_event(&db, &handle.run_id, &event)
                .await
                .unwrap();
        }
        assert!(
            crate::runs::lifecycle::settle(&db, &handle.run_id, terminal, None)
                .await
                .unwrap()
        );
        assert!(
            !crate::runs::lifecycle::settle(&db, &handle.run_id, terminal, None)
                .await
                .unwrap()
        );
        schedules::bind_work(&db, "outcome", &handle).await.unwrap();
        schedules::bind_work(&db, "outcome", &handle).await.unwrap();
        let rows =
            schedules::activity_page(&db, "owner", "00000000-0000-4000-8000-000000000071", None)
                .await
                .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1.outcome, Some(expected));
        assert_eq!(rows[0].1.work.as_ref(), Some(&handle));
        let notices = events(&db, "owner").await.events;
        if expected.is_quiet() {
            assert!(notices.is_empty());
            assert_eq!(rows[0].1.delivery, ResultDelivery::NotSent);
            let seen: i64 = sqlx::query_scalar(
                "select seen_through from chat_seen where chat_id=9 and owner_id='owner'",
            )
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(seen, result);
        } else {
            assert_eq!(rows[0].1.delivery, ResultDelivery::Unknown);
            assert_eq!(
                notices
                    .iter()
                    .filter(|n| n.kind == NotificationKind::Schedule)
                    .count(),
                1
            );
            assert!(notices.iter().any(|n| n.kind
                == if expected == ScheduleOutcome::Failed {
                    NotificationKind::Failure
                } else {
                    NotificationKind::Completion
                }));
            let last: i64 = sqlx::query_scalar("select max(id) from messages where chat_id=9")
                .fetch_one(db.pool())
                .await
                .unwrap();
            let mut tx = db.write_transaction().await.unwrap();
            assert!(
                crate::storage::db::queries::conversations::chats::mark_seen_in(
                    &mut tx, "owner", 9, last
                )
                .await
                .unwrap()
            );
            tx.commit().await.unwrap();
            let rows = schedules::activity_page(
                &db,
                "owner",
                "00000000-0000-4000-8000-000000000071",
                None,
            )
            .await
            .unwrap();
            assert_eq!(rows[0].1.delivery, ResultDelivery::Sent);
        }
    }
}

#[tokio::test]
async fn pending_question_is_a_blocked_schedule_until_resolved() {
    use kanto_contracts::schedules::ScheduleOutcome;
    let db = fixture().await;
    let handle = accepted(&db, "wait", true).await;
    schedules::bind_work(&db, "wait", &handle).await.unwrap();
    sqlx::query("insert into pending_questions(id,chat_id,run_id,tool_call_id,questions_json,created_at,status) values('wait',9,'accepted-run','call','[]',1,'pending')")
        .execute(db.pool()).await.unwrap();
    let history =
        || schedules::activity_page(&db, "owner", "00000000-0000-4000-8000-000000000071", None);
    assert_eq!(
        history().await.unwrap()[0].1.outcome,
        Some(ScheduleOutcome::Blocked)
    );
    sqlx::query("update pending_questions set status='answered' where id='wait'")
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(history().await.unwrap()[0].1.outcome, None);
}
