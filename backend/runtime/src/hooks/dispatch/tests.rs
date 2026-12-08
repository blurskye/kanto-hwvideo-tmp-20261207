use super::{capture::freeze, *};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(crate) struct Fixture {
    pub(crate) resources: RuntimeResources,
    pub(crate) principal: Principal,
    pub(crate) caller: crate::identity::caller::AuthenticatedCaller,
    root: std::path::PathBuf,
    pub(crate) directory: String,
}
impl Fixture {
    pub(crate) async fn new() -> Self {
        let root = std::env::temp_dir().join(format!("kanto-hook-tests-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect("sqlite::memory:")
            .await
            .unwrap();
        store.migrate().await.unwrap();
        crate::storage::db::migrations::hooks::migrate(&store.database)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "Owner", "fixture-only-hash", 1)
            .await
            .unwrap();
        let principal = Principal::verified("owner".into(), "admin".into());
        let directory = crate::projects::Projects::new(store.database.clone())
            .register(&principal, root.to_str().unwrap())
            .await
            .unwrap()
            .id;
        let resources = RuntimeResources::from_store(store, &root.join("installation")).unwrap();
        let caller = crate::identity::caller::test_support::caller(&resources, "owner")
            .await
            .unwrap();
        Self {
            resources,
            principal,
            caller,
            root,
            directory,
        }
    }
    pub(crate) async fn save(
        &self,
        id: &str,
        kind: HookEventKind,
        order: i32,
        installation: &HookInstallation,
    ) {
        let mut draft = crate::hooks::tests::draft(kind);
        draft.order = order;
        // A hook for this project, so its command runs here on this computer.
        draft.scope = HookScope::Project {
            directory_id: self.directory.clone(),
        };
        self.save_draft(id, draft, installation).await;
    }
    /// Saves and turns on a hook that runs the fixture's command.
    pub(crate) async fn save_draft(
        &self,
        id: &str,
        mut draft: HookDraft,
        installation: &HookInstallation,
    ) {
        draft.action = HookAction::Command {
            command: HookCommand {
                executable: "/fixture/not-executed".into(),
                arguments: vec!["literal $() 日本\r\n".into()],
                cwd: ".".into(),
                secrets: vec![],
            },
        };
        let value = crate::hooks::save(
            &self.caller,
            HookSaveRequest {
                id: id.into(),
                expected_revision: 0,
                mutation_id: format!("save-{id}"),
                draft,
            },
            &Default::default(),
        )
        .await
        .unwrap();
        crate::hooks::enable(
            &self.caller,
            HookEnableRequest {
                id: id.into(),
                expected_revision: value.revision,
                mutation_id: format!("enable-{id}"),
                enabled: true,
            },
            installation,
        )
        .await
        .unwrap();
    }
    async fn context(&self, live: LiveAuthority, reserve: HookBudgetReservation) -> HookContext {
        self.context_in(Some(self.directory.clone()), live, reserve)
            .await
    }
    /// The hooks of a run in `directory`, or of a run without a project.
    async fn context_in(
        &self,
        directory: Option<String>,
        live: LiveAuthority,
        reserve: HookBudgetReservation,
    ) -> HookContext {
        let mut tx = self
            .resources
            .store
            .database
            .write_transaction()
            .await
            .unwrap();
        let capture = q::CaptureRecord {
            id: "capture".into(),
            principal_id: self.principal.user_id().into(),
            run_id: None,
            is_test: false,
            directory_id: directory.clone(),
            bot_id: None,
            connectors: vec![],
            hooks: q::applicable(
                &mut tx,
                self.principal.user_id(),
                directory.as_deref(),
                None,
                None,
            )
            .await
            .unwrap(),
        };
        q::insert_capture(&mut tx, &capture).await.unwrap();
        tx.commit().await.unwrap();
        HookContext {
            background_job: false,
            checkout: None,
            #[cfg(unix)]
            project_copy: None,
            #[cfg(unix)]
            run_sandbox: None,
            resources: self.resources.clone(),
            principal: self.principal.clone(),
            file_directory_id: capture.directory_id.clone(),
            capture: Arc::new(capture),
            tool_policy_revision: 0,
            live,
            reserve,
            connectors: vec![],
            expected_event: None,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn live() -> LiveAuthority {
    Arc::new(|| Box::pin(async { Ok(()) }))
}
fn budget() -> HookBudgetReservation {
    Arc::new(|_| Box::pin(async { Ok(()) }))
}
pub(crate) fn adapter(result: HookEffectResult, calls: Arc<AtomicUsize>) -> CommandAdapter {
    Arc::new(move |request| {
        let calls = calls.clone();
        Box::pin(async move {
            (request.authority)().await?;
            assert!(request.stdin_metadata.len() <= MAX_METADATA_BYTES);
            assert!(!String::from_utf8_lossy(&request.stdin_metadata).contains("literal $()"));
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(result)
        })
    })
}
// Dispatcher-only tests use no physical shell. A registered failure-only
// sentinel satisfies the capability shape and MUST NOT be mistaken for actual
// supervisor acceptance (separate protected-supervisor probes cover that).
fn before_tool_installation(command: CommandAdapter) -> HookInstallation {
    #[allow(unused_mut)]
    let mut installation = HookInstallation {
        events: vec![HookEventKind::BeforeTool],
        command: Some(command),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        installation.native_command = Some(Arc::new(|_| {
            Box::pin(async {
                anyhow::bail!("No original shell is implemented by dispatcher-only fixture.")
            }) as crate::hooks::NativeCommandFuture
        }));
    }
    installation
}
#[tokio::test]
async fn deterministic_order_denial_and_timeout_fail_closed_before_effect() {
    for result in [HookEffectResult::Denied, HookEffectResult::TimedOut] {
        let fixture = Fixture::new().await;
        let calls = Arc::new(AtomicUsize::new(0));
        let installation = before_tool_installation(adapter(result, calls.clone()));
        fixture
            .save("later", HookEventKind::BeforeTool, 10, &installation)
            .await;
        fixture
            .save("first", HookEventKind::BeforeTool, -10, &installation)
            .await;
        let context = fixture.context(live(), budget()).await;
        let result = dispatch(
            &context,
            crate::hooks::tests::event(HookEventKind::BeforeTool),
            &installation,
        )
        .await
        .unwrap();
        assert!(!result.allowed);
        assert_eq!(result.invocations.len(), 1);
        assert_eq!(result.invocations[0].hook_id, "first");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Parent must NOT dispatch the protected effect when allowed=false.
    }
}
#[tokio::test]
async fn dedup_unknown_recovery_and_changed_targets_never_replay() {
    let fixture = Fixture::new().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let installation = before_tool_installation(adapter(HookEffectResult::Unknown, calls.clone()));
    fixture
        .save("hook", HookEventKind::BeforeTool, 0, &installation)
        .await;
    let context = fixture.context(live(), budget()).await;
    let event = crate::hooks::tests::event(HookEventKind::BeforeTool);
    let mut events = fixture.resources.store.database.signals().subscribe();
    let first = dispatch(&context, event.clone(), &installation)
        .await
        .unwrap();
    assert!(!first.allowed);
    let notification = events.try_recv().unwrap();
    assert_eq!(notification.principal, "owner");
    assert_eq!(
        notification.event,
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Hooks,
        }
    );
    let again = dispatch(&context, event.clone(), &installation)
        .await
        .unwrap();
    assert_eq!(first.invocations, again.invocations);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let mut changed = event.clone();
    changed.tool_kind = Some("command_run".into());
    assert!(dispatch(&context, changed, &installation).await.is_err());
    let mut crashed = first.invocations[0].clone();
    crashed.id = "crashed".into();
    crashed.event_id = "crashed-event".into();
    crashed.state = HookInvocationState::Pending;
    q::claim(
        &fixture.resources.store.database,
        &context.capture,
        &crashed,
        "fixture-fingerprint",
    )
    .await
    .unwrap();
    q::start(&fixture.resources.store.database, "crashed", None)
        .await
        .unwrap();
    assert!(events.try_recv().is_err());
    assert!(!q::settle(
        &fixture.resources.store.database,
        &first.invocations[0],
        false
    )
    .await
    .unwrap());
    assert!(events.try_recv().is_err());
    assert_eq!(recover(&fixture.resources.store.database).await.unwrap(), 1);
    assert_eq!(events.try_recv().unwrap(), notification);
    assert_eq!(recover(&fixture.resources.store.database).await.unwrap(), 0);
    assert!(events.try_recv().is_err());
    let page = crate::hooks::activity(
        &fixture.resources.store.database,
        &fixture.principal,
        HookActivityRequest {
            hook_id: None,
            before_sequence: None,
            limit: 10,
        },
    )
    .await
    .unwrap();
    assert_eq!(page.invocations[0].state, HookInvocationState::Unknown);
    assert!(
        !q::start(&fixture.resources.store.database, "crashed", None)
            .await
            .unwrap()
    );
}
#[tokio::test]
async fn revoked_live_authority_and_budget_denial_start_no_new_action() {
    let fixture = Fixture::new().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let installation = before_tool_installation(adapter(HookEffectResult::Passed, calls.clone()));
    fixture
        .save("hook", HookEventKind::BeforeTool, 0, &installation)
        .await;
    let revoked = Arc::new(AtomicBool::new(false));
    let flag = revoked.clone();
    let live: LiveAuthority = Arc::new(move || {
        let flag = flag.clone();
        Box::pin(async move {
            ensure!(!flag.load(Ordering::SeqCst), "Revoked fixture session.");
            Ok(())
        })
    });
    let flag = revoked.clone();
    let reserve: HookBudgetReservation = Arc::new(move |_| {
        let flag = flag.clone();
        Box::pin(async move {
            flag.store(true, Ordering::SeqCst);
            Ok(())
        })
    });
    let context = fixture.context(live, reserve).await;
    let result = dispatch(
        &context,
        crate::hooks::tests::event(HookEventKind::BeforeTool),
        &installation,
    )
    .await
    .unwrap();
    assert!(!result.allowed);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let mut second = crate::hooks::tests::event(HookEventKind::BeforeTool);
    second.id = "budget-denial".into();
    let mut context = context;
    context.live = self::live();
    context.reserve =
        Arc::new(|_| Box::pin(async { anyhow::bail!("No accepted budget remains.") }));
    assert!(
        !dispatch(&context, second, &installation)
            .await
            .unwrap()
            .allowed
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
#[tokio::test]
async fn after_effect_error_preserves_original_failure_and_terminal_cancellation_is_not_failure() {
    let fixture = Fixture::new().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let installation = HookInstallation {
        events: vec![HookEventKind::AfterTool],
        command: Some(adapter(HookEffectResult::Denied, calls.clone())),
        ..Default::default()
    };
    fixture
        .save("hook", HookEventKind::AfterTool, 0, &installation)
        .await;
    let context = fixture.context(live(), budget()).await;
    let mut event = crate::hooks::tests::event(HookEventKind::AfterTool);
    event.original_outcome = Some(HookOriginalOutcome::Failed);
    let result = dispatch(&context, event, &installation).await.unwrap();
    assert!(result.allowed);
    assert_eq!(result.invocations[0].state, HookInvocationState::Warned);
    assert_eq!(
        result.invocations[0].original_outcome,
        Some(HookOriginalOutcome::Failed)
    );
    let mut cancelled = crate::hooks::tests::event(HookEventKind::Failed);
    cancelled.original_outcome = Some(HookOriginalOutcome::Cancelled);
    assert!(dispatch(&context, cancelled, &installation).await.is_err());
}
#[tokio::test]
async fn explicit_test_needs_consent_runs_real_file_check_and_reuses_same_claim() {
    let fixture = Fixture::new().await;
    let mut draft = crate::hooks::tests::draft(HookEventKind::BeforeRun);
    draft.action = HookAction::Check {
        check: HookCheck::FileExists {
            directory_id: fixture.directory.clone(),
            path: "source.rs".into(),
        },
    };
    crate::hooks::save(
        &fixture.caller,
        HookSaveRequest {
            id: "test-hook".into(),
            expected_revision: 0,
            mutation_id: "test-save".into(),
            draft,
        },
        &Default::default(),
    )
    .await
    .unwrap();
    std::fs::write(fixture.root.join("source.rs"), "日本\r\n").unwrap();
    for (index, bytes) in [vec![0xff, 0x00], vec![b'x'; 256 * 1024 + 1], vec![]]
        .into_iter()
        .enumerate()
    {
        std::fs::write(fixture.root.join("source.rs"), bytes).unwrap();
        let result = test(
            &fixture.resources,
            &fixture.principal,
            HookTestRequest {
                id: "test-hook".into(),
                expected_revision: 1,
                operation_id: format!("presence-{index}"),
                confirmed_effects: true,
            },
            &HookInstallation {
                events: vec![HookEventKind::BeforeRun],
                ..Default::default()
            },
            live(),
        )
        .await
        .unwrap();
        assert!(result.allowed);
        assert_eq!(result.invocations[0].state, HookInvocationState::Passed);
    }
    std::fs::remove_file(fixture.root.join("source.rs")).unwrap();
    let missing = test(
        &fixture.resources,
        &fixture.principal,
        HookTestRequest {
            id: "test-hook".into(),
            expected_revision: 1,
            operation_id: "missing-presence".into(),
            confirmed_effects: true,
        },
        &HookInstallation {
            events: vec![HookEventKind::BeforeRun],
            ..Default::default()
        },
        live(),
    )
    .await
    .unwrap();
    assert!(!missing.allowed);
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("source.rs");
        std::fs::write(&target, "a readable regular file").unwrap();
        std::os::unix::fs::symlink(&target, fixture.root.join("source.rs")).unwrap();
        let linked = test(
            &fixture.resources,
            &fixture.principal,
            HookTestRequest {
                id: "test-hook".into(),
                expected_revision: 1,
                operation_id: "linked-presence".into(),
                confirmed_effects: true,
            },
            &HookInstallation {
                events: vec![HookEventKind::BeforeRun],
                ..Default::default()
            },
            live(),
        )
        .await
        .unwrap();
        assert!(!linked.allowed);
        std::fs::remove_file(fixture.root.join("source.rs")).unwrap();
    }
    std::fs::write(fixture.root.join("source.rs"), "日本\r\n").unwrap();
    let installation = HookInstallation {
        events: vec![HookEventKind::BeforeRun],
        ..Default::default()
    };
    let mut request = HookTestRequest {
        id: "test-hook".into(),
        expected_revision: 1,
        operation_id: "explicit-test".into(),
        confirmed_effects: false,
    };
    assert!(test(
        &fixture.resources,
        &fixture.principal,
        request.clone(),
        &installation,
        live()
    )
    .await
    .is_err());
    request.confirmed_effects = true;
    let mut stale = request.clone();
    stale.expected_revision = 0;
    let error = test(
        &fixture.resources,
        &fixture.principal,
        stale,
        &installation,
        live(),
    )
    .await
    .unwrap_err();
    assert!(error.downcast_ref::<TestRefused>().is_some());
    let first = test(
        &fixture.resources,
        &fixture.principal,
        request.clone(),
        &installation,
        live(),
    )
    .await
    .unwrap();
    assert!(first.allowed);
    assert_eq!(first.invocations[0].state, HookInvocationState::Passed);
    assert!(first.invocations[0].is_test);
    assert!(first.invocations[0].original_outcome.is_none());
    assert_eq!(
        first,
        test(
            &fixture.resources,
            &fixture.principal,
            request,
            &installation,
            live()
        )
        .await
        .unwrap()
    );
}
#[tokio::test]
async fn invalid_saved_warning_does_not_block_admission() {
    let fixture = Fixture::new().await;
    let database = &fixture.resources.store.database;
    let mut tx = database.write_transaction().await.unwrap();
    let mut draft = crate::hooks::tests::draft(HookEventKind::BeforeTool);
    draft.failure_policy = HookFailurePolicy::Warn;
    draft.filter.file_globs = vec!["**/*.rs".into()];
    draft.action = HookAction::Check {
        check: HookCheck::FileExists {
            directory_id: fixture.directory.clone(),
            path: "source.rs".into(),
        },
    };
    // Seed an enabled definition accepted before this filter was tightened.
    let definition = HookDefinition {
        id: "old-warning".into(),
        revision: 1,
        enabled: false,
        draft,
    };
    assert!(q::save(&mut tx, "owner", &definition, 0).await.unwrap());
    assert!(q::enable(&mut tx, "owner", &definition.id, 1, true)
        .await
        .unwrap());
    freeze(
        &mut tx,
        &fixture.principal,
        "capture",
        "run".into(),
        None,
        None,
        vec![],
        &[HookEventKind::BeforeTool],
    )
    .await
    .unwrap();
    let capture = q::load_capture(&mut tx, "owner", "capture")
        .await
        .unwrap()
        .unwrap();
    assert!(capture.hooks.is_empty());
    tx.commit().await.unwrap();
    let preview = crate::hooks::preview_test(
        database,
        &fixture.principal,
        definition.id,
        2,
        &HookInstallation::default(),
    )
    .await
    .unwrap();
    assert!(preview.definition.enabled);
    assert!(!preview.support.available);
    assert!(preview.support.reason.contains("file writes and patches"));
}
#[tokio::test]
async fn required_hook_rejects_unobservable_engine_before_capture_commit() {
    let fixture = Fixture::new().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let installation = before_tool_installation(adapter(HookEffectResult::Passed, calls));
    fixture
        .save("hook", HookEventKind::BeforeTool, 0, &installation)
        .await;
    let mut tx = fixture
        .resources
        .store
        .database
        .write_transaction()
        .await
        .unwrap();
    let intent = serde_json::from_value(serde_json::json!({
        "prompt": "Run with a required hook",
        "access_scope": "workspace_write",
        "workspace_id": fixture.directory,
    }))
    .unwrap();
    let mut request = crate::runs::context::AdmittedRunRequest::from_intent(intent);
    request.execution_principal = Some(fixture.principal.user_id().into());
    let error = freeze_prepared(
        &mut tx,
        &fixture.principal,
        "run",
        &request,
        vec![],
        &[],
        &installation,
    )
    .await
    .unwrap_err();
    assert!(error
        .to_string()
        .contains("Engine cannot enforce required hook hook"));
    assert!(
        q::load_capture(&mut tx, "owner", &super::super::run_capture_id("run"))
            .await
            .unwrap()
            .is_none()
    );
    tx.rollback().await.unwrap();
}
#[cfg(unix)]
#[tokio::test]
async fn actual_stale_disk_revision_is_not_overwritten_by_a_check() {
    let fixture = Fixture::new().await;
    std::fs::write(fixture.root.join("source.rs"), "日本\r\noriginal\n").unwrap();
    let projects = crate::projects::Projects::new(fixture.resources.store.database.clone());
    let file = crate::projects::editor::open_in_checkout(
        &projects,
        &fixture.principal,
        kanto_contracts::projects::editor::FileTarget {
            project_directory_id: fixture.directory.clone(),
            path: "source.rs".into(),
        },
        None,
    )
    .await
    .unwrap();
    let mut draft = crate::hooks::tests::draft(HookEventKind::AfterTool);
    draft.filter.tool_kinds = vec!["file_patch".into()];
    draft.filter.outcomes = vec![HookOriginalOutcome::Succeeded];
    draft.action = HookAction::Check {
        check: HookCheck::FileRevisionUnchanged,
    };
    let definition = crate::hooks::save(
        &fixture.caller,
        HookSaveRequest {
            id: "revision-check".into(),
            expected_revision: 0,
            mutation_id: "revision-save".into(),
            draft,
        },
        &Default::default(),
    )
    .await
    .unwrap();
    let installation = HookInstallation {
        events: vec![HookEventKind::AfterTool, HookEventKind::AfterFileEdit],
        ..Default::default()
    };
    crate::hooks::enable(
        &fixture.caller,
        HookEnableRequest {
            id: definition.id,
            expected_revision: 1,
            mutation_id: "revision-enable".into(),
            enabled: true,
        },
        &installation,
    )
    .await
    .unwrap();
    let context = fixture.context(live(), budget()).await;
    std::fs::write(fixture.root.join("source.rs"), "newer é\r\n\n").unwrap();
    let targetless = crate::hooks::tests::event(HookEventKind::AfterTool);
    let result = dispatch(&context, targetless, &installation).await.unwrap();
    assert!(result.invocations.is_empty());
    let mut event = crate::hooks::tests::event(HookEventKind::AfterFileEdit);
    event.file = Some(file);
    let result = dispatch(&context, event, &installation).await.unwrap();
    assert!(result.allowed);
    assert_eq!(result.invocations[0].state, HookInvocationState::Warned);
    assert_eq!(
        std::fs::read(fixture.root.join("source.rs")).unwrap(),
        "newer é\r\n\n".as_bytes()
    );
}
#[test]
fn formatter_conflict_is_blocked_or_warned_and_unknown_stays_unknown() {
    assert_eq!(
        settlement(Ok(HookEffectResult::VersionConflict), true).0,
        HookInvocationState::Blocked
    );
    assert_eq!(
        settlement(Ok(HookEffectResult::VersionConflict), false).0,
        HookInvocationState::Warned
    );
    assert_eq!(
        settlement(Ok(HookEffectResult::Unknown), true).0,
        HookInvocationState::Unknown
    );
}
/// A hook for everywhere runs in the run's project. A run without one can't run it, so a
/// required one refuses the run at admission with the fix, and admits it in a project.
#[tokio::test]
async fn required_everywhere_command_refuses_a_run_without_a_project() {
    let fixture = Fixture::new().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let installation = before_tool_installation(adapter(HookEffectResult::Passed, calls.clone()));
    let draft = crate::hooks::tests::draft(HookEventKind::BeforeTool);
    assert_eq!(draft.scope, HookScope::Machine);
    assert_eq!(draft.failure_policy, HookFailurePolicy::Required);
    fixture.save_draft("hook", draft, &installation).await;
    let request = |intent: serde_json::Value| {
        let mut request = crate::runs::context::AdmittedRunRequest::from_intent(
            serde_json::from_value(intent).unwrap(),
        );
        request.execution_principal = Some(fixture.principal.user_id().into());
        request
    };
    let database = &fixture.resources.store.database;
    let mut tx = database.write_transaction().await.unwrap();
    let error = freeze_prepared(
        &mut tx,
        &fixture.principal,
        "run",
        &request(serde_json::json!({
            "prompt": "Run without a project",
            "access_scope": "workspace_write",
        })),
        vec![],
        &[HookEventKind::BeforeTool],
        &installation,
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Required hook “Fixture hook” runs in the run's project, and this run has none: pick a project or make the hook optional."
    );
    assert!(crate::runs::admission::is_refusal(&error));
    assert!(
        q::load_capture(&mut tx, "owner", &super::super::run_capture_id("run"))
            .await
            .unwrap()
            .is_none()
    );
    tx.rollback().await.unwrap();
    let mut tx = database.write_transaction().await.unwrap();
    freeze_prepared(
        &mut tx,
        &fixture.principal,
        "run",
        &request(serde_json::json!({
            "prompt": "Run in a project",
            "access_scope": "workspace_write",
            "workspace_id": fixture.directory,
        })),
        vec![],
        &[HookEventKind::BeforeTool],
        &installation,
    )
    .await
    .expect("a run in a project admits the hook");
    tx.rollback().await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
#[tokio::test]
async fn optional_everywhere_command_is_skipped_and_recorded_without_a_project() {
    let fixture = Fixture::new().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let installation = before_tool_installation(adapter(HookEffectResult::Passed, calls.clone()));
    let mut draft = crate::hooks::tests::draft(HookEventKind::BeforeTool);
    draft.failure_policy = HookFailurePolicy::Warn;
    fixture.save_draft("hook", draft, &installation).await;
    let context = fixture.context_in(None, live(), budget()).await;
    let result = dispatch(
        &context,
        crate::hooks::tests::event(HookEventKind::BeforeTool),
        &installation,
    )
    .await
    .unwrap();
    assert!(result.allowed);
    assert_eq!(result.invocations.len(), 1);
    assert_eq!(result.invocations[0].state, HookInvocationState::Warned);
    assert_eq!(
        result.invocations[0].summary,
        HookSetupError::NoProject.to_string()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0, "nothing ran");
    let state: String =
        sqlx::query_scalar("select state from hook_invocations where hook_id='hook'")
            .fetch_one(fixture.resources.store.database.sqlite_pool().unwrap())
            .await
            .unwrap();
    assert_eq!(state, "warned");
}
