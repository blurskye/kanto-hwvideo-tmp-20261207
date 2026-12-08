//! Handshakes at actual owner seams, never sleep-based claim/close guesses.
use super::*;
mod physical;

async fn probe(tools: &ToolLease, stage: Stage) -> Arc<Probe> {
    let probe = Probe::new(stage);
    assert!(tools.tools.probe.set(probe.clone()).is_ok());
    probe
}

#[tokio::test]
async fn close_waits_for_registered_preclaim_and_precommit_owners_without_fabricating_accepted_work(
) {
    for stage in [Stage::Registered, Stage::BeforeCommit] {
        let f = original::fixture().await;
        let (run, request, lease, tools) =
            owned(&f, "mcp-close-preclaim", original::intent()).await;
        let (proof, session) = ready(&f, &tools).await;
        let probe = probe(&tools, stage).await;
        let caller = tokio::spawn({
            let proof = proof.clone();
            let session = session.clone();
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
        tokio::time::timeout(Duration::from_secs(10), probe.reached())
            .await
            .unwrap();
        let mut other_requests = Vec::new();
        for _ in 1..IN_FLIGHT_REQUESTS {
            other_requests.push(proof.reserve_request(Some(&session)).await.unwrap());
        }
        let ping_body = rpc(3, "ping", json!({}));
        let mut ping = Box::pin(proof.receive(&ping_body, Some(&session)));
        assert!(futures_util::poll!(&mut ping).is_pending());
        drop(other_requests.pop().unwrap());
        let response = bounded(ping).await.unwrap().payload.unwrap();
        assert_eq!(response["id"], 3);
        assert_eq!(response["result"], json!({}));

        other_requests.push(proof.reserve_request(Some(&session)).await.unwrap());
        let mut queued = Box::pin(proof.reserve_request(Some(&session)));
        assert!(futures_util::poll!(&mut queued).is_pending());
        let finish = tokio::spawn(tools.finish());
        assert!(
            bounded(queued).await.is_err(),
            "close wakes queued requests"
        );
        drop(other_requests);
        assert!(
            !finish.is_finished(),
            "close cannot report joined while the original claim owner is paused"
        );
        probe.release();
        assert!(caller.await.unwrap().is_err());
        tokio::time::timeout(Duration::from_secs(10), finish)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(
            !crate::runs::events::events_after(&f.resources.store.database, &run, 0)
                .await
                .unwrap()
                .iter()
                .any(|(_, e)| matches!(
                    e,
                    AgentEvent::ToolStarted { .. } | AgentEvent::ToolResult { .. }
                ))
        );
        assert!(!crate::storage::db::queries::conversations::load_chat(
            &f.resources.store.database,
            request.chat_id()
        )
        .await
        .unwrap()
        .iter()
        .any(|m| m.role == "tool"));
        drop(proof);
        drop(lease);
        end(&f, &run).await;
        f.close().await;
    }
}

#[tokio::test]
async fn aborted_http_waiter_at_committed_claim_keeps_the_same_owner_and_exact_once_receipt() {
    let f = original::fixture().await;
    let (run, request, lease, tools) = owned(&f, "mcp-aborted-claim", original::intent()).await;
    let (proof, session) = ready(&f, &tools).await;
    let probe = probe(&tools, Stage::Committed).await;
    let caller = tokio::spawn({
        let proof = proof.clone();
        let session = session.clone();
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
    tokio::time::timeout(Duration::from_secs(10), probe.reached())
        .await
        .unwrap();
    caller.abort();
    assert!(matches!(caller.await,Err(error) if error.is_cancelled()));
    assert_eq!(tools.tools.pending.load(Ordering::Acquire), 1);
    assert!(proof
        .receive(
            &rpc(
                2,
                "tools/call",
                json!({"name":"list_projects","arguments":{}})
            ),
            Some(&session)
        )
        .await
        .is_err());
    probe.release();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let changed = tools.tools.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if tools.tools.pending.load(Ordering::Acquire) == 0 {
                break;
            }
            changed.await;
        }
    })
    .await
    .unwrap();
    tools.finish().await.unwrap();
    let events = crate::runs::events::events_after(&f.resources.store.database, &run, 0)
        .await
        .unwrap();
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
    assert_eq!(
        crate::storage::db::queries::conversations::load_chat(
            &f.resources.store.database,
            request.chat_id()
        )
        .await
        .unwrap()
        .iter()
        .filter(|m| m.role == "tool" && m.tool_success == Some(true))
        .count(),
        1
    );
    assert!(
        crate::tasks::limits::try_reserve_tool(&f.resources.store.database, &run)
            .await
            .is_err()
    );
    drop(proof);
    drop(lease);
    end(&f, &run).await;
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
}

#[tokio::test]
async fn accepted_unsettled_close_recovers_once_as_unknown_without_replay_refund_or_new_authority()
{
    let f = original::fixture().await;
    let (run, request, lease, tools) = owned(&f, "mcp-unknown-recovery", original::intent()).await;
    let (proof, session) = ready(&f, &tools).await;
    let probe = probe(&tools, Stage::Committed).await;
    let caller = tokio::spawn({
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
    tokio::time::timeout(Duration::from_secs(10), probe.reached())
        .await
        .unwrap();
    let finish = tokio::spawn(tools.finish());
    proof.wait_for_close().await;
    assert!(!finish.is_finished());
    probe.release();
    assert!(caller.await.unwrap().is_err());
    assert!(tokio::time::timeout(Duration::from_secs(10), finish)
        .await
        .unwrap()
        .unwrap()
        .is_err());
    drop(proof);
    drop(lease);
    // Original physical custody has retired. Existing restart/unfinished-tool
    // recovery materializes ambiguity, never attempts another tool dispatch.
    let recovery_owner = coordinator::try_acquire_run_owner(&f.resources.data_dir, &run)
        .unwrap()
        .unwrap();
    for _ in 0..2 {
        crate::runs::events::persist_unfinished_tools(
            &f.resources.store.database,
            request.chat_id(),
            &run,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            "Run interrupted by a backend restart; accepted work was not replayed.",
        )
        .await
        .unwrap();
    }
    let rows = crate::storage::db::queries::conversations::load_chat(
        &f.resources.store.database,
        request.chat_id(),
    )
    .await
    .unwrap();
    let recovered = rows.iter().filter(|m| m.role == "tool").collect::<Vec<_>>();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].tool_success, None);
    assert!(recovered[0]
        .content
        .contains("unknown; no replay or refund"));
    let replay: kanto_contracts::providers::wire::ChatMessage =
        serde_json::from_str(recovered[0].provider_payload_json.as_deref().unwrap()).unwrap();
    let events = crate::runs::events::events_after(&f.resources.store.database, &run, 0)
        .await
        .unwrap();
    assert_eq!(events.iter().filter(|(_,e)|matches!(e,AgentEvent::ToolResult{call_id,outcome:Some(ToolOutcome::Unknown),duration_ms:None,..} if Some(call_id)==replay.tool_call_id.as_ref())).count(),1);
    crate::tasks::limits::try_reserve_tool(&f.resources.store.database, &run)
        .await
        .expect(
            "never-dispatched claim did not spend a tool slot; recovery neither debits nor refunds",
        );
    end(&f, &run).await;
    drop(recovery_owner);
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
}

#[tokio::test]
async fn codemode_native_invocation_surface_keeps_original_backend_declarations_without_reserved_script_names(
) {
    let f = original::fixture().await;
    let mut config =
        crate::configuration::service::load(&f.resources.store.database, f.caller.principal())
            .await
            .unwrap();
    config.preferences.model_rules.all.codemode =
        Some(kanto_contracts::configuration::Codemode::Only);
    // A fresh install offers the built-in coding agent as a worker. Turn subagents
    // off so the declared tools are the backend's own, without delegation.
    config.preferences.subagents_enabled = false;
    crate::configuration::service::save_verified(&f.resources, &f.caller, config)
        .await
        .unwrap();
    let mut intent = original::intent();
    intent.access_scope = kanto_contracts::runs::access::AccessScope::FullAccess;
    let (run, _, lease, tools) = owned(&f, "mcp-codemode-declarations", intent).await;
    assert_eq!(tools.offered_names(), ["exec"]);
    assert!(tools
        .tools
        .catalog
        .iter()
        .any(|tool| tool.name == "list_projects"));
    assert!(!tools
        .tools
        .catalog
        .iter()
        .any(|tool| matches!(tool.name.as_str(), "exec" | "call_tool" | "subagent_start")));
    let (proof, session) = ready(&f, &tools).await;
    let catalog = proof
        .receive(&rpc(2, "tools/list", json!({})), Some(&session))
        .await
        .unwrap()
        .payload
        .unwrap();
    assert_eq!(catalog["result"]["tools"][0]["name"], "exec");
    assert!(!catalog.to_string().contains("subagent_start"));
    let denied = proof
        .receive(
            &rpc(
                3,
                "tools/call",
                json!({"name":"list_projects","arguments":{}}),
            ),
            Some(&session),
        )
        .await
        .unwrap()
        .payload
        .unwrap();
    assert_eq!(denied["id"], 3);
    assert_eq!(
        denied["error"]["code"], -32602,
        "native bypass of the selected exec surface is refused"
    );
    // Declaration proof only; actual owned interpreter invocation is a separate
    // required regression, never established by a catalog or missing worker.
    tools.finish().await.unwrap();
    drop(proof);
    drop(lease);
    end(&f, &run).await;
    f.close().await;
}

#[tokio::test]
async fn finishing_tool_lease_cancels_its_unanswered_question() {
    let f = original::fixture().await;
    let intent = bot_intent(&f, original::intent()).await;
    let (run, _, lease, tools) = owned(&f, "mcp-question-close", intent).await;
    let (proof, session) = ready(&f, &tools).await;
    let call = tokio::spawn(async move {
        proof.receive(&rpc(2, "tools/call", json!({"name":"ask_user","arguments":{"questions":[{"question":"Continue?","options":[{"label":"Yes"},{"label":"No"}]}]}})), Some(&session)).await
    });
    bounded(async {
        loop {
            let count: i64 = sqlx::query_scalar(
                "select count(*) from pending_questions where run_id=$1 and status='pending'",
            )
            .bind(&run)
            .fetch_one(f.resources.store.database.sqlite_pool().unwrap())
            .await
            .unwrap();
            if count == 1 {
                break;
            }
            assert!(!call.is_finished(), "question tool returned before asking");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    bounded(tools.finish()).await.unwrap();
    bounded(call).await.unwrap().unwrap();
    let count: i64 = sqlx::query_scalar(
        "select count(*) from pending_questions where run_id=$1 and status='cancelled'",
    )
    .bind(&run)
    .fetch_one(f.resources.store.database.sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(count, 1);
    drop(lease);
    end(&f, &run).await;
    f.close().await;
}

#[tokio::test]
async fn canonical_oversize_result_is_retained_and_transport_stays_usable() {
    let f = original::fixture().await;
    let root =
        std::env::temp_dir().join(format!("kanto-mcp-json-expansion-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let project = crate::projects::Projects::new(f.resources.store.database.clone())
        .register(f.caller.principal(), root.to_str().unwrap())
        .await
        .unwrap();
    for (label, count, representable) in [
        ("mcp-representable-read", 32 * 1024, true),
        ("mcp-oversize-read", 48 * 1024, false),
    ] {
        // Both genuine read pages fit the existing 50 KiB bound. Only encoded
        // transport size differs: each U+0001 becomes six JSON bytes.
        let exact = format!("{}\n", "\u{1}".repeat(count));
        std::fs::write(root.join("escaped.txt"), &exact).unwrap();
        let expected = format!("Read file, lines 1-1. EOF.\n1: {exact}");
        let mut intent = original::intent();
        intent.project_directory_id = Some(project.id.clone());
        let (run, request, lease, tools) = owned(&f, label, intent).await;
        let (proof, session) = ready(&f, &tools).await;
        let body = rpc(
            2,
            "tools/call",
            json!({"name":"file_read","arguments":{"path":"escaped.txt"}}),
        );
        let response = proof.receive(&body, Some(&session)).await;
        let response = response.unwrap().payload.unwrap();
        assert!(
            serde_json::to_vec(&response).unwrap().len()
                < crate::harness_mcp::http::RPC_FRAME_LIMIT
        );
        if representable {
            assert_eq!(response["result"]["content"][0]["text"], expected);
        } else {
            assert!(response["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Full result is stored in chat history"));
        }
        tools.drained().await.unwrap();
        assert!(
            proof.receive(&body, Some(&session)).await.is_err(),
            "lost/oversized response cannot replay the original call"
        );
        let ping = proof
            .receive(&rpc(3, "ping", json!({})), Some(&session))
            .await
            .unwrap()
            .payload
            .unwrap();
        assert_eq!(ping["id"], 3);
        assert_eq!(ping["result"], json!({}));
        tools.finish().await.unwrap();
        let rows = crate::storage::db::queries::conversations::load_chat(
            &f.resources.store.database,
            request.chat_id(),
        )
        .await
        .unwrap();
        let receipt = rows.iter().find(|m| m.role == "tool").unwrap();
        assert_eq!(receipt.content, expected);
        assert_eq!(receipt.tool_success, Some(true));
        assert!(
            crate::tasks::limits::try_reserve_tool(&f.resources.store.database, &run)
                .await
                .is_err(),
            "exactly one genuine tool debit, no overflow refund"
        );
        let events = crate::runs::events::events_after(&f.resources.store.database, &run, 0)
            .await
            .unwrap();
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
        crate::runs::events::persist_unfinished_tools(
            &f.resources.store.database,
            request.chat_id(),
            &run,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            "Transport result unavailable",
        )
        .await
        .unwrap();
        assert_eq!(
            crate::storage::db::queries::conversations::load_chat(
                &f.resources.store.database,
                request.chat_id()
            )
            .await
            .unwrap()
            .iter()
            .filter(|m| m.role == "tool")
            .count(),
            1,
            "lost native response cannot replace the committed canonical receipt"
        );
        drop(proof);
        drop(lease);
        end(&f, &run).await;
    }
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn missing_or_substituted_project_scope_cannot_reopen_a_current_equal_directory() {
    let f = original::fixture().await;
    let accepted = crate::configuration::chat_budget::queue_saved_chat_fixture(
        &f.context(),
        original::intent(),
        "mcp-missing-scope",
    )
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
    let context = f.context().with_run_owner(Some(owner.clone()));
    let hooks = coordinator::hooks_for_run(&context, &request, &accepted.run_id)
        .await
        .unwrap();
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
    let omitted = crate::projects::lease::scope(None, lease.enable_tools())
        .await
        .err()
        .unwrap();
    assert_eq!(
        omitted.to_string(),
        "Installed hook policy requires its frozen native event scope; no effect may bypass it."
    );
    let error = crate::hooks::native::scope(hooks.clone(), lease.enable_tools())
        .await
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "Native MCP requires its original project scope."
    );
    assert!(lease.scope.tools.get().is_none());
    let root = std::env::temp_dir().join(format!("kanto-mcp-wrong-scope-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let projects = crate::projects::Projects::new(f.resources.store.database.clone());
    let project = projects
        .register(f.caller.principal(), root.to_str().unwrap())
        .await
        .unwrap();
    let directory = Arc::new(
        projects
            .open_frozen(f.caller.principal().user_id(), &project.id)
            .await
            .unwrap(),
    );
    let error = crate::projects::lease::scope(
        Some((project.id, directory)),
        crate::hooks::native::scope(hooks, lease.enable_tools()),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(
        error.to_string(),
        "Native MCP differs from the original project scope."
    );
    assert!(lease.scope.tools.get().is_none());
    drop(lease);
    end(&f, &accepted.run_id).await;
    f.close().await;
    std::fs::remove_dir_all(root).unwrap();
}
