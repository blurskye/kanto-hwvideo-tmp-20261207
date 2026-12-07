//! Synthetic queued runs for disposable tests. These inserts bypass admission,
//! authorization and budget creation.
use crate::storage::db::Database;

mod facts;
pub use facts::{execution_facts, ExecutionFacts};

pub async fn insert_agent_run(
    database: &Database,
    id: &str,
    chat_id: i64,
    request_json: &str,
) -> anyhow::Result<()> {
    insert_agent_run_with_parent(database, id, chat_id, request_json, None, id, 0).await
}

pub async fn insert_agent_run_with_parent(
    database: &Database,
    id: &str,
    chat_id: i64,
    request_json: &str,
    parent_run_id: Option<&str>,
    root_run_id: &str,
    depth: i64,
) -> anyhow::Result<()> {
    let q = "insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,phase,parent_run_id,root_run_id,depth,reasoning_protocol) values($1,$2,$3,'queued','queued','queued',$4,$5,$6,1)";
    {
        let p = database.pool();
        sqlx::query(q)
            .bind(id)
            .bind(chat_id)
            .bind(request_json)
            .bind(parent_run_id)
            .bind(root_run_id)
            .bind(depth)
            .execute(p)
            .await?;
    }
    Ok(())
}
