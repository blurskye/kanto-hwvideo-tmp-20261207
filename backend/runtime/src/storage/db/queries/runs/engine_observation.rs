//! Bind the live MCP session to its run.
use crate::storage::db::Transaction;

/// Once-only protected observer binding. This is not executable engine
/// admission. Recovery cannot reconstruct a capability or replay a native
/// stream from equal engine/session values after its original owner disappears.
pub(crate) async fn bind_scope_in(
    tx: &mut Transaction<'_>,
    run: &str,
    engine: &str,
    session: &str,
) -> anyhow::Result<()> {
    let changed = sqlx::query("insert into engine_observation_bindings(run_id,engine,session_id,protocol_version) select $1,$2,$3,1 where not exists(select 1 from engine_observation_bindings where run_id=$1)")
        .bind(run).bind(engine).bind(session).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(
        changed == 1,
        "An original engine observation binding already exists; no replacement or replay."
    );
    Ok(())
}

pub(crate) async fn scope_current_in(
    tx: &mut Transaction<'_>,
    run: &str,
    engine: &str,
    session: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from engine_observation_bindings where run_id=$1 and engine=$2 and session_id=$3 and protocol_version=1)")
        .bind(run).bind(engine).bind(session).fetch_one(&mut **tx.transaction_mut()).await?)
}
