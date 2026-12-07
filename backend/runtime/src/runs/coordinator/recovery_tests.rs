//! Restart/replay reconciliation tests. `ensure_run_started` may replay only a
//! never-started attempt; an in-flight attempt is ambiguous after a backend
//! restart and settles interrupted, a durable cancellation settles cancelled,
//! and neither path may fabricate completion. Recovery also revalidates the
//! stored principal's current enabled grant plus applicable task/project/bot
//! grants before any provider/tool effect, settles denied work durably without
//! starting it, and keeps frozen selections instead of today's defaults.
//! Positive queued fixtures use real issued original authority in SQLite.
//! Historical missing-capture rows stay unbound; no recovery regrant.
use super::*;
use crate::credentials::store::CredentialStore;
#[path = "../admission/delegated_connectors/tests/positive_fixture.rs"]
mod original_fixture;
const ORIGINAL_DENIAL: &str = "Original accepted run authority is missing, expired, revoked or changed; no new effect was authorized. Fresh authentication cannot revive it.";
use crate::runs::{cancellation, lifecycle};
use crate::storage::db::{
    queries::runs as repo,
    test_support::{self, Fixture},
};
use kanto_contracts::runs::{AgentChatIntent, AgentEvent, AgentRunMode, RunLifecycleState};

// The two claim-window tests share one process-wide pause hook. Each holds this
// lock for its whole run, so one test's cleanup cannot clear the other's hook.
static CLAIM_WINDOW: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SNAPSHOT: &str = r#"{"chat_id":1,"prompt":"restart fixture","execution_principal":"owner"}"#;

// Deliberately unbound historical snapshot for missing-field negatives ONLY.
// Encoding a complete-looking request cannot fabricate original authority.
fn frozen_snapshot(principal: &str, project: Option<&str>, bot: Option<&str>) -> String {
    let mut request = AdmittedRunRequest::from_intent(AgentChatIntent {
        codemode: None,
        project_directory_id: project.map(str::to_owned),
        preferred_account_id: Some("frozen-account".into()),
        chat_id: 1,
        bot_id: bot.map(str::to_owned),
        access_scope: kanto_contracts::runs::access::AccessScope::WorkspaceWrite,
        mode: AgentRunMode::Build,
        prompt: "restart fixture".into(),
        model_selection: None,
        agent_id: None,
        preferred_provider_id: Some("frozen-provider".into()),
        preferred_model_id: Some("frozen-model".into()),
        thinking_variant: Some(kanto_contracts::providers::ThinkingVariant::High),
        speed_variant: Some(kanto_contracts::providers::SpeedVariant::Fast),
        attachment_ids: Vec::new(),
        worktree: None,
    });
    request.execution_principal = Some(principal.into());
    request.instructions = Some("frozen rules".into());
    request.catalog_revision = Some(7);
    request.configuration = Some(Box::new(
        kanto_contracts::configuration::Configuration::default(),
    ));
    request.encode_snapshot().unwrap()
}

async fn event_log(database: &Database, run_id: &str) -> Vec<AgentEvent> {
    crate::runs::events::events_after(database, run_id, 0)
        .await
        .unwrap()
        .into_iter()
        .map(|(_, event)| event)
        .collect()
}

fn kinds(events: &[AgentEvent]) -> (usize, usize, usize, usize, usize) {
    let count = |predicate: fn(&AgentEvent) -> bool| {
        events.iter().filter(|event| predicate(*event)).count()
    };
    (
        count(|event| matches!(event, AgentEvent::RunStarted { .. })),
        count(|event| matches!(event, AgentEvent::RunCompleted)),
        count(|event| matches!(event, AgentEvent::RunCancelled { .. })),
        count(|event| matches!(event, AgentEvent::RunInterrupted { .. })),
        count(|event| matches!(event, AgentEvent::Done)),
    )
}

fn terminal_error(events: &[AgentEvent]) -> Option<String> {
    events.iter().find_map(|event| match event {
        AgentEvent::RunFailed { message, .. } | AgentEvent::RunInterrupted { message } => {
            Some(message.clone())
        }
        _ => None,
    })
}

fn tool_starts(events: &[AgentEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, AgentEvent::ToolStarted { .. }))
        .count()
}

// Fixture-only revocation of a seeded principal. `test_support` owns the raw
// statement form; tests never write production SQL.
async fn set_owner_enabled(database: &Database, enabled: bool) {
    let statement = if enabled {
        "update users set enabled=true where id='owner'"
    } else {
        "update users set enabled=false where id='owner'"
    };
    test_support::execute(database, statement).await.unwrap();
}

async fn stored_snapshot(database: &Database, run_id: &str) -> String {
    repo::agent_run_execution(database, run_id)
        .await
        .unwrap()
        .expect("attempt exists")
        .1
}

async fn wait_terminal(database: &Database, run_id: &str) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let state = lifecycle::status(database, run_id).await.unwrap();
        if state.is_some_and(lifecycle::is_terminal) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "attempt did not settle within the fixture deadline: {state:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn dispatcher_recovers_ordinary_running_and_initial_queued_chats() {
    let fixture = Fixture::sqlite().await;
    let original = original_fixture::at(&fixture).await;
    let database = &original.resources.store.database;
    for id in ["ordinary-running", "ordinary-queued"] {
        repo::submissions::fixture::insert_agent_run(database, id, 1, SNAPSHOT)
            .await
            .unwrap();
    }
    lifecycle::mark_running(database, "ordinary-running")
        .await
        .unwrap();
    let dispatcher = crate::tasks::dispatch::Dispatcher::start(&original.context());
    wait_terminal(database, "ordinary-running").await;
    wait_terminal(database, "ordinary-queued").await;
    assert_eq!(
        lifecycle::status(database, "ordinary-running")
            .await
            .unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    assert_eq!(
        kinds(&event_log(database, "ordinary-running").await),
        (0, 0, 0, 1, 1)
    );
    // The historical queued row lacks original authority: discovery must settle
    // it rather than leave it active or replay it with a fresh login.
    assert_eq!(
        lifecycle::status(database, "ordinary-queued")
            .await
            .unwrap(),
        Some(RunLifecycleState::Failed)
    );
    original.resources.handles.lifecycle.request_stop();
    assert!(dispatcher.stop(std::time::Duration::from_secs(3)).await);
}

#[tokio::test]
async fn restart_after_upgrade_replays_only_paired_tool_calls() {
    use kanto_contracts::providers::{
        catalog::ModelProtocol,
        wire::{ChatMessage, ChatRole, NativeReplay, ToolCall},
    };

    let fixture = Fixture::sqlite().await;
    let original = original_fixture::at(&fixture).await;
    let database = &fixture.database;
    let run = "legacy-running";
    repo::submissions::fixture::insert_agent_run(database, run, 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, run).await.unwrap();
    sqlx::raw_sql(
        "insert into messages(chat_id,role,content) values(1,'user','Read the files');
         update agent_runs set user_turn_message_id=last_insert_rowid() where id='legacy-running';",
    )
    .execute(database.sqlite_pool().unwrap())
    .await
    .unwrap();

    // The assistant committed both calls, but restart happened before the
    // second tool started and before any result was written.
    let mut assistant = ChatMessage::text(ChatRole::Assistant, "I will read the files.");
    assistant.tool_calls = ["started", "never-started"]
        .into_iter()
        .map(|id| ToolCall {
            id: id.into(),
            name: "file_read".into(),
            arguments: serde_json::json!({}),
        })
        .collect();
    assistant.native = Some(NativeReplay {
        checkpoint: None,
        scope: "fixture".into(),
        model_id: "fixture".into(),
        endpoint: "fixture".into(),
        protocol: ModelProtocol::AnthropicMessages,
        items: ["started", "never-started"]
            .into_iter()
            .map(|id| serde_json::json!({"type":"tool_use","id":id,"name":"file_read","input":{}}))
            .collect(),
    });
    repo::reasoning::persist_answer_segment(
        database,
        run,
        &assistant.content,
        Some(&serde_json::to_string(&assistant).unwrap()),
    )
    .await
    .unwrap();
    crate::runs::events::append_event(
        database,
        run,
        &AgentEvent::ToolStarted {
            call_id: "started".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: None,
        },
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "delete from canonical_schema_migrations where name='message_run_attribution';
         drop index messages_run_id_idx;
         alter table messages drop column run_id;",
    )
    .execute(database.sqlite_pool().unwrap())
    .await
    .unwrap();

    crate::storage::db::migrations::canonical::migrate(database)
        .await
        .unwrap();
    ensure_run_started(&original.context(), run).await.unwrap();
    assert_eq!(
        lifecycle::status(database, run).await.unwrap(),
        Some(RunLifecycleState::Interrupted)
    );

    let request = serde_json::from_value(serde_json::json!({
        "chat_id": 1,
        "prompt": "Continue",
        "instructions": "Fixture instructions"
    }))
    .unwrap();
    let messages = crate::runs::context::preview(
        database,
        &original.resources.data_dir,
        &original.resources.handles.blobs,
        &request,
    )
    .await
    .unwrap();
    let pair = messages
        .windows(2)
        .find(|pair| pair[0].content == assistant.content)
        .unwrap();
    assert_eq!(pair[0].tool_calls.as_slice(), &assistant.tool_calls[..1]);
    let native = pair[0].native.as_ref().unwrap();
    assert_eq!(
        native.items.as_slice(),
        &assistant.native.unwrap().items[..1]
    );
    assert_eq!(pair[1].role, ChatRole::Tool);
    assert_eq!(pair[1].tool_call_id.as_deref(), Some("started"));
    assert!(pair[1].content.starts_with("Interrupted:"));
    original.close().await;
}

async fn restart_recovery_scenarios(fixture: &Fixture) {
    let original = original_fixture::at(fixture).await;
    let database = &original.resources.store.database;
    let context = original.context();
    test_support::seed_user(database, "intruder").await;

    // A running attempt may already carry an uncertain provider/tool outcome.
    repo::submissions::fixture::insert_agent_run(database, "restart-running", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, "restart-running")
        .await
        .unwrap();
    crate::runs::events::append_event(
        database,
        "restart-running",
        &AgentEvent::ToolStarted {
            call_id: "call-1".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: None,
        },
    )
    .await
    .unwrap();
    ensure_run_started(&context, "restart-running")
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(database, "restart-running")
            .await
            .unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    let (started, completed, cancelled, interrupted, done) =
        kinds(&event_log(database, "restart-running").await);
    assert_eq!(
        (started, completed, cancelled, interrupted, done),
        (0, 0, 0, 1, 1)
    );
    assert_eq!(
        crate::runs::service::inspect(database, "restart-running")
            .await
            .unwrap()
            .unwrap()
            .phase,
        kanto_contracts::runs::RunPhase::Terminal
    );
    let transcript = crate::storage::db::queries::conversations::load_chat(database, 1)
        .await
        .unwrap();
    assert!(
        transcript.iter().any(|message| message.role == "tool"
            && message.content.starts_with("Interrupted:")
            && message.tool_success.is_none()),
        "an unfinished tool must close as interrupted with an unknown outcome, not disappear or claim success"
    );

    assert_eq!(transcript.iter().filter(|message| message.role == "error" && message.content.contains("backend restart")).count(), 1);
    let events = event_log(database, "restart-running").await;
    let explanation = events
        .iter()
        .position(|event| matches!(event, AgentEvent::Error { .. }))
        .unwrap();
    let ending = events
        .iter()
        .position(|event| matches!(event, AgentEvent::RunInterrupted { .. }))
        .unwrap();
    assert!(
        explanation < ending,
        "stream readers see the explanation before stopping"
    );

    // A durable cancellation request settles cancelled on restart.
    repo::submissions::fixture::insert_agent_run(database, "restart-cancelling", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, "restart-cancelling")
        .await
        .unwrap();
    cancellation::request_cancellation(database, "restart-cancelling")
        .await
        .unwrap();
    ensure_run_started(&context, "restart-cancelling")
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(database, "restart-cancelling")
            .await
            .unwrap(),
        Some(RunLifecycleState::Cancelled)
    );
    let (started, completed, cancelled, interrupted, done) =
        kinds(&event_log(database, "restart-cancelling").await);
    assert_eq!(
        (started, completed, cancelled, interrupted, done),
        (0, 0, 1, 0, 1)
    );

    // A child whose parent worker is gone is ambiguous, not replayable.
    repo::submissions::fixture::insert_agent_run(database, "restart-parent", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, "restart-parent")
        .await
        .unwrap();
    repo::submissions::fixture::insert_agent_run_with_parent(
        database,
        "restart-child",
        1,
        SNAPSHOT,
        Some("restart-parent"),
        "restart-parent",
        1,
    )
    .await
    .unwrap();
    lifecycle::mark_running(database, "restart-child")
        .await
        .unwrap();
    ensure_run_started(&context, "restart-child").await.unwrap();
    assert_eq!(
        lifecycle::status(database, "restart-child").await.unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    assert_eq!(
        lifecycle::status(database, "restart-parent").await.unwrap(),
        Some(RunLifecycleState::Running),
        "recovering a child must not settle an active parent"
    );
    let (started, completed, cancelled, interrupted, done) =
        kinds(&event_log(database, "restart-child").await);
    assert_eq!(
        (started, completed, cancelled, interrupted, done),
        (0, 0, 0, 1, 1)
    );

    // A queued attempt missing frozen pins is incomplete authority, not a
    // request to resolve today's defaults. It settles failed with no start.
    repo::submissions::fixture::insert_agent_run(database, "restart-queued", 1, SNAPSHOT)
        .await
        .unwrap();
    ensure_run_started(&context, "restart-queued")
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(database, "restart-queued").await.unwrap(),
        Some(RunLifecycleState::Failed)
    );
    let events = event_log(database, "restart-queued").await;
    assert_eq!(
        kinds(&events),
        (0, 0, 0, 0, 1),
        "an incomplete stored snapshot must fail closed without RunStarted"
    );
    assert_eq!(tool_starts(&events), 0);
    assert!(
        terminal_error(&events).is_some_and(|message| message.contains("This run's")),
        "incomplete authority denial must be explicit: {events:?}"
    );
    assert_eq!(stored_snapshot(database, "restart-queued").await, SNAPSHOT);

    // Each missing authority/pin field denies recovery before any effect and
    // never rewrites the stored JSON.
    for (run_id, remove) in [
        ("restart-incomplete-provider", "preferred_provider_id"),
        ("restart-incomplete-model", "preferred_model_id"),
        ("restart-incomplete-account", "preferred_account_id"),
        ("restart-incomplete-catalog", "catalog_revision"),
        ("restart-incomplete-instructions", "instructions"),
        ("restart-incomplete-configuration", "configuration"),
        ("restart-unknown-access", "access_scope"),
    ] {
        let mut snapshot: serde_json::Value =
            serde_json::from_str(&frozen_snapshot("owner", None, None)).unwrap();
        snapshot.as_object_mut().unwrap().remove(remove);
        let snapshot = serde_json::to_string(&snapshot).unwrap();
        repo::submissions::fixture::insert_agent_run(database, run_id, 1, &snapshot)
            .await
            .unwrap();
        ensure_run_started(&context, run_id).await.unwrap();
        assert_eq!(
            lifecycle::status(database, run_id).await.unwrap(),
            Some(RunLifecycleState::Failed),
            "missing {remove} must fail closed"
        );
        let events = event_log(database, run_id).await;
        assert_eq!(kinds(&events), (0, 0, 0, 0, 1), "missing {remove}");
        assert_eq!(tool_starts(&events), 0, "missing {remove}");
        assert!(
            terminal_error(&events).is_some_and(|message| message.contains("This run's")),
            "missing {remove} must report incomplete authority: {events:?}"
        );
        assert_eq!(stored_snapshot(database, run_id).await, snapshot);
    }

    // A queued attempt whose principal was revoked after admission must not
    // start. It settles durably with no provider/tool effect, its frozen request
    // JSON stays byte-identical, and a second reconciliation is a no-op.
    original.queue("restart-revoked").await;
    original.queue("restart-revoked-cancel").await;
    let revoked = stored_snapshot(database, "restart-revoked").await;
    let revoked_cancel = stored_snapshot(database, "restart-revoked-cancel").await;
    crate::runs::service::require_current_authority(database, "restart-revoked")
        .await
        .unwrap();
    set_owner_enabled(database, false).await;
    ensure_run_started(&context, "restart-revoked")
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(database, "restart-revoked")
            .await
            .unwrap(),
        Some(RunLifecycleState::Failed)
    );
    let events = event_log(database, "restart-revoked").await;
    assert_eq!(
        kinds(&events),
        (0, 0, 0, 0, 1),
        "denied work must not start"
    );
    assert_eq!(tool_starts(&events), 0, "denied work must not run tools");
    assert!(
        terminal_error(&events).as_deref() == Some(ORIGINAL_DENIAL),
        "original epoch revocation must be the exact denial: {events:?}"
    );
    assert_eq!(stored_snapshot(database, "restart-revoked").await, revoked);
    assert!(
        !context
            .handles
            .running_runs
            .lock()
            .unwrap()
            .contains("restart-revoked"),
        "denied work must not be registered as running"
    );
    ensure_run_started(&context, "restart-revoked")
        .await
        .unwrap();
    assert_eq!(
        event_log(database, "restart-revoked").await.len(),
        events.len(),
        "denied work is settled once, never silently retried"
    );

    // Cancellation/cleanup stays possible after revocation: the request settles
    // cancelled without granting any new execution effect.
    cancellation::request_cancellation(database, "restart-revoked-cancel")
        .await
        .unwrap();
    ensure_run_started(&context, "restart-revoked-cancel")
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(database, "restart-revoked-cancel")
            .await
            .unwrap(),
        Some(RunLifecycleState::Cancelled)
    );
    let events = event_log(database, "restart-revoked-cancel").await;
    assert_eq!(kinds(&events), (0, 0, 1, 0, 1));
    assert_eq!(tool_starts(&events), 0);
    assert_eq!(
        stored_snapshot(database, "restart-revoked-cancel").await,
        revoked_cancel
    );
    set_owner_enabled(database, true).await;
    assert!(
        original.caller.verify().await.is_err(),
        "owner A-B-A cannot restore an old login epoch"
    );
    let fresh = original.fresh().await;
    let fresh_context = original
        .resources
        .run_context()
        .with_authenticated_admission(fresh.clone());

    // A task grant that no longer belongs to the stored principal denies new
    // effects and commits the terminal task result in the same settlement.
    let accepted_task = crate::runs::admission::admit_task(
        &fresh_context,
        fresh.principal(),
        &original_fixture::task("denied-op"),
    )
    .await
    .unwrap();
    let task_run = accepted_task.run_id.as_str();
    let task_denied = stored_snapshot(database, task_run).await;
    crate::runs::service::require_current_authority(database, task_run)
        .await
        .unwrap();
    test_support::execute(
        database,
        "update task_executions set principal_id='intruder' where operation_id='denied-op'",
    )
    .await
    .unwrap();
    ensure_run_started(&context, task_run).await.unwrap();
    assert_eq!(
        lifecycle::status(database, task_run).await.unwrap(),
        Some(RunLifecycleState::Failed)
    );
    let events = event_log(database, task_run).await;
    assert_eq!(kinds(&events), (0, 0, 0, 0, 1));
    assert_eq!(tool_starts(&events), 0);
    assert!(
        terminal_error(&events).as_deref()
            == Some("Run task authority is no longer valid; the attempt was not started."),
        "task denial must be explicit: {events:?}"
    );
    assert_eq!(stored_snapshot(database, task_run).await, task_denied);
    let result = crate::storage::db::queries::tasks::delivery::find_result(
        database,
        accepted_task.task_id,
        "intruder",
    )
    .await
    .unwrap()
    .expect("denied task settlement commits its result outbox");
    assert_eq!(
        result.execution_status,
        kanto_contracts::tasks::TaskExecutionStatus::Failed
    );

    // A project grant that does not belong to the stored principal denies new
    // effects instead of opening an unauthorized directory.
    #[cfg(unix)]
    {
        crate::projects::Projects::new(database.clone())
            .migrate()
            .await
            .unwrap();
        let project_path = std::env::temp_dir().join(format!(
            "kanto-original-recovery-project-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir(&project_path).unwrap();
        let selection = crate::projects::selection::select(
            database,
            fresh.principal(),
            kanto_contracts::projects::ProjectTarget::Directory(
                project_path.to_str().unwrap().into(),
            ),
            None,
        )
        .await
        .unwrap();
        let directory = selection.directory.unwrap();
        let mut intent = original_fixture::intent();
        intent.project_directory_id = Some(directory.id);
        crate::configuration::queue_saved_chat_fixture(
            &fresh_context,
            intent,
            "restart-project-grant",
        )
        .await
        .unwrap();
        let project_denied = stored_snapshot(database, "restart-project-grant").await;
        crate::runs::service::require_current_authority(database, "restart-project-grant")
            .await
            .unwrap();
        test_support::execute(
            database,
            "update workspaces set principal_id='intruder' where principal_id='owner'",
        )
        .await
        .unwrap();
        ensure_run_started(&context, "restart-project-grant")
            .await
            .unwrap();
        assert_eq!(
            lifecycle::status(database, "restart-project-grant")
                .await
                .unwrap(),
            Some(RunLifecycleState::Failed)
        );
        let events = event_log(database, "restart-project-grant").await;
        assert_eq!(kinds(&events), (0, 0, 0, 0, 1));
        assert_eq!(tool_starts(&events), 0);
        assert!(
            terminal_error(&events).as_deref() == Some(ORIGINAL_DENIAL),
            "project denial must be explicit: {events:?}"
        );
        assert_eq!(
            stored_snapshot(database, "restart-project-grant").await,
            project_denied
        );
        // Restore equal current labels only to prove that the original project
        // epoch cannot be regranted by an A-B-A owner transition.
        test_support::execute(
            database,
            "update workspaces set principal_id='owner' where principal_id='intruder'",
        )
        .await
        .unwrap();
        assert!(
            crate::runs::service::require_current_authority(database, "restart-project-grant")
                .await
                .is_err()
        );
        let settled = event_log(database, "restart-project-grant").await;
        ensure_run_started(&context, "restart-project-grant")
            .await
            .unwrap();
        assert_eq!(event_log(database, "restart-project-grant").await, settled);
        std::fs::remove_dir_all(project_path).unwrap();
    }

    // A bot whose ownership moved away from the stored principal denies new
    // effects instead of resuming the thread under a foreign identity.
    crate::storage::db::migrations::bots::migrate(database)
        .await
        .unwrap();
    let bot = crate::bots::create(
        database,
        fresh.principal(),
        &kanto_contracts::bots::NewBot {
            id: None,
            memory: None,
            secrets: Vec::new(),

            name: "denied bot".into(),
            icon: String::new(),
            avatar_seed: String::new(),
            instructions: String::new(),
            agent_id: kanto_contracts::configuration::SISYPHUS_AGENT_ID.into(),
            model_selection: None,
            provider: String::new(),
            model: String::new(),
            thinking_variant: String::new(),
            engine: Default::default(),
            projects: Default::default(),
            ask_first: vec![kanto_contracts::bots::BotScope::Commands],
            tag: None,
            browser: false,
        },
    )
    .await
    .unwrap();
    let mut intent = original_fixture::intent();
    intent.bot_id = Some(bot.id);
    crate::configuration::queue_saved_chat_fixture(&fresh_context, intent, "restart-bot-grant")
        .await
        .unwrap();
    let bot_denied = stored_snapshot(database, "restart-bot-grant").await;
    crate::runs::service::require_current_authority(database, "restart-bot-grant")
        .await
        .unwrap();
    test_support::execute(
        database,
        "update bots set principal_id='intruder' where principal_id='owner'",
    )
    .await
    .unwrap();
    ensure_run_started(&context, "restart-bot-grant")
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(database, "restart-bot-grant")
            .await
            .unwrap(),
        Some(RunLifecycleState::Failed)
    );
    let events = event_log(database, "restart-bot-grant").await;
    assert_eq!(kinds(&events), (0, 0, 0, 0, 1));
    assert_eq!(tool_starts(&events), 0);
    assert!(
        terminal_error(&events).as_deref() == Some(ORIGINAL_DENIAL),
        "bot denial must be explicit: {events:?}"
    );
    assert_eq!(
        stored_snapshot(database, "restart-bot-grant").await,
        bot_denied
    );
    test_support::execute(
        database,
        "update bots set principal_id='owner' where principal_id='intruder'",
    )
    .await
    .unwrap();
    assert!(
        crate::runs::service::require_current_authority(database, "restart-bot-grant")
            .await
            .is_err()
    );
    let settled = event_log(database, "restart-bot-grant").await;
    ensure_run_started(&context, "restart-bot-grant")
        .await
        .unwrap();
    assert_eq!(event_log(database, "restart-bot-grant").await, settled);

    // An allowed restart keeps the frozen selections even when the chat's
    // current runtime selection has changed. Recovery returns the stored pins,
    // the run starts once, and the historical request JSON is never rewritten.
    let accepted = crate::configuration::queue_saved_chat_fixture(
        &fresh_context,
        original_fixture::intent(),
        "restart-frozen-selection",
    )
    .await
    .unwrap();
    let frozen_selection = stored_snapshot(database, "restart-frozen-selection").await;
    let original_request =
        crate::runs::context::AdmittedRunRequest::decode_stored_snapshot(&frozen_selection)
            .unwrap();
    let mut tx = database.transaction().await.unwrap();
    crate::storage::db::queries::runs::chat_admission::save_runtime_selection(
        &mut tx,
        accepted.chat_id,
        "",
        "today-provider",
        "today-model",
        "high",
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let recovered =
        crate::runs::service::load_recovered_execution(database, "restart-frozen-selection")
            .await
            .unwrap()
            .expect("the queued attempt still exists");
    assert!(
        recovered.denial.is_none(),
        "an enabled principal with unchanged grants must recover: {:?}",
        recovered.denial
    );
    let request = &recovered.execution.1;
    assert_eq!(
        request, &original_request,
        "every frozen pin/role/byte survives changed current defaults"
    );
    assert_eq!(request.preferred_provider_id(), Some("custom"));
    assert_eq!(request.preferred_model_id(), Some("original-model"));
    assert_eq!(request.preferred_account_id(), Some("original-account"));
    assert!(request.catalog_revision.is_some());
    assert!(request.speed_variant.is_none());
    ensure_run_started(&context, "restart-frozen-selection")
        .await
        .unwrap();
    wait_terminal(database, "restart-frozen-selection").await;
    let events = event_log(database, "restart-frozen-selection").await;
    assert_eq!(kinds(&events).0, 1, "allowed recovery starts exactly once");
    assert_eq!(
        stored_snapshot(database, "restart-frozen-selection").await,
        frozen_selection,
        "recovery must never overwrite the historical request JSON"
    );
    assert_eq!(
        lifecycle::status(database, "restart-frozen-selection")
            .await
            .unwrap(),
        Some(RunLifecycleState::Completed)
    );
    assert_eq!(original.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    ensure_run_started(&context, "restart-frozen-selection")
        .await
        .unwrap();
    assert_eq!(
        original.calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "recovery never replays/debits a completed original"
    );
    original.close().await;
}

#[tokio::test]
async fn restart_recovery_scenarios_on_sqlite() {
    restart_recovery_scenarios(&Fixture::sqlite().await).await;
}

// Equal complete JSON is not independently accepted provenance. A historical
// row lacking original capture stays blocked even with a genuinely fresh login.
#[tokio::test]
async fn complete_historical_snapshot_cannot_borrow_original_capture_or_fresh_login() {
    let original = original_fixture::fixture().await;
    let database = &original.resources.store.database;
    let accepted = original.queue("bound-original").await;
    let snapshot = stored_snapshot(database, &accepted.run_id).await;
    let request =
        crate::runs::context::AdmittedRunRequest::decode_stored_snapshot(&snapshot).unwrap();
    crate::runs::service::require_current_authority(database, &accepted.run_id)
        .await
        .unwrap();
    repo::submissions::fixture::insert_agent_run(
        database,
        "historically-unbound",
        request.chat_id,
        &snapshot,
    )
    .await
    .unwrap();
    let fresh = original.fresh().await;
    let observer = original
        .resources
        .run_context()
        .with_authenticated_admission(fresh);
    let recovered =
        crate::runs::service::load_recovered_execution(database, "historically-unbound")
            .await
            .unwrap()
            .unwrap();
    assert_eq!(recovered.denial, Some(ORIGINAL_DENIAL));
    ensure_run_started(&observer, "historically-unbound")
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(database, "historically-unbound")
            .await
            .unwrap(),
        Some(RunLifecycleState::Failed)
    );
    let events = event_log(database, "historically-unbound").await;
    assert_eq!(kinds(&events), (0, 0, 0, 0, 1));
    assert_eq!(tool_starts(&events), 0);
    assert_eq!(terminal_error(&events).as_deref(), Some(ORIGINAL_DENIAL));
    assert_eq!(
        stored_snapshot(database, "historically-unbound").await,
        snapshot
    );
    ensure_run_started(&observer, "historically-unbound")
        .await
        .unwrap();
    assert_eq!(event_log(database, "historically-unbound").await, events);
    assert_eq!(original.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(
        lifecycle::status(database, &accepted.run_id).await.unwrap(),
        Some(RunLifecycleState::Queued)
    );
    crate::runs::service::require_current_authority(database, &accepted.run_id)
        .await
        .unwrap();
    original.close().await;
}

// Durable subtree cancellation outranks parent-loss interruption and restart
// ambiguity. A cancelling child whose parent worker is gone settles cancelled
// exactly once, keeps its started-tool event and never replays; a restart
// interruption of a separately-cancelled child reports cancelled too.
async fn subtree_cancellation_precedence_scenarios(fixture: &Fixture) {
    let database = &fixture.database;
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let credentials =
        crate::credentials::CredentialCustody::new(credential_store.clone(), Default::default());
    let blobs = crate::attachments::blob_store::BlobStore::from_effective_config(
        &fixture.root,
        &credential_store,
    )
    .unwrap();
    let context = RunContext::new(
        database,
        &fixture.root,
        &credential_store,
        &credentials,
        crate::resources::RuntimeHandles::new(blobs),
    );
    test_support::seed_user(database, "owner").await;
    // Parent and child run, the user cancels the subtree, then the parent
    // worker is gone. Recovering the child must honor the durable cancellation.
    repo::submissions::fixture::insert_agent_run(database, "subtree-parent", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, "subtree-parent")
        .await
        .unwrap();
    repo::submissions::fixture::insert_agent_run_with_parent(
        database,
        "subtree-child",
        1,
        SNAPSHOT,
        Some("subtree-parent"),
        "subtree-parent",
        1,
    )
    .await
    .unwrap();
    lifecycle::mark_running(database, "subtree-child")
        .await
        .unwrap();
    crate::runs::events::append_event(
        database,
        "subtree-child",
        &AgentEvent::ToolStarted {
            call_id: "subtree-call".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: None,
        },
    )
    .await
    .unwrap();
    assert!(
        cancellation::request_cancellation(database, "subtree-parent")
            .await
            .unwrap()
    );
    assert_eq!(
        lifecycle::status(database, "subtree-child").await.unwrap(),
        Some(RunLifecycleState::Cancelling)
    );
    ensure_run_started(&context, "subtree-child").await.unwrap();
    assert_eq!(
        lifecycle::status(database, "subtree-child").await.unwrap(),
        Some(RunLifecycleState::Cancelled)
    );
    assert_eq!(
        lifecycle::status(database, "subtree-parent").await.unwrap(),
        Some(RunLifecycleState::Cancelling),
        "recovering a child must not settle its cancelling parent"
    );
    let inspection = crate::runs::service::inspect(database, "subtree-child")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(inspection.status, RunLifecycleState::Cancelled);
    assert_eq!(inspection.phase, kanto_contracts::runs::RunPhase::Terminal);
    let events = event_log(database, "subtree-child").await;
    assert_eq!(
        kinds(&events),
        (0, 0, 1, 0, 1),
        "cancellation settles once with no replay: {events:?}"
    );
    assert_eq!(
        tool_starts(&events),
        1,
        "the started-tool event is preserved, not erased"
    );
    ensure_run_started(&context, "subtree-child").await.unwrap();
    assert_eq!(
        event_log(database, "subtree-child").await.len(),
        events.len(),
        "a terminal cancellation is never replayed or re-settled"
    );

    // A backend restart interrupts the ambiguous running root; its separately
    // cancelled child still settles cancelled and reports cancelled tools.
    repo::submissions::fixture::insert_agent_run(database, "restart-cancel-root", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, "restart-cancel-root")
        .await
        .unwrap();
    repo::submissions::fixture::insert_agent_run_with_parent(
        database,
        "restart-cancel-child",
        1,
        SNAPSHOT,
        Some("restart-cancel-root"),
        "restart-cancel-root",
        1,
    )
    .await
    .unwrap();
    lifecycle::mark_running(database, "restart-cancel-child")
        .await
        .unwrap();
    crate::runs::events::append_event(
        database,
        "restart-cancel-child",
        &AgentEvent::ToolStarted {
            call_id: "cancel-child-call".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: None,
        },
    )
    .await
    .unwrap();
    assert!(
        cancellation::request_cancellation(database, "restart-cancel-child")
            .await
            .unwrap()
    );
    assert_eq!(
        lifecycle::status(database, "restart-cancel-root")
            .await
            .unwrap(),
        Some(RunLifecycleState::Running),
        "direct child cancellation does not cancel the parent"
    );
    ensure_run_started(&context, "restart-cancel-root")
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(database, "restart-cancel-root")
            .await
            .unwrap(),
        Some(RunLifecycleState::Interrupted),
        "parent loss without cancellation stays interrupted"
    );
    assert_eq!(
        lifecycle::status(database, "restart-cancel-child")
            .await
            .unwrap(),
        Some(RunLifecycleState::Cancelled)
    );
    assert_eq!(
        kinds(&event_log(database, "restart-cancel-root").await),
        (0, 0, 0, 1, 1)
    );
    assert_eq!(
        kinds(&event_log(database, "restart-cancel-child").await),
        (0, 0, 1, 0, 1)
    );
    let transcript = crate::storage::db::queries::conversations::load_chat(database, 1)
        .await
        .unwrap();
    assert!(
        transcript.iter().any(|message| message.role == "tool"
            && message.tool_name.as_deref() == Some("file_read")
            && message.content.starts_with("Cancelled:")
            && message.tool_success.is_none()),
        "a cancelled child's unfinished tool reports cancellation, not interruption: {transcript:?}"
    );
}

#[tokio::test]
async fn subtree_cancellation_precedence_on_sqlite() {
    subtree_cancellation_precedence_scenarios(&Fixture::sqlite().await).await;
}

// Runtime shutdown is enforced at the real admission boundary: a queued
// attempt whose owning runtime stopped is not started, stays replayable for
// the next owner, and leaves no event, owner file or in-process registration.
#[tokio::test]
async fn stopped_runtime_does_not_start_recovered_work() {
    let fixture = Fixture::sqlite().await;
    let original = original_fixture::at(&fixture).await;
    let database = &original.resources.store.database;
    let context = original.context();
    // Genuine common preparation and original writer proof precede physical
    // stop. Missing historical capture cannot masquerade as this positive.
    // The real common admission emits ChatCreated for chat0. This original
    // no-new-event stop probe uses the already present authorized fixture chat,
    // not a newly created chat or a hand-inserted/unbound execution snapshot.
    original
        .queue_intent(
            AgentChatIntent {
                codemode: None,
                chat_id: 1,
                ..original_fixture::intent()
            },
            "stopping-queued",
        )
        .await;
    crate::runs::service::require_current_authority(database, "stopping-queued")
        .await
        .unwrap();
    let snapshot = stored_snapshot(database, "stopping-queued").await;
    context.handles.lifecycle.request_stop();

    ensure_run_started(&context, "stopping-queued")
        .await
        .unwrap();

    assert_eq!(
        lifecycle::status(database, "stopping-queued")
            .await
            .unwrap(),
        Some(RunLifecycleState::Queued),
        "queued work stays admitted for the next owner instead of starting"
    );
    assert_eq!(event_log(database, "stopping-queued").await.len(), 0);
    assert!(
        !context
            .handles
            .running_runs
            .lock()
            .unwrap()
            .contains("stopping-queued"),
        "stopped admission must not register a run owner"
    );
    assert!(!fixture
        .root
        .join("run-owners/stopping-queued.lock")
        .exists());
    assert_eq!(context.handles.lifecycle.outstanding(), 0);
    assert_eq!(stored_snapshot(database, "stopping-queued").await, snapshot);
    assert_eq!(original.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    original.close().await;
}

// A live owner's run lock excludes recovery even when this process has no
// registry entry for the run (the cross-process case). The caller must not
// materialize pending deltas, append a receipt, mark running or settle. After
// the holder releases, recovery materializes the exact text once and settles
// the ambiguous run; a run the holder already settled is never replayed.
#[tokio::test]
async fn held_run_owner_lock_excludes_recovery_until_the_claim_is_released() {
    let fixture = Fixture::sqlite().await;
    let database = &fixture.database;
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let credentials =
        crate::credentials::CredentialCustody::new(credential_store.clone(), Default::default());
    let blobs = crate::attachments::blob_store::BlobStore::from_effective_config(
        &fixture.root,
        &credential_store,
    )
    .unwrap();
    let context = RunContext::new(
        database,
        &fixture.root,
        &credential_store,
        &credentials,
        crate::resources::RuntimeHandles::new(blobs),
    );
    test_support::seed_user(database, "owner").await;
    repo::submissions::fixture::insert_agent_run(database, "owned-running", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, "owned-running")
        .await
        .unwrap();
    crate::runs::events::append_event(
        database,
        "owned-running",
        &AgentEvent::ThinkingDelta {
            text: "OWNED-TEXT".into(),
        },
    )
    .await
    .unwrap();

    let held = try_acquire_run_owner(&fixture.root, "owned-running")
        .unwrap()
        .expect("the fixture must win the free owner lock");
    ensure_run_started(&context, "owned-running").await.unwrap();
    assert_eq!(
        lifecycle::status(database, "owned-running").await.unwrap(),
        Some(RunLifecycleState::Running),
        "a held run owner must not be settled by a second caller"
    );
    assert_eq!(
        event_log(database, "owned-running").await.len(),
        1,
        "a blocked caller must not append a receipt or terminal event"
    );
    let transcript = crate::storage::db::queries::conversations::load_chat(database, 1)
        .await
        .unwrap();
    assert!(
        transcript.iter().all(|message| message.role != "thinking"),
        "no recovery row may be written over a live owner's segment"
    );

    // Releasing the claim lets a real recovery materialize the exact text and
    // settle the ambiguous run without replaying it.
    drop(held);
    ensure_run_started(&context, "owned-running").await.unwrap();
    assert_eq!(
        lifecycle::status(database, "owned-running").await.unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    let thinking = crate::storage::db::queries::conversations::load_chat(database, 1)
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.role == "thinking")
        .map(|message| message.content)
        .collect::<Vec<_>>();
    assert_eq!(thinking, vec!["OWNED-TEXT"]);
    let events = event_log(database, "owned-running").await;
    assert_eq!(
        kinds(&events),
        (0, 0, 0, 1, 1),
        "the released run is settled without a replay: {events:?}"
    );

    // A run the holder settled while the claim was unavailable is terminal when
    // the next caller re-reads it, so it is never replayed.
    repo::submissions::fixture::insert_agent_run(database, "owned-terminal", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, "owned-terminal")
        .await
        .unwrap();
    let held = try_acquire_run_owner(&fixture.root, "owned-terminal")
        .unwrap()
        .expect("the fixture must win the second free owner lock");
    lifecycle::settle(
        database,
        "owned-terminal",
        lifecycle::TerminalStatus::Completed,
        None,
    )
    .await
    .unwrap();
    let before = event_log(database, "owned-terminal").await;
    drop(held);
    ensure_run_started(&context, "owned-terminal")
        .await
        .unwrap();
    assert_eq!(event_log(database, "owned-terminal").await, before);
}

// Parent-first restart recovery must reconcile each descendant's received
// reasoning under the child's own owner claim before terminalizing it. A
// descendant materialization failure leaves the child (and the retryable
// parent recovery) nonterminal; once the fault clears, one exact row and one
// receipt are committed and no provider or tool work is replayed.
#[tokio::test]
async fn parent_first_recovery_materializes_descendant_reasoning_before_settling() {
    let fixture = Fixture::sqlite().await;
    let database = &fixture.database;
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let credentials =
        crate::credentials::CredentialCustody::new(credential_store.clone(), Default::default());
    let blobs = crate::attachments::blob_store::BlobStore::from_effective_config(
        &fixture.root,
        &credential_store,
    )
    .unwrap();
    let context = RunContext::new(
        database,
        &fixture.root,
        &credential_store,
        &credentials,
        crate::resources::RuntimeHandles::new(blobs),
    );
    test_support::seed_user(database, "owner").await;
    repo::submissions::fixture::insert_agent_run(database, "recover-parent", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, "recover-parent")
        .await
        .unwrap();
    repo::submissions::fixture::insert_agent_run_with_parent(
        database,
        "recover-child",
        1,
        SNAPSHOT,
        Some("recover-parent"),
        "recover-parent",
        1,
    )
    .await
    .unwrap();
    lifecycle::mark_running(database, "recover-child")
        .await
        .unwrap();
    // Whitespace-only received reasoning still counts as received text; the
    // recovery path must not trim it away.
    crate::runs::events::append_event(
        database,
        "recover-child",
        &AgentEvent::ThinkingDelta {
            text: " \nCHILD-REASONING\t".into(),
        },
    )
    .await
    .unwrap();

    test_support::execute(
        database,
        "create trigger fixture_reject_descendant_receipt before insert on agent_run_events when new.event_json like '%thinking_completed%' begin select raise(abort,'fixture descendant receipt fault'); end",
    )
    .await
    .unwrap();
    let error = ensure_run_started(&context, "recover-parent")
        .await
        .expect_err("the refused descendant receipt must fail the parent recovery");
    assert!(
        format!("{error:#}").contains("fixture descendant receipt fault"),
        "unexpected failure: {error:#}"
    );
    assert_eq!(
        lifecycle::status(database, "recover-parent").await.unwrap(),
        Some(RunLifecycleState::Running),
        "a failed descendant write must not terminalize the parent recovery"
    );
    assert_eq!(
        lifecycle::status(database, "recover-child").await.unwrap(),
        Some(RunLifecycleState::Running),
        "the child must stay retryable instead of being settled ahead of its text"
    );
    let transcript = crate::storage::db::queries::conversations::load_chat(database, 1)
        .await
        .unwrap();
    assert!(
        transcript.iter().all(|message| message.role != "thinking"),
        "a failed receipt must not leave a partial transcript row"
    );

    test_support::execute(database, "drop trigger fixture_reject_descendant_receipt")
        .await
        .unwrap();
    ensure_run_started(&context, "recover-parent")
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(database, "recover-parent").await.unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    assert_eq!(
        lifecycle::status(database, "recover-child").await.unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    let thinking = crate::storage::db::queries::conversations::load_chat(database, 1)
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.role == "thinking")
        .map(|message| message.content)
        .collect::<Vec<_>>();
    assert_eq!(
        thinking,
        vec![" \nCHILD-REASONING\t"],
        "the retained descendant text is materialized exactly once"
    );
    ensure_run_started(&context, "recover-parent")
        .await
        .unwrap();
    let child_rows = crate::storage::db::queries::conversations::load_chat(database, 1)
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.role == "thinking")
        .count();
    assert_eq!(child_rows, 1, "the retry must not duplicate the child row");
    let events = event_log(database, "recover-child").await;
    assert_eq!(
        kinds(&events),
        (0, 0, 0, 1, 1),
        "descendant reasoning is settled without replay: {events:?}"
    );
}

async fn recovery_thinking_rows(database: &Database, chat_id: i64) -> Vec<String> {
    sqlx::query_as::<_, (String, String)>(
        "select role,content from messages where chat_id=$1 and role='thinking' order by id",
    )
    .bind(chat_id)
    .fetch_all(
        database
            .sqlite_pool()
            .expect("fixture database uses SQLite"),
    )
    .await
    .unwrap()
    .into_iter()
    .map(|(_, content)| content)
    .collect()
}

async fn recovery_receipt_count(database: &Database, run_id: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from agent_run_events where run_id=$1 and json_extract(event_json,'$.type')='thinking_completed'",
    )
    .bind(run_id)
    .fetch_one(
        database
            .sqlite_pool()
            .expect("fixture database uses SQLite"),
    )
    .await
    .unwrap()
}

// Decisive regression for the recovery ownership window: pause one recovery
// caller after its cheap fast-path reads but before its owner claim, let a
// live owner claim the same run inside that window and emit its durable
// reasoning delta (not yet receipted), then resume the caller. The resumed
// caller must lose the claim before projecting anything; only the live
// owner's later materialization may write the row. Under the earlier ordering
// (recovery scan/materialize before claiming) the resumed caller committed
// the live prefix as a second row and receipt.
#[tokio::test]
async fn recovery_cannot_project_when_a_live_owner_claims_inside_the_fast_path_window() {
    let fixture = Fixture::sqlite().await;
    let database = &fixture.database;
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let credentials =
        crate::credentials::CredentialCustody::new(credential_store.clone(), Default::default());
    let blobs = crate::attachments::blob_store::BlobStore::from_effective_config(
        &fixture.root,
        &credential_store,
    )
    .unwrap();
    let context = RunContext::new(
        database,
        &fixture.root,
        &credential_store,
        &credentials,
        crate::resources::RuntimeHandles::new(blobs),
    );
    test_support::seed_user(database, "owner").await;
    repo::submissions::fixture::insert_agent_run(database, "window-run", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, "window-run")
        .await
        .unwrap();

    let _window = CLAIM_WINDOW.lock().await;
    let hook = crate::runs::coordinator::recovery_hooks::install_before_claim_hook("window-run");
    let recovery = ensure_run_started(&context, "window-run");
    tokio::pin!(recovery);
    let arrived = hook.arrived.notified();
    tokio::pin!(arrived);
    tokio::select! {
        _ = &mut arrived => {}
        result = &mut recovery => panic!("recovery left the fast-path window early: {result:?}"),
    }

    // The live owner claims inside the window and emits its durable delta, but
    // has not yet materialized the segment when the recovery caller resumes.
    let live_owner = try_acquire_run_owner(&fixture.root, "window-run")
        .unwrap()
        .expect("the fixture must win the free owner lock inside the window");
    crate::runs::events::append_event(
        database,
        "window-run",
        &AgentEvent::ThinkingDelta {
            text: "WINDOW-LIVE-PREFIX".into(),
        },
    )
    .await
    .unwrap();

    // Resume the recovery caller while the live owner still holds the claim and
    // the delta has no receipt yet. A caller that scans/materializes before
    // claiming would commit the live prefix as a second row here.
    hook.release.notify_one();
    (&mut recovery)
        .await
        .expect("a losing recovery caller returns without projecting");
    assert_eq!(
        lifecycle::status(database, "window-run").await.unwrap(),
        Some(RunLifecycleState::Running),
        "the losing caller must not settle under the live owner"
    );
    assert!(
        recovery_thinking_rows(database, 1).await.is_empty(),
        "the losing caller must not project the live owner's unreceipted prefix"
    );
    assert_eq!(recovery_receipt_count(database, "window-run").await, 0);

    // The live owner now materializes its own segment exactly once.
    crate::storage::db::queries::runs::reasoning::persist_thinking_segment(
        database,
        "window-run",
        "WINDOW-LIVE-PREFIX",
    )
    .await
    .unwrap();
    assert_eq!(
        recovery_thinking_rows(database, 1).await,
        vec!["WINDOW-LIVE-PREFIX"],
        "the live owner's segment must remain the only row"
    );
    assert_eq!(recovery_receipt_count(database, "window-run").await, 1);

    drop(live_owner);
    crate::runs::coordinator::recovery_hooks::remove_before_claim_hook();
    // The next recovery observes the durable receipt and never duplicates it.
    ensure_run_started(&context, "window-run").await.unwrap();
    assert_eq!(
        lifecycle::status(database, "window-run").await.unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    assert_eq!(
        recovery_thinking_rows(database, 1).await,
        vec!["WINDOW-LIVE-PREFIX"]
    );
    assert_eq!(recovery_receipt_count(database, "window-run").await, 1);
}

// The same claim window, but the fresh state is already resolved: a caller
// resumed after the owner terminalized the run inside the window must not
// materialize, settle or replay it. The event log is byte-identical across a
// follow-up recovery.
#[tokio::test]
async fn recovery_observes_a_run_terminalized_inside_the_fast_path_window_without_replay() {
    let fixture = Fixture::sqlite().await;
    let database = &fixture.database;
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let credentials =
        crate::credentials::CredentialCustody::new(credential_store.clone(), Default::default());
    let blobs = crate::attachments::blob_store::BlobStore::from_effective_config(
        &fixture.root,
        &credential_store,
    )
    .unwrap();
    let context = RunContext::new(
        database,
        &fixture.root,
        &credential_store,
        &credentials,
        crate::resources::RuntimeHandles::new(blobs),
    );
    test_support::seed_user(database, "owner").await;
    repo::submissions::fixture::insert_agent_run(database, "window-terminal", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(database, "window-terminal")
        .await
        .unwrap();

    let _window = CLAIM_WINDOW.lock().await;
    let hook =
        crate::runs::coordinator::recovery_hooks::install_before_claim_hook("window-terminal");
    let recovery = ensure_run_started(&context, "window-terminal");
    tokio::pin!(recovery);
    let arrived = hook.arrived.notified();
    tokio::pin!(arrived);
    tokio::select! {
        _ = &mut arrived => {}
        result = &mut recovery => panic!("recovery left the fast-path window early: {result:?}"),
    }

    let live_owner = try_acquire_run_owner(&fixture.root, "window-terminal")
        .unwrap()
        .expect("the fixture must win the free owner lock inside the window");
    lifecycle::settle(
        database,
        "window-terminal",
        lifecycle::TerminalStatus::Completed,
        None,
    )
    .await
    .unwrap();
    let before = event_log(database, "window-terminal").await;
    assert_eq!(kinds(&before), (0, 1, 0, 0, 1));

    hook.release.notify_one();
    (&mut recovery)
        .await
        .expect("a terminal run is observed, not replayed");
    assert_eq!(
        lifecycle::status(database, "window-terminal")
            .await
            .unwrap(),
        Some(RunLifecycleState::Completed)
    );
    assert_eq!(event_log(database, "window-terminal").await, before);

    drop(live_owner);
    crate::runs::coordinator::recovery_hooks::remove_before_claim_hook();
    ensure_run_started(&context, "window-terminal")
        .await
        .unwrap();
    assert_eq!(
        event_log(database, "window-terminal").await,
        before,
        "a terminal run is never replayed by a later recovery"
    );
}

// Deterministic stale-open regression: a claimant that opened the owner file
// just before the previous owner unlinked it must not lock the orphan and
// appear to own the path while another caller already owns the replacement.
// The test-only pause sits exactly between that open and the lock.
#[test]
fn stale_open_owner_descriptor_cannot_become_a_second_owner() {
    let root = std::env::temp_dir().join(format!(
        "kanto-stale-owner-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let first = try_acquire_run_owner(&root, "stale-owner")
        .unwrap()
        .expect("the fixture claims the free owner file");
    let hook =
        crate::runs::coordinator::recovery_hooks::install_after_owner_open_hook("stale-owner");
    let claimant = std::thread::spawn({
        let root = root.clone();
        move || try_acquire_run_owner(&root, "stale-owner")
    });
    hook.opened
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the stale claimant must open the owner file before locking it");
    crate::runs::coordinator::recovery_hooks::remove_after_owner_open_hook();
    // Release the first owner and let a replacement claim the new live file
    // before the stale claimant takes its lock.
    drop(first);
    let replacement = try_acquire_run_owner(&root, "stale-owner")
        .unwrap()
        .expect("the replacement owner claims the live path");
    hook.release
        .send(())
        .expect("the stale claimant is still waiting for its release");
    let stale = claimant
        .join()
        .expect("the stale claimant thread must not panic")
        .expect("the stale claim must resolve");
    assert!(
        stale.is_none(),
        "the stale descriptor must never become a second owner"
    );
    assert!(
        try_acquire_run_owner(&root, "stale-owner")
            .unwrap()
            .is_none(),
        "the replacement owner still owns the path"
    );
    drop(replacement);
    assert!(
        try_acquire_run_owner(&root, "stale-owner")
            .unwrap()
            .is_some(),
        "after the replacement releases, the path is claimable again"
    );
    let _ = std::fs::remove_dir_all(&root);
}
