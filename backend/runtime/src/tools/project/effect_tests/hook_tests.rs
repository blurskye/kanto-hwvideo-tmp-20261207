//! Real accepted run, shared budget, descriptor file effects and installed gates.
//! No provider or process is mocked into passing a quality check.
use super::*;
use crate::{
    hooks::{self, native},
    identity::Principal,
    resources::RuntimeResources,
};
use kanto_contracts::hooks::*;

fn resources(fixture: &TestProject) -> RuntimeResources {
    fixture.resources.clone()
}
pub(super) fn installed() -> hooks::HookInstallation {
    hooks::HookInstallation {
        events: hooks::NATIVE_EVENTS.to_vec(),
        ..Default::default()
    }
}
async fn prepare(kind: HookEventKind, file: &str, glob: bool) -> (TestProject, HookDefinition) {
    let mut fixture = TestProject::unaccepted().await;
    let mut draft = hooks::tests::draft(kind);
    draft.action = HookAction::Check {
        check: HookCheck::FileExists {
            directory_id: fixture.id.clone(),
            path: file.into(),
        },
    };
    if glob {
        draft.filter.file_globs = vec!["*.rs".into()];
    }
    if kind == HookEventKind::BeforeTool {
        draft.filter.tool_kinds = vec!["file_patch".into()];
    }
    let definition = hooks::save(
        &fixture.caller,
        HookSaveRequest {
            id: "policy".into(),
            expected_revision: 0,
            mutation_id: "save-policy".into(),
            draft,
        },
        &Default::default(),
    )
    .await
    .unwrap();
    let definition = hooks::enable(
        &fixture.caller,
        HookEnableRequest {
            id: definition.id,
            expected_revision: 1,
            mutation_id: "enable-policy".into(),
            enabled: true,
        },
        &installed(),
    )
    .await
    .unwrap();
    fixture
        .accept("effect-run", AccessScope::WorkspaceWrite)
        .await;
    (fixture, definition)
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hooks_accept_normalized_relative_file_paths() {
    let (fixture, _) = prepare(HookEventKind::AfterTool, "notes.txt", false).await;
    let result = dispatch(&fixture, call("./notes.txt")).await.await.unwrap();
    assert!(result.ok, "{}", result.output);
    assert_eq!(
        std::fs::read_to_string(fixture.fixture.root.join("project/notes.txt")).unwrap(),
        "changed 日本\né\n\n"
    );
    let events = activity(&fixture).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event, HookEventKind::AfterFileEdit);
    assert_eq!(
        events[0].original_outcome,
        Some(HookOriginalOutcome::Succeeded)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dispatch_rejects_oversized_patch_targets_before_file_work() {
    let mut fixture = TestProject::unaccepted().await;
    fixture
        .accept("bounded-patch", AccessScope::WorkspaceWrite)
        .await;
    let mut patch: String = (0..20_000)
        .map(|index| format!("*** Add File: {index}\n+x\n"))
        .collect();
    patch.push_str("*** End Patch");
    let result = fixture
        .dispatch_call(
            false,
            ToolCall {
                id: "oversized".into(),
                name: "file_patch".into(),
                arguments: json!({"patch":patch}),
            },
            None,
        )
        .await
        .unwrap();
    assert!(!result.ok);
    assert!(result.output.contains("32 files"), "{}", result.output);
    assert!(!fixture.fixture.root.join("project/0").exists());
}

async fn used_budget(fixture: &TestProject) -> i64 {
    sqlx::query_scalar(
        "select tool_used from accepted_settings_chat_effect_budgets where run_id='effect-run'",
    )
    .fetch_one(fixture.fixture.database.sqlite_pool().unwrap())
    .await
    .unwrap()
}
fn call(path: &str) -> ToolCall {
    ToolCall {
        id: "actual-file-effect".into(),
        name: "file_patch".into(),
        arguments: json!({
            "patch": format!("*** Begin Patch\n*** Add File: {path}\n+changed 日本\n+é\n+\n*** End Patch")
        }),
    }
}
async fn dispatch(
    fixture: &TestProject,
    call: ToolCall,
) -> tokio::task::JoinHandle<ProjectToolResult> {
    let resources = resources(fixture);
    let request = fixture.request.clone();
    let project = (fixture.id.clone(), fixture.directory.clone());
    tokio::spawn(async move {
        Box::pin(lease::scope(
            Some(project.clone()),
            Box::pin(async move {
                let hooks = Box::pin(native::load_with_project(
                    &resources,
                    &request,
                    "effect-run",
                    &installed(),
                    Some(project),
                ))
                .await
                .unwrap();
                native::scope(Some(hooks), async move {
                    crate::tasks::limits::reserve_tool(&resources.store.database, "effect-run")
                        .await
                        .unwrap();
                    Ok::<_, anyhow::Error>(
                        execute(
                            &resources.store.database,
                            &resources.data_dir,
                            &resources.handles,
                            &resources.credentials,
                            &request,
                            request.chat_id,
                            "effect-run",
                            &call,
                        )
                        .await,
                    )
                })
                .await
            }),
        ))
        .await
        .unwrap()
    })
}
async fn activity(fixture: &TestProject) -> Vec<HookInvocationView> {
    hooks::activity(
        &fixture.fixture.database,
        fixture.caller.principal(),
        HookActivityRequest {
            hook_id: None,
            before_sequence: None,
            limit: 20,
        },
    )
    .await
    .unwrap()
    .invocations
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_required_check_blocks_existing_and_new_filtered_file_publication() {
    for path in ["file", "brand.rs"] {
        let (fixture, _) = prepare(
            HookEventKind::BeforeTool,
            "missing-policy",
            path.ends_with(".rs"),
        )
        .await;
        let result = dispatch(&fixture, call(path)).await.await.unwrap();
        assert!(!result.ok);
        assert_eq!(fixture.bytes(), "original 日本\r\n");
        assert!(!fixture.fixture.root.join("project/brand.rs").exists());
        let views = activity(&fixture).await;
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].state, HookInvocationState::Blocked);
        assert_eq!(
            used_budget(&fixture).await,
            2,
            "original tool plus required hook share one accepted ledger"
        );
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_file_specialization_warns_once_and_preserves_real_original_success_and_bytes() {
    let (fixture, _) = prepare(HookEventKind::AfterTool, "missing-policy", false).await;
    let result = dispatch(&fixture, call("file")).await.await.unwrap();
    assert!(result.ok);
    assert_eq!(fixture.bytes().as_bytes(), "changed 日本\né\n\n".as_bytes());
    let views = activity(&fixture).await;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].event, HookEventKind::AfterFileEdit);
    assert_eq!(
        views[0].original_outcome,
        Some(HookOriginalOutcome::Succeeded)
    );
    assert_eq!(views[0].state, HookInvocationState::Warned);
    assert!(views[0].stdout.is_none() && views[0].stderr.is_none() && views[0].output_withheld);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn passed_gate_is_revoked_by_activation_aba_while_actual_file_owner_waits_for_lease() {
    let (fixture, definition) = prepare(HookEventKind::BeforeTool, "file", false).await;
    let held = fixture.directory.mutation_lease().unwrap();
    let probe = Probe::new(Stage::LeaseWait);
    fixture
        .handles
        .lifecycle
        .install_file_effect_probe(probe.clone());
    let release = Release(probe.clone());
    let job = dispatch(&fixture, call("file")).await;
    reached(&probe).await;
    hooks::enable(
        &fixture.caller,
        HookEnableRequest {
            id: definition.id.clone(),
            expected_revision: 2,
            mutation_id: "off".into(),
            enabled: false,
        },
        &installed(),
    )
    .await
    .unwrap();
    hooks::enable(
        &fixture.caller,
        HookEnableRequest {
            id: definition.id,
            expected_revision: 3,
            mutation_id: "on".into(),
            enabled: true,
        },
        &installed(),
    )
    .await
    .unwrap();
    drop(held);
    drop(release);
    let result = tokio::time::timeout(Duration::from_secs(5), job)
        .await
        .unwrap()
        .unwrap();
    assert!(!result.ok);
    assert_eq!(fixture.bytes(), "original 日本\r\n");
    assert_eq!(
        activity(&fixture).await[0].state,
        HookInvocationState::Passed,
        "Old check passed, but its permit must not resurrect current activation."
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn final_publication_cas_preserves_external_bytes_written_during_hook_to_lease_gap() {
    let (fixture, _) = prepare(HookEventKind::BeforeTool, "file", false).await;
    let held = fixture.directory.mutation_lease().unwrap();
    let probe = Probe::new(Stage::LeaseWait);
    fixture
        .handles
        .lifecycle
        .install_file_effect_probe(probe.clone());
    let release = Release(probe.clone());
    let job = dispatch(&fixture, call("file")).await;
    reached(&probe).await;
    std::fs::write(
        fixture.fixture.root.join("project/file"),
        "external é\r\n\n",
    )
    .unwrap();
    // Release the flock even if a parallel fixture fork inherited the file
    // description briefly. Closing our descriptor alone may not unlock it.
    rustix::fs::flock(&held, rustix::fs::FlockOperation::Unlock).unwrap();
    drop(held);
    drop(release);
    let result = tokio::time::timeout(EFFECT_TEST_WAIT, job)
        .await
        .expect("file patch must settle after the test releases the lease and probe")
        .unwrap();
    assert!(!result.ok);
    assert_eq!(fixture.bytes().as_bytes(), "external é\r\n\n".as_bytes());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_after_gate_before_physical_begin_starts_no_edit_or_failed_terminal_notification(
) {
    let (fixture, _) = prepare(HookEventKind::BeforeTool, "file", false).await;
    let held = fixture.directory.mutation_lease().unwrap();
    let probe = Probe::new(Stage::LeaseWait);
    fixture
        .handles
        .lifecycle
        .install_file_effect_probe(probe.clone());
    let release = Release(probe.clone());
    let mut job = dispatch(&fixture, call("file")).await;
    tokio::select! {
        biased;
        _ = reached(&probe) => {}
        result = &mut job => panic!("Dispatch finished before the lease wait: {}", result.unwrap().output),
    }
    assert!(crate::runs::cancellation::request_cancellation(
        &fixture.fixture.database,
        "effect-run"
    )
    .await
    .unwrap());
    drop(held);
    drop(release);
    assert!(
        !tokio::time::timeout(EFFECT_TEST_WAIT, job)
            .await
            .unwrap()
            .unwrap()
            .ok
    );
    assert_eq!(fixture.bytes(), "original 日本\r\n");
    let resources = resources(&fixture);
    let context = crate::runs::coordinator::RunContext::new(
        &fixture.fixture.database,
        &fixture.fixture.root,
        &fixture.credential_store,
        &fixture.credentials,
        fixture.handles.clone(),
    )
    .with_hooks(resources, installed());
    crate::runs::coordinator::notify_committed(&context, &fixture.request, "effect-run")
        .await
        .unwrap();
    assert_eq!(activity(&fixture).await.len(), 1);
}
#[tokio::test]
async fn terminal_hook_retains_original_physical_scope_and_early_nonterminal_observer_does_not_consume_it(
) {
    let (fixture, _) = prepare(HookEventKind::Finished, "file", false).await;
    let resources = resources(&fixture);
    let hooks = native::load(&resources, &fixture.request, "effect-run", &installed())
        .await
        .unwrap();
    let context = crate::runs::coordinator::RunContext::new(
        &fixture.fixture.database,
        &fixture.fixture.root,
        &fixture.credential_store,
        &fixture.credentials,
        fixture.handles.clone(),
    )
    .with_hooks(resources, installed());
    context
        .remember_hook_attempt(&fixture.request, "effect-run", hooks)
        .unwrap();
    crate::runs::coordinator::notify_committed(&context, &fixture.request, "effect-run")
        .await
        .unwrap();
    let original = fixture.fixture.root.join("project");
    let retained = fixture.fixture.root.join("original-project");
    std::fs::rename(&original, &retained).unwrap();
    std::fs::create_dir(&original).unwrap();
    std::fs::write(original.join("file"), "replacement 日本\r\n").unwrap();
    crate::runs::lifecycle::settle(
        &fixture.fixture.database,
        "effect-run",
        crate::runs::lifecycle::TerminalStatus::Completed,
        None,
    )
    .await
    .unwrap();
    let _ =
        crate::runs::coordinator::notify_committed(&context, &fixture.request, "effect-run").await;
    let views = activity(&fixture).await;
    assert!(
        !views
            .iter()
            .any(|view| view.state == HookInvocationState::Passed),
        "A late current-directory recapture would pass this real exists check in its replacement."
    );
    assert_eq!(
        std::fs::read(retained.join("file")).unwrap(),
        "original 日本\r\n".as_bytes()
    );
    assert_eq!(
        std::fs::read(original.join("file")).unwrap(),
        "replacement 日本\r\n".as_bytes()
    );
    assert_eq!(
        crate::runs::lifecycle::status(&fixture.fixture.database, "effect-run")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Completed)
    );
}
#[tokio::test]
async fn malformed_patch_is_observed_as_a_decode_failure() {
    let (fixture, _) = prepare(HookEventKind::AfterTool, "missing-policy", false).await;
    let result = dispatch(
        &fixture,
        ToolCall {
            id: "invalid-operation".into(),
            name: "file_patch".into(),
            arguments: json!({"files":"not-an-edit-array"}),
        },
    )
    .await
    .await
    .unwrap();
    assert!(!result.ok);
    assert_eq!(fixture.bytes(), "original 日本\r\n");
    let views = activity(&fixture).await;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].event, HookEventKind::AfterTool);
    assert_eq!(views[0].original_outcome, Some(HookOriginalOutcome::Failed));
    assert_eq!(views[0].state, HookInvocationState::Warned);
}
#[cfg(target_os = "linux")]
#[tokio::test]
async fn required_generic_tool_policy_refuses_missing_final_spawn_adapter_and_rolls_back_capture() {
    let fixture = TestProject::unaccepted().await;
    let owner = fixture.caller.principal();
    let mut draft = hooks::tests::draft(HookEventKind::BeforeTool);
    draft.action = HookAction::Check {
        check: HookCheck::FileExists {
            directory_id: fixture.id.clone(),
            path: "file".into(),
        },
    };
    assert!(!hooks::support(&draft, &installed()).available);
    hooks::save(
        &fixture.caller,
        HookSaveRequest {
            id: "generic-required".into(),
            expected_revision: 0,
            mutation_id: "save".into(),
            draft,
        },
        &Default::default(),
    )
    .await
    .unwrap();
    let mut previous = installed();
    previous.native_command = Some(Arc::new(|_| {
        Box::pin(async {
            anyhow::bail!(
                "Legacy dispatcher capability sentinel; no original shell effect in this fixture."
            )
        }) as hooks::NativeCommandFuture
    }));
    hooks::enable(
        &fixture.caller,
        HookEnableRequest {
            id: "generic-required".into(),
            expected_revision: 1,
            mutation_id: "on".into(),
            enabled: true,
        },
        &previous,
    )
    .await
    .unwrap();
    let mut tx = fixture.fixture.database.write_transaction().await.unwrap();
    assert!(hooks::freeze_prepared(
        &mut tx,
        &owner,
        "effect-run",
        &fixture.request,
        vec![],
        &hooks::NATIVE_EVENTS,
        &installed()
    )
    .await
    .is_err());
    tx.rollback().await.unwrap();
    let mut tx = fixture.fixture.database.transaction().await.unwrap();
    assert!(crate::storage::db::queries::hooks::load_capture(
        &mut tx,
        "owner",
        &hooks::run_capture_id("effect-run")
    )
    .await
    .unwrap()
    .is_none());
    tx.rollback().await.unwrap();
    assert_eq!(fixture.bytes(), "original 日本\r\n");
}
#[cfg(target_os = "linux")]
#[tokio::test]
/// Hooks run whatever access the chat has, so a Project only chat captures its quality command.
async fn required_quality_command_is_captured_for_project_only_chats() {
    let fixture = TestProject::unaccepted().await;
    let owner = fixture.caller.principal();
    let installation = crate::hooks_effects::command_installation(resources(&fixture));
    let mut draft = hooks::tests::draft(HookEventKind::BeforeSuccess);
    draft.scope = HookScope::Project {
        directory_id: fixture.id.clone(),
    };
    draft.action = HookAction::Check {
        check: HookCheck::Command {
            command: HookCommand {
                executable: "/bin/true".into(),
                arguments: vec![],
                cwd: ".".into(),
                secrets: vec![],
            },
        },
    };
    hooks::save(
        &fixture.caller,
        HookSaveRequest {
            id: "required-quality".into(),
            expected_revision: 0,
            mutation_id: "save".into(),
            draft,
        },
        &Default::default(),
    )
    .await
    .unwrap();
    let definition = hooks::enable(
        &fixture.caller,
        HookEnableRequest {
            id: "required-quality".into(),
            expected_revision: 1,
            mutation_id: "enable".into(),
            enabled: true,
        },
        &installation,
    )
    .await
    .unwrap();
    let mut tx = fixture.fixture.database.write_transaction().await.unwrap();
    hooks::freeze_prepared(
        &mut tx,
        &owner,
        "effect-run",
        &fixture.request,
        vec![],
        &hooks::NATIVE_EVENTS,
        &installation,
    )
    .await
    .unwrap();
    let capture = crate::storage::db::queries::hooks::load_capture(
        &mut tx,
        owner.user_id(),
        &hooks::run_capture_id("effect-run"),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(capture.directory_id.as_deref(), Some(fixture.id.as_str()));
    assert_eq!(capture.hooks.len(), 1);
    assert_eq!(capture.hooks[0].definition.id, definition.id);
    assert_eq!(capture.hooks[0].definition.revision, definition.revision);
    tx.rollback().await.unwrap();
    let mut tx = fixture.fixture.database.transaction().await.unwrap();
    assert!(crate::storage::db::queries::hooks::load_capture(
        &mut tx,
        "owner",
        &hooks::run_capture_id("effect-run")
    )
    .await
    .unwrap()
    .is_none());
    tx.rollback().await.unwrap();
    assert!(activity(&fixture).await.is_empty());
    assert_eq!(fixture.bytes(), "original 日本\r\n");
}
#[tokio::test]
async fn duplicate_native_gate_claim_spends_once_and_changed_original_intent_is_rejected() {
    let (fixture, _) = prepare(HookEventKind::BeforeTool, "file", false).await;
    let resources = resources(&fixture);
    let hooks = native::load(&resources, &fixture.request, "effect-run", &installed())
        .await
        .unwrap();
    let call = call("file");
    let event = native::fingerprint_event(
        native::event(
            "effect-run",
            HookEventKind::BeforeTool,
            &call.id,
            Some(&call.name),
            None,
            None,
            false,
            None,
        ),
        &call,
    )
    .unwrap();
    hooks.gate(event.clone()).await.unwrap();
    hooks.gate(event.clone()).await.unwrap();
    assert_eq!(activity(&fixture).await.len(), 1);
    assert_eq!(used_budget(&fixture).await, 1);
    let mut changed = call;
    changed.arguments["content"] = "different intent".into();
    assert!(hooks
        .gate(native::fingerprint_event(event, &changed).unwrap())
        .await
        .is_err());
    assert_eq!(used_budget(&fixture).await, 1);
}

/// A background command's AfterTool hook runs after the run that started it.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_command_after_tool_hook_runs_after_its_run_completed() {
    use crate::execution::command::{jobs, CommandResult};
    use kanto_contracts::tools::project::{CommandOutcome, CommandStatus};
    use tokio::sync::Notify;

    let (fixture, _) = prepare(HookEventKind::AfterTool, "policy.txt", false).await;
    std::fs::write(fixture.fixture.root.join("project/policy.txt"), "ok").unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let mut installation = installed();
    installation.native_command = Some(Arc::new({
        let started = started.clone();
        let release = release.clone();
        move |dispatch: hooks::NativeCommandDispatch| {
            let started = started.clone();
            let release = release.clone();
            Box::pin(async move {
                (dispatch.authority)().await?;
                started.notify_one();
                release.notified().await;
                (dispatch.authority)().await?;
                Ok(CommandResult {
                    outcome: CommandOutcome {
                        scope: "fixture".into(),
                        status: CommandStatus::Exited,
                        exit_code: Some(0),
                        signal: None,
                        stdout_bytes: 0,
                        stderr_bytes: 0,
                        output_lossy: false,
                        output_truncated: false,
                        cleanup_confirmed: true,
                    },
                    stdout: String::new(),
                    stderr: String::new(),
                    detail: None,
                })
            }) as hooks::NativeCommandFuture
        }
    }));
    let db = &fixture.fixture.database;
    let chat = fixture.request.chat_id();
    let call = ToolCall {
        id: "background-command".into(),
        name: "command_run".into(),
        arguments: json!({"command":"true","background":true}),
    };
    let project = (fixture.id.clone(), fixture.directory.clone());
    let started_job = lease::scope(
        Some(project.clone()),
        Box::pin(async {
            let hooks = native::load_with_project(
                &fixture.resources,
                &fixture.request,
                &fixture.run,
                &installation,
                Some(project),
            )
            .await?;
            crate::tasks::limits::reserve_tool(db, &fixture.run).await?;
            Ok::<_, anyhow::Error>(
                native::scope(
                    Some(hooks),
                    execute(
                        db,
                        &fixture.fixture.root,
                        &fixture.handles,
                        &fixture.credentials,
                        &fixture.request,
                        chat,
                        &fixture.run,
                        &call,
                    ),
                )
                .await,
            )
        }),
    )
    .await
    .unwrap();
    assert!(started_job.ok, "{}", started_job.output);
    let reply: Value = serde_json::from_str(&started_job.output).unwrap();
    let job = reply["job_id"].as_str().unwrap();
    tokio::time::timeout(EFFECT_TEST_WAIT, started.notified())
        .await
        .unwrap();
    assert!(crate::runs::lifecycle::settle(
        db,
        &fixture.run,
        crate::runs::lifecycle::TerminalStatus::Completed,
        None,
    )
    .await
    .unwrap());
    assert!(activity(&fixture).await.is_empty());
    release.notify_one();

    let ended = jobs::read(
        db,
        &fixture.handles,
        chat,
        job,
        EFFECT_TEST_WAIT.as_secs(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(ended.status, "exited");
    assert_eq!(ended.exit_code, Some(0));
    let views = activity(&fixture).await;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].event, HookEventKind::AfterTool);
    assert_eq!(
        views[0].original_outcome,
        Some(HookOriginalOutcome::Succeeded)
    );
    assert_eq!(
        views[0].state,
        HookInvocationState::Passed,
        "{}",
        views[0].summary
    );
}
