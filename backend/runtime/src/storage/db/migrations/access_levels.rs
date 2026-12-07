//! Upgrade former workspace-write choices without accepting the old word at ingress.

use super::bookkeeping::{applied_in, record_in};
use crate::storage::db::Database;

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    const VERSION: i64 = 710053;
    const NAME: &str = "four_access_levels";
    if applied_in(&mut tx, VERSION, NAME).await? {
        return Ok(());
    }
    // SQLite cannot change a column's CHECK in place. Leave the other columns,
    // foreign keys and settings untouched.
    for statement in [
        "alter table chat_runtime_selections add column new_access_scope text check(new_access_scope in ('read_only','workspace_write','auto_review','full_access'))",
        "update chat_runtime_selections set new_access_scope=case access_scope when 'project_only' then 'workspace_write' else access_scope end",
        "alter table chat_runtime_selections drop column access_scope",
        "alter table chat_runtime_selections rename column new_access_scope to access_scope",
        "update agent_runs set request_json=json_set(request_json,'$.access_scope','workspace_write') where case when json_valid(request_json) then json_extract(request_json,'$.access_scope') end='project_only'",
        "update prompt_schedules set definition_json=json_set(definition_json,'$.access_scope','workspace_write') where case when json_valid(definition_json) then json_extract(definition_json,'$.access_scope') end='project_only'",
        "update prompt_schedule_occurrences set definition_json=json_set(definition_json,'$.access_scope','workspace_write') where case when json_valid(definition_json) then json_extract(definition_json,'$.access_scope') end='project_only'",
    ] {
        sqlx::query(statement)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    record_in(&mut tx, VERSION, NAME).await?;
    tx.commit().await
}
