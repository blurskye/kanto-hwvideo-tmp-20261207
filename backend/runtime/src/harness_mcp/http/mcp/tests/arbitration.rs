//! Physical recovery exclusion and conditional canonical-writer arbitration.
//! A stale scan alongside a live MCP result below borrows the SAME original
//! RunOwner: it is writer-only coverage, NOT a second physical recovery owner or
//! an executing-engine end-to-end claim. Real recovery starts after retirement.
#![cfg(unix)]

use super::*;
use crate::conversations::StoredMessage;
use crate::projects::{effect, Directory, Projects};
use crate::runs::events::{self, recovery_probe::RecoveryScanProbe};
use crate::storage::db::queries::{conversations, runs::submissions::tests as budget};
use kanto_contracts::{
    hooks::HookActivityRequest,
    providers::wire::{ChatMessage, ChatRole, ToolCall},
    tools::ToolPresentation,
};
use std::{os::unix::fs::MetadataExt, path::Path};

const EXACT: &str = "原文 e\u{301} 👩‍💻\n▎\n";
const INTERRUPTION: &str = "Run interrupted by a backend restart; accepted work was not replayed.";

async fn project(f: &original::Fixture) -> (String, Directory) {
    let root = f.resources.data_dir.join("arbitration-project");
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

fn file_evidence(path: &Path) -> (u64, u64, Vec<u8>) {
    let metadata = std::fs::metadata(path).unwrap();
    assert!(metadata.is_file());
    (metadata.dev(), metadata.ino(), std::fs::read(path).unwrap())
}

async fn canonical_snapshot(
    f: &original::Fixture,
    run: &str,
    request: &AdmittedRunRequest,
) -> (
    Vec<(i64, AgentEvent)>,
    Vec<StoredMessage>,
    budget::ExecutionFacts,
) {
    let database = &f.resources.store.database;
    (
        bounded(events::events_after(database, run, 0))
            .await
            .unwrap(),
        bounded(conversations::load_chat(database, request.chat_id()))
            .await
            .unwrap(),
        bounded(budget::execution_facts(database, run)).await,
    )
}

async fn assert_live_recovery_refused(
    f: &original::Fixture,
    run: &str,
    request: &AdmittedRunRequest,
) {
    // No running-registry fast path masks the actual physical claim refusal.
    assert!(!f
        .resources
        .handles
        .running_runs
        .lock()
        .unwrap()
        .contains(run));
    assert!(
        coordinator::try_acquire_run_owner(&f.resources.data_dir, run)
            .unwrap()
            .is_none()
    );
    let before = canonical_snapshot(f, run, request).await;
    assert_eq!(
        bounded(lifecycle::status(&f.resources.store.database, run))
            .await
            .unwrap(),
        Some(RunLifecycleState::Running)
    );
    bounded(coordinator::ensure_run_started(&f.context(), run))
        .await
        .unwrap();
    assert_eq!(canonical_snapshot(f, run, request).await, before);
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
}

// Explicit retained custody only. This helper never acquires/mints an owner,
// starts an engine, settles a lifecycle or dispatches a tool.
fn spawn_scoped_writer(
    f: &original::Fixture,
    run: &str,
    chat_id: i64,
    owner: Arc<coordinator::RunOwner>,
    scan: Arc<RecoveryScanProbe>,
) -> tokio::task::JoinHandle<anyhow::Result<()>> {
    let database = f.resources.store.database.clone();
    let data_dir = f.resources.data_dir.clone();
    let run = run.to_owned();
    tokio::spawn(async move {
        owner.verify_run(&data_dir, &run)?;
        let result = scan
            .scope(events::persist_unfinished_tools(
                &database,
                chat_id,
                &run,
                crate::runs::lifecycle::TerminalStatus::Interrupted,
                INTERRUPTION,
            ))
            .await;
        drop(owner);
        result
    })
}

fn accepted_call(events: &[(i64, AgentEvent)], arguments: &Value) -> (ToolCall, ToolPresentation) {
    let starts = events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolStarted {
                call_id,
                name,
                target,
                presentation_json,
            } => Some((call_id, name, target, presentation_json)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(starts.len(), 1);
    let (id, name, target, presentation) = starts[0];
    assert_eq!(name, "file_patch");
    let presentation: ToolPresentation =
        serde_json::from_str(presentation.as_deref().unwrap()).unwrap();
    assert_eq!(&presentation.target, target);
    assert_eq!(presentation.duration_ms, None);
    assert_eq!(&presentation.arguments, arguments);
    assert_eq!(presentation.after, None);
    let deltas = events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolArgumentsDelta { call_id, delta } => Some((call_id, delta)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let exact_arguments = serde_json::to_string(arguments).unwrap();
    assert_eq!(deltas, vec![(id, &exact_arguments)]);
    assert!(!events
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::ToolResult { .. })));
    (
        ToolCall {
            id: id.clone(),
            name: name.clone(),
            arguments: arguments.clone(),
        },
        presentation,
    )
}

// Read the actual receipt, never construct one. Every observable representation
// must carry its exact identity, output, presentation and measured/unknown time.
fn assert_receipt(
    events: &[(i64, AgentEvent)],
    rows: &[StoredMessage],
    call: &ToolCall,
    outcome: ToolOutcome,
) -> (String, ToolPresentation) {
    let result = super::tool_result::assert_receipt(events, rows, call, outcome);
    assert_eq!(
        result.1.duration_ms.is_none(),
        outcome == ToolOutcome::Unknown
    );
    result
}

fn assert_one_debit(facts: &budget::ExecutionFacts) {
    assert_eq!(facts.lifecycle, "running");
    assert_eq!(facts.tool_limit, 1);
    assert_eq!(facts.tool_used, 1);
    assert_eq!(facts.model_limit, 2);
    assert_eq!(facts.model_used, 0);
}

async fn assert_no_hooks_or_model_send(f: &original::Fixture) {
    assert!(bounded(crate::hooks::activity(
        &f.resources.store.database,
        f.caller.principal(),
        HookActivityRequest {
            hook_id: None,
            before_sequence: None,
            limit: 10,
        },
    ))
    .await
    .unwrap()
    .invocations
    .is_empty());
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
}

async fn wait_for_retirement(f: &original::Fixture) {
    bounded(async {
        while f.resources.handles.lifecycle.outstanding() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_owner_excludes_recovery_and_known_success_or_failure_wins_conditional_stale_scan() {
    for succeeded in [true, false] {
        let f = bounded(original::fixture()).await;
        let configuration = bounded(crate::configuration::service::load(
            &f.resources.store.database,
            f.caller.principal(),
        ))
        .await
        .unwrap();
        let (project, directory) = project(&f).await;
        let root = f.resources.data_dir.join("arbitration-project");
        let target = root.join("original.txt");
        if !succeeded {
            // A real physical write failure, not a fake tool result/transport
            // error: the descriptor-relative executor refuses a directory.
            std::fs::create_dir(&target).unwrap();
        }
        let mut intent = original::intent();
        intent.project_directory_id = Some(project);
        let (run, request, lease, tools) = bounded(owned(&f, "mcp-known-stale-scan", intent)).await;
        let (proof, session) = bounded(ready(&f, &tools)).await;
        let settled = Probe::new(Stage::Settled);
        let settled_release = ReleaseProbe(|| settled.release());
        assert!(tools.tools.probe.set(settled.clone()).is_ok());
        let physical = effect::Probe::new(effect::Stage::Begun);
        let physical_release = ReleaseProbe(|| physical.release());
        f.resources
            .handles
            .lifecycle
            .install_file_effect_probe(physical.clone());
        let arguments = add_file("original.txt", EXACT);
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
        bounded(physical.reached()).await;
        assert_eq!(tools.tools.pending.load(Ordering::Acquire), 1);
        let begun = canonical_snapshot(&f, &run, &request).await;
        assert_one_debit(&begun.2);
        let (call, initial_presentation) = accepted_call(&begun.0, &arguments);
        assert!(!begun.1.iter().any(|row| row.role == "tool"));
        assert_live_recovery_refused(&f, &run, &request).await;
        assert_eq!(target.exists(), !succeeded);
        if !succeeded {
            assert!(std::fs::read_dir(&target).unwrap().next().is_none());
        }

        // Conditional WRITER arbitration under the SAME original owner. The
        // supported coordinator above refuses a second physical recovery owner.
        let scan = RecoveryScanProbe::new(2); // writer + observing fixture
        let scan_release = ReleaseProbe(|| scan.release());
        let writer = spawn_scoped_writer(
            &f,
            &run,
            request.chat_id(),
            lease.scope.owner.clone(),
            scan.clone(),
        );
        // release() opens the watch gate, not the rendezvous barrier. Retain an
        // abort handle too, so a failed rendezvous cannot strand test custody.
        let writer_abort = writer.abort_handle();
        let _abort_writer = ReleaseProbe(move || writer_abort.abort());
        bounded(scan.reached()).await;
        assert_eq!(canonical_snapshot(&f, &run, &request).await, begun);
        drop(physical_release);
        bounded(settled.reached()).await;
        let canonical = canonical_snapshot(&f, &run, &request).await;
        assert_eq!(canonical.2, begun.2);
        assert_eq!(canonical.0.len(), begun.0.len() + 1);
        assert_eq!(&canonical.0[..begun.0.len()], begun.0.as_slice());
        assert_eq!(canonical.1.len(), begun.1.len() + 1);
        assert_eq!(&canonical.1[..begun.1.len()], begun.1.as_slice());
        let outcome = if succeeded {
            ToolOutcome::Success
        } else {
            ToolOutcome::Failure
        };
        let (output, presentation) = assert_receipt(&canonical.0, &canonical.1, &call, outcome);
        assert_eq!(
            output,
            if succeeded {
                "Created original.txt:\n1: 原文 e\u{301} 👩‍💻\n2: ▎".to_owned()
            } else {
                "Nothing was changed: Cannot edit original.txt: Only regular files can be read."
                    .into()
            }
        );
        let mut expected_presentation = initial_presentation;
        expected_presentation.duration_ms = presentation.duration_ms;
        // The result adds the applied diff and its file count.
        expected_presentation.target = presentation.target.clone();
        expected_presentation.project_details = presentation.project_details.clone();
        assert_eq!(presentation, expected_presentation);
        let published = if succeeded {
            Some(file_evidence(&target))
        } else {
            None
        };
        if let Some((_, _, bytes)) = &published {
            assert_eq!(bytes, EXACT.as_bytes());
        }
        assert_live_recovery_refused(&f, &run, &request).await;
        drop(scan_release);
        bounded(writer).await.unwrap().unwrap();
        assert_eq!(canonical_snapshot(&f, &run, &request).await, canonical);
        assert_eq!(
            if succeeded {
                Some(file_evidence(&target))
            } else {
                None
            },
            published
        );
        if !succeeded {
            assert!(target.is_dir());
            assert!(std::fs::read_dir(&target).unwrap().next().is_none());
        }
        drop(settled_release);
        let response = bounded(caller).await.unwrap().unwrap().payload.unwrap();
        assert_eq!(response["result"]["isError"], !succeeded);
        assert_eq!(response["result"]["content"][0]["text"], output);
        assert!(bounded(proof.receive(&body, Some(&session))).await.is_err());
        bounded(tools.finish()).await.unwrap();
        drop(proof);
        drop(lease);
        wait_for_retirement(&f).await;
        let recovery_owner = coordinator::try_acquire_run_owner(&f.resources.data_dir, &run)
            .unwrap()
            .expect("only retired original custody permits a recovery claim");
        for _ in 0..2 {
            bounded(events::persist_unfinished_tools(
                &f.resources.store.database,
                request.chat_id(),
                &run,
                crate::runs::lifecycle::TerminalStatus::Interrupted,
                INTERRUPTION,
            ))
            .await
            .unwrap();
            assert_eq!(canonical_snapshot(&f, &run, &request).await, canonical);
        }
        assert_eq!(
            if succeeded {
                Some(file_evidence(&target))
            } else {
                None
            },
            published
        );
        if !succeeded {
            assert!(target.is_dir());
            assert!(std::fs::read_dir(&target).unwrap().next().is_none());
        }
        drop(
            directory
                .mutation_lease()
                .expect("original physical project lease retired"),
        );
        assert_no_hooks_or_model_send(&f).await;
        assert_eq!(
            bounded(crate::configuration::service::load(
                &f.resources.store.database,
                f.caller.principal(),
            ))
            .await
            .unwrap(),
            configuration,
            "no budget widening, memory opt-in or pin/default mutation"
        );
        bounded(end(&f, &run)).await;
        drop(recovery_owner);
        bounded(f.close()).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retired_actual_owner_allows_one_unknown_from_two_stale_recovery_writers_without_replay() {
    let f = bounded(original::fixture()).await;
    let configuration = bounded(crate::configuration::service::load(
        &f.resources.store.database,
        f.caller.principal(),
    ))
    .await
    .unwrap();
    let (project, directory) = project(&f).await;
    let target = f
        .resources
        .data_dir
        .join("arbitration-project/original.txt");
    let mut intent = original::intent();
    intent.project_directory_id = Some(project);
    let (run, request, lease, tools) = bounded(owned(&f, "mcp-two-recovery-writers", intent)).await;
    let token = tools.token().to_owned();
    let state = tools.tools.clone();
    let committed = Probe::new(Stage::Committed);
    let committed_release = ReleaseProbe(|| committed.release());
    assert!(tools.tools.probe.set(committed.clone()).is_ok());
    let physical = effect::Probe::new(effect::Stage::Begun);
    let physical_release = ReleaseProbe(|| physical.release());
    f.resources
        .handles
        .lifecycle
        .install_file_effect_probe(physical.clone());
    let (proof, session) = bounded(ready(&f, &tools)).await;
    let arguments = add_file("original.txt", EXACT);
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
    let accepted = canonical_snapshot(&f, &run, &request).await;
    assert_eq!(accepted.2.tool_used, 0, "acceptance is not dispatch/debit");
    let (call, initial_presentation) = accepted_call(&accepted.0, &arguments);
    drop(committed_release);
    bounded(physical.reached()).await;
    assert!(!target.exists());
    assert_live_recovery_refused(&f, &run, &request).await;
    // Abort the registered lifecycle-owned MCP task via its actual AbortHandle,
    // NOT the HTTP waiter; already-begun file custody must survive this abort.
    committed.abort_owner();
    assert!(bounded(caller).await.unwrap().is_err());
    assert!(bounded(proof.receive(&body, Some(&session))).await.is_err());
    let mut finish = Box::pin(tools.finish());
    assert!(futures_util::poll!(&mut finish).is_pending());
    bounded(proof.wait_for_close()).await;
    drop(proof);
    drop(lease);
    assert_eq!(state.pending.load(Ordering::Acquire), 1);
    assert_live_recovery_refused(&f, &run, &request).await;
    assert!(!target.exists());
    assert!(futures_util::poll!(&mut finish).is_pending());
    drop(physical_release);
    assert!(
        bounded(finish).await.is_err(),
        "physical bytes are not a confirmed canonical receipt"
    );
    assert_eq!(state.pending.load(Ordering::Acquire), 0);
    assert!(state.unconfirmed.load(Ordering::Acquire));
    drop(state);
    wait_for_retirement(&f).await;
    drop(
        directory
            .mutation_lease()
            .expect("begun file IO has retired"),
    );
    let published = file_evidence(&target);
    assert_eq!(published.2, EXACT.as_bytes());
    let before = canonical_snapshot(&f, &run, &request).await;
    assert_one_debit(&before.2);
    assert_eq!(before.0, accepted.0);
    assert_eq!(before.1, accepted.1);
    assert_eq!(before.2.snapshot, accepted.2.snapshot);
    assert_eq!(before.2.deadline, accepted.2.deadline);
    let recovery_owner = coordinator::try_acquire_run_owner(&f.resources.data_dir, &run)
        .unwrap()
        .expect("the ONE legitimate recovery owner follows actual retirement");
    assert!(
        coordinator::try_acquire_run_owner(&f.resources.data_dir, &run)
            .unwrap()
            .is_none()
    );
    assert!(bounded(
        f.resources
            .handles
            .engine_plugins
            .authorize_mcp(&f.resources, &token)
    )
    .await
    .is_err());
    assert!(
        bounded(f.resources.handles.engine_plugins.register(
            &f.resources,
            &f.caller,
            &run,
            &request,
            recovery_owner.clone(),
            "native-original",
        ))
        .await
        .is_err(),
        "recovery cannot reissue the retired original native binding"
    );
    assert_eq!(canonical_snapshot(&f, &run, &request).await, before);

    // TWO event writers share this ONE recovery RunOwner. Both must scan the
    // real unresolved accepted start before either can obtain the writer.
    let scan = RecoveryScanProbe::new(3); // two writers + observing fixture
    let scan_release = ReleaseProbe(|| scan.release());
    let first = spawn_scoped_writer(
        &f,
        &run,
        request.chat_id(),
        recovery_owner.clone(),
        scan.clone(),
    );
    let first_abort = first.abort_handle();
    let _abort_first = ReleaseProbe(move || first_abort.abort());
    let second = spawn_scoped_writer(
        &f,
        &run,
        request.chat_id(),
        recovery_owner.clone(),
        scan.clone(),
    );
    let second_abort = second.abort_handle();
    let _abort_second = ReleaseProbe(move || second_abort.abort());
    bounded(scan.reached()).await;
    assert!(!first.is_finished() && !second.is_finished());
    assert_eq!(canonical_snapshot(&f, &run, &request).await, before);
    assert_eq!(file_evidence(&target), published);
    drop(scan_release);
    bounded(first).await.unwrap().unwrap();
    bounded(second).await.unwrap().unwrap();
    let recovered = canonical_snapshot(&f, &run, &request).await;
    assert_eq!(
        recovered.2, before.2,
        "no recovery debit, refund, authority or pin change"
    );
    let (output, presentation) =
        assert_receipt(&recovered.0, &recovered.1, &call, ToolOutcome::Unknown);
    assert_eq!(
        output,
        format!("Interrupted: {INTERRUPTION} Original MCP outcome is unknown; no replay or refund was authorized.")
    );
    assert_eq!(
        presentation, initial_presentation,
        "Unknown preserves original presentation and has no measured duration"
    );
    assert_eq!(recovered.0.len(), before.0.len() + 1);
    assert_eq!(&recovered.0[..before.0.len()], before.0.as_slice());
    assert_eq!(recovered.1.len(), before.1.len() + 1);
    assert_eq!(&recovered.1[..before.1.len()], before.1.as_slice());
    for _ in 0..2 {
        bounded(events::persist_unfinished_tools(
            &f.resources.store.database,
            request.chat_id(),
            &run,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            INTERRUPTION,
        ))
        .await
        .unwrap();
        assert_eq!(canonical_snapshot(&f, &run, &request).await, recovered);
        assert_eq!(
            file_evidence(&target),
            published,
            "recovery never republishes begun bytes"
        );
    }
    assert_no_hooks_or_model_send(&f).await;
    assert_eq!(
        bounded(crate::configuration::service::load(
            &f.resources.store.database,
            f.caller.principal(),
        ))
        .await
        .unwrap(),
        configuration,
        "original one-slot configuration and disabled memory stay unchanged"
    );
    bounded(end(&f, &run)).await;
    drop(recovery_owner);
    bounded(f.close()).await;
}

// Actual coordinator recovery, not the evidence helper or a fixture-held claim.
// Accepted-but-never-dispatched work remains unresolved after original retirement.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_retired_mcp_recovers_unknown_before_terminal_and_repeated_recovery_is_unchanged(
) {
    let f = bounded(original::fixture()).await;
    let (project, _) = project(&f).await;
    let mut intent = original::intent();
    intent.project_directory_id = Some(project);
    let (run, request, lease, tools) = bounded(owned(&f, "mcp-cancelled-recovery", intent)).await;
    let (proof, session) = bounded(ready(&f, &tools)).await;
    let committed = Probe::new(Stage::Committed);
    let release = ReleaseProbe(|| committed.release());
    assert!(tools.tools.probe.set(committed.clone()).is_ok());
    let arguments = add_file("original.txt", EXACT);
    let body = rpc(
        2,
        "tools/call",
        json!({"name":"file_patch","arguments":arguments}),
    );
    let caller = tokio::spawn({
        let proof = proof.clone();
        async move { proof.receive(&body, Some(&session)).await }
    });
    let abort = caller.abort_handle();
    let _abort_waiter = ReleaseProbe(move || abort.abort());
    bounded(committed.reached()).await;
    let accepted = canonical_snapshot(&f, &run, &request).await;
    let (call, presentation) = accepted_call(&accepted.0, &arguments);
    assert_eq!(accepted.2.tool_used, 0);
    assert_live_recovery_refused(&f, &run, &request).await;
    committed.abort_owner();
    assert!(bounded(caller).await.unwrap().is_err());
    drop(release);
    assert!(bounded(tools.finish()).await.is_err());
    drop(proof);
    drop(lease);
    wait_for_retirement(&f).await;
    let owner = coordinator::try_acquire_run_owner(&f.resources.data_dir, &run)
        .unwrap()
        .expect("original physical custody retired");
    drop(owner); // actual ensure_run_started, not the fixture, owns recovery.
    assert!(bounded(crate::runs::cancellation::request_cancellation(
        &f.resources.store.database,
        &run,
    ))
    .await
    .unwrap());
    let cancelling = canonical_snapshot(&f, &run, &request).await;
    assert_eq!(cancelling.2.lifecycle, "cancelling");
    bounded(coordinator::ensure_run_started(&f.context(), &run))
        .await
        .unwrap();
    let recovered = canonical_snapshot(&f, &run, &request).await;
    assert_eq!(recovered.2.lifecycle, "cancelled");
    assert_eq!(recovered.2.snapshot, cancelling.2.snapshot);
    assert_eq!((recovered.2.tool_used, recovered.2.model_used), (0, 0));
    assert_eq!(recovered.2.deadline, cancelling.2.deadline);
    let results = recovered
        .0
        .iter()
        .filter(|(_, event)| matches!(event, AgentEvent::ToolResult { .. }))
        .collect::<Vec<_>>();
    assert_eq!(
        results.len(),
        1,
        "actual cancelling recovery must settle the original MCP receipt before terminalization"
    );
    let done = recovered
        .0
        .iter()
        .filter(|(_, event)| matches!(event, AgentEvent::Done))
        .collect::<Vec<_>>();
    assert_eq!(done.len(), 1);
    assert!(
        results[0].0 < done[0].0,
        "tool evidence precedes terminal Done, never goal success"
    );
    assert!(!recovered
        .0
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)));
    let receipt_events = recovered
        .0
        .iter()
        .filter(|(_, event)| !matches!(event, AgentEvent::Done))
        .cloned()
        .collect::<Vec<_>>();
    let (output, recovered_presentation) =
        assert_receipt(&receipt_events, &recovered.1, &call, ToolOutcome::Unknown);
    assert_eq!(recovered_presentation, presentation);
    assert_eq!(output, "Cancelled: Run cancelled. Original MCP outcome is unknown; no replay or refund was authorized.");
    assert_eq!(recovered.1.len(), accepted.1.len() + 1);
    assert!(!f
        .resources
        .data_dir
        .join("arbitration-project/original.txt")
        .exists());
    for _ in 0..2 {
        bounded(coordinator::ensure_run_started(&f.context(), &run))
            .await
            .unwrap();
        assert_eq!(canonical_snapshot(&f, &run, &request).await, recovered);
    }
    assert_no_hooks_or_model_send(&f).await;
    bounded(f.close()).await;
}
