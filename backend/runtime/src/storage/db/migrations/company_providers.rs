//! Consolidate the old standalone provider IDs on disk, not at provider lookup.
use std::collections::BTreeSet;

use serde_json::{Map, Value};
use sqlx::AssertSqlSafe;

use crate::storage::db::{queries, Database, Transaction};

const VERSION: i64 = 71148105;
const NAME: &str = "company_provider_ids";

struct Move {
    old: &'static str,
    old_method: &'static str,
    company: &'static str,
    method: &'static str,
    region: &'static str,
}

impl Move {
    const fn new(
        old: &'static str,
        old_method: &'static str,
        company: &'static str,
        method: &'static str,
        region: &'static str,
    ) -> Self {
        Self {
            old,
            old_method,
            company,
            method,
            region,
        }
    }
}

const MOVES: &[Move] = &[
    Move::new("openai_codex", "oauth", "openai", "codex_signin", ""),
    Move::new(
        "gemini_subscription",
        "oauth",
        "google",
        "gemini_signin",
        "",
    ),
    Move::new("google_vertex", "api_key", "google", "vertex", ""),
    Move::new(
        "antigravity_subscription",
        "oauth",
        "google",
        "antigravity_signin",
        "",
    ),
    Move::new("xai_subscription", "oauth", "xai", "subscription", ""),
    Move::new("qwen_subscription", "oauth", "alibaba", "qwen_signin", ""),
    Move::new(
        "qwen_token_plan",
        "api_key",
        "alibaba",
        "token_plan",
        "intl",
    ),
    Move::new(
        "qwen_token_plan_cn",
        "api_key",
        "alibaba",
        "token_plan",
        "cn",
    ),
    Move::new(
        "alibaba_coding_plan",
        "api_key",
        "alibaba",
        "coding_plan",
        "",
    ),
    Move::new(
        "xiaomi_token_plan_ams",
        "api_key",
        "xiaomi",
        "token_plan",
        "ams",
    ),
    Move::new(
        "xiaomi_token_plan_cn",
        "api_key",
        "xiaomi",
        "token_plan",
        "cn",
    ),
    Move::new(
        "xiaomi_token_plan_sgp",
        "api_key",
        "xiaomi",
        "token_plan",
        "sgp",
    ),
    Move::new("zai_coding", "api_key", "zai", "coding_plan", "global"),
    Move::new("zai_coding_cn", "api_key", "zai", "coding_plan", "cn"),
    Move::new("moonshotai_cn", "api_key", "moonshotai", "api_key", "cn"),
    Move::new("kimi_coding", "oauth", "moonshotai", "kimi_coding", ""),
    Move::new("minimax_cn", "api_key", "minimax", "api_key", "cn"),
    Move::new("copilot_acp", "oauth", "github_copilot", "signin", ""),
];

// These have no method or region column. Model catalog/order and model settings
// tables were already retired by the domain migrations. The live account catalog
// is provider_account_scopes.observation; model rules live in machine_configuration.
const PROVIDER_COLUMNS: &[(&str, &str)] = &[
    ("agents", "provider"),
    ("bots", "provider"),
    ("default_runtime_selection", "provider_id"),
    ("chat_runtime_selections", "provider_id"),
    ("chat_context_usage", "provider_id"),
    ("provider_account_tombstones", "provider_id"),
    ("provider_adapter_data", "provider_id"),
    ("provider_remote_usage", "provider_id"),
    ("provider_tool_bindings", "provider_id"),
    ("provider_usage_attempts", "provider_id"),
    ("provider_quota_samples", "provider_id"),
    ("provider_reset_operations", "provider_id"),
    ("provider_sessions", "provider_id"),
    ("maintenance_usage_cache_revisions", "provider_id"),
    ("accepted_single_provider_operations", "provider_id"),
];

const JSON_COLUMNS: &[(&str, &str)] = &[
    ("bots", "model_selection"),
    ("chat_runtime_selections", "model_selection_json"),
    ("provider_account_scopes", "observation"),
    ("provider_adapter_data", "payload_json"),
    ("provider_remote_usage", "usage_json"),
    ("provider_pools", "payload"),
    ("provider_route_reservations", "route_json"),
    ("provider_route_reservations", "failure_scope_json"),
    ("provider_usage_attempts", "payload"),
    ("provider_quota_samples", "payload"),
    ("provider_passive_quota", "payload"),
    ("provider_reset_operations", "authority_json"),
    ("provider_reset_operations", "affected_windows"),
    ("messages", "provider_payload_json"),
    ("agent_runs", "request_json"),
    ("agent_run_events", "event_json"),
    ("provider_session_observations", "payload_json"),
    ("model_serving_settings", "definition"),
    ("model_serving_keys", "definition"),
    ("provider_http_identity", "document"),
    ("memory_settings", "agent_model"),
    ("memory_settings", "provider_embedding"),
    ("memory_embedding_spaces", "binding_json"),
    ("media_settings", "payload"),
    ("media_operations", "view_json"),
    ("conversation_calls", "view_json"),
    ("conversation_calls", "intent_json"),
    ("conversation_voice_turns", "transcription_usage_json"),
    ("prompt_schedules", "definition_json"),
    ("prompt_schedule_occurrences", "definition_json"),
    ("workflow_definitions", "definition_json"),
    ("workflow_definition_versions", "definition_json"),
    ("accepted_single_provider_operations", "request_json"),
    ("single_provider_received_events", "event_json"),
    ("configuration_original_operations", "outcome"),
];

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    if super::applied(database, VERSION).await? {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    if super::bookkeeping::applied_in(&mut tx, VERSION, NAME).await? {
        return Ok(());
    }

    // The normal immutability check still protects every write outside this
    // transaction. Restore its checked-in definition, not SQL read from disk.
    let had_trigger: bool = sqlx::query_scalar(
        "select exists(select 1 from sqlite_schema
         where type='trigger' and name='single_provider_intent_immutable')",
    )
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    sqlx::query("drop trigger if exists single_provider_intent_immutable")
        .execute(&mut **tx.transaction_mut())
        .await?;

    let mut retired = BTreeSet::new();
    for entry in MOVES {
        // The old standalone IDs had one method, stored as blank or the
        // original method ID. Other methods have no successor on this route.
        let unsupported: Vec<String> = sqlx::query_scalar(
            "select id from provider_accounts where provider_id=$1 and method not in ('',$2,$3)",
        )
        .bind(entry.old)
        .bind(entry.old_method)
        .bind(entry.method)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
        for account in unsupported {
            remove_account(&mut tx, entry.old, &account).await?;
            retired.insert(account);
        }
    }

    let codex = pin_codex_selections(&mut tx).await?;
    rewrite_configuration(&mut tx, &retired, codex.as_deref()).await?;
    for &(table, column) in JSON_COLUMNS {
        rewrite_column(&mut tx, table, column, &retired).await?;
    }

    for entry in MOVES {
        for &(table, column) in PROVIDER_COLUMNS {
            // Only identifiers from PROVIDER_COLUMNS enter these statements;
            // provider IDs are bound. An existing canonical cache key wins.
            let sql = format!("update or ignore {table} set {column}=$2 where {column}=$1");
            sqlx::query(AssertSqlSafe(sql))
                .bind(entry.old)
                .bind(entry.company)
                .execute(&mut **tx.transaction_mut())
                .await?;
            if matches!(
                table,
                "provider_adapter_data"
                    | "provider_remote_usage"
                    | "maintenance_usage_cache_revisions"
            ) {
                let sql = format!("delete from {table} where {column}=$1");
                sqlx::query(AssertSqlSafe(sql))
                    .bind(entry.old)
                    .execute(&mut **tx.transaction_mut())
                    .await?;
            } else {
                let sql = format!("select exists(select 1 from {table} where {column}=$1)");
                let remaining: bool = sqlx::query_scalar(AssertSqlSafe(sql))
                    .bind(entry.old)
                    .fetch_one(&mut **tx.transaction_mut())
                    .await?;
                anyhow::ensure!(!remaining, "Provider identity collision in {table}");
            }
        }
        // Existing per-company default wins. The old pool keeps its slug and aliases.
        sqlx::query(
            "update or ignore provider_pools set default_provider=$2 where default_provider=$1",
        )
        .bind(entry.old)
        .bind(entry.company)
        .execute(&mut **tx.transaction_mut())
        .await?;
        sqlx::query("update provider_pools set default_provider=null where default_provider=$1")
            .bind(entry.old)
            .execute(&mut **tx.transaction_mut())
            .await?;
        // Cooldowns are observations, not authority. Keep an existing company
        // observation if both the standalone and company keys were populated.
        sqlx::query("update or ignore provider_route_capacity set capacity_key='provider:'||$2 where capacity_key='provider:'||$1")
            .bind(entry.old).bind(entry.company).execute(&mut **tx.transaction_mut()).await?;
        sqlx::query("delete from provider_route_capacity where capacity_key='provider:'||$1")
            .bind(entry.old)
            .execute(&mut **tx.transaction_mut())
            .await?;

        sqlx::query(
            "update provider_connection_attempts set provider_id=$2,method=$3 where provider_id=$1",
        )
        .bind(entry.old)
        .bind(entry.company)
        .bind(entry.method)
        .execute(&mut **tx.transaction_mut())
        .await?;
        sqlx::query(
            "update provider_accounts set provider_id=$2,method=$3,region=$4 where provider_id=$1",
        )
        .bind(entry.old)
        .bind(entry.company)
        .bind(entry.method)
        .bind(entry.region)
        .execute(&mut **tx.transaction_mut())
        .await?;
    }

    // Keep the duplicated JSON field consistent with the indexed column.
    sqlx::query("update provider_pools set payload=json_set(payload,'$.default_provider',default_provider) where json_valid(payload) and json_extract(payload,'$.default_provider') is not default_provider")
        .execute(&mut **tx.transaction_mut()).await?;
    if had_trigger {
        super::provider_operations::install_intent_trigger(&mut tx).await?;
    }
    super::record_in(&mut tx, VERSION, NAME).await?;
    tx.commit().await
}

async fn remove_account(tx: &mut Transaction<'_>, provider: &str, id: &str) -> anyhow::Result<()> {
    queries::providers::delete_account_in(tx, provider, id, 0).await?;
    for statement in [
        "update provider_account_tombstones set provider_id=null,cleanup_pending=0 where id=$1",
        "delete from provider_tool_bindings where account_id=$1",
        "delete from provider_route_subject_bindings where account_id=$1",
        "delete from provider_route_reservations where account_id=$1",
        "delete from provider_route_capacity where quota_account=$1 or capacity_key='account:'||$1",
        "delete from provider_sessions where account_id=$1",
        "delete from provider_usage_attempts where account_id=$1",
        "delete from provider_reset_operations where account_id=$1",
        "delete from maintenance_usage_cache_revisions where account_id=$1",
        "delete from single_provider_received_events where (principal_id,operation_id) in (select principal_id,operation_id from accepted_single_provider_operations where account_id=$1)",
        "delete from accepted_single_provider_operations where account_id=$1",
    ] {
        sqlx::query(statement)
            .bind(id)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}

async fn pin_codex_selections(tx: &mut Transaction<'_>) -> anyhow::Result<Option<String>> {
    // These older flat pins implicitly meant a Codex account, not whichever
    // OpenAI API-key account happens to exist after consolidation.
    sqlx::query(
        "update bots as b set model_selection=(
           select case when count(*)=1 then json_object('kind','direct','provider_id','openai',
                  'account_id',min(a.id),'model_id',b.model,'protocol','OpenAiResponses') end
           from provider_accounts a join provider_account_scopes s on s.account_id=a.id
           where a.provider_id='openai_codex' and s.principal_id=b.principal_id)
         where b.provider='openai_codex' and b.model<>'' and b.model_selection is null",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    let account: Option<String> = sqlx::query_scalar(
        "select case when count(*)=1 then min(a.id) end from provider_accounts a
         join provider_account_scopes s on s.account_id=a.id where a.provider_id='openai_codex'",
    )
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if let Some(account) = &account {
        sqlx::query(
            "update chat_runtime_selections set model_selection_json=json_object(
               'kind','direct','provider_id','openai','account_id',$1,
               'model_id',model_id,'protocol','OpenAiResponses')
             where provider_id='openai_codex' and model_id<>'' and model_selection_json is null",
        )
        .bind(account)
        .execute(&mut **tx.transaction_mut())
        .await?;
    }
    Ok(account)
}

fn pin_codex(value: &mut Value, provider: &str, model: &str, account: &str) -> bool {
    if value.get(provider).and_then(Value::as_str) != Some("openai_codex")
        || value
            .get("model_selection")
            .is_some_and(|selection| !selection.is_null())
    {
        return false;
    }
    let Some(model) = value
        .get(model)
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    else {
        return false;
    };
    value["model_selection"] = serde_json::json!({
        "kind": "direct", "provider_id": "openai", "account_id": account,
        "model_id": model, "protocol": "OpenAiResponses"
    });
    true
}

async fn rewrite_configuration(
    tx: &mut Transaction<'_>,
    retired: &BTreeSet<String>,
    codex: Option<&str>,
) -> anyhow::Result<()> {
    let (revision, payload) = queries::configuration::load_in(tx).await?;
    let mut value: Value = serde_json::from_str(&payload)?;
    let mut changed = false;
    if let Some(default) = value.get_mut("default_runtime") {
        if default
            .get("model_selection")
            .is_some_and(|selection| retired_reference(selection, retired))
        {
            *default = Value::Null;
            changed = true;
        } else if let Some(account) = codex {
            changed |= pin_codex(default, "provider_id", "model_id", account);
        }
    }
    if let Some(account) = codex {
        if let Some(agents) = value.get_mut("agents").and_then(Value::as_array_mut) {
            for agent in agents {
                changed |= pin_codex(agent, "provider", "model", account);
            }
        }
    }
    changed |= rewrite(&mut value, retired);
    if changed {
        let next = revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Configuration revision exhausted"))?;
        value["revision"] = next.into();
        anyhow::ensure!(
            queries::configuration::save_in(tx, next, &serde_json::to_string(&value)?, revision)
                .await?
                == 1,
            "Configuration changed during provider migration"
        );
    }
    Ok(())
}

async fn rewrite_column(
    tx: &mut Transaction<'_>,
    table: &str,
    column: &str,
    retired: &BTreeSet<String>,
) -> anyhow::Result<()> {
    // Select by JSON values, never replace arbitrary text (a chat message or
    // provider prompt can legitimately spell an old ID). Page potentially long
    // histories instead of loading all their payloads at startup. Only the
    // identifiers in JSON_COLUMNS and literal old IDs in MOVES enter the SQL.
    let filter = MOVES
        .iter()
        .map(|entry| format!("instr(d.{column},'\"{}\"')>0", entry.old))
        .collect::<Vec<_>>()
        .join(" or ");
    let extra = if retired.is_empty() {
        String::new()
    } else {
        format!(" or instr(d.{column}, '\"account_id\"')>0 or instr(d.{column}, '\"preferred_account_id\"')>0 or instr(d.{column}, '\"provider_account_id\"')>0")
    };
    let select = format!("select rowid,{column} from {table} d where rowid>?1 and ({filter}{extra}) order by rowid limit 64");
    let update = format!("update {table} set {column}=$2 where rowid=$1");
    let mut cursor = i64::MIN;
    loop {
        let rows: Vec<(i64, String)> = sqlx::query_as(AssertSqlSafe(select.as_str()))
            .bind(cursor)
            .fetch_all(&mut **tx.transaction_mut())
            .await?;
        if rows.is_empty() {
            return Ok(());
        }
        for (row, payload) in rows {
            cursor = row;
            let Ok(mut value) = serde_json::from_str::<Value>(&payload) else {
                // Do not attempt to repair unrelated malformed historical JSON.
                continue;
            };
            let disconnect = retired_reference(&value, retired);
            if disconnect && matches!(table, "bots" | "chat_runtime_selections") {
                let clear = if table == "bots" {
                    "update bots set provider='',model='',thinking_variant='',model_selection=null where rowid=$1"
                } else {
                    "delete from chat_runtime_selections where rowid=$1"
                };
                sqlx::query(clear)
                    .bind(row)
                    .execute(&mut **tx.transaction_mut())
                    .await?;
            } else if rewrite(&mut value, retired) {
                sqlx::query(AssertSqlSafe(update.as_str()))
                    .bind(row)
                    .bind(serde_json::to_string(&value)?)
                    .execute(&mut **tx.transaction_mut())
                    .await?;
            }
        }
    }
}

fn destination(id: &str) -> Option<&'static str> {
    MOVES
        .iter()
        .find(|entry| entry.old == id)
        .map(|entry| entry.company)
}

fn provider_key(key: &str) -> bool {
    matches!(
        key,
        "provider" | "provider_id" | "preferred_provider_id" | "default_provider"
    )
}

fn account_key(key: &str) -> bool {
    matches!(
        key,
        "account_id" | "preferred_account_id" | "provider_account_id"
    )
}

fn retired_reference(value: &Value, retired: &BTreeSet<String>) -> bool {
    value.as_object().is_some_and(|fields| {
        fields.iter().any(|(key, value)| {
            account_key(key) && value.as_str().is_some_and(|id| retired.contains(id))
        })
    })
}

fn rewrite(value: &mut Value, retired: &BTreeSet<String>) -> bool {
    match value {
        Value::Array(values) => {
            let old = values.len();
            values.retain(|value| !retired_reference(value, retired));
            let removed = old != values.len();
            values
                .iter_mut()
                .fold(removed, |changed, value| rewrite(value, retired) | changed)
        }
        Value::Object(fields) => {
            let mut changed = false;
            let lost_model = fields
                .get("model_selection")
                .is_some_and(|selection| retired_reference(selection, retired));
            if lost_model {
                for key in [
                    "provider",
                    "provider_id",
                    "model",
                    "model_id",
                    "default_thinking_variant",
                ] {
                    if let Some(value) = fields.get_mut(key) {
                        *value = "".into();
                    }
                }
            }
            for (key, value) in fields {
                if let Some(company) = provider_key(key)
                    .then(|| value.as_str().and_then(destination))
                    .flatten()
                {
                    *value = company.into();
                    changed = true;
                } else if account_key(key) && value.as_str().is_some_and(|id| retired.contains(id))
                {
                    *value = if key == "preferred_account_id" {
                        Value::Null
                    } else {
                        "".into()
                    };
                    changed = true;
                } else if key == "model_selection" && lost_model {
                    *value = Value::Null;
                    changed = true;
                } else if key == "providers" {
                    if let Some(providers) = value.as_object_mut() {
                        changed |= rewrite_provider_rules(providers);
                    }
                    changed |= rewrite(value, retired);
                } else if !matches!(
                    key.as_str(),
                    "metadata" | "arguments" | "args" | "tool_calls" | "body" | "headers"
                ) {
                    changed |= rewrite(value, retired);
                }
            }
            changed
        }
        _ => false,
    }
}

fn rewrite_provider_rules(providers: &mut Map<String, Value>) -> bool {
    let mut changed = false;
    for entry in MOVES {
        if let Some(rule) = providers.remove(entry.old) {
            let current = providers
                .entry(entry.company)
                .or_insert_with(|| Value::Object(Map::new()));
            if let (Some(defaults), Some(current)) = (rule.as_object(), current.as_object_mut()) {
                for (key, value) in defaults {
                    if !value.is_null() && current.get(key).is_none_or(Value::is_null) {
                        current.insert(key.clone(), value.clone());
                    }
                }
            }
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn upgrades_provider_references_without_replacing_the_codex_account() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        super::super::canonical::migrate(&db).await.unwrap();
        crate::storage::db::test_support::seed_user(&db, "owner").await;
        sqlx::query("delete from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::raw_sql(
            r#"
            delete from machine_configuration;
            insert into provider_accounts(id,provider_id,label,created_at,updated_at,method)
                values('codex-account','openai_codex','Codex',1,1,''),
                      ('key-account','openai','API key',1,1,'api_key'),
                      ('regional','xiaomi_token_plan_cn','MiMo',1,1,'api_key'),
                      ('other-auth','gemini_subscription','Gemini',1,1,'oauth'),
                      ('no-successor','openai_codex','Removed method',1,1,'unknown-method');
            insert into provider_credentials(account_id,protected_blob,updated_at)
                values('codex-account','protected-codex-fixture',1),
                      ('no-successor','protected-removed-fixture',1);
            insert into provider_account_scopes(account_id,principal_id,valid,observation)
                values('codex-account','owner',1,
                    '{"models":[{"id":"gpt","provider_id":"openai_codex"}],"usage":{},"cached_at":1}'),
                      ('no-successor','owner',0,null);
            insert into agents(id,name,description,icon,provider,model,default_thinking_variant)
                values('legacy-agent','Legacy','','','openai_codex','gpt','Medium');
            insert into default_runtime_selection(id,agent_id,provider_id,model_id,thinking_variant)
                values(1,'legacy-agent','openai_codex','gpt','Medium');
            insert into bots(id,principal_id,name,icon,agent_id,provider,model,thinking_variant,created_at,model_selection)
                values('bot','owner','Bot','','legacy-agent','openai_codex','gpt','Medium',1,null),
                      ('no-successor-bot','owner','Keep this bot','','legacy-agent','openai_codex','gpt','Medium',1,
                       '{"kind":"direct","provider_id":"openai_codex","account_id":"no-successor","model_id":"gpt","protocol":"OpenAiResponses"}');
            insert into chats(id,title) values(1,'Keep this chat');
            insert into messages(chat_id,role,content) values(1,'user','Keep this message');
            insert into chat_runtime_selections(chat_id,agent_id,provider_id,model_id,thinking_variant)
                values(1,'legacy-agent','openai_codex','gpt','Medium');
            insert into chat_context_usage(chat_id,provider_id,model_id,input_tokens,output_tokens)
                values(1,'openai_codex','gpt',1,2);
            insert into provider_pools(id,principal_id,slug,default_provider,revision,payload,updated_at)
                values('pool','owner','codex','openai_codex',1,
                  '{"default_provider":"openai_codex","aliases":[{"targets":[{"provider_id":"openai_codex","account_id":"codex-account"},{"provider_id":"openai_codex","account_id":"no-successor"}]}]}',1);
            insert into provider_route_reservations(id,principal_id,run_id,logical_id,ordinal,account_id,tokens,state,route_json,created_at)
                values('route','owner','run','logical',0,'codex-account',1,'completed',
                    '{"provider_id":"openai_codex","account_id":"codex-account"}',1);
            insert into provider_tool_bindings(tool_name,provider_id,account_id,updated_at)
                values('fixture_tool','openai_codex','codex-account',1),
                      ('removed_tool','openai_codex','no-successor',1);
            insert into accepted_single_provider_operations
                (principal_id,operation_id,intent_hash,provider_id,account_id,model_id,model_revision,account_revision,request_json,input_ceiling,output_ceiling,deadline,state,created_at)
                values('owner','legacy-operation','fixture-hash','openai_codex','codex-account','gpt',1,1,
                    '{"provider_id":"openai_codex"}',1,1,10,'completed',1);
            insert into provider_remote_usage(provider_id,account_id,usage_json,cached_at)
                values('openai_codex','codex-account','{"provider_id":"openai_codex"}',1);
            insert into provider_usage_attempts
                (attempt_id,logical_id,principal_id,logical_started_at,started_at,observed_at,revision,provider_id,account_id,model_id,operation,origin,outcome,account_label,payload)
                values('attempt','logical','owner',1,1,1,1,'openai_codex','codex-account','gpt','conversation','chat','completed','Codex',
                    '{"provider_id":"openai_codex","account_id":"codex-account"}');
            "#,
        )
        .execute(db.pool())
        .await
        .unwrap();
        // Seed the aggregate from the pre-merge rows, then simulate an installation
        // that already stored both preferences and the old registry references.
        crate::configuration::service::migrate(&db).await.unwrap();
        sqlx::query(
            r#"update machine_configuration set payload=json_set(payload,'$.preferences.model_rules.providers',
                json('{"openai_codex":{"compact_at":78}}'))"#,
        )
        .execute(db.pool())
        .await
        .unwrap();

        for _ in 0..2 {
            super::super::canonical::migrate(&db).await.unwrap();
            let provider: String = sqlx::query_scalar(
                "select provider_id from accepted_single_provider_operations where operation_id='legacy-operation'",
            )
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(provider, "openai");
            let error = sqlx::query(
                "update accepted_single_provider_operations set model_id='other' where operation_id='legacy-operation'",
            )
            .execute(db.pool())
            .await
            .expect_err("the migrated provider intent must still be immutable");
            assert!(error
                .to_string()
                .contains("Accepted provider intent is immutable"));

            let saved = queries::configuration::load_configuration(&db)
                .await
                .unwrap();
            let default = saved.default_runtime.unwrap();
            assert_eq!(default.provider_id, "openai");
            for selection in [
                default.model_selection,
                saved
                    .agents
                    .iter()
                    .find(|agent| agent.id == "legacy-agent")
                    .unwrap()
                    .model_selection
                    .clone(),
            ] {
                assert!(
                    matches!(selection, Some(kanto_contracts::providers::pools::ModelSelection::Direct {
                    provider_id, account_id, ..
                }) if provider_id == "openai" && account_id == "codex-account")
                );
            }
            assert_eq!(
                saved.preferences.model_rules.providers["openai"].compact_at,
                Some(78)
            );
            let accounts: Vec<(String, String, String, String)> = sqlx::query_as(
                "select id,provider_id,method,region from provider_accounts order by id",
            )
            .fetch_all(db.pool())
            .await
            .unwrap();
            assert_eq!(
                accounts
                    .iter()
                    .map(|(id, provider, method, region)| (
                        id.as_str(),
                        provider.as_str(),
                        method.as_str(),
                        region.as_str()
                    ))
                    .collect::<Vec<_>>(),
                [
                    ("codex-account", "openai", "codex_signin", ""),
                    ("key-account", "openai", "api_key", ""),
                    ("other-auth", "google", "gemini_signin", ""),
                    ("regional", "xiaomi", "token_plan", "cn"),
                ],
            );
            let credentials: Vec<(String, String)> =
                sqlx::query_as("select account_id,protected_blob from provider_credentials")
                    .fetch_all(db.pool())
                    .await
                    .unwrap();
            assert_eq!(
                credentials,
                [(
                    "codex-account".to_owned(),
                    "protected-codex-fixture".to_owned()
                )]
            );
            let (provider, model, selection): (String, String, Option<String>) = sqlx::query_as(
                "select provider,model,model_selection from bots where id='no-successor-bot'",
            )
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(
                (provider.as_str(), model.as_str(), selection),
                ("", "", None)
            );
            let catalog_provider: String = sqlx::query_scalar(
                "select json_extract(observation,'$.models[0].provider_id') from provider_account_scopes where account_id='codex-account' and valid",
            )
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(catalog_provider, "openai");
            let payload: String =
                sqlx::query_scalar("select payload from provider_pools where id='pool'")
                    .fetch_one(db.pool())
                    .await
                    .unwrap();
            let pool: Value = serde_json::from_str(&payload).unwrap();
            assert_eq!(pool["default_provider"], "openai");
            assert_eq!(pool["aliases"][0]["targets"].as_array().unwrap().len(), 1);
            assert_eq!(
                pool["aliases"][0]["targets"][0]["account_id"],
                "codex-account"
            );
            let message: String =
                sqlx::query_scalar("select content from messages where chat_id=1")
                    .fetch_one(db.pool())
                    .await
                    .unwrap();
            assert_eq!(message, "Keep this message");

            // Check the entire upgraded fixture, including JSON payloads and
            // provider IDs in tables that were not explicitly asserted above.
            let columns: Vec<(String, String)> = sqlx::query_as(
                "select s.name,p.name from sqlite_schema s join pragma_table_info(s.name) p
                 where s.type='table' and s.name not like 'sqlite_%'",
            )
            .fetch_all(db.pool())
            .await
            .unwrap();
            for (table, column) in columns {
                // Quote and escape schema names as SQLite identifiers, never as SQL.
                let table = table.replace('"', "\"\"");
                let column = column.replace('"', "\"\"");
                let sql = format!(
                    r#"select distinct cast("{column}" as text) from "{table}" where typeof("{column}")='text'"#
                );
                let values: Vec<String> = sqlx::query_scalar(AssertSqlSafe(sql))
                    .fetch_all(db.pool())
                    .await
                    .unwrap();
                for entry in MOVES {
                    let quoted = format!("\"{}\"", entry.old);
                    assert!(
                        values
                            .iter()
                            .all(|value| value != entry.old && !value.contains(&quoted)),
                        "{table}.{column} retained {}",
                        entry.old
                    );
                }
            }
        }
    }
}
