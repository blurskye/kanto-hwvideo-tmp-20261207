//! Real child acceptance/provider work precedes aggregate counter contention.
//! These are budget-owner probes, not claims of physical hook/tool execution.
use super::*;

async fn worker(f: &Fixture) -> String {
    original_fixture::assert_catalog(&f.context(), "budget-model", "budget-account").await;
    let mut value = crate::configuration::service::load(&f.resources.store.database, &f.owner)
        .await
        .unwrap();
    let before = value.clone();
    value.preferences.subagents_enabled = true;
    let agent = &mut value.agents[0];
    let id = agent.id.clone();
    agent.is_subagent = true;
    agent.provider = "custom".into();
    agent.model = "budget-model".into();
    agent.model_selection = None;
    // The custom fixture model does not expose configurable reasoning.
    agent.default_thinking_variant = kanto_contracts::providers::ThinkingVariant::None
        .label()
        .into();
    agent.tail = None;
    agent.prompt = original_fixture::WORKER.into();
    value.set_primary_agent_prompt_text(original_fixture::CUSTOM.into());
    let saved =
        crate::configuration::service::save_verified(&f.resources, &f.caller, value.clone())
            .await
            .unwrap();
    value.revision += 1;
    assert_eq!(saved, value);
    assert_eq!(
        saved.preferences.chat_budget,
        before.preferences.chat_budget
    );
    assert_eq!(&saved.agents[1..], &before.agents[1..]);
    assert_eq!(saved.default_runtime, before.default_runtime);
    id
}

async fn child_with_contention(
    f: &Fixture,
    parent: &str,
    chat: i64,
    agent: &str,
    raise_saved_limits: bool,
) -> String {
    let db = &f.resources.store.database;
    let context = f.context();
    f.eof.store(false, Ordering::SeqCst);
    f.hold.store(true, Ordering::SeqCst);
    let child = crate::runs::children::delegate(
        &context,
        parent,
        chat,
        0,
        crate::runs::children::Delegate::Subagent(agent),
        "An independently prepared bounded child 雪\r\n",
        false,
        false,
        None,
    );
    let inspect = async {
        tokio::time::timeout(std::time::Duration::from_secs(10), f.arrived.notified())
            .await
            .unwrap();
        assert_eq!(
            f.calls.load(Ordering::SeqCst),
            1,
            "the ORIGINAL real provider request began before negative budget probes"
        );
        let children = queries::runs::descendant_agent_runs(db, parent)
            .await
            .unwrap();
        assert_eq!(children.len(), 1);
        let id = children[0].clone();
        let (_, captured, _, root, depth) = crate::runs::service::load_execution(db, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(root, parent);
        assert_eq!(depth, 1);
        assert_eq!(captured.agent_id(), Some(agent));
        assert_eq!(captured.bot_id(), None);
        assert_eq!(captured.preferred_account_id(), Some("budget-account"));
        assert_eq!(
            captured
                .configuration
                .as_ref()
                .unwrap()
                .agents
                .iter()
                .find(|v| v.id == agent)
                .unwrap()
                .prompt
                .as_bytes(),
            original_fixture::WORKER.as_bytes()
        );
        assert_eq!(
            captured
                .configuration
                .as_ref()
                .unwrap()
                .primary_agent_prompt_text()
                .as_bytes(),
            original_fixture::CUSTOM.as_bytes()
        );
        assert_eq!(
            captured.instructions.as_deref().unwrap().as_bytes(),
            original_fixture::worker_instructions(&[
                original_fixture::CUSTOM,
                original_fixture::WORKER
            ])
            .as_bytes()
        );
        assert!(captured
            .memory_settings
            .as_ref()
            .is_none_or(|v| !v.settings.layers.agent));
        assert_eq!(
            lifecycle::status(db, &id).await.unwrap(),
            Some(kanto_contracts::runs::RunLifecycleState::Running)
        );
        let now = crate::storage::unix_timestamp().unwrap() as i64;
        let (tool, hook) = tokio::join!(
            crate::tasks::limits::try_reserve_tool(db, &id),
            queries::tasks::reserve_budget(db, parent, 1, false, now)
        );
        assert_eq!(
            usize::from(tool.is_ok()) + usize::from(hook.unwrap()),
            1,
            "the same accepted owner has one aggregate tool/hook slot"
        );
        // Exercise the remaining shared model reservation while the child's
        // first actual attempt is held. No synthetic run/ledger is inserted.
        crate::tasks::limits::try_reserve_model(db, parent)
            .await
            .unwrap();
        assert!(
            queries::providers::inference::model_budget_current(db, &id, now)
                .await
                .unwrap()
        );
        if raise_saved_limits {
            f.save(OrdinaryChatBudget {
                model_attempts: 99,
                tool_calls: 99,
                elapsed_seconds: 60,
            })
            .await;
        }
        assert!(
            crate::tasks::limits::try_reserve_model(db, &id)
                .await
                .is_err(),
            "new Settings cannot regrant accepted counters"
        );
        // budget_eligible revalidates an ALREADY reserved hook (inclusive at
        // the ceiling); it is not permission to debit another effect. Attempt
        // the actual conditional NEW hook reservation on the SAME owner.
        assert!(!queries::tasks::reserve_budget(db, &id, 1, false, now)
            .await
            .unwrap());
        assert_eq!(
            lifecycle::status(db, parent).await.unwrap(),
            Some(kanto_contracts::runs::RunLifecycleState::Running),
            "a rejected competing reservation cannot cancel the original held effect"
        );
        assert_eq!(
            lifecycle::status(db, &id).await.unwrap(),
            Some(kanto_contracts::runs::RunLifecycleState::Running)
        );
        assert!(
            queries::providers::inference::model_budget_current(db, &id, now)
                .await
                .unwrap()
        );
        f.release.notify_one();
        id
    };
    let (answer, id) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(child, inspect)
    })
    .await
    .unwrap();
    let answer = answer.unwrap();
    assert_eq!(answer.output, "bounded answer 雪\r\n");
    assert_eq!(answer.run_id, id);
    assert_eq!(
        lifecycle::status(db, &id).await.unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Completed)
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    id
}

#[tokio::test]
async fn accepted_task_and_real_child_hooks_use_one_task_counter_owner_before_new_egress() {
    let f = fixture().await;
    let db = &f.resources.store.database;
    let agent = worker(&f).await;
    assert!(crate::configuration::service::load(db, &f.owner)
        .await
        .unwrap()
        .preferences
        .chat_budget
        .is_none());
    let context = f.context();
    let input = kanto_contracts::tasks::SubmitTask {
        operation_id: "task-shared-original".into(),
        request: intent(0),
        acceptance_criteria: vec!["Inspect the accepted counter owner.".into()],
        limits: kanto_contracts::tasks::TaskLimits {
            model_attempts: 2,
            tool_calls: 1,
            parallel_workers: 1,
            elapsed_seconds: 60,
        },
    };
    let task = admission::admit_task(&context, &f.owner, &input)
        .await
        .unwrap();
    assert_eq!(
        admission::admit_task(&context, &f.owner, &input)
            .await
            .unwrap(),
        task
    );
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        0,
        "task acceptance precedes provider effects"
    );
    assert!(lifecycle::mark_running(db, &task.run_id).await.unwrap());
    child_with_contention(&f, &task.run_id, task.chat_id, &agent, false).await;
    let view = crate::tasks::inspect(db, &f.owner, task.task_id)
        .await
        .unwrap();
    assert_eq!((view.model_attempts_used, view.tool_calls_used), (2, 1));
    assert!(crate::tasks::limits::reserve_model(db, &task.run_id)
        .await
        .is_err());
    assert!(crate::configuration::service::load(db, &f.owner)
        .await
        .unwrap()
        .preferences
        .chat_budget
        .is_none());
    f.close().await;
}

#[tokio::test]
async fn ordinary_root_and_real_child_hooks_share_saved_limits_without_recovery_regrant() {
    let f = fixture().await;
    let db = &f.resources.store.database;
    f.save(OrdinaryChatBudget {
        model_attempts: 2,
        tool_calls: 1,
        elapsed_seconds: 60,
    })
    .await;
    let agent = worker(&f).await;
    let chat = f.resources.store.create_chat("tree").await.unwrap();
    queue_saved_chat_fixture(&f.context(), intent(chat), "tree-root")
        .await
        .unwrap();
    assert!(lifecycle::mark_running(db, "tree-root").await.unwrap());
    let (_, frozen, _, _, _) = crate::runs::service::load_execution(db, "tree-root")
        .await
        .unwrap()
        .unwrap();
    child_with_contention(&f, "tree-root", chat, &agent, true).await;
    assert_eq!(
        crate::runs::service::load_execution(db, "tree-root")
            .await
            .unwrap()
            .unwrap()
            .1
            .encode_snapshot()
            .unwrap(),
        frozen.encode_snapshot().unwrap(),
        "running Settings edits cannot rewrite accepted provenance"
    );
    assert!(crate::tasks::limits::reserve_model(db, "tree-root")
        .await
        .is_err());
    f.close().await;
}
