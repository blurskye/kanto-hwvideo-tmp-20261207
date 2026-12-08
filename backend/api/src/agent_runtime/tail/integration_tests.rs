use kanto_contracts::configuration::TailFile;
use kanto_contracts::runs::{AgentChatIntent, AgentEvent, RunLifecycleState};
use kanto_runtime::conversations::StoredMessage;
use kanto_runtime::runs::{children, lifecycle, service, tail::Tail};

#[tokio::test]
async fn tail_is_authorized_bounded_persistent_and_never_replaces_a_human_boundary() {
    use dioxus::server::axum::{
        routing::{get, post},
        Json, Router,
    };
    use kanto_contracts::projects::ProjectTarget;
    use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
    use kanto_runtime::identity::caller::AuthenticatedCaller;
    use kanto_runtime::providers::accounts::service::connect_account;
    // Like the other api fixtures, root this under the system temp directory.
    // The blob store opens every ancestor of its root for reading, which fails
    // when the workspace target directory is a symlink into a restricted cache.
    let root = std::env::temp_dir().join(format!("kanto-tail-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    // The opaque blob store rejects paths with parent components.
    let root = std::fs::canonicalize(&root).unwrap();
    std::fs::write(root.join("tail.md"), "  Keep exact spacing.\n").unwrap();
    let store = kanto_runtime::storage::installed::DurableStore::connect("sqlite::memory:")
        .await
        .unwrap();
    let resources = crate::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,1,1)").execute(pool).await.unwrap();
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let token = store.identity().issue_session("owner", now).await.unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), token.token)
        .await
        .unwrap();
    let owner = caller.principal().clone();
    let context = resources
        .run_context()
        .with_authenticated_admission(caller.clone());
    let project = kanto_runtime::projects::selection::select(
        &store.database,
        &owner,
        ProjectTarget::Directory(root.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    let grant = project.directory.unwrap().id;

    // Only the delegated worker executes against this loopback provider.
    for key in ["NO_PROXY", "no_proxy"] {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, "localhost,127.0.0.1,::1");
        }
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().route(
        "/models",
        get(|| async {
            Json(serde_json::json!({"data":[{
                "id":"tail-fixture-model",
                "limit":{"context":100000,"output":1000},
                "modalities":{"input":["text"],"output":["text"]},
                "tool_call":true,
                "reasoning":false
            }]}))
        }),
    )
    .route(
        "/chat/completions",
        post(|Json(body): Json<serde_json::Value>| async move {
            let messages = body["messages"].as_array().unwrap();
            assert!(messages.iter().any(|message| message["content"]
                .as_str()
                .is_some_and(|text| text.ends_with("Only the delegated task sees this"))));
            assert!(messages.iter().all(|message| message["content"]
                .as_str()
                .is_none_or(|text| !text.contains("Periodic agent tail file: tail.md"))));
            (
                [("content-type", "text/event-stream")],
                concat!(
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Worker saw its tail.\"},\"finish_reason\":null}]}\n\n",
                    "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n",
                ),
            )
        }),
    );
    let provider =
        tokio::spawn(async move { dioxus::server::axum::serve(listener, router).await.unwrap() });
    connect_account(
        &store.database,
        &resources.credentials,
        "owner",
        &ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "tail-fixture-connect".into(),
            expected_revision: None,
            id: "tail-fixture-account".into(),
            provider_id: "custom".into(),
            label: "Tail fixture".into(),
            credential: serde_json::json!({
                "api_key":"fixture-only",
                "models_url":format!("{origin}/models"),
                "inference_url":format!("{origin}/chat/completions"),
                "protocol":"openai_compatible"
            })
            .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    let mut config = kanto_runtime::configuration::service::current(&store.database)
        .await
        .unwrap();
    config.agents[0].tail = Some(TailFile::default());
    let agent = config.agents[0].id.clone();
    config.preferences.subagents_enabled = true;
    let worker = "tail-fixture-worker";
    let mut worker_profile = config.agents[0].clone();
    worker_profile.id = worker.into();
    worker_profile.name = "Tail fixture worker".into();
    worker_profile.is_main_agent = false;
    worker_profile.is_subagent = true;
    worker_profile.provider = "custom".into();
    worker_profile.model = "tail-fixture-model".into();
    worker_profile.model_selection = None;
    worker_profile.default_thinking_variant = "Default".into();
    worker_profile.tail = Some(TailFile {
        path: "worker-tail.md".into(),
        ..Default::default()
    });
    config.agents.push(worker_profile);
    kanto_runtime::configuration::service::save_verified(&resources, &caller, config)
        .await
        .unwrap();
    let intent = |chat_id, project_directory_id| AgentChatIntent {
        codemode: None,
        chat_id,
        project_directory_id,
        prompt: "Task".into(),
        agent_id: Some(agent.clone()),
        access_scope: kanto_contracts::runs::access::AccessScope::WorkspaceWrite,
        mode: kanto_contracts::runs::AgentRunMode::Build,
        preferred_provider_id: Some("custom".into()),
        preferred_model_id: Some("tail-fixture-model".into()),
        preferred_account_id: Some("tail-fixture-account".into()),
        bot_id: None,
        model_selection: None,
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: Vec::new(),
        worktree: None,
    };

    // Ordinary chats get a scratch directory; bots can still start in Auto.
    kanto_runtime::storage::db::migrations::bots::migrate(&store.database)
        .await
        .unwrap();
    let bot = kanto_runtime::bots::create(
        &store.database,
        &owner,
        &kanto_contracts::bots::NewBot {
            name: "Auto tail fixture".into(),
            agent_id: agent.clone(),
            provider: "custom".into(),
            model: "tail-fixture-model".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let auto_chat = store.create_chat("Auto tail fixture").await.unwrap();
    kanto_runtime::bots::set_chat_bot(&store.database, &owner, auto_chat, &bot.id)
        .await
        .unwrap();
    let mut auto_intent = intent(auto_chat, None);
    auto_intent.bot_id = Some(bot.id);
    kanto_runtime::configuration::queue_saved_chat_fixture(&context, auto_intent, "tail-auto")
        .await
        .unwrap();
    let (_, auto_request, _, _, _) = service::load_execution_fixture(&store.database, "tail-auto")
        .await
        .unwrap()
        .unwrap();
    assert!(auto_request.project_directory_id().is_none());
    assert!(lifecycle::mark_running(&store.database, "tail-auto")
        .await
        .unwrap());
    crate::project_tools::scope(&resources, &auto_request, async {
        let mut tail = Tail::load(&store.database, &auto_request).await?;
        let mut messages = Vec::new();
        tail.inject(
            &context,
            "tail-auto",
            &auto_request,
            auto_chat,
            0,
            &mut messages,
        )
        .await?;
        assert!(messages.is_empty(), "Auto never falls back to CWD");
        Ok(())
    })
    .await
    .unwrap();
    assert!(lifecycle::settle(
        &store.database,
        "tail-auto",
        lifecycle::TerminalStatus::Completed,
        None
    )
    .await
    .unwrap());

    let chat = store.create_chat("Tail fixture").await.unwrap();
    kanto_runtime::configuration::queue_saved_chat_fixture(
        &context,
        intent(chat, Some(grant.clone())),
        "tail-bound",
    )
    .await
    .unwrap();
    let (_, request, _, _, _) = service::load_execution_fixture(&store.database, "tail-bound")
        .await
        .unwrap()
        .unwrap();
    assert!(lifecycle::mark_running(&store.database, "tail-bound")
        .await
        .unwrap());
    crate::project_tools::scope(&resources, &request, async {
        let mut tail = Tail::load(&store.database, &request).await?;
        let mut messages = Vec::new();
        tail.inject(&context, "tail-bound", &request, chat, 0, &mut messages)
            .await?;
        assert!(messages[0].content.ends_with("  Keep exact spacing.\n"));
        assert!(messages[0].injected);
        tail.inject(&context, "tail-bound", &request, chat, 0, &mut messages)
            .await?;
        tail.inject(&context, "tail-bound", &request, chat, 9, &mut messages)
            .await?;
        assert_eq!(
            messages.len(),
            1,
            "Retries and intervening turns do not reinject"
        );
        for turn in 1..=10 {
            kanto_runtime::storage::db::queries::runs::append_agent_event(
                &store.database,
                "tail-bound",
                &serde_json::to_string(&AgentEvent::TurnCompleted { turn })?,
            )
            .await?;
            store
                .save_message(&StoredMessage {
                    steered: false,
                    bot_id: None,
                    attachments: Vec::new(),
                    id: 0,
                    chat_id: chat,
                    role: "assistant".into(),
                    content: "Completed turn".into(),
                    tool_name: None,
                    tool_title: None,
                    tool_target: None,
                    tool_success: None,
                    tool_presentation_json: None,
                    provider_payload_json: None,
                })
                .await?;
        }
        std::fs::write(root.join("tail.md"), "Updated file\n")?;
        let mut resumed = Tail::load(&store.database, &request).await?;
        resumed
            .inject(&context, "tail-bound", &request, chat, 0, &mut messages)
            .await?;
        assert_eq!(messages.len(), 2);
        assert!(messages[1].content.ends_with("Updated file\n"));
        let blobs = &resources.handles.blobs;
        let (replay, _) = kanto_runtime::runs::context::transcript(
            &store.database,
            &root,
            blobs,
            &request,
            String::new(),
        )
        .await?;
        assert!(replay
            .iter()
            .any(|m| m.content.ends_with("  Keep exact spacing.\n")));
        assert!(replay.iter().any(|m| m.content.ends_with("Updated file\n")));
        assert_eq!(resumed.completed, 10);
        assert_eq!(Tail::load(&store.database, &request).await?.last, Some(10));

        std::fs::write(
            root.join("worker-tail.md"),
            "Only the delegated task sees this",
        )?;
        let answer = children::delegate(
            &context,
            "tail-bound",
            chat,
            0,
            children::Delegate::Subagent(worker),
            "Read the worker's own tail context.",
            false,
            false,
            None,
        )
        .await?;
        assert_eq!(answer.output, "Worker saw its tail.");
        let children = kanto_runtime::storage::db::queries::runs::descendant_agent_runs(
            &store.database,
            "tail-bound",
        )
        .await?;
        assert_eq!(children.len(), 1);
        let child = service::inspect(&store.database, &children[0])
            .await?
            .unwrap();
        assert_eq!(child.status, RunLifecycleState::Completed);
        assert_eq!(child.parent_run_id.as_deref(), Some("tail-bound"));
        assert_ne!(child.chat_id, chat);
        let (_, child_request, _, _, _) =
            service::load_execution_fixture(&store.database, &child.run_id)
                .await?
                .unwrap();
        let child_tail = Tail::load(&store.database, &child_request).await?;
        assert_eq!(child_tail.agent, worker);
        assert_eq!(
            child_tail
                .config
                .as_ref()
                .map(|config| config.path.as_str()),
            Some("worker-tail.md")
        );
        assert_eq!(child_tail.last, Some(0));
        let (child_replay, _) = kanto_runtime::runs::context::transcript(
            &store.database,
            &root,
            blobs,
            &child_request,
            String::new(),
        )
        .await?;
        assert!(
            child_replay
                .iter()
                .all(|m| !m.content.contains("Periodic agent tail file: tail.md")),
            "A child chat does not inherit the parent's tail replay"
        );
        assert!(
            child_replay
                .iter()
                .any(|m| m.content.ends_with("Only the delegated task sees this")),
            "Workers retain their own durable tail replay"
        );
        assert!(
            !kanto_runtime::runs::context::transcript(
                &store.database,
                &root,
                blobs,
                &request,
                String::new(),
            )
            .await?
            .0
            .iter()
            .any(|m| m.content.contains("Only the delegated task sees this")),
            "Child context is inspectable but never becomes the parent's direct replay"
        );

        for path in ["missing.md", "oversized.md", "symlink.md"] {
            std::fs::write(root.join("oversized.md"), "x".repeat(64 * 1024 + 1))?;
            if path == "symlink.md" {
                std::os::unix::fs::symlink(root.join("tail.md"), root.join(path))?;
            }
            resumed.config = Some(TailFile {
                path: path.into(),
                ..Default::default()
            });
            resumed.last = None;
            assert!(resumed
                .inject(&context, "tail-bound", &request, chat, 0, &mut messages)
                .await
                .is_err());
            assert_eq!(
                messages.len(),
                2,
                "Missing/large/symlink files inject no partial data"
            );
        }
        Ok(())
    })
    .await
    .unwrap();
    assert!(lifecycle::settle(
        &store.database,
        "tail-bound",
        lifecycle::TerminalStatus::Completed,
        None
    )
    .await
    .unwrap());

    let different = root.join("different");
    std::fs::create_dir(&different).unwrap();
    std::fs::write(different.join("tail.md"), "Different project\n").unwrap();
    let moved_project = kanto_runtime::projects::selection::select(
        &store.database,
        &owner,
        ProjectTarget::Directory(different.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    kanto_runtime::configuration::queue_saved_chat_fixture(
        &context,
        intent(chat, Some(moved_project.directory.unwrap().id)),
        "tail-moved",
    )
    .await
    .unwrap();
    let (_, moved, _, _, _) = service::load_execution_fixture(&store.database, "tail-moved")
        .await
        .unwrap()
        .unwrap();
    assert!(lifecycle::mark_running(&store.database, "tail-moved")
        .await
        .unwrap());
    crate::project_tools::scope(&resources, &moved, async {
        let mut tail = Tail::load(&store.database, &moved).await?;
        assert_eq!(tail.completed, 10);
        assert_eq!(
            tail.last, None,
            "A different authorized directory starts a fresh tail cadence"
        );
        sqlx::query("update users set enabled=false where id='owner'")
            .execute(pool)
            .await?;
        assert!(tail
            .inject(&context, "tail-moved", &moved, chat, 0, &mut Vec::new())
            .await
            .unwrap_err()
            .to_string()
            .contains("authorized"));
        Ok(())
    })
    .await
    .unwrap();
    provider.abort();
    let _ = provider.await;
    std::fs::remove_dir_all(root).unwrap();
}
