//! Chat access, next-send pool and worktree preferences. Existing choices stay unchanged.
use super::bookkeeping::{add_column, applied_in, record_in};
use crate::storage::db::Database;

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    // Versions through 23 belong to retained installation history.
    if !applied_in(&mut tx, 25, "chat_access_scope").await? {
        add_column(&mut tx, "chat_runtime_selections", "access_scope", "alter table chat_runtime_selections add column access_scope text check(access_scope in ('read_only','project_only','full_access'))").await?;
        record_in(&mut tx, 25, "chat_access_scope").await?;
    }
    let pool_applied = applied_in(&mut tx, 710044, "settings_chat_pool_selection").await?;
    add_column(
        &mut tx,
        "chat_runtime_selections",
        "model_selection_json",
        "alter table chat_runtime_selections add column model_selection_json text",
    )
    .await?;
    if !pool_applied {
        record_in(&mut tx, 710044, "settings_chat_pool_selection").await?;
    }
    // The chat's worktree: a path inside its project. Null is the project folder.
    let worktree_applied = applied_in(&mut tx, 710052, "chat_worktree").await?;
    add_column(
        &mut tx,
        "chat_runtime_selections",
        "worktree_path",
        "alter table chat_runtime_selections add column worktree_path text",
    )
    .await?;
    if !worktree_applied {
        record_in(&mut tx, 710052, "chat_worktree").await?;
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn additive_migration_preserves_legacy_choices_and_snapshots() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&database)
            .await
            .unwrap();
        // Model an installed database immediately before this appended migration.
        sqlx::query("delete from canonical_schema_migrations where version=25")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("alter table chat_runtime_selections drop column access_scope")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("insert into chats(id,title) values(1,'retained')")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("insert into chat_runtime_selections(chat_id,agent_id,provider_id,model_id,thinking_variant) values(1,'a','p','m','High')").execute(database.pool()).await.unwrap();
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values(20,'retained_20',0),(21,'retained_21',0),(22,'retained_22',0),(23,'retained_23',0)").execute(database.pool()).await.unwrap();
        let snapshot = r#"{"prompt":"legacy","execution_principal":"owner"}"#;
        crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
            &database, "legacy", 1, snapshot,
        )
        .await
        .unwrap();
        // A different version owner is an error, not an ignored migration.
        // Failed DDL+record work must also roll back instead of leaving an
        // unrecorded partial schema.
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values(25,'other_owner',0)").execute(database.pool()).await.unwrap();
        assert!(migrate(&database).await.is_err());
        let columns: i64 = sqlx::query_scalar("select count(*) from pragma_table_info('chat_runtime_selections') where name='access_scope'").fetch_one(database.pool()).await.unwrap();
        assert_eq!(columns, 0);
        sqlx::query(
            "delete from canonical_schema_migrations where version=25 and name='other_owner'",
        )
        .execute(database.pool())
        .await
        .unwrap();
        sqlx::query("create trigger refuse_access_record before insert on canonical_schema_migrations when new.version=25 begin select raise(abort,'access record fault'); end").execute(database.pool()).await.unwrap();
        assert!(migrate(&database).await.is_err());
        let columns: i64 = sqlx::query_scalar("select count(*) from pragma_table_info('chat_runtime_selections') where name='access_scope'").fetch_one(database.pool()).await.unwrap();
        assert_eq!(columns, 0);
        sqlx::query("drop trigger refuse_access_record")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("alter table chat_runtime_selections drop column worktree_path")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query(
            "update canonical_schema_migrations set name='other_owner' where version=710052",
        )
        .execute(database.pool())
        .await
        .unwrap();
        assert!(migrate(&database).await.is_err());
        let columns: i64 = sqlx::query_scalar(
            "select count(*) from pragma_table_info('chat_runtime_selections') where name in ('access_scope','worktree_path')",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert_eq!(columns, 0);
        sqlx::query("delete from canonical_schema_migrations where version=710052")
            .execute(database.pool())
            .await
            .unwrap();
        migrate(&database).await.unwrap();
        migrate(&database).await.unwrap();
        let selection = crate::storage::db::queries::conversations::load_chat_runtime(&database, 1)
            .await
            .unwrap()
            .unwrap();
        let retained: i64 = sqlx::query_scalar("select count(*) from canonical_schema_migrations where version between 20 and 23 and name like 'retained_%'").fetch_one(database.pool()).await.unwrap();
        assert_eq!(retained, 4);
        assert_eq!(selection.access_scope, None);
        assert_eq!(selection.model_id, "m");
        assert_eq!(
            selection.thinking_variant,
            kanto_contracts::providers::ThinkingVariant::High
        );
        assert_eq!(
            crate::storage::db::queries::runs::agent_run_execution(&database, "legacy")
                .await
                .unwrap()
                .unwrap()
                .1,
            snapshot
        );
        assert!(sqlx::query(
            "update chat_runtime_selections set access_scope='sandboxed' where chat_id=1"
        )
        .execute(database.pool())
        .await
        .is_err());
    }
}
