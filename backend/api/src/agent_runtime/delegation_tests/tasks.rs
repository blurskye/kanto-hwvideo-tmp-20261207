//! Shared SQLite task acceptance using the existing owned provider.
use super::*;
use crate::agent_runtime::AdmittedRunRequest;
use kanto_contracts::{
    runs::RunLifecycleState,
    tasks::{SubmitTask, TaskExecutionStatus, TaskLimits},
};
use kanto_runtime::{
    identity::Principal,
    runs::{coordinator::RunContext, lifecycle, service},
    tasks,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scenario {
    Settled,
    Deadline,
    Steering,
}

pub(super) async fn check(
    resources: &kanto_runtime::resources::RuntimeResources,
    context: &RunContext<'_>,
    original_caller: &kanto_runtime::identity::caller::AuthenticatedCaller,
    principal: &Principal,
    parent: &AdmittedRunRequest,
    calls: &Calls,
    scenario: Scenario,
) {
    // The parent is a bot run, so its tasks work in the bot's copy of the
    // project, never in the original folder.
    let proof_path = kanto_runtime::bots::grants::copy_path(
        &context.data_dir,
        parent.bot_id().expect("the parent fixture is a bot run"),
        parent
            .project_directory_id()
            .expect("the parent fixture has a project"),
    )
    .join("proof.txt");
    // Public intent goes through common preparation and the SAME task writer;
    // no serialized admitted snapshot supplies authority to a new task.
    let intent: kanto_contracts::runs::AgentChatIntent =
        serde_json::from_value(serde_json::json!({
            "chat_id": parent.chat_id(),
            "prompt": "BACKGROUND_DELEGATE verify the file through a worker",
            "access_scope": parent.access_scope().expect("fixture has captured access"),
            "workspace_id": parent.project_directory_id(),
            "agent_id": parent.agent_id(),
            "preferred_provider_id": parent.preferred_provider_id(),
            "preferred_model_id": parent.preferred_model_id(),
            "preferred_account_id": parent.preferred_account_id(),
            "attachment_ids": parent.attachment_ids(),
        }))
        .unwrap();
    let mut input = SubmitTask {
        operation_id: "background-task".into(),
        request: intent,
        acceptance_criteria: vec![
            "Read the physical file, write proof, and read back its exact content.".into(),
        ],
        limits: TaskLimits {
            model_attempts: 6,
            tool_calls: 4,
            parallel_workers: 1,
            elapsed_seconds: 60,
        },
    };
    // These stages share one polling task. Separate their construction
    // temporaries so the initial admission race does not carry every later
    // limit, restart and caller-revocation check on its default test stack.
    let mut evidence = Box::pin(async {
        let proof = proof_path.clone();
        std::fs::remove_file(&proof).unwrap();
        let baseline = calls.lock().unwrap().len();
        let (first, replay) = tokio::join!(
            kanto_runtime::runs::admission::admit_task(context, principal, &input),
            kanto_runtime::runs::admission::admit_task(context, principal, &input)
        );
        let first = first.unwrap();
        assert_ne!(first.chat_id, parent.chat_id());
        assert_eq!(replay.unwrap(), first);
        assert_eq!(
            tasks::reconcile_submission(
                context.database,
                principal,
                &input.operation_id,
                &tasks::intent_hash(&input).unwrap()
            )
            .await
            .unwrap(),
            Some(first.clone())
        );
        assert_eq!(
            calls.lock().unwrap().len(),
            baseline,
            "Admission does not await or itself execute inference"
        );
        // Parent attempt liveness is not task authority. No view opens this run.
        kanto_runtime::runs::cancellation::request_cancellation(context.database, "parent-fixture")
            .await
            .unwrap();
        let dispatcher = tasks::dispatch::Dispatcher::start(context);
        let view = terminal(context, principal, first.task_id).await;
        assert_eq!(
            view.execution_status,
            TaskExecutionStatus::Completed,
            "{view:?}"
        );
        assert_eq!(view.model_attempts_used, 6);
        assert_eq!(view.tool_calls_used, 4);
        assert_eq!(view.acceptance_criteria, input.acceptance_criteria);
        let frozen = service::load_execution_fixture(context.database, &first.run_id)
            .await
            .unwrap()
            .unwrap()
            .1;
        assert_eq!(
            frozen.goal().unwrap().value.as_deref(),
            Some(input.request.prompt.as_str())
        );
        let captured = calls.lock().unwrap()[baseline..].to_vec();
        assert_eq!(
            captured.len(),
            6,
            "unexpected provider request count; captured requests: {}",
            serde_json::to_string(&captured).unwrap_or_default()
        );
        assert!(!serde_json::to_string(&captured)
            .unwrap()
            .contains("PRIVATE_PARENT_TRANSCRIPT"));
        let tree = kanto_runtime::runs::workers::inspect(context.database, "owner", first.chat_id)
            .await
            .unwrap();
        assert_eq!(tree.workers.len(), 2);
        assert!(tree
            .workers
            .iter()
            .all(|w| w.status == RunLifecycleState::Completed));
        let children =
            kanto_runtime::storage::db::queries::runs::descendant_agent_runs(
                context.database,
                &first.run_id,
            )
            .await
            .unwrap();
        assert_eq!(children.len(), 1);
        let events = kanto_runtime::runs::events::events_after(context.database, &children[0], 0)
            .await
            .unwrap();
        let writes: Vec<_> = events
            .iter()
            .filter_map(|(_, event)| {
                if let kanto_contracts::runs::AgentEvent::ToolResult { name, ok, .. } = event {
                    if name == "file_patch" {
                        return Some(*ok);
                    }
                }
                None
            })
            .collect();
        assert_eq!(writes, [true], "the task worker must write its own proof");
        assert_eq!(
            std::fs::read_to_string(proof).unwrap(),
            "verified fixture marker\n"
        );
        drop(dispatcher);
        json!({"backend":"sqlite","task":view,"tree":tree,"requests":captured,"callerCancelledTaskSurvived":true,"idempotentAdmission":true,"concurrentAdmission":true})
    })
    .await;

    Box::pin(async {
        // A reserved tool budget stops before a second filesystem effect.
        input.operation_id = "tool-limit".into();
        input.request.prompt = "Read, write and verify proof.txt".into();
        input.limits.tool_calls = 1;
        input.limits.model_attempts = 8;
        std::fs::write(&proof_path, "must remain unchanged\n").unwrap();
        let limited = kanto_runtime::runs::admission::admit_task(context, principal, &input)
            .await
            .unwrap();
        let dispatcher = tasks::dispatch::Dispatcher::start(context);
        let view = terminal(context, principal, limited.task_id).await;
        assert_eq!(
            view.execution_status,
            TaskExecutionStatus::Cancelled,
            "{view:?}"
        );
        assert_eq!(
            view.limit_reason.as_deref(),
            Some("Tool-call limit reached")
        );
        assert_eq!(view.tool_calls_used, 1);
        assert_eq!(view.model_attempts_used, 2);
        assert_eq!(
            std::fs::read_to_string(&proof_path).unwrap(),
            "must remain unchanged\n"
        );
        evidence["toolBudget"] = serde_json::to_value(view).unwrap();
        drop(dispatcher);

        // Queued discovery is safe, but a process-lost running attempt is ambiguous.
        let baseline = calls.lock().unwrap().len();
        input.operation_id = "ambiguous-restart".into();
        let ambiguous = kanto_runtime::runs::admission::admit_task(context, principal, &input)
            .await
            .unwrap();
        lifecycle::mark_running(context.database, &ambiguous.run_id)
            .await
            .unwrap();
        tasks::dispatch::tick(context, 0, 0, &mut 0, &mut 0)
            .await
            .unwrap();
        let view = tasks::inspect(context.database, principal, ambiguous.task_id)
            .await
            .unwrap();
        assert_eq!(view.execution_status, TaskExecutionStatus::Interrupted);
        assert_eq!(
            calls.lock().unwrap().len(),
            baseline,
            "Never replay an ambiguous request"
        );
        evidence["restart"] = serde_json::to_value(view).unwrap();

        input.operation_id = "expired-queue".into();
        let expired = kanto_runtime::runs::admission::admit_task(context, principal, &input)
            .await
            .unwrap();
        let q = "update task_executions set deadline=0 where task_id=$1";
        let pool = context
            .database
            .sqlite_pool()
            .expect("fixture database uses SQLite");
        sqlx::query(q)
            .bind(expired.task_id)
            .execute(pool)
            .await
            .unwrap();
        tasks::dispatch::tick(context, 0, 0, &mut 0, &mut 0)
            .await
            .unwrap();
        let view = tasks::inspect(context.database, principal, expired.task_id)
            .await
            .unwrap();
        assert_eq!(view.execution_status, TaskExecutionStatus::Cancelled);
        assert_eq!(
            view.limit_reason.as_deref(),
            Some("Elapsed-time limit reached")
        );
        assert_eq!(
            calls.lock().unwrap().len(),
            baseline,
            "Expired work cannot begin inference"
        );
        evidence["expired"] = serde_json::to_value(view).unwrap();

        input.operation_id = "worker-capacity".into();
        input.request.prompt = "BACKGROUND_ZERO verify capacity refusal".into();
        input.acceptance_criteria = vec!["No child run or conversation is admitted.".into()];
        input.limits.parallel_workers = 0;
        input.limits.tool_calls = 1;
        input.limits.model_attempts = 2;
        let capacity = kanto_runtime::runs::admission::admit_task(context, principal, &input)
            .await
            .unwrap();
        tasks::dispatch::tick(context, 0, 0, &mut 0, &mut 0)
            .await
            .unwrap();
        let view = terminal(context, principal, capacity.task_id).await;
        assert_eq!(view.execution_status, TaskExecutionStatus::Completed);
        assert_eq!(view.model_attempts_used, 2);
        assert_eq!(view.tool_calls_used, 1);
        assert_eq!(
            kanto_runtime::runs::workers::inspect(context.database, "owner", capacity.chat_id)
                .await
                .unwrap()
                .workers
                .len(),
            1
        );
        evidence["workerCapacity"] = serde_json::to_value(view).unwrap();

        if scenario == Scenario::Deadline {
            // Only one discovery pass: the executing root, not a polling view or the
            // dispatcher cursor, must interrupt an outstanding provider request.
            input.operation_id = "running-deadline".into();
            const RUN_BUDGET_SECONDS: u32 = 15;
            const SETTLEMENT_GRACE_SECONDS: u64 = 3;
            input.request.prompt = "WAIT_FOR_CANCELLATION task deadline".into();
            // The budget starts at admission. Leave time for a real provider
            // request before testing cancellation of the blocked inference.
            input.limits.elapsed_seconds = RUN_BUDGET_SECONDS;
            let baseline = calls.lock().unwrap().len();
            let timed = kanto_runtime::runs::admission::admit_task(context, principal, &input)
                .await
                .unwrap();
            let started = std::time::Instant::now();
            tasks::dispatch::tick(context, 0, 0, &mut 0, &mut 0)
                .await
                .unwrap();
            let view = terminal(context, principal, timed.task_id).await;
            assert!(
                started.elapsed()
                    < std::time::Duration::from_secs(
                        u64::from(RUN_BUDGET_SECONDS) + SETTLEMENT_GRACE_SECONDS
                    ),
                "The executing root must settle promptly after its own deadline"
            );
            assert!(
                calls.lock().unwrap()[baseline..].iter().any(|body| body
                    .to_string()
                    .contains("WAIT_FOR_CANCELLATION task deadline")),
                "The deadline must cancel an in-flight provider request"
            );
            assert_eq!(view.execution_status, TaskExecutionStatus::Cancelled);
            assert_eq!(
                view.limit_reason.as_deref(),
                Some("Elapsed-time limit reached")
            );
            assert_eq!(view.model_attempts_used, 1);
            assert_eq!(view.tool_calls_used, 0);
            evidence["runningDeadlineWithoutScanner"] = serde_json::to_value(view).unwrap();
        }

        input.operation_id = "revoked-before-dispatch".into();
        input.request.prompt = "This revoked task must not reach the provider.".into();
        input.limits.elapsed_seconds = 60;
        let revoked = kanto_runtime::runs::admission::admit_task(context, principal, &input)
            .await
            .unwrap();
        set_enabled(context, false).await;
        let baseline = calls.lock().unwrap().len();
        tasks::dispatch::tick(context, 0, 0, &mut 0, &mut 0)
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let status = lifecycle::status(context.database, &revoked.run_id)
                    .await
                    .unwrap()
                    .unwrap();
                if lifecycle::is_terminal(status) {
                    assert_ne!(status, RunLifecycleState::Completed);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(calls.lock().unwrap().len(), baseline);
        set_enabled(context, true).await;
        let view = tasks::inspect(context.database, principal, revoked.task_id)
            .await
            .unwrap();
        assert_eq!(view.model_attempts_used, 0);
        assert_eq!(view.tool_calls_used, 0);
        assert_eq!(view.limit_reason, None);
        evidence["revokedBeforeDispatch"] = serde_json::to_value(view).unwrap();

        // Revocation/enable ABA does NOT revive the previous captured caller.
        // This next independent work uses a freshly authenticated session on the
        // SAME resources, not a replacement runtime or synthetic admin.
        assert!(original_caller.verify().await.is_err());
        let mut stale_new_work = input.clone();
        stale_new_work.operation_id = "stale-original-caller-new-work".into();
        assert!(
            kanto_runtime::runs::admission::admit_task(context, principal, &stale_new_work)
                .await
                .is_err(),
            "owner enable ABA cannot revive the original admitted caller"
        );
        let session = resources
            .store
            .identity()
            .issue_session(
                "owner",
                kanto_runtime::storage::unix_timestamp().unwrap() as i64,
            )
            .await
            .unwrap();
        let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
            resources.clone(),
            session.token,
        )
        .await
        .unwrap();
        let current = resources
            .run_context()
            .with_authenticated_admission(caller.clone());
        let context = &current;
        if scenario == Scenario::Steering {
            // The independently intended steering operation owns another installation.
            // A timed-out provider request retains Unknown pressure in its original one.
            input.operation_id = "steering-boundary".into();
            input.request.prompt = "STEERING_BOUNDARY inspect steering before settling".into();
            input.limits.model_attempts = 2;
            input.limits.tool_calls = 0;
            let steered = kanto_runtime::runs::admission::admit_task(context, principal, &input)
                .await
                .unwrap();
            let baseline = calls.lock().unwrap().len();
            tasks::dispatch::tick(context, 0, 0, &mut 0, &mut 0)
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while calls.lock().unwrap().len() == baseline {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let message = kanto_contracts::tasks::controls::SteerTask {
                task_id: steered.task_id,
                operation_id: "steer-once".into(),
                message: "STEERING_NEW_REQUIREMENT".into(),
            };
            let received = tasks::steering::submit(&caller, &message).await.unwrap();
            assert_eq!(
                received.applied_message_id, None,
                "Outstanding provider request was not rewritten"
            );
            assert_eq!(
                tasks::steering::submit(&caller, &message).await.unwrap(),
                received
            );
            super::steering_gate().notify_one();
            let view = terminal(context, principal, steered.task_id).await;
            assert_eq!(
                view.execution_status,
                TaskExecutionStatus::Completed,
                "{view:?}"
            );
            assert_eq!(view.model_attempts_used, 2);
            let receipts = tasks::steering::list(context.database, principal, steered.task_id, 0)
                .await
                .unwrap();
            assert_eq!(receipts.len(), 1);
            assert!(receipts[0].applied_message_id.is_some());
            let result = tasks::delivery::inspect(context.database, principal, steered.task_id)
                .await
                .unwrap()
                .unwrap();
            assert!(result.through_message_id > receipts[0].applied_message_id.unwrap());
            assert_eq!(
                tasks::delivery::inspect(context.database, principal, steered.task_id)
                    .await
                    .unwrap(),
                Some(result.clone())
            );
            let requests = calls.lock().unwrap()[baseline..].to_vec();
            assert_eq!(requests.len(), 2);
            assert!(!requests[0].to_string().contains("STEERING_NEW_REQUIREMENT"));
            assert!(requests[1].to_string().contains("STEERING_NEW_REQUIREMENT"));
            evidence["steeringAndDelivery"] =
                json!({"task":view,"receipts":receipts,"result":result,"requests":requests});
        }
        std::fs::write(
            context.data_dir.join("task-evidence.json"),
            serde_json::to_vec_pretty(&evidence).unwrap(),
        )
        .unwrap();
    })
    .await;
}
async fn set_enabled(context: &RunContext<'_>, enabled: bool) {
    let q = "update users set enabled=$1 where id='owner'";
    let pool = context
        .database
        .sqlite_pool()
        .expect("fixture database uses SQLite");
    sqlx::query(q).bind(enabled).execute(pool).await.unwrap();
}
async fn terminal(
    context: &RunContext<'_>,
    principal: &Principal,
    id: i64,
) -> kanto_contracts::tasks::TaskView {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let view = tasks::inspect(context.database, principal, id)
                .await
                .unwrap();
            if matches!(
                view.execution_status,
                TaskExecutionStatus::Completed
                    | TaskExecutionStatus::Failed
                    | TaskExecutionStatus::Cancelled
                    | TaskExecutionStatus::Interrupted
            ) {
                return view;
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("Task did not settle under backend dispatch")
}
