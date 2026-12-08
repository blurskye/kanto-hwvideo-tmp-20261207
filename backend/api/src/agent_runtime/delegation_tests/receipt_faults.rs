//! Deterministic receipt-fault coverage for real native child runs.
//!
//! The runtime recovery fixtures prove the SQLite transaction surface in
//! isolation. This module drives the actual `children::delegate` loop against the
//! owned loopback provider with a database-level receipt fault installed, so
//! the failure is injected exactly where production writes the transcript row
//! and its `thinking_completed` receipt: the normal completed-turn segment and
//! the orphaned-reasoning promotion. A rejected write leaves the child nonterminal
//! with its durable deltas intact until projection can commit. Reload retries
//! only that projection, never provider or tool work or an answer promotion.
//! Every case checks the child's own durable chat, not the parent's.

use super::Calls;
use crate::agent_runtime::AdmittedRunRequest;
use kanto_contracts::runs::{AgentEvent, RunLifecycleState};
use kanto_runtime::runs::coordinator::RunContext;
use kanto_runtime::runs::{coordinator, events, lifecycle, service};
use kanto_runtime::storage::db::queries::runs as repository;
use kanto_runtime::storage::db::Database;
use std::time::Duration;

/// Before-insert trigger that rejects the `thinking_completed` receipt the
/// materialization writes. The normal segment and the promotion both persist
/// that receipt in the same transaction as the transcript row, so this single
/// gate fails the whole write before any row or receipt can commit. The SQL is
/// a reviewed static literal, as sqlx 0.9 requires.
const RECEIPT_FAULT_MESSAGE: &str = "fixture reasoning receipt fault";
const RECEIPT_FAULT_SQL: &str = "create trigger fixture_reject_thinking_receipt before insert on agent_run_events when new.event_json like '%thinking_completed%' begin select raise(abort,'fixture reasoning receipt fault'); end";
const RECEIPT_FAULT_DROP_SQL: &str = "drop trigger fixture_reject_thinking_receipt";
/// Rejects the one-shot runtime-selected event, failing the attempt after the
/// capture already recorded the first received reasoning chunk durably.
const ANNOUNCE_FAULT_SQL: &str = "create trigger fixture_reject_runtime_selected before insert on agent_run_events when new.event_json like '%runtime_selected%' begin select raise(abort,'fixture announce fault'); end";
const ANNOUNCE_FAULT_DROP_SQL: &str = "drop trigger fixture_reject_runtime_selected";

struct FaultCase {
    parent: &'static str,
    marker: &'static str,
    expected: &'static str,
    promotion: bool,
    cancellation: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scenario {
    Normal,
    Fault(usize),
    Announce,
}

pub(super) async fn check(
    database: &Database,
    context: &RunContext<'_>,
    calls: &Calls,
    request: &AdmittedRunRequest,
    agent_id: &str,
    scenario: Scenario,
) {
    match scenario {
        Scenario::Normal => verify_normal_child(database, context, calls, request, agent_id).await,
        Scenario::Announce => {
            verify_announce_fault_keeps_both_chunks(database, context, calls, request, agent_id)
                .await
        }
        Scenario::Fault(index) => {
            let cases = [
                FaultCase {
                    parent: "receipt-fault-normal",
                    marker: "CHILD_THINKING_NORMAL receipt fault before the normal segment",
                    expected: super::CHILD_REASONING_NORMAL,
                    promotion: false,
                    cancellation: false,
                },
                FaultCase {
                    parent: "receipt-fault-promoted",
                    marker: "CHILD_THINKING_PROMOTED receipt fault before the promotion",
                    expected: super::CHILD_REASONING_PROMOTED,
                    promotion: true,
                    cancellation: false,
                },
                FaultCase {
                    parent: "receipt-fault-whitespace",
                    marker: "CHILD_THINKING_WHITESPACE receipt fault keeps exact whitespace",
                    expected: super::CHILD_REASONING_WHITESPACE,
                    promotion: false,
                    cancellation: false,
                },
                FaultCase {
                    parent: "receipt-fault-cancelled",
                    marker: "CHILD_THINKING_PROMOTED receipt fault then late cancellation",
                    expected: super::CHILD_REASONING_PROMOTED,
                    promotion: true,
                    cancellation: true,
                },
            ];
            let case = cases
                .get(index)
                .expect("every owned receipt-fault scenario names an actual case");
            verify_receipt_fault(database, context, calls, request, agent_id, case).await;
        }
    }
}

/// The runtime-selected announce is fallible and runs once per attempt. A
/// failure after the first received reasoning chunk must still leave that
/// chunk in the transcript: the capture recorded it durably before forwarding,
/// so the cleanup path owns it and cannot strand it outside a completion
/// receipt that closes the segment after a later chunk.
async fn verify_announce_fault_keeps_both_chunks(
    database: &Database,
    context: &RunContext<'_>,
    calls: &Calls,
    request: &AdmittedRunRequest,
    agent_id: &str,
) {
    let parent = "announce-fault-parent";
    let parent_chat = insert_running_parent(context, parent, request).await;
    let pool = database
        .sqlite_pool()
        .expect("fixture database uses SQLite");
    sqlx::query(ANNOUNCE_FAULT_SQL).execute(pool).await.unwrap();
    let before = calls.lock().unwrap().len();
    let error = tokio::time::timeout(
        Duration::from_secs(30),
        kanto_runtime::runs::children::delegate(
            context,
            parent,
            parent_chat,
            0,
            kanto_runtime::runs::children::Delegate::Subagent(agent_id),
            "CHILD_ANNOUNCE_FAULT fail the one-shot runtime announce",
            false,
            false,
            None,
        ),
    )
    .await
    .expect("announce-fault child deadline")
    .expect_err("the rejected announce must fail the attempt");
    assert!(
        format!("{error:#}").contains("fixture announce fault"),
        "the injected announce fault must surface: {error:#}"
    );
    assert_eq!(
        calls.lock().unwrap().len(),
        before + 1,
        "the failed announce must not retry provider work"
    );
    sqlx::query(ANNOUNCE_FAULT_DROP_SQL)
        .execute(pool)
        .await
        .unwrap();

    let child = only_child(database, parent).await;
    let expected = format!(
        "{}{}",
        super::CHILD_ANNOUNCE_FIRST,
        super::CHILD_ANNOUNCE_SECOND
    );
    assert_eq!(
        durable_thinking(database, &child).await,
        expected,
        "both received chunks stay in the durable event log"
    );
    let chat = child_chat(database, &child).await;
    assert_ne!(chat, parent_chat);
    assert_eq!(
        thinking_rows(database, chat).await,
        vec![expected.clone()],
        "the popped first chunk and the drained second chunk share one exact row"
    );
    assert_eq!(
        receipts(database, &child).await,
        1,
        "the completion receipt covers both received chunks exactly once"
    );
    assert_eq!(promotion_receipts(database, &child).await, 0);
    let recovery_calls = calls.lock().unwrap().len();
    coordinator::ensure_run_started(context, &child)
        .await
        .expect("recovery observes the failed attempt");
    assert_eq!(
        calls.lock().unwrap().len(),
        recovery_calls,
        "recovery must not replay the announce-faulted attempt"
    );
    assert_ne!(
        status(database, &child).await,
        RunLifecycleState::Completed,
        "a failed announce cannot settle the child completed"
    );
    assert_eq!(
        thinking_rows(database, chat).await,
        vec![expected],
        "recovery must not duplicate or trim the received text"
    );
    assert_eq!(receipts(database, &child).await, 1);
}

/// Control: the same loopback child path without a fault still completes and
/// stores exactly one exact reasoning row plus its receipt.
async fn verify_normal_child(
    database: &Database,
    context: &RunContext<'_>,
    calls: &Calls,
    request: &AdmittedRunRequest,
    agent_id: &str,
) {
    let parent = "receipt-normal-parent";
    let parent_chat = insert_running_parent(context, parent, request).await;
    let before = calls.lock().unwrap().len();
    let answer = tokio::time::timeout(
        Duration::from_secs(30),
        kanto_runtime::runs::children::delegate(
            context,
            parent,
            parent_chat,
            0,
            kanto_runtime::runs::children::Delegate::Subagent(agent_id),
            "CHILD_THINKING_NORMAL complete normally",
            false,
            false,
            None,
        ),
    )
    .await
    .expect("normal child deadline")
    .expect("normal child completes");
    assert_eq!(answer.output, "child normal answer");
    assert_eq!(
        calls.lock().unwrap().len(),
        before + 1,
        "the normal child consumes exactly one provider attempt"
    );
    let child = only_child(database, parent).await;
    assert_eq!(status(database, &child).await, RunLifecycleState::Completed);
    let chat = child_chat(database, &child).await;
    assert_ne!(chat, parent_chat, "the child owns its own transcript chat");
    assert_eq!(
        thinking_rows(database, chat).await,
        vec![super::CHILD_REASONING_NORMAL.to_owned()]
    );
    assert_eq!(receipts(database, &child).await, 1);
    assert_eq!(promotion_receipts(database, &child).await, 0);
    assert_eq!(
        durable_thinking(database, &child).await,
        super::CHILD_REASONING_NORMAL
    );
}

async fn verify_receipt_fault(
    database: &Database,
    context: &RunContext<'_>,
    calls: &Calls,
    request: &AdmittedRunRequest,
    agent_id: &str,
    case: &FaultCase,
) {
    let parent_chat = insert_running_parent(context, case.parent, request).await;
    install_receipt_fault(database).await;
    let before = calls.lock().unwrap().len();
    let error = tokio::time::timeout(
        Duration::from_secs(30),
        kanto_runtime::runs::children::delegate(
            context,
            case.parent,
            parent_chat,
            0,
            kanto_runtime::runs::children::Delegate::Subagent(agent_id),
            case.marker,
            false,
            false,
            None,
        ),
    )
    .await
    .expect("faulted child deadline")
    .expect_err("a rejected receipt must fail the child attempt");
    assert!(
        format!("{error:#}").contains(RECEIPT_FAULT_MESSAGE),
        "the injected receipt fault must surface honestly: {error:#}"
    );
    assert_eq!(
        calls.lock().unwrap().len(),
        before + 1,
        "a failed receipt write must not retry provider work"
    );
    let child = only_child(database, case.parent).await;
    assert_eq!(
        status(database, &child).await,
        RunLifecycleState::Running,
        "the rejected projection must remain recoverable"
    );
    let chat = child_chat(database, &child).await;
    assert_ne!(chat, parent_chat);
    assert!(
        thinking_rows(database, chat).await.is_empty(),
        "a rejected receipt must not commit a partial transcript row"
    );
    assert_eq!(receipts(database, &child).await, 0);
    assert!(
        assistant_rows(database, chat).await.is_empty(),
        "a faulted answer or promotion must not fabricate an assistant row"
    );
    assert_eq!(promotion_receipts(database, &child).await, 0);
    assert_eq!(
        durable_thinking(database, &child).await,
        case.expected,
        "the captured provider deltas must stay intact across the rejected write"
    );

    if case.cancellation {
        assert!(
            kanto_runtime::runs::cancellation::request_cancellation(database, &child)
                .await
                .unwrap(),
            "pending projection must still accept cancellation"
        );
    }
    let pending = status(database, &child).await;
    let recovery_error = coordinator::ensure_run_started(context, &child)
        .await
        .unwrap_err();
    assert!(format!("{recovery_error:#}").contains(RECEIPT_FAULT_MESSAGE));
    assert_eq!(status(database, &child).await, pending);
    assert!(thinking_rows(database, chat).await.is_empty());
    assert_eq!(receipts(database, &child).await, 0);
    remove_receipt_fault(database).await;
    let recovery_calls = calls.lock().unwrap().len();
    coordinator::ensure_run_started(context, &child)
        .await
        .expect("reload saves received text before settling the child");
    assert_eq!(
        calls.lock().unwrap().len(),
        recovery_calls,
        "recovery must not issue a second provider attempt"
    );

    assert_eq!(
        status(database, &child).await,
        if case.cancellation {
            RunLifecycleState::Cancelled
        } else {
            RunLifecycleState::Interrupted
        }
    );
    assert_eq!(thinking_rows(database, chat).await, vec![case.expected]);
    assert_eq!(receipts(database, &child).await, 1);
    assert_eq!(
        durable_thinking(database, &child).await,
        case.expected,
        "recovery neither alters nor duplicates the captured deltas"
    );
    let expected_answers = if case.promotion {
        vec![]
    } else if case.expected == super::CHILD_REASONING_WHITESPACE {
        vec!["child whitespace answer"]
    } else {
        vec!["child normal answer"]
    };
    assert_eq!(
        assistant_rows(database, chat).await,
        expected_answers,
        "recovery saves only received answers, never a rolled-back promotion"
    );
    assert_eq!(promotion_receipts(database, &child).await, 0);
    let recorded = events::events_after(database, &child, 0).await.unwrap();
    assert!(!recorded
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)));
    assert_eq!(
        recorded
            .iter()
            .filter(|(_, event)| matches!(event, AgentEvent::RunStarted { .. }))
            .count(),
        1,
        "recovery must not start a replayed attempt"
    );
    assert!(
        !recorded.iter().any(|(_, event)| matches!(
            event,
            AgentEvent::ToolStarted { .. } | AgentEvent::ToolResult { .. }
        )),
        "recovery must not replay tool work"
    );
    assert!(
        !case.promotion
            || !recorded
                .iter()
                .any(|(_, event)| matches!(event, AgentEvent::ThinkingPromotedToAnswer)),
        "a rejected promotion must not be re-decided as a promotion during recovery"
    );
    coordinator::ensure_run_started(context, &child)
        .await
        .unwrap();
    assert_eq!(
        events::events_after(database, &child, 0).await.unwrap(),
        recorded
    );
    assert_eq!(thinking_rows(database, chat).await, vec![case.expected]);
    assert_eq!(calls.lock().unwrap().len(), recovery_calls);
    assert_eq!(
        only_child(database, case.parent).await,
        child,
        "recovery must not admit a replacement child"
    );
}

async fn insert_running_parent(
    context: &RunContext<'_>,
    id: &str,
    request: &AdmittedRunRequest,
) -> i64 {
    let chat =
        kanto_runtime::storage::db::queries::conversations::create_chat(context.database, id)
            .await
            .unwrap();
    super::saved_budget::queue(context, id, chat, request).await;
    assert!(
        lifecycle::mark_running(context.database, id).await.unwrap(),
        "actually accepted fixture parent {id} must enter Running"
    );
    chat
}

async fn only_child(database: &Database, parent: &str) -> String {
    let children = repository::descendant_agent_runs(database, parent)
        .await
        .unwrap();
    assert_eq!(children.len(), 1, "parent {parent} must own one child");
    children.into_iter().next().unwrap()
}

async fn status(database: &Database, run: &str) -> RunLifecycleState {
    lifecycle::status(database, run)
        .await
        .unwrap()
        .expect("fixture run exists")
}

async fn child_chat(database: &Database, run: &str) -> i64 {
    service::inspect(database, run)
        .await
        .unwrap()
        .expect("fixture run is inspectable")
        .chat_id
}

async fn thinking_rows(database: &Database, chat: i64) -> Vec<String> {
    kanto_runtime::storage::db::queries::conversations::load_chat(database, chat)
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.role == "thinking")
        .map(|message| message.content)
        .collect()
}

async fn assistant_rows(database: &Database, chat: i64) -> Vec<String> {
    kanto_runtime::storage::db::queries::conversations::load_chat(database, chat)
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.role == "assistant")
        .map(|message| message.content)
        .collect()
}

async fn durable_thinking(database: &Database, run: &str) -> String {
    let mut text = String::new();
    for (_, event) in events::events_after(database, run, 0).await.unwrap() {
        if let AgentEvent::ThinkingDelta { text: delta } = event {
            text.push_str(&delta);
        }
    }
    text
}

async fn receipts(database: &Database, run: &str) -> usize {
    events::events_after(database, run, 0)
        .await
        .unwrap()
        .into_iter()
        .filter(|(_, event)| matches!(event, AgentEvent::ThinkingCompleted))
        .count()
}

async fn promotion_receipts(database: &Database, run: &str) -> usize {
    events::events_after(database, run, 0)
        .await
        .unwrap()
        .into_iter()
        .filter(|(_, event)| matches!(event, AgentEvent::ThinkingPromotedToAnswer))
        .count()
}

async fn install_receipt_fault(database: &Database) {
    let pool = database
        .sqlite_pool()
        .expect("fixture database uses SQLite");
    sqlx::query(RECEIPT_FAULT_SQL).execute(pool).await.unwrap();
}

async fn remove_receipt_fault(database: &Database) {
    let pool = database
        .sqlite_pool()
        .expect("fixture database uses SQLite");
    sqlx::query(RECEIPT_FAULT_DROP_SQL)
        .execute(pool)
        .await
        .unwrap();
}
