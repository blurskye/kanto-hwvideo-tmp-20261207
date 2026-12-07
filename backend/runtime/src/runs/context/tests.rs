use super::*;
use crate::storage::db::queries::conversations::load_chat;
use crate::storage::db::test_support::TestDirectory;

async fn fixture_database() -> Database {
    fixture_database_at("sqlite::memory:").await
}

async fn fixture_database_at(url: &str) -> Database {
    let database = Database::connect(url).await.unwrap();
    crate::storage::db::migrations::canonical::migrate(&database)
        .await
        .unwrap();
    database
}

fn test_blobs(data_dir: &std::path::Path) -> BlobStore {
    BlobStore::new(data_dir.join("blobs")).unwrap()
}

async fn transcript(
    database: &Database,
    data_dir: &std::path::Path,
    request: &AdmittedRunRequest,
    context: String,
) -> anyhow::Result<Vec<ChatMessage>> {
    let blobs = test_blobs(data_dir);
    super::transcript(database, data_dir, &blobs, request, context)
        .await
        .map(|(messages, _)| messages)
}

#[test]
fn empty_project_skill_capture_survives_run_snapshot_reload() {
    let request = AdmittedRunRequest::decode_stored_snapshot(
        r#"{"prompt":"fixture","execution_principal":"owner","project_context":{"text":"","files":[],"skill_folders":[]}}"#,
    )
    .unwrap();
    let saved = request.encode_snapshot().unwrap();
    let reloaded = AdmittedRunRequest::decode_stored_snapshot(&saved).unwrap();
    assert_eq!(
        reloaded.project_context, request.project_context,
        "file publication must see the same instruction capture after reload",
    );
}

#[tokio::test]
async fn compact_tool_acknowledgments_survive_reload_and_harness_rebuild() {
    let database = fixture_database().await;
    let data_dir = TestDirectory::new();
    let chat = crate::storage::db::queries::conversations::create_chat(
        &database,
        "Compact acknowledgment replay",
    )
    .await
    .unwrap();
    let request: AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"chat_id":chat,"prompt":"fixture","instructions":"Stable rules"}),
    )
    .unwrap();
    let ack = "Todo list saved: 1 of 2 done.";
    let mut message = ChatMessage::text(ChatRole::Tool, ack);
    message.tool_call_id = Some("milestone".into());
    message.tool_name = Some("todo_write".into());
    let full = "Full todo list for public inspection only".repeat(100);
    save_message(
        &database,
        &StoredMessage {
            steered: false,
            bot_id: None,
            attachments: Vec::new(),
            id: 0,
            chat_id: chat,
            role: "tool".into(),
            content: full.clone(),
            tool_name: Some("todo_write".into()),
            tool_title: None,
            tool_target: None,
            tool_success: Some(true),
            tool_presentation_json: None,
            provider_payload_json: Some(serde_json::to_string(&message).unwrap()),
        },
    )
    .await
    .unwrap();
    crate::runs::coordinator::persist_message(
        &database,
        chat,
        "error",
        "PUBLIC-PROVIDER-ERROR",
        None,
    )
    .await
    .unwrap();
    for _ in 0..2 {
        let messages = transcript(
            &database,
            &data_dir,
            &request,
            "Stable runtime context".into(),
        )
        .await
        .unwrap();
        assert!(!messages
            .iter()
            .any(|m| m.content.contains("PUBLIC-PROVIDER-ERROR")));
        assert!(messages
            .iter()
            .any(|m| m.role == ChatRole::Tool && m.content == ack));
        assert!(!messages
            .iter()
            .any(|m| m.content.contains("Full todo list")));
    }
    let (messages, _) =
        super::harness_transcript(&database, &data_dir, &test_blobs(&data_dir), &request)
            .await
            .unwrap();
    assert!(messages
        .iter()
        .any(|m| m.role == ChatRole::Tool && m.content == ack));
    assert!(!messages
        .iter()
        .any(|m| m.content.contains("Full todo list")));
    assert_eq!(
        load_chat(&database, chat)
            .await
            .unwrap()
            .iter()
            .find(|m| m.role == "tool")
            .unwrap()
            .content,
        full
    );
}

#[tokio::test]
async fn completed_exec_reloads_as_a_pair_without_its_nested_result() {
    use crate::runs::coordinator::persist_message;
    use kanto_contracts::providers::wire::ToolCall;

    let database = fixture_database().await;
    let data_dir = TestDirectory::new();
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "Script replay")
        .await
        .unwrap();
    let request: AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"chat_id":chat,"prompt":"Continue","instructions":"Stable rules"}),
    )
    .unwrap();
    let mut assistant = ChatMessage::text(ChatRole::Assistant, "");
    assistant.tool_calls.push(ToolCall {
        id: "script-call".into(),
        name: "exec".into(),
        arguments: serde_json::json!({}),
    });
    persist_message(&database, chat, "assistant", "", Some(&assistant))
        .await
        .unwrap();
    let nested_output = "Full output of a nested read";
    let presentation = ToolPresentation {
        parent_call_id: Some("script-call".into()),
        ..Default::default()
    };
    save_message(
        &database,
        &StoredMessage {
            id: 0,
            chat_id: chat,
            role: "tool".into(),
            content: nested_output.into(),
            tool_name: Some("file_read".into()),
            tool_title: None,
            tool_target: None,
            tool_success: Some(true),
            provider_payload_json: None,
            tool_presentation_json: Some(serde_json::to_string(&presentation).unwrap()),
            steered: false,
            bot_id: None,
            attachments: vec![],
        },
    )
    .await
    .unwrap();
    let mut result = ChatMessage::text(ChatRole::Tool, "Script succeeded");
    result.tool_call_id = Some("script-call".into());
    result.tool_name = Some("exec".into());
    persist_message(&database, chat, "tool", &result.content, Some(&result))
        .await
        .unwrap();
    let next = ChatMessage::text(ChatRole::User, request.prompt.clone());
    persist_message(&database, chat, "user", &next.content, None)
        .await
        .unwrap();

    let blobs = test_blobs(&data_dir);
    let messages = preview(&database, &data_dir, &blobs, &request)
        .await
        .unwrap();
    let exchange = [assistant, result, next];
    assert!(messages
        .windows(exchange.len())
        .any(|messages| messages == exchange.as_slice()));
    assert!(!messages.iter().any(|m| m.content.contains(nested_output)));
    assert!(load_chat(&database, chat)
        .await
        .unwrap()
        .iter()
        .any(|row| row.content == nested_output));
}

#[tokio::test]
async fn inspection_records_do_not_enter_the_prefix_and_upgraded_captures_keep_original_anchors() {
    let database = fixture_database().await;
    let data_dir = TestDirectory::new();
    let chat =
        crate::storage::db::queries::conversations::create_chat(&database, "Prefix and anchors")
            .await
            .unwrap();
    let request: AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"chat_id":chat,"prompt":"fixture","instructions":"Stable rules"}),
    )
    .unwrap();
    let mut row = StoredMessage {
        steered: false,
        bot_id: None,
        attachments: Vec::new(),
        id: 0,
        chat_id: chat,
        role: "user".into(),
        content: "first task".into(),
        tool_name: None,
        tool_title: None,
        tool_target: None,
        tool_success: None,
        tool_presentation_json: None,
        provider_payload_json: None,
    };
    let first_user = save_message(&database, &row).await.unwrap();
    let first = transcript(&database, &data_dir, &request, "Stable runtime data".into())
        .await
        .unwrap();
    for _ in 0..2 {
        record(
            &database,
            chat,
            "Tool definitions",
            "tools",
            "same definitions",
        )
        .await
        .unwrap();
    }
    assert_eq!(
        transcript(&database, &data_dir, &request, "Stable runtime data".into())
            .await
            .unwrap(),
        first
    );
    row.role = "assistant".into();
    row.content = "first answer".into();
    let _assistant = save_message(&database, &row).await.unwrap();
    row.role = "user".into();
    row.content = "second task".into();
    let second_user = save_message(&database, &row).await.unwrap();
    let second = transcript(&database, &data_dir, &request, "Stable runtime data".into())
        .await
        .unwrap();
    assert_eq!(&second[..first.len()], first.as_slice());
    assert_eq!(second.len(), first.len() + 2);
    // Simulate a pre-inspection fixture without modifying its execution rows.
    if let Some(pool) = database.sqlite_pool() {
        sqlx::query("delete from messages where chat_id=$1 and role='runtime_injection'")
            .bind(chat)
            .execute(pool)
            .await
            .unwrap();
    }
    assert_eq!(
        transcript(&database, &data_dir, &request, "Stable runtime data".into())
            .await
            .unwrap(),
        second
    );
    let rows = load_chat(&database, chat).await.unwrap();
    let replay = rows
        .iter()
        .find(|row| row.tool_title.as_deref() == Some("Runtime context · replayed data"))
        .unwrap();
    assert!(replay.id > second_user);
    let position: serde_json::Value =
        serde_json::from_str(replay.tool_presentation_json.as_deref().unwrap()).unwrap();
    assert_eq!(position["after_message"], first_user);
    checkpoint(
        &database,
        &request,
        "Earlier work",
        &second,
        "",
        &[],
        u64::MAX,
    )
    .await
    .unwrap();
    let rows = load_chat(&database, chat).await.unwrap();
    let summary = rows
        .iter()
        .find(|row| row.tool_title.as_deref() == Some("Compaction · Harness"))
        .unwrap();
    let position: serde_json::Value =
        serde_json::from_str(summary.tool_presentation_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        position["after_message"], second_user,
        "the compaction event follows the current human boundary"
    );
}

#[tokio::test]
async fn baseline_and_updates_survive_reload_without_rewriting_the_prefix() {
    let database = fixture_database().await;
    let data_dir = TestDirectory::new();
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "cache fixture")
        .await
        .unwrap();
    let mut request: AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"chat_id":chat,"prompt":"fixture","instructions":"Initial rules"}),
    )
    .unwrap();
    let first = transcript(&database, &data_dir, &request, "Ledger revision 1".into())
        .await
        .unwrap();
    assert_eq!(first[0].role, ChatRole::System);
    assert_eq!(
        transcript(&database, &data_dir, &request, "Ledger revision 1".into())
            .await
            .unwrap(),
        first
    );
    let second = transcript(&database, &data_dir, &request, "Ledger revision 2".into())
        .await
        .unwrap();
    assert_eq!(&second[..first.len()], first.as_slice());
    assert_eq!(second.last().unwrap().role, ChatRole::User);
    request.instructions = Some("Changed rules".into());
    let third = transcript(&database, &data_dir, &request, String::new())
        .await
        .unwrap();
    assert_eq!(&third[..second.len()], second.as_slice());
    assert_eq!(third[second.len()].role, ChatRole::SystemUpdate);
    assert!(third
        .last()
        .unwrap()
        .content
        .contains("No additional context"));
    assert_eq!(
        transcript(&database, &data_dir, &request, String::new())
            .await
            .unwrap(),
        third
    );
    assert_eq!(
        load_chat(&database, chat)
            .await
            .unwrap()
            .iter()
            .filter(|row| row.role == ROLE)
            .count(),
        3
    );
    let other = crate::storage::db::queries::conversations::create_chat(&database, "other")
        .await
        .unwrap();
    request.chat_id = other;
    assert_eq!(
        transcript(&database, &data_dir, &request, "Other context".into())
            .await
            .unwrap()[0]
            .content,
        "Changed rules"
    );
}

#[tokio::test]
async fn mode_changes_steer_with_a_small_update_instead_of_resending_the_prompt() {
    let database = fixture_database().await;
    let data_dir = TestDirectory::new();
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "mode fixture")
        .await
        .unwrap();
    let mut request: AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"chat_id":chat,"prompt":"fixture","instructions":"Stable rules"}),
    )
    .unwrap();
    let build = transcript(&database, &data_dir, &request, "Ledger revision 1".into())
        .await
        .unwrap();
    assert_eq!(build[0].role, ChatRole::System);
    assert!(!build
        .iter()
        .any(|message| message.role == ChatRole::SystemUpdate));
    request.mode = AgentRunMode::Plan;
    let plan = transcript(&database, &data_dir, &request, "Ledger revision 1".into())
        .await
        .unwrap();
    assert_eq!(&plan[..build.len()], build.as_slice());
    let steering = plan.last().unwrap();
    assert_eq!(steering.role, ChatRole::SystemUpdate);
    assert!(steering.injected);
    assert!(steering.content.contains("propose_plan"));
    assert!(!steering.content.contains("Stable rules"));
    request.mode = AgentRunMode::Build;
    let resumed = transcript(&database, &data_dir, &request, "Ledger revision 1".into())
        .await
        .unwrap();
    assert_eq!(resumed.last().unwrap().role, ChatRole::SystemUpdate);
    assert!(resumed
        .last()
        .unwrap()
        .content
        .contains("Planning mode has ended"));
}

#[tokio::test]
async fn harness_checkpoint_keeps_references_and_bounds_completed_tool_batches() {
    use kanto_contracts::providers::wire::{ChatContentPart, ToolCall};
    let database = fixture_database().await;
    let data_dir = TestDirectory::new();
    let chat =
        crate::storage::db::queries::conversations::create_chat(&database, "image compaction")
            .await
            .unwrap();
    let request: AdmittedRunRequest = serde_json::from_value(serde_json::json!({
        "chat_id":chat,"prompt":"fixture","instructions":"Rules"
    }))
    .unwrap();
    let mut messages = transcript(&database, &data_dir, &request, "Context".into())
        .await
        .unwrap();
    let human = ChatMessage::text(ChatRole::User, "Keep EXACT-CONSTRAINT-735 verbatim");
    crate::runs::coordinator::persist_message(&database, chat, "user", &human.content, None)
        .await
        .unwrap();
    messages.push(human);
    let mut image = ChatMessage::text(ChatRole::User, "Uploaded files:\nimage-id");
    image.injected = true;
    image.content_parts.push(ChatContentPart::ImageUrl {
        url: "attachment://image-id".into(),
    });
    crate::runs::coordinator::persist_message(
        &database,
        chat,
        "provider_context",
        "",
        Some(&image),
    )
    .await
    .unwrap();
    image.content_parts = vec![ChatContentPart::Image {
        media_type: "image/png".into(),
        data: "A".repeat(10 * 1024 * 1024),
    }];
    messages.push(image);
    for index in 0..8 {
        let mut call = ChatMessage::text(ChatRole::Assistant, format!("batch {index}"));
        call.tool_calls.push(ToolCall {
            id: index.to_string(),
            name: "file_read".into(),
            arguments: serde_json::json!({"path":"data.txt"}),
        });
        messages.push(call);
        let mut result = ChatMessage::text(ChatRole::Tool, format!("result {index}"));
        result.tool_call_id = Some(index.to_string());
        result.tool_name = Some("file_read".into());
        messages.push(result);
    }
    let next = checkpoint(
        &database,
        &request,
        "Completed older batches",
        &messages,
        "",
        &[],
        u64::MAX,
    )
    .await
    .unwrap();
    assert!(next
        .iter()
        .any(|m| m.content == "Keep EXACT-CONSTRAINT-735 verbatim"));
    assert!(!next.iter().any(|m| m.content == "batch 0"));
    assert!(next.iter().any(|m| m.content == "batch 6"));
    assert!(next.iter().any(|m| m.content == "result 7"));
    let rows = load_chat(&database, chat).await.unwrap();
    let raw = rows
        .iter()
        .find(|row| row.role == COMPACTION_ROLE)
        .unwrap()
        .provider_payload_json
        .as_ref()
        .unwrap();
    assert!(raw.len() < 16 * 1024);
    assert!(raw.contains("attachment://image-id"));
    // A later admission without that image must not replay its bytes.
    let replay = transcript(&database, &data_dir, &request, "Context".into())
        .await
        .unwrap();
    assert!(replay
        .iter()
        .any(|m| m.content == "Keep EXACT-CONSTRAINT-735 verbatim"));
    // The reference keeps its place as the placeholder, without the bytes.
    assert!(replay.iter().flat_map(|m| &m.content_parts).all(|part| {
        matches!(part, ChatContentPart::Text { text } if text == super::IMAGE_OMITTED)
    }));
    assert_eq!(
        replay.iter().filter(|m| m.role == ChatRole::Tool).count(),
        2
    );
}

#[tokio::test]
async fn compaction_is_a_replay_checkpoint_not_a_destructive_history_rewrite() {
    let database = fixture_database().await;
    let data_dir = TestDirectory::new();
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "compaction")
        .await
        .unwrap();
    let request: AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"chat_id":chat,"prompt":"fixture","instructions":"Rules"}),
    )
    .unwrap();
    let mut messages = transcript(&database, &data_dir, &request, "Context".into())
        .await
        .unwrap();
    messages.push(ChatMessage::text(ChatRole::User, "Latest task"));
    messages.push(ChatMessage::text(ChatRole::Assistant, "Recent answer"));
    let mut tail = ChatMessage::text(ChatRole::User, "Periodic tail");
    tail.injected = true;
    messages.push(tail);
    assert!(usage_is_current(&database, chat).await.unwrap());
    let next = checkpoint(
        &database,
        &request,
        "Earlier task summary",
        &messages,
        "",
        &[],
        u64::MAX,
    )
    .await
    .unwrap();
    assert_eq!(&next[next.len() - 3..], &messages[messages.len() - 3..]);
    assert!(next.iter().any(|message| message.content == "Latest task"));
    assert_eq!(
        transcript(&database, &data_dir, &request, "Context".into())
            .await
            .unwrap(),
        next
    );
    assert_eq!(
        load_chat(&database, chat)
            .await
            .unwrap()
            .iter()
            .filter(|row| matches!(row.role.as_str(), ROLE | COMPACTION_ROLE))
            .count(),
        2
    );
    assert!(!usage_is_current(&database, chat).await.unwrap());
    let changed = transcript(&database, &data_dir, &request, "Changed context".into())
        .await
        .unwrap();
    assert_eq!(&changed[..next.len()], next.as_slice());
}

#[tokio::test]
async fn another_bots_checkpoint_does_not_hide_canonical_replies() {
    let database = fixture_database().await;
    let data_dir = TestDirectory::new();
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "Group chat")
        .await
        .unwrap();
    let mut request: AdmittedRunRequest = serde_json::from_value(serde_json::json!({
        "chat_id": chat, "prompt": "fixture", "instructions": "Rules", "bot_id": "first"
    }))
    .unwrap();
    sqlx::query("insert into messages(chat_id,role,content,bot_id) values($1,'assistant','Public reply','first')")
        .bind(chat)
        .execute(database.sqlite_pool().unwrap())
        .await
        .unwrap();
    let messages = transcript(&database, &data_dir, &request, String::new())
        .await
        .unwrap();
    checkpoint(
        &database,
        &request,
        "Private summary",
        &messages,
        "",
        &[],
        u64::MAX,
    )
    .await
    .unwrap();
    request.bot_id = Some("second".into());
    let replay = transcript(&database, &data_dir, &request, String::new())
        .await
        .unwrap();
    assert!(replay.iter().any(|m| m.role == ChatRole::User
        && m.injected
        && m.content.contains("another bot in this chat")
        && m.content.contains("Public reply")));
    assert!(!replay.iter().any(|m| m.content.contains("Private summary")));
}

#[tokio::test]
async fn compacted_context_loads_the_checkpoint_without_rehydrating_the_archive() {
    let database = fixture_database().await;
    let data_dir = TestDirectory::new();
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "long chat")
        .await
        .unwrap();
    let request: AdmittedRunRequest = serde_json::from_value(serde_json::json!({
        "chat_id":chat,"prompt":"fixture","instructions":"Rules"
    }))
    .unwrap();
    let initial = transcript(&database, &data_dir, &request, "Context".into())
        .await
        .unwrap();
    let pool = database.sqlite_pool().unwrap();
    for _ in 0..300 {
        sqlx::query("insert into messages(chat_id,role,content,provider_payload_json) values($1,'assistant',$2,$3)")
            .bind(chat).bind("archived".repeat(512))
            .bind(serde_json::to_string(&ChatMessage::text(ChatRole::Assistant, "archived")).unwrap())
            .execute(pool).await.unwrap();
    }
    let expected = checkpoint(
        &database,
        &request,
        "Earlier history",
        &initial,
        "",
        &[],
        u64::MAX,
    )
    .await
    .unwrap();
    let (rows, _, _) =
        crate::storage::db::queries::conversations::load_context(&database, chat, None, false)
            .await
            .unwrap();
    assert_eq!(
        rows.iter()
            .filter(|row| row.role == COMPACTION_ROLE)
            .count(),
        1
    );
    assert!(
        rows.len() < 5,
        "the compacted prefix was loaded: {} rows",
        rows.len()
    );
    // Further checkpoints and harness rebuilding need only current metadata.
    let rebuilt = harness_transcript(&database, &data_dir, &test_blobs(&data_dir), &request)
        .await
        .unwrap()
        .0;
    let next = checkpoint(
        &database,
        &request,
        "Second summary",
        &rebuilt,
        "",
        &[],
        u64::MAX,
    )
    .await
    .unwrap();
    let native = native_checkpoint(&database, &request, next.clone())
        .await
        .unwrap();
    assert_eq!(native, next);
    // Superseded provider bytes need not be decoded or attachments hydrated.
    sqlx::query("update messages set provider_payload_json='archived provider bytes' where chat_id=$1 and role='assistant'")
        .bind(chat).execute(pool).await.unwrap();
    assert_eq!(
        transcript(&database, &data_dir, &request, "Context".into())
            .await
            .unwrap(),
        next
    );
    assert!(!expected.is_empty());
    assert_eq!(
        load_chat(&database, chat)
            .await
            .unwrap()
            .iter()
            .filter(|row| row.role == "assistant")
            .count(),
        300
    );
}

#[tokio::test]
async fn compaction_reasoning_survives_reload_beyond_the_preview_and_inspection_limits() {
    use kanto_contracts::inspection::InspectionRequest;

    let data_dir = TestDirectory::new();
    let url = format!("sqlite://{}", data_dir.join("context.sqlite3").display());
    let database = fixture_database_at(&url).await;
    let chat = crate::storage::db::queries::conversations::create_chat(&database, "reasoning")
        .await
        .unwrap();
    let other = crate::storage::db::queries::conversations::create_chat(&database, "other")
        .await
        .unwrap();
    let request: AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"chat_id":chat,"prompt":"fixture","instructions":"Rules"}),
    )
    .unwrap();
    let messages = transcript(&database, &data_dir, &request, "Context".into())
        .await
        .unwrap();
    let thinking = format!(
        " \nREASONING-FIRST \"quoted\"\0{}{}\nREASONING-FINAL\t ",
        "界".repeat(200_000),
        "a".repeat(512 * 1024),
    );
    assert!(thinking.len() > 512 * 1024);
    assert!(thinking.chars().count() > 512 * 1024);
    let next = checkpoint(
        &database,
        &request,
        &"continuation ".repeat(50_000),
        &messages,
        &thinking,
        &[],
        u64::MAX,
    )
    .await
    .unwrap();
    database.sqlite_pool().unwrap().close().await;
    drop(database);

    let database = Database::connect(&url).await.unwrap();
    let rows = load_chat(&database, chat).await.unwrap();
    let checkpoint_row = rows.iter().find(|row| row.role == COMPACTION_ROLE).unwrap();
    assert_eq!(checkpoint_row.content, thinking);
    assert!(!checkpoint_row
        .provider_payload_json
        .as_ref()
        .unwrap()
        .contains("REASONING-FIRST"));
    let marker = rows
        .iter()
        .find(|row| row.tool_title.as_deref() == Some("Compaction · Harness"))
        .unwrap();
    assert!(marker.content.starts_with("DISPLAY TRUNCATED"));
    assert!(marker.content.len() <= 512 * 1024);
    assert!(!marker.content.contains("REASONING-FIRST"));
    assert_eq!(
        transcript(&database, &data_dir, &request, "Context".into())
            .await
            .unwrap(),
        next,
        "full inspection reasoning must never enter reloaded model input"
    );

    let mut inspected = String::new();
    let mut offset = 0;
    loop {
        let page = crate::conversations::inspection::page(
            &database,
            &InspectionRequest {
                chat_id: chat,
                message_id: Some(marker.id),
                offset,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(page.injections.len(), 1);
        let entry = &page.injections[0];
        let chars = entry.text.chars().count();
        assert!((1..=4096).contains(&chars));
        inspected.push_str(&entry.text);
        offset += chars as u32;
        if u64::from(offset) == entry.total_chars {
            break;
        }
        assert!(u64::from(offset) < entry.total_chars);
    }
    let (reasoning_json, preview) = inspected.split_once("\n\n").unwrap();
    let reasoning: serde_json::Value = serde_json::from_str(reasoning_json).unwrap();
    assert_eq!(reasoning["thinking"].as_str().unwrap(), thinking);
    assert_eq!(preview, marker.content);
    assert!(crate::conversations::inspection::page(
        &database,
        &InspectionRequest {
            chat_id: other,
            message_id: Some(marker.id),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .injections
    .is_empty());
    database.sqlite_pool().unwrap().close().await;
}

#[tokio::test]
async fn native_checkpoint_survives_reload_and_harness_switch_rebuilds_audit_history() {
    let database = fixture_database().await;
    let data_dir = TestDirectory::new();
    let chat =
        crate::storage::db::queries::conversations::create_chat(&database, "native checkpoint")
            .await
            .unwrap();
    let mut request: AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"chat_id":chat,"prompt":"fixture","instructions":"Rules"}),
    )
    .unwrap();
    let mut configuration = kanto_contracts::configuration::Configuration::default();
    configuration.preferences.model_rules.all.compaction = Some(CompactionMode::Provider);
    request.configuration = Some(Box::new(configuration));
    save_message(
        &database,
        &StoredMessage {
            steered: false,
            bot_id: None,
            attachments: Vec::new(),
            id: 0,
            chat_id: chat,
            role: "user".into(),
            content: "Original human task".into(),
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            provider_payload_json: None,
            tool_presentation_json: None,
        },
    )
    .await
    .unwrap();
    let before = transcript(&database, &data_dir, &request, "Context".into())
        .await
        .unwrap();
    let native = crate::providers::NativeReplay {
        checkpoint: Some(vec![crate::providers::CompactionPart::Text {
            role: "user".into(),
            text: "Original human task".into(),
        }]),
        scope: "frozen-scope".into(),
        model_id: "model".into(),
        endpoint: "https://provider.test/responses".into(),
        protocol: crate::providers::ModelProtocol::OpenAiResponses,
        items: vec![serde_json::json!({"vendor_checkpoint":"PRIVATE-CHECKPOINT"})],
    };
    let mut window = ChatMessage::text(ChatRole::Assistant, "");
    window.injected = true;
    window.native = Some(native.clone());
    let continuation = vec![before[0].clone(), window];
    let count = load_chat(&database, chat).await.unwrap().len();
    assert!(native_checkpoint(&database, &request, vec![])
        .await
        .is_err());
    assert_eq!(load_chat(&database, chat).await.unwrap().len(), count);
    let next = native_checkpoint(&database, &request, continuation)
        .await
        .unwrap();
    assert_eq!(next.len(), 2);
    assert_eq!(next[1].native.as_ref().unwrap(), &native);
    assert_eq!(
        transcript(&database, &data_dir, &request, "Context".into())
            .await
            .unwrap(),
        next
    );
    let rows = load_chat(&database, chat).await.unwrap();
    assert_eq!(rows.iter().filter(|row| row.role == "user").count(), 1);
    let display = rows
        .iter()
        .find(|row| row.tool_title.as_deref() == Some("Compaction · Native"))
        .unwrap();
    assert!(display.content.contains("Original human task"));
    assert!(!display.content.contains("PRIVATE-CHECKPOINT"));
    let mut legacy = rows
        .iter()
        .find(|r| r.role == COMPACTION_ROLE)
        .unwrap()
        .clone();
    let mut raw: serde_json::Value =
        serde_json::from_str(legacy.provider_payload_json.as_deref().unwrap()).unwrap();
    for message in raw["messages"].as_array_mut().unwrap() {
        if let Some(native) = message["native"].as_object_mut() {
            native.remove("checkpoint");
        }
    }
    legacy.id = 0;
    legacy.provider_payload_json = Some(raw.to_string());
    save_message(&database, &legacy).await.unwrap();
    let legacy_replay = transcript(&database, &data_dir, &request, "Context".into())
        .await
        .unwrap();
    let saved = legacy_replay.last().unwrap().native.as_ref().unwrap();
    assert_eq!(
        saved.items, native.items,
        "Installed opaque windows must remain unchanged"
    );
    assert!(
        matches!(&saved.checkpoint.as_ref().unwrap()[0], crate::providers::CompactionPart::Omitted {description} if description.contains("Historical"))
    );
    let (automatic, restored) =
        harness_transcript(&database, &data_dir, &test_blobs(&data_dir), &request)
            .await
            .unwrap();
    assert!(restored);
    assert_eq!(automatic, before);
    assert_eq!(
        mode(&request),
        CompactionMode::Provider,
        "Fallback must not change the saved/frozen preference"
    );
    request
        .configuration
        .as_mut()
        .unwrap()
        .preferences
        .model_rules
        .all
        .compaction = Some(CompactionMode::Kanto);
    let (restored, rebuild) = super::transcript(
        &database,
        &data_dir,
        &test_blobs(&data_dir),
        &request,
        "Context".into(),
    )
    .await
    .unwrap();
    assert!(rebuild);
    assert_eq!(restored, before);
    checkpoint(
        &database,
        &request,
        "Harness summary",
        &restored,
        "",
        &[],
        u64::MAX,
    )
    .await
    .unwrap();
    let (continued, rebuild) = super::transcript(
        &database,
        &data_dir,
        &test_blobs(&data_dir),
        &request,
        "Context".into(),
    )
    .await
    .unwrap();
    assert!(!rebuild);
    assert!(continued
        .iter()
        .any(|m| m.content.contains("Harness summary")));
    assert!(continued
        .iter()
        .all(|m| { m.native.as_ref().is_none_or(|n| n.checkpoint.is_none()) }));
}

#[test]
fn stored_snapshot_decoding_accepts_older_rows_without_newer_fields() {
    let decoded = AdmittedRunRequest::decode_stored_snapshot(
        r#"{"chat_id":7,"prompt":"older fixture","execution_principal":"owner","workspace_id":"dir"}"#,
    )
    .unwrap();
    assert_eq!(decoded.chat_id(), 7);
    assert_eq!(decoded.prompt(), "older fixture");
    assert_eq!(decoded.execution_principal(), Some("owner"));
    assert_eq!(decoded.project_directory_id(), Some("dir"));
    assert_eq!(decoded.mode(), AgentRunMode::Build);
    assert!(decoded.attachment_ids().is_empty());
    assert!(
        AdmittedRunRequest::decode_stored_snapshot(r#"{"chat_id":7,"prompt":"no principal"}"#)
            .is_err()
    );
}

#[test]
fn corrupt_or_unknown_snapshots_fail_closed() {
    assert!(Snapshot::decode("{}").is_err());
    assert!(Snapshot::decode(r#"{"version":2,"instructions":"x","context":""}"#).is_err());
    assert!(Snapshot::decode(&" ".repeat(MAX_SNAPSHOT + 1)).is_err());
}
