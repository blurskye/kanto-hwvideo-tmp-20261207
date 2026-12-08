use super::*;
use crate::runs::{
    admission::original_authority::tests as original, coordinator, lifecycle, service,
};
use kanto_contracts::runs::{AgentChatIntent, AgentEvent, RunLifecycleState};
use std::time::Duration;
mod after_tool;

/// `file_patch` arguments that create `path` with `content`.
fn add_file(path: &str, content: &str) -> serde_json::Value {
    let lines: String = content.lines().map(|line| format!("+{line}\n")).collect();
    json!({"patch": format!("*** Begin Patch\n*** Add File: {path}\n{lines}*** End Patch")})
}
mod tool_result;

#[track_caller]
fn bounded<T>(
    future: impl std::future::Future<Output = T>,
) -> impl std::future::Future<Output = T> {
    let caller = std::panic::Location::caller();
    async move {
        // This bounds fixture operations, not the MCP protocol or effect timeout.
        tokio::time::timeout(Duration::from_secs(30), future)
            .await
            .unwrap_or_else(|_| panic!("MCP fixture operation at {caller} timed out"))
    }
}
struct ReleaseProbe<F: Fn()>(F);
impl<F: Fn()> Drop for ReleaseProbe<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}
mod arbitration;
mod ownership;
mod provider_session;

/// The intent as a new chat of a bot. Unlike an ordinary chat, which starts in
/// its own scratch folder, a bot's chat has no project until it picks one.
async fn bot_intent(f: &original::Fixture, mut intent: AgentChatIntent) -> AgentChatIntent {
    let bot = crate::bots::create(
        &f.resources.store.database,
        f.caller.principal(),
        &kanto_contracts::bots::NewBot {
            id: None,
            memory: None,
            secrets: Vec::new(),

            name: "Fixture bot".into(),
            icon: "agent".into(),
            avatar_seed: String::new(),
            instructions: String::new(),
            agent_id: kanto_contracts::configuration::SISYPHUS_AGENT_ID.into(),
            model_selection: None,
            provider: "custom".into(),
            model: "original-model".into(),
            thinking_variant: "Default".into(),
            engine: Default::default(),
            projects: kanto_contracts::bots::BotProjects {
                any_project: true,
                ..Default::default()
            },
            ask_first: vec![],
            tag: None,
            browser: false,
        },
    )
    .await
    .unwrap();
    intent.bot_id = Some(bot.id);
    intent
}
impl McpRequestProof {
    async fn receive(&self, bytes: &[u8], session: Option<&str>) -> Result<McpResponse> {
        self.reserve_request(session)
            .await?
            .receive(bytes, session)
            .await
    }
}

fn rpc(id: u64, method: &str, params: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).unwrap()
}
/// A run's tool route with the full tool surface.
async fn owned(
    f: &original::Fixture,
    label: &str,
    intent: AgentChatIntent,
) -> (String, AdmittedRunRequest, Lease, ToolLease) {
    owned_with_hooks(f, label, intent, None, false).await
}
/// A run's tool route with the surface a provider session gets.
async fn owned_session(
    f: &original::Fixture,
    label: &str,
    intent: AgentChatIntent,
) -> (String, AdmittedRunRequest, Lease, ToolLease) {
    owned_with_hooks(f, label, intent, None, true).await
}
async fn owned_with_hooks(
    f: &original::Fixture,
    label: &str,
    intent: AgentChatIntent,
    installation: Option<crate::hooks::HookInstallation>,
    session_surface: bool,
) -> (String, AdmittedRunRequest, Lease, ToolLease) {
    let context = match installation {
        Some(installation) => f.context().with_hooks(f.resources.clone(), installation),
        None => f.context(),
    };
    let accepted =
        crate::configuration::chat_budget::queue_saved_chat_fixture(&context, intent, label)
            .await
            .unwrap();
    let owner = coordinator::try_acquire_run_owner(&f.resources.data_dir, &accepted.run_id)
        .unwrap()
        .unwrap();
    assert!(
        lifecycle::mark_running(&f.resources.store.database, &accepted.run_id)
            .await
            .unwrap()
    );
    let request = service::load_execution(&f.resources.store.database, &accepted.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    let context = context.with_run_owner(Some(owner.clone()));
    let mut lease = f
        .resources
        .handles
        .engine_plugins
        .register(
            &f.resources,
            &f.caller,
            &accepted.run_id,
            &request,
            owner,
            "native-original",
        )
        .await
        .unwrap();
    // Queued fixture admission doesn't launch the coordinator. Bind the same
    // directory run startup would, including provisioning a bot's first copy.
    let directory = match request.project_directory_id() {
        Some(id) => Some((
            id.to_owned(),
            Arc::new(
                Box::pin(crate::bots::grants::frozen_directory(
                    &f.resources.store.database,
                    &f.resources.data_dir,
                    f.caller.principal().user_id(),
                    &request,
                    id,
                ))
                .await
                .expect("MCP fixture must bind its admitted project grant"),
            ),
        )),
        None => None,
    };
    let tools = crate::projects::lease::scope(directory, async {
        let hooks = coordinator::hooks_for_run(&context, &request, &accepted.run_id)
            .await
            .unwrap();
        crate::hooks::native::scope(hooks, async {
            if session_surface {
                lease.enable_session_tools().await
            } else {
                lease.enable_tools().await
            }
        })
        .await
    })
    .await
    .unwrap();
    (accepted.run_id, request, lease, tools)
}
async fn proof(f: &original::Fixture, tools: &ToolLease) -> McpRequestProof {
    f.resources
        .handles
        .engine_plugins
        .authorize_mcp(&f.resources, tools.token())
        .await
        .unwrap()
}

fn initialize() -> Vec<u8> {
    rpc(
        1,
        "initialize",
        json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name":"original-native-fixture","version":"1"}
        }),
    )
}

async fn notify_ready(proof: &McpRequestProof, session: &str) {
    let notification = proof
        .receive(
            br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            Some(session),
        )
        .await
        .unwrap();
    assert!(notification.payload.is_none());
}

async fn ready(f: &original::Fixture, tools: &ToolLease) -> (McpRequestProof, String) {
    let proof = proof(f, tools).await;
    let initialized = proof.receive(&initialize(), None).await.unwrap();
    assert_eq!(
        initialized.payload.unwrap()["result"]["protocolVersion"],
        MCP_PROTOCOL_VERSION
    );
    let session = initialized.session_id.unwrap();
    notify_ready(&proof, &session).await;
    (proof, session)
}
async fn end(f: &original::Fixture, run: &str) {
    lifecycle::settle(
        &f.resources.store.database,
        run,
        lifecycle::TerminalStatus::Interrupted,
        Some("Original native MCP fixture ended; no engine/task success asserted."),
    )
    .await
    .unwrap();
}
#[tokio::test]
async fn the_run_scope_uses_the_actual_shared_tool_owner_without_observation_or_login_grants() {
    let f = original::fixture().await;
    // A fresh install offers the built-in coding agent as a worker. Turn subagents
    // off, so the catalog offers no delegation to these engines.
    let mut config =
        crate::configuration::service::load(&f.resources.store.database, f.caller.principal())
            .await
            .unwrap();
    config.preferences.subagents_enabled = false;
    crate::configuration::service::save_verified(&f.resources, &f.caller, config)
        .await
        .unwrap();
    {
        let (run, request, lease, tools) = owned(&f, "mcp-tools", original::intent()).await;
        let registry = &f.resources.handles.engine_plugins;
        assert!(registry.authorize_mcp(&f.resources, &run).await.is_err());
        assert!(registry
            .authorize_mcp(&f.resources, &f.token)
            .await
            .is_err());
        let (proof, session) = ready(&f, &tools).await;
        let catalog = proof
            .receive(&rpc(2, "tools/list", json!({})), Some(&session))
            .await
            .unwrap()
            .payload
            .unwrap();
        assert!(catalog["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "list_projects"));
        assert!(
            !catalog.to_string().contains("subagent_start"),
            "subagents are off, so there is nothing to delegate to"
        );
        let denied = proof
            .receive(
                &rpc(
                    3,
                    "tools/call",
                    json!({"name":"subagent_start","arguments":{}}),
                ),
                Some(&session),
            )
            .await
            .unwrap()
            .payload
            .unwrap();
        assert_eq!(denied["id"], 3);
        assert_eq!(denied["error"]["code"], -32602);
        for id in 100..400 {
            proof
                .receive(
                    &rpc(
                        id,
                        if id % 2 == 0 { "ping" } else { "tools/list" },
                        json!({}),
                    ),
                    Some(&session),
                )
                .await
                .unwrap();
        }
        let bytes = rpc(
            4,
            "tools/call",
            json!({"name":"list_projects","arguments":{}}),
        );
        assert_eq!(
            proof
                .receive(&bytes, Some(&session))
                .await
                .unwrap()
                .payload
                .unwrap()["result"]["isError"],
            false
        );
        assert!(
            proof.receive(&bytes, Some(&session)).await.is_err(),
            "same original request cannot replay/redebit"
        );
        assert!(
            crate::tasks::limits::try_reserve_tool(&f.resources.store.database, &run)
                .await
                .is_err(),
            "ONE actual tool debit used the accepted shared slot"
        );
        let rows = crate::storage::db::queries::conversations::load_chat(
            &f.resources.store.database,
            request.chat_id(),
        )
        .await
        .unwrap();
        assert_eq!(
            rows.iter()
                .filter(|m| m.role == "tool" && m.tool_success == Some(true))
                .count(),
            1
        );
        let events = crate::runs::events::events_after(&f.resources.store.database, &run, 0)
            .await
            .unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|(_, e)| matches!(e, AgentEvent::ToolStarted { .. }))
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|(_, e)| matches!(
                    e,
                    AgentEvent::ToolResult {
                        outcome: Some(ToolOutcome::Success),
                        ..
                    }
                ))
                .count(),
            1
        );
        assert!(!events
            .iter()
            .any(|(_, e)| matches!(e, AgentEvent::Done | AgentEvent::RunCompleted)));
        assert_eq!(
            lifecycle::status(&f.resources.store.database, &run)
                .await
                .unwrap(),
            Some(RunLifecycleState::Running)
        );
        tools.finish().await.unwrap();
        assert!(proof
            .receive(&rpc(5, "ping", json!({})), Some(&session))
            .await
            .is_err());
        drop(proof);
        drop(lease);
        end(&f, &run).await;
    }
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoked_session_retains_the_actual_result_of_a_begun_write() {
    let f = original::fixture().await;
    let root = std::env::temp_dir().join(format!("kanto-revoked-mcp-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let project = crate::projects::Projects::new(f.resources.store.database.clone())
        .register(f.caller.principal(), root.to_str().unwrap())
        .await
        .unwrap();
    let mut intent = original::intent();
    intent.project_directory_id = Some(project.id);
    let (run, request, lease, tools) = owned_session(&f, "mcp-revoked-result", intent).await;
    let (proof, session) = ready(&f, &tools).await;
    let probe = crate::projects::effect::Probe::new(crate::projects::effect::Stage::Begun);
    let _release = ReleaseProbe(|| probe.release());
    f.resources
        .handles
        .lifecycle
        .install_file_effect_probe(probe.clone());
    let body = rpc(
        2,
        "tools/call",
        json!({"name":"file_patch","arguments":add_file("written.txt", "known result\n")}),
    );
    let call = tokio::spawn({
        let proof = proof.clone();
        let session = session.clone();
        async move { proof.receive(&body, Some(&session)).await }
    });
    bounded(probe.reached()).await;
    let mut tx = f
        .resources
        .store
        .database
        .write_transaction()
        .await
        .unwrap();
    crate::storage::db::queries::runs::original_authority::fixture_revoke_session_in(
        &mut tx, &f.token,
    )
    .await;
    tx.commit().await.unwrap();
    probe.release();
    assert!(
        bounded(call).await.unwrap().is_err(),
        "revoked route must not deliver data"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("written.txt")).unwrap(),
        "known result\n"
    );
    let rows = crate::storage::db::queries::conversations::load_chat(
        &f.resources.store.database,
        request.chat_id(),
    )
    .await
    .unwrap();
    assert_eq!(
        rows.iter()
            .filter(|message| message.role == "tool" && message.tool_success == Some(true))
            .count(),
        1
    );
    assert!(proof
        .receive(&rpc(3, "ping", json!({})), Some(&session))
        .await
        .is_err());
    tools.finish().await.unwrap();
    drop(lease);
    end(&f, &run).await;
    f.close().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn caller_abort_cannot_retire_a_begun_mcp_file_effect_or_let_the_native_owner_finish_before_its_exact_receipt(
) {
    let f = original::fixture().await;
    let root = std::env::temp_dir().join(format!("kanto-owned-mcp-file-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let project = crate::projects::Projects::new(f.resources.store.database.clone())
        .register(f.caller.principal(), root.to_str().unwrap())
        .await
        .unwrap();
    let mut intent = original::intent();
    intent.project_directory_id = Some(project.id);
    let (run, request, lease, tools) = owned(&f, "mcp-owned-file", intent).await;
    let (proof, session) = ready(&f, &tools).await;
    let probe = crate::projects::effect::Probe::new(crate::projects::effect::Stage::Begun);
    let _release = ReleaseProbe(|| probe.release());
    f.resources
        .handles
        .lifecycle
        .install_file_effect_probe(probe.clone());
    let exact = "原文 e\u{301} 👩‍💻\n▎\n";
    let body = rpc(
        2,
        "tools/call",
        json!({"name":"file_patch","arguments":add_file("original.txt", exact)}),
    );
    let caller = tokio::spawn({
        let proof = proof.clone();
        async move { proof.receive(&body, Some(&session)).await }
    });
    tokio::time::timeout(Duration::from_secs(10), probe.reached())
        .await
        .unwrap();
    assert!(
        coordinator::try_acquire_run_owner(&f.resources.data_dir, &run)
            .unwrap()
            .is_none()
    );
    caller.abort();
    assert!(matches!(caller.await,Err(error) if error.is_cancelled()));
    let finish = tokio::spawn(tools.finish());
    proof.wait_for_close().await;
    assert!(
        !finish.is_finished(),
        "same physical effect is still owned after HTTP/native-input closure"
    );
    probe.release();
    tokio::time::timeout(Duration::from_secs(10), finish)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        std::fs::read(root.join("original.txt")).unwrap(),
        exact.as_bytes()
    );
    let rows = crate::storage::db::queries::conversations::load_chat(
        &f.resources.store.database,
        request.chat_id(),
    )
    .await
    .unwrap();
    assert_eq!(
        rows.iter()
            .filter(|m| m.role == "tool" && m.tool_success == Some(true))
            .count(),
        1
    );
    assert!(
        crate::tasks::limits::try_reserve_tool(&f.resources.store.database, &run)
            .await
            .is_err()
    );
    assert_eq!(
        lifecycle::status(&f.resources.store.database, &run)
            .await
            .unwrap(),
        Some(RunLifecycleState::Running)
    );
    drop(proof);
    drop(lease);
    end(&f, &run).await;
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
    std::fs::remove_dir_all(root).unwrap();
}
#[tokio::test]
async fn auto_project_requires_new_admission_before_enabling_project_effects() {
    let f = original::fixture().await;
    let before =
        crate::configuration::service::load(&f.resources.store.database, f.caller.principal())
            .await
            .unwrap();
    let mut value = before.clone();
    value.preferences.chat_budget.as_mut().unwrap().tool_calls = 2;
    let saved = crate::configuration::service::save_verified(&f.resources, &f.caller, value)
        .await
        .unwrap();
    let mut retained = saved;
    retained.revision = before.revision;
    retained.preferences.chat_budget = before.preferences.chat_budget.clone();
    assert_eq!(retained,before,"only the genuine fixture's deliberate tool allowance changed; defaults/memory stay unchanged");
    let root = std::env::temp_dir().join(format!("kanto-owned-mcp-auto-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let project = crate::projects::Projects::new(f.resources.store.database.clone())
        .register(f.caller.principal(), root.to_str().unwrap())
        .await
        .unwrap();
    let selection = crate::projects::selection::select(
        &f.resources.store.database,
        f.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Registered(project.id.clone()),
        None,
    )
    .await
    .unwrap();
    let intent = bot_intent(&f, original::intent()).await;
    let (run, request, lease, tools) = owned(&f, "mcp-auto-project", intent).await;
    assert!(request.project_directory_id().is_none());
    let (proof, session) = ready(&f, &tools).await;
    let selected=proof.receive(&rpc(2,"tools/call",json!({"name":"set_chat_project","arguments":{"project_id":selection.record.unwrap().id}})),Some(&session)).await.unwrap().payload.unwrap();
    assert_eq!(selected["result"]["isError"], true);
    assert!(selected
        .to_string()
        .contains("hooks, instructions and Skills"));
    assert!(lease.scope.request.project_directory_id().is_none());
    assert!(tools.tools.project.get().is_none());
    let exact = "Auto 日本語 e\u{301}\n▎\n";
    let written = proof
        .receive(
            &rpc(
                3,
                "tools/call",
                json!({"name":"file_patch","arguments":add_file("auto.txt", exact)}),
            ),
            Some(&session),
        )
        .await
        .unwrap()
        .payload
        .unwrap();
    assert_eq!(written["result"]["isError"], true);
    assert!(!root.join("auto.txt").exists());
    assert!(
        crate::tasks::limits::try_reserve_tool(&f.resources.store.database, &run)
            .await
            .is_err()
    );
    tools.finish().await.unwrap();
    drop(proof);
    drop(lease);
    end(&f, &run).await;
    f.close().await;
    std::fs::remove_dir_all(root).unwrap();
}
#[tokio::test]
async fn original_epoch_revocation_before_mcp_writer_acquisition_denies_the_registered_claim() {
    use crate::identity::caller::CallerRevoked;
    use crate::storage::db::queries::runs::submissions::tests::execution_facts;

    let f = original::fixture().await;
    let (run, _, lease, tools) = owned(&f, "mcp-revoked-writer", original::intent()).await;
    let (proof, session) = ready(&f, &tools).await;
    let database = &f.resources.store.database;
    let debit_before = execution_facts(database, &run).await.tool_used;
    let registered = Probe::new(Stage::Registered);
    assert!(tools.tools.probe.set(registered.clone()).is_ok());
    let before = serde_json::to_value(
        crate::runs::events::events_after(&f.resources.store.database, &run, 0)
            .await
            .unwrap(),
    )
    .unwrap();
    let mut writer = f
        .resources
        .store
        .database
        .write_transaction()
        .await
        .unwrap();
    let waiting = tokio::spawn({
        let proof = proof.clone();
        async move {
            proof
                .receive(
                    &rpc(
                        2,
                        "tools/call",
                        json!({"name":"list_projects","arguments":{}}),
                    ),
                    Some(&session),
                )
                .await
        }
    });
    // The actual owner has passed the receive-time check. Hold the writer
    // until revocation is committed; only the check at claim can reject it.
    bounded(registered.reached()).await;
    registered.release();
    crate::storage::db::queries::runs::original_authority::fixture_revoke_session_in(
        &mut writer,
        &f.token,
    )
    .await;
    writer.commit().await.unwrap();
    f.fresh().await.verify().await.unwrap();
    let error = bounded(waiting)
        .await
        .unwrap()
        .err()
        .expect("revoked call must fail at the writer");
    assert_eq!(
        error.to_string(),
        "MCP claim no longer authorized after acquiring the writer."
    );
    assert!(error.is::<CallerRevoked>(), "{error:#}");
    assert_eq!(
        execution_facts(database, &run).await.tool_used,
        debit_before
    );
    assert_eq!(
        serde_json::to_value(
            crate::runs::events::events_after(&f.resources.store.database, &run, 0)
                .await
                .unwrap()
        )
        .unwrap(),
        before
    );
    assert!(f
        .resources
        .handles
        .engine_plugins
        .authorize_mcp(&f.resources, tools.token())
        .await
        .is_err());
    tools.finish().await.unwrap();
    drop(proof);
    drop(lease);
    end(&f, &run).await;
    f.close().await;
}
#[tokio::test]
async fn mcp_session_initialization_unknown_methods_and_foreign_headers_do_not_create_tool_or_generation_authority(
) {
    let f = original::fixture().await;
    let (run, _, mut lease, tools) = owned(&f, "mcp-protocol-boundaries", original::intent()).await;
    assert!(lease.enable_tools().await.is_err());
    let proof = proof(&f, &tools).await;
    let malformed = rpc(
        1,
        "initialize",
        json!({"protocolVersion": MCP_PROTOCOL_VERSION}),
    );
    let refusal = proof.receive(&malformed, None).await.unwrap();
    assert!(refusal.session_id.is_none());
    let error = refusal.payload.unwrap();
    assert_eq!(error["id"], 1);
    assert_eq!(error["error"]["code"], -32602);
    let original = proof.receive(&initialize(), None).await.unwrap();
    let retry = proof.receive(&initialize(), None).await.unwrap();
    assert_eq!(retry.session_id, original.session_id);
    assert_eq!(retry.payload, original.payload);
    let session = original.session_id.unwrap();
    assert!(proof
        .receive(
            br#"{"jsonrpc":"2.0","id":null,"method":"notifications/initialized"}"#,
            Some(&session),
        )
        .await
        .is_err());
    notify_ready(&proof, &session).await;
    assert!(proof.receive(&initialize(), None).await.is_err());
    assert!(proof
        .receive(
            &rpc(
                3,
                "tools/call",
                json!({"name":"list_projects","arguments":{}})
            ),
            Some("foreign")
        )
        .await
        .is_err());
    let unknown = proof
        .receive(
            &rpc(4, "permissions/approve", json!({"approved":true})),
            Some(&session),
        )
        .await
        .unwrap()
        .payload
        .unwrap();
    assert_eq!(unknown["error"]["code"], -32601);
    assert!(proof
        .receive(
            br#"{"jsonrpc":"2.0","id":5,"id":6,"method":"tools/list"}"#,
            Some(&session)
        )
        .await
        .is_err());
    assert!(
        !crate::runs::events::events_after(&f.resources.store.database, &run, 0)
            .await
            .unwrap()
            .iter()
            .any(|(_, e)| matches!(e, AgentEvent::ToolStarted { .. }))
    );
    tools.finish().await.unwrap();
    drop(proof);
    drop(lease);
    end(&f, &run).await;
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
}
