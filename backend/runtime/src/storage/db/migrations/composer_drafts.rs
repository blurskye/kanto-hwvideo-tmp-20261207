//! Current composer drafts schema and upgrades for existing databases.
use crate::storage::db::Database;

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)").execute(&mut **tx.transaction_mut()).await?;
    // Retain the existing version records, including partially upgraded databases.
    let versions = [
        (31_i64, "composer_drafts"),
        (71010601_i64, "composer_submission_receipts"),
        (71019402_i64, "chat_workspaces"),
    ];
    for (version, expected) in versions {
        let old: Option<String> =
            sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
                .bind(version)
                .fetch_optional(&mut **tx.transaction_mut())
                .await?;
        anyhow::ensure!(
            old.as_deref().is_none_or(|name| name == expected),
            "Migration version belongs to another owner."
        );
    }
    for statement in [
        "create table if not exists composer_drafts (principal_id text not null references users(id) on delete cascade, chat_id integer not null check(chat_id>=0), saved_chat_id integer references chats(id) on delete cascade, revision integer not null check(revision>0), text text not null check(length(cast(text as blob))<=262144), primary key(principal_id,chat_id), check((chat_id=0 and saved_chat_id is null) or (chat_id>0 and saved_chat_id is not null and saved_chat_id=chat_id)))",
        "create table if not exists composer_draft_conflicts (id integer primary key autoincrement, principal_id text not null references users(id) on delete cascade, chat_id integer not null check(chat_id>=0), saved_chat_id integer references chats(id) on delete cascade, expected_revision integer not null check(expected_revision>=0), observed_revision integer not null check(observed_revision>=0), text text not null check(length(cast(text as blob)) between 1 and 262144), created_at integer not null, check((chat_id=0 and saved_chat_id is null) or (chat_id>0 and saved_chat_id is not null and saved_chat_id=chat_id)))",
        "create TABLE if not exists composer_submission_receipts (\n    runtime_id TEXT NOT NULL CHECK(length(runtime_id) = 32),\n    principal_id TEXT NOT NULL,\n    nonce TEXT NOT NULL CHECK(length(nonce) BETWEEN 16 AND 128),\n    fingerprint_version INTEGER NOT NULL CHECK(fingerprint_version = 1),\n    intent_fingerprint BLOB NOT NULL CHECK(typeof(intent_fingerprint) = 'blob' AND length(intent_fingerprint) = 32),\n    original_chat_id INTEGER NOT NULL CHECK(original_chat_id >= 0),\n    \n    \n    \n    run_id TEXT NOT NULL UNIQUE,\n    chat_id INTEGER NOT NULL CHECK(chat_id > 0),\n    user_message_id INTEGER NOT NULL UNIQUE CHECK(user_message_id > 0),\n    original_title TEXT NOT NULL,\n    accepted_at INTEGER NOT NULL CHECK(accepted_at > 0),\n    \n    project_directory_id TEXT,\n    project_record INTEGER,\n    bot_id TEXT,\n    draft_disposition TEXT NOT NULL CHECK(draft_disposition IN ('not_submitted', 'consumed', 'retained')),\n    draft_chat_id INTEGER,\n    draft_revision INTEGER,\n    resulting_draft_revision INTEGER,\n    PRIMARY KEY(runtime_id, principal_id, nonce),\n    CHECK((draft_disposition = 'not_submitted' AND draft_chat_id IS NULL AND draft_revision IS NULL AND resulting_draft_revision IS NULL)\n        OR (draft_disposition = 'retained' AND draft_chat_id IS NOT NULL AND draft_chat_id = original_chat_id AND draft_revision IS NOT NULL AND draft_revision >= 0 AND resulting_draft_revision IS NULL)\n        OR (draft_disposition = 'consumed' AND draft_chat_id IS NOT NULL AND draft_chat_id = original_chat_id AND draft_revision IS NOT NULL AND draft_revision >= 0 AND resulting_draft_revision IS NOT NULL AND resulting_draft_revision = draft_revision + 1))\n)",
        "create table if not exists chat_workspace_acquisitions(principal_id text not null, operation_id text not null, requested_chat integer not null, chat_id integer not null, primary key(principal_id,operation_id))",
        "create table if not exists unsent_messages(message_id integer primary key references messages(id) on delete cascade, chat_id integer not null references chats(id) on delete cascade, principal_id text not null references users(id) on delete cascade, runtime_id text not null, nonce text not null, provider_id text not null, account_id text not null, provider_label text not null, intent_json text not null, created_at integer not null, unique(principal_id,runtime_id,nonce))",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    super::bookkeeping::drop_column(
        &mut tx,
        "chat_workspace_acquisitions",
        "origin_hash",
        "alter table chat_workspace_acquisitions drop column origin_hash",
    )
    .await?;
    for statement in [
        "create index if not exists composer_draft_conflicts_owner on composer_draft_conflicts(principal_id,chat_id,id)",
        "create index if not exists unsent_messages_chat on unsent_messages(chat_id,message_id)",
        "create TRIGGER if not exists composer_submission_receipts_immutable\nBEFORE UPDATE ON composer_submission_receipts\nBEGIN\n    SELECT RAISE(ABORT, 'Original composer acceptance is immutable');\nEND",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    for (version, name) in versions {
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3) on conflict(version) do nothing").bind(version).bind(name).bind(crate::storage::unix_timestamp()? as i64).execute(&mut **tx.transaction_mut()).await?;
    }
    tx.commit().await
}

#[cfg(test)]
mod composer_drafts_tests {
    use super::*;

    #[tokio::test]
    async fn migration_collision_and_record_failure_leave_no_partial_schema() {
        // A file database: in a shared-cache memory pool, creating the trigger can race
        // another pooled connection and fail with "database schema is locked".
        let fixture = crate::storage::db::test_support::Fixture::canonical().await;
        let db = fixture.database.clone();
        crate::identity::IdentityService::new(db.clone())
            .migrate()
            .await
            .unwrap();
        crate::storage::db::queries::conversations::migrate_chat_core(&db)
            .await
            .unwrap();
        sqlx::query("insert into canonical_schema_migrations values(31,'foreign',0)")
            .execute(db.pool())
            .await
            .unwrap();
        assert!(migrate(&db).await.is_err());
        let count: i64 = sqlx::query_scalar(
            "select count(*) from sqlite_master where name like 'composer_draft%'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(count, 0);
        sqlx::query("delete from canonical_schema_migrations where version=31")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("create trigger refuse_drafts before insert on canonical_schema_migrations when new.version=31 begin select raise(abort,'fixture'); end").execute(db.pool()).await.unwrap();
        assert!(migrate(&db).await.is_err());
        let count: i64 = sqlx::query_scalar(
            "select count(*) from sqlite_master where name like 'composer_draft%'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(count, 0);
        sqlx::query("drop trigger refuse_drafts")
            .execute(db.pool())
            .await
            .unwrap();
        migrate(&db).await.unwrap();
        migrate(&db).await.unwrap();
    }
}
