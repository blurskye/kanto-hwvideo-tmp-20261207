use super::*;
use crate::storage::db::{
    queries::runs as repo,
    test_support::{self, Fixture},
    Database,
};

const CHILD_SNAPSHOT: &str =
    r#"{"chat_id":1,"prompt":"child fixture","execution_principal":"owner","agent_id":"agent"}"#;

#[test]
fn subagent_recursion_limit_is_finite() {
    assert!(MAX_SUBAGENT_DEPTH > 0);
    assert_eq!(child_run_depth(0).unwrap(), 1);
    assert_eq!(
        child_run_depth(MAX_SUBAGENT_DEPTH - 1).unwrap(),
        MAX_SUBAGENT_DEPTH
    );
    for depth in [MAX_SUBAGENT_DEPTH, -1, i64::MAX] {
        assert!(child_run_depth(depth).is_err());
    }
}

struct Child {
    fixture: Fixture,
    credential_store: crate::credentials::store::CredentialStore,
    credentials: crate::credentials::CredentialCustody,
    handles: crate::resources::RuntimeHandles,
    request: AdmittedRunRequest,
}

impl Child {
    async fn new(state: lifecycle::ActiveStatus, text: &str) -> Self {
        let fixture = Fixture::sqlite().await;
        let database = &fixture.database;
        test_support::seed_user(database, "owner").await;
        repo::submissions::fixture::insert_agent_run(database, "parent-run", 1, CHILD_SNAPSHOT)
            .await
            .unwrap();
        lifecycle::mark_running(database, "parent-run")
            .await
            .unwrap();
        repo::submissions::fixture::insert_agent_run_with_parent(
            database,
            "child-run",
            1,
            CHILD_SNAPSHOT,
            Some("parent-run"),
            "parent-run",
            1,
        )
        .await
        .unwrap();
        lifecycle::update_status(database, "child-run", state, None)
            .await
            .unwrap();
        events::append_event(
            database,
            "child-run",
            &AgentEvent::ThinkingDelta { text: text.into() },
        )
        .await
        .unwrap();
        let credential_store =
            crate::credentials::store::CredentialStore::open_in(&fixture.root).unwrap();
        let credentials = crate::credentials::CredentialCustody::new(
            credential_store.clone(),
            Default::default(),
        );
        let blobs = crate::attachments::blob_store::BlobStore::from_effective_config(
            &fixture.root,
            &credential_store,
        )
        .unwrap();
        Self {
            fixture,
            credential_store,
            credentials,
            handles: crate::resources::RuntimeHandles::new(blobs),
            request: AdmittedRunRequest::decode_stored_snapshot(CHILD_SNAPSHOT).unwrap(),
        }
    }

    fn database(&self) -> &Database {
        &self.fixture.database
    }

    fn context(&self) -> RunContext<'_> {
        RunContext::new(
            self.database(),
            &self.fixture.root,
            &self.credential_store,
            &self.credentials,
            self.handles.clone(),
        )
    }

    async fn run(&self) -> anyhow::Result<String> {
        let context = self.context();
        let registration = claim_child(&context, "child-run")?
            .ok_or_else(|| anyhow::Error::new(coordinator::RunOwnedElsewhere))?;
        run_worker(
            &context,
            registration,
            "child-run",
            "parent-run",
            1,
            &self.request,
        )
        .await
    }

    async fn recover(&self) -> anyhow::Result<()> {
        recover_child(
            &self.context(),
            "child-run",
            "Worker stopped; work was not replayed.",
        )
        .await
    }

    async fn events(&self, run: &str) -> Vec<AgentEvent> {
        events::events_after(self.database(), run, 0)
            .await
            .unwrap()
            .into_iter()
            .map(|(_, event)| event)
            .collect()
    }

    async fn rows(&self) -> Vec<String> {
        sqlx::query_scalar(
            "select content from messages where chat_id=1 and role='thinking' order by id",
        )
        .fetch_all(self.database().sqlite_pool().unwrap())
        .await
        .unwrap()
    }

    async fn status(&self) -> RunLifecycleState {
        lifecycle::status(self.database(), "child-run")
            .await
            .unwrap()
            .unwrap()
    }

    async fn reports(&self) -> Vec<AgentEvent> {
        self.events("parent-run").await.into_iter().filter(|event|
            matches!(event, AgentEvent::ChildRunCompleted { run_id, .. } if run_id == "child-run")
        ).collect()
    }

    async fn assert_finished(&self, state: RunLifecycleState, text: &str) {
        assert_eq!(self.status().await, state);
        assert_eq!(self.rows().await, vec![text]);
        let events = self.events("child-run").await;
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, AgentEvent::ThinkingCompleted))
                .count(),
            1
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::RunStarted { .. })),
            "no replay: {events:?}"
        );
        assert!(matches!(
            &self.reports().await[..],
            [AgentEvent::ChildRunCompleted { ok: false, .. }]
        ));
    }

    async fn reject_text(&self) {
        test_support::execute(self.database(), "create trigger fixture_reject_text before insert on agent_run_events when new.event_json like '%thinking_completed%' begin select raise(abort,'fixture text save fault'); end").await.unwrap();
    }

    async fn allow_text(&self) {
        test_support::execute(self.database(), "drop trigger fixture_reject_text")
            .await
            .unwrap();
    }
}

#[test]
fn refused_child_start_never_replays_a_terminal_or_cancelling_child() {
    assert!(refused_child_start(Some(RunLifecycleState::Cancelling)).is::<RunCancelled>());
    assert!(refused_child_start(Some(RunLifecycleState::Completed))
        .is::<coordinator::RunOwnedElsewhere>());
    assert!(refused_child_start(None)
        .to_string()
        .contains("disappeared"));
}

#[tokio::test]
async fn cancellation_retries_received_text_before_finishing() {
    let child = Child::new(lifecycle::ActiveStatus::Cancelling, " \nCHILD-CANCEL\t").await;
    let before = child.events("child-run").await;
    child.reject_text().await;
    let error = child.run().await.unwrap_err();
    assert!(format!("{error:#}").contains("fixture text save fault"));
    assert_eq!(child.status().await, RunLifecycleState::Cancelling);
    assert!(child.rows().await.is_empty());
    let events = child.events("child-run").await;
    assert_eq!(&events[..before.len()], before.as_slice());
    assert!(!events.iter().any(|event| matches!(
        event,
        AgentEvent::ThinkingCompleted | AgentEvent::RunStarted { .. }
    )));
    assert!(child.reports().await.is_empty());
    child.allow_text().await;
    child.recover().await.unwrap();
    child
        .assert_finished(RunLifecycleState::Cancelled, " \nCHILD-CANCEL\t")
        .await;
    let recovered = child.events("child-run").await;
    child.recover().await.unwrap();
    assert_eq!(child.events("child-run").await, recovered);
    assert!(
        coordinator::try_acquire_run_owner(&child.fixture.root, "child-run")
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_live_owner_prevents_execution_and_recovery_from_changing_the_worker() {
    for recovery in [false, true] {
        let state = if recovery {
            lifecycle::ActiveStatus::Running
        } else {
            lifecycle::ActiveStatus::Cancelling
        };
        let child = Child::new(state, "OWNER-HELD").await;
        let owner = coordinator::try_acquire_run_owner(&child.fixture.root, "child-run")
            .unwrap()
            .unwrap();
        let before = child.events("child-run").await;
        if recovery {
            child.recover().await.unwrap();
        } else {
            assert!(child
                .run()
                .await
                .unwrap_err()
                .is::<coordinator::RunOwnedElsewhere>());
        }
        assert_eq!(child.status().await, state.state());
        assert!(child.rows().await.is_empty());
        assert_eq!(child.events("child-run").await, before);
        assert!(child.reports().await.is_empty());
        drop(owner);
        if recovery {
            child.reject_text().await;
            let error = child.recover().await.unwrap_err();
            assert!(format!("{error:#}").contains("fixture text save fault"));
            assert_eq!(child.status().await, RunLifecycleState::Running);
            assert!(child.rows().await.is_empty());
            child.allow_text().await;
            child.recover().await.unwrap();
            child
                .assert_finished(RunLifecycleState::Interrupted, "OWNER-HELD")
                .await;
        } else {
            assert!(child.run().await.unwrap_err().is::<RunCancelled>());
            child
                .assert_finished(RunLifecycleState::Cancelled, "OWNER-HELD")
                .await;
        }
    }
}

#[tokio::test]
async fn cancellation_finishes_while_provider_cleanup_is_running() {
    let child = Child::new(lifecycle::ActiveStatus::Cancelling, "CLEANUP-HELD").await;
    let release = Arc::new(tokio::sync::Notify::new());
    let parked = Arc::clone(&release);
    let cleanup = child
        .handles
        .lifecycle
        .spawn(
            crate::resources::OwnedWork::ProviderStream,
            Some("child-run".into()),
            async move { parked.notified().await },
        )
        .unwrap();
    assert!(child.run().await.unwrap_err().is::<RunCancelled>());
    assert!(child.handles.lifecycle.owns_provider_stream("child-run"));
    child
        .assert_finished(RunLifecycleState::Cancelled, "CLEANUP-HELD")
        .await;
    release.notify_one();
    cleanup.await.unwrap();
}

#[tokio::test]
async fn report_failure_rolls_back_the_terminal_write_and_retry_reports_once() {
    let child = Child::new(lifecycle::ActiveStatus::Cancelling, "OWED-REPORT").await;
    test_support::execute(child.database(), "create trigger fixture_reject_child_report before insert on agent_run_events when new.event_json like '%child_run_completed%' begin select raise(abort,'fixture child report fault'); end").await.unwrap();
    let error = child.run().await.unwrap_err();
    assert!(format!("{error:#}").contains("fixture child report fault"));
    assert_eq!(child.status().await, RunLifecycleState::Cancelling);
    assert!(!child
        .events("child-run")
        .await
        .iter()
        .any(|event| matches!(event, AgentEvent::RunCancelled { .. } | AgentEvent::Done)));
    assert!(child.reports().await.is_empty());
    test_support::execute(child.database(), "drop trigger fixture_reject_child_report")
        .await
        .unwrap();
    assert!(child.run().await.unwrap_err().is::<RunCancelled>());
    child
        .assert_finished(RunLifecycleState::Cancelled, "OWED-REPORT")
        .await;
    child.recover().await.unwrap();
    assert_eq!(child.reports().await.len(), 1);
}

#[tokio::test]
async fn an_orphan_is_interrupted_once_under_the_dispatchers_lock() {
    let child = Child::new(lifecycle::ActiveStatus::Running, "ORPHAN-CHILD").await;
    for expected in [true, false] {
        let owner = coordinator::try_acquire_run_owner(&child.fixture.root, "child-run")
            .unwrap()
            .unwrap();
        assert_eq!(
            settle_orphaned_child_report(
                &child.context(),
                "child-run",
                owner,
                "Parent worker is gone."
            )
            .await
            .unwrap(),
            expected
        );
        child
            .assert_finished(RunLifecycleState::Interrupted, "ORPHAN-CHILD")
            .await;
    }
}

#[tokio::test]
async fn a_previously_started_worker_is_interrupted_without_replay() {
    let child = Child::new(lifecycle::ActiveStatus::Running, "RUNNING-OWNER-LOST").await;
    let error = child.run().await.unwrap_err();
    assert!(format!("{error:#}").contains("was not replayed"));
    child
        .assert_finished(RunLifecycleState::Interrupted, "RUNNING-OWNER-LOST")
        .await;
}
