//! Durable run-event stream and completed-turn counting.
use crate::conversations::StoredMessage;
use crate::storage::db::{Database, Transaction};
use kanto_contracts::{
    providers::wire::{ChatMessage, ChatRole, ToolCall},
    runs::{AgentEvent, ToolOutcome},
    tools::{ProjectToolResult, ToolPresentation},
};

/// Completed turns owned by this conversation.
pub async fn count_completed_turns(database: &Database, chat_id: i64) -> anyhow::Result<u64> {
    let count: i64 = {
        let pool = database.pool();
        sqlx::query_scalar("select count(*) from agent_run_events e join agent_runs r on r.id=e.run_id where r.chat_id=$1 and json_extract(e.event_json,'$.type')='turn_completed'")
                .bind(chat_id)
                .fetch_one(pool)
                .await?
    };
    Ok(count.max(0) as u64)
}

pub async fn append_agent_event(
    database: &Database,
    run_id: &str,
    event_json: &str,
) -> anyhow::Result<i64> {
    let mut tx = database.write_transaction().await?;
    let seq = append_serialized_in(&mut tx, run_id, event_json).await?;
    tx.commit().await?;
    Ok(seq)
}

#[cfg(any(test, feature = "test-support"))]
pub async fn agent_events_after(
    database: &Database,
    run_id: &str,
    sequence: i64,
) -> anyhow::Result<Vec<(i64, String)>> {
    let q = "select sequence,event_json from agent_run_events where run_id=$1 and sequence>$2 order by sequence";
    Ok({
        let p = database.pool();
        sqlx::query_as(q)
            .bind(run_id)
            .bind(sequence)
            .fetch_all(p)
            .await?
    })
}

pub(super) const OPEN_TOOL: &str = "json_extract(e.event_json,'$.type')='tool_started' and not exists(select 1 from agent_run_events later where later.run_id=e.run_id and later.sequence>e.sequence and json_extract(later.event_json,'$.call_id')=json_extract(e.event_json,'$.call_id') and json_extract(later.event_json,'$.type') in ('tool_started','tool_result'))";

/// Open tool identities only; completed results and unrelated output bodies
/// never cross the database boundary during cleanup.
pub(crate) async fn unfinished_tools(
    database: &Database,
    run: &str,
) -> anyhow::Result<Vec<(String, String, Option<String>, Option<String>)>> {
    Ok(sqlx::QueryBuilder::new(format!(
        "select json_extract(e.event_json,'$.call_id'),json_extract(e.event_json,'$.name'),json_extract(e.event_json,'$.target'),json_extract(e.event_json,'$.presentation_json') from agent_run_events e where e.run_id=$1 and {OPEN_TOOL} order by e.sequence"
    ))
    .build_query_as()
    .bind(run)
    .fetch_all(database.pool())
    .await?)
}

/// Refresh an open spawn card in the same transaction that admits its worker.
pub(crate) async fn attach_worker_start_in(
    tx: &mut Transaction<'_>,
    run: &str,
    call_id: &str,
    tool_name: &str,
    child: &str,
) -> anyhow::Result<()> {
    let latest: Option<(String, Option<String>)> = sqlx::query_as(
        "select json_extract(event_json,'$.type'),json_extract(event_json,'$.presentation_json')
         from agent_run_events where run_id=$1 and json_extract(event_json,'$.call_id')=$2
             and json_extract(event_json,'$.name')=$3
             and json_extract(event_json,'$.type') in ('tool_started','tool_result')
         order by sequence desc limit 1",
    )
    .bind(run)
    .bind(call_id)
    .bind(tool_name)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    let Some((kind, Some(raw))) = latest else {
        return Ok(());
    };
    if kind != "tool_started" {
        return Ok(());
    }
    let mut presentation: ToolPresentation = serde_json::from_str(&raw)?;
    presentation.project_details = Some(
        kanto_contracts::tools::project::ProjectToolDetails::StartedWorker {
            run_id: child.to_owned(),
        },
    );
    append_in(
        tx,
        run,
        AgentEvent::ToolStarted {
            call_id: call_id.to_owned(),
            name: tool_name.to_owned(),
            target: presentation.target.clone(),
            presentation_json: Some(serde_json::to_string(&presentation)?),
        },
    )
    .await
}

pub(crate) async fn append_in(
    tx: &mut Transaction<'_>,
    run: &str,
    event: AgentEvent,
) -> anyhow::Result<()> {
    append_serialized_in(tx, run, &serde_json::to_string(&event)?).await?;
    Ok(())
}

/// The canonical tool result: transcript row, provider replay payload and
/// ToolResult event, written together. `model_output` is the content the
/// provider is shown on later turns (the caller's bounded view of the result;
/// the row and the event keep the full output). An Unknown outcome stores no
/// success.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_tool_result_in(
    tx: &mut Transaction<'_>,
    run: &str,
    chat: i64,
    call: &ToolCall,
    result: &ProjectToolResult,
    model_output: &str,
    presentation: &ToolPresentation,
    outcome: ToolOutcome,
    duration: Option<u64>,
) -> anyhow::Result<()> {
    if call.name == "todo_write" && result.ok && outcome == ToolOutcome::Success {
        let request = super::admission::running_request_in(tx, run, chat).await?;
        crate::tools::dispatch::require_app_write_current(tx, &request, run).await?;
        // The full, redacted result is the canonical list, not the preview.
        let todos: Vec<kanto_contracts::todos::Todo> = serde_json::from_str(&result.output)?;
        super::super::todos::require_run_in(tx, run, chat).await?;
        super::super::todos::save_todos_in(tx, chat, &todos).await?;
    }
    let mut presentation = presentation.clone();
    presentation.bot_asks = super::bot_asks::for_call_in(tx, run, &call.id).await?;
    let json = serde_json::to_string(&presentation)?;
    let replay = ChatMessage {
        injected: false,
        role: ChatRole::Tool,
        content: model_output.to_owned(),
        content_parts: vec![],
        tool_calls: vec![],
        tool_call_id: Some(call.id.clone()),
        tool_name: Some(call.name.clone()),
        tool_result_is_error: None,
        native: None,
    };
    // A streamed announcement is not an accepted assistant call. Keep its
    // closure inspectable, but never send an unmatched result to the provider.
    let accepted: bool = sqlx::query_scalar("select exists(select 1 from messages m,json_each(case when json_valid(m.provider_payload_json) then m.provider_payload_json else '{}' end,'$.tool_calls') c where m.chat_id=$1 and m.role='assistant' and json_extract(c.value,'$.id')=$2 and m.run_id=$3)")
        .bind(chat).bind(&call.id).bind(run).fetch_one(&mut **tx.transaction_mut()).await?;
    let accepted = accepted
        || super::engine_mcp::accepted_in(tx, run, &call.id)
            .await?
            .is_some();
    let message_id = super::super::conversations::save_message_in(
        tx,
        &StoredMessage {
            steered: false,
            bot_id: None,
            id: 0,
            chat_id: chat,
            role: "tool".into(),
            content: result.output.clone(),
            attachments: vec![],
            tool_name: Some(call.name.clone()),
            tool_title: Some(presentation.title.clone()),
            tool_target: presentation.target.clone(),
            tool_success: if outcome == ToolOutcome::Unknown {
                None
            } else {
                Some(result.ok)
            },
            tool_presentation_json: Some(json.clone()),
            provider_payload_json: accepted
                .then(|| serde_json::to_string(&replay))
                .transpose()?,
        },
    )
    .await?;
    super::super::conversations::attribute_to_run(tx, message_id, run).await?;
    append_in(
        tx,
        run,
        AgentEvent::ToolResult {
            call_id: call.id.clone(),
            name: call.name.clone(),
            target: presentation.target.clone(),
            presentation_json: Some(json),
            output: result.output.clone(),
            ok: result.ok,
            outcome: Some(outcome),
            duration_ms: duration,
        },
    )
    .await
}

pub(crate) async fn append_serialized_in(
    tx: &mut Transaction<'_>,
    run: &str,
    event: &str,
) -> anyhow::Result<i64> {
    // SQLite takes its writer lock for this statement before reading the next
    // sequence. Keep allocation and insertion together without extra round trips
    // while stream events hold the shared writer queue.
    let sequence: i64 = sqlx::query_scalar(
        "insert into agent_run_events(run_id,sequence,event_json) select $1,coalesce(max(sequence),0)+1,$2 from agent_run_events where run_id=$1 returning sequence",
    )
    .bind(run)
    .bind(event)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    tx.wake_run(run);
    Ok(sequence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[tokio::test]
    async fn admitted_project_message_refreshes_its_own_open_card() {
        let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
        let db = &fixture.database;
        let tool = crate::runs::project_agent::NAME;
        super::super::submissions::fixture::insert_agent_run(db, "parent", 1, "{}")
            .await
            .unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        let presentation = serde_json::json!({
            "version": 1,
            "kind": "delegate",
            "title": "Message project agent",
            "target": "destination",
            "arguments": {"project_id": "destination"}
        })
        .to_string();
        append_in(
            &mut tx,
            "parent",
            AgentEvent::ToolStarted {
                call_id: "message".into(),
                name: tool.into(),
                target: Some("destination".into()),
                presentation_json: Some(presentation),
            },
        )
        .await
        .unwrap();
        attach_worker_start_in(
            &mut tx,
            "parent",
            "message",
            "subagent_start",
            "wrong-child",
        )
        .await
        .unwrap();
        attach_worker_start_in(&mut tx, "parent", "message", tool, "project-child")
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let events = agent_events_after(db, "parent", 1).await.unwrap();
        assert_eq!(events.len(), 1);
        let event = serde_json::from_str::<AgentEvent>(&events[0].1).unwrap();
        let AgentEvent::ToolStarted {
            call_id,
            name,
            target,
            presentation_json: Some(raw),
        } = event
        else {
            panic!("expected refreshed project message card, got {event:?}");
        };
        assert_eq!(call_id, "message");
        assert_eq!(name, tool);
        assert_eq!(target.as_deref(), Some("destination"));
        let presentation: ToolPresentation = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            presentation.project_details,
            Some(
                kanto_contracts::tools::project::ProjectToolDetails::StartedWorker {
                    run_id: "project-child".into(),
                }
            )
        );
    }

    #[tokio::test]
    async fn shared_appender_allocates_in_order_and_rolls_back_with_its_owner() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        crate::storage::db::test_support::seed_chat(&db, 1).await;
        super::super::submissions::fixture::insert_agent_run(&db, "events", 1, "{}")
            .await
            .unwrap();
        let mut changes = db.signals().subscribe_run("events");
        let mut quiet = db.signals().subscribe_run("quiet");
        let mut tx = db.write_transaction().await.unwrap();
        for expected in 1..=3 {
            assert_eq!(
                append_serialized_in(&mut tx, "events", "{}").await.unwrap(),
                expected
            );
        }
        tx.rollback().await.unwrap();
        assert!(changes.changed().now_or_never().is_none());
        assert!(agent_events_after(&db, "events", 0)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(append_agent_event(&db, "events", "{}").await.unwrap(), 1);
        assert!(changes.changed().now_or_never().is_some());
        assert!(quiet.changed().now_or_never().is_none());
    }
}
