//! Conversation storage: chats, messages, goals, runtime selections and the
//! schema steps that create them. Domain owners keep authorization decisions,
//! goal normalization policy and the atomic fork orchestration that spans
//! several query modules.
//!
//! Cross-domain fork steps (`context_usage`, `todos`) stay in their own
//! query modules and are called with the same transaction by
//! `crate::conversations::forks`.

pub(crate) mod bot_events;
pub mod chat_tools;
pub mod chats;
pub(crate) mod drafts;
pub mod edit;
pub mod goals;
pub mod inspection;
pub mod messages;
pub mod runtime_selections;
pub mod sidebar;
#[cfg(test)]
pub(crate) mod tool_receipt_fault;
pub mod transcript;
pub(crate) mod unsent;

pub use chats::*;
pub use edit::*;
pub use goals::*;
pub use messages::*;
pub use runtime_selections::*;
pub use sidebar::*;

use crate::storage::db::Database;

/// Project bound to a chat, if the chat exists and has one.
pub async fn chat_project_id(database: &Database, chat_id: i64) -> anyhow::Result<Option<i64>> {
    let query = "select project_id from chats where id=$1";
    Ok({
        let pool = database.pool();
        sqlx::query_scalar(query)
            .bind(chat_id)
            .fetch_optional(pool)
            .await?
            .flatten()
    })
}

/// Version-1 `chat_core` tables plus the message index. The caller owns the
/// migration version gate and the projects table this schema references.
pub async fn create_chat_core_tables(database: &Database) -> anyhow::Result<()> {
    let statements: &[&'static str] = {
        let _ = database.pool();
        &[
            "create table if not exists chats (id integer primary key autoincrement, title text not null, project_id integer references projects(id) on delete set null, created_at text not null default current_timestamp, updated_at text not null default current_timestamp)",
            "create table if not exists messages (id integer primary key autoincrement, chat_id integer not null references chats(id) on delete cascade, role text not null, content text not null, tool_name text, tool_title text, tool_target text, tool_success integer, created_at text not null default current_timestamp, run_id text)",
            "create table if not exists chat_runtime_selections (chat_id integer primary key references chats(id) on delete cascade, agent_id text not null, provider_id text not null, model_id text not null, thinking_variant text not null, updated_at text not null default current_timestamp)",
            "create table if not exists default_runtime_selection (id integer primary key check(id = 1), agent_id text not null, provider_id text not null, model_id text not null, thinking_variant text not null, updated_at text not null default current_timestamp)",
        ]
    };
    for &statement in statements {
        {
            let pool = database.pool();
            sqlx::query(statement).execute(pool).await?;
        }
    }
    {
        let pool = database.pool();
        sqlx::query("create index if not exists messages_chat_id_idx on messages(chat_id, id)")
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// Per-chat goal, loaded-tool and scratch-folder tables.
pub async fn migrate_chat_goals(database: &Database) -> anyhow::Result<()> {
    let statements = [
        "create table if not exists chat_goals (chat_id bigint primary key references chats(id) on delete cascade, revision bigint not null check(revision > 0), value text)",
        "create table if not exists chat_loaded_tools (chat_id bigint not null references chats(id) on delete cascade, tool_name text not null, primary key(chat_id, tool_name))",
    ];
    for statement in statements {
        sqlx::query(statement).execute(database.pool()).await?;
    }
    Ok(())
}

pub async fn migrate_chat_core(database: &Database) -> anyhow::Result<()> {
    use crate::storage::unix_timestamp;
    let migration_table = "create table if not exists canonical_schema_migrations (version bigint primary key, name text not null, applied_at bigint not null)";
    let applied = {
        let pool = database.pool();
        sqlx::query(migration_table).execute(pool).await?;
        sqlx::query_scalar::<_, bool>(
            "select exists(select 1 from canonical_schema_migrations where version=1)",
        )
        .fetch_one(pool)
        .await?
    };
    if !applied {
        let statements: &[&str] = {
            let _ = database.pool();
            &[
                "create table if not exists projects (id integer primary key autoincrement, title text not null, location text, created_at text not null default current_timestamp, updated_at text not null default current_timestamp)",
            ]
        };
        for &statement in statements {
            {
                let pool = database.pool();
                sqlx::query(statement).execute(pool).await?;
            };
        }
        // SQLite resolves referenced tables when creating the foreign key.
        // Projects must exist before the conversation schema on a fresh database.
        create_chat_core_tables(database).await?;
        let applied_at = unix_timestamp()? as i64;
        {
            let pool = database.pool();
            sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values (1,'chat_core',$1)")
                    .bind(applied_at)
                    .execute(pool)
                    .await?;
        }
    }
    let mut tx = database.write_transaction().await?;
    crate::storage::db::migrations::bookkeeping::add_column(
        &mut tx,
        "chats",
        "project_id",
        "alter table chats add column project_id integer references projects(id) on delete set null",
    )
    .await?;
    tx.commit().await
}

pub async fn migrate_reminder_prompt_names(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    crate::storage::db::migrations::bookkeeping::add_column(
        &mut tx,
        "messages",
        "reminder_prompt_names",
        "alter table messages add column reminder_prompt_names text",
    )
    .await?;
    tx.commit().await
}

pub async fn migrate_provider_message_payloads(database: &Database) -> anyhow::Result<()> {
    use crate::storage::unix_timestamp;
    let applied = {
        let pool = database.pool();
        sqlx::query_scalar::<_, bool>(
            "select exists(select 1 from canonical_schema_migrations where version=11)",
        )
        .fetch_one(pool)
        .await?
    };
    if applied {
        return Ok(());
    }
    let applied_at = unix_timestamp()? as i64;
    {
        let pool = database.pool();
        let mut transaction = pool.begin().await?;
        sqlx::query("alter table messages add column provider_payload_json text")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values (11,'provider_message_payloads',$1)")
                .bind(applied_at)
                .execute(&mut *transaction)
                .await?;
        transaction.commit().await?;
    }
    Ok(())
}

pub async fn migrate_tool_presentations(database: &Database) -> anyhow::Result<()> {
    use crate::storage::unix_timestamp;
    let applied = {
        let pool = database.pool();
        sqlx::query_scalar::<_, bool>(
            "select exists(select 1 from canonical_schema_migrations where version=13)",
        )
        .fetch_one(pool)
        .await?
    };
    if applied {
        return Ok(());
    }
    let applied_at = unix_timestamp()? as i64;
    {
        let pool = database.pool();
        let mut transaction = pool.begin().await?;
        sqlx::query("alter table messages add column tool_presentation_json text")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values (13,'tool_presentations',$1)")
                .bind(applied_at)
                .execute(&mut *transaction)
                .await?;
        transaction.commit().await?;
    }
    Ok(())
}

/// Add nullable metadata without rewriting any existing message or attachment.
pub async fn migrate_message_attachments(database: &Database) -> anyhow::Result<()> {
    use crate::storage::unix_timestamp;
    let mut tx = database.write_transaction().await?;
    let applied: bool = sqlx::query_scalar(
        "select exists(select 1 from canonical_schema_migrations where version=16)",
    )
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if !applied {
        sqlx::query("alter table messages add column attachments_json text")
            .execute(&mut **tx.transaction_mut())
            .await?;
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values(16,'message_attachments',$1)")
            .bind(unix_timestamp()? as i64).execute(&mut **tx.transaction_mut()).await?;
    }
    // The bot that wrote a reply, so a chat with several bots can name each speaker.
    crate::storage::db::migrations::bookkeeping::add_column(
        &mut tx,
        "messages",
        "bot_id",
        "alter table messages add column bot_id text",
    )
    .await?;
    // The canonical backfill runs after the task and submission tables exist.
    crate::storage::db::migrations::bookkeeping::add_column(
        &mut tx,
        "messages",
        "run_id",
        "alter table messages add column run_id text",
    )
    .await?;
    sqlx::query("create index if not exists messages_run_id_idx on messages(run_id,id) where run_id is not null")
        .execute(&mut **tx.transaction_mut())
        .await?;
    tx.commit().await?;
    Ok(())
}

pub mod calls;
