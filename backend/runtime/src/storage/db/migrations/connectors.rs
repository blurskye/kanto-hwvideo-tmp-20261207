//! Current connectors schema and upgrades for existing databases.
use super::bookkeeping::{applied_in, has_table, record_in};
use crate::storage::db::{Database, Transaction};

/// Install the current bot authority trigger before removing any columns it used to read.
pub(super) async fn replace_bot_update_trigger(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    if !has_table(tx, "connector_authority_epochs").await? {
        // Fresh databases install the trigger when the connector schema is created.
        return Ok(());
    }
    for statement in [
        "drop trigger if exists connector_epoch_bot_update",
        "create trigger connector_epoch_bot_update after update of id,principal_id,agent_id,instructions,provider,model,thinking_variant,engine,ask_first,project_grants,model_selection,browser,secrets on bots when old.id is not new.id or old.principal_id is not new.principal_id or old.agent_id is not new.agent_id or old.instructions is not new.instructions or old.provider is not new.provider or old.model is not new.model or old.thinking_variant is not new.thinking_variant or old.engine is not new.engine or old.ask_first is not new.ask_first or old.project_grants is not new.project_grants or old.browser is not new.browser or old.secrets is not new.secrets or old.model_selection is not new.model_selection begin\n  insert into connector_authority_epochs(kind,id,epoch) values('bot',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;\n  insert into connector_authority_epochs(kind,id,epoch) select 'bot',new.id,1 where old.id is not new.id on conflict(kind,id) do update set epoch=epoch+1;\nend",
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
        (710046_i64, "sender_scoped_connector_admission_v1"),
        (71009701_i64, "connector_device_grant_origins_v1"),
        (71009702_i64, "connector_terminal_reply_capture_v1"),
    ];
    let mut applied = [false; 3];
    for ((version, name), applied) in versions.into_iter().zip(&mut applied) {
        *applied = applied_in(&mut tx, version, name).await?;
    }
    for statement in [
        "drop table if exists connector_schema_versions",
        "create table if not exists connector_connections(id text primary key, principal_id text not null references users(id), revision integer not null check(revision>0), bot_id text not null, service text not null, definition text not null, credential_refs text not null, identity text, check_revision integer, scopes text not null default '[]', active integer not null default 0 check(active in (0,1)), status text not null default 'saved', explanation text not null default 'Credentials have not been checked.', last_activity_at integer, cursor text not null default '{}')",
        "create table if not exists connector_bot_bindings(bot_id text primary key, principal_id text not null, revision integer not null default 0 check(revision>=0), connection_id text unique references connector_connections(id))",
        "create table if not exists connector_mutations(principal_id text not null, operation_id text not null, intent_hash text not null, result text not null, primary key(principal_id,operation_id))",
        "create table if not exists connector_inbound(id text primary key, connection_id text not null references connector_connections(id), connection_revision integer not null, binding_revision integer not null, event_id text not null, conversation_key text not null, sender_id text not null, payload text not null, state text not null, work_id text, explanation text not null, created_at integer not null, unique(connection_id,event_id))",
        "create table if not exists connector_conversations(conversation_key text primary key, connection_id text not null, binding_revision integer not null, chat_id integer not null references chats(id) on delete cascade)",
        "create table if not exists connector_deliveries(id text primary key, principal_id text not null, connection_id text not null references connector_connections(id), connection_revision integer not null, binding_revision integer not null, bot_id text not null, payload text not null, intent_hash text not null, state text not null, external_id text, explanation text not null, created_at integer not null, updated_at integer not null)",
        "create table if not exists connector_activity(sequence integer primary key autoincrement, connection_id text not null references connector_connections(id), kind text not null, at integer not null, explanation text not null, work_id text)",
        "create table if not exists connector_authority_epochs(kind text not null,id text not null,epoch integer not null check(epoch>0 and typeof(epoch)='integer'),primary key(kind,id))",
        "create table if not exists connector_sender_grants(id text primary key,principal_id text not null,connection_id text not null references connector_connections(id),connection_revision integer not null,bot_id text not null,revision integer not null check(revision>0),enabled integer not null check(enabled in (0,1)),restrictions text not null,granting_session text not null,owner_epoch integer not null,bot_epoch integer not null,project_epoch integer,account_epoch integer not null,account_scope_epoch integer not null,session_epoch integer not null)",
        "create table if not exists connector_work_admissions(event_id text primary key references connector_inbound(id),intent_hash text not null,run_id text not null unique references agent_runs(id) on delete cascade,chat_id integer not null references chats(id) on delete cascade,authority text not null,model_limit integer not null check(model_limit>0),tool_limit integer not null check(tool_limit>=0),model_used integer not null default 0,tool_used integer not null default 0,deadline integer not null)",
        "create table if not exists connector_grant_devices(origin_key text primary key,device_id text not null,endpoint_id text not null,secret_hash text not null)",
        "create table if not exists connector_reply_captures(run_id text primary key references agent_runs(id) on delete cascade,after_message_id integer not null,message_id integer,text text,delivery_id text,blocked_reason text,check(message_id is null or message_id>after_message_id))",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    for statement in [
        "update connector_reply_captures set text=null where text is not null and (delivery_id is not null or blocked_reason is not null)",
        "create unique index if not exists connector_active_identity on connector_connections(service,identity) where active=1",
        "create index if not exists connector_inbound_pending on connector_inbound(state,created_at)",
        "create index if not exists connector_inbound_live_connection on connector_inbound(connection_id) where state in ('received','admitting','reconciling')",
        "create index if not exists connector_inbound_denied_connection on connector_inbound(connection_id) where state='denied'",
        "create index if not exists connector_delivery_pending on connector_deliveries(state,created_at)",
        "create index if not exists connector_delivery_queue on connector_deliveries(connection_id,created_at,id) where state='pending'",
        "create index if not exists connector_delivery_echo on connector_deliveries(connection_id,connection_revision,binding_revision,state,updated_at desc,id) where payload!='{}'",
        "create index if not exists connector_delivery_unknown_payload on connector_deliveries(updated_at,id) where state='unknown' and payload!='{}'",
        "create index if not exists connector_activity_connection on connector_activity(connection_id,sequence)",
        "create index if not exists connector_grant_connection on connector_sender_grants(connection_id,enabled)",
        "create index if not exists connector_work_chat on connector_work_admissions(chat_id)",
        "create unique index if not exists connector_isolated_chat on connector_conversations(chat_id)",
        "insert into connector_authority_epochs(kind,id,epoch) select 'owner',id,1 from users where true on conflict(kind,id) do nothing",
        "create trigger if not exists connector_epoch_owner_insert after insert on users begin\n  insert into connector_authority_epochs(kind,id,epoch) values('owner',new.id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_owner_delete after delete on users begin\n  insert into connector_authority_epochs(kind,id,epoch) values('owner',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_owner_update after update of id,role,enabled on users when old.id is not new.id or old.role is not new.role or old.enabled is not new.enabled begin\n  insert into connector_authority_epochs(kind,id,epoch) values('owner',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;\n  insert into connector_authority_epochs(kind,id,epoch) select 'owner',new.id,1 where old.id is not new.id on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "drop trigger if exists connector_bot_delete_cleanup",
        "create trigger if not exists connector_bot_delete_cleanup after delete on bots begin update connector_connections set active=0,status='disconnected',explanation='Bot was deleted; saved credentials and history retained.' where bot_id=old.id and principal_id=old.principal_id and status!='retired'; update connector_bot_bindings set connection_id=null,revision=revision+1 where bot_id=old.id and principal_id=old.principal_id and connection_id is not null; end",
        "insert into connector_authority_epochs(kind,id,epoch) select 'bot',id,1 from bots where true on conflict(kind,id) do nothing",
        "create trigger if not exists connector_epoch_bot_insert after insert on bots begin\n  insert into connector_authority_epochs(kind,id,epoch) values('bot',new.id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_bot_delete after delete on bots begin\n  insert into connector_authority_epochs(kind,id,epoch) values('bot',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "insert into connector_authority_epochs(kind,id,epoch) select 'project',id,1 from workspaces where true on conflict(kind,id) do nothing",
        "create trigger if not exists connector_epoch_project_insert after insert on workspaces begin\n  insert into connector_authority_epochs(kind,id,epoch) values('project',new.id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_project_delete after delete on workspaces begin\n  insert into connector_authority_epochs(kind,id,epoch) values('project',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_project_update after update of id,principal_id,path,device,inode on workspaces when old.id is not new.id or old.principal_id is not new.principal_id or old.path is not new.path or old.device is not new.device or old.inode is not new.inode begin\n  insert into connector_authority_epochs(kind,id,epoch) values('project',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;\n  insert into connector_authority_epochs(kind,id,epoch) select 'project',new.id,1 where old.id is not new.id on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "insert into connector_authority_epochs(kind,id,epoch) select 'account',id,1 from provider_accounts where true on conflict(kind,id) do nothing",
        "create trigger if not exists connector_epoch_account_insert after insert on provider_accounts begin\n  insert into connector_authority_epochs(kind,id,epoch) values('account',new.id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_account_delete after delete on provider_accounts begin\n  insert into connector_authority_epochs(kind,id,epoch) values('account',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_account_update after update of id,provider_id,enabled on provider_accounts when old.id is not new.id or old.provider_id is not new.provider_id or old.enabled is not new.enabled begin\n  insert into connector_authority_epochs(kind,id,epoch) values('account',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;\n  insert into connector_authority_epochs(kind,id,epoch) select 'account',new.id,1 where old.id is not new.id on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "insert into connector_authority_epochs(kind,id,epoch) select 'account_scope',account_id,1 from provider_account_scopes where true on conflict(kind,id) do nothing",
        "create trigger if not exists connector_epoch_account_scope_insert after insert on provider_account_scopes begin\n  insert into connector_authority_epochs(kind,id,epoch) values('account_scope',new.account_id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_account_scope_delete after delete on provider_account_scopes begin\n  insert into connector_authority_epochs(kind,id,epoch) values('account_scope',old.account_id,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_account_scope_update after update of account_id,principal_id,valid on provider_account_scopes when old.account_id is not new.account_id or old.principal_id is not new.principal_id or old.valid is not new.valid begin\n  insert into connector_authority_epochs(kind,id,epoch) values('account_scope',old.account_id,1) on conflict(kind,id) do update set epoch=epoch+1;\n  insert into connector_authority_epochs(kind,id,epoch) select 'account_scope',new.account_id,1 where old.account_id is not new.account_id on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "insert into connector_authority_epochs(kind,id,epoch) select 'session',token_hash,1 from auth_sessions where true on conflict(kind,id) do nothing",
        "create trigger if not exists connector_epoch_session_insert after insert on auth_sessions begin\n  insert into connector_authority_epochs(kind,id,epoch) values('session',new.token_hash,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_session_delete after delete on auth_sessions begin\n  insert into connector_authority_epochs(kind,id,epoch) values('session',old.token_hash,1) on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_session_update after update of token_hash,user_id,expires_at,created_at on auth_sessions when old.token_hash is not new.token_hash or old.user_id is not new.user_id or old.expires_at is not new.expires_at or old.created_at is not new.created_at begin\n  insert into connector_authority_epochs(kind,id,epoch) values('session',old.token_hash,1) on conflict(kind,id) do update set epoch=epoch+1;\n  insert into connector_authority_epochs(kind,id,epoch) select 'session',new.token_hash,1 where old.token_hash is not new.token_hash on conflict(kind,id) do update set epoch=epoch+1;\nend",
        "create trigger if not exists connector_epoch_device_insert after insert on iroh_devices begin insert into connector_authority_epochs(kind,id,epoch) values('device',new.id,1) on conflict(kind,id) do update set epoch=epoch+1; end",
        "create trigger if not exists connector_epoch_device_delete after delete on iroh_devices begin insert into connector_authority_epochs(kind,id,epoch) values('device',old.id,1) on conflict(kind,id) do update set epoch=epoch+1; end",
        "create trigger if not exists connector_epoch_device_update after update of id,endpoint_id,user_id,auth_secret_hash,enabled,revoked_at on iroh_devices when old.id is not new.id or old.endpoint_id is not new.endpoint_id or old.user_id is not new.user_id or old.auth_secret_hash is not new.auth_secret_hash or old.enabled is not new.enabled or old.revoked_at is not new.revoked_at begin insert into connector_authority_epochs(kind,id,epoch) values('device',old.id,1) on conflict(kind,id) do update set epoch=epoch+1; insert into connector_authority_epochs(kind,id,epoch) select 'device',new.id,1 where old.id is not new.id on conflict(kind,id) do update set epoch=epoch+1; end",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    replace_bot_update_trigger(&mut tx).await?;
    for ((version, name), applied) in versions.into_iter().zip(applied) {
        if !applied {
            record_in(&mut tx, version, name).await?;
        }
    }
    tx.commit().await
}
