//! Current memory schema and upgrades for existing databases.
use crate::storage::db::{Database, Transaction};

/// Track project moves and changes in the current chat-bot bindings.
pub(super) async fn create_chat_bot_scope_triggers(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    for statement in [
        "create TRIGGER if not exists memory_original_chat_update AFTER UPDATE OF project_id ON chats\nWHEN NEW.project_id IS NOT OLD.project_id BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=OLD.id;\nEND",
        "create TRIGGER if not exists memory_original_bot_update AFTER UPDATE OF principal_id ON bots\nWHEN NEW.principal_id IS NOT OLD.principal_id BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT chat_id FROM chat_bots WHERE bot_id=OLD.id);\nEND",
        // Any change to who is in a chat, including a bot's deletion cascading, ends the old scope.
        "create TRIGGER if not exists memory_original_chat_bots_insert AFTER INSERT ON chat_bots BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=NEW.chat_id;\nEND",
        "create TRIGGER if not exists memory_original_chat_bots_delete AFTER DELETE ON chat_bots BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=OLD.chat_id;\nEND",
    ] {
        sqlx::query(statement)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)").execute(&mut **tx.transaction_mut()).await?;
    // Retain the existing version records, including partially upgraded databases.
    let versions = [
        (6_i64, "memory"),
        (71012201_i64, "memory_original_intent_receipts_v1"),
        (71012202_i64, "memory_original_scope_epochs_v1"),
        (71013201_i64, "memory_original_exact_local_intent_v1"),
        (71013401_i64, "memory_provider_embedding_spaces_v1"),
        (71013501_i64, "memory_layers_and_bot_scope"),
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
    let upgrade_layers: bool = sqlx::query_scalar(
        "select not exists(select 1 from canonical_schema_migrations where version=71013501)",
    )
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if upgrade_layers {
        // Old admitted policies must not start a new kind of memory effect on
        // resumption. The accepted run and captured provenance remain intact.
        sqlx::query(
            "update agent_runs set request_json=json_remove(request_json,'$.memory_settings')
             where case when json_valid(request_json) then json_type(request_json,'$.memory_settings.settings.mode') end='text'",
        )
        .execute(&mut **tx.transaction_mut()).await?;
    }
    // Replace older run triggers; ordinary turns no longer invalidate embedding work.
    for statement in [
        "drop trigger if exists memory_original_run_insert",
        "drop trigger if exists memory_original_run_update",
        "drop trigger if exists memory_original_run_delete",
    ] {
        sqlx::query(statement)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    for statement in [
        "create table if not exists memory_settings(id integer primary key check(id=1),revision integer not null default 1,file_enabled integer not null default 1 check(file_enabled in (0,1)),agent_enabled integer not null default 0 check(agent_enabled in (0,1)),agent_model text,embedding_descriptor text,updated_at text not null default current_timestamp,provider_embedding TEXT)",
        "create table if not exists memory_versions(id text not null,version integer not null,scope_kind text not null check(scope_kind in ('session','workspace','user')),scope_id integer not null,owner_id text not null default '',title text not null,folder text not null default '',kind text not null,applies_when text,content text not null,pinned integer not null default 0,lifecycle text not null,provenance_json text not null,sources_json text not null,desired_embedding_space text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp,primary key(id,version))",
        "create table if not exists memory_mutations(mutation_id text primary key,request_hash text not null,memory_id text not null,version integer not null,created_at text not null default current_timestamp,foreign key(memory_id,version) references memory_versions(id,version))",
        "create table if not exists embedding_jobs(id text primary key,memory_id text not null,memory_version integer not null,embedding_space text not null,action text not null,state text not null default 'pending',attempts integer not null default 0,error text,vector_generation text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp,settings_revision INTEGER,foreign key(memory_id,memory_version) references memory_versions(id,version))",
        "create table if not exists memory_embedding_initializations(operation_id text primary key,principal_id text not null,descriptor_id text not null,settings_revision integer not null,state text not null check(state in ('accepted','running','completed','failed','unknown')))",
        "create TABLE if not exists memory_original_operations(\n operation_id TEXT PRIMARY KEY, principal_id TEXT NOT NULL,\n fingerprint TEXT NOT NULL CHECK(length(fingerprint)=64),\n kind TEXT NOT NULL CHECK(kind IN ('settings','correct','delete','remember','lifecycle')),\n chat_id INTEGER, scope_epoch INTEGER, intent_key TEXT NOT NULL UNIQUE,\n owner_epoch INTEGER NOT NULL, origin TEXT NOT NULL CHECK(origin IN ('session','device')),\n origin_hash TEXT NOT NULL, origin_epoch INTEGER NOT NULL, device_id TEXT, endpoint_id TEXT,\n accepted_at INTEGER NOT NULL,\n state TEXT NOT NULL CHECK(state IN ('unknown','refused','confirmed_settings','confirmed_memory')),\n refusal TEXT, settings_result TEXT, memory_id TEXT, memory_version INTEGER,runtime_id TEXT CHECK(runtime_id IS NULL OR length(runtime_id)=32),original_intent TEXT CHECK(original_intent IS NULL OR length(CAST(original_intent AS BLOB))<=65536),expected_revision INTEGER,\n CHECK((chat_id IS NULL)=(scope_epoch IS NULL)),\n CHECK((origin='session' AND device_id IS NULL AND endpoint_id IS NULL) OR (origin='device' AND device_id IS NOT NULL AND endpoint_id IS NOT NULL)),\n CHECK((state='unknown' AND refusal IS NULL AND settings_result IS NULL AND memory_id IS NULL AND memory_version IS NULL)\n OR (state='refused' AND refusal IS NOT NULL AND settings_result IS NULL AND memory_id IS NULL AND memory_version IS NULL)\n OR (state='confirmed_settings' AND settings_result IS NOT NULL AND refusal IS NULL AND memory_id IS NULL AND memory_version IS NULL)\n OR (state='confirmed_memory' AND memory_id IS NOT NULL AND memory_version IS NOT NULL AND refusal IS NULL AND settings_result IS NULL)),\n FOREIGN KEY(memory_id,memory_version) REFERENCES memory_versions(id,version) ON DELETE RESTRICT\n)",
        "create TABLE if not exists memory_original_scope_epochs(chat_id INTEGER PRIMARY KEY,epoch INTEGER NOT NULL CHECK(epoch>0 AND typeof(epoch)='integer'))",
        "create TABLE if not exists memory_embedding_spaces(\n id TEXT PRIMARY KEY, principal_id TEXT NOT NULL,\n settings_operation_id TEXT NOT NULL REFERENCES memory_original_operations(operation_id),\n binding_json TEXT NOT NULL\n)",
        "create TABLE if not exists memory_embedding_requests(\n id TEXT PRIMARY KEY, principal_id TEXT NOT NULL, space_id TEXT NOT NULL REFERENCES memory_embedding_spaces(id),\n settings_revision INTEGER NOT NULL, job_id TEXT REFERENCES embedding_jobs(id),\n memory_id TEXT, memory_version INTEGER, run_id TEXT, chat_id INTEGER, source_epochs TEXT,\n state TEXT NOT NULL CHECK(state IN ('accepted','dispatching','completed','failed','unknown')),\n created_at INTEGER NOT NULL, CHECK((job_id IS NOT NULL AND memory_id IS NOT NULL AND memory_version IS NOT NULL AND run_id IS NULL)\n OR (job_id IS NULL AND memory_id IS NULL AND memory_version IS NULL AND run_id IS NOT NULL AND chat_id IS NOT NULL))\n)",
        "create TABLE if not exists memory_embedding_source_principals(\n memory_id TEXT NOT NULL, memory_version INTEGER NOT NULL, principal_id TEXT NOT NULL,\n PRIMARY KEY(memory_id,memory_version),\n FOREIGN KEY(memory_id,memory_version) REFERENCES memory_versions(id,version)\n)",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    super::bookkeeping::add_column(
        &mut tx,
        "memory_embedding_initializations",
        "download_progress",
        "alter table memory_embedding_initializations add column download_progress text",
    )
    .await?;
    // A rebuild without a chat covers every memory its principal owns.
    macro_rules! local_rebuilds {
        ($create:literal) => {
            concat!(
                $create,
                "(operation_id text primary key, principal_id text not null, settings_revision integer not null,
                  chat_id integer check(chat_id is null or chat_id>=0), queued integer not null check(queued>=0))"
            )
        };
    }
    sqlx::query(local_rebuilds!(
        "create table if not exists memory_local_rebuilds"
    ))
    .execute(&mut **tx.transaction_mut())
    .await?;
    let chat_required: bool = sqlx::query_scalar(
        "select exists(select 1 from pragma_table_info('memory_local_rebuilds') where name='chat_id' and \"notnull\"=1)",
    )
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if chat_required {
        for statement in [
            local_rebuilds!("create table memory_local_rebuilds_any_chat"),
            "insert into memory_local_rebuilds_any_chat(operation_id,principal_id,settings_revision,chat_id,queued) select operation_id,principal_id,settings_revision,chat_id,queued from memory_local_rebuilds",
            "drop table memory_local_rebuilds",
            "alter table memory_local_rebuilds_any_chat rename to memory_local_rebuilds",
        ] {
            sqlx::query(statement)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }
    super::bookkeeping::add_column(&mut tx, "memory_original_operations", "runtime_id", "ALTER TABLE memory_original_operations ADD COLUMN runtime_id TEXT CHECK(runtime_id IS NULL OR length(runtime_id)=32)").await?;
    super::bookkeeping::add_column(&mut tx, "memory_original_operations", "original_intent", "ALTER TABLE memory_original_operations ADD COLUMN original_intent TEXT CHECK(original_intent IS NULL OR length(CAST(original_intent AS BLOB))<=65536)").await?;
    super::bookkeeping::add_column(
        &mut tx,
        "memory_original_operations",
        "expected_revision",
        "ALTER TABLE memory_original_operations ADD COLUMN expected_revision INTEGER",
    )
    .await?;
    super::bookkeeping::add_column(
        &mut tx,
        "memory_settings",
        "provider_embedding",
        "ALTER TABLE memory_settings ADD COLUMN provider_embedding TEXT",
    )
    .await?;
    let old_layers: bool = sqlx::query_scalar(
        "select exists(select 1 from pragma_table_info('memory_settings') where name='mode')",
    )
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    for (column, statement) in [
        ("file_enabled", "ALTER TABLE memory_settings ADD COLUMN file_enabled INTEGER NOT NULL DEFAULT 1 CHECK(file_enabled IN (0,1))"),
        ("agent_enabled", "ALTER TABLE memory_settings ADD COLUMN agent_enabled INTEGER NOT NULL DEFAULT 0 CHECK(agent_enabled IN (0,1))"),
    ] {
        super::bookkeeping::add_column(&mut tx, "memory_settings", column, statement).await?;
    }
    if old_layers {
        sqlx::query("UPDATE memory_settings SET file_enabled=(mode='file'),agent_enabled=(mode IN ('direct','agent'))")
            .execute(&mut **tx.transaction_mut()).await?;
    }
    for (column, statement) in [
        ("mode", "ALTER TABLE memory_settings DROP COLUMN mode"),
        (
            "context_budget_tokens",
            "ALTER TABLE memory_settings DROP COLUMN context_budget_tokens",
        ),
    ] {
        super::bookkeeping::drop_column(&mut tx, "memory_settings", column, statement).await?;
    }
    super::bookkeeping::add_column(
        &mut tx,
        "memory_versions",
        "bot_scope",
        "ALTER TABLE memory_versions ADD COLUMN bot_scope INTEGER NOT NULL DEFAULT 0 CHECK(bot_scope=0 OR (bot_scope=1 AND scope_kind='user' AND scope_id=0 AND owner_id<>''))",
    ).await?;
    super::bookkeeping::add_column(
        &mut tx,
        "embedding_jobs",
        "settings_revision",
        "ALTER TABLE embedding_jobs ADD COLUMN settings_revision INTEGER",
    )
    .await?;
    // Older databases froze embedding spaces with triggers and required the
    // provider columns that binding_json now holds.
    for trigger in [
        "drop trigger if exists memory_embedding_request_identity",
        "drop trigger if exists memory_embedding_source_principals_immutable",
        "drop trigger if exists memory_embedding_spaces_immutable",
        "drop trigger if exists memory_embedding_spaces_retained",
    ] {
        sqlx::query(trigger)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    for (column, statement) in [
        (
            "provider_id",
            "ALTER TABLE memory_embedding_spaces DROP COLUMN provider_id",
        ),
        (
            "account_id",
            "ALTER TABLE memory_embedding_spaces DROP COLUMN account_id",
        ),
        (
            "model_id",
            "ALTER TABLE memory_embedding_spaces DROP COLUMN model_id",
        ),
        (
            "protocol",
            "ALTER TABLE memory_embedding_spaces DROP COLUMN protocol",
        ),
        (
            "dimensions",
            "ALTER TABLE memory_embedding_spaces DROP COLUMN dimensions",
        ),
        (
            "consented_revision",
            "ALTER TABLE memory_embedding_spaces DROP COLUMN consented_revision",
        ),
    ] {
        super::bookkeeping::drop_column(&mut tx, "memory_embedding_spaces", column, statement)
            .await?;
    }
    for statement in [
        "create unique index if not exists memory_embedding_initializations_single_flight on memory_embedding_initializations(descriptor_id) where state in ('accepted','running','unknown')",
        "create INDEX if not exists memory_original_operations_owner ON memory_original_operations(principal_id,operation_id)",
        "create TRIGGER if not exists memory_original_operations_immutable BEFORE UPDATE ON memory_original_operations\nWHEN NEW.operation_id<>OLD.operation_id OR NEW.principal_id<>OLD.principal_id OR NEW.fingerprint<>OLD.fingerprint\n OR NEW.kind<>OLD.kind OR NEW.chat_id IS NOT OLD.chat_id OR NEW.scope_epoch IS NOT OLD.scope_epoch\n OR NEW.intent_key<>OLD.intent_key OR NEW.owner_epoch<>OLD.owner_epoch OR NEW.origin<>OLD.origin\n OR NEW.origin_hash<>OLD.origin_hash OR NEW.origin_epoch<>OLD.origin_epoch\n OR NEW.device_id IS NOT OLD.device_id OR NEW.endpoint_id IS NOT OLD.endpoint_id\n OR NEW.accepted_at<>OLD.accepted_at OR OLD.state<>'unknown'\nBEGIN SELECT raise(abort,'Original Memory identity or settled result is immutable'); END",
        "create TRIGGER if not exists memory_original_operations_retained BEFORE DELETE ON memory_original_operations\nBEGIN SELECT raise(abort,'Original Memory receipt must be retained'); END",
        "INSERT OR IGNORE INTO memory_original_scope_epochs(chat_id,epoch) SELECT id,1 FROM chats",
        "create TRIGGER if not exists memory_original_chat_insert AFTER INSERT ON chats BEGIN\n INSERT INTO memory_original_scope_epochs(chat_id,epoch) VALUES(NEW.id,1) ON CONFLICT(chat_id) DO UPDATE SET epoch=epoch+1;\nEND",
        "create TRIGGER if not exists memory_original_chat_delete AFTER DELETE ON chats BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=OLD.id;\nEND",
        "create TRIGGER if not exists memory_original_project_grant_insert AFTER INSERT ON project_owners BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id=NEW.project_id);\nEND",
        "create TRIGGER if not exists memory_original_project_grant_update AFTER UPDATE ON project_owners BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id IN(OLD.project_id,NEW.project_id));\nEND",
        "create TRIGGER if not exists memory_original_project_grant_delete AFTER DELETE ON project_owners BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id=OLD.project_id);\nEND",
        "create TRIGGER if not exists memory_original_project_delete AFTER DELETE ON projects BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id=OLD.id);\nEND",
        "create TRIGGER if not exists memory_original_task_insert AFTER INSERT ON task_executions BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT chat_id FROM agent_runs WHERE coalesce(root_run_id,id)=NEW.run_id);\nEND",
        "create TRIGGER if not exists memory_original_task_update AFTER UPDATE OF principal_id,run_id ON task_executions\nWHEN NEW.principal_id IS NOT OLD.principal_id OR NEW.run_id IS NOT OLD.run_id BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT chat_id FROM agent_runs WHERE coalesce(root_run_id,id) IN(OLD.run_id,NEW.run_id));\nEND",
        "create TRIGGER if not exists memory_original_task_delete AFTER DELETE ON task_executions BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT chat_id FROM agent_runs WHERE coalesce(root_run_id,id)=OLD.run_id);\nEND",
        // Inserting an ordinary turn is not revocation. Current source checks
        // still authorize task ownership; task changes and run removal advance epochs.
        "create TRIGGER if not exists memory_original_run_update AFTER UPDATE OF chat_id,root_run_id ON agent_runs\nWHEN NEW.chat_id IS NOT OLD.chat_id OR NEW.root_run_id IS NOT OLD.root_run_id BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(OLD.chat_id,NEW.chat_id);\nEND",
        "create TRIGGER if not exists memory_original_run_delete AFTER DELETE ON agent_runs BEGIN\n UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=OLD.chat_id;\nEND",
        "create TRIGGER if not exists memory_original_exact_intent_immutable BEFORE UPDATE ON memory_original_operations\nWHEN NEW.runtime_id IS NOT OLD.runtime_id OR NEW.original_intent IS NOT OLD.original_intent OR NEW.expected_revision IS NOT OLD.expected_revision\nBEGIN SELECT raise(abort,'Original memory local intent is immutable'); END",
        "create TRIGGER if not exists memory_embedding_job_revision AFTER INSERT ON embedding_jobs BEGIN\n UPDATE embedding_jobs SET settings_revision=(SELECT revision FROM memory_settings WHERE id=1) WHERE id=NEW.id;\nEND",
        "create UNIQUE INDEX if not exists memory_embedding_one_job_request ON memory_embedding_requests(job_id) WHERE job_id IS NOT NULL",
        "insert or ignore into memory_embedding_source_principals SELECT id,version,owner_id FROM memory_versions WHERE scope_kind='user' AND bot_scope=0 AND owner_id<>''",
        "insert or ignore into memory_embedding_source_principals(memory_id,memory_version,principal_id) select o.memory_id,o.memory_version,min(o.principal_id) from memory_original_operations o join memory_versions m on m.id=o.memory_id and m.version=o.memory_version where o.state='confirmed_memory' group by o.memory_id,o.memory_version having count(distinct o.principal_id)=1",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    create_chat_bot_scope_triggers(&mut tx).await?;
    for (version, name) in versions {
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3) on conflict(version) do nothing").bind(version).bind(name).bind(crate::storage::unix_timestamp()? as i64).execute(&mut **tx.transaction_mut()).await?;
    }
    tx.commit().await
}
