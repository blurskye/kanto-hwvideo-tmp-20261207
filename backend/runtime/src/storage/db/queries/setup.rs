use crate::storage::db::{Database, Transaction};
use kanto_contracts::{runs::access::AccessScope, setup::SetupOutcome};

pub(crate) async fn read(
    database: &Database,
    user: &str,
) -> anyhow::Result<(Option<SetupOutcome>, Option<AccessScope>)> {
    let row: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("select outcome,default_access from setup where principal_id=$1")
            .bind(user)
            .fetch_optional(database.pool())
            .await?;
    let (outcome, access) = row.unwrap_or_default();
    let outcome = outcome.map(wire_value).transpose()?;
    let access = access.map(wire_value).transpose()?;
    Ok((outcome, access))
}

fn wire_value<T: serde::de::DeserializeOwned>(value: String) -> anyhow::Result<T> {
    Ok(serde_json::from_value(serde_json::Value::String(value))?)
}

pub(crate) async fn set_outcome(
    tx: &mut Transaction<'_>,
    user: &str,
    outcome: Option<SetupOutcome>,
) -> anyhow::Result<()> {
    let outcome = outcome.map(|value| match value {
        SetupOutcome::Finished => "finished",
        SetupOutcome::Skipped => "skipped",
    });
    sqlx::query(
        "insert into setup(principal_id,outcome) values($1,$2)
         on conflict(principal_id) do update set outcome=excluded.outcome
         where excluded.outcome is null or setup.outcome is null",
    )
    .bind(user)
    .bind(outcome)
    .execute(&mut **tx.transaction_mut())
    .await?;
    Ok(())
}

pub(crate) async fn save_access(
    tx: &mut Transaction<'_>,
    user: &str,
    access: AccessScope,
) -> anyhow::Result<()> {
    sqlx::query(
        "insert into setup(principal_id,default_access) values($1,$2)
         on conflict(principal_id) do update set default_access=excluded.default_access",
    )
    .bind(user)
    .bind(access.as_str())
    .execute(&mut **tx.transaction_mut())
    .await?;
    Ok(())
}
