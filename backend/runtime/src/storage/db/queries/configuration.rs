//! Machine configuration storage: one compare-and-swap row holding the whole
//! document. Validation, assembly from legacy sources and use-case policy stay
//! with the runtime service; this module only reads and writes the row.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::configuration::{AppPreferences, MAX_CONFIGURATION_BYTES};
pub(crate) mod chat_budget;
pub(crate) mod original_operations;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod writer_tests;

pub async fn create_table(database: &Database) -> anyhow::Result<()> {
    let create = "create table if not exists machine_configuration(id integer primary key check(id=1),revision bigint not null check(revision>0),payload text not null)";
    {
        let pool = database.pool();
        sqlx::query(create).execute(pool).await?;
    }
    Ok(())
}

pub async fn exists(database: &Database) -> anyhow::Result<bool> {
    let query = "select exists(select 1 from machine_configuration where id=1)";
    Ok({
        let pool = database.pool();
        sqlx::query_scalar(query).fetch_one(pool).await?
    })
}

/// Bootstrap the single row. An existing row always wins: migration never
/// overwrites live configuration.
pub async fn insert_if_absent(database: &Database, payload: &str) -> anyhow::Result<()> {
    let query = "insert into machine_configuration(id,revision,payload) values(1,1,$1) on conflict(id) do nothing";
    {
        let pool = database.pool();
        sqlx::query(query).bind(payload).execute(pool).await?;
    }
    Ok(())
}

/// `(revision, payload)` of the single row.
pub async fn load(database: &Database) -> anyhow::Result<(i64, String)> {
    let query = "select revision,payload from machine_configuration where id=1";
    Ok({
        let pool = database.pool();
        sqlx::query_as(query).fetch_one(pool).await?
    })
}

/// Decode the single configuration document with its authoritative revision.
/// The API delegates here so admission and frontends read the same value.
pub async fn load_configuration(
    database: &Database,
) -> anyhow::Result<kanto_contracts::configuration::Configuration> {
    let (revision, payload) = load(database).await?;
    decode_configuration(revision, &payload)
}

/// Read the same document inside an existing configuration writer.
pub(crate) async fn load_configuration_in(
    tx: &mut Transaction<'_>,
) -> anyhow::Result<kanto_contracts::configuration::Configuration> {
    let (revision, payload) = load_in(tx).await?;
    decode_configuration(revision, &payload)
}

pub(crate) async fn load_in(tx: &mut Transaction<'_>) -> anyhow::Result<(i64, String)> {
    Ok(
        sqlx::query_as("select revision,payload from machine_configuration where id=1")
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}

fn decode_configuration(
    revision: i64,
    payload: &str,
) -> anyhow::Result<kanto_contracts::configuration::Configuration> {
    anyhow::ensure!(
        payload.len() <= MAX_CONFIGURATION_BYTES,
        "Configuration exceeds bounds."
    );
    let mut value: kanto_contracts::configuration::Configuration = serde_json::from_str(payload)?;
    value.revision = revision;
    for agent in &mut value.agents {
        if agent.icon.starts_with("data:") {
            kanto_platform::avatar::clear_invalid(&mut agent.icon);
        }
    }
    Ok(value)
}

/// Remove a selection in the same writer that invalidates its extension revision.
pub(crate) async fn remove_instruction_selection(
    tx: &mut Transaction<'_>,
    id: &str,
) -> anyhow::Result<bool> {
    let changed = sqlx::query(
        "update machine_configuration
         set revision=revision+1, payload=json_set(
             json_remove(payload, (
                 select fullkey from json_each(payload, '$.preferences.instruction_bundles')
                 where json_extract(value, '$.id')=$1
             )), '$.revision', revision+1)
         where id=1 and exists (
             select 1 from json_each(payload, '$.preferences.instruction_bundles')
             where json_extract(value, '$.id')=$1
         )",
    )
    .bind(id)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    Ok(changed == 1)
}

/// Preserve the machine label of an older save and remove retired agent engine keys.
pub(crate) async fn upgrade_document_in(tx: &mut Transaction<'_>) -> anyhow::Result<bool> {
    let changed = sqlx::query(
        "update machine_configuration
         set payload=json_set(payload,'$.machine_name',$1)
         where id=1 and json_type(payload,'$.machine_name') is null",
    )
    .bind(crate::configuration::default_machine_name())
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    let old_agents: Vec<i64> = sqlx::query_scalar(
        "select agent.key from machine_configuration, json_each(payload,'$.agents') agent
         where machine_configuration.id=1 and json_type(agent.value,'$.engine') is not null",
    )
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    for index in &old_agents {
        sqlx::query("update machine_configuration set payload=json_remove(payload,$1) where id=1")
            .bind(format!("$.agents[{index}].engine"))
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(changed != 0 || !old_agents.is_empty())
}

/// Move retired global values in the canonical document and in frozen execution
/// snapshots. Only SQL migration knows the retired wire keys.
#[derive(Clone, Copy)]
pub(crate) enum ModelRuleDocument {
    Machine,
    Run,
}

pub(crate) async fn upgrade_model_rules_in(
    tx: &mut Transaction<'_>,
    document: ModelRuleDocument,
) -> anyhow::Result<u64> {
    let (table, column, preferences) = match document {
        ModelRuleDocument::Machine => ("machine_configuration", "payload", "$.preferences"),
        ModelRuleDocument::Run => ("agent_runs", "request_json", "$.configuration.preferences"),
    };
    let previous = format!("json_extract({column}, '{preferences}')");
    let sql = format!(
        r#"update {table} set {column}=json_set({column},'{preferences}',json(
           json_remove(json_set({previous},'$.model_rules',
             json_patch(json_object('*',json_patch(
               case json_extract({previous},'$.codemode')
                 when 'off' then '{{"codemode":"off"}}'
                 when 'on' then '{{"codemode":"on"}}'
                 when 'only' then '{{"codemode":"only"}}'
                 else '{{}}' end,
               json_patch(
                 case json_extract({previous},'$.compaction')
                   when 'harness' then '{{"compaction":"kanto"}}'
                   when 'native' then '{{"compaction":"provider"}}'
                   else '{{}}' end,
                 case when json_type({previous},'$.context.compaction_trigger_percent')='integer'
                       and json_extract({previous},'$.context.compaction_trigger_percent') between 10 and 100
                   then json_object('compact_at',json_extract({previous},'$.context.compaction_trigger_percent'))
                   else '{{}}' end))),
               coalesce(json_extract({previous},'$.model_rules'),'{{}}'))),
             '$.codemode','$.compaction','$.context.compaction_trigger_percent')))
         where case when json_valid({column}) then
             json_type({previous},'$.codemode') is not null
             or json_type({previous},'$.compaction') is not null
             or json_type({previous},'$.context.compaction_trigger_percent') is not null
         else false end"#
    );
    Ok(sqlx::QueryBuilder::<sqlx::Sqlite>::new(sql)
        .build()
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected())
}

pub(crate) async fn upgrade_run_model_rules(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    upgrade_model_rules_in(&mut tx, ModelRuleDocument::Run).await?;
    tx.commit().await
}

/// Stage the conditional publication in the ORIGINAL authority-held writer.
/// Only the domain decides validation/authority and commits the transaction.
pub(crate) async fn save_in(
    tx: &mut Transaction<'_>,
    revision: i64,
    payload: &str,
    expected: i64,
) -> anyhow::Result<u64> {
    Ok(sqlx::query(
        "update machine_configuration set revision=$1,payload=$2 where id=1 and revision=$3",
    )
    .bind(revision)
    .bind(payload)
    .bind(expected)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected())
}

/// Low-level driver fixture setup only. No pool-CAS route in production.
#[cfg(any(test, feature = "test-support"))]
pub async fn save(
    database: &Database,
    revision: i64,
    payload: &str,
    expected: i64,
) -> anyhow::Result<u64> {
    let mut tx = database.write_transaction().await?;
    let changed = save_in(&mut tx, revision, payload, expected).await?;
    tx.commit().await?;
    Ok(changed)
}

pub async fn migrate_app_preferences(database: &Database) -> anyhow::Result<()> {
    let applied = {
        let pool = database.pool();
        sqlx::query_scalar::<_, bool>(
            "select exists(select 1 from canonical_schema_migrations where version=2)",
        )
        .fetch_one(pool)
        .await?
    };
    if applied {
        return Ok(());
    }
    let statement = {
        let _ = database.pool();
        "create table if not exists app_preferences (id integer primary key check(id=1), display_name text not null default '', custom_instructions text not null default '', composer_motion integer not null default 1, updated_at text not null default current_timestamp)"
    };
    let applied_at = crate::storage::unix_timestamp()? as i64;
    {
        let pool = database.pool();
        sqlx::query(statement).execute(pool).await?;
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values (2,'app_preferences',$1)")
                .bind(applied_at)
                .execute(pool)
                .await?;
    }
    Ok(())
}

pub async fn migrate_composer_stick_to_bottom(database: &Database) -> anyhow::Result<()> {
    let applied = {
        let pool = database.pool();
        sqlx::query_scalar::<_, bool>(
            "select exists(select 1 from canonical_schema_migrations where version=9)",
        )
        .fetch_one(pool)
        .await?
    };
    if applied {
        return Ok(());
    }
    let statement = {
        let _ = database.pool();
        "alter table app_preferences add column composer_stick_to_bottom integer not null default 0"
    };
    let applied_at = crate::storage::unix_timestamp()? as i64;
    let mut tx = database.write_transaction().await?;
    sqlx::query(statement)
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values (9,'composer_stick_to_bottom',$1)")
        .bind(applied_at)
        .execute(&mut **tx.transaction_mut())
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn migrate_subagent_preferences(database: &Database) -> anyhow::Result<()> {
    let applied = {
        let pool = database.pool();
        sqlx::query_scalar::<_, bool>(
            "select exists(select 1 from canonical_schema_migrations where version=10)",
        )
        .fetch_one(pool)
        .await?
    };
    if applied {
        return Ok(());
    }
    let statement = {
        let _ = database.pool();
        "alter table app_preferences add column subagents_enabled integer not null default 1"
    };
    // Adding the preference must not modify existing agent profiles.
    let applied_at = crate::storage::unix_timestamp()? as i64;
    let mut tx = database.write_transaction().await?;
    sqlx::query(statement)
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values (10,'subagent_preferences',$1)")
        .bind(applied_at)
        .execute(&mut **tx.transaction_mut())
        .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn load_bootstrap_preferences(
    database: &Database,
) -> anyhow::Result<(AppPreferences, String)> {
    let mut tx = database.transaction().await?;
    let has_previous = crate::storage::db::migrations::bookkeeping::has_column(
        &mut tx,
        "app_preferences",
        "custom_instructions",
    )
    .await?;
    let query = if has_previous {
        "select display_name,custom_instructions,composer_motion,composer_stick_to_bottom,subagents_enabled from app_preferences where id=1"
    } else {
        // A missing singleton can also be repaired after the column was dropped.
        "select display_name,'',composer_motion,composer_stick_to_bottom,subagents_enabled from app_preferences where id=1"
    };
    let row: Option<(String, String, bool, bool, bool)> = sqlx::query_as(query)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    Ok(row
        .map(
            |(
                display_name,
                custom_instructions,
                composer_motion,
                composer_stick_to_bottom,
                subagents_enabled,
            )| {
                (
                    AppPreferences {
                        display_name,
                        prompts: Default::default(),
                        composer_motion,
                        composer_stick_to_bottom,
                        subagents_enabled,
                        model_rules: Default::default(),
                        context: Default::default(),
                        editor: Default::default(),
                        search: Default::default(),
                        instruction_bundles: Vec::new(),
                        chat_budget: None,
                    },
                    custom_instructions,
                )
            },
        )
        .unwrap_or_default())
}

pub(crate) async fn migration_owner_in(tx: &mut Transaction<'_>) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select id from users where role='admin' and enabled=true order by id limit 1",
    )
    .fetch_optional(&mut **tx.transaction_mut())
    .await?)
}

pub(crate) async fn drop_bot_stack_in(tx: &mut Transaction<'_>, id: &str) -> anyhow::Result<bool> {
    let mut configuration = load_configuration_in(tx).await?;
    if configuration.preferences.prompts.bots.remove(id).is_none() {
        return Ok(false);
    }
    let expected = configuration.revision;
    configuration.revision = expected
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("Configuration revision exhausted"))?;
    let payload = serde_json::to_string(&configuration)?;
    anyhow::ensure!(save_in(tx, configuration.revision, &payload, expected).await? == 1);
    Ok(true)
}
