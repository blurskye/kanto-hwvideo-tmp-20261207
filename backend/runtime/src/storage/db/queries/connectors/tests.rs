//! Disposable SQL ownership/race/restart tests.
use super::*;
use crate::storage::db::migrations::connectors as migration;

async fn fixture() -> Database {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    for sql in [
        "create table users(id text primary key,role text not null,enabled boolean not null)",
        "create table bots(id text primary key,principal_id text not null)",
        "create table chats(id integer primary key)",
        "create table preservation(id integer primary key,body blob not null)",
        "insert into users values('owner','admin',true),('other','admin',true)",
        "insert into bots values('bot_a','owner'),('bot_b','owner'),('bot_other','other')",
    ] {
        sqlx::query(sql).execute(db.pool()).await.unwrap();
    }
    sqlx::query("insert into preservation values(1,$1)")
        .bind("日本語\r\n👩‍💻\n\n".as_bytes())
        .execute(db.pool())
        .await
        .unwrap();
    crate::storage::db::queries::projects::migrate_workspaces(&db)
        .await
        .unwrap();
    crate::storage::db::queries::providers::create_provider_tables(&db)
        .await
        .unwrap();
    sqlx::query("create table auth_sessions(token_hash text primary key,user_id text,expires_at integer,created_at integer)").execute(db.pool()).await.unwrap();
    sqlx::query("create table iroh_devices(id text primary key,endpoint_id text,user_id text,auth_secret_hash text,enabled integer,revoked_at integer)").execute(db.pool()).await.unwrap();
    migration::migrate(&db).await.unwrap();
    db
}
#[tokio::test]
async fn terminal_history_does_not_exhaust_live_connection_capacity_or_deduplication() {
    let db = fixture().await;
    create(&db, "owner", "connection", "bot_a", "platform").await;
    sqlx::query("with recursive n(x) as (values(1) union all select x+1 from n where x<100000) insert into connector_inbound(id,connection_id,connection_revision,binding_revision,event_id,conversation_key,sender_id,payload,state,explanation,created_at) select 'old-'||x,'connection',1,1,'event-'||x,'thread','sender','{}','denied','denied',1 from n")
        .execute(db.pool()).await.unwrap();
    sqlx::query("with recursive n(x) as (values(1) union all select x+1 from n where x<100000) insert into connector_deliveries(id,principal_id,connection_id,connection_revision,binding_revision,bot_id,payload,intent_hash,state,explanation,created_at,updated_at) select 'sent-'||x,'owner','connection',1,1,'bot_a','{}','hash','sent','sent',1,1 from n")
        .execute(db.pool()).await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(!receive(
        &mut tx,
        "old-1",
        "connection",
        1,
        1,
        "event-1",
        "thread",
        "sender",
        "{}",
        true,
        2
    )
    .await
    .unwrap());
    assert!(receive(
        &mut tx,
        "new",
        "connection",
        1,
        1,
        "new-event",
        "thread",
        "sender",
        "new text",
        true,
        2
    )
    .await
    .unwrap());
    assert_eq!(
        enqueue(
            &mut tx,
            "sent-1",
            "owner",
            "connection",
            1,
            1,
            "bot_a",
            "{}",
            "hash",
            2
        )
        .await
        .unwrap()
        .state,
        DeliveryState::Sent
    );
    assert_eq!(
        enqueue(
            &mut tx,
            "new-send",
            "owner",
            "connection",
            1,
            1,
            "bot_a",
            "new reply",
            "new hash",
            2
        )
        .await
        .unwrap()
        .state,
        DeliveryState::Pending
    );
    tx.commit().await.unwrap();
    assert_eq!(pending_inbound(&db, "").await.unwrap()[0].id, "new");
    assert_eq!(
        next_pending_delivery(&db, &[]).await.unwrap().unwrap().id,
        "new-send"
    );
}

#[tokio::test]
async fn rate_limited_delivery_keeps_the_same_payload_until_its_retry_is_due() {
    let db = fixture().await;
    create(&db, "owner", "connection", "bot_a", "platform").await;
    let now = crate::integrations::communication::now().unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    enqueue(
        &mut tx,
        "message",
        "owner",
        "connection",
        1,
        1,
        "bot_a",
        "same payload",
        "same hash",
        now - 1,
    )
    .await
    .unwrap();
    assert!(claim_delivery(&mut tx, "message", now).await.unwrap());
    retry_rate_limited_delivery(&mut tx, "message", 30, now)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        delivery(&db, "owner", "message")
            .await
            .unwrap()
            .unwrap()
            .state,
        DeliveryState::Pending
    );
    assert!(next_pending_delivery(&db, &[]).await.unwrap().is_none());

    let mut tx = db.write_transaction().await.unwrap();
    enqueue(
        &mut tx,
        "later-message",
        "owner",
        "connection",
        1,
        1,
        "bot_a",
        "later payload",
        "later hash",
        now,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        next_pending_delivery(&db, &[]).await.unwrap().unwrap().id,
        "later-message"
    );
    assert!(next_pending_delivery(&db, &["connection".into()])
        .await
        .unwrap()
        .is_none());

    sqlx::query("update connector_deliveries set updated_at=0 where id='message'")
        .execute(db.pool())
        .await
        .unwrap();
    let pending = next_pending_delivery(&db, &[]).await.unwrap().unwrap();
    assert_eq!(pending.id, "message");
    assert_eq!(pending.payload.as_deref(), Some("same payload"));
}

#[tokio::test]
async fn unreadable_delivery_revision_is_blocked_without_hiding_the_next_receipt() {
    let db = fixture().await;
    create(&db, "owner", "connection", "bot_a", "platform").await;
    create(&db, "owner", "other", "bot_b", "other-platform").await;
    let mut tx = db.write_transaction().await.unwrap();
    for (id, connection, bot, created) in [
        ("invalid", "connection", "bot_a", 1),
        ("valid", "other", "bot_b", 2),
    ] {
        enqueue(
            &mut tx, id, "owner", connection, 1, 1, bot, "text", "hash", created,
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    sqlx::query("update connector_deliveries set binding_revision='invalid' where id='invalid'")
        .execute(db.pool())
        .await
        .unwrap();

    let pending = next_pending_delivery(&db, &[]).await.unwrap().unwrap();
    assert_eq!(pending.id, "valid");
    assert_eq!(
        delivery(&db, "owner", "invalid")
            .await
            .unwrap()
            .unwrap()
            .state,
        DeliveryState::Blocked
    );
}

#[tokio::test]
async fn non_text_delivery_payload_preserves_the_key_and_other_candidates() {
    let db = fixture().await;
    create(&db, "owner", "connection", "bot_a", "platform").await;
    create(&db, "owner", "other", "bot_b", "other-platform").await;
    let mut tx = db.write_transaction().await.unwrap();
    for (id, connection, bot, created) in [
        ("invalid", "connection", "bot_a", 1),
        ("valid", "other", "bot_b", 2),
    ] {
        enqueue(
            &mut tx, id, "owner", connection, 1, 1, bot, "text", "hash", created,
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    sqlx::query("update connector_deliveries set payload=$1 where id='invalid'")
        .bind(&[0xff_u8][..])
        .execute(db.pool())
        .await
        .unwrap();

    let invalid = next_pending_delivery(&db, &[]).await.unwrap().unwrap();
    assert_eq!(invalid.id, "invalid");
    assert!(invalid.payload.is_none());
    let next = next_pending_delivery(&db, &[invalid.connection_id])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.id, "valid");
    assert_eq!(next.payload.as_deref(), Some("text"));

    let mut tx = db.write_transaction().await.unwrap();
    assert!(claim_delivery(&mut tx, &invalid.id, 3).await.unwrap());
    tx.commit().await.unwrap();
    let receipts = uncertain_deliveries(&db, "connection", 1, 1).await.unwrap();
    assert_eq!(receipts[0].id, "invalid");
    assert!(receipts[0].payload.is_none());
}

fn draft(bot: &str) -> ConnectorDraft {
    ConnectorDraft {
        service: ConnectorService::Telegram,
        label: "Fixture only".into(),
        bot_id: bot.into(),
        access: ConnectorAccess {
            destinations: vec![],
            sender_ids: vec![],
            actions: vec![],
            response_mode: ResponseMode::MentionOrDirect,
        },
    }
}
async fn create(db: &Database, owner: &str, id: &str, bot: &str, identity: &str) {
    let mut tx = db.write_transaction().await.unwrap();
    save(
        &mut tx,
        owner,
        id,
        None,
        &draft(bot),
        &CredentialRefs {
            bot: "fixture-reference-no-secret".into(),
            app: None,
        },
        1,
    )
    .await
    .unwrap();
    checked(
        &mut tx,
        owner,
        id,
        1,
        &CredentialCheck {
            connection_id: id.into(),
            revision: 1,
            identity: identity.into(),
            checked_at: 1,
            scopes: vec![],
            explanation: "Disposable metadata fixture, NOT connected".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}
fn switch_intent(bot: &str, id: &str, revision: i64, old: Option<&str>) -> SwitchConnector {
    SwitchConnector {
        bot_id: bot.into(),
        expected_binding_revision: revision,
        expected_connection_id: old.map(str::to_owned),
        connection_id: Some(id.into()),
        expected_connection_revision: Some(1),
    }
}
async fn bind(db: &Database, intent: SwitchConnector) -> anyhow::Result<BotConnectorBinding> {
    let mut tx = db.write_transaction().await?;
    let binding = switch(&mut tx, "owner", &intent, 2).await?;
    tx.commit().await?;
    Ok(binding)
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_clients_cannot_activate_two_connections_for_one_bot() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "telegram-1").await;
    create(&db, "owner", "c_b", "bot_a", "telegram-2").await;
    let (a, b) = tokio::join!(
        bind(&db, switch_intent("bot_a", "c_a", 0, None)),
        bind(&db, switch_intent("bot_a", "c_b", 0, None))
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let count: i64 =
        sqlx::query_scalar("select count(*) from connector_connections where active=1")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(count, 1);
}
#[tokio::test]
async fn swap_a_b_a_keeps_a_new_epoch_and_rejects_old_reply() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "telegram-1").await;
    create(&db, "owner", "c_b", "bot_a", "telegram-2").await;
    bind(&db, switch_intent("bot_a", "c_a", 0, None))
        .await
        .unwrap();
    bind(&db, switch_intent("bot_a", "c_b", 1, Some("c_a")))
        .await
        .unwrap();
    let current = bind(&db, switch_intent("bot_a", "c_a", 2, Some("c_b")))
        .await
        .unwrap();
    assert_eq!(current.revision, 3);
    listener_status(
        &db,
        "c_a",
        1,
        1,
        ConnectorStatus::Connected,
        "STALE test fixture only",
    )
    .await
    .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        get(&mut tx, "owner", "c_a").await.unwrap().unwrap().status,
        ConnectorStatus::Starting
    );
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(matches!(
        capture_current(&mut tx, "owner", "c_a", 1, 1).await,
        Err(error) if error.is::<BindingChanged>()
    ));
    assert!(capture_current(&mut tx, "owner", "c_a", 1, 3).await.is_ok());
    tx.commit().await.unwrap();
}
#[tokio::test]
async fn same_external_identity_cannot_have_two_listeners_even_across_principals() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "same-token-identity").await;
    create(&db, "other", "c_other", "bot_other", "same-token-identity").await;
    bind(&db, switch_intent("bot_a", "c_a", 0, None))
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(switch(
        &mut tx,
        "other",
        &switch_intent("bot_other", "c_other", 0, None),
        3
    )
    .await
    .is_err());
    tx.rollback().await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        binding(&mut tx, "other", "bot_other")
            .await
            .unwrap()
            .revision,
        0
    );
    tx.commit().await.unwrap();
}
#[tokio::test]
async fn failed_edit_cas_rolls_back_detach_and_preserves_unrelated_bytes() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "identity").await;
    bind(&db, switch_intent("bot_a", "c_a", 0, None))
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(save(
        &mut tx,
        "owner",
        "c_a",
        Some(99),
        &draft("bot_a"),
        &CredentialRefs {
            bot: "new-ref".into(),
            app: None
        },
        3
    )
    .await
    .is_err());
    tx.rollback().await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(capture_current(&mut tx, "owner", "c_a", 1, 1).await.is_ok());
    tx.commit().await.unwrap();
    migration::migrate(&db).await.unwrap();
    let bytes: Vec<u8> = sqlx::query_scalar("select body from preservation where id=1")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(bytes, "日本語\r\n👩‍💻\n\n".as_bytes());
}
#[tokio::test]
async fn duplicate_inbound_event_and_new_config_revision_never_readmit_old_event() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "identity").await;
    let mut tx = db.write_transaction().await.unwrap();
    assert!(
        receive(&mut tx, "in_a", "c_a", 1, 1, "event_a", "group_a", "sender", "{}", true, 1)
            .await
            .unwrap()
    );
    assert!(
        !receive(&mut tx, "in_b", "c_a", 2, 3, "event_a", "group_b", "sender", "{}", true, 2)
            .await
            .unwrap()
    );
    cursor(&mut tx, "c_a", 1, "{\"offset\":2}").await.unwrap();
    tx.commit().await.unwrap();
    let rows = pending_inbound(&db, "").await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].conversation_key, "group_a");
}
#[tokio::test]
async fn denied_event_keeps_dedupe_but_never_enters_normal_admission() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "identity").await;
    let mut tx = db.write_transaction().await.unwrap();
    receive(
        &mut tx,
        "denied",
        "c_a",
        1,
        1,
        "event",
        "group",
        "unallowed",
        "{}",
        false,
        1,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert!(pending_inbound(&db, "").await.unwrap().is_empty());
}
#[tokio::test]
async fn claim_lost_ack_restart_remains_unknown_and_not_sendable() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "identity").await;
    let mut tx = db.write_transaction().await.unwrap();
    enqueue(
        &mut tx, "send_a", "owner", "c_a", 1, 1, "bot_a", "{}", "intent", 1,
    )
    .await
    .unwrap();
    assert!(claim_delivery(&mut tx, "send_a", 2).await.unwrap());
    assert!(!claim_delivery(&mut tx, "send_a", 2).await.unwrap());
    tx.commit().await.unwrap();
    recover(&db).await.unwrap();
    recover(&db).await.unwrap();
    assert!(next_pending_delivery(&db, &[]).await.unwrap().is_none());
    let state: String =
        sqlx::query_scalar("select state from connector_deliveries where id='send_a'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(state, "unknown");
    let mut tx = db.write_transaction().await.unwrap();
    let existing = enqueue(
        &mut tx, "send_a", "owner", "c_a", 1, 1, "bot_a", "{}", "intent", 3,
    )
    .await
    .unwrap();
    assert_eq!(existing.state, DeliveryState::Unknown);
    assert!(enqueue(
        &mut tx,
        "send_a",
        "owner",
        "c_a",
        1,
        1,
        "bot_a",
        "{}",
        "different",
        3
    )
    .await
    .is_err());
    tx.rollback().await.unwrap();
}
#[tokio::test]
async fn admission_restart_reconciles_the_same_id_without_new_claim() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "identity").await;
    let mut tx = db.write_transaction().await.unwrap();
    receive(
        &mut tx, "in_a", "c_a", 1, 1, "event", "group", "sender", "{}", true, 1,
    )
    .await
    .unwrap();
    assert!(claim_inbound(&mut tx, "in_a").await.unwrap());
    tx.commit().await.unwrap();
    recover(&db).await.unwrap();
    let rows = pending_inbound(&db, "").await.unwrap();
    assert_eq!(rows[0].id, "in_a");
    assert_eq!(rows[0].state, "reconciling");
    let mut tx = db.write_transaction().await.unwrap();
    assert!(!claim_inbound(&mut tx, "in_a").await.unwrap());
    tx.commit().await.unwrap();
}
#[tokio::test]
async fn current_principal_or_bot_revocation_blocks_effects_and_visibility() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "identity").await;
    bind(&db, switch_intent("bot_a", "c_a", 0, None))
        .await
        .unwrap();
    sqlx::query("update users set enabled=false where id='owner'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(capture_current(&mut tx, "owner", "c_a", 1, 1)
        .await
        .is_err());
    tx.rollback().await.unwrap();
    assert!(active(&db).await.unwrap().is_empty());
    let mut tx = db.transaction().await.unwrap();
    assert!(list(&mut tx, "owner").await.unwrap().is_empty());
    tx.commit().await.unwrap();
    sqlx::query("update users set enabled=true where id='owner'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("delete from bots where id='bot_a'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(matches!(
        capture_current(&mut tx, "owner", "c_a", 1, 1).await,
        Err(error) if error.is::<BindingChanged>()
    ));
    tx.rollback().await.unwrap();
}
#[tokio::test]
async fn pause_invalidates_reply_epoch_without_deleting_accepted_work() {
    use crate::storage::db::queries::runs::{chat_admission, connector_admission};

    let db = delegation::tests::fixture().await;
    delegation::tests::grant(&db).await;
    let event = delegation::tests::event(&db, "accepted").await;
    let unclaimed = delegation::tests::event(&db, "unclaimed").await;
    let mut tx = db.write_transaction().await.unwrap();
    let (authority, _, reply) = crate::policy::connector_delegation::capture(&mut tx, &event)
        .await
        .unwrap();
    let chat = chat_admission::insert_chat(&mut tx, "external", Some(1))
        .await
        .unwrap();
    assert!(chat_admission::bind_chat_bot(&mut tx, chat, "bot", "owner")
        .await
        .unwrap());
    chat_admission::insert_run(&mut tx, "accepted-run", chat, "{}")
        .await
        .unwrap();
    assert!(claim_inbound(&mut tx, &event).await.unwrap());
    connector_admission::record_acceptance(&mut tx, &authority, "intent", "accepted-run", chat, 60)
        .await
        .unwrap();
    settle_inbound(
        &mut tx,
        &event,
        "admitted",
        Some("accepted-run"),
        Some(chat),
        "accepted",
        1,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mut tx = db.write_transaction().await.unwrap();
    lifecycle(
        &mut tx,
        "owner",
        &ConnectorLifecycle {
            id: reply.connection_id.clone(),
            expected_revision: reply.connection_revision,
            action: LifecycleAction::Pause,
        },
        2,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let pending = pending_inbound(&db, "").await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, unclaimed);
    assert_eq!(pending[0].state, "received");
    let mut tx = db.transaction().await.unwrap();
    let accepted = connector_admission::accepted(&mut tx, &event)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(accepted.run_id, "accepted-run");
    assert_eq!(accepted.chat_id, chat);
    let run_chat: i64 = sqlx::query_scalar("select chat_id from agent_runs where id=$1")
        .bind(&accepted.run_id)
        .fetch_one(&mut **tx.transaction_mut())
        .await
        .unwrap();
    assert_eq!(run_chat, chat);
    let inbound: (String, String) =
        sqlx::query_as("select id,work_id from connector_inbound where id=$1 and state='admitted'")
            .bind(&event)
            .fetch_one(&mut **tx.transaction_mut())
            .await
            .unwrap();
    assert_eq!(inbound, (event, accepted.run_id));
    let binding = binding(&mut tx, "owner", "bot").await.unwrap();
    assert_eq!(binding.revision, 2);
    assert!(binding.connection_id.is_none());
    assert!(capture_current(
        &mut tx,
        &reply.principal_id,
        &reply.connection_id,
        reply.connection_revision,
        reply.binding_revision,
    )
    .await
    .is_err());
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn a_full_inbound_queue_refuses_new_text_but_acknowledges_replays() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "identity").await;
    let mut tx = db.write_transaction().await.unwrap();
    sqlx::query("with recursive n(x) as (values(1) union all select x+1 from n where x<128)
        insert into connector_inbound(id,connection_id,connection_revision,binding_revision,event_id,conversation_key,sender_id,payload,state,explanation,created_at)
        select 'message-'||x,'c_a',1,1,'event-'||x,'thread','sender','{}','received','',1 from n")
        .execute(&mut **tx.transaction_mut())
        .await
        .unwrap();
    let replay = receive(
        &mut tx,
        "message-1",
        "c_a",
        1,
        1,
        "event-1",
        "thread",
        "sender",
        "{}",
        true,
        2,
    )
    .await
    .unwrap();
    assert!(!replay);
    let error = receive(
        &mut tx, "new", "c_a", 1, 1, "new", "thread", "sender", "new text", true, 2,
    )
    .await
    .unwrap_err();
    assert!(error.is::<InboundQueueFull>());
    let pending: i64 = sqlx::query_scalar("select count(*) from connector_inbound")
        .fetch_one(&mut **tx.transaction_mut())
        .await
        .unwrap();
    assert_eq!(pending, 128);
}

/// One conversation with many waiting rows takes one slot in the pending list, so
/// it cannot hide another conversation's message.
#[tokio::test]
async fn pending_pages_rotate_past_thirty_two_unresolved_conversations() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "identity").await;
    let mut tx = db.write_transaction().await.unwrap();
    for n in 0..33 {
        let id = format!("event_{n:02}");
        receive(
            &mut tx,
            &id,
            "c_a",
            1,
            1,
            &id,
            &format!("thread_{n}"),
            "sender",
            "{}",
            true,
            1,
        )
        .await
        .unwrap();
        if n < 32 {
            assert!(claim_inbound(&mut tx, &id).await.unwrap());
        }
    }
    tx.commit().await.unwrap();
    let first = pending_inbound(&db, "").await.unwrap();
    assert_eq!(first.len(), 32);
    assert!(first.iter().all(|row| row.state == "admitting"));
    let second = pending_inbound(&db, &first.last().unwrap().id)
        .await
        .unwrap();
    assert_eq!(second[0].id, "event_32");
    assert_eq!(second[0].state, "received");
}

#[tokio::test]
async fn one_busy_conversation_cannot_hide_other_pending_inbound_rows() {
    let db = fixture().await;
    create(&db, "owner", "c_a", "bot_a", "identity").await;
    let mut tx = db.write_transaction().await.unwrap();
    for n in 0..40 {
        assert!(receive(
            &mut tx,
            &format!("busy_{n}"),
            "c_a",
            1,
            1,
            &format!("busy_event_{n}"),
            "busy",
            "sender",
            "{}",
            true,
            1,
        )
        .await
        .unwrap());
    }
    assert!(receive(
        &mut tx,
        "quiet",
        "c_a",
        1,
        1,
        "quiet_event",
        "quiet",
        "sender",
        "{}",
        true,
        2
    )
    .await
    .unwrap());
    tx.commit().await.unwrap();
    let rows = pending_inbound(&db, "").await.unwrap();
    assert!(rows.iter().any(|row| row.conversation_key == "quiet"));
    assert_eq!(
        rows.iter()
            .filter(|row| row.conversation_key == "busy")
            .count(),
        1
    );
}
