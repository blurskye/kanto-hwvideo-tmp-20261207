use crate::conversations::forks::fork_chat;
use crate::conversations::goals::{create_chat_goal, save_chat_goal};
use crate::conversations::service::{set_chat_project_id, update_chat_title};
use crate::conversations::StoredMessage;
use crate::storage::db::queries::conversations::chat_project_id;
use crate::storage::db::queries::conversations::*;
use crate::storage::db::{
    test_support::{owner_caller, TestDirectory},
    Database,
};
use kanto_contracts::conversations::sessions::ChatRuntimeSelection;
use kanto_contracts::providers::ThinkingVariant;

async fn database() -> Database {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    crate::storage::db::migrations::canonical::migrate(&database)
        .await
        .unwrap();
    database
}

fn message(chat_id: i64, role: &str, content: &str) -> StoredMessage {
    StoredMessage {
        steered: false,
        bot_id: None,
        attachments: Vec::new(),
        id: 0,
        chat_id,
        role: role.into(),
        content: content.into(),
        tool_name: None,
        tool_title: None,
        tool_target: None,
        tool_success: None,
        provider_payload_json: None,
        tool_presentation_json: None,
    }
}

#[tokio::test]
async fn chats_and_messages_round_trip_with_persisted_payloads() {
    let database = database().await;
    let chat = create_chat(&database, "  Order  ").await.unwrap();
    assert_eq!(load_chat(&database, chat).await.unwrap().len(), 0);
    let mut first = message(chat, "user", "hello");
    first.provider_payload_json = Some("{\"role\":\"user\",\"content\":\"hello\"}".into());
    let first_id = save_message(&database, &first).await.unwrap();
    let mut second = message(chat, "tool", "output");
    second.tool_name = Some("file_read".into());
    second.tool_success = Some(true);
    second.tool_presentation_json = Some("{\"version\":1,\"kind\":\"read\"}".into());
    let second_id = save_message(&database, &second).await.unwrap();
    assert!(second_id > first_id);
    let loaded = load_chat(&database, chat).await.unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(
        loaded[0].provider_payload_json.as_deref(),
        first.provider_payload_json.as_deref()
    );
    assert_eq!(
        loaded[1].tool_presentation_json.as_deref(),
        second.tool_presentation_json.as_deref()
    );
    assert_eq!(loaded[1].tool_success, Some(true));
}

#[tokio::test]
async fn sent_files_survive_empty_text_paging_reload_and_fork() {
    use kanto_contracts::{
        attachments::StoredAttachment, conversations::transcript::TranscriptRequest,
    };
    let database = database().await;
    // A second startup must not rewrite history or attempt to add the column again.
    migrate_message_attachments(&database).await.unwrap();
    let chat = create_chat(&database, "Files").await.unwrap();
    let mut sent = message(chat, "user", "");
    sent.attachments = ["image/png", "video/mp4", "application/pdf"]
        .into_iter()
        .enumerate()
        .map(|(i, kind)| StoredAttachment {
            id: format!("file-{i}"),
            name: format!("File {i}"),
            content_type: kind.into(),
            size: 123,
        })
        .collect();
    let id = save_message(&database, &sent).await.unwrap();
    save_message(&database, &message(chat, "assistant", "Response"))
        .await
        .unwrap();
    let loaded = load_chat(&database, chat).await.unwrap();
    assert_eq!(loaded[0].content, "");
    assert_eq!(loaded[0].attachments, sent.attachments);
    assert!(loaded[1].attachments.is_empty());
    let principal = crate::identity::Principal::verified("owner".into(), "admin".into());
    let request = TranscriptRequest {
        chat_id: chat,
        before: None,
        through: id,
        limit: 1,
    };
    let page = super::transcript::page(&database, &principal, &request, None)
        .await
        .unwrap();
    assert_eq!(page.entries.len(), 1);
    assert_eq!(page.entries[0].message.attachments, sent.attachments);
    assert!(page.entries[0].message.content.is_empty());
    assert!(serde_json::to_value(&page.entries[0].message)
        .unwrap()
        .get("provider_payload_json")
        .is_none());
    let root = TestDirectory::new();
    let caller = owner_caller(&database, &root).await;
    let fork = fork_chat(&caller, chat, id).await.unwrap();
    let copied = load_chat(&database, fork.id).await.unwrap();
    assert_eq!(copied.len(), 1);
    assert_eq!(copied[0].attachments, sent.attachments);
    let denied = crate::identity::Principal::verified("other".into(), "viewer".into());
    assert!(super::transcript::page(&database, &denied, &request, None)
        .await
        .is_err());
}

#[tokio::test]
async fn transcript_preserves_nul_text_and_scalar_page_boundaries() {
    use kanto_contracts::conversations::transcript::{ContentRequest, TranscriptRequest};
    let database = database().await;
    let chat = create_chat(&database, "NUL text").await.unwrap();
    let principal = crate::identity::Principal::verified("owner".into(), "admin".into());
    for text in [
        "a\0雪🙂b".to_string(),
        format!("{}\0雪🙂b", "a".repeat(4095)),
        format!("{}\0雪🙂b", "a".repeat(4096)),
    ] {
        let id = save_message(&database, &message(chat, "user", &text))
            .await
            .unwrap();
        let initial = super::transcript::page(
            &database,
            &principal,
            &TranscriptRequest {
                chat_id: chat,
                before: None,
                through: id,
                limit: 1,
            },
            None,
        )
        .await
        .unwrap();
        let entry = &initial.entries[0];
        let total = text.chars().count() as u64;
        assert_eq!(entry.content_chars, total);
        assert_eq!(
            entry.message.content,
            text.chars().take(4096).collect::<String>()
        );
        for offset in [0, 2, 4096] {
            let request = ContentRequest {
                chat_id: chat,
                message_id: id,
                offset,
            };
            let page = super::transcript::content(&database, &principal, &request)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(page.total_chars, total);
            assert_eq!(
                page.text,
                text.chars()
                    .skip(offset as usize)
                    .take(4096)
                    .collect::<String>()
            );
            assert!(page.valid_for(&request));
        }
    }
}

#[tokio::test]
async fn titles_and_project_binding_are_chat_scoped() {
    let database = database().await;
    let chat = create_chat(&database, "Original").await.unwrap();
    let other = create_chat(&database, "Other chat").await.unwrap();
    update_chat_title(&database, chat, "  Renamed  ")
        .await
        .unwrap();
    assert_eq!(
        load_chat(&database, chat).await.unwrap().len(),
        0,
        "title update must not create messages"
    );
    let chats = list_chats(&database).await.unwrap();
    assert_eq!(
        chats.iter().find(|row| row.id == chat).unwrap().title,
        "Renamed"
    );
    assert_eq!(
        chats.iter().find(|row| row.id == other).unwrap().title,
        "Other chat"
    );
    assert_eq!(chat_project_id(&database, chat).await.unwrap(), None);
    assert!(set_chat_project_id(&database, chat, Some(999))
        .await
        .is_err());
    assert!(update_chat_title(&database, 999, "Missing").await.is_err());
    assert!(set_chat_project_id(&database, 999, None).await.is_err());
}

#[tokio::test]
async fn moving_a_chat_clears_only_its_saved_worktree() {
    use crate::storage::db::queries::{projects::create_project, runs::chat_admission};

    let database = database().await;
    let first = create_project(&database, "First", None).await.unwrap();
    let second = create_project(&database, "Second", None).await.unwrap();
    let chat_id = create_chat_in_project(&database, "Chat", Some(first))
        .await
        .unwrap();
    let mut selection = ChatRuntimeSelection {
        chat_id,
        agent_id: "coding".into(),
        provider_id: "openai".into(),
        model_id: "gpt".into(),
        thinking_variant: ThinkingVariant::High,
        access_scope: None,
        model_selection: None,
        worktree: None,
    };
    let path = ".kanto/worktrees/coding";
    let mut tx = database.write_transaction().await.unwrap();
    save_chat_runtime_in(&mut tx, &selection).await.unwrap();
    chat_admission::save_worktree(&mut tx, chat_id, Some(path))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    selection.worktree = Some(path.into());

    set_chat_project_id(&database, chat_id, Some(first))
        .await
        .unwrap();
    assert_eq!(
        load_chat_runtime(&database, chat_id).await.unwrap(),
        Some(selection.clone())
    );

    set_chat_project_id(&database, chat_id, Some(second))
        .await
        .unwrap();
    assert_eq!(
        chat_project_id(&database, chat_id).await.unwrap(),
        Some(second)
    );
    selection.worktree = None;
    assert_eq!(
        load_chat_runtime(&database, chat_id).await.unwrap(),
        Some(selection)
    );
}

#[tokio::test]
async fn runtime_selections_round_trip() {
    let database = database().await;
    let chat = create_chat(&database, "Selections").await.unwrap();
    let selection = ChatRuntimeSelection {
        access_scope: None,
        model_selection: None,
        chat_id: chat,
        agent_id: "coding".into(),
        provider_id: "openai".into(),
        model_id: "gpt".into(),
        thinking_variant: ThinkingVariant::High,
        worktree: None,
    };
    let mut tx = database.write_transaction().await.unwrap();
    save_chat_runtime_in(&mut tx, &selection).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        load_chat_runtime(&database, chat).await.unwrap(),
        Some(selection)
    );
    assert!(load_chat_runtime(&database, 999).await.unwrap().is_none());
}

#[tokio::test]
async fn goal_revisions_are_compare_and_swap() {
    use crate::{
        identity::caller::AuthenticatedCaller,
        resources::RuntimeResources,
        storage::{db::test_support::Fixture, installed::DurableStore},
    };

    let fixture = Fixture::canonical().await;
    let database = fixture.database.clone();
    let store = DurableStore::from_test_database(database.clone(), fixture.root.clone());
    store.migrate().await.unwrap();
    store
        .identity()
        .create_initial_admin("owner", "Owner", "fixture", 1)
        .await
        .unwrap();
    let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &fixture.root).unwrap();
    let caller = AuthenticatedCaller::from_session(resources, session.token.clone())
        .await
        .unwrap();
    let chat = create_chat(&database, "Goals").await.unwrap();
    let other = create_chat(&database, "Other").await.unwrap();
    assert_eq!(load_chat_goal(&database, chat).await.unwrap().revision, 0);
    let goal = save_chat_goal(&caller, chat, 0, Some("  Ship safely  "))
        .await
        .unwrap();
    assert_eq!(goal.value.as_deref(), Some("Ship safely"));
    assert_eq!(goal.revision, 1);
    assert!(save_chat_goal(&caller, chat, 0, Some("Stale overwrite"))
        .await
        .is_err());
    assert!(save_chat_goal(&caller, chat, 1, Some(" ")).await.is_err());
    assert_eq!(load_chat_goal(&database, chat).await.unwrap(), goal);
    assert_eq!(load_chat_goal(&database, other).await.unwrap().value, None);
    let cleared = save_chat_goal(&caller, chat, 1, None).await.unwrap();
    assert_eq!((cleared.revision, cleared.value), (2, None));
    assert!(save_chat_goal(&caller, 999, 0, Some("Missing"))
        .await
        .is_err());
    assert!(load_chat_goal(&database, 999).await.is_err());
    let created = create_chat_goal(&caller, "Fresh goal").await.unwrap();
    store
        .identity()
        .revoke_session(&session.token)
        .await
        .unwrap();
    let error = save_chat_goal(&caller, chat, 2, Some("Revoked edit"))
        .await
        .unwrap_err();
    assert!(error.is::<crate::identity::caller::CallerRevoked>());
    assert_eq!(load_chat_goal(&database, chat).await.unwrap().revision, 2);
    assert!(create_chat_goal(&caller, "Revoked goal").await.is_err());
    assert_eq!(created.revision, 1);
    assert_eq!(
        load_chat_goal(&database, created.chat_id).await.unwrap(),
        created
    );
}

#[tokio::test]
async fn fork_chat_copies_history_without_source_request_usage() {
    let database = database().await;
    let root = TestDirectory::new();
    let caller = owner_caller(&database, &root).await;
    let resources = caller.resources();
    let identity = resources.store.identity();
    let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
    let session = identity.issue_session("owner", now).await.unwrap();
    let revoked = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token.clone(),
    )
    .await
    .unwrap();
    let source = create_chat(&database, "Source").await.unwrap();
    let pool = database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into bots(id,principal_id,name,icon,instructions,agent_id,ask_first,created_at) values('fork-bot','owner','Bot','bot','Keep these bot instructions','agent','[]',1)")
        .execute(pool).await.unwrap();
    sqlx::query("insert into chat_bots(chat_id,bot_id,position) values($1,'fork-bot',0)")
        .bind(source)
        .execute(pool)
        .await
        .unwrap();
    let mut kept = message(source, "user", "kept");
    kept.provider_payload_json = Some("{\"content\":\"kept\"}".into());
    save_message(&database, &kept).await.unwrap();
    let todo_write = |content: &str, status: &str| {
        let list = kanto_contracts::todos::parse(
            &serde_json::json!({"todos": [{"content": content, "status": status}]}),
        )
        .unwrap();
        let mut call = message(source, "tool", &serde_json::to_string(&list).unwrap());
        call.tool_name = Some("todo_write".into());
        call.tool_success = Some(true);
        call
    };
    save_message(&database, &todo_write("Ship it", "in_progress"))
        .await
        .unwrap();
    let mut failed = todo_write("Should not be copied into todos", "pending");
    failed.tool_success = Some(false);
    let kept_id = save_message(&database, &failed).await.unwrap();
    let mut dropped = message(source, "user", "dropped");
    dropped.provider_payload_json = Some("{\"content\":\"dropped\"}".into());
    save_message(&database, &dropped).await.unwrap();
    let later = todo_write("Ship it", "completed");
    save_message(&database, &later).await.unwrap();
    let later_todos = kanto_contracts::todos::parse(
        &serde_json::json!({"todos":[{"content":"Ship it","status":"completed"}]}),
    )
    .unwrap();
    crate::storage::db::queries::todos::save_todos(&database, source, &later_todos)
        .await
        .unwrap();
    let mut tx = database.write_transaction().await.unwrap();
    goals::save_chat_goal(&mut tx, source, 0, Some("Ship it"))
        .await
        .unwrap()
        .unwrap();
    save_chat_runtime_in(
        &mut tx,
        &ChatRuntimeSelection {
            access_scope: None,
            model_selection: None,
            chat_id: source,
            agent_id: "coding".into(),
            provider_id: "openai".into(),
            model_id: "gpt".into(),
            thinking_variant: ThinkingVariant::Default,
            worktree: None,
        },
    )
    .await
    .unwrap();
    crate::storage::db::queries::runs::chat_admission::save_access_scope(
        &mut tx,
        source,
        kanto_contracts::runs::access::AccessScope::WorkspaceWrite,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let pool = database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into chat_context_usage(chat_id,provider_id,model_id,input_tokens,output_tokens,input_cost,output_cost) values($1,'openai','gpt',11,22,0.1,0.2)")
        .bind(source)
        .execute(pool)
        .await
        .unwrap();
    // The fork takes the list as it stood at the through message, not the source's later one.
    let todos = kanto_contracts::todos::parse(
        &serde_json::json!({"todos":[{"content":"Ship it","status":"in_progress"}]}),
    )
    .unwrap();

    identity.revoke_session(&session.token).await.unwrap();
    assert!(fork_chat(&revoked, source, kept_id).await.is_err());
    assert_eq!(list_chats(&database).await.unwrap().len(), 1);

    let fork = fork_chat(&caller, source, kept_id).await.unwrap();
    assert_eq!(fork.title, "Source (fork)");
    assert_eq!(fork.bot_ids, ["fork-bot"]);
    let bot: String =
        sqlx::query_scalar("select group_concat(bot_id) from chat_bots where chat_id=$1")
            .bind(fork.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(bot, "fork-bot");
    let copied = load_chat(&database, fork.id).await.unwrap();
    assert_eq!(copied.len(), 3, "fork stops at the through message");
    assert_eq!(copied[2].tool_success, Some(false));
    assert_eq!(
        copied[0].provider_payload_json.as_deref(),
        Some("{\"content\":\"kept\"}")
    );
    let fork_goal = load_chat_goal(&database, fork.id).await.unwrap();
    assert_eq!(
        (fork_goal.revision, fork_goal.value.as_deref()),
        (1, Some("Ship it"))
    );
    assert_eq!(
        load_chat_runtime(&database, fork.id)
            .await
            .unwrap()
            .unwrap()
            .chat_id,
        fork.id
    );
    assert_eq!(
        load_chat_runtime(&database, fork.id)
            .await
            .unwrap()
            .unwrap()
            .access_scope,
        Some(kanto_contracts::runs::access::AccessScope::WorkspaceWrite)
    );
    use crate::storage::db::queries::runs::context_usage::load_chat_context_usage;
    assert!(load_chat_context_usage(&database, fork.id)
        .await
        .unwrap()
        .is_none());
    let source_usage = load_chat_context_usage(&database, source)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (source_usage.input_tokens, source_usage.output_tokens),
        (11, 22)
    );
    assert_eq!(
        (source_usage.input_cost, source_usage.output_cost),
        (Some(0.1), Some(0.2))
    );
    assert_eq!(
        crate::storage::db::queries::todos::load_todos(&database, fork.id)
            .await
            .unwrap(),
        todos
    );
    assert!(fork_chat(&caller, 999, kept_id).await.is_err());
}

#[tokio::test]
async fn fork_remaps_capture_positions_and_keeps_compaction_reasoning_without_replay() {
    let db = database().await;
    let chat = create_chat(&db, "Compacted").await.unwrap();
    let anchor = save_message(&db, &message(chat, "user", "source input"))
        .await
        .unwrap();
    let mut checkpoint = message(
        chat,
        "runtime_compaction",
        "Complete compaction reasoning 雪",
    );
    checkpoint.provider_payload_json = Some("source-private-checkpoint".into());
    let compaction = save_message(&db, &checkpoint).await.unwrap();
    let mut capture = message(chat, "runtime_injection", "captured summary");
    capture.tool_title = Some("Compaction · Harness".into());
    capture.tool_presentation_json = Some(
        serde_json::to_string(&kanto_contracts::inspection::CapturePosition {
            after_message: Some(anchor),
            compaction_id: Some(compaction),
        })
        .unwrap(),
    );
    save_message(&db, &capture).await.unwrap();
    capture.content = "before-first capture".into();
    capture.tool_presentation_json = Some(
        serde_json::to_string(&kanto_contracts::inspection::CapturePosition {
            after_message: Some(0),
            compaction_id: None,
        })
        .unwrap(),
    );
    save_message(&db, &capture).await.unwrap();
    let cutoff = save_message(&db, &message(chat, "assistant", "continued"))
        .await
        .unwrap();
    let root = TestDirectory::new();
    let caller = owner_caller(&db, &root).await;
    let fork = fork_chat(&caller, chat, cutoff).await.unwrap();
    let rows = load_chat(&db, fork.id).await.unwrap();
    let capture = rows.iter().find(|r| r.role == "runtime_injection").unwrap();
    let position: kanto_contracts::inspection::CapturePosition =
        serde_json::from_str(capture.tool_presentation_json.as_deref().unwrap()).unwrap();
    assert_eq!(position.after_message, Some(rows[0].id));
    assert_eq!(position.compaction_id, Some(rows[1].id));
    let before_first = rows
        .iter()
        .find(|r| r.content == "before-first capture")
        .unwrap();
    let position: kanto_contracts::inspection::CapturePosition =
        serde_json::from_str(before_first.tool_presentation_json.as_deref().unwrap()).unwrap();
    assert_eq!(position.after_message, Some(0));
    assert!(rows[1].provider_payload_json.is_none());
    let inspected = crate::storage::db::queries::conversations::inspection::injection_rows(
        &db,
        &crate::storage::db::queries::conversations::inspection::InjectionQuery {
            chat_id: fork.id,
            before: i64::MAX,
            message_id: Some(capture.id),
        },
    )
    .await
    .unwrap();
    assert_eq!(inspected.len(), 1);
    assert!(inspected[0].3.contains("Complete compaction reasoning 雪"));
    assert!(rows.iter().all(|r| r.id > cutoff));
}
