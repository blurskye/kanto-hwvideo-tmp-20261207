//! The registered HTTP route, with real authentication and disposable storage.
use dioxus::server::axum::{
    body::{to_bytes, Body},
    http::Request,
};
use kanto_contracts::runs::questions::{PendingQuestion, QuestionStatus};
use kanto_runtime::{resources::RuntimeResources, storage::installed::DurableStore};
use serde_json::json;
use tower::ServiceExt;

#[tokio::test]
async fn questions_http_answer_once_only_by_chat_owner() {
    let root = std::env::temp_dir().join(format!("kanto-question-api-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let store = DurableStore::connect(&format!(
        "sqlite://{}",
        root.join("fixture.sqlite3").display()
    ))
    .await
    .unwrap();
    store.migrate().await.unwrap();
    let identity = store.identity();
    identity
        .create_initial_admin("owner", "owner", "fixture-hash", 0)
        .await
        .unwrap();
    let pool = store.database.sqlite_pool().unwrap();
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','admin',true,0,0)").execute(pool).await.unwrap();
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let owner = identity.issue_session("owner", now).await.unwrap().token;
    let other = identity.issue_session("other", now).await.unwrap().token;
    let chat = store.create_chat("Question fixture").await.unwrap();
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('question-run',$1,$2,'running','running')")
        .bind(chat).bind(json!({"execution_principal":"owner","chat_id":chat,"prompt":"Question fixture"}).to_string()).execute(pool).await.unwrap();
    let questions =
        json!([{"question":"Which color?", "options":[{"label":"Red"},{"label":"Blue"}]}]);
    sqlx::query("insert into pending_questions(id,chat_id,run_id,tool_call_id,questions_json,created_at,status) values('question-id',$1,'question-run','call',$2,$3,'pending')")
        .bind(chat).bind(questions.to_string()).bind(now).execute(pool).await.unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
    let security =
        crate::auth::http::HttpState::new(&store, root.clone(), "http://localhost").unwrap();
    let app = crate::host::router(crate::host::headless_frontend(), resources, security);
    let request = |token: &str, answers: serde_json::Value| {
        Request::builder()
            .method("POST")
            .uri("/api/agent/run/question/answer")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(
                json!({"question_id":"question-id", "answers":answers}).to_string(),
            ))
            .unwrap()
    };
    let answer = json!([["Green"]]);
    assert!(!app
        .clone()
        .oneshot(request(&other, answer.clone()))
        .await
        .unwrap()
        .status()
        .is_success());
    assert!(!app
        .clone()
        .oneshot(request(&owner, json!([])))
        .await
        .unwrap()
        .status()
        .is_success());
    let response = app
        .clone()
        .oneshot(request(&owner, answer.clone()))
        .await
        .unwrap();
    assert!(response.status().is_success(), "{:?}", response.status());
    let stored: PendingQuestion =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(stored.status, QuestionStatus::Answered);
    assert_eq!(stored.answers, Some(vec![vec!["Green".into()]]));
    let replay = app.clone().oneshot(request(&owner, answer)).await.unwrap();
    assert!(replay.status().is_success(), "{:?}", replay.status());
    let replay: PendingQuestion =
        serde_json::from_slice(&to_bytes(replay.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(replay, stored);
    assert_eq!(
        app.oneshot(request(&owner, json!([["Red"]])))
            .await
            .unwrap()
            .status(),
        axum::http::StatusCode::CONFLICT
    );
    let events = kanto_runtime::runs::events::events_after(&store.database, "question-run", 0)
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    assert!(
        matches!(&events[0].1, kanto_contracts::runs::AgentEvent::QuestionUpdated { question } if question == &stored)
    );
    store.database.sqlite_pool().unwrap().close().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn bots_asks_http_only_the_owner_can_answer_and_first_answer_wins() {
    let root = std::env::temp_dir().join(format!("kanto-bot-ask-api-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let store = DurableStore::connect_at("sqlite::memory:", &root)
        .await
        .unwrap();
    let identity = store.identity();
    identity
        .create_initial_admin("owner", "owner", "fixture-hash", 0)
        .await
        .unwrap();
    let pool = store.database.sqlite_pool().unwrap();
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','admin',true,0,0)").execute(pool).await.unwrap();
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let owner = identity.issue_session("owner", now).await.unwrap().token;
    let other = identity.issue_session("other", now).await.unwrap().token;
    let chat = store.create_chat("Bot ask fixture").await.unwrap();
    sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,created_at) values('bot','owner','Bot','','agent',0)").execute(pool).await.unwrap();
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('bot-run',$1,$2,'running','running')")
        .bind(chat).bind(json!({"execution_principal":"owner","bot_id":"bot"}).to_string()).execute(pool).await.unwrap();
    sqlx::query("insert into bot_asks(id,run_id,bot_id,chat_id,scope,action,created_at) values('ask','bot-run','bot',$1,'commands','run a command',$2)")
        .bind(chat).bind(now).execute(pool).await.unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
    let security =
        crate::auth::http::HttpState::new(&store, root.clone(), "http://localhost").unwrap();
    let app = crate::host::router(crate::host::headless_frontend(), resources, security);
    for (token, allow, status) in [
        (&other, true, 403),
        (&owner, false, 200),
        (&owner, false, 200),
        (&owner, true, 409),
    ] {
        let request = Request::builder()
            .method("POST")
            .uri("/api/bots/asks/ask")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(json!({"allow": allow}).to_string()))
            .unwrap();
        assert_eq!(
            app.clone()
                .oneshot(request)
                .await
                .unwrap()
                .status()
                .as_u16(),
            status
        );
    }
    let answer: String = sqlx::query_scalar("select answer from bot_asks where id='ask'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(answer, "denied_by_you");
    drop(app);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
