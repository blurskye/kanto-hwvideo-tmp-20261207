//! Saved, admitted AfterTool policy through the real MCP dispatcher and hook
//! invocation owner; native-engine/live/release acceptance is separate.
#![cfg(unix)]

use super::*;
use crate::hooks::{self, native};
use crate::storage::db::{
    queries::{conversations, runs::submissions::tests as budget},
    test_support::TestDirectory,
};
use kanto_contracts::{
    hooks::*,
    providers::wire::{ChatMessage, ToolCall},
};

const PRIVATE: &str = "PRIVATE after-tool 雪 e\u{301} 👩‍💻\n▎\n";
const PASSED: &str = "Check/action completed with a confirmed result.";
const DENIED: &str = "Hook denied or check failed. Original accepted effects, if any, remain.";
const UNAVAILABLE: &str = "Hook unavailable, denied, stopped or budget exhausted. Inspect support/authority; no passing check is claimed.";

#[tokio::test]
async fn known_before_tool_denial_and_unknown_after_tool_warning_both_drain() {
    for event in [HookEventKind::BeforeTool, HookEventKind::AfterTool] {
        let f = original::fixture().await;
        two_effects(&f).await;
        let (project, _) = project(&f).await;
        let mut installation = installed();
        let mut draft = file_check(&project, event, "list_projects", "missing-policy");
        if event == HookEventKind::AfterTool {
            installation.command = Some(Arc::new(|_| {
                Box::pin(async { Ok(hooks::HookEffectResult::Unknown) })
            }));
            draft.scope = HookScope::Project {
                directory_id: project.clone(),
            };
            draft.action = HookAction::Command {
                command: HookCommand {
                    executable: "/bin/sh".into(),
                    arguments: vec![],
                    cwd: ".".into(),
                    secrets: vec![],
                },
            };
        }
        save_enabled(&f, &installation, "gate", draft).await;
        let mut intent = original::intent();
        intent.project_directory_id = Some(project);
        intent.access_scope = kanto_contracts::runs::access::AccessScope::FullAccess;
        let (run, request, lease, tools) =
            owned_with_hooks(&f, "mcp-gate-settlement", intent, Some(installation), true).await;
        let (proof, session) = ready(&f, &tools).await;
        let response = proof
            .receive(
                &rpc(
                    2,
                    "tools/call",
                    json!({"name":"list_projects","arguments":{}}),
                ),
                Some(&session),
            )
            .await
            .unwrap()
            .payload
            .unwrap();
        let denied = event == HookEventKind::BeforeTool;
        assert_eq!(response["result"]["isError"], denied);
        if denied {
            assert!(response["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Required hook did not pass"));
        }
        let views = activity(&f).await;
        assert_eq!(views.len(), 1);
        if !denied {
            assert_eq!(views[0].state, HookInvocationState::Unknown);
        }
        let rows = conversations::load_chat(&f.resources.store.database, request.chat_id())
            .await
            .unwrap();
        assert_eq!(
            rows.iter()
                .filter(|m| m.role == "tool" && m.tool_success == Some(!denied))
                .count(),
            1
        );
        tools.drained().await.unwrap();
        tools.finish().await.unwrap();
        drop(proof);
        drop(lease);
        end(&f, &run).await;
        f.close().await;
    }
}

fn installed() -> hooks::HookInstallation {
    hooks::HookInstallation {
        events: hooks::NATIVE_EVENTS.to_vec(),
        ..Default::default()
    }
}

async fn two_effects(f: &original::Fixture) {
    let database = &f.resources.store.database;
    let before = bounded(crate::configuration::service::load(
        database,
        f.caller.principal(),
    ))
    .await
    .unwrap();
    assert_eq!(
        before.preferences.chat_budget.as_ref().unwrap().tool_calls,
        1
    );
    let mut value = before.clone();
    value.preferences.chat_budget.as_mut().unwrap().tool_calls = 2;
    let saved = bounded(crate::configuration::service::save_verified(
        &f.resources,
        &f.caller,
        value,
    ))
    .await
    .unwrap();
    assert_eq!(
        saved.preferences.chat_budget.as_ref().unwrap().tool_calls,
        2
    );
    let mut retained = saved;
    retained.revision = before.revision;
    retained.preferences.chat_budget = before.preferences.chat_budget.clone();
    assert_eq!(retained, before, "only TWO explicit tool/hook effects are admitted; memory and other defaults stay unchanged");
}

async fn project(f: &original::Fixture) -> (String, String) {
    let root = f.resources.data_dir.join("after-tool-project");
    std::fs::create_dir(&root).unwrap();
    project_at(f, &root).await
}

async fn project_at(f: &original::Fixture, root: &std::path::Path) -> (String, String) {
    std::fs::write(root.join("policy.txt"), PRIVATE).unwrap();
    let project = bounded(
        crate::projects::Projects::new(f.resources.store.database.clone())
            .register(f.caller.principal(), root.to_str().unwrap()),
    )
    .await
    .unwrap();
    let selection = bounded(crate::projects::selection::select(
        &f.resources.store.database,
        f.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Registered(project.id.clone()),
        None,
    ))
    .await
    .unwrap();
    let record = selection.record.unwrap();
    let expected = format!(
        "- ID {}: {} [current] ({}) — available",
        record.id,
        record.title,
        record.location.unwrap()
    );
    (project.id, expected)
}

fn file_check(project: &str, event: HookEventKind, tool: &str, path: &str) -> HookDraft {
    let mut draft = hooks::tests::draft(event);
    draft.filter.tool_kinds = vec![tool.into()];
    draft.action = HookAction::Check {
        check: HookCheck::FileExists {
            directory_id: project.into(),
            path: path.into(),
        },
    };
    draft
}

async fn save_enabled(
    f: &original::Fixture,
    installation: &hooks::HookInstallation,
    id: &str,
    draft: HookDraft,
) -> HookDefinition {
    assert!(hooks::support(&draft, installation).available);
    let definition = bounded(hooks::save(
        &f.caller,
        HookSaveRequest {
            id: id.into(),
            expected_revision: 0,
            mutation_id: format!("save-{id}"),
            draft,
        },
        installation,
    ))
    .await
    .unwrap();
    assert!(!definition.enabled, "saving is not enablement");
    bounded(hooks::enable(
        &f.caller,
        HookEnableRequest {
            id: definition.id,
            expected_revision: definition.revision,
            mutation_id: format!("enable-{id}"),
            enabled: true,
        },
        installation,
    ))
    .await
    .unwrap()
}

async fn activity(f: &original::Fixture) -> Vec<HookInvocationView> {
    bounded(hooks::activity(
        &f.resources.store.database,
        f.caller.principal(),
        HookActivityRequest {
            hook_id: None,
            before_sequence: None,
            limit: 20,
        },
    ))
    .await
    .unwrap()
    .invocations
}

fn spawn_call(
    proof: &McpRequestProof,
    session: &str,
    body: &[u8],
) -> tokio::task::JoinHandle<Result<McpResponse>> {
    let proof = proof.clone();
    let session = session.to_owned();
    let body = body.to_owned();
    tokio::spawn(async move { proof.receive(&body, Some(&session)).await })
}

// Reconstruct identity only from the committed canonical start/result, never a
// fabricated tool result. Check the original transport body separately.
async fn assert_result(
    f: &original::Fixture,
    run: &str,
    request: &AdmittedRunRequest,
    name: &str,
    arguments: &Value,
    output: &str,
    outcome: ToolOutcome,
) -> ToolCall {
    let database = &f.resources.store.database;
    let events = bounded(crate::runs::events::events_after(database, run, 0))
        .await
        .unwrap();
    let id = events
        .iter()
        .find_map(|(_, event)| match event {
            AgentEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .unwrap();
    let call = ToolCall {
        id,
        name: name.into(),
        arguments: arguments.clone(),
    };
    let rows = bounded(conversations::load_chat(database, request.chat_id()))
        .await
        .unwrap();
    let (actual, presentation) = super::tool_result::assert_receipt(&events, &rows, &call, outcome);
    assert_eq!(actual, output);
    assert!(presentation.duration_ms.is_some());
    assert_eq!(
        bounded(lifecycle::status(database, run)).await.unwrap(),
        Some(RunLifecycleState::Running)
    );
    call
}

fn assert_invocation(
    view: &HookInvocationView,
    definition: &HookDefinition,
    run: &str,
    call: &ToolCall,
    kind: HookEventKind,
    path: Option<&str>,
) {
    assert_eq!(view.hook_id, definition.id);
    assert_eq!(view.definition_revision, definition.revision);
    assert_eq!(view.event, kind);
    assert_eq!(view.event_id, native::event_id(run, kind, &call.id, path));
    assert_eq!(view.run_id.as_deref(), Some(run));
    assert!(
        !view.is_test,
        "ordinary frozen capture, not Settings Test dispatch"
    );
    assert!(view.output_withheld && view.stdout.is_none() && view.stderr.is_none());
    assert!(!serde_json::to_string(view).unwrap().contains("PRIVATE"));
}

async fn canonical_snapshot(
    f: &original::Fixture,
    run: &str,
    request: &AdmittedRunRequest,
) -> (Value, Vec<crate::conversations::StoredMessage>) {
    let database = &f.resources.store.database;
    (
        serde_json::to_value(
            bounded(crate::runs::events::events_after(database, run, 0))
                .await
                .unwrap(),
        )
        .unwrap(),
        bounded(conversations::load_chat(database, request.chat_id()))
            .await
            .unwrap(),
    )
}

async fn wait_for_retirement(f: &original::Fixture) {
    bounded(async {
        while f.resources.handles.lifecycle.outstanding() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

// Caller holds the genuine recovery RunOwner, after every detached owner joined.
// Exercise the existing recovery writer twice; do not implement recovery here.
async fn assert_settled_recovery(f: &original::Fixture, run: &str, request: &AdmittedRunRequest) {
    let database = &f.resources.store.database;
    let before = canonical_snapshot(f, run, request).await;
    let views = activity(f).await;
    let facts = bounded(budget::execution_facts(database, run)).await;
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
        assert_eq!(
            canonical_snapshot(f, run, request).await,
            before,
            "settled result wins; no new Unknown result or transcript rewrite"
        );
        assert_eq!(
            activity(f).await,
            views,
            "recovery never reruns saved hooks"
        );
        assert_eq!(
            bounded(budget::execution_facts(database, run)).await,
            facts,
            "no replay, refund, new debit or replacement snapshot"
        );
    }
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        0,
        "no inference or second loop"
    );
}

#[test]
fn shared_after_tool_constructor_maps_unknown_without_claiming_genuine_external_execution() {
    let call = ToolCall {
        id: "canonical-call".into(),
        name: "list_projects".into(),
        arguments: json!({"private":"not event metadata"}),
    };
    for (outcome, expected) in [
        (ToolOutcome::Success, HookOriginalOutcome::Succeeded),
        (ToolOutcome::Failure, HookOriginalOutcome::Failed),
        (ToolOutcome::CommandExitNonzero, HookOriginalOutcome::Failed),
        (ToolOutcome::Unknown, HookOriginalOutcome::Unknown),
    ] {
        let event = native::after_tool_event("original-run", &call, outcome);
        assert_eq!(event.kind, HookEventKind::AfterTool);
        assert_eq!(
            event.id,
            native::event_id("original-run", HookEventKind::AfterTool, &call.id, None)
        );
        assert_eq!(event.tool_kind.as_deref(), Some(call.name.as_str()));
        assert_eq!(event.original_outcome, Some(expected));
        assert!(!event.file_targets_observable);
        assert!(event.file_target.is_none() && event.file.is_none());
        assert_ne!(
            event.id,
            native::after_tool_event("different-run", &call, outcome).id
        );
        let other = ToolCall {
            id: "different-call".into(),
            ..call.clone()
        };
        assert_ne!(
            event.id,
            native::after_tool_event("original-run", &other, outcome).id
        );
    }
    assert_eq!(call.arguments, json!({"private":"not event metadata"}));
}

#[tokio::test]
async fn saved_frozen_after_tool_maps_success_and_failure_once_with_two_shared_effects() {
    for succeeded in [true, false] {
        let f = bounded(original::fixture()).await;
        two_effects(&f).await;
        // A bot's copy cannot be made from inside protected runtime storage.
        let source = TestDirectory::new();
        let (project, listed) = project_at(&f, &source).await;
        let installation = installed();
        let (name, output, outcome, hook_outcome, check_path, state, summary) = if succeeded {
            (
                "list_projects",
                listed,
                ToolOutcome::Success,
                HookOriginalOutcome::Succeeded,
                "missing-policy",
                HookInvocationState::Warned,
                DENIED,
            )
        } else {
            (
                "set_chat_project",
                "Missing required argument: project_id".into(),
                ToolOutcome::Failure,
                HookOriginalOutcome::Failed,
                "policy.txt",
                HookInvocationState::Passed,
                PASSED,
            )
        };
        let mut draft = file_check(&project, HookEventKind::AfterTool, name, check_path);
        draft.filter.outcomes = vec![hook_outcome];
        let definition = save_enabled(&f, &installation, "after-check", draft.clone()).await;
        let mut wrong_tool = draft.clone();
        wrong_tool.filter.tool_kinds = vec!["read_attachment".into()];
        save_enabled(&f, &installation, "wrong-tool", wrong_tool).await;
        let mut wrong_outcome = draft.clone();
        wrong_outcome.filter.outcomes = vec![if succeeded {
            HookOriginalOutcome::Failed
        } else {
            HookOriginalOutcome::Succeeded
        }];
        save_enabled(&f, &installation, "wrong-outcome", wrong_outcome).await;
        let mut file_filtered = draft.clone();
        file_filtered.filter.file_globs = vec!["*.txt".into()];
        save_enabled(&f, &installation, "unobservable-file", file_filtered).await;
        let mut intent = original::intent();
        intent.project_directory_id = Some(project.clone());
        let intent = bot_intent(&f, intent).await;
        let (run, request, lease, tools) = bounded(owned_with_hooks(
            &f,
            "mcp-frozen-after-tool",
            intent,
            Some(installation.clone()),
            false,
        ))
        .await;
        if succeeded {
            // The frozen check must still warn: only the live source has this file.
            std::fs::write(source.join(check_path), PRIVATE).unwrap();
        }
        let database = &f.resources.store.database;
        let admitted = bounded(budget::execution_facts(database, &run)).await;
        assert_eq!(
            (admitted.tool_limit, admitted.tool_used, admitted.model_used),
            (2, 0, 0)
        );
        // Edit today's filter/action and add another enabled hook AFTER admission.
        // Neither may replace or enlarge the captured definition set.
        let mut changed = draft.clone();
        changed.filter.tool_kinds = vec!["file_read".into()];
        changed.action = file_check(
            &project,
            HookEventKind::AfterTool,
            name,
            if succeeded {
                "policy.txt"
            } else {
                "missing-policy"
            },
        )
        .action;
        let current = bounded(hooks::save(
            &f.caller,
            HookSaveRequest {
                id: definition.id.clone(),
                expected_revision: definition.revision,
                mutation_id: "edit-after-admission".into(),
                draft: changed,
            },
            &installation,
        ))
        .await
        .unwrap();
        assert!(current.enabled && current.revision > definition.revision);
        save_enabled(&f, &installation, "late-check", draft).await;
        let (proof, session) = bounded(ready(&f, &tools)).await;
        let arguments = json!({});
        let body = rpc(2, "tools/call", json!({"name":name,"arguments":arguments}));
        let response = bounded(proof.receive(&body, Some(&session)))
            .await
            .unwrap()
            .payload
            .unwrap();
        assert_eq!(
            response,
            json!({"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":output}],"isError":!succeeded}})
        );
        let call = assert_result(&f, &run, &request, name, &arguments, &output, outcome).await;
        let views = activity(&f).await;
        assert_eq!(
            views.len(),
            1,
            "tool/outcome/file filters and frozen capture admit only one hook"
        );
        assert_invocation(
            &views[0],
            &definition,
            &run,
            &call,
            HookEventKind::AfterTool,
            None,
        );
        assert_eq!(views[0].original_outcome, Some(hook_outcome));
        assert_eq!(views[0].state, state);
        assert_eq!(views[0].summary, summary);
        assert!(views[0].duration_ms.is_some());
        let mut expected = admitted;
        expected.tool_used = 2;
        assert_eq!(
            bounded(budget::execution_facts(database, &run)).await,
            expected,
            "ONE original tool plus ONE real file check, same frozen ledger"
        );
        assert!(
            bounded(crate::tasks::limits::try_reserve_tool(database, &run))
                .await
                .is_err()
        );
        let canonical = canonical_snapshot(&f, &run, &request).await;
        assert!(bounded(proof.receive(&body, Some(&session))).await.is_err());
        assert_eq!(canonical_snapshot(&f, &run, &request).await, canonical);
        assert_eq!(activity(&f).await, views);
        assert_eq!(
            bounded(budget::execution_facts(database, &run)).await,
            expected
        );
        assert_eq!(
            std::fs::read(source.join("policy.txt")).unwrap(),
            PRIVATE.as_bytes()
        );
        bounded(tools.finish()).await.unwrap();
        drop(proof);
        drop(lease);
        bounded(end(&f, &run)).await;
        assert_eq!(f.calls.load(Ordering::SeqCst), 0);
        bounded(f.close()).await;
    }
}

/// A bot copy's command and formatter hooks reach their adapters with the copy and
/// the run's engine, so they run in the bot's sandbox on the copy, never the source.
/// The write is a real admitted file mutation: its blocking worker re-runs the bot's
/// live grant checks through the runtime handle while the runtime serves the MCP call
/// and the hooks, so it needs worker threads, as in the daemon and the sibling tests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_copy_hooks_run_in_the_copy_sandbox() {
    for event in [HookEventKind::BeforeTool, HookEventKind::AfterFileEdit] {
        let f = bounded(original::fixture()).await;
        two_effects(&f).await;
        let source = TestDirectory::new();
        let (project, _) = project_at(&f, &source).await;
        let mut installation = installed();
        let adapter_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let sandboxes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls = adapter_calls.clone();
        let seen = sandboxes.clone();
        installation.command = Some(Arc::new(move |dispatch: hooks::HookCommandDispatch| {
            calls.fetch_add(1, Ordering::SeqCst);
            seen.lock().unwrap().push(dispatch.sandbox);
            Box::pin(async { Ok(hooks::HookEffectResult::Passed) })
        }));
        let calls = adapter_calls.clone();
        let seen = sandboxes.clone();
        installation.formatter = Some(Arc::new(move |dispatch: hooks::HookFormatterDispatch| {
            calls.fetch_add(1, Ordering::SeqCst);
            seen.lock().unwrap().push(dispatch.sandbox);
            Box::pin(async { Ok(hooks::HookEffectResult::Passed) })
        }));
        let mut draft = hooks::tests::draft(event);
        draft.scope = HookScope::Project {
            directory_id: project.clone(),
        };
        draft.filter.tool_kinds = vec!["file_patch".into()];
        let command = HookCommand {
            executable: "/bin/sh".into(),
            arguments: vec![],
            cwd: ".".into(),
            secrets: vec![],
        };
        let gate = event == HookEventKind::BeforeTool;
        draft.action = if gate {
            HookAction::Command { command }
        } else {
            HookAction::ManagedFormatter { command }
        };
        save_enabled(&f, &installation, "copy-process", draft).await;
        let mut intent = original::intent();
        intent.project_directory_id = Some(project.clone());
        let intent = bot_intent(&f, intent).await;
        let bot = intent.bot_id.clone().expect("fixture created a bot");
        let (run, _, lease, tools) = bounded(owned_with_hooks(
            &f,
            "mcp-copy-process",
            intent,
            Some(installation),
            false,
        ))
        .await;

        let (proof, session) = bounded(ready(&f, &tools)).await;
        let body = rpc(
            2,
            "tools/call",
            json!({"name":"file_patch","arguments":add_file("original.txt", PRIVATE)}),
        );
        let response = bounded(proof.receive(&body, Some(&session)))
            .await
            .unwrap()
            .payload
            .unwrap();
        assert_eq!(response["result"]["isError"], false);
        let views = activity(&f).await;
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].event, event);
        assert_eq!(views[0].state, HookInvocationState::Passed);
        assert_eq!(adapter_calls.load(Ordering::SeqCst), 1);
        let (copy, _) =
            crate::bots::grants::open_recorded_copy(&f.resources.store.database, &bot, &project)
                .await
                .expect("recorded copy lookup succeeds")
                .expect("first use provisioned a copy");
        assert_eq!(
            std::fs::read_to_string(copy.join("original.txt")).unwrap(),
            PRIVATE
        );
        assert!(!source.join("original.txt").exists());
        let sandbox = sandboxes
            .lock()
            .unwrap()
            .pop()
            .flatten()
            .expect("the hook was given the copy's sandbox");
        assert_eq!(
            sandbox
                .directory
                .read_optional("original.txt")
                .unwrap()
                .as_deref(),
            Some(PRIVATE),
            "the sandbox is the copy, not the source"
        );

        bounded(tools.finish()).await.unwrap();
        drop(proof);
        drop(lease);
        bounded(end(&f, &run)).await;
        bounded(f.close()).await;
    }
}

/// A hook for everywhere runs in the project of the run that set it off, through that
/// run's engine: a run in project B gets B's folder, never another project's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn everywhere_hooks_run_in_the_runs_own_project() {
    let f = bounded(original::fixture()).await;
    two_effects(&f).await;
    let other = TestDirectory::new();
    let (project_a, _) = project_at(&f, &other).await;
    let folder = TestDirectory::new();
    let (project_b, _) = project_at(&f, &folder).await;
    let mut installation = installed();
    let dispatched = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = dispatched.clone();
    installation.command = Some(Arc::new(move |dispatch: hooks::HookCommandDispatch| {
        seen.lock()
            .unwrap()
            .push((dispatch.project, dispatch.sandbox));
        Box::pin(async { Ok(hooks::HookEffectResult::Passed) })
    }));
    let mut draft = hooks::tests::draft(HookEventKind::BeforeTool);
    assert_eq!(draft.scope, HookScope::Machine);
    draft.filter.tool_kinds = vec!["file_patch".into()];
    draft.action = HookAction::Command {
        command: HookCommand {
            executable: "/bin/sh".into(),
            arguments: vec![],
            cwd: ".".into(),
            secrets: vec![],
        },
    };
    save_enabled(&f, &installation, "everywhere", draft).await;
    let mut intent = original::intent();
    intent.project_directory_id = Some(project_b.clone());
    let (run, _, lease, tools) = bounded(owned_with_hooks(
        &f,
        "mcp-everywhere",
        intent,
        Some(installation),
        false,
    ))
    .await;

    let (proof, session) = bounded(ready(&f, &tools)).await;
    let body = rpc(
        2,
        "tools/call",
        json!({"name":"file_patch","arguments":add_file("original.txt", PRIVATE)}),
    );
    let response = bounded(proof.receive(&body, Some(&session)))
        .await
        .unwrap()
        .payload
        .unwrap();
    assert_eq!(response["result"]["isError"], false);
    let views = activity(&f).await;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].state, HookInvocationState::Passed);
    let (project, sandbox) = dispatched.lock().unwrap().pop().expect("the hook ran once");
    assert_eq!(project, project_b);
    assert_ne!(project, project_a);
    let sandbox = sandbox.expect("an everywhere hook runs through the run's engine");
    // The edit landed in B after the hook passed; the hook's folder is B's, not A's.
    assert_eq!(
        sandbox
            .directory
            .read_optional("original.txt")
            .unwrap()
            .as_deref(),
        Some(PRIVATE)
    );
    assert!(folder.join("original.txt").exists());
    assert!(!other.join("original.txt").exists());

    bounded(tools.finish()).await.unwrap();
    drop(proof);
    drop(lease);
    bounded(end(&f, &run)).await;
    bounded(f.close()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_after_tool_observes_write_specialization_and_read_once_without_duplicate_callbacks()
{
    for name in ["file_patch", "file_read"] {
        let f = bounded(original::fixture()).await;
        two_effects(&f).await;
        let (project, _) = project(&f).await;
        let installation = installed();
        let definition = save_enabled(
            &f,
            &installation,
            "project-after",
            file_check(&project, HookEventKind::AfterTool, name, "missing-policy"),
        )
        .await;
        let mut intent = original::intent();
        intent.project_directory_id = Some(project);
        let (run, request, lease, tools) = bounded(owned_with_hooks(
            &f,
            "mcp-project-after",
            intent,
            Some(installation),
            false,
        ))
        .await;
        let arguments = if name == "file_patch" {
            add_file("original.txt", PRIVATE)
        } else {
            json!({"path":"policy.txt"})
        };
        let output = if name == "file_patch" {
            "Created original.txt:\n1: PRIVATE after-tool 雪 e\u{301} 👩‍💻\n2: ▎".to_owned()
        } else {
            "Read file, lines 1-2. EOF.\n1: PRIVATE after-tool 雪 e\u{301} 👩‍💻\n2: ▎\n".into()
        };
        let (proof, session) = bounded(ready(&f, &tools)).await;
        let body = rpc(2, "tools/call", json!({"name":name,"arguments":arguments}));
        let response = bounded(proof.receive(&body, Some(&session)))
            .await
            .unwrap()
            .payload
            .unwrap();
        assert_eq!(
            response,
            json!({"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":output}],"isError":false}})
        );
        let call = assert_result(
            &f,
            &run,
            &request,
            name,
            &arguments,
            &output,
            ToolOutcome::Success,
        )
        .await;
        let views = activity(&f).await;
        assert_eq!(
            views.len(),
            1,
            "write owns the specialized callback; read needs exactly one generic callback"
        );
        let (kind, path) = if name == "file_patch" {
            (HookEventKind::AfterFileEdit, Some("original.txt"))
        } else {
            (HookEventKind::AfterTool, None)
        };
        assert_invocation(&views[0], &definition, &run, &call, kind, path);
        assert_eq!(
            views[0].original_outcome,
            Some(HookOriginalOutcome::Succeeded)
        );
        assert_eq!(views[0].state, HookInvocationState::Warned);
        assert_eq!(views[0].summary, DENIED);
        let facts = bounded(budget::execution_facts(&f.resources.store.database, &run)).await;
        assert_eq!(
            (facts.tool_used, facts.tool_limit, facts.model_used),
            (2, 2, 0)
        );
        assert!(bounded(crate::tasks::limits::try_reserve_tool(
            &f.resources.store.database,
            &run
        ))
        .await
        .is_err());
        assert!(bounded(proof.receive(&body, Some(&session))).await.is_err());
        assert_eq!(activity(&f).await, views);
        let path = if name == "file_patch" {
            "original.txt"
        } else {
            "policy.txt"
        };
        assert_eq!(
            std::fs::read(f.resources.data_dir.join("after-tool-project").join(path)).unwrap(),
            PRIVATE.as_bytes()
        );
        bounded(tools.finish()).await.unwrap();
        drop(proof);
        drop(lease);
        bounded(end(&f, &run)).await;
        assert_eq!(f.calls.load(Ordering::SeqCst), 0);
        bounded(f.close()).await;
    }
}

#[tokio::test]
async fn close_at_settled_prevents_new_after_tool_effects_and_recovery_keeps_committed_success() {
    let f = bounded(original::fixture()).await;
    two_effects(&f).await;
    let (project, output) = project(&f).await;
    let installation = installed();
    save_enabled(
        &f,
        &installation,
        "settled-close",
        file_check(
            &project,
            HookEventKind::AfterTool,
            "list_projects",
            "policy.txt",
        ),
    )
    .await;
    let mut intent = original::intent();
    intent.project_directory_id = Some(project);
    let (run, request, lease, tools) = bounded(owned_with_hooks(
        &f,
        "mcp-settled-close",
        intent,
        Some(installation),
        false,
    ))
    .await;
    let (proof, session) = bounded(ready(&f, &tools)).await;
    let settled = Probe::new(Stage::Settled);
    assert!(tools.tools.probe.set(settled.clone()).is_ok());
    let release = ReleaseProbe(|| settled.release());
    let body = rpc(
        2,
        "tools/call",
        json!({"name":"list_projects","arguments":{}}),
    );
    let caller = spawn_call(&proof, &session, &body);
    bounded(settled.reached()).await;
    assert_result(
        &f,
        &run,
        &request,
        "list_projects",
        &json!({}),
        &output,
        ToolOutcome::Success,
    )
    .await;
    assert!(activity(&f).await.is_empty());
    let facts = bounded(budget::execution_facts(&f.resources.store.database, &run)).await;
    assert_eq!((facts.tool_used, facts.tool_limit), (1, 2));
    let canonical = canonical_snapshot(&f, &run, &request).await;
    let mut finish = Box::pin(tools.finish());
    assert!(futures_util::poll!(&mut finish).is_pending());
    bounded(proof.wait_for_close()).await;
    assert!(bounded(proof.receive(&body, Some(&session))).await.is_err());
    drop(release);
    let response = bounded(caller).await.unwrap().unwrap().payload.unwrap();
    assert_eq!(
        response,
        json!({"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":output}],"isError":false}})
    );
    bounded(finish).await.unwrap();
    assert!(
        activity(&f).await.is_empty(),
        "closed original tool authority cannot start an AfterTool invocation"
    );
    assert_eq!(canonical_snapshot(&f, &run, &request).await, canonical);
    assert_eq!(
        bounded(budget::execution_facts(&f.resources.store.database, &run)).await,
        facts
    );
    drop(proof);
    drop(lease);
    wait_for_retirement(&f).await;
    let recovery_owner = coordinator::try_acquire_run_owner(&f.resources.data_dir, &run)
        .unwrap()
        .unwrap();
    assert_settled_recovery(&f, &run, &request).await;
    bounded(end(&f, &run)).await;
    drop(recovery_owner);
    bounded(f.close()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_owner_abort_keeps_same_pending_and_run_owner_until_real_after_tool_retirement() {
    let f = bounded(original::fixture()).await;
    two_effects(&f).await;
    let (project, output) = project(&f).await;
    let reached = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let invocation_release = ReleaseProbe(|| release.add_permits(1));
    let mut installation = installed();
    installation.command = Some(Arc::new({
        let reached = reached.clone();
        let release = release.clone();
        move |request| {
            let reached = reached.clone();
            let release = release.clone();
            Box::pin(async move {
                (request.authority)().await?;
                reached.notify_one();
                release.acquire().await.unwrap().forget();
                (request.authority)().await?;
                Ok(hooks::HookEffectResult::Passed)
            })
        }
    }));
    let mut draft = file_check(
        &project,
        HookEventKind::AfterTool,
        "list_projects",
        "policy.txt",
    );
    draft.scope = HookScope::Project {
        directory_id: project.clone(),
    };
    draft.action = HookAction::Check {
        check: HookCheck::Command {
            command: HookCommand {
                executable: "/fixture/not-executed".into(),
                arguments: vec![],
                cwd: ".".into(),
                secrets: vec![],
            },
        },
    };
    let definition = save_enabled(&f, &installation, "detached-after", draft).await;
    let mut intent = original::intent();
    intent.project_directory_id = Some(project);
    intent.access_scope = kanto_contracts::runs::access::AccessScope::FullAccess;
    let (run, request, mut lease, tools) = bounded(owned_with_hooks(
        &f,
        "mcp-aborted-after",
        intent,
        Some(installation),
        false,
    ))
    .await;
    let (proof, session) = bounded(ready(&f, &tools)).await;
    let scope = Arc::downgrade(&lease.scope);
    let state = tools.tools.clone();
    let token = tools.token().to_owned();
    let settled = Probe::new(Stage::Settled);
    assert!(state.probe.set(settled.clone()).is_ok());
    let settled_release = ReleaseProbe(|| settled.release());
    let body = rpc(
        2,
        "tools/call",
        json!({"name":"list_projects","arguments":{}}),
    );
    let caller = spawn_call(&proof, &session, &body);
    bounded(settled.reached()).await;
    let call = assert_result(
        &f,
        &run,
        &request,
        "list_projects",
        &json!({}),
        &output,
        ToolOutcome::Success,
    )
    .await;
    let canonical = canonical_snapshot(&f, &run, &request).await;
    let facts = bounded(budget::execution_facts(&f.resources.store.database, &run)).await;
    assert_eq!((facts.tool_used, facts.tool_limit), (1, 2));
    drop(settled_release);
    bounded(reached.notified()).await;
    let facts = bounded(budget::execution_facts(&f.resources.store.database, &run)).await;
    assert_eq!((facts.tool_used, facts.tool_limit), (2, 2));
    let views = activity(&f).await;
    assert_eq!(
        views.len(),
        1,
        "the existing command adapter is running under the real hook invocation"
    );
    assert_invocation(
        &views[0],
        &definition,
        &run,
        &call,
        HookEventKind::AfterTool,
        None,
    );
    assert_eq!(views[0].state, HookInvocationState::Running);
    assert_eq!(
        views[0].original_outcome,
        Some(HookOriginalOutcome::Succeeded)
    );
    assert!(views[0].duration_ms.is_none());
    settled.abort_owner();
    assert!(
        bounded(caller).await.unwrap().is_err(),
        "abort the registered MCP owner, not its HTTP waiter"
    );
    assert_eq!(state.pending.load(Ordering::Acquire), 1);
    assert!(Arc::ptr_eq(lease.scope.tools.get().unwrap(), &state));
    assert!(bounded(proof.receive(&body, Some(&session))).await.is_err());
    let mut writer = bounded(f.resources.store.database.write_transaction())
        .await
        .unwrap();
    crate::storage::db::queries::runs::original_authority::fixture_revoke_session_in(
        &mut writer,
        &f.token,
    )
    .await;
    bounded(writer.commit()).await.unwrap();
    let fresh = bounded(f.fresh()).await;
    bounded(fresh.verify()).await.unwrap();
    assert!(
        bounded(lease.enable_tools()).await.is_err(),
        "original tool binding cannot be enabled again after revocation"
    );
    let mut finish = Box::pin(tools.finish());
    assert!(futures_util::poll!(&mut finish).is_pending());
    bounded(proof.wait_for_close()).await;
    assert!(bounded(
        f.resources
            .handles
            .engine_plugins
            .authorize_mcp(&f.resources, &token)
    )
    .await
    .is_err());
    drop(proof);
    drop(lease);
    assert_eq!(state.pending.load(Ordering::Acquire), 1);
    assert!(
        scope.strong_count() > 1,
        "detached invocation retains original scope independently of finish"
    );
    assert!(
        coordinator::try_acquire_run_owner(&f.resources.data_dir, &run)
            .unwrap()
            .is_none(),
        "SAME original RunOwner is unavailable until detached retirement"
    );
    assert!(futures_util::poll!(&mut finish).is_pending());
    assert_eq!(
        bounded(budget::execution_facts(&f.resources.store.database, &run)).await,
        facts
    );
    drop(invocation_release);
    assert!(
        bounded(finish).await.is_err(),
        "canonical settlement is not confirmation of the aborted MCP delivery"
    );
    assert_eq!(state.pending.load(Ordering::Acquire), 0);
    assert!(state.unconfirmed.load(Ordering::Acquire));
    drop(state);
    wait_for_retirement(&f).await;
    assert!(scope.upgrade().is_none());
    let views = activity(&f).await;
    assert_eq!(views.len(), 1);
    assert_invocation(
        &views[0],
        &definition,
        &run,
        &call,
        HookEventKind::AfterTool,
        None,
    );
    assert_eq!(views[0].state, HookInvocationState::Warned);
    assert_eq!(views[0].summary, UNAVAILABLE);
    assert_eq!(
        views[0].original_outcome,
        Some(HookOriginalOutcome::Succeeded)
    );
    assert_eq!(
        bounded(budget::execution_facts(&f.resources.store.database, &run)).await,
        facts,
        "revoked/closed hook spent no new slot after the command adapter resumed"
    );
    assert_eq!(canonical_snapshot(&f, &run, &request).await, canonical);
    let recovery_owner = coordinator::try_acquire_run_owner(&f.resources.data_dir, &run)
        .unwrap()
        .unwrap();
    assert!(
        bounded(f.resources.handles.engine_plugins.register(
            &f.resources,
            &fresh,
            &run,
            &request,
            recovery_owner.clone(),
            "native-original",
        ))
        .await
        .is_err(),
        "retired original binding cannot be reissued with fresh equal-principal authority"
    );
    assert_settled_recovery(&f, &run, &request).await;
    assert_eq!(
        std::fs::read(f.resources.data_dir.join("after-tool-project/policy.txt")).unwrap(),
        PRIVATE.as_bytes()
    );
    bounded(end(&f, &run)).await;
    drop(recovery_owner);
    drop(fresh);
    bounded(f.close()).await;
}
