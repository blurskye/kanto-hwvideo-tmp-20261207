//! Per-chat and legacy default runtime selections.

use crate::storage::{
    db::{with_transaction, Database, Transaction},
    unix_timestamp,
};
use kanto_contracts::{
    conversations::sessions::{ChatRuntimeSelection, DefaultRuntimeSelection},
    events::{AppEvent, ChangeDomain},
};

pub(crate) async fn save_chat_runtime_in(
    tx: &mut Transaction<'_>,
    selection: &ChatRuntimeSelection,
) -> anyhow::Result<()> {
    save_runtime_selection(
        tx,
        selection.chat_id,
        &selection.agent_id,
        &selection.provider_id,
        &selection.model_id,
        selection.thinking_variant.label(),
        selection.model_selection.as_ref(),
    )
    .await?;
    for viewer in super::sidebar::chat_viewers(tx, &[selection.chat_id]).await? {
        tx.publish(
            &viewer,
            AppEvent::DataChanged {
                domain: ChangeDomain::Configuration,
            },
        );
    }
    Ok(())
}

/// Access preferences are written separately; model saves never overwrite them.
pub async fn save_runtime_selection(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    agent_id: &str,
    provider_id: &str,
    model_id: &str,
    thinking_variant: &str,
    selection: Option<&kanto_contracts::providers::pools::ModelSelection>,
) -> anyhow::Result<()> {
    let selected = selection.map(serde_json::to_string).transpose()?;
    let q = "insert into chat_runtime_selections (chat_id,agent_id,provider_id,model_id,thinking_variant,updated_at,model_selection_json) values ($1,$2,$3,$4,$5,$6,$7) on conflict(chat_id) do update set agent_id=excluded.agent_id,provider_id=excluded.provider_id,model_id=excluded.model_id,thinking_variant=excluded.thinking_variant,updated_at=excluded.updated_at,model_selection_json=excluded.model_selection_json";
    sqlx::query(q)
        .bind(chat_id)
        .bind(agent_id)
        .bind(provider_id)
        .bind(model_id)
        .bind(thinking_variant)
        .bind(unix_timestamp()?.to_string())
        .bind(selected)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub(super) async fn clear_worktree(tx: &mut Transaction<'_>, chat_id: i64) -> anyhow::Result<()> {
    sqlx::query("update chat_runtime_selections set worktree_path=null where chat_id=$1")
        .bind(chat_id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub async fn load_chat_runtime(
    database: &Database,
    chat_id: i64,
) -> anyhow::Result<Option<ChatRuntimeSelection>> {
    let query = "select agent_id,provider_id,model_id,thinking_variant,access_scope,model_selection_json,worktree_path from chat_runtime_selections where chat_id=$1";
    #[allow(clippy::type_complexity)]
    let row: Option<(
        String,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = {
        let pool = database.pool();
        sqlx::query_as(query)
            .bind(chat_id)
            .fetch_optional(pool)
            .await?
    };
    row.map(
        |(agent_id, provider_id, model_id, thinking, access, selected, worktree)| {
            let access_scope = access
                .map(|value| serde_json::from_value(serde_json::Value::String(value)))
                .transpose()?;
            Ok(ChatRuntimeSelection {
                model_selection: selected
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
                access_scope,
                chat_id,
                agent_id,
                provider_id,
                model_id,
                thinking_variant: kanto_contracts::providers::ThinkingVariant::from_label(
                    &thinking,
                ),
                worktree,
            })
        },
    )
    .transpose()
}

/// Live preference authority inside the writer transaction. Administrator
/// status never bypasses another task/bot's recorded ownership.
pub(crate) async fn access_preference_authorized(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    principal: &str,
) -> anyhow::Result<bool> {
    let q = "select exists(select 1 from chats c where c.id=$1 and exists(select 1 from users u where u.id=$2 and u.enabled=true and u.role='admin') and not exists(select 1 from chat_bots cb where cb.chat_id=c.id and not exists(select 1 from bots b where b.id=cb.bot_id and b.principal_id=$2)) and not exists(select 1 from task_executions t join agent_runs r on r.root_run_id=t.run_id where r.chat_id=c.id and t.principal_id<>$2))";
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(q)
        .bind(chat_id)
        .bind(principal)
        .fetch_one(&mut **conn)
        .await?))
}

/// Initialize only a MISSING selection from the backend's configuration, never
/// frontend-captured model/agent fields. Existing selection columns are untouched.
/// A chat without a saved selection or real configured default remains unavailable
/// until its first admitted send; empty/fictitious model values are not created.
pub(crate) async fn initialize_runtime_for_access(
    tx: &mut Transaction<'_>,
    chat_id: i64,
) -> anyhow::Result<bool> {
    let exists: bool =
        sqlx::query_scalar("select exists(select 1 from chat_runtime_selections where chat_id=$1)")
            .bind(chat_id)
            .fetch_one(&mut **tx.transaction_mut())
            .await?;
    if exists {
        return Ok(true);
    }
    let configuration = match super::super::configuration::load_configuration_in(tx).await {
        Ok(configuration) => configuration,
        Err(error)
            if matches!(
                error.downcast_ref::<sqlx::Error>(),
                Some(sqlx::Error::RowNotFound)
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    let Some(default) = configuration.default_runtime else {
        return Ok(false);
    };
    if default.model_selection.is_none()
        && (default.provider_id.trim().is_empty() || default.model_id.trim().is_empty())
    {
        return Ok(false);
    }
    let selected = default
        .model_selection
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    sqlx::query("insert into chat_runtime_selections(chat_id,agent_id,provider_id,model_id,thinking_variant,updated_at,model_selection_json) values($1,$2,$3,$4,$5,$6,$7) on conflict(chat_id) do nothing")
        .bind(chat_id).bind(default.agent_id).bind(default.provider_id)
        .bind(default.model_id).bind(default.thinking_variant.label())
        .bind(unix_timestamp()?.to_string()).bind(selected).execute(&mut **tx.transaction_mut()).await?;
    Ok(true)
}

pub async fn legacy_load_default_runtime(
    database: &Database,
) -> anyhow::Result<Option<DefaultRuntimeSelection>> {
    let query = "select agent_id,provider_id,model_id,thinking_variant from default_runtime_selection where id=1";
    let row: Option<(String, String, String, String)> = {
        let pool = database.pool();
        sqlx::query_as(query).fetch_optional(pool).await?
    };
    Ok(row.map(
        |(agent_id, provider_id, model_id, thinking)| DefaultRuntimeSelection {
            model_selection: None,
            agent_id,
            provider_id,
            model_id,
            thinking_variant: kanto_contracts::providers::ThinkingVariant::from_label(&thinking),
        },
    ))
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    #[tokio::test]
    async fn pool_intent_roundtrips_and_runtime_saves_never_replace_access_choice() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        sqlx::query("insert into chats(id,title) values(1,'owned fixture')")
            .execute(db.pool())
            .await
            .unwrap();
        let selection = ChatRuntimeSelection {
            chat_id: 1,
            agent_id: "agent".into(),
            provider_id: "display-provider".into(),
            model_id: "display-model".into(),
            thinking_variant: kanto_contracts::providers::ThinkingVariant::Default,
            access_scope: None,
            model_selection: Some(
                kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                    pool_id: "pool".into(),
                    alias_id: "alias".into(),
                    revision: 9,
                },
            ),
            worktree: None,
        };
        let mut tx = db.write_transaction().await.unwrap();
        save_chat_runtime_in(&mut tx, &selection).await.unwrap();
        tx.commit().await.unwrap();
        sqlx::query("update chat_runtime_selections set access_scope='read_only' where chat_id=1")
            .execute(db.pool())
            .await
            .unwrap();
        let mut next = selection.clone();
        next.access_scope = Some(kanto_contracts::runs::access::AccessScope::FullAccess);
        let mut tx = db.write_transaction().await.unwrap();
        save_chat_runtime_in(&mut tx, &next).await.unwrap();
        tx.commit().await.unwrap();
        let retained = load_chat_runtime(&db, 1).await.unwrap().unwrap();
        assert_eq!(retained.model_selection, selection.model_selection);
        assert_eq!(
            retained.access_scope,
            Some(kanto_contracts::runs::access::AccessScope::ReadOnly)
        );
        assert_eq!(retained.provider_id, selection.provider_id);
    }
}
