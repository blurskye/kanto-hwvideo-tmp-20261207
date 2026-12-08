//! Native MCP request claim and canonical tool transcript/result in one writer.
//! Dispatch and the ONE existing shared debit remain the normal tool executor's.
use crate::storage::db::Transaction;
use kanto_contracts::{
    providers::wire::ToolCall,
    runs::{AgentEvent, ToolOutcome},
    tools::{ProjectToolResult, ToolPresentation},
};

pub(crate) async fn accept_in(
    tx: &mut Transaction<'_>,
    run: &str,
    request_id: &str,
    call: &ToolCall,
    presentation: &ToolPresentation,
    public_arguments: &serde_json::Value,
) -> anyhow::Result<()> {
    let changed=sqlx::query("insert into engine_mcp_calls(run_id,request_id,call_id,state) select $1,$2,$3,'accepted' where not exists(select 1 from engine_mcp_calls where run_id=$1 and request_id=$2)")
        .bind(run).bind(request_id).bind(&call.id).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(
        changed == 1,
        "Native MCP request was already claimed; no replay or new debit."
    );
    super::events::append_in(
        tx,
        run,
        AgentEvent::ToolStarted {
            call_id: call.id.clone(),
            name: call.name.clone(),
            target: presentation.target.clone(),
            presentation_json: Some(serde_json::to_string(presentation)?),
        },
    )
    .await?;
    super::events::append_in(
        tx,
        run,
        AgentEvent::ToolArgumentsDelta {
            call_id: call.id.clone(),
            delta: serde_json::to_string(public_arguments)?,
        },
    )
    .await
}
/// Read under the SAME writer as recovery/result settlement. None is a native
/// non-MCP call; a settled receipt must never acquire a second recovery result.
pub(crate) async fn accepted_in(
    tx: &mut Transaction<'_>,
    run: &str,
    call_id: &str,
) -> anyhow::Result<Option<bool>> {
    Ok(sqlx::query_scalar::<_, String>(
        "select state from engine_mcp_calls where run_id=$1 and call_id=$2",
    )
    .bind(run)
    .bind(call_id)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?
    .map(|state| state == "accepted"))
}
pub(crate) async fn settle_in(
    tx: &mut Transaction<'_>,
    run: &str,
    chat: i64,
    call: &ToolCall,
    result: &ProjectToolResult,
    presentation: &ToolPresentation,
    outcome: ToolOutcome,
    duration: Option<u64>,
) -> anyhow::Result<()> {
    let changed=sqlx::query("update engine_mcp_calls set state='settled' where run_id=$1 and call_id=$2 and state='accepted'")
        .bind(run).bind(&call.id).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(
        changed == 1,
        "Original MCP tool result was already settled or is unavailable."
    );
    super::events::record_tool_result_in(
        tx,
        run,
        chat,
        call,
        result,
        &result.output,
        presentation,
        outcome,
        duration,
    )
    .await
}
