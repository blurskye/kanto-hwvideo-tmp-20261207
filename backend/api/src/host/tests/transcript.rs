use super::*;
use kanto_contracts::conversations::transcript::{
    ContentPage, ContentRequest, TranscriptPage, TranscriptRequest, CONTENT_CHARS,
    PROMPT_REMINDER_ROLE,
};
use serde_json::json;

#[tokio::test]
async fn transcript_returns_message_time_and_pages_the_stored_reminder_body() {
    let (_root, store, app) = app().await;
    let token = store
        .identity()
        .issue_session("owner", crate::auth::http::now().unwrap())
        .await
        .unwrap()
        .token;
    let chat_id = store.create_chat("Reminder").await.unwrap();
    let other_chat_id = store.create_chat("Another chat").await.unwrap();
    let body = "Remember this 🌱\n".repeat(300);
    let message_id = sqlx::query_scalar::<_, i64>(
        "insert into messages(chat_id,role,content,created_at,reminder_prompt_names) values($1,$2,$3,'2024-01-01 00:00:00',$4) returning id",
    )
    .bind(chat_id)
    .bind(PROMPT_REMINDER_ROLE)
    .bind(&body)
    .bind(r#"["Status check","Review next steps"]"#)
    .fetch_one(store.database.sqlite_pool().unwrap())
    .await
    .unwrap();

    let payload = json!({"request": TranscriptRequest {
        chat_id, before: None, through: message_id, limit: 1,
    }})
    .to_string();
    let response = app
        .clone()
        .oneshot(request(
            "/api/conversations/transcript",
            "POST",
            Some(&token),
            &payload,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let page: TranscriptPage =
        serde_json::from_slice(&to_bytes(response.into_body(), 32_768).await.unwrap()).unwrap();
    let [entry] = page.entries.as_slice() else {
        panic!("expected one transcript message");
    };
    let split = CONTENT_CHARS as usize;
    assert_eq!(entry.message.id, message_id);
    assert_eq!(entry.message.created_at, Some(1_704_067_200));
    assert_eq!(entry.message.role, PROMPT_REMINDER_ROLE);
    assert_eq!(
        entry.message.reminder_prompt_names,
        ["Status check", "Review next steps"]
    );
    assert_eq!(entry.message.tool_presentation_json, None);
    assert_eq!(
        entry.message.content,
        body.chars().take(split).collect::<String>()
    );
    assert_eq!(entry.content_chars, body.chars().count() as u64);

    let path = "/api/conversations/content";
    for (requested_chat, auth, status) in [
        (chat_id, None, StatusCode::UNAUTHORIZED),
        (other_chat_id, Some(token.as_str()), StatusCode::NOT_FOUND),
        (chat_id, Some(token.as_str()), StatusCode::OK),
    ] {
        let payload = json!({"request": ContentRequest {
            chat_id: requested_chat, message_id, offset: CONTENT_CHARS,
        }})
        .to_string();
        let response = app
            .clone()
            .oneshot(request(path, "POST", auth, &payload))
            .await
            .unwrap();
        assert_eq!(response.status(), status);
        if status == StatusCode::OK {
            let rest: ContentPage =
                serde_json::from_slice(&to_bytes(response.into_body(), 32_768).await.unwrap())
                    .unwrap();
            assert_eq!(rest.total_chars, entry.content_chars);
            assert_eq!(rest.text, body.chars().skip(split).collect::<String>());
        }
    }
}
