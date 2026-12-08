//! Abort the registered MCP owner, not its HTTP waiter. Physical effects use
//! the existing file/command executors and retain the original call custody.
#![cfg(unix)]

use super::*;
use crate::projects::{effect, Directory, Projects};
use kanto_contracts::providers::wire::{ChatMessage, ToolCall};
#[cfg(target_os = "linux")]
use std::path::Path;

async fn project(f: &original::Fixture) -> (String, Directory) {
    let root = f.resources.data_dir.join("physical-project");
    std::fs::create_dir(&root).unwrap();
    let projects = Projects::new(f.resources.store.database.clone());
    let project = bounded(projects.register(f.caller.principal(), root.to_str().unwrap()))
        .await
        .unwrap();
    let directory = bounded(projects.open_frozen(f.caller.principal().user_id(), &project.id))
        .await
        .unwrap();
    (project.id, directory)
}

async fn accepted_call(
    f: &original::Fixture,
    run: &str,
    name: &str,
    arguments: &Value,
) -> ToolCall {
    let events = bounded(crate::runs::events::events_after(
        &f.resources.store.database,
        run,
        0,
    ))
    .await
    .unwrap();
    let started = events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolStarted { call_id, name, .. } => Some((call_id, name)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].1, name);
    let call_id = started[0].0.clone();
    let deltas = events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolArgumentsDelta { call_id, delta } => Some((call_id, delta)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let exact_arguments = serde_json::to_string(arguments).unwrap();
    assert_eq!(deltas, vec![(&call_id, &exact_arguments)]);
    assert!(!events
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::ToolResult { .. })));
    ToolCall {
        id: call_id,
        name: name.into(),
        arguments: arguments.clone(),
    }
}

fn assert_custody(f: &original::Fixture, run: &str, state: &Tools) {
    assert_eq!(state.pending.load(Ordering::Acquire), 1);
    assert!(
        coordinator::try_acquire_run_owner(&f.resources.data_dir, run)
            .unwrap()
            .is_none(),
        "the original physical RunOwner must remain unavailable"
    );
}

fn assert_project_busy(directory: &Directory) {
    let error = match directory.mutation_lease() {
        Ok(_) => panic!("physical effect released its project lease before cleanup"),
        Err(error) => error,
    };
    assert_eq!(
        error.downcast_ref::<rustix::io::Errno>(),
        Some(&rustix::io::Errno::WOULDBLOCK)
    );
}

async fn assert_unknown_once(
    f: &original::Fixture,
    run: &str,
    request: &AdmittedRunRequest,
    call: &ToolCall,
) {
    // The detached hook may commit its own activity after command cleanup. Join
    // all actual owners before acquiring the existing recovery RunOwner.
    bounded(async {
        while f.resources.handles.lifecycle.outstanding() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let recovery_owner = coordinator::try_acquire_run_owner(&f.resources.data_dir, run)
        .unwrap()
        .expect("physical custody retired before recovery");
    let database = &f.resources.store.database;
    assert_eq!(
        bounded(service::load_execution(database, run))
            .await
            .unwrap()
            .unwrap()
            .1,
        *request
    );
    assert_eq!(
        bounded(lifecycle::status(database, run)).await.unwrap(),
        Some(RunLifecycleState::Running)
    );
    assert!(
        !bounded(crate::storage::db::queries::conversations::load_chat(
            database,
            request.chat_id()
        ))
        .await
        .unwrap()
        .iter()
        .any(|row| row.role == "tool")
    );
    assert!(
        bounded(crate::storage::db::queries::tasks::budget_eligible(
            database,
            run,
            false,
            crate::storage::unix_timestamp().unwrap() as i64 + 1,
        ))
        .await
        .unwrap(),
        "the accepted budget is current, not expired or revoked"
    );
    assert!(
        bounded(crate::tasks::limits::try_reserve_tool(database, run))
            .await
            .is_err(),
        "the one original tool/hook debit remains spent before recovery"
    );

    // Reuse the existing recovery writer; never manufacture a result or replay.
    for _ in 0..2 {
        bounded(crate::runs::events::persist_unfinished_tools(
            database,
            request.chat_id(),
            run,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            "Run interrupted by a backend restart; accepted work was not replayed.",
        ))
        .await
        .unwrap();
        let rows = bounded(crate::storage::db::queries::conversations::load_chat(
            database,
            request.chat_id(),
        ))
        .await
        .unwrap();
        let receipts = rows
            .iter()
            .filter(|row| row.role == "tool")
            .collect::<Vec<_>>();
        assert_eq!(receipts.len(), 1);
        let receipt = receipts[0];
        assert!(receipt.content.contains("unknown; no replay or refund"));
        let presentation: kanto_contracts::tools::ToolPresentation =
            serde_json::from_str(receipt.tool_presentation_json.as_deref().unwrap()).unwrap();
        assert_eq!(presentation.arguments, call.arguments);
        let events = bounded(crate::runs::events::events_after(database, run, 0))
            .await
            .unwrap();
        let (_, recorded) =
            super::super::tool_result::assert_receipt(&events, &rows, call, ToolOutcome::Unknown);
        assert!(recorded.duration_ms.is_none());
        assert!(
            bounded(crate::tasks::limits::try_reserve_tool(database, run))
                .await
                .is_err(),
            "recovery cannot refund or create another tool allowance"
        );
    }
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        0,
        "no inference or second loop"
    );
    drop(recovery_owner);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_mcp_owner_abort_keeps_begun_write_custody_and_recovers_exact_call_once() {
    let f = bounded(original::fixture()).await;
    let (project, directory) = project(&f).await;
    let root = f.resources.data_dir.join("physical-project");
    let mut intent = original::intent();
    intent.project_directory_id = Some(project);
    let (run, request, lease, tools) = bounded(owned(&f, "mcp-physical-write", intent)).await;
    let (proof, session) = bounded(ready(&f, &tools)).await;
    let scope = Arc::downgrade(&lease.scope);
    let state = tools.tools.clone();
    let committed = probe(&tools, Stage::Committed).await;
    let committed_release = ReleaseProbe(|| committed.release());
    let physical = effect::Probe::new(effect::Stage::Begun);
    let physical_release = ReleaseProbe(|| physical.release());
    f.resources
        .handles
        .lifecycle
        .install_file_effect_probe(physical.clone());
    let exact = "原文 e\u{301} 👩‍💻\n▎\n";
    let arguments = add_file("original.txt", exact);
    let body = rpc(
        2,
        "tools/call",
        json!({"name":"file_patch","arguments":arguments}),
    );
    let caller = tokio::spawn({
        let proof = proof.clone();
        let session = session.clone();
        let body = body.clone();
        async move { proof.receive(&body, Some(&session)).await }
    });
    bounded(committed.reached()).await;
    let call = accepted_call(&f, &run, "file_patch", &arguments).await;
    drop(committed_release);
    bounded(physical.reached()).await;
    assert!(!root.join("original.txt").exists());
    committed.abort_owner();
    assert!(
        bounded(caller).await.unwrap().is_err(),
        "actual owner JoinError, not waiter abort"
    );
    assert!(
        bounded(proof.receive(&body, Some(&session))).await.is_err(),
        "same request cannot replay"
    );
    let mut finish = Box::pin(tools.finish());
    assert!(futures_util::poll!(&mut finish).is_pending());
    bounded(proof.wait_for_close()).await;
    drop(proof);
    drop(lease);
    assert_custody(&f, &run, &state);
    assert!(
        scope.strong_count() > 1,
        "finish must not be the sole retained MCP scope"
    );
    assert_project_busy(&directory);
    assert!(futures_util::poll!(&mut finish).is_pending());
    drop(physical_release);
    assert!(
        bounded(finish).await.is_err(),
        "physical bytes are not a confirmed MCP receipt"
    );
    assert_eq!(state.pending.load(Ordering::Acquire), 0);
    assert!(state.unconfirmed.load(Ordering::Acquire));
    drop(state);
    assert_eq!(
        std::fs::read(root.join("original.txt")).unwrap(),
        exact.as_bytes()
    );
    drop(
        directory
            .mutation_lease()
            .expect("begun write lease retired"),
    );
    assert_unknown_once(&f, &run, &request, &call).await;
    assert_eq!(
        std::fs::read(root.join("original.txt")).unwrap(),
        exact.as_bytes()
    );
    bounded(end(&f, &run)).await;
    bounded(f.close()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_mcp_owner_abort_while_file_capacity_waits_never_begins_or_refunds() {
    let f = bounded(original::fixture()).await;
    let (project, _) = project(&f).await;
    let mut intent = original::intent();
    intent.project_directory_id = Some(project);
    let (run, request, lease, tools) = bounded(owned(&f, "mcp-physical-never-begun", intent)).await;
    let (proof, session) = bounded(ready(&f, &tools)).await;
    let committed = probe(&tools, Stage::Committed).await;
    let committed_release = ReleaseProbe(|| committed.release());
    let waiting = effect::Probe::new(effect::Stage::CapacityWait);
    let waiting_release = ReleaseProbe(|| waiting.release());
    f.resources
        .handles
        .lifecycle
        .install_file_effect_probe(waiting.clone());
    let capacity = bounded(f.resources.handles.lifecycle.hold_file_effect_capacity()).await;
    let arguments = add_file("never.txt", "must not be published 雪\n");
    let body = rpc(
        2,
        "tools/call",
        json!({"name":"file_patch","arguments":arguments}),
    );
    let caller = tokio::spawn({
        let proof = proof.clone();
        let session = session.clone();
        let body = body.clone();
        async move { proof.receive(&body, Some(&session)).await }
    });
    bounded(committed.reached()).await;
    let call = accepted_call(&f, &run, "file_patch", &arguments).await;
    drop(committed_release);
    bounded(waiting.reached()).await;
    committed.abort_owner();
    assert!(bounded(caller).await.unwrap().is_err());
    assert!(bounded(proof.receive(&body, Some(&session))).await.is_err());
    // Capacity waiting is still on the aborted async owner: no blocking effect
    // was admitted, so finish must retire without releasing held capacity.
    assert!(bounded(tools.finish()).await.is_err());
    drop(proof);
    drop(lease);
    drop(waiting_release);
    assert!(!f
        .resources
        .data_dir
        .join("physical-project/never.txt")
        .exists());
    assert_unknown_once(&f, &run, &request, &call).await;
    assert!(!f
        .resources
        .data_dir
        .join("physical-project/never.txt")
        .exists());
    drop(capacity);
    bounded(end(&f, &run)).await;
    bounded(f.close()).await;
}

#[cfg(target_os = "linux")]
const COMMAND: &str = concat!(
    "sleep 30 & child=$!; printf x >> starts; ",
    "printf '%s %s\\n' \"$$\" \"$child\" > started.tmp; ",
    "mv started.tmp started; wait \"$child\""
);

#[cfg(target_os = "linux")]
fn process_start(pid: u32) -> Option<String> {
    let stat = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => panic!("cannot observe owned fixture PID: {error}"),
    };
    // Identity includes start ticks so PID reuse is not mistaken for a survivor.
    let (_, fields) = stat.rsplit_once(')').expect("kernel process stat");
    Some(
        fields
            .split_whitespace()
            .nth(19)
            .expect("kernel process start ticks")
            .into(),
    )
}

#[cfg(target_os = "linux")]
async fn started_processes(root: &Path) -> Vec<(u32, String)> {
    bounded(async {
        loop {
            match std::fs::read_to_string(root.join("started")) {
                Ok(marker) => {
                    let pids = marker
                        .split_whitespace()
                        .map(|pid| pid.parse::<u32>().unwrap())
                        .collect::<Vec<_>>();
                    assert_eq!(pids.len(), 2, "atomic marker contains shell and child PIDs");
                    assert_ne!(pids[0], pids[1]);
                    return pids
                        .into_iter()
                        .map(|pid| {
                            assert!(pid > 1);
                            (
                                pid,
                                process_start(pid).expect("real owned command process is live"),
                            )
                        })
                        .collect();
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("cannot read real command start marker: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
}

// Both tests drive the SAME physical command supervisor. For list_projects this
// command belongs to a detached BeforeTool hook, before any original-tool debit.
#[cfg(target_os = "linux")]
async fn abort_command(
    f: &original::Fixture,
    lease: Lease,
    tools: ToolLease,
    name: &str,
    arguments: Value,
) -> ToolCall {
    assert_ne!(
        rustix::process::getuid().as_raw(),
        0,
        "real command tests require non-root"
    );
    assert_eq!(rustix::process::getuid(), rustix::process::geteuid());
    let run = lease.scope.run.clone();
    let root = f.resources.data_dir.join("physical-project");
    let scope = Arc::downgrade(&lease.scope);
    let state = tools.tools.clone();
    let directory = state.project.get().unwrap().1.clone();
    let (proof, session) = bounded(ready(f, &tools)).await;
    let committed = probe(&tools, Stage::Committed).await;
    let committed_release = ReleaseProbe(|| committed.release());
    let spawned = crate::execution::command::Probe::new(crate::execution::command::Stage::Spawned);
    let spawned_release = ReleaseProbe(|| spawned.release());
    f.resources
        .handles
        .lifecycle
        .install_command_probe(spawned.clone());
    let body = rpc(2, "tools/call", json!({"name":name,"arguments":arguments}));
    let caller = tokio::spawn({
        let proof = proof.clone();
        let session = session.clone();
        let body = body.clone();
        async move { proof.receive(&body, Some(&session)).await }
    });
    bounded(committed.reached()).await;
    let call = accepted_call(f, &run, name, &arguments).await;
    drop(committed_release);
    // Reaching Spawned necessarily passed the executor's exact read-only
    // require_supervisor preflight from this backend namespace. No skip/fallback.
    bounded(spawned.reached()).await;
    let processes = started_processes(&root).await;
    assert_eq!(std::fs::read(root.join("starts")).unwrap(), b"x");
    committed.abort_owner();
    assert!(
        bounded(caller).await.unwrap().is_err(),
        "registered owner was aborted, not HTTP waiter"
    );
    assert!(
        bounded(proof.receive(&body, Some(&session))).await.is_err(),
        "same request cannot replay"
    );
    let mut finish = Box::pin(tools.finish());
    assert!(futures_util::poll!(&mut finish).is_pending());
    bounded(proof.wait_for_close()).await;
    drop(proof);
    drop(lease);
    assert_custody(f, &run, &state);
    assert!(
        scope.strong_count() > 1,
        "physical command retains the original MCP scope independently of finish"
    );
    assert_project_busy(&directory);

    let cleanup = crate::execution::command::Probe::new(crate::execution::command::Stage::Cleanup);
    let cleanup_release = ReleaseProbe(|| cleanup.release());
    f.resources
        .handles
        .lifecycle
        .install_command_probe(cleanup.clone());
    drop(spawned_release);
    bounded(cleanup.reached()).await;
    assert_custody(f, &run, &state);
    assert!(
        scope.strong_count() > 1,
        "detached nonterminal hooks must inherit original MCP custody too"
    );
    assert!(
        futures_util::poll!(&mut finish).is_pending(),
        "cleanup entry is not settled physical cleanup"
    );
    assert_project_busy(&directory);
    for (pid, start) in &processes {
        assert_eq!(
            process_start(*pid).as_ref(),
            Some(start),
            "owned command/child survives until actual cleanup"
        );
    }
    drop(cleanup_release);
    assert!(
        bounded(finish).await.is_err(),
        "physical cleanup cannot confirm a lost MCP receipt"
    );
    assert_eq!(state.pending.load(Ordering::Acquire), 0);
    assert!(state.unconfirmed.load(Ordering::Acquire));
    drop(state);
    bounded(async {
        while processes
            .iter()
            .any(|(pid, start)| process_start(*pid).as_ref() == Some(start))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    drop(
        directory
            .mutation_lease()
            .expect("actual cleanup released the protected project lease"),
    );
    assert_eq!(
        std::fs::read(root.join("starts")).unwrap(),
        b"x",
        "no command replay"
    );
    call
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires a non-root, usable user-systemd supervisor; run explicitly"]
async fn actual_mcp_owner_abort_keeps_run_command_custody_through_spawn_and_cleanup() {
    let f = bounded(original::fixture()).await;
    let (project, _) = project(&f).await;
    let mut intent = original::intent();
    intent.project_directory_id = Some(project);
    intent.access_scope = kanto_contracts::runs::access::AccessScope::FullAccess;
    let (run, request, lease, tools) = bounded(owned(&f, "mcp-physical-command", intent)).await;
    let call = abort_command(
        &f,
        lease,
        tools,
        "command_run",
        json!({"command":COMMAND,"cwd":".","timeout_seconds":5}),
    )
    .await;
    assert_unknown_once(&f, &run, &request, &call).await;
    assert_eq!(
        std::fs::read(f.resources.data_dir.join("physical-project/starts")).unwrap(),
        b"x"
    );
    bounded(end(&f, &run)).await;
    bounded(f.close()).await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires a non-root, usable user-systemd supervisor; run explicitly"]
async fn actual_mcp_owner_abort_keeps_generic_before_tool_detached_hook_custody_through_cleanup() {
    use kanto_contracts::hooks::*;
    let f = bounded(original::fixture()).await;
    let (project, _) = project(&f).await;
    let installation = crate::hooks_effects::command_installation(f.resources.clone());
    let mut draft = crate::hooks::tests::draft(HookEventKind::BeforeTool);
    draft.timeout_seconds = 5;
    draft.filter.tool_kinds = vec!["list_projects".into()];
    draft.scope = HookScope::Project {
        directory_id: project.clone(),
    };
    draft.action = HookAction::Check {
        check: HookCheck::Command {
            command: HookCommand {
                executable: "/bin/sh".into(),
                arguments: vec!["-c".into(), COMMAND.into()],
                cwd: ".".into(),
                secrets: vec![],
            },
        },
    };
    let definition = bounded(crate::hooks::save(
        &f.caller,
        HookSaveRequest {
            id: "physical-check".into(),
            expected_revision: 0,
            mutation_id: "save-physical-check".into(),
            draft,
        },
        &Default::default(),
    ))
    .await
    .unwrap();
    let definition = bounded(crate::hooks::enable(
        &f.caller,
        HookEnableRequest {
            id: definition.id,
            expected_revision: definition.revision,
            mutation_id: "enable-physical-check".into(),
            enabled: true,
        },
        &installation,
    ))
    .await
    .unwrap();
    let mut intent = original::intent();
    intent.project_directory_id = Some(project);
    // This seed has no SandboxWithTools scope: actual commands require FullAccess.
    intent.access_scope = kanto_contracts::runs::access::AccessScope::FullAccess;
    let (run, request, lease, tools) = bounded(owned_with_hooks(
        &f,
        "mcp-physical-hook",
        intent,
        Some(installation),
        false,
    ))
    .await;
    let call = abort_command(&f, lease, tools, "list_projects", json!({})).await;
    assert_unknown_once(&f, &run, &request, &call).await;
    let activity = bounded(crate::hooks::activity(
        &f.resources.store.database,
        f.caller.principal(),
        HookActivityRequest {
            hook_id: Some(definition.id.clone()),
            before_sequence: None,
            limit: 10,
        },
    ))
    .await
    .unwrap()
    .invocations;
    assert_eq!(activity.len(), 1);
    let invocation = &activity[0];
    assert_eq!(invocation.definition_revision, definition.revision);
    assert_eq!(invocation.event, HookEventKind::BeforeTool);
    assert_eq!(
        invocation.event_id,
        crate::hooks::native::event_id(&run, HookEventKind::BeforeTool, &call.id, None)
    );
    assert_eq!(invocation.run_id.as_deref(), Some(run.as_str()));
    assert!(!invocation.is_test);
    assert_eq!(
        invocation.state,
        HookInvocationState::Cancelled,
        "closed MCP authority stops the real hook command; no passing check"
    );
    assert!(
        invocation.output_withheld && invocation.stdout.is_none() && invocation.stderr.is_none()
    );
    assert_eq!(
        std::fs::read(f.resources.data_dir.join("physical-project/starts")).unwrap(),
        b"x"
    );
    bounded(end(&f, &run)).await;
    bounded(f.close()).await;
}
