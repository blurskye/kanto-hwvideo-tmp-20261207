//! Existing queued/recovery/current-effect path, real issued devices and genuine
//! accepted child work; no reconstructed resources or ledger grants.
#[path = "../../admission/delegated_connectors/tests/positive_fixture.rs"]
mod positive_fixture;
use crate::{
    identity::caller::AuthenticatedCaller,
    runs::{admission, coordinator, lifecycle, service},
    storage::db::queries,
};
use kanto_contracts::runs::{AgentEvent, RunLifecycleState};
use positive_fixture::{fixture, intent, task};
use std::{sync::atomic::Ordering, time::Duration};

#[tokio::test]
async fn original_device_aba_and_reauthentication_do_not_revive_queued_effects() {
    let f = fixture().await;
    f.positive().await;
    let database = &f.resources.store.database;
    let now = crate::storage::unix_timestamp().unwrap() as i64;
    let device = "dev_AAAAAAAAAAAAAAAAAAAAAA";
    let endpoint = "a".repeat(64);
    let machines = f.resources.store.machines();
    machines
        .create_pairing_invitation(
            &f.caller,
            "invite_AAAAAAAAAAAAAAAAAAAAAA",
            &crate::machines::secret_hash(&[1; 32]),
            now + 60,
            now,
        )
        .await
        .unwrap();
    machines
        .pair_device(
            "invite_AAAAAAAAAAAAAAAAAAAAAA",
            &[1; 32],
            &endpoint,
            device,
            "Owned fixture phone",
            &[3; 32],
            now,
        )
        .await
        .unwrap();
    let authority = machines
        .authenticate_device_authority(&endpoint, device, &[3; 32], now)
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_device(f.resources.clone(), authority.clone())
        .await
        .unwrap();
    let context = f
        .resources
        .run_context()
        .with_authenticated_admission(caller.clone());
    let accepted = crate::configuration::queue_saved_chat_fixture(
        &context,
        intent(),
        "original-device-queued",
    )
    .await
    .unwrap();
    service::require_current_authority(database, &accepted.run_id)
        .await
        .unwrap();
    queries::machines::fixture_device_enabled(database, device, false).await;
    queries::machines::fixture_device_enabled(database, device, true).await;
    authority.revalidate().await.unwrap();
    assert!(caller.verify().await.is_err());
    let fresh_authority = machines
        .authenticate_device_authority(&endpoint, device, &[3; 32], now)
        .await
        .unwrap();
    let fresh = AuthenticatedCaller::from_device(f.resources.clone(), fresh_authority)
        .await
        .unwrap();
    fresh.verify().await.unwrap();
    let recovered = service::load_recovered_execution(database, &accepted.run_id)
        .await
        .unwrap()
        .unwrap();
    let denial = recovered.denial.unwrap();
    assert!(denial.contains("revoked"), "{denial}");
    let observer = f
        .resources
        .run_context()
        .with_authenticated_admission(fresh);
    coordinator::ensure_run_started(&observer, &accepted.run_id)
        .await
        .unwrap();
    assert!(
        service::require_current_authority(database, &accepted.run_id)
            .await
            .is_err()
    );
    assert!(f
        .resources
        .shutdown_owned_work(Duration::from_secs(3))
        .await
        .clean());
    assert_eq!(
        lifecycle::status(database, &accepted.run_id).await.unwrap(),
        Some(RunLifecycleState::Failed)
    );
    let events = crate::runs::events::events_after(database, &accepted.run_id, 0)
        .await
        .unwrap();
    assert!(events.iter().any(|(_, event)| matches!(
        event, AgentEvent::RunFailed { message, .. } if message.as_str() == denial
    )));
    assert!(!events
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::RunStarted { .. })));
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}

#[tokio::test]
async fn actual_accepted_child_inherits_original_root_not_fresh_parent_persona_or_login() {
    let f = fixture().await;
    positive_fixture::assert_catalog(&f.context(), "original-model", "original-account").await;
    f.positive().await;
    let database = &f.resources.store.database;
    let mut value = crate::configuration::service::load(database, f.caller.principal())
        .await
        .unwrap();
    value.preferences.subagents_enabled = true;
    value.set_primary_agent_prompt_text(positive_fixture::CUSTOM.into());
    let worker = &mut value.agents[0];
    let agent = worker.id.clone();
    worker.is_subagent = true;
    worker.provider = "custom".into();
    worker.model = "original-model".into();
    worker.model_selection = None;
    worker.default_thinking_variant = "Default".into();
    worker.tail = None;
    worker.prompt = positive_fixture::WORKER.into();
    crate::configuration::service::save_verified(&f.resources, &f.caller, value)
        .await
        .unwrap();
    let context = f.context();
    let accepted = admission::admit_task(
        &context,
        f.caller.principal(),
        &task("accepted-original-child"),
    )
    .await
    .unwrap();
    assert!(lifecycle::mark_running(database, &accepted.run_id)
        .await
        .unwrap());
    let answer = crate::runs::children::delegate(
        &context,
        &accepted.run_id,
        accepted.chat_id,
        0,
        crate::runs::children::Delegate::Subagent(&agent),
        "Own bounded child 雪\r\n",
        false,
        false,
        None,
    )
    .await
    .unwrap();
    assert_eq!(answer.output, "original answer 雪\r\n");
    assert_eq!(f.calls.load(Ordering::SeqCst), 2);
    let children = queries::runs::descendant_agent_runs(database, &accepted.run_id)
        .await
        .unwrap();
    assert_eq!(children.len(), 1);
    let (_, captured, parent, root, depth) = service::load_execution(database, &children[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(parent.as_deref(), Some(accepted.run_id.as_str()));
    assert_eq!((root.as_str(), depth), (accepted.run_id.as_str(), 1));
    assert_eq!(captured.bot_id(), None);
    assert_eq!(
        captured.prompt.as_bytes(),
        "Own bounded child 雪\r\n".as_bytes()
    );
    assert_eq!(
        captured.instructions.as_deref().unwrap().as_bytes(),
        positive_fixture::worker_instructions(&[
            positive_fixture::CUSTOM,
            positive_fixture::WORKER
        ])
        .as_bytes()
    );
    assert_eq!(
        captured
            .configuration
            .as_ref()
            .unwrap()
            .primary_agent_prompt_text()
            .as_bytes(),
        positive_fixture::CUSTOM.as_bytes()
    );
    assert!(captured
        .memory_settings
        .as_ref()
        .is_none_or(|memory| !memory.settings.layers.agent));
    service::require_current_authority(database, &children[0])
        .await
        .unwrap();
    let before = crate::tasks::inspect(database, f.caller.principal(), accepted.task_id)
        .await
        .unwrap();
    f.resources
        .store
        .identity()
        .revoke_session(&f.token)
        .await
        .unwrap();
    let fresh = f.fresh().await;
    let observer = f
        .resources
        .run_context()
        .with_authenticated_admission(fresh.clone());
    assert!(
        service::require_current_authority(database, &accepted.run_id)
            .await
            .is_err()
    );
    assert!(service::require_current_authority(database, &children[0])
        .await
        .is_err());
    assert!(crate::runs::children::delegate(
        &observer,
        &accepted.run_id,
        accepted.chat_id,
        0,
        crate::runs::children::Delegate::Subagent(&agent),
        "Not a new grant",
        false,
        false,
        None,
    )
    .await
    .is_err());
    assert_eq!(
        queries::runs::descendant_agent_runs(database, &accepted.run_id)
            .await
            .unwrap(),
        children
    );
    let after = crate::tasks::inspect(database, fresh.principal(), accepted.task_id)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(after).unwrap(),
        serde_json::to_value(before).unwrap()
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 2);
    f.close().await;
}

#[tokio::test]
async fn runtime_shutdown_refuses_new_task_without_debit_or_independent_execution_owner() {
    let f = fixture().await;
    f.positive().await;
    f.resources.handles.lifecycle.request_stop();
    assert!(admission::admit_task(
        &f.context(),
        f.caller.principal(),
        &task("stopped-original-task")
    )
    .await
    .is_err());
    assert!(queries::tasks::find_submission(
        &f.resources.store.database,
        "owner",
        "stopped-original-task"
    )
    .await
    .unwrap()
    .is_none());
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}
