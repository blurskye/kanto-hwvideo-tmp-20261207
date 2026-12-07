//! Explicit result for a scheduled root, never a guess from its transcript.
use crate::storage::db::{queries::schedules, Database};
use kanto_contracts::providers::wire::ToolDefinition;

pub(crate) const NAME: &str = "schedule_no_change";

/// Declared in every run, so a chat that mixes scheduled and owner runs keeps
/// one tool list. A run no schedule started gets a plain refusal.
pub(crate) fn definition() -> ToolDefinition {
    super::registry::tool(
        NAME,
        "In a scheduled run, report that it found nothing to do. Call only at the end, before your final reply.",
        serde_json::json!({"type":"object","properties":{},"additionalProperties":false}),
    )
}

pub(crate) async fn report(
    database: &Database,
    run: &str,
    args: &serde_json::Value,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        args.as_object().is_some_and(|args| args.is_empty()),
        "This tool takes no arguments."
    );
    anyhow::ensure!(
        schedules::authority::is_scheduled_root(database, run).await?,
        "This run was not started by a schedule, so there is no outcome to report."
    );
    anyhow::ensure!(
        schedules::report_no_change(database, run).await?,
        "Only an active scheduled run can report an outcome."
    );
    Ok(())
}
