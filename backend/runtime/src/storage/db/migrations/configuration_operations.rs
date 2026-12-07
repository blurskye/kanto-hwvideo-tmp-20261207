//! Additive ORIGINAL configuration receipts; never modifies canonical settings.
use crate::storage::db::Database;
const SCHEMA: i64 = 71012001;
const INDEX: i64 = 71012002;
const RECEIPT_AGENTS: i64 = 71012003;
pub(super) const RECEIPT_AGENTS_NAME: &str = "configuration_receipt_agent_engines";

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    // Check migration owners before any schema effect, including partial migration.
    let mut upgrade_receipt_agents = false;
    for (version, expected) in [
        (SCHEMA, "configuration_original_operations"),
        (INDEX, "configuration_original_operations_owner_index"),
        (RECEIPT_AGENTS, RECEIPT_AGENTS_NAME),
    ] {
        let applied: Option<String> =
            sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
                .bind(version)
                .fetch_optional(&mut **tx.transaction_mut())
                .await?;
        anyhow::ensure!(
            applied.as_deref().is_none_or(|name| name == expected),
            "Configuration operation migration version belongs to another owner."
        );
        if version == RECEIPT_AGENTS {
            upgrade_receipt_agents = applied.is_none();
        }
    }
    for (version, name, sql) in [
        (SCHEMA, "configuration_original_operations", "create table configuration_original_operations(runtime_id text not null check(length(runtime_id)=32),principal_id text not null references users(id),nonce text not null check(length(nonce)=64),fingerprint text not null check(length(fingerprint)=64),expected_revision bigint not null,outcome text not null check(length(cast(outcome as blob))<=2097152),recorded_at bigint not null,primary key(runtime_id,principal_id,nonce))"),
        (INDEX, "configuration_original_operations_owner_index", "create index configuration_original_operations_owner_time on configuration_original_operations(principal_id,runtime_id,recorded_at)"),
    ] {
        let applied: bool = sqlx::query_scalar("select exists(select 1 from canonical_schema_migrations where version=$1)")
            .bind(version).fetch_one(&mut **tx.transaction_mut()).await?;
        if applied { continue; }
        sqlx::query(sql).execute(&mut **tx.transaction_mut()).await?;
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3)")
            .bind(version).bind(name).bind(i64::try_from(crate::storage::unix_timestamp()?)?).execute(&mut **tx.transaction_mut()).await?;
    }
    super::bookkeeping::drop_column(
        &mut tx,
        "configuration_original_operations",
        "original_intent",
        "alter table configuration_original_operations drop column original_intent",
    )
    .await?;
    if upgrade_receipt_agents {
        remove_receipt_agent_engines(&mut tx).await?;
        super::bookkeeping::record_in(&mut tx, RECEIPT_AGENTS, RECEIPT_AGENTS_NAME).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn remove_receipt_agent_engines(
    tx: &mut crate::storage::db::Transaction<'_>,
) -> anyhow::Result<()> {
    // Leave other receipt fields and the original fingerprint alone.
    sqlx::query(
        "update configuration_original_operations
         set outcome=json_set(outcome,'$.Accepted.configuration.agents',json((
             select json_group_array(json_remove(outcome -> a.fullkey,'$.engine') order by a.key)
             from json_each(outcome,'$.Accepted.configuration.agents') a
         )))
         where exists (
             select 1 from json_each(
                 case when json_valid(outcome) then outcome else '{}' end,
                 '$.Accepted.configuration.agents'
             ) a
             where json_type(case when a.type='object' then a.value end,'$.engine') is not null
         )",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
