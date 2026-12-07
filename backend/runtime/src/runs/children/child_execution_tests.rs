//! Actual child execution through `children::delegate` against an owned loopback
//! provider.
//!
//! The whole production path runs: parent snapshot validation, worker
//! admission, the child's own run-owner claim, the attempt capture and the
//! native loop's provider request. The test proves the real matching lease is
//! held while received reasoning is pending, recovery cannot project
//! underneath it, and forcing the runtime down reconciles the child from the
//! already received evidence exactly once without replaying provider work.
use super::*;
use crate::accepted_fixture;
use crate::attachments::blob_store::BlobStore;
use crate::credentials::store::CredentialStore;
use crate::credentials::CredentialCustody;
use crate::resources::RuntimeHandles;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::test_support::{self, Fixture};
use kanto_contracts::configuration::{Configuration, StoredAgent};
use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
use kanto_contracts::runs::{AgentChatIntent, AgentRunMode};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[path = "../admission/delegated_connectors/tests/positive_fixture.rs"]
pub(super) mod original_fixture;

// One models response, then a provider POST that delivers the exact reasoning
// and stays open so the child attempt remains pending until the fixture ends.
async fn serve_child_provider(
    listener: tokio::net::TcpListener,
    requests: Arc<AtomicUsize>,
    posts: Arc<AtomicUsize>,
    arrived: Arc<tokio::sync::Notify>,
    hold_open: Arc<tokio::sync::Notify>,
) {
    loop {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 2048];
        loop {
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
            if buffer.windows(4).any(|window| window == b"\r\n\r\n") || buffer.len() > 64 * 1024 {
                break;
            }
        }
        let header_end = buffer
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
            .unwrap()
            + 4;
        let head = std::str::from_utf8(&buffer[..header_end])
            .unwrap()
            .to_owned();
        let length = head
            .lines()
            .find_map(|line| {
                line.split_once(':')
                    .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .map(|(_, value)| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        while buffer.len() < header_end + length {
            let n = socket.read(&mut chunk).await.unwrap();
            assert!(n > 0);
            buffer.extend_from_slice(&chunk[..n]);
            assert!(buffer.len() <= 1024 * 1024);
        }
        requests.fetch_add(1, Ordering::SeqCst);
        if !head.starts_with("POST") {
            let body = serde_json::json!({"data":[original_fixture::descriptor("fixture-model")]})
                .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
            continue;
        }
        posts.fetch_add(1, Ordering::SeqCst);
        let delta = serde_json::json!({
            "choices": [{"index": 0, "delta": {"reasoning_content": "CHILD-ACTUAL \nП\t😀"}, "finish_reason": null}]
        });
        let input: serde_json::Value =
            serde_json::from_slice(&buffer[header_end..header_end + length]).unwrap();
        let stream = if input.pointer("/tool_choice/function/name").is_some()
            || input["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["role"] == "tool")
        {
            original_fixture::tool_or_answer(&input)
        } else {
            format!("data: {delta}\n\n")
        };
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n{stream}"
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.flush().await;
        arrived.notify_one();
        hold_open.notified().await;
        let _ = socket.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_child_execution_keeps_its_lease_until_provider_cleanup() {
    const DELTA: &str = "CHILD-ACTUAL \nП\t😀";
    let fixture = Fixture::sqlite().await;
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;
    crate::projects::Projects::new(database.clone())
        .migrate()
        .await
        .unwrap();
    crate::storage::db::queries::projects::migrate(database)
        .await
        .unwrap();
    crate::storage::db::queries::providers::create_provider_tables(database)
        .await
        .unwrap();
    crate::storage::db::queries::providers::migrate_adapter_data(database)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let posts = Arc::new(AtomicUsize::new(0));
    let arrived = Arc::new(tokio::sync::Notify::new());
    let hold_open = Arc::new(tokio::sync::Notify::new());
    let server = tokio::spawn(serve_child_provider(
        listener,
        Arc::clone(&requests),
        Arc::clone(&posts),
        Arc::clone(&arrived),
        Arc::clone(&hold_open),
    ));
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let store = crate::storage::installed::DurableStore::from_test_database(
        database.clone(),
        fixture.root.clone(),
    );
    let resources = crate::resources::RuntimeResources::from_store_and_credential_store(
        store,
        credential_store.clone(),
        &fixture.root,
    )
    .unwrap();
    let handles = resources.handles.clone();
    let credentials = resources.credentials.clone();
    let caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    crate::providers::accounts::service::connect_account(
        database,
        &credentials,
        "owner",
        &ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "child-account-connect".into(),
            expected_revision: None,
            id: "child-account".into(),
            provider_id: "custom".into(),
            label: "Child fixture".into(),
            credential: serde_json::json!({
                "api_key": "fixture-only",
                "models_url": format!("{origin}/models"),
                "inference_url": format!("{origin}/chat/completions"),
                "protocol": "openai_compatible",
            })
            .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();

    accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
    let mut configuration = crate::configuration::service::load(database, caller.principal())
        .await
        .unwrap();
    configuration.preferences.subagents_enabled = true;
    configuration.set_primary_agent_prompt_text(original_fixture::CUSTOM.into());
    configuration.agents.push(StoredAgent {
        tools: None,
        id: "worker".into(),
        name: "Worker".into(),
        is_main_agent: false,
        is_subagent: true,
        description: String::new(),
        icon: String::new(),
        provider: "custom".into(),
        model: "fixture-model".into(),
        default_thinking_variant: "Default".into(),
        prompt: original_fixture::WORKER.into(),
        tail: None,
        model_selection: None,
    });
    // The original parent chose `lead`; save that real profile before capture
    // instead of minting its ID in an otherwise synthetic snapshot.
    configuration.agents.push(StoredAgent {
        tools: None,
        id: "lead".into(),
        name: "Lead".into(),
        is_main_agent: true,
        is_subagent: false,
        description: String::new(),
        icon: String::new(),
        provider: "custom".into(),
        model: "fixture-model".into(),
        default_thinking_variant: "Default".into(),
        prompt: String::new(),
        tail: None,
        model_selection: None,
    });
    crate::configuration::service::save_verified(&resources, &caller, configuration)
        .await
        .unwrap();
    let context = accepted_fixture::context(&resources, &caller);
    let intent = AgentChatIntent {
        codemode: None,
        project_directory_id: None,
        preferred_account_id: Some("child-account".into()),
        chat_id: 1,
        bot_id: None,
        access_scope: kanto_contracts::runs::access::AccessScope::WorkspaceWrite,
        mode: AgentRunMode::Build,
        prompt: "Parent fixture".into(),
        model_selection: None,
        agent_id: Some("lead".into()),
        preferred_provider_id: Some("custom".into()),
        preferred_model_id: Some("fixture-model".into()),
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: Vec::new(),
        worktree: None,
    };
    let parent = accepted_fixture::queue(&resources, &caller, intent, "parent-run").await;
    assert_eq!(parent.agent_id.as_deref(), Some("lead"));
    assert!(
        parent.catalog_revision.is_some(),
        "The original accepted parent must capture real catalog evidence"
    );
    lifecycle::mark_running(database, "parent-run")
        .await
        .unwrap();

    let child_resources = resources.clone();
    let child_parent = parent.clone();
    let mut runner = tokio::spawn(async move {
        let context = child_resources.run_context();
        let installation = crate::hooks::HookInstallation {
            events: crate::hooks::NATIVE_EVENTS.to_vec(),
            ..Default::default()
        };
        let hooks = crate::hooks::native::load(
            &child_resources,
            &child_parent,
            "parent-run",
            &installation,
        )
        .await
        .unwrap();
        crate::hooks::native::scope(
            Some(hooks),
            delegate(
                &context,
                "parent-run",
                1,
                0,
                Delegate::Subagent("worker"),
                "Do the delegated scope.",
                false,
                false,
                None,
            ),
        )
        .await
    });
    println!("child-stage: runner spawned");

    let arrived_wait = arrived.notified();
    tokio::pin!(arrived_wait);
    tokio::select! {
        _ = &mut arrived_wait => {}
        outcome = &mut runner => {
            let outcome = outcome.expect("the children::delegate task must not panic");
            panic!("the child execution finished before its provider request arrived: {outcome:?}");
        }
        _ = tokio::time::sleep(std::time::Duration::from_secs(20)) => {
            panic!("the child provider request never arrived");
        }
    }
    println!("child-stage: provider request arrived");
    let child_id: String = sqlx::query_scalar(
        "select id from agent_runs where parent_run_id='parent-run' order by rowid limit 1",
    )
    .fetch_one(
        database
            .sqlite_pool()
            .expect("fixture database uses SQLite"),
    )
    .await
    .expect("the admitted child row exists");
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    let (_, stored, _, _, _) = crate::runs::service::load_execution(database, &child_id)
        .await
        .unwrap()
        .expect("the child has its own durable admitted snapshot");
    assert_ne!(stored.chat_id, 1, "a worker has its own conversation");
    assert_eq!(stored.execution_principal.as_deref(), Some("owner"));
    assert_eq!(stored.access_scope(), parent.access_scope());
    assert_eq!(stored.catalog_revision, parent.catalog_revision);
    assert_eq!(
        stored.preferred_account_id.as_deref(),
        Some("child-account")
    );
    assert!(crate::runs::service::incomplete_snapshot_reason(&stored).is_none());
    let instructions = stored.instructions.as_deref().unwrap();
    assert_eq!(
        instructions.as_bytes(),
        original_fixture::worker_instructions(&[original_fixture::WORKER]).as_bytes()
    );
    assert_eq!(
        stored
            .configuration
            .as_ref()
            .unwrap()
            .primary_agent_prompt_text()
            .as_bytes(),
        original_fixture::CUSTOM.as_bytes()
    );
    assert_eq!(stored.prompt.as_bytes(), b"Do the delegated scope.");
    assert_eq!(stored.bot_id(), None);
    assert!(stored
        .memory_settings
        .as_ref()
        .is_none_or(|memory| !memory.settings.layers.agent));
    // Wait until the child attempt's capture has appended the received delta.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let deltas: i64 = sqlx::query_scalar(
            "select count(*) from agent_run_events where run_id=$1 and json_extract(event_json,'$.type')='thinking_delta'",
        )
        .bind(&child_id)
        .fetch_one(
            database
                .sqlite_pool()
                .expect("fixture database uses SQLite"),
        )
        .await
        .unwrap();
        if deltas == 1 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the child's received reasoning never became durable"
        );
        tokio::task::yield_now().await;
    }
    assert_eq!(
        lifecycle::status(database, &child_id).await.unwrap(),
        Some(RunLifecycleState::Running)
    );
    assert!(
        coordinator::try_acquire_run_owner(&fixture.root, &child_id)
            .unwrap()
            .is_none(),
        "the actual child execution must hold its real run-owner lease while capture is pending"
    );
    // Recovery cannot settle or project over the live child claim.
    coordinator::ensure_run_started(&context, &child_id)
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(database, &child_id).await.unwrap(),
        Some(RunLifecycleState::Running)
    );

    // Force the actual child execution task down exactly like a forced owned
    // shutdown. The child's attempt capture survives its consumer and must
    // finish from the received prefix before the JoinError rescue may claim.
    assert!(
        handles.lifecycle.abort_execution_for_run(&child_id),
        "the registered child execution is abortable"
    );
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(20), runner)
        .await
        .expect("children::delegate never returned after the forced abort")
        .expect("children::delegate must not panic");
    assert!(
        outcome.is_err(),
        "an aborted child execution must report failure, not an answer"
    );

    assert_eq!(
        lifecycle::status(database, &child_id).await.unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    let rows: Vec<String> = sqlx::query_scalar(
        "select content from messages where chat_id=(select chat_id from agent_runs where id=$1) and role='thinking' order by id",
    )
    .bind(&child_id)
    .fetch_all(
        database
            .sqlite_pool()
            .expect("fixture database uses SQLite"),
    )
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![DELTA.to_owned()],
        "the exact received prefix is kept once"
    );
    let receipts: i64 = sqlx::query_scalar(
        "select count(*) from agent_run_events where run_id=$1 and json_extract(event_json,'$.type')='thinking_completed'",
    )
    .bind(&child_id)
    .fetch_one(
        database
            .sqlite_pool()
            .expect("fixture database uses SQLite"),
    )
    .await
    .unwrap();
    assert_eq!(receipts, 1, "one receipt covers the received prefix");
    let run_starts: i64 = sqlx::query_scalar(
        "select count(*) from agent_run_events where run_id=$1 and json_extract(event_json,'$.type')='run_started'",
    )
    .bind(&child_id)
    .fetch_one(
        database
            .sqlite_pool()
            .expect("fixture database uses SQLite"),
    )
    .await
    .unwrap();
    assert_eq!(run_starts, 1, "the aborted child is never restarted");
    let tool_rows: i64 = sqlx::query_scalar("select count(*) from messages where role='tool'")
        .fetch_one(
            database
                .sqlite_pool()
                .expect("fixture database uses SQLite"),
        )
        .await
        .unwrap();
    assert_eq!(tool_rows, 0, "no tool effect is replayed after the abort");
    let tool_events = events::events_after(database, &child_id, 0).await.unwrap();
    assert!(
        !tool_events
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::ToolResult { .. })),
        "no tool frame executes or replays after abort"
    );
    assert_eq!(
        posts.load(Ordering::SeqCst),
        1,
        "the aborted child never sent a later provider request"
    );
    let parent_events = events::events_after(database, "parent-run", 0)
        .await
        .unwrap();
    assert!(
        parent_events
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::ChildRunCompleted { ok: false, .. })),
        "the parent observes the interrupted child: {parent_events:?}"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while handles.lifecycle.outstanding() != 0 && std::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        handles.lifecycle.outstanding(),
        0,
        "both the child execution and its provider cleanup retired"
    );
    hold_open.notify_waiters();
    server.abort();
}
