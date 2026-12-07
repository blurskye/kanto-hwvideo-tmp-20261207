//! Group chats end to end: a message that @mentions two bots runs one turn for each, in
//! order, each with its own bot, secrets and engine, and each reading the other's reply.
use super::super::original_authority::tests::{fixture, intent, terminal};
use super::super::{admit_agent_chat, AdmissionScope};
use crate::bots::chat_bots;
use crate::runs::service;
use kanto_contracts::{
    bots::NewBot,
    events::AppEvent,
    providers::wire::{ChatMessage, ChatRole, ToolCall},
    runs::RunLifecycleState,
};
use std::time::Duration;

fn draft(name: &str) -> NewBot {
    NewBot {
        name: name.into(),
        icon: "agent".into(),
        agent_id: "coding".into(),
        provider: "custom".into(),
        model: "original-model".into(),
        ..Default::default()
    }
}

async fn rows(database: &crate::storage::db::Database, chat: i64) -> Vec<(String, Option<String>)> {
    sqlx::query_as("select role,bot_id from messages where chat_id=$1 and role in ('user','assistant') order by id")
        .bind(chat)
        .fetch_all(database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap()
}

#[tokio::test]
async fn group_chat_message_with_two_mentions_runs_one_turn_per_bot_in_order() {
    let f = fixture().await;
    let database = &f.resources.store.database;
    let owner = f.caller.principal().clone();
    let ada = crate::bots::create(database, &owner, &draft("Ada"))
        .await
        .unwrap();
    let bob = crate::bots::create(database, &owner, &draft("Bob"))
        .await
        .unwrap();
    let named = crate::credentials::named::NamedSecrets::new(
        database.clone(),
        f.resources.credentials.clone(),
    );
    for (bot, name) in [(&ada, "ADA_KEY"), (&bob, "BOB_KEY")] {
        use kanto_contracts::secrets::{
            SaveSecretRequest, SecretConsumer, SecretDefinition, SecretInput, SecretOwner,
        };
        named
            .save(
                &owner,
                SaveSecretRequest {
                    id: name.into(),
                    expected_revision: None,
                    definition: SecretDefinition {
                        name: name.into(),
                        owner: SecretOwner::Bot { id: bot.id.clone() },
                        consumers: vec![SecretConsumer::shell()],
                        expires_at: None,
                        metadata: None,
                    },
                    replacement: Some(SecretInput::new(format!("{name}-fixture-value"))),
                },
                1,
            )
            .await
            .unwrap();
    }
    let context = f.context();

    // Ada starts the chat on her own.
    let mut first = intent();
    first.prompt = "hello".into();
    first.bot_id = Some(ada.id.clone());
    let first = admit_agent_chat(&context, &owner, first, AdmissionScope::Conversation)
        .await
        .unwrap();
    terminal(database, &first.run_id).await;
    let (_, adas_first, ..) = service::load_execution(database, &first.run_id)
        .await
        .unwrap()
        .unwrap();
    let mut call = ChatMessage::text(ChatRole::Assistant, "");
    call.tool_calls.push(ToolCall {
        id: "ada-only-call".into(),
        name: "file_read".into(),
        arguments: serde_json::json!({"path": "fixture.txt"}),
    });
    let mut result = ChatMessage::text(ChatRole::Tool, "Ada's private tool result");
    result.tool_call_id = Some("ada-only-call".into());
    result.tool_name = Some("file_read".into());
    crate::runs::context::checkpoint(
        database,
        &adas_first,
        "Ada's first turn",
        &[ChatMessage::text(ChatRole::User, "hello"), call, result],
        "",
        &[],
        u64::MAX,
    )
    .await
    .unwrap();
    chat_bots::add(database, &owner, first.chat_id, &bob.id)
        .await
        .unwrap();

    // One message names Bob and then Ada: Bob answers now, Ada after him.
    let mut second = intent();
    second.chat_id = first.chat_id;
    second.prompt = "@Bob look at this, then @Ada summarise".into();
    let second = admit_agent_chat(&context, &owner, second, AdmissionScope::Conversation)
        .await
        .unwrap();
    let (_, bobs, ..) = service::load_execution(database, &second.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bobs.bot_id(), Some(bob.id.as_str()));
    assert_eq!(bobs.secret_names, ["BOB_KEY"]);
    assert_eq!(bobs.later_bots, [ada.id.clone()]);
    terminal(database, &second.run_id).await;

    let mut changes = database.signals().subscribe();
    let dispatcher = crate::tasks::dispatch::Dispatcher::start(&f.resources.run_context());
    let third = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let AppEvent::RunChanged {
                run_id,
                chat_id,
                status: RunLifecycleState::Completed,
                ..
            } = changes.recv().await.unwrap().event
            {
                if chat_id == first.chat_id && run_id != first.run_id && run_id != second.run_id {
                    break run_id;
                }
            }
        }
    })
    .await
    .expect("the dispatcher should finish Ada's follow-up");
    let waiting: i64 = sqlx::query_scalar("select count(*) from chat_bot_turns")
        .fetch_one(database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    assert_eq!(waiting, 0, "Ada's turn left the queue when it started");
    let (_, adas, ..) = service::load_execution(database, &third)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(adas.bot_id(), Some(ada.id.as_str()));
    assert_eq!(
        adas.secret_names,
        ["ADA_KEY"],
        "one bot's secrets never reach another"
    );
    assert_eq!(adas.answers_run.as_deref(), Some(second.run_id.as_str()));
    assert!(adas.later_bots.is_empty());

    // The message is saved once; each reply carries the bot that wrote it.
    assert_eq!(
        rows(database, first.chat_id).await,
        [
            ("user".into(), None),
            ("assistant".into(), Some(ada.id.clone())),
            ("user".into(), None),
            ("assistant".into(), Some(bob.id.clone())),
            ("assistant".into(), Some(ada.id.clone())),
        ]
    );

    // Bots read each other's replies as named text, not as their own history.
    let bodies = f.bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 3);
    let for_bob = bodies[1].to_string();
    assert!(for_bob.contains("Ada, another bot in this chat, said"));
    assert!(!for_bob.contains("ada-only-call"));
    assert!(!for_bob.contains("Ada's private tool result"));
    let for_ada = bodies[2].to_string();
    assert!(for_ada.contains("Bob, another bot in this chat, said"));
    assert!(for_ada.contains("ada-only-call"));
    assert!(for_ada.contains("Ada's private tool result"));
    assert!(!for_ada.contains("Ada, another bot in this chat"));
    f.resources.handles.lifecycle.request_stop();
    assert!(dispatcher.stop(Duration::from_secs(3)).await);
    f.close().await;
}

#[tokio::test]
async fn group_chat_new_message_replaces_replies_still_owed_to_the_last_one() {
    let f = fixture().await;
    let database = &f.resources.store.database;
    let owner = f.caller.principal().clone();
    let ada = crate::bots::create(database, &owner, &draft("Ada"))
        .await
        .unwrap();
    let bob = crate::bots::create(database, &owner, &draft("Bob"))
        .await
        .unwrap();
    let context = f.context();
    let mut first = intent();
    first.prompt = "hello".into();
    first.bot_id = Some(ada.id.clone());
    let first = admit_agent_chat(&context, &owner, first, AdmissionScope::Conversation)
        .await
        .unwrap();
    terminal(database, &first.run_id).await;
    chat_bots::add(database, &owner, first.chat_id, &bob.id)
        .await
        .unwrap();
    let mut second = intent();
    second.chat_id = first.chat_id;
    second.prompt = "@Bob first, then @Ada".into();
    let second = admit_agent_chat(&context, &owner, second, AdmissionScope::Conversation)
        .await
        .unwrap();
    terminal(database, &second.run_id).await;
    // Before Ada's turn starts, the person writes again and names nobody.
    let mut third = intent();
    third.chat_id = first.chat_id;
    third.prompt = "never mind".into();
    let third = admit_agent_chat(&context, &owner, third, AdmissionScope::Conversation)
        .await
        .unwrap();
    terminal(database, &third.run_id).await;
    super::reconcile(&context, 0).await;
    let runs: i64 = sqlx::query_scalar("select count(*) from agent_runs where chat_id=$1")
        .bind(first.chat_id)
        .fetch_one(database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    assert_eq!(runs, 3, "the old message's second bot no longer answers");
    f.close().await;
}
