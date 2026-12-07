use super::*;
use crate::storage::{db::queries::conversations, installed::DurableStore};

#[tokio::test]
async fn ended_calls_and_voice_turns_do_not_block_deletion_but_active_calls_do() {
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let db = &store.database;
    crate::storage::db::test_support::seed_user(db, "owner").await;
    let owner = Principal::verified("owner".into(), "admin".into());
    let unrelated = conversations::create_chat(db, "Unrelated").await.unwrap();
    for with_turn in [false, true] {
        let chat = conversations::create_chat(db, "Voice").await.unwrap();
        let call = format!("call-{chat}");
        let pool = db.sqlite_pool().unwrap();
        sqlx::query("insert into conversation_calls(id,chat_id,principal_id,view_json,intent_json,intent_hash,origin_hash,state,ends_at) values($1,$2,'owner','{}','{}','intent','origin','active',100)")
            .bind(&call).bind(chat).execute(pool).await.unwrap();
        let last_message_id = if with_turn {
            let run = format!("run-{chat}");
            crate::storage::db::queries::runs::submissions::fixture::insert_agent_run_with_parent(
                db, &run, chat, "{}", None, &run, 0,
            )
            .await
            .unwrap();
            sqlx::query(
                "update agent_runs set lifecycle_status='completed',status='completed' where id=$1",
            )
            .bind(&run)
            .execute(pool)
            .await
            .unwrap();
            let message: i64 = sqlx::query_scalar(
                "insert into messages(chat_id,role,content) values($1,'user','voice') returning id",
            )
            .bind(chat)
            .fetch_one(pool)
            .await
            .unwrap();
            sqlx::query("insert into conversation_voice_turns(call_id,turn,sha256,duration_ms,run_id,steering,message_id) values($1,1,'hash',100,$2,0,$3)").bind(&call).bind(run).bind(message).execute(pool).await.unwrap();
            sqlx::query(
                "insert into messages(chat_id,role,content) values($1,'runtime_metrics','{}')",
            )
            .bind(chat)
            .execute(pool)
            .await
            .unwrap();
            message
        } else {
            0
        };
        let request = ChatEdit {
            chat_id: chat,
            expected_title: "Voice".into(),
            expected_project_id: None,
            action: ChatAction::Delete { last_message_id },
        };
        assert!(!apply(&store, &owner, &request).await.unwrap());
        sqlx::query("update conversation_calls set state='ended' where id=$1")
            .bind(&call)
            .execute(pool)
            .await
            .unwrap();
        assert!(apply(&store, &owner, &request).await.unwrap());
        let refusal: String =
            sqlx::query_scalar("select message from conversation_call_refusals where id=$1")
                .bind(&call)
                .fetch_one(pool)
                .await
                .unwrap();
        assert!(refusal.contains("deleted"));
        let remaining: (i64, i64) = sqlx::query_as(
            "select (select count(*) from conversation_calls where id=$1), (select count(*) from conversation_voice_turns where call_id=$1)",
        )
        .bind(&call)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(remaining, (0, 0));
        assert_eq!(conversations::list_chats(db).await.unwrap().len(), 1);
    }
    assert_eq!(
        conversations::list_chats(db).await.unwrap()[0].id,
        unrelated
    );
}

#[tokio::test]
async fn deleting_finished_worker_chats_removes_applied_and_pending_steering_only() {
    let data_dir = crate::storage::db::test_support::TestDirectory::new();
    let store = DurableStore::connect_at("sqlite::memory:", &data_dir)
        .await
        .unwrap();
    let db = &store.database;
    let pool = db.sqlite_pool().unwrap();
    crate::storage::db::test_support::seed_user(db, "owner").await;
    let owner = Principal::verified("owner".into(), "admin".into());
    let parent = conversations::create_chat(db, "Parent").await.unwrap();
    let child = conversations::create_chat(db, "Worker").await.unwrap();
    let unrelated = conversations::create_chat(db, "Unrelated").await.unwrap();
    for (run, chat, parent_run, root, depth) in [
        ("parent", parent, None, "parent", 0),
        ("child", child, Some("parent"), "parent", 1),
        ("unrelated", unrelated, None, "unrelated", 0),
    ] {
        crate::storage::db::queries::runs::submissions::fixture::insert_agent_run_with_parent(
            db, run, chat, "{}", parent_run, root, depth,
        )
        .await
        .unwrap();
        sqlx::query(
            "update agent_runs set lifecycle_status='completed',status='completed' where id=$1",
        )
        .bind(run)
        .execute(pool)
        .await
        .unwrap();
    }
    let mut sessions = Vec::new();
    for (run, chat) in [
        ("parent", parent),
        ("child", child),
        ("unrelated", unrelated),
    ] {
        let session = uuid::Uuid::new_v4().to_string();
        sqlx::query("insert into provider_sessions(chat_id,principal_id,provider_id,account_id,model_id,compatibility,session_id,run_id,state) values($1,'owner','claude','account','model','sdk',$2,$3,'ready')")
            .bind(chat).bind(&session).bind(run).execute(pool).await.unwrap();
        let path = data_dir.join("provider-session-data").join(&session);
        tokio::fs::create_dir_all(&path).await.unwrap();
        tokio::fs::write(path.join("system-prompt"), "private prompt")
            .await
            .unwrap();
        sessions.push(path);
        let workspace = data_dir
            .join("provider-session-workspaces")
            .join(chat.to_string());
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        tokio::fs::write(workspace.join("private-replay"), "private workspace")
            .await
            .unwrap();
    }
    let message: i64 = sqlx::query_scalar("insert into messages(chat_id,role,content) values($1,'user','Applied steering') returning id").bind(child).fetch_one(pool).await.unwrap();
    for (run, seq, applied) in [
        ("child", 1, Some(message)),
        ("child", 2, None),
        ("unrelated", 1, None),
    ] {
        sqlx::query("insert into worker_steering(run_id,sequence,operation_id,message,principal_id,received_at,applied_message_id) values($1,$2,$3,'Steer','owner',1,$4)")
            .bind(run).bind(seq).bind(format!("steer-{seq}")).bind(applied).execute(pool).await.unwrap();
    }
    assert!(apply(
        &store,
        &owner,
        &ChatEdit {
            chat_id: parent,
            expected_title: "Parent".into(),
            expected_project_id: None,
            action: ChatAction::Delete { last_message_id: 0 }
        }
    )
    .await
    .unwrap());
    let remaining: Vec<String> = sqlx::query_scalar("select run_id from worker_steering")
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(remaining, ["unrelated"]);
    let chats: Vec<i64> = sqlx::query_scalar("select id from chats")
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(chats, [unrelated]);
    assert!(!sessions[0].exists());
    assert!(!sessions[1].exists());
    assert!(sessions[2].join("system-prompt").exists());
    for chat in [parent, child] {
        assert!(!data_dir
            .join("provider-session-workspaces")
            .join(chat.to_string())
            .exists());
    }
    assert!(data_dir
        .join("provider-session-workspaces")
        .join(unrelated.to_string())
        .join("private-replay")
        .exists());
    let orphan = data_dir
        .join("provider-session-data")
        .join(uuid::Uuid::new_v4().to_string());
    tokio::fs::create_dir_all(&orphan).await.unwrap();
    let foreign = data_dir
        .join("provider-session-data")
        .join("AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA");
    tokio::fs::create_dir_all(&foreign).await.unwrap();
    crate::providers::session::remove_orphan_data(db, &data_dir)
        .await
        .unwrap();
    assert!(!orphan.exists());
    assert!(foreign.is_dir());
    assert!(sessions[2].exists());
}
