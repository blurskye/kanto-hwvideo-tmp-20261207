//! Disposable owner fixtures. Real interpreter probes require the pinned worker
//! staged by the VPS runner; every inference endpoint is the owned loopback peer.
use super::*;
use crate::runs::{coordinator, lifecycle, service};
use kanto_contracts::{
    runs::{AgentRunMode, RunLifecycleState},
    tasks::TaskLimits,
};
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::Notify;
#[path = "../runs/admission/delegated_connectors/tests/positive_fixture.rs"]
mod original_fixture;

impl original_fixture::Fixture {
    fn db(&self) -> &Database {
        &self.resources.store.database
    }

    async fn script(&self, name: &str, code: &str) -> kanto_contracts::tasks::TaskHandle {
        let reference = save_script(self, name, code).await;
        start(
            &self.context(),
            self.caller.principal(),
            input(reference, name),
        )
        .await
        .unwrap()
    }

    async fn captured(&self, run: &str) -> crate::runs::context::AdmittedRunRequest {
        service::load_execution(self.db(), run)
            .await
            .unwrap()
            .unwrap()
            .1
    }

    async fn own(
        &self,
        handle: &kanto_contracts::tasks::TaskHandle,
    ) -> (
        coordinator::RunContext<'_>,
        Option<crate::hooks::native::NativeHooks>,
    ) {
        let owner = coordinator::try_acquire_run_owner(&self.context().data_dir, &handle.run_id)
            .unwrap()
            .unwrap();
        assert!(lifecycle::mark_running(self.db(), &handle.run_id)
            .await
            .unwrap());
        let captured = self.captured(&handle.run_id).await;
        let context = self.context().with_run_owner(Some(owner));
        let hooks = coordinator::hooks_for_run(&context, &captured, &handle.run_id)
            .await
            .unwrap();
        (context, hooks)
    }

    async fn status(&self, run: &str) -> Option<RunLifecycleState> {
        lifecycle::status(self.db(), run).await.unwrap()
    }

    async fn children(&self, run: &str) -> Vec<String> {
        crate::storage::db::queries::runs::descendant_agent_runs(self.db(), run)
            .await
            .unwrap()
    }

    async fn view(&self, run: &str) -> WorkflowRunView {
        inspect(self.db(), self.caller.principal(), run)
            .await
            .unwrap()
    }

    async fn pause(&self, run: &str, paused: bool) -> WorkflowRunView {
        set_paused(&self.caller, run, paused).await.unwrap()
    }

    async fn start_run(&self, run: &str) {
        coordinator::ensure_run_started(&self.context(), run)
            .await
            .unwrap();
    }
}

async fn save_script(f: &original_fixture::Fixture, id: &str, code: &str) -> Reference {
    save(
        &f.caller,
        SaveWorkflow {
            id: id.into(),
            expected_revision: 0,
            definition: Definition {
                title: "Script fixture".into(),
                description: String::new(),
                code: code.into(),
            },
        },
    )
    .await
    .unwrap()
    .reference
}

fn input(reference: Reference, operation: &str) -> StartWorkflow {
    let mut task = original_fixture::task(operation);
    task.request.preferred_provider_id = None;
    task.request.preferred_model_id = None;
    task.request.preferred_account_id = None;
    task.request.prompt = "Run the captured script".into();
    task.request.mode = AgentRunMode::Build;
    task.limits = TaskLimits {
        model_attempts: 8,
        tool_calls: 12,
        parallel_workers: 2,
        elapsed_seconds: 60,
    };
    StartWorkflow {
        reference,
        args: json!({"topics":["first", "second"]}),
        task,
    }
}

async fn worker(f: &original_fixture::Fixture) {
    let mut config = crate::configuration::service::load(f.db(), f.caller.principal())
        .await
        .unwrap();
    config.preferences.subagents_enabled = true;
    config
        .agents
        .push(kanto_contracts::configuration::StoredAgent {
            id: "workflow-reviewer".into(),
            name: "Workflow reviewer".into(),
            description: String::new(),
            icon: String::new(),
            tools: None,
            is_main_agent: false,
            is_subagent: true,
            provider: "custom".into(),
            model: "original-model".into(),
            model_selection: Some(kanto_contracts::providers::pools::ModelSelection::Direct {
                provider_id: "custom".into(),
                account_id: "original-account".into(),
                model_id: "original-model".into(),
                protocol: crate::providers::ModelProtocol::OpenAiCompatible,
            }),
            default_thinking_variant: "Default".into(),
            prompt: original_fixture::WORKER.into(),
            tail: None,
        });
    crate::configuration::service::save_verified(&f.resources, &f.caller, config)
        .await
        .unwrap();
}

/// Exercise the same owned native event scope as the production interpreter.
async fn scoped_worker(
    f: &original_fixture::Fixture,
    handle: &kanto_contracts::tasks::TaskHandle,
    prompt: &str,
    isolated: bool,
) -> anyhow::Result<serde_json::Value> {
    let owner = coordinator::try_acquire_run_owner(&f.context().data_dir, &handle.run_id)?.unwrap();
    let captured = service::load_execution(f.db(), &handle.run_id)
        .await?
        .unwrap()
        .1;
    let context = f.context().with_run_owner(Some(owner));
    let hooks = coordinator::hooks_for_run(&context, &captured, &handle.run_id).await?;
    crate::hooks::native::scope(
        hooks,
        super::workers::workflow_worker(
            &context,
            &handle.run_id,
            handle.chat_id,
            0,
            "workflow-reviewer",
            prompt,
            isolated,
            None,
            None,
            super::execution::CALLBACK_RESULT_LIMIT,
        ),
    )
    .await
}

#[tokio::test]
async fn model_free_admission_reconciles_exact_args_after_retirement_and_rejects_revoked_origin() {
    let f = original_fixture::fixture().await;
    let reference = save_script(&f, "pure-script", "args").await;
    let request = input(reference.clone(), "workflow-admission");
    let first = start(&f.context(), f.caller.principal(), request.clone())
        .await
        .unwrap();
    let captured = f.captured(&first.run_id).await;
    assert!(
        captured.preferred_provider_id.is_none()
            && captured.preferred_model_id.is_none()
            && captured.preferred_account_id.is_none()
    );
    assert!(service::incomplete_snapshot_reason(&captured).is_none());
    assert_eq!(
        captured.access_scope,
        Some(request.task.request.access_scope)
    );
    assert!(
        crate::storage::db::queries::conversations::load_chat_runtime(f.db(), first.chat_id,)
            .await
            .unwrap()
            .is_none()
    );
    retire(&f.caller, reference).await.unwrap();
    assert_eq!(
        start(&f.context(), f.caller.principal(), request.clone())
            .await
            .unwrap(),
        first
    );
    let mut different = request.clone();
    different.args["changed"] = json!(true);
    assert!(start(&f.context(), f.caller.principal(), different)
        .await
        .is_err());
    let view = crate::tasks::inspect(f.db(), f.caller.principal(), first.task_id)
        .await
        .unwrap();
    assert_eq!(view.model_attempts_used, 0);
    assert_eq!(view.tool_calls_used, 0);
    f.resources
        .store
        .identity()
        .revoke_session(&f.token)
        .await
        .unwrap();
    assert!(start(&f.context(), f.caller.principal(), request)
        .await
        .is_err());
    f.start_run(&first.run_id).await;
    assert_eq!(
        f.status(&first.run_id).await,
        Some(RunLifecycleState::Failed)
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
}

#[tokio::test]
async fn restart_keeps_confirmed_child_result_and_interrupts_script_without_replay() {
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let handle = f
        .script(
            "restart-script",
            "await agent({agent_id:'workflow-reviewer', prompt:'first'})",
        )
        .await;
    let (context, hooks) = f.own(&handle).await;
    let result = crate::hooks::native::scope(
        hooks,
        super::workers::workflow_worker(
            &context,
            &handle.run_id,
            handle.chat_id,
            0,
            "workflow-reviewer",
            "confirmed assignment",
            false,
            Some("confirmed"),
            Some("review"),
            super::execution::CALLBACK_RESULT_LIMIT,
        ),
    )
    .await
    .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    let child = result["run_id"].as_str().unwrap();
    let retained = queries::run_result(f.db(), child).await.unwrap().unwrap();
    drop(context); // Simulates the script owner's loss after a confirmed child.
    f.start_run(&handle.run_id).await;
    assert_eq!(
        f.status(&handle.run_id).await,
        Some(RunLifecycleState::Interrupted)
    );
    assert_eq!(f.status(child).await, Some(RunLifecycleState::Completed));
    assert_eq!(
        queries::run_result(f.db(), child).await.unwrap(),
        Some(retained)
    );
    f.start_run(&handle.run_id).await;
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}

#[tokio::test]
async fn real_script_runs_parallel_then_conditional_workers_and_reports_only_final_result() {
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let caller = f.queue("workflow-caller").await;
    let reference = save_script(&f, "real-script", "await phase({title:'Review'}); let reviews = await agents({specs:args.topics.map(topic => ({agent_id:'workflow-reviewer',prompt:topic,label:topic}))}); await log({message:'Reviewed'}); let final = null; if(reviews.every(r => r.ok)) final = await agent({agent_id:'workflow-reviewer',prompt:'Synthesize'}); ({labels:reviews.map(r => r.label), final:final.result})").await;
    let mut request = input(reference, "workflow-real");
    request.task.request.chat_id = caller.chat_id;
    let handle = start(&f.context(), f.caller.principal(), request.clone())
        .await
        .unwrap();
    f.start_run(&handle.run_id).await;
    original_fixture::terminal(f.db(), &handle.run_id).await;
    let view = f.view(&handle.run_id).await;
    assert_eq!(
        view.status,
        RunLifecycleState::Completed,
        "{:?}",
        view.error
    );
    let result = view.result.unwrap();
    assert_eq!(result["result"]["labels"], json!(["first", "second"]));
    assert_eq!(result["result"]["final"], "original answer 雪\r\n");
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        3,
        "only worker calls, no script-root inference"
    );
    let task = crate::tasks::inspect(f.db(), f.caller.principal(), handle.task_id)
        .await
        .unwrap();
    assert_eq!(task.model_attempts_used, 3);
    assert_eq!(task.tool_calls_used, 5);
    let tree = crate::runs::workers::inspect(f.db(), "owner", handle.chat_id)
        .await
        .unwrap();
    assert_eq!(tree.workers.len(), 4);
    let mut tx = f.resources.store.database.transaction().await.unwrap();
    let reports =
        crate::storage::db::queries::runs::root_reports::pending_in(&mut tx, caller.chat_id, 10)
            .await
            .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].1.as_deref(), Some(handle.run_id.as_str()));
    tx.rollback().await.unwrap();
    let delivered = crate::runs::root_reports::apply_for_run(f.db(), None, caller.chat_id, None)
        .await
        .unwrap();
    assert_eq!(delivered.len(), 1);
    assert!(
        crate::runs::root_reports::apply_for_run(f.db(), None, caller.chat_id, None)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        start(&f.context(), f.caller.principal(), request)
            .await
            .unwrap(),
        handle
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 3);
    f.close().await;
}

#[tokio::test]
async fn stop_waits_for_interpreter_cleanup_and_retains_completed_child() {
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let handle = f
        .script(
            "stop-script",
            "await agent({agent_id:'workflow-reviewer',prompt:'confirmed'}); while(true){}",
        )
        .await;
    f.start_run(&handle.run_id).await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let events = crate::runs::events::events_after(f.db(), &handle.run_id, 0)
                .await
                .unwrap();
            if events.iter().any(|(_, event)| {
                matches!(
                    event,
                    kanto_contracts::runs::AgentEvent::ChildRunCompleted { ok: true, .. }
                )
            }) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let stopped = stop(&f.caller, &handle.run_id).await.unwrap();
    assert_eq!(stopped.status, RunLifecycleState::Cancelled);
    assert!(
        coordinator::try_acquire_run_owner(&f.context().data_dir, &handle.run_id)
            .unwrap()
            .is_some()
    );
    let tree = crate::runs::workers::inspect(f.db(), "owner", handle.chat_id)
        .await
        .unwrap();
    assert_eq!(
        tree.workers
            .iter()
            .filter(|w| w.parent_run_id.is_some() && w.status == RunLifecycleState::Completed)
            .count(),
        1
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}

fn pause_observers() -> &'static Mutex<HashMap<String, Arc<Notify>>> {
    static OBSERVERS: OnceLock<Mutex<HashMap<String, Arc<Notify>>>> = OnceLock::new();
    OBSERVERS.get_or_init(Default::default)
}

struct PausedDispatch<'a>(&'a str);

impl<'a> PausedDispatch<'a> {
    fn observe(run: &'a str, notice: Arc<Notify>) -> Self {
        assert!(
            pause_observers()
                .lock()
                .unwrap()
                .insert(run.into(), notice)
                .is_none(),
            "paused dispatch already observed for {run}"
        );
        Self(run)
    }
}

impl Drop for PausedDispatch<'_> {
    fn drop(&mut self) {
        pause_observers().lock().unwrap().remove(self.0);
    }
}

pub(super) fn paused_dispatch(run: &str) {
    if let Some(notice) = pause_observers().lock().unwrap().get(run) {
        notice.notify_one();
    }
}

async fn wait_terminal(f: &original_fixture::Fixture, run: &str) -> RunLifecycleState {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let status = f.view(run).await.status;
            if lifecycle::is_terminal(status) {
                return status;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("The production owner did not settle the workflow.")
}

async fn wait_for_paused_dispatch(notice: &Notify) {
    tokio::time::timeout(std::time::Duration::from_secs(5), notice.notified())
        .await
        .expect("The interpreter did not reach paused dispatch.");
}

#[tokio::test]
async fn paused_script_admits_no_worker_until_resumed() {
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let handle = f
        .script(
            "pause-script",
            "await agent({agent_id:'workflow-reviewer',prompt:'first'})",
        )
        .await;
    let run = &handle.run_id;
    assert!(f.pause(run, true).await.paused);
    let paused = Arc::new(Notify::new());
    let _observer = PausedDispatch::observe(run, paused.clone());
    f.start_run(run).await;
    wait_for_paused_dispatch(&paused).await;
    assert!(f.children(run).await.is_empty());
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        0,
        "a paused script must not dispatch its worker"
    );
    assert!(!f.pause(run, false).await.paused);
    assert_eq!(wait_terminal(&f, run).await, RunLifecycleState::Completed);
    assert!(f.view(run).await.result.is_some());
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}

#[tokio::test]
async fn stop_ends_a_paused_script_without_admitting_its_worker() {
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let handle = f
        .script(
            "paused-stop-script",
            "await agent({agent_id:'workflow-reviewer',prompt:'first'})",
        )
        .await;
    let run = &handle.run_id;
    assert!(f.pause(run, true).await.paused);
    let paused = Arc::new(Notify::new());
    let _observer = PausedDispatch::observe(run, paused.clone());
    f.start_run(run).await;
    wait_for_paused_dispatch(&paused).await;
    let stopped = stop(&f.caller, run).await.unwrap();
    assert_eq!(stopped.status, RunLifecycleState::Cancelled);
    assert!(f.children(run).await.is_empty());
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
}

#[tokio::test]
async fn paused_script_keeps_its_deadline_running() {
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let reference = save_script(
        &f,
        "paused-deadline-script",
        "await agent({agent_id:'workflow-reviewer',prompt:'first'})",
    )
    .await;
    let mut request = input(reference, "workflow-paused-deadline");
    request.task.limits.elapsed_seconds = 6;
    let handle = start(&f.context(), f.caller.principal(), request)
        .await
        .unwrap();
    let run = &handle.run_id;
    assert!(f.pause(run, true).await.paused);
    let (context, _) = f.own(&handle).await;
    let paused = Arc::new(Notify::new());
    let _observer = PausedDispatch::observe(run, paused.clone());
    let dispatch = coordinator::run(&context, f.captured(run).await, run, 0);
    let deadline = crate::storage::db::queries::tasks::accepted_deadline(f.db(), run)
        .await
        .unwrap()
        .unwrap();
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(12), async {
        tokio::join!(dispatch, wait_for_paused_dispatch(&paused))
    })
    .await
    .expect("paused dispatch did not stop at its deadline");
    let error = result.err().expect("the paused script must not complete");
    let message = error.to_string();
    assert!(
        message == "JavaScript deadline expired."
            || message.starts_with("Accepted shared tool/deadline limits expired"),
        "{message}"
    );
    assert!(crate::storage::unix_timestamp().unwrap() as i64 >= deadline);
    assert!(f.children(run).await.is_empty());
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    drop(context);
    f.close().await;
}

#[tokio::test]
async fn normal_tool_launch_shares_one_task_ledger_and_outlives_the_parent_turn() {
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let reference = save_script(
        &f,
        "background-tool-script",
        "(await agent({agent_id:'workflow-reviewer',prompt:'background assignment'})).result",
    )
    .await;
    let mut input = original_fixture::task("workflow-tool-parent");
    input.limits = TaskLimits {
        model_attempts: 4,
        tool_calls: 4,
        parallel_workers: 1,
        elapsed_seconds: 60,
    };
    let parent = crate::runs::admission::admit_task(&f.context(), f.caller.principal(), &input)
        .await
        .unwrap();
    let claim = coordinator::try_acquire_run_owner(&f.context().data_dir, &parent.run_id)
        .unwrap()
        .unwrap();
    assert!(lifecycle::mark_running(f.db(), &parent.run_id)
        .await
        .unwrap());
    let captured = f.captured(&parent.run_id).await;
    // The normal invocation owner reserves one tool slot before its executor.
    crate::tasks::limits::reserve_tool(f.db(), &parent.run_id)
        .await
        .unwrap();
    let tool = super::tools::execute(
        &f.context(),
        &captured,
        &parent.run_id,
        &kanto_contracts::providers::wire::ToolCall {
            id: "workflow-start-call".into(),
            name: "start_workflow".into(),
            arguments: json!({"reference":reference,"args":{}}),
        },
    )
    .await;
    assert!(tool.ok, "{}", tool.output);
    let handle: serde_json::Value = serde_json::from_str(&tool.output).unwrap();
    let script = handle["run_id"].as_str().unwrap();
    assert_eq!(
        service::load_execution(f.db(), script)
            .await
            .unwrap()
            .unwrap()
            .3,
        parent.run_id
    );
    lifecycle::settle(
        f.db(),
        &parent.run_id,
        lifecycle::TerminalStatus::Completed,
        None,
    )
    .await
    .unwrap();
    drop(claim); // The lead's turn is over; it never awaits the script result.
    original_fixture::terminal(f.db(), script).await;
    assert_eq!(f.status(script).await, Some(RunLifecycleState::Completed));
    let task = crate::tasks::inspect(f.db(), f.caller.principal(), parent.task_id)
        .await
        .unwrap();
    assert_eq!(task.model_attempts_used, 1);
    assert_eq!(task.tool_calls_used, 2);
    assert_eq!(
        crate::tasks::list(f.db(), f.caller.principal(), None)
            .await
            .unwrap()
            .tasks
            .len(),
        1
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    let delivered = crate::runs::root_reports::apply_for_run(f.db(), None, parent.chat_id, None)
        .await
        .unwrap();
    assert_eq!(delivered.len(), 1);
    assert!(
        crate::runs::root_reports::apply_for_run(f.db(), None, parent.chat_id, None)
            .await
            .unwrap()
            .is_empty()
    );
    f.close().await;
}

#[tokio::test]
async fn scripted_delegation_obeys_a_block_rule_before_admission_or_checkout() {
    use kanto_contracts::tools::policy::{SaveToolPolicy, ToolApproval, ToolPolicy, ToolRule};
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let database = f.db();
    crate::policy::settings::ToolPolicies::new(database.clone())
        .save(
            &f.caller,
            SaveToolPolicy {
                expected_revision: 0,
                policy: ToolPolicy {
                    internet: true,
                    rules: vec![ToolRule {
                        tool: "subagent_start".into(),
                        approval: ToolApproval::Off,
                        previous_approval: None,
                        projects: None,
                        paths: None,
                        programs: None,
                        hosts: None,
                    }],
                },
            },
        )
        .await
        .unwrap();
    let handle = f.script("policy-script", "args").await;
    assert!(lifecycle::mark_running(database, &handle.run_id)
        .await
        .unwrap());
    let error = scoped_worker(&f, &handle, "Must pass ordinary policy", true)
        .await
        .unwrap_err();
    assert!(
        error.is::<crate::policy::settings::BlockedByRule>(),
        "{error:#}"
    );
    assert!(f.children(&handle.run_id).await.is_empty());
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
}

#[tokio::test]
async fn api_workflow_child_retains_the_bots_ask_scopes() {
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let database = f.db();
    let config = crate::configuration::service::load(database, f.caller.principal())
        .await
        .unwrap();
    let bot = crate::bots::create(
        database,
        f.caller.principal(),
        &kanto_contracts::bots::NewBot {
            name: "Bot fixture".into(),
            agent_id: config.agents[0].id.clone(),
            ask_first: vec![kanto_contracts::bots::BotScope::Commands],
            tag: None,
            browser: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let reference = save_script(&f, "bot-script", "args").await;
    let mut request = input(reference, "bot-script");
    request.task.request.bot_id = Some(bot.id.clone());
    let handle = start(&f.context(), f.caller.principal(), request)
        .await
        .unwrap();
    assert!(lifecycle::mark_running(database, &handle.run_id)
        .await
        .unwrap());
    scoped_worker(&f, &handle, "Must retain the bot's scopes", false)
        .await
        .unwrap();
    let children = f.children(&handle.run_id).await;
    assert_eq!(children.len(), 1);
    let child = f.captured(&children[0]).await;
    assert_eq!(child.bot_id(), Some(bot.id.as_str()));
    let scopes = crate::runs::bot_asks::bot_tool_scopes(
        database,
        &child,
        &kanto_contracts::providers::wire::ToolCall {
            id: "command".into(),
            name: "command_run".into(),
            arguments: serde_json::json!({"command": "git status"}),
        },
    )
    .await
    .unwrap();
    assert_eq!(scopes, [kanto_contracts::bots::BotScope::Commands]);
    f.close().await;
}

#[tokio::test]
async fn worker_capacity_refusal_precedes_isolated_checkout_programs() {
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let reference = save_script(&f, "capacity-script", "args").await;
    let mut request = input(reference, "capacity-script");
    request.task.limits.parallel_workers = 0;
    request.task.request.access_scope = kanto_contracts::runs::access::AccessScope::FullAccess;
    let handle = start(&f.context(), f.caller.principal(), request)
        .await
        .unwrap();
    let database = f.db();
    assert!(lifecycle::mark_running(database, &handle.run_id)
        .await
        .unwrap());
    let error = scoped_worker(&f, &handle, "No capacity for checkout", true)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("parallel-worker limit"),
        "{error:#}"
    );
    assert!(f.children(&handle.run_id).await.is_empty());
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
}

#[tokio::test]
async fn ordinary_chat_launch_denies_second_worker_when_original_tool_budget_is_spent() {
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let database = f.db();
    let mut config = crate::configuration::service::load(database, f.caller.principal())
        .await
        .unwrap();
    config.preferences.chat_budget = Some(kanto_contracts::configuration::OrdinaryChatBudget {
        model_attempts: 8,
        tool_calls: 2,
        elapsed_seconds: 60,
    });
    crate::configuration::service::save_verified(&f.resources, &f.caller, config)
        .await
        .unwrap();
    let reference = save_script(&f, "chat-script", "let first = await agent({agent_id:'workflow-reviewer',prompt:'first'}); let second = await agent({agent_id:'workflow-reviewer',prompt:'second'}); [first, second]").await;
    let parent = f.queue("chat-script-parent").await;
    let owner = coordinator::try_acquire_run_owner(&f.context().data_dir, &parent.run_id)
        .unwrap()
        .unwrap();
    assert!(lifecycle::mark_running(database, &parent.run_id)
        .await
        .unwrap());
    let captured = service::load_execution(database, &parent.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    let context = f.context().with_run_owner(Some(owner));
    let hooks = coordinator::hooks_for_run(&context, &captured, &parent.run_id)
        .await
        .unwrap();
    let tool = crate::hooks::native::scope(
        hooks,
        crate::tools::orchestrator::execute_in_store(
            database,
            &context.data_dir,
            &context.credential_store,
            &context.credentials,
            &context.handles,
            &captured,
            parent.chat_id,
            &parent.run_id,
            0,
            &kanto_contracts::providers::wire::ToolCall {
                id: "chat-start-script".into(),
                name: "start_workflow".into(),
                arguments: json!({"reference":reference,"args":{}}),
            },
            &[],
            |_| false,
        ),
    )
    .await;
    assert!(tool.ok, "{}", tool.output);
    let handle: serde_json::Value = serde_json::from_str(&tool.output).unwrap();
    let script = handle["run_id"].as_str().unwrap();
    lifecycle::settle(
        database,
        &parent.run_id,
        lifecycle::TerminalStatus::Completed,
        None,
    )
    .await
    .unwrap();
    drop(context);
    original_fixture::terminal(database, script).await;
    let children = crate::storage::db::queries::runs::descendant_agent_runs(database, script)
        .await
        .unwrap();
    assert_eq!(children.len(), 1, "only the first worker was admitted");
    assert_eq!(
        lifecycle::status(database, &children[0]).await.unwrap(),
        Some(RunLifecycleState::Completed)
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    assert!(crate::tasks::list(database, f.caller.principal(), None)
        .await
        .unwrap()
        .tasks
        .is_empty());
    assert_ne!(
        lifecycle::status(database, script).await.unwrap(),
        Some(RunLifecycleState::Completed)
    );
    f.close().await;
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn scripted_worker_runs_required_before_tool_hook_before_admission() {
    use kanto_contracts::hooks::*;
    let f = original_fixture::fixture().await;
    worker(&f).await;
    let database = f.db();
    let directory_path = f.resources.data_dir.join("workflow-hook-fixture");
    std::fs::create_dir(&directory_path).unwrap();
    let selection = crate::projects::selection::select(
        database,
        f.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(
            directory_path.to_str().unwrap().into(),
        ),
        None,
    )
    .await
    .unwrap();
    let directory = selection.directory.unwrap().id;
    let installation = crate::hooks_effects::command_installation(f.resources.clone());
    let mut draft = crate::hooks::tests::draft(HookEventKind::BeforeTool);
    draft.filter.tool_kinds = vec!["subagent_start".into()];
    draft.action = HookAction::Check {
        check: HookCheck::FileExists {
            directory_id: directory.clone(),
            path: "required-marker".into(),
        },
    };
    let saved = crate::hooks::save(
        &f.caller,
        HookSaveRequest {
            id: "workflow-before-worker".into(),
            expected_revision: 0,
            mutation_id: "save-workflow-before-worker".into(),
            draft,
        },
        &Default::default(),
    )
    .await
    .unwrap();
    crate::hooks::enable(
        &f.caller,
        HookEnableRequest {
            id: saved.id,
            expected_revision: saved.revision,
            mutation_id: "enable-workflow-before-worker".into(),
            enabled: true,
        },
        &installation,
    )
    .await
    .unwrap();
    let reference = save_script(&f, "hook-script", "args").await;
    let mut request = input(reference, "hook-script");
    request.task.request.project_directory_id = Some(directory);
    let handle = start(&f.context(), f.caller.principal(), request)
        .await
        .unwrap();
    let (context, hooks) = f.own(&handle).await;
    let result = crate::hooks::native::scope(
        hooks,
        super::workers::workflow_worker(
            &context,
            &handle.run_id,
            handle.chat_id,
            0,
            "workflow-reviewer",
            "Required hook must pass first",
            false,
            None,
            None,
            super::execution::CALLBACK_RESULT_LIMIT,
        ),
    )
    .await;
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("Required hook did not pass"));
    assert!(f.children(&handle.run_id).await.is_empty());
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    drop(context);
    f.close().await;
}

/// Hold a real saved BeforeTool gate at its command adapter boundary.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct HeldWorkerGate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    paused: std::sync::Arc<tokio::sync::Notify>,
}

#[cfg(target_os = "linux")]
async fn wait_for_gate(notice: &tokio::sync::Notify) {
    tokio::time::timeout(std::time::Duration::from_secs(12), notice.notified())
        .await
        .expect("Workflow worker did not reach the expected gate");
}

#[cfg(target_os = "linux")]
async fn held_worker_gate(
    f: &mut original_fixture::Fixture,
) -> (String, std::sync::Arc<HeldWorkerGate>) {
    use kanto_contracts::hooks::*;
    use std::sync::Arc;
    let database = &f.resources.store.database;
    let directory_path = f.resources.data_dir.join("held-worker-gate");
    std::fs::create_dir(&directory_path).unwrap();
    let selection = crate::projects::selection::select(
        database,
        f.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(
            directory_path.to_str().unwrap().into(),
        ),
        None,
    )
    .await
    .unwrap();
    let directory = selection.directory.unwrap().id;
    let gate = Arc::new(HeldWorkerGate::default());
    let mut installation = crate::hooks_effects::command_installation(f.resources.clone());
    let effect = gate.clone();
    installation.command = Some(Arc::new(move |dispatch| {
        let effect = effect.clone();
        Box::pin(async move {
            (dispatch.authority)().await?;
            effect.entered.notify_one();
            effect.release.notified().await;
            Ok(crate::hooks::HookEffectResult::Passed)
        })
    }));
    let mut draft = crate::hooks::tests::draft(HookEventKind::BeforeTool);
    // Reservation must fit even the 10-second deadline case. The generic fixture's
    // 30-second hook timeout is correctly refused before the adapter starts.
    draft.timeout_seconds = 5;
    draft.filter.tool_kinds = vec!["subagent_start".into()];
    draft.scope = kanto_contracts::hooks::HookScope::Project {
        directory_id: directory.clone(),
    };
    draft.action = HookAction::Command {
        command: HookCommand {
            executable: "/bin/sh".into(),
            arguments: Vec::new(),
            cwd: ".".into(),
            secrets: Vec::new(),
        },
    };
    let saved = crate::hooks::save(
        &f.caller,
        HookSaveRequest {
            id: "held-worker-gate".into(),
            expected_revision: 0,
            mutation_id: "save-held-worker-gate".into(),
            draft,
        },
        &Default::default(),
    )
    .await
    .unwrap();
    crate::hooks::enable(
        &f.caller,
        HookEnableRequest {
            id: saved.id,
            expected_revision: saved.revision,
            mutation_id: "enable-held-worker-gate".into(),
            enabled: true,
        },
        &installation,
    )
    .await
    .unwrap();
    f.resources.hook_installation = Some(installation);
    (directory, gate)
}

/// A script run whose one worker call waits behind `held_worker_gate`. The
/// returned context owns the run, as an executing script run does.
#[cfg(target_os = "linux")]
async fn held_script<'a>(
    f: &'a original_fixture::Fixture,
    name: &str,
    directory: &str,
    elapsed_seconds: u32,
) -> (
    coordinator::RunContext<'a>,
    kanto_contracts::tasks::TaskHandle,
    Option<crate::hooks::native::NativeHooks>,
) {
    let reference = save_script(f, name, "args").await;
    let mut request = input(reference, name);
    request.task.request.project_directory_id = Some(directory.into());
    // A command hook still requires FullAccess even when its runner is scripted.
    request.task.request.access_scope = kanto_contracts::runs::access::AccessScope::FullAccess;
    request.task.limits.elapsed_seconds = elapsed_seconds;
    let handle = start(&f.context(), f.caller.principal(), request)
        .await
        .unwrap();
    let owner = coordinator::try_acquire_run_owner(&f.context().data_dir, &handle.run_id)
        .unwrap()
        .unwrap();
    assert!(
        lifecycle::mark_running(&f.resources.store.database, &handle.run_id)
            .await
            .unwrap()
    );
    let captured = service::load_execution(&f.resources.store.database, &handle.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    let context = f.context().with_run_owner(Some(owner));
    let hooks = coordinator::hooks_for_run(&context, &captured, &handle.run_id)
        .await
        .unwrap();
    (context, handle, hooks)
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn pause_acknowledged_during_worker_gate_admits_no_worker_until_resume() {
    let mut f = original_fixture::fixture().await;
    worker(&f).await;
    let (directory, gate) = held_worker_gate(&mut f).await;
    let database = &f.resources.store.database;
    let (context, handle, hooks) = held_script(&f, "held-resume", &directory, 60).await;
    let _observer = PausedDispatch::observe(&handle.run_id, gate.paused.clone());
    let dispatch = crate::hooks::native::scope(
        hooks,
        super::workers::workflow_worker(
            &context,
            &handle.run_id,
            handle.chat_id,
            0,
            "workflow-reviewer",
            "Admitted only after resume",
            false,
            None,
            None,
            super::execution::CALLBACK_RESULT_LIMIT,
        ),
    );
    let control = async {
        wait_for_gate(&gate.entered).await;
        // The pause must be acknowledged while the gate still holds the worker call.
        let paused = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            set_paused(&f.caller, &handle.run_id, true),
        )
        .await
        .expect("pause waited behind the worker gate")
        .unwrap();
        assert!(paused.paused);
        gate.release.notify_one();
        wait_for_gate(&gate.paused).await;
        assert!(
            crate::storage::db::queries::runs::descendant_agent_runs(database, &handle.run_id)
                .await
                .unwrap()
                .is_empty(),
            "a paused script must admit no worker"
        );
        assert_eq!(f.calls.load(Ordering::SeqCst), 0);
        let resumed = set_paused(&f.caller, &handle.run_id, false).await.unwrap();
        assert!(!resumed.paused);
    };
    let (result, ()) = tokio::join!(dispatch, control);
    let result = result.unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        crate::storage::db::queries::runs::descendant_agent_runs(database, &handle.run_id)
            .await
            .unwrap()
            .len(),
        1
    );
    drop(context);
    f.close().await;
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn stop_during_paused_admission_wait_admits_no_worker() {
    let mut f = original_fixture::fixture().await;
    worker(&f).await;
    let (directory, gate) = held_worker_gate(&mut f).await;
    let database = &f.resources.store.database;
    let (context, handle, hooks) = held_script(&f, "held-stop-wait", &directory, 60).await;
    let _observer = PausedDispatch::observe(&handle.run_id, gate.paused.clone());
    let dispatch = crate::hooks::native::scope(
        hooks,
        super::workers::workflow_worker(
            &context,
            &handle.run_id,
            handle.chat_id,
            0,
            "workflow-reviewer",
            "Stopped while paused",
            false,
            None,
            None,
            super::execution::CALLBACK_RESULT_LIMIT,
        ),
    );
    let control = async {
        wait_for_gate(&gate.entered).await;
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            set_paused(&f.caller, &handle.run_id, true),
        )
        .await
        .expect("pause waited behind the worker gate")
        .unwrap();
        gate.release.notify_one();
        wait_for_gate(&gate.paused).await;
        assert!(
            crate::storage::db::queries::runs::descendant_agent_runs(database, &handle.run_id)
                .await
                .unwrap()
                .is_empty()
        );
        crate::runs::cancellation::request_cancellation(database, &handle.run_id)
            .await
            .unwrap();
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        tokio::join!(dispatch, control)
    })
    .await
    .expect("stop did not end the paused admission wait");
    assert!(
        result.is_err(),
        "a stopped run must not admit its paused worker"
    );
    assert!(
        crate::storage::db::queries::runs::descendant_agent_runs(database, &handle.run_id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    drop(context);
    f.close().await;
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn paused_admission_wait_ends_at_the_accepted_deadline() {
    let mut f = original_fixture::fixture().await;
    worker(&f).await;
    let (directory, gate) = held_worker_gate(&mut f).await;
    let database = &f.resources.store.database;
    // Keep the accepted deadline finite and unchanged throughout the paused wait.
    let (context, handle, hooks) = held_script(&f, "held-deadline-wait", &directory, 10).await;
    let _observer = PausedDispatch::observe(&handle.run_id, gate.paused.clone());
    let dispatch = crate::hooks::native::scope(
        hooks,
        super::workers::workflow_worker(
            &context,
            &handle.run_id,
            handle.chat_id,
            0,
            "workflow-reviewer",
            "The deadline ends a paused wait",
            false,
            None,
            None,
            super::execution::CALLBACK_RESULT_LIMIT,
        ),
    );
    let control = async {
        wait_for_gate(&gate.entered).await;
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            set_paused(&f.caller, &handle.run_id, true),
        )
        .await
        .expect("pause waited behind the worker gate")
        .unwrap();
        gate.release.notify_one();
        wait_for_gate(&gate.paused).await;
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        tokio::join!(dispatch, control)
    })
    .await
    .expect("the accepted deadline did not end the paused admission wait");
    assert!(
        result.is_err(),
        "an expired deadline must not admit its paused worker"
    );
    assert!(
        crate::storage::db::queries::runs::descendant_agent_runs(database, &handle.run_id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    drop(context);
    f.close().await;
}
