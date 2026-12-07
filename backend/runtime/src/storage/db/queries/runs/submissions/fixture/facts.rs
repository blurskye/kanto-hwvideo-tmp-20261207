//! Read-only accepted execution facts for disposable owner/boundary fixtures.
use crate::storage::db::Database;

#[derive(PartialEq, Eq)]
pub struct ExecutionFacts {
    pub snapshot: String,
    pub lifecycle: String,
    pub model_used: i64,
    pub tool_used: i64,
    pub model_limit: i64,
    pub tool_limit: i64,
    pub deadline: i64,
}
impl std::fmt::Debug for ExecutionFacts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExecutionFacts")
            .field("snapshot_bytes", &self.snapshot.len())
            .field("lifecycle", &self.lifecycle)
            .field("model_used", &self.model_used)
            .field("tool_used", &self.tool_used)
            .field("model_limit", &self.model_limit)
            .field("tool_limit", &self.tool_limit)
            .field("deadline", &self.deadline)
            .finish()
    }
}
pub async fn execution_facts(database: &Database, run: &str) -> ExecutionFacts {
    let row: (String, String, i64, i64, i64, i64, i64) = sqlx::query_as(
        "select r.request_json,r.lifecycle_status,b.model_used,b.tool_used,b.model_limit,b.tool_limit,b.deadline from agent_runs r join accepted_settings_chat_effect_budgets b on b.run_id=r.id where r.id=$1",
    )
    .bind(run)
    .fetch_one(database.pool())
    .await
    .expect("disposable accepted run has its original budget");
    ExecutionFacts {
        snapshot: row.0,
        lifecycle: row.1,
        model_used: row.2,
        tool_used: row.3,
        model_limit: row.4,
        tool_limit: row.5,
        deadline: row.6,
    }
}
