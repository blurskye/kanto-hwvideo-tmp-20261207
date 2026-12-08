use super::content;
use crate::storage::installed::DurableStore;
use crate::{identity::Principal, storage::db::Database};
use kanto_contracts::conversations::transcript::*;

#[tokio::test]
async fn only_a_bot_parent_of_the_first_run_attributes_a_chat_to_a_bot() {
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let db = &store.database;
    crate::storage::db::test_support::seed_user(db, "owner").await;
    crate::storage::db::test_support::seed_user(db, "foreign").await;
    let owner = Principal::verified("owner".into(), "admin".into());
    let mut draft = kanto_contracts::bots::NewBot::default();
    draft.name = "Scout".into();
    draft.agent_id = kanto_contracts::configuration::SISYPHUS_AGENT_ID.into();
    let bot = crate::bots::create(db, &owner, &draft).await.unwrap();
    let parent = store.create_chat("Bot conversation").await.unwrap();
    let worker = store.create_chat("Worker").await.unwrap();
    let existing = store
        .create_chat("Already opened by the owner")
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    use crate::storage::db::queries::{
        conversations,
        runs::{chat_admission, children},
    };
    chat_admission::insert_run(
        &mut tx,
        "bot-run",
        parent,
        &serde_json::json!({"execution_principal":"owner","bot_id":bot.id}).to_string(),
    )
    .await
    .unwrap();
    let opening = children::insert_message(&mut tx, worker, "Please inspect the project.")
        .await
        .unwrap();
    children::insert_child_run(
        &mut tx,
        "worker-run",
        worker,
        r#"{"execution_principal":"owner"}"#,
        "bot-run",
        "bot-run",
        1,
    )
    .await
    .unwrap();
    conversations::link_run_input(&mut tx, opening, "worker-run")
        .await
        .unwrap();
    // A bot can send a later message without becoming the chat's starter.
    chat_admission::insert_run(
        &mut tx,
        "existing-root",
        existing,
        r#"{"execution_principal":"owner"}"#,
    )
    .await
    .unwrap();
    let later = children::insert_message(&mut tx, existing, "Later bot message")
        .await
        .unwrap();
    children::insert_child_run(
        &mut tx,
        "later-bot-child",
        existing,
        r#"{"execution_principal":"owner"}"#,
        "bot-run",
        "bot-run",
        1,
    )
    .await
    .unwrap();
    conversations::link_run_input(&mut tx, later, "later-bot-child")
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let list = super::transcript_queries::bot_started_chats(db, "owner", &bot.id, i64::MAX)
        .await
        .unwrap();
    assert_eq!(
        list.chats
            .iter()
            .map(|chat| chat.chat_id)
            .collect::<Vec<_>>(),
        [worker]
    );
    assert!(
        super::transcript_queries::bot_started_chats(db, "foreign", &bot.id, i64::MAX)
            .await
            .unwrap()
            .chats
            .is_empty()
    );
    assert!(
        super::transcript_queries::bot_started_chats(db, "owner", &bot.id, worker)
            .await
            .unwrap()
            .chats
            .is_empty()
    );

    let summaries =
        crate::conversations::service::chat_summaries(db, &owner, &[worker, parent, existing])
            .await
            .unwrap();
    assert_eq!(
        summaries
            .iter()
            .find(|s| s.id == worker)
            .unwrap()
            .started_by
            .as_deref(),
        Some(bot.id.as_str())
    );
    for chat_id in [parent, existing] {
        assert_eq!(
            summaries
                .iter()
                .find(|s| s.id == chat_id)
                .unwrap()
                .started_by,
            None
        );
    }

    let request = TranscriptRequest {
        chat_id: worker,
        before: None,
        through: i64::MAX,
        limit: 20,
    };
    let read = page(db, &owner, &request).await.unwrap();
    assert_eq!(read.started_by.as_deref(), Some(bot.id.as_str()));
    assert_eq!(
        read.entries[0].message.sender,
        Some(MessageSender::Bot {
            bot_id: bot.id.clone()
        })
    );
    let read = page(
        db,
        &owner,
        &TranscriptRequest {
            chat_id: existing,
            ..request
        },
    )
    .await
    .unwrap();
    assert_eq!(read.started_by, None);
    assert_eq!(
        read.entries[0].message.sender,
        Some(MessageSender::Bot { bot_id: bot.id })
    );
}

#[tokio::test]
async fn prompt_reminder_is_a_public_line_without_provider_input() {
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    crate::storage::db::test_support::seed_user(&store.database, "owner").await;
    let chat = store.create_chat("prompt marker").await.unwrap();
    crate::runs::coordinator::persist_message(
        &store.database,
        chat,
        PROMPT_REMINDER_ROLE,
        &"Reminder body 🌱".repeat(400),
        None,
    )
    .await
    .unwrap();
    let owner = Principal::verified("owner".into(), "admin".into());
    let page = page(
        &store.database,
        &owner,
        &TranscriptRequest {
            chat_id: chat,
            before: None,
            through: i64::MAX,
            limit: 20,
        },
    )
    .await
    .unwrap();
    let [entry] = page.entries.as_slice() else {
        panic!("expected a single reminder")
    };
    assert_eq!(entry.message.role, PROMPT_REMINDER_ROLE);
    let body = "Reminder body 🌱".repeat(400);
    assert_eq!(
        entry.message.content,
        body.chars()
            .take(CONTENT_CHARS as usize)
            .collect::<String>()
    );
    assert!(entry.message.created_at.is_some());
    let rest = content(
        &store.database,
        &owner,
        &ContentRequest {
            chat_id: chat,
            message_id: entry.message.id,
            offset: CONTENT_CHARS,
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        rest.text,
        body.chars()
            .skip(CONTENT_CHARS as usize)
            .collect::<String>()
    );
    assert!(entry.tool_call_id.is_none());
}

#[tokio::test]
async fn compaction_markers_are_public_metadata_not_private_context() {
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,1,1)").execute(pool).await.unwrap();
    let session = store.identity().issue_session("owner", 1).await.unwrap();
    let owner = store
        .identity()
        .authenticate(&session.token, 2)
        .await
        .unwrap()
        .unwrap();
    let chat = store.create_chat("compaction markers").await.unwrap();
    crate::conversations::inspection::record(
        &store.database,
        chat,
        "System prompt",
        "system",
        "PRIVATE-BASELINE",
    )
    .await
    .unwrap();
    for mode in ["Harness", "Native"] {
        crate::conversations::inspection::record_at(
            &store.database,
            chat,
            &format!("Compaction · {mode}"),
            "continuation context",
            "PRIVATE-CONTINUATION",
            Some(0),
        )
        .await
        .unwrap();
    }
    sqlx::query("insert into messages(chat_id,role,content,provider_payload_json) values($1,'runtime_compaction','','{\"encrypted_content\":\"PRIVATE-REPLAY\"}')").bind(chat).execute(pool).await.unwrap();
    let page = page(
        &store.database,
        &owner,
        &TranscriptRequest {
            chat_id: chat,
            before: None,
            through: i64::MAX,
            limit: 20,
        },
    )
    .await
    .unwrap();
    assert_eq!(page.entries.len(), 2);
    for entry in &page.entries {
        assert_eq!(entry.message.role, "compaction");
        assert!(entry.message.content.is_empty());
        assert_eq!(entry.content_chars, 0);
        assert!(serde_json::to_value(&entry.message)
            .unwrap()
            .get("provider_payload_json")
            .is_none());
        assert!(entry.message.tool_presentation_json.is_none());
        assert!(!entry.presentation_deferred);
        assert!(content(
            &store.database,
            &owner,
            &ContentRequest {
                chat_id: chat,
                message_id: entry.message.id,
                offset: 0
            }
        )
        .await
        .unwrap()
        .is_none());
    }
    assert!(!serde_json::to_string(&page).unwrap().contains("PRIVATE"));
}

#[tokio::test]
async fn search_results_preserve_typed_sources_and_allow_paging_older_plain_output() {
    use kanto_contracts::tools::{ToolPresentation, ToolPresentationKind};
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,1,1)").execute(pool).await.unwrap();
    let token = store.identity().issue_session("owner", 1).await.unwrap();
    let owner = store
        .identity()
        .authenticate(&token.token, 2)
        .await
        .unwrap()
        .unwrap();
    let chat = store.create_chat("Search results").await.unwrap();
    let other = store.create_chat("Other chat").await.unwrap();
    let output = format!(
        "Search results for: rust\n\n{}",
        (1..=20)
            .map(|n| format!(
                "{n}. Returned title {n}\n   URL: https://example.com/result/{n}\n   {}",
                "actual excerpt ".repeat(40)
            ))
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let records = (1..=20).map(|n|serde_json::json!({"title":format!("Returned title {n}"),"url":format!("https://example.com/result/{n}"),"snippet":"actual excerpt"})).collect::<Vec<_>>();
    for historical in [true, false] {
        let raw = serde_json::to_string(&ToolPresentation {
            kind: ToolPresentationKind::Search,
            title: "Search".into(),
            sources: (!historical).then(|| crate::providers::tool_sources::from_results(&records)),
            ..Default::default()
        })
        .unwrap();
        let id:i64 = sqlx::query_scalar("insert into messages(chat_id,role,content,tool_name,tool_success,tool_presentation_json,provider_payload_json) values($1,'tool',$2,'openai__web_search',1,$3,'{\"private\":\"never-project\"}') returning id").bind(chat).bind(&output).bind(&raw).fetch_one(pool).await.unwrap();
        let page = page(
            &store.database,
            &owner,
            &TranscriptRequest {
                chat_id: chat,
                before: None,
                through: id,
                limit: 20,
            },
        )
        .await
        .unwrap();
        let entry = page
            .entries
            .iter()
            .find(|entry| entry.message.id == id)
            .unwrap();
        assert_eq!(entry.message.content.chars().count(), 4096);
        assert!(!entry
            .message
            .content
            .contains("https://example.com/result/20"));
        let preview: ToolPresentation =
            serde_json::from_str(entry.message.tool_presentation_json.as_ref().unwrap()).unwrap();
        if historical {
            assert!(preview.sources.is_none());
            let last_url = "https://example.com/result/20";
            let offset = output[..output.find(last_url).unwrap()].chars().count() as u32;
            let tail = content(
                &store.database,
                &owner,
                &ContentRequest {
                    chat_id: chat,
                    message_id: id,
                    offset,
                },
            )
            .await
            .unwrap()
            .unwrap();
            assert!(tail.text.starts_with(last_url));
        } else {
            let sources = preview.sources.unwrap();
            assert_eq!(
                sources.links.len(),
                20,
                "All result records are independent of raw text chunks"
            );
            assert_eq!(sources.links[19].url, "https://example.com/result/20");
            assert!(!sources.more);
        }
        assert!(serde_json::to_value(&entry.message)
            .unwrap()
            .get("provider_payload_json")
            .is_none());
        assert!(super::presentation(&store.database, &owner, other, id)
            .await
            .unwrap()
            .is_none());
        let stored: String =
            sqlx::query_scalar("select tool_presentation_json from messages where id=$1")
                .bind(id)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(stored, raw, "Reading sources does not rewrite data");
    }
}

#[tokio::test]
async fn historical_write_previews_do_not_read_private_replay() {
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,1,1)").execute(pool).await.unwrap();
    let token = store.identity().issue_session("owner", 1).await.unwrap();
    let owner = store
        .identity()
        .authenticate(&token.token, 2)
        .await
        .unwrap()
        .unwrap();
    let chat = store.create_chat("Recovered").await.unwrap();
    let written = "captured file\n".repeat(2000);
    let native=serde_json::json!({"tool_calls":[{"id":"original","name":"write_file","arguments":{"path":"original.txt","content":written}}],"private":"must-not-be-projected"}).to_string();
    sqlx::query("insert into messages(chat_id,role,content,provider_payload_json) values($1,'assistant','',$2)").bind(chat).bind(native).execute(pool).await.unwrap();
    let raw = serde_json::to_string(&kanto_contracts::tools::ToolPresentation {
        kind: kanto_contracts::tools::ToolPresentationKind::Write,
        target: Some("original.txt".into()),
        preview_omitted: Some("Old preview failure".into()),
        ..Default::default()
    })
    .unwrap();
    let id:i64=sqlx::query_scalar("insert into messages(chat_id,role,content,tool_name,tool_target,tool_success,provider_payload_json,tool_presentation_json) values($1,'tool','Wrote file','write_file','original.txt',1,'{\"tool_call_id\":\"original\"}',$2) returning id").bind(chat).bind(&raw).fetch_one(pool).await.unwrap();
    let page = page(
        &store.database,
        &owner,
        &TranscriptRequest {
            chat_id: chat,
            before: None,
            through: i64::MAX,
            limit: 20,
        },
    )
    .await
    .unwrap();
    let entry = page.entries.iter().find(|e| e.message.id == id).unwrap();
    assert_eq!(entry.message.content, "Wrote file");
    assert_eq!(
        entry.message.tool_presentation_json.as_deref(),
        Some(raw.as_str())
    );
    assert!(!entry.presentation_deferred);
    assert!(serde_json::to_value(&entry.message)
        .unwrap()
        .get("provider_payload_json")
        .is_none());
    assert_eq!(
        super::presentation(&store.database, &owner, chat, id)
            .await
            .unwrap(),
        Some(raw),
        "Missing previews must not be reconstructed from private replay"
    );
}

#[tokio::test]
async fn keyset_pages_slice_large_unicode_bodies_and_exclude_native_history() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let store = DurableStore::from_test_database(
        Database::from_sqlite_pool(pool.clone()),
        std::path::PathBuf::new(),
    );
    store.migrate().await.unwrap();
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,1,1),('reader','reader','user',true,1,1)").execute(&pool).await.unwrap();
    let token = store.identity().issue_session("owner", 1).await.unwrap();
    let owner = store
        .identity()
        .authenticate(&token.token, 2)
        .await
        .unwrap()
        .unwrap();
    let chat = store.create_chat("paged").await.unwrap();
    let other = store.create_chat("other").await.unwrap();
    let text = "🦀日é\n".repeat(5000);
    let presentation = "x".repeat(32_000);
    let mut malformed_id = 0;
    for index in 0..53 {
        let payload = if index == 45 {
            "{"
        } else {
            r#"{"tool_call_id":"call-safe","private":"private-provider-history"}"#
        };
        let id: i64 = sqlx::query_scalar("insert into messages(chat_id,role,content,provider_payload_json,tool_presentation_json) values($1,'tool',$2,$3,$4) returning id").bind(chat).bind(&text).bind(payload).bind(&presentation).fetch_one(&pool).await.unwrap();
        if index == 45 {
            malformed_id = id;
        }
    }
    sqlx::query("insert into messages(chat_id,role,content) values($1,'provider_context','must not leave server')").bind(chat).execute(&pool).await.unwrap();
    let mut request = TranscriptRequest {
        chat_id: chat,
        before: None,
        through: i64::MAX,
        limit: PAGE_SIZE,
    };
    let first = page(&store.database, &owner, &request).await.unwrap();
    assert_eq!(first.entries.len(), 20);
    for e in &first.entries {
        assert_eq!(e.message.content.chars().count(), 4096);
        assert_eq!(e.content_chars, 20_000);
        assert!(serde_json::to_value(&e.message)
            .unwrap()
            .get("provider_payload_json")
            .is_none());
        assert_eq!(
            e.tool_call_id.as_deref(),
            (e.message.id != malformed_id).then_some("call-safe")
        );
        assert!(e.message.tool_presentation_json.is_none());
        assert!(e.presentation_deferred);
    }
    let id = first.entries[0].message.id;
    let mut rebuilt = String::new();
    for offset in (0..20_000).step_by(4096) {
        rebuilt += &content(
            &store.database,
            &owner,
            &ContentRequest {
                chat_id: chat,
                message_id: id,
                offset,
            },
        )
        .await
        .unwrap()
        .unwrap()
        .text;
    }
    assert_eq!(rebuilt, text);
    assert!(content(
        &store.database,
        &owner,
        &ContentRequest {
            chat_id: other,
            message_id: id,
            offset: 0
        }
    )
    .await
    .unwrap()
    .is_none());
    assert!(content(
        &store.database,
        &owner,
        &ContentRequest {
            chat_id: chat,
            message_id: 54,
            offset: 0
        }
    )
    .await
    .unwrap()
    .is_none());
    assert_eq!(
        super::presentation(&store.database, &owner, chat, id)
            .await
            .unwrap(),
        Some(presentation)
    );
    let mut ids = Vec::new();
    loop {
        let result = page(&store.database, &owner, &request).await.unwrap();
        ids.extend(result.entries.iter().map(|e| e.message.id));
        if result.next_before.is_none() {
            break;
        }
        request.before = result.next_before;
    }
    assert_eq!(ids.len(), 53);
    assert_eq!(
        ids.iter().collect::<std::collections::BTreeSet<_>>().len(),
        53
    );
    let snapshot = page(
        &store.database,
        &owner,
        &TranscriptRequest {
            through: 10,
            before: None,
            ..request.clone()
        },
    )
    .await
    .unwrap();
    assert_eq!(snapshot.entries.len(), 10);
    let token = store.identity().issue_session("reader", 1).await.unwrap();
    let reader = store
        .identity()
        .authenticate(&token.token, 2)
        .await
        .unwrap()
        .unwrap();
    assert!(page(&store.database, &reader, &request).await.is_err());
    assert!(page(
        &store.database,
        &owner,
        &TranscriptRequest {
            limit: 21,
            ..request
        }
    )
    .await
    .is_err());
}

#[tokio::test]
async fn only_the_current_ordinary_failure_has_a_retry_notice() {
    use crate::runs::{
        admission::{original_authority::tests::fixture, retry},
        lifecycle::{self, TerminalStatus},
    };
    use kanto_contracts::runs::{
        submissions::{RetryOutcome, RetryRequest},
        RunStop,
    };

    let f = fixture().await;
    let context = f.context();
    let db = context.database;
    let owner = f.caller.principal();
    let source = f.queue("retry-history-failed").await;
    let request = TranscriptRequest {
        chat_id: source.chat_id,
        before: None,
        through: i64::MAX,
        limit: PAGE_SIZE,
    };
    assert!(
        lifecycle::settle(db, &source.run_id, TerminalStatus::Failed, Some("Failed."))
            .await
            .unwrap()
    );
    let saved = page(db, owner, &request).await.unwrap();
    assert_eq!(
        saved
            .entries
            .iter()
            .filter(|entry| entry.failed_run.is_some())
            .count(),
        1
    );
    let error = saved.entries.last().unwrap();
    assert_eq!(error.message.role, "error");
    assert_eq!(
        error.failed_run,
        Some(FailedRunNotice {
            run_id: source.run_id.clone(),
            retry_allowed: true,
            reason: "Failed.".into(),
        })
    );
    let runtime = "1".repeat(32);
    let retry_request = RetryRequest {
        runtime_id: runtime.clone(),
        chat_id: source.chat_id,
        source_run_id: source.run_id.clone(),
        operation_id: "retry-from-history-01".into(),
    };
    assert!(matches!(
        retry::admit(&context, owner, &runtime, retry_request)
            .await
            .unwrap(),
        RetryOutcome::Accepted(_)
    ));
    let saved = page(db, owner, &request).await.unwrap();
    assert!(saved
        .entries
        .iter()
        .all(|entry| entry.message.id != error.message.id));
    assert_eq!(
        saved
            .entries
            .iter()
            .filter(|entry| entry.message.role == "user")
            .count(),
        1
    );
    let failed = crate::storage::db::queries::attention::failed_roots(db, owner.user_id(), 0, 20)
        .await
        .unwrap();
    assert!(failed.iter().all(|run| run.run_id != source.run_id));

    let stop = RunStop::UsageLimit {
        provider: "fixture".into(),
        account_id: "fixture-account".into(),
        account_label: "Fixture".into(),
        model: "fixture-model".into(),
        resets_at: None,
    };
    for (label, terminal, quota) in [
        ("cancelled", Some(TerminalStatus::Cancelled), None),
        ("usage-limit", Some(TerminalStatus::Failed), Some(&stop)),
        ("running", None, None),
    ] {
        let run = f.queue(label).await;
        assert!(lifecycle::mark_running(db, &run.run_id).await.unwrap());
        if let Some(status) = terminal {
            assert!(lifecycle::settle_with_stop(
                db,
                &run.run_id,
                status,
                Some("Stopped."),
                None,
                quota
            )
            .await
            .unwrap());
        }
        let request = TranscriptRequest {
            chat_id: run.chat_id,
            ..request.clone()
        };
        let saved = page(db, owner, &request).await.unwrap();
        assert!(!saved.entries.is_empty(), "{label}");
        assert!(
            saved.entries.iter().all(|entry| entry.failed_run.is_none()),
            "{label}"
        );
        assert_eq!(
            saved
                .entries
                .iter()
                .any(|entry| entry.usage_limit.is_some()),
            quota.is_some(),
            "{label}"
        );
    }
    f.close().await;
}

#[tokio::test]
async fn a_chat_page_names_its_bots_and_when_its_run_started() {
    use crate::runs::lifecycle::{self, TerminalStatus};
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let db = &store.database;
    crate::storage::db::test_support::seed_user(db, "owner").await;
    let owner = Principal::verified("owner".into(), "admin".into());
    let chat = store.create_chat("Morning check").await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    crate::storage::db::queries::runs::chat_admission::insert_run(
        &mut tx,
        "going",
        chat,
        r#"{"execution_principal":"owner"}"#,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let request = TranscriptRequest {
        chat_id: chat,
        before: None,
        through: i64::MAX,
        limit: PAGE_SIZE,
    };

    let queued = page(db, &owner, &request).await.unwrap();
    assert_eq!(queued.running_since, None, "a queued run has not started");
    assert!(queued.bot_ids.is_empty());
    let summaries = crate::conversations::service::chat_summaries(db, &owner, &[chat])
        .await
        .unwrap();
    assert!(summaries[0].queued);
    assert_eq!(summaries[0].running_since, None);

    assert!(lifecycle::mark_running(db, "going").await.unwrap());
    let running = page(db, &owner, &request).await.unwrap();
    let started = running.running_since.expect("the run started");
    assert!(started > 1_700_000_000);
    let summaries = crate::conversations::service::chat_summaries(db, &owner, &[chat])
        .await
        .unwrap();
    assert_eq!(summaries[0].running_since, Some(started));
    assert!(!summaries[0].queued);

    let mut draft = kanto_contracts::bots::NewBot::default();
    draft.name = "Scout".into();
    draft.agent_id = kanto_contracts::configuration::SISYPHUS_AGENT_ID.into();
    let bot = crate::bots::create(db, &owner, &draft).await.unwrap();
    crate::bots::chat_bots::add(db, &owner, chat, &bot.id)
        .await
        .unwrap();
    assert!(
        lifecycle::settle(db, "going", TerminalStatus::Completed, None)
            .await
            .unwrap()
    );
    let settled = page(db, &owner, &request).await.unwrap();
    assert_eq!(settled.running_since, None);
    assert_eq!(settled.bot_ids, [bot.id.clone()]);
    let summaries = crate::conversations::service::chat_summaries(db, &owner, &[chat])
        .await
        .unwrap();
    assert_eq!(summaries[0].running_since, None);
    assert!(!summaries[0].queued);
}

async fn page(
    db: &Database,
    principal: &Principal,
    request: &TranscriptRequest,
) -> anyhow::Result<TranscriptPage> {
    let project = if request.before.is_none() {
        Some(crate::projects::selection::for_chat(db, principal.user_id(), request.chat_id).await?)
    } else {
        None
    };
    super::page(db, principal, request, project).await
}
