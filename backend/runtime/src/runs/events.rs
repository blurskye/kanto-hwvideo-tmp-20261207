//! Run event stream: append, replay and the tool settlement derived from it.
use crate::storage::db::{queries::runs as repo, Database};
use kanto_contracts::providers::wire::ToolCall;
use kanto_contracts::runs::{AgentEvent, ToolOutcome};
use kanto_contracts::tools::{ProjectToolResult, ToolPresentation};
#[cfg(test)]
pub(crate) mod recovery_probe;

pub async fn append_event(
    database: &Database,
    run_id: &str,
    event: &AgentEvent,
) -> anyhow::Result<i64> {
    let raw = serde_json::to_string(event)?;
    if !matches!(event, AgentEvent::RunStarted { .. }) {
        return repo::append_agent_event(database, run_id, &raw).await;
    }
    // A reread prompted by the start must see the persisted start time.
    let mut tx = database.write_transaction().await?;
    let sequence = repo::events::append_serialized_in(&mut tx, run_id, &raw).await?;
    crate::storage::db::queries::live::announce_run_in(&mut tx, run_id).await?;
    tx.commit().await?;
    Ok(sequence)
}

#[cfg(any(test, feature = "test-support"))]
pub async fn events_after(
    database: &Database,
    run_id: &str,
    sequence: i64,
) -> anyhow::Result<Vec<(i64, AgentEvent)>> {
    repo::agent_events_after(database, run_id, sequence)
        .await?
        .into_iter()
        .map(|(sequence, raw)| Ok((sequence, serde_json::from_str(&raw)?)))
        .collect()
}

/// Settle one native tool call. The transcript row, the provider replay payload
/// (`model_output`) and the ToolResult event commit in one transaction, so a
/// failed event write can never leave a result row behind that recovery would
/// then close a second time.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_tool_result(
    database: &Database,
    run_id: &str,
    chat_id: i64,
    call: &ToolCall,
    result: &ProjectToolResult,
    model_output: &str,
    presentation: &ToolPresentation,
    outcome: ToolOutcome,
    duration_ms: u64,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    repo::events::record_tool_result_in(
        &mut tx,
        run_id,
        chat_id,
        call,
        result,
        model_output,
        presentation,
        outcome,
        Some(duration_ms),
    )
    .await?;
    tx.commit().await
}

/// Writes the received reasoning of an unfinished attempt into the transcript, and its
/// answer text when `keep_answer`. A failed attempt keeps its answer in its event log
/// only: a truncated stream is not an accepted answer, so it is never marked complete.
pub(crate) async fn materialize_received_text(
    database: &Database,
    run_id: &str,
    keep_answer: bool,
) -> anyhow::Result<()> {
    repo::reasoning::materialize_pending_reasoning(database, run_id).await?;
    if keep_answer {
        repo::reasoning::materialize_pending_answer(database, run_id).await?;
    }
    Ok(())
}

/// Whether a run's frozen admission may have given it saved secrets, read from the
/// redaction fields alone. Any unreadable field counts as "may hold secrets".
async fn may_hold_secrets(database: &Database, run_id: &str) -> anyhow::Result<bool> {
    let Some((_, request_json, _, _, _)) =
        crate::storage::db::queries::runs::agent_run_execution(database, run_id).await?
    else {
        return Ok(true);
    };
    let Ok(frozen) = serde_json::from_str::<serde_json::Value>(&request_json) else {
        return Ok(true);
    };
    let names: Vec<String> = match frozen.get("secret_names") {
        Some(names) => match serde_json::from_value(names.clone()) {
            Ok(names) => names,
            Err(_) => return Ok(true),
        },
        None => Vec::new(),
    };
    let scope: Option<kanto_contracts::runs::access::AccessScope> = match frozen.get("access_scope")
    {
        Some(scope) => match serde_json::from_value(scope.clone()) {
            Ok(scope) => scope,
            Err(_) => return Ok(true),
        },
        None => None,
    };
    Ok(!names.is_empty()
        || scope.is_some_and(kanto_contracts::runs::access::AccessScope::permits_unconfined_tools))
}

/// A run that ends without a tool result must not leave the transcript claiming
/// the tool is still running: replay the stream and settle every open call.
pub async fn persist_unfinished_tools(
    database: &Database,
    chat_id: i64,
    run_id: &str,
    status: super::lifecycle::TerminalStatus,
    error: &str,
) -> anyhow::Result<()> {
    let unfinished = UnfinishedTools::load(database, run_id).await?;
    if unfinished.calls.is_empty() {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    unfinished
        .persist_in(&mut tx, chat_id, run_id, status, error)
        .await?;
    tx.commit().await
}

pub(super) struct UnfinishedTools {
    calls: Vec<(String, String, Option<String>, Option<String>)>,
    secret_run: bool,
}

impl UnfinishedTools {
    pub(super) async fn load(database: &Database, run_id: &str) -> anyhow::Result<Self> {
        crate::storage::db::queries::runs::questions::cancel_run(database, run_id).await?;
        repo::bot_asks::stop_run(database, run_id).await?;
        let unfinished = repo::events::unfinished_tools(database, run_id).await?;
        // No writer/transaction is held while the test caller pauses its stale scan.
        #[cfg(test)]
        recovery_probe::after_scan().await;
        let secret_run = if unfinished
            .iter()
            .any(|(_, name, _, _)| matches!(name.as_str(), "ask_user" | "show"))
        {
            may_hold_secrets(database, run_id).await?
        } else {
            false
        };
        Ok(Self {
            calls: unfinished,
            secret_run,
        })
    }

    pub(super) async fn persist_in(
        self,
        tx: &mut crate::storage::db::Transaction<'_>,
        chat_id: i64,
        run_id: &str,
        status: super::lifecycle::TerminalStatus,
        error: &str,
    ) -> anyhow::Result<()> {
        let label = if status == super::lifecycle::TerminalStatus::Cancelled {
            "Cancelled"
        } else {
            "Interrupted"
        };
        for (call_id, name, target, presentation_json) in self.calls {
            // Recovery closes the call with an Unknown outcome; it never re-executes
            // it. MCP and native calls share the canonical result writer, a raced
            // committed result wins, and repeated recovery cannot duplicate.
            let mcp = repo::engine_mcp::accepted_in(tx, run_id, &call_id).await?;
            if mcp == Some(false) {
                continue;
            }
            let mut presentation = match presentation_json.as_deref() {
                Some(json) => serde_json::from_str(json)?,
                None if mcp.is_some() => {
                    anyhow::bail!(
                        "Original MCP presentation is missing; recovery remains unconfirmed."
                    )
                }
                None => {
                    let mut presentation = crate::tools::presentation::presentation(&ToolCall {
                        id: call_id.clone(),
                        name: name.clone(),
                        arguments: serde_json::Value::Null,
                    })
                    .await;
                    presentation.target = target;
                    presentation
                }
            };
            if matches!(name.as_str(), "ask_user" | "show") {
                let answer = repo::questions::for_call_in(tx, run_id, &call_id).await?;
                presentation.question = if self.secret_run { None } else { answer };
            }
            let call = ToolCall {
                id: call_id,
                name,
                arguments: serde_json::Value::Null,
            };
            if mcp.is_some() {
                let result = crate::tools::presentation::failed(format!(
                    "{label}: {error} Original MCP outcome is unknown; no replay or refund was authorized."
                ));
                repo::engine_mcp::settle_in(
                    tx,
                    run_id,
                    chat_id,
                    &call,
                    &result,
                    &presentation,
                    ToolOutcome::Unknown,
                    None,
                )
                .await?;
            } else {
                let result = crate::tools::presentation::failed(format!("{label}: {error}"));
                repo::events::record_tool_result_in(
                    tx,
                    run_id,
                    chat_id,
                    &call,
                    &result,
                    &result.output,
                    &presentation,
                    ToolOutcome::Unknown,
                    None,
                )
                .await?;
            }
        }
        Ok(())
    }
}
