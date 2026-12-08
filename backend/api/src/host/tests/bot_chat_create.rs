use super::*;
use serde_json::json;

#[tokio::test]
async fn create_chat_commits_the_owned_bot_or_leaves_no_chat() {
    let (_root, store, app) = app().await;
    let token = store
        .identity()
        .issue_session("owner", crate::auth::http::now().unwrap())
        .await
        .unwrap()
        .token;
    let pool = store.database.sqlite_pool().unwrap();
    sqlx::raw_sql(
        "insert into users(id,username,role,enabled,created_at,updated_at)
           values('other','other','admin',true,1,1);
         insert into bots(id,principal_id,name,icon,agent_id,created_at)
           values('owned','owner','Owned','','coding',1),('foreign','other','Foreign','','coding',1);"
    ).execute(pool).await.unwrap();

    let path = "/api/app/chat/create";
    for (id, auth, status) in [
        ("owned", None, StatusCode::UNAUTHORIZED),
        ("foreign", Some(token.as_str()), StatusCode::NOT_FOUND),
        ("missing", Some(token.as_str()), StatusCode::NOT_FOUND),
    ] {
        let response = app
            .clone()
            .oneshot(request(
                path,
                "POST",
                auth,
                &json!({"title":"Do not save","bot_id":id}).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    let count: i64 = sqlx::query_scalar("select count(*) from chats")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let response = app
        .clone()
        .oneshot(request(
            path,
            "POST",
            Some(&token),
            &json!({"title":"  Intro ","bot_id":"owned"}).to_string(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let chat: i64 =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
    let row: (String, String) = sqlx::query_as(
        "select c.title,b.bot_id from chats c join chat_bots b on b.chat_id=c.id where c.id=$1 and b.position=0"
    ).bind(chat).fetch_one(pool).await.unwrap();
    assert_eq!(row, ("Intro".into(), "owned".into()));

    let response = app
        .oneshot(request(
            path,
            "POST",
            Some(&token),
            r#"{"title":"Ordinary"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}
