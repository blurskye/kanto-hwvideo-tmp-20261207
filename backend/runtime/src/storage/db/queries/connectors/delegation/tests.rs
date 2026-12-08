//! Disposable SQLite authority/revocation fixtures.
use super::*;
use crate::{
    identity::connector_delegation::{ConnectorTool, ExactInference},
    integrations::communication::{event_digest, BindingCapture},
    storage::db::{migrations, Database},
};
use kanto_contracts::{connectors::*, tasks::TaskLimits};

pub(crate) async fn inbound_state_and_payload(db: &Database, event: &str) -> (String, String) {
    sqlx::query_as("select state,payload from connector_inbound where id=$1")
        .bind(event)
        .fetch_one(db.pool())
        .await
        .unwrap()
}

pub(crate) async fn fixture() -> Database {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    for sql in [
        "create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)",
        "create table users(id text primary key,role text,enabled integer)",
        "create table auth_sessions(token_hash text primary key,user_id text,expires_at integer,created_at integer)",
        "create table iroh_devices(id text primary key,endpoint_id text,user_id text,auth_secret_hash text,enabled integer,revoked_at integer)",
        "create table bots(id text primary key,principal_id text,agent_id text,instructions text,provider text,model text,thinking_variant text,engine text,ask_first text,model_selection text,project_grants text not null default '{}',browser integer not null default 0,secrets text not null default '[]')",
        "create table workspaces(id text primary key,principal_id text,path text,device text,inode text)",
        "create table projects(id integer primary key)",
        "create table project_owners(project_id integer primary key,principal_id text)",
        "create table project_directories(principal_id text,project_id integer,directory_id text)",
        "create table provider_accounts(id text primary key,provider_id text,enabled integer)",
        "create table provider_account_scopes(account_id text primary key,principal_id text,valid integer)",
        "create table provider_credentials(account_id text primary key,protected_blob text)",
        "create table tool_policy_settings(principal_id text primary key,revision integer,policy text)",
        "create table chats(id integer primary key autoincrement,title text,project_id integer,updated_at text)",
        "create table chat_bots(chat_id integer,bot_id text,position integer)",
        "create table messages(id integer primary key autoincrement,chat_id integer,role text,content text,tool_name text,tool_title text,tool_target text,tool_success integer,provider_payload_json text,tool_presentation_json text,attachments_json text,bot_id text,steered integer not null default 0,run_id text)",
        "create table memory_settings(id integer primary key,revision integer,file_enabled integer,agent_enabled integer,agent_model text,embedding_descriptor text,provider_embedding text)",
        "create table task_executions(task_id integer primary key,principal_id text,run_id text)",
        "create table chat_goals(chat_id integer primary key,value text,revision integer)",
        "create table chat_runtime_selections(chat_id integer primary key,agent_id text,provider_id text,model_id text,thinking_variant text,updated_at text,access_scope text)",
        "create table preservation(id integer primary key,body blob)",
        "insert into users values('owner','admin',1),('other','admin',1)",
        "insert into auth_sessions values('session_hash','owner',9223372036854775800,1)",
        "insert into bots(id,principal_id,agent_id,instructions,provider,model,thinking_variant,engine,ask_first,model_selection) values('bot','owner','agent','frozen instructions','fixture','model','','','[\"commands\"]',null)",
        "insert into workspaces values('project','owner','/disposable/not-opened','1','2')",
        "insert into projects values(1)",
        "insert into project_owners values(1,'owner')",
        "insert into project_directories values('owner',1,'project')",
        "insert into provider_accounts(id,provider_id,enabled) values('account','fixture',1),('other_account','fixture',1)",
        "insert into provider_account_scopes values('account','owner',1),('other_account','other',1)",
    ] { sqlx::query(sql).execute(db.pool()).await.unwrap(); }
    // Admission scrubs across every saved credential, even in this query fixture.
    for (id, value) in [
        ("account", "fixture-protected-not-a-real-credential"),
        ("other_account", "fixture"),
    ] {
        let sealed = db.vault().unwrap().seal("provider", id, value).unwrap();
        sqlx::query("insert into provider_credentials values($1,$2)")
            .bind(id)
            .bind(sealed)
            .execute(db.pool())
            .await
            .unwrap();
    }
    // This is still a query-only connector fixture, NOT authenticated ingress.
    // Its run rows use the actual ordered schema instead of a stale hand-built
    // subset that lacks lineage/error facts required by the original queries.
    migrations::runs::migrate_agent_runs(&db).await.unwrap();
    sqlx::query("insert into preservation values(1,$1)")
        .bind("日本語\r\n👩‍💻\n\n".as_bytes())
        .execute(db.pool())
        .await
        .unwrap();
    migrations::hooks::migrate(&db).await.unwrap();
    migrations::chat_settings::migrate(&db).await.unwrap();
    migrations::installed_tool_settings::migrate(&db)
        .await
        .unwrap();
    migrations::connectors::migrate(&db).await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    let draft = ConnectorDraft {
        service: ConnectorService::Telegram,
        label: "fixture".into(),
        bot_id: "bot".into(),
        access: ConnectorAccess {
            destinations: vec![destination()],
            sender_ids: vec!["42".into()],
            actions: vec![ConnectorAction::ReceiveText, ConnectorAction::SendText],
            response_mode: ResponseMode::MentionOrDirect,
        },
    };
    super::super::save(
        &mut tx,
        "owner",
        "connection",
        None,
        &draft,
        &super::super::CredentialRefs {
            bot: "no-live-credential".into(),
            app: None,
        },
        1,
    )
    .await
    .unwrap();
    super::super::checked(
        &mut tx,
        "owner",
        "connection",
        1,
        &CredentialCheck {
            connection_id: "connection".into(),
            revision: 1,
            identity: "fixture_identity".into(),
            checked_at: 1,
            scopes: vec![],
            explanation: "fixture metadata".into(),
        },
    )
    .await
    .unwrap();
    super::super::switch(
        &mut tx,
        "owner",
        &SwitchConnector {
            bot_id: "bot".into(),
            expected_binding_revision: 0,
            expected_connection_id: None,
            connection_id: Some("connection".into()),
            expected_connection_revision: Some(1),
        },
        1,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    db
}
pub(crate) fn destination() -> ExternalDestination {
    ExternalDestination {
        source_id: "-100".into(),
        conversation_id: "-100".into(),
        thread_id: None,
        direct: false,
    }
}
pub(crate) fn restrictions() -> ConnectorRestrictions {
    ConnectorRestrictions {
        destination: destination(),
        sender_id: "42".into(),
        project_directory_id: Some("project".into()),
        inference: ExactInference {
            provider_id: "fixture".into(),
            account_id: "account".into(),
            model_id: "model".into(),
        },
        tools: [ConnectorTool::FileRead, ConnectorTool::Glob]
            .into_iter()
            .collect(),
        limits: TaskLimits {
            model_attempts: 2,
            tool_calls: 2,
            parallel_workers: 0,
            elapsed_seconds: 60,
        },
    }
}
pub(crate) async fn grant(db: &Database) -> (String, i64) {
    crate::policy::connector_delegation::save(
        db,
        &crate::identity::Principal::verified("owner".into(), "admin".into()),
        &crate::identity::connector_delegation::GrantSession::fixture(db, "owner", "session_hash"),
        ConnectorRevision {
            id: "connection".into(),
            expected_revision: 1,
        },
        None,
        restrictions(),
        true,
    )
    .await
    .unwrap()
}
pub(crate) async fn event(db: &Database, platform_event: &str) -> String {
    event_from(db, platform_event, "42").await
}

async fn event_from(db: &Database, platform_event: &str, sender: &str) -> String {
    let capture = BindingCapture {
        principal_id: "owner".into(),
        bot_id: "bot".into(),
        connection_id: "connection".into(),
        connection_revision: 1,
        binding_revision: 1,
        service: ConnectorService::Telegram,
        destination: destination(),
        work_run_id: None,
    };
    // The thread is keyed by sender too.
    let key = event_digest(
        &serde_json::to_vec(&(
            &capture.connection_id,
            capture.connection_revision,
            capture.binding_revision,
            &capture.bot_id,
            &capture.destination,
            sender,
        ))
        .unwrap(),
    );
    let id = format!(
        "inbound_{}",
        event_digest(&serde_json::to_vec(&(&capture.connection_id, platform_event)).unwrap())
    );
    let payload = serde_json::json!({"message":{"event_id":platform_event,"sender_id":sender,"destination":destination(),"text":"保持\r\n👩‍💻\n","mentioned":true},"capture":capture}).to_string();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(super::super::receive(
        &mut tx,
        &id,
        "connection",
        1,
        1,
        platform_event,
        &key,
        sender,
        &payload,
        true,
        1
    )
    .await
    .unwrap());
    tx.commit().await.unwrap();
    id
}
#[tokio::test]
async fn authenticated_grant_scope_rejects_runtime_and_session_owner_aba_before_write() {
    let db = fixture().await;
    let other_runtime = fixture().await;
    let principal = crate::identity::Principal::verified("owner".into(), "admin".into());
    let session =
        crate::identity::connector_delegation::GrantSession::fixture(&db, "owner", "session_hash");
    assert!(crate::policy::connector_delegation::page(
        &other_runtime,
        &principal,
        &session,
        "connection",
        None,
        1
    )
    .await
    .is_err());
    sqlx::query("delete from auth_sessions where token_hash='session_hash'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("insert into auth_sessions values('session_hash','owner',9223372036854775800,1)")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(crate::policy::connector_delegation::save(
        &db,
        &principal,
        &session,
        ConnectorRevision {
            id: "connection".into(),
            expected_revision: 1
        },
        None,
        restrictions(),
        true
    )
    .await
    .is_err());
    let count: i64 = sqlx::query_scalar("select count(*) from connector_sender_grants")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}
#[tokio::test]
async fn device_origin_grants_reject_disable_enable_and_delete_reinsert_aba() {
    let db = fixture().await;
    sqlx::query("insert into iroh_devices values('phone','endpoint','owner','hashed-fixture-device-secret',1,null)").execute(db.pool()).await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    register_device_origin(
        &mut tx,
        "owner",
        "device_fixture",
        "phone",
        "endpoint",
        "hashed-fixture-device-secret",
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let principal = crate::identity::Principal::verified("owner".into(), "admin".into());
    let session = crate::identity::connector_delegation::GrantSession::fixture(
        &db,
        "owner",
        "device_fixture",
    );
    crate::policy::connector_delegation::save(
        &db,
        &principal,
        &session,
        ConnectorRevision {
            id: "connection".into(),
            expected_revision: 1,
        },
        None,
        restrictions(),
        true,
    )
    .await
    .unwrap();
    let event = event(&db, "device-event").await;
    let mut tx = db.transaction().await.unwrap();
    let (captured, _, _) = crate::policy::connector_delegation::capture(&mut tx, &event)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    for sql in ["update iroh_devices set enabled=0 where id='phone'", "update iroh_devices set enabled=1 where id='phone'", "delete from iroh_devices where id='phone'", "insert into iroh_devices values('phone','endpoint','owner','hashed-fixture-device-secret',1,null)"] {
        sqlx::query(sql).execute(db.pool()).await.unwrap();
        let mut tx = db.transaction().await.unwrap(); assert!(crate::policy::connector_delegation::require_current(&mut tx, &captured).await.is_err()); tx.rollback().await.unwrap();
    }
}
#[tokio::test]
async fn grant_lost_ack_reconciles_same_cas_but_cannot_restore_revoke() {
    let db = fixture().await;
    let first = grant(&db).await;
    assert_eq!(grant(&db).await, first);
    let mut tx = db.write_transaction().await.unwrap();
    revoke(&mut tx, "owner", &first.0, first.1).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    revoke(&mut tx, "owner", &first.0, first.1).await.unwrap();
    tx.commit().await.unwrap();
    let principal = crate::identity::Principal::verified("owner".into(), "admin".into());
    let session =
        crate::identity::connector_delegation::GrantSession::fixture(&db, "owner", "session_hash");
    assert!(crate::policy::connector_delegation::save(
        &db,
        &principal,
        &session,
        ConnectorRevision {
            id: "connection".into(),
            expected_revision: 1
        },
        None,
        restrictions(),
        true
    )
    .await
    .is_err());
}
#[tokio::test]
async fn capture_requires_explicit_sender_grant_not_owner_admin_implicit_all_tools() {
    let db = fixture().await;
    let event = event(&db, "e1").await;
    let mut tx = db.transaction().await.unwrap();
    assert!(
        crate::policy::connector_delegation::capture(&mut tx, &event)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    grant(&db).await;
    let mut tx = db.transaction().await.unwrap();
    let (authority, text, _) = crate::policy::connector_delegation::capture(&mut tx, &event)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(text.as_bytes(), "保持\r\n👩‍💻\n".as_bytes());
    for name in [
        "command_run",
        "create_project",
        "create_task",
        "list_projects",
        "read_attachment",
        "set_chat_project",
        "subagent_start",
        "memory",
        "secret",
        "mcp_read_file",
        "extension_read",
        "provider_search",
        "new_admin_action",
    ] {
        let call = kanto_contracts::providers::wire::ToolCall {
            id: "fixture".into(),
            name: name.into(),
            arguments: serde_json::json!({}),
        };
        assert!(
            crate::policy::connector_delegation::require_tool(&authority, &call).is_err(),
            "{name}"
        );
    }
    assert!(authority.restrictions.permits_tool("file_read"));
}
#[tokio::test]
async fn role_session_resource_and_saved_grant_aba_never_restores_captured_authority() {
    for (revoke,restore) in [
        ("update users set role='user' where id='owner'","update users set role='admin' where id='owner'"),
        ("update users set enabled=0 where id='owner'","update users set enabled=1 where id='owner'"),
        ("delete from auth_sessions where token_hash='session_hash'","insert into auth_sessions values('session_hash','owner',9223372036854775800,1)"),
        ("update bots set principal_id='other' where id='bot'","update bots set principal_id='owner' where id='bot'"),
        ("delete from bots where id='bot'","insert into bots(id,principal_id,agent_id,instructions,provider,model,thinking_variant,engine,ask_first,model_selection) values('bot','owner','agent','frozen instructions','fixture','model','','','[\"commands\"]',null)"),
        ("delete from workspaces where id='project'","insert into workspaces values('project','owner','/disposable/not-opened','1','2')"),
        ("update provider_accounts set enabled=0 where id='account'","update provider_accounts set enabled=1 where id='account'"),
        ("update provider_account_scopes set valid=0 where account_id='account'","update provider_account_scopes set valid=1 where account_id='account'"),
    ] {
        let db = fixture().await; grant(&db).await; let event = event(&db,"e1").await;
        let mut tx = db.transaction().await.unwrap(); let (authority,_,_) = crate::policy::connector_delegation::capture(&mut tx,&event).await.unwrap(); tx.commit().await.unwrap();
        sqlx::query(revoke).execute(db.pool()).await.unwrap(); sqlx::query(restore).execute(db.pool()).await.unwrap();
        let mut tx = db.transaction().await.unwrap(); assert!(crate::policy::connector_delegation::require_current(&mut tx,&authority).await.is_err(),"{revoke}"); tx.rollback().await.unwrap();
    }
}
#[tokio::test]
async fn original_binding_revocation_survives_rebind_aba() {
    let db = fixture().await;
    grant(&db).await;
    let event = event(&db, "e1").await;
    let mut tx = db.transaction().await.unwrap();
    let (authority, _, _) = crate::policy::connector_delegation::capture(&mut tx, &event)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    super::super::switch(
        &mut tx,
        "owner",
        &SwitchConnector {
            bot_id: "bot".into(),
            expected_binding_revision: 1,
            expected_connection_id: Some("connection".into()),
            connection_id: None,
            expected_connection_revision: None,
        },
        2,
    )
    .await
    .unwrap();
    super::super::switch(
        &mut tx,
        "owner",
        &SwitchConnector {
            bot_id: "bot".into(),
            expected_binding_revision: 2,
            expected_connection_id: None,
            connection_id: Some("connection".into()),
            expected_connection_revision: Some(1),
        },
        3,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(
        crate::policy::connector_delegation::require_current(&mut tx, &authority)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn capture_refuses_unlisted_sender_with_a_current_binding() {
    let db = fixture().await;
    grant(&db).await;
    let allowed = event(&db, "allowed").await;
    let denied = event_from(&db, "denied", "43").await;
    let mut tx = db.transaction().await.unwrap();
    assert!(
        crate::policy::connector_delegation::capture(&mut tx, &allowed)
            .await
            .is_ok()
    );
    let error = crate::policy::connector_delegation::capture(&mut tx, &denied)
        .await
        .err()
        .expect("the current connector must refuse an unlisted sender");
    assert_eq!(
        error.to_string(),
        "Connector sender/destination grant was revoked."
    );
    tx.rollback().await.unwrap();
}
#[tokio::test]
async fn expired_session_foreign_account_scope_missing_bot_and_unconfirmed_save_fail_closed() {
    let db = fixture().await;
    let principal = crate::identity::Principal::verified("owner".into(), "admin".into());
    let session =
        crate::identity::connector_delegation::GrantSession::fixture(&db, "owner", "session_hash");
    let save = |r, confirmed| {
        crate::policy::connector_delegation::save(
            &db,
            &principal,
            &session,
            ConnectorRevision {
                id: "connection".into(),
                expected_revision: 1,
            },
            None,
            r,
            confirmed,
        )
    };
    assert!(save(restrictions(), false).await.is_err());
    let mut foreign = restrictions();
    foreign.inference.account_id = "other_account".into();
    assert!(save(foreign, true).await.is_err());
    sqlx::query("update auth_sessions set expires_at=0")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(save(restrictions(), true).await.is_err());
    sqlx::query("update auth_sessions set expires_at=9223372036854775800")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("delete from bots where id='bot'")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(save(restrictions(), true).await.is_err());
}
#[tokio::test]
async fn grant_metadata_is_bounded_and_never_returns_session_hash_credentials_or_authority_snapshot(
) {
    let db = fixture().await;
    grant(&db).await;
    let principal = crate::identity::Principal::verified("owner".into(), "admin".into());
    let session =
        crate::identity::connector_delegation::GrantSession::fixture(&db, "owner", "session_hash");
    let page =
        crate::policy::connector_delegation::page(&db, &principal, &session, "connection", None, 1)
            .await
            .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(!page.items[0].requires_reconfirmation);
    assert!(!page.has_more);
    let json = serde_json::to_string(&page).unwrap();
    let ciphertext: String = sqlx::query_scalar(
        "select protected_blob from provider_credentials where account_id='account'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    for protected in [
        "session_hash",
        "granting_session",
        "owner_epoch",
        "credential_refs",
        "protected_blob",
        "fixture-protected-not-a-real-credential",
        ciphertext.as_str(),
    ] {
        assert!(!json.contains(protected), "{protected}");
    }
    let after = crate::policy::connector_delegation::page(
        &db,
        &principal,
        &session,
        "connection",
        page.next_after.as_deref(),
        1,
    )
    .await
    .unwrap();
    assert!(after.items.is_empty());
    assert!(crate::policy::connector_delegation::page(
        &db,
        &principal,
        &session,
        "connection",
        None,
        0
    )
    .await
    .is_err());
    sqlx::query("update bots set instructions='changed then restored' where id='bot'")
        .execute(db.pool())
        .await
        .unwrap();
    let page =
        crate::policy::connector_delegation::page(&db, &principal, &session, "connection", None, 1)
            .await
            .unwrap();
    assert!(page.items[0].requires_reconfirmation);
}
#[tokio::test]
async fn grant_revoke_reenable_changes_revision_and_migration_preserves_exact_unrelated_bytes() {
    let db = fixture().await;
    let (id, rev) = grant(&db).await;
    let event = event(&db, "e1").await;
    let mut tx = db.transaction().await.unwrap();
    let (captured, _, _) = crate::policy::connector_delegation::capture(&mut tx, &event)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let principal = crate::identity::Principal::verified("owner".into(), "admin".into());
    let session =
        crate::identity::connector_delegation::GrantSession::fixture(&db, "owner", "session_hash");
    crate::policy::connector_delegation::revoke(&db, &principal, &session, &id, rev)
        .await
        .unwrap();
    crate::policy::connector_delegation::save(
        &db,
        &principal,
        &session,
        ConnectorRevision {
            id: "connection".into(),
            expected_revision: 1,
        },
        Some(rev + 1),
        restrictions(),
        true,
    )
    .await
    .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(
        crate::policy::connector_delegation::require_current(&mut tx, &captured)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    migrations::connectors::migrate(&db).await.unwrap();
    let bytes: Vec<u8> = sqlx::query_scalar("select body from preservation")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(bytes, "日本語\r\n👩‍💻\n\n".as_bytes());
}
