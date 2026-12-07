use crate::conversations::edit::apply;
use crate::storage::{db::test_support::TestDirectory, installed::DurableStore};
use kanto_contracts::conversations::edit::{ChatAction, ChatEdit};

#[tokio::test]
async fn rename_and_confirmed_delete_are_scoped_atomic_and_keep_saved_files() {
    let root = TestDirectory::new();
    let store = DurableStore::connect_at("sqlite::memory:", &root)
        .await
        .unwrap();
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    for (id, role) in [("owner", "admin"), ("member", "user")] {
        sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values($1,$1,$2,true,1,1)").bind(id).bind(role).execute(pool).await.unwrap();
    }
    let identity = store.identity();
    let token = identity.issue_session("owner", 1).await.unwrap();
    let owner = identity
        .authenticate(&token.token, 2)
        .await
        .unwrap()
        .unwrap();
    let token = identity.issue_session("member", 1).await.unwrap();
    let member = identity
        .authenticate(&token.token, 2)
        .await
        .unwrap()
        .unwrap();
    let id = store.create_chat("Original").await.unwrap();
    let other = store.create_chat("Keep me").await.unwrap();
    let mut request = ChatEdit {
        chat_id: id,
        expected_title: "Original".into(),
        expected_project_id: None,
        action: ChatAction::Rename {
            title: "Renamed".into(),
        },
    };
    assert!(apply(&store, &member, &request).await.is_err());
    assert!(apply(&store, &owner, &request).await.unwrap());
    assert!(
        !apply(&store, &owner, &request).await.unwrap(),
        "stale rename cannot overwrite a newer name"
    );
    request.expected_title = "Renamed".into();
    request.action = ChatAction::Delete { last_message_id: 0 };
    let last = sqlx::query(
        "insert into messages(chat_id,role,content) values($1,'user','Keep new history')",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap()
    .last_insert_rowid();
    assert!(
        !apply(&store, &owner, &request).await.unwrap(),
        "unseen messages prevent deletion"
    );
    request.action = ChatAction::Delete {
        last_message_id: last,
    };
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('active',$1,'{}','running','running')").bind(id).execute(pool).await.unwrap();
    assert!(
        !apply(&store, &owner, &request).await.unwrap(),
        "active work prevents deletion"
    );
    sqlx::query(
        "update agent_runs set status='completed',lifecycle_status='completed' where id='active'",
    )
    .execute(pool)
    .await
    .unwrap();
    // A chat with work of its own is not a worker chat and is never cascaded into.
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('own',$1,'{}','completed','completed')").bind(other).execute(pool).await.unwrap();
    sqlx::query("insert into agent_runs(id,chat_id,parent_run_id,request_json,status,lifecycle_status) values('linked',$1,'active','{}','completed','completed')").bind(other).execute(pool).await.unwrap();
    assert!(
        !apply(&store, &owner, &request).await.unwrap(),
        "cascade may not delete another chat's runs"
    );
    sqlx::query("delete from agent_runs where id in ('linked','own')")
        .execute(pool)
        .await
        .unwrap();
    // A normal deletion removes only the chat-owned records. Saved payloads are
    // deliberately not part of the cascade (their independent grants survive).
    sqlx::query("insert into attachments(id,name,content_type,original_size,compressed_data) values('saved','Keep.txt','text/plain',3,$1)").bind(b"abc".as_slice()).execute(pool).await.unwrap();
    sqlx::query("insert into attachment_scopes(id,principal_id,workspace_id,chat_id,sha256) values('saved','owner','project-scope',$1,'fixture')").bind(id).execute(pool).await.unwrap();
    let saved_before: i64 = sqlx::query_scalar("select count(*) from attachments")
        .fetch_one(pool)
        .await
        .unwrap();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let (deleted_log, retained_log) = {
        let logs = root.join("background-jobs");
        std::fs::create_dir(&logs).unwrap();
        let deleted_id = "job-00000000000000000000000000000001";
        let retained_id = "job-00000000000000000000000000000002";
        let deleted_log = logs.join(format!("{deleted_id}.log"));
        let retained_log = logs.join(format!("{retained_id}.log"));
        std::fs::write(&deleted_log, "deleted output").unwrap();
        std::fs::write(&retained_log, "retained output").unwrap();
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('retained',$1,'{}','completed','completed')").bind(other).execute(pool).await.unwrap();
        for (job, chat, run) in [(deleted_id, id, "active"), (retained_id, other, "retained")] {
            sqlx::query("insert into background_jobs(id,chat_id,started_by_run_id,principal,command,cwd,notify,status,started_at) values($1,$2,$3,'owner','echo output','.','exit','exited',1)").bind(job).bind(chat).bind(run).execute(pool).await.unwrap();
        }
        (deleted_log, retained_log)
    };
    assert!(apply(&store, &owner, &request).await.unwrap());
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        assert!(!deleted_log.exists());
        assert_eq!(
            std::fs::read_to_string(&retained_log).unwrap(),
            "retained output"
        );
    }
    assert!(
        !apply(&store, &owner, &request).await.unwrap(),
        "repeat delete is not a new success"
    );
    let chats: Vec<(i64, String)> = sqlx::query_as("select id,title from chats")
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(chats, vec![(other, "Keep me".into())]);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from messages where chat_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from agent_runs where chat_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from attachments")
            .fetch_one(pool)
            .await
            .unwrap(),
        saved_before
    );
    let scope: (String, String, Option<i64>, i64) = sqlx::query_as(
        "select principal_id,workspace_id,chat_id,retired from attachment_scopes where id='saved'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(scope, ("owner".into(), "project-scope".into(), None, 0));
    assert_eq!(
        sqlx::query_scalar::<_, Vec<u8>>(
            "select compressed_data from attachments where id='saved'"
        )
        .fetch_one(pool)
        .await
        .unwrap(),
        b"abc"
    );
}

#[tokio::test]
async fn deleting_a_chat_removes_its_finished_worker_chats_but_not_live_ones() {
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,1,1)").execute(pool).await.unwrap();
    let identity = store.identity();
    let token = identity.issue_session("owner", 1).await.unwrap();
    let owner = identity
        .authenticate(&token.token, 2)
        .await
        .unwrap()
        .unwrap();
    let parent = store.create_chat("Parent").await.unwrap();
    let worker = store.create_chat("Memory agent").await.unwrap();
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('root',$1,'{}','completed','completed')").bind(parent).execute(pool).await.unwrap();
    sqlx::query("insert into agent_runs(id,chat_id,parent_run_id,request_json,status,lifecycle_status) values('worker',$1,'root','{}','running','running')").bind(worker).execute(pool).await.unwrap();
    let request = ChatEdit {
        chat_id: parent,
        expected_title: "Parent".into(),
        expected_project_id: None,
        action: ChatAction::Delete { last_message_id: 0 },
    };
    assert!(
        !apply(&store, &owner, &request).await.unwrap(),
        "a running worker prevents deletion"
    );
    sqlx::query(
        "update agent_runs set status='completed',lifecycle_status='completed' where id='worker'",
    )
    .execute(pool)
    .await
    .unwrap();
    let leaf = store.create_chat("SDK grandchild").await.unwrap();
    sqlx::query("insert into agent_runs(id,chat_id,parent_run_id,request_json,status,lifecycle_status) values('leaf',$1,'worker','{}','completed','completed')").bind(leaf).execute(pool).await.unwrap();
    sqlx::query("insert into provider_sessions(chat_id,principal_id,provider_id,account_id,model_id,compatibility,session_id,run_id,state) values($1,'owner','claude','fixture','fixture','fixture','private-leaf','leaf','ready')").bind(leaf).execute(pool).await.unwrap();
    let applied: i64 = sqlx::query_scalar("insert into messages(chat_id,role,content) values($1,'user','Worker instruction') returning id").bind(worker).fetch_one(pool).await.unwrap();
    sqlx::query("insert into worker_steering(run_id,sequence,operation_id,message,principal_id,received_at,applied_message_id) values('worker',1,'instruction','Worker instruction','owner',1,$1)").bind(applied).execute(pool).await.unwrap();
    let task_chat = store.create_chat("Independent task").await.unwrap();
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('independent',$1,'{}','completed','completed')").bind(task_chat).execute(pool).await.unwrap();
    let task: i64 =
        sqlx::query_scalar("insert into tasks(title) values('Independent') returning id")
            .fetch_one(pool)
            .await
            .unwrap();
    sqlx::query("insert into task_executions(task_id,chat_id,principal_id,operation_id,intent_hash,objective,criteria_json,caller_chat_id,run_id,limits_json,model_limit,tool_limit,worker_limit,deadline) values($1,$2,'owner','independent','hash','Independent','[]',$3,'independent','{}',1,1,1,9999999999)").bind(task).bind(task_chat).bind(parent).execute(pool).await.unwrap();
    assert!(apply(&store, &owner, &request).await.unwrap());
    let caller: Option<i64> =
        sqlx::query_scalar("select caller_chat_id from task_executions where task_id=$1")
            .bind(task)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(caller, None);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from chats where id=$1")
            .bind(task_chat)
            .fetch_one(pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from worker_steering")
            .fetch_one(pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from chats where id=$1")
            .bind(leaf)
            .fetch_one(pool)
            .await
            .unwrap(),
        0
    );
    let left: i64 = sqlx::query_scalar("select count(*) from chats where id in ($1,$2)")
        .bind(parent)
        .bind(worker)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "the worker chat goes with its parent");
}
