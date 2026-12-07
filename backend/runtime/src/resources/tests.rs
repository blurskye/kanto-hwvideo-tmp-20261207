use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

fn fixture(root: &std::path::Path) -> RuntimeHandles {
    std::fs::create_dir_all(root).unwrap();
    let blobs = BlobStore::new(root.join("blobs")).unwrap();
    RuntimeHandles::new(blobs)
}

// Two handles sets never share a session pool, run-owner guard, admission
// gate or task registry; a clone shares the owning set for cleanup.
#[tokio::test]
async fn isolated_handles_do_not_share_mutable_resources() {
    let first_root =
        std::env::temp_dir().join(format!("kanto-handles-a-{:032x}", rand::random::<u128>()));
    let second_root =
        std::env::temp_dir().join(format!("kanto-handles-b-{:032x}", rand::random::<u128>()));
    let first = fixture(&first_root);
    let second = fixture(&second_root);
    assert!(!std::sync::Arc::ptr_eq(
        &first.provider_sessions,
        &second.provider_sessions
    ));
    assert!(!std::sync::Arc::ptr_eq(
        &first.provider_operations,
        &second.provider_operations
    ));
    assert!(!std::sync::Arc::ptr_eq(
        &first.running_runs,
        &second.running_runs
    ));
    assert!(!std::sync::Arc::ptr_eq(&first.lifecycle, &second.lifecycle));

    let background = first.clone();
    assert!(std::sync::Arc::ptr_eq(
        &background.running_runs,
        &first.running_runs
    ));
    assert!(std::sync::Arc::ptr_eq(
        &background.provider_operations,
        &first.provider_operations
    ));
    assert!(std::sync::Arc::ptr_eq(
        &background.lifecycle,
        &first.lifecycle
    ));
    tokio::spawn(async move {
        background
            .running_runs
            .lock()
            .unwrap()
            .insert("run-background".into());
    })
    .await
    .unwrap();
    assert!(first
        .running_runs
        .lock()
        .unwrap()
        .contains("run-background"));
    assert!(!second
        .running_runs
        .lock()
        .unwrap()
        .contains("run-background"));

    drop(first);
    drop(second);
    std::fs::remove_dir_all(&first_root).unwrap();
    std::fs::remove_dir_all(&second_root).unwrap();
    assert!(!first_root.exists() && !second_root.exists());
}

// Composition wires one installed credential-operation guard and one
// credential store handle: the request scope, execution and the store cannot
// diverge into competing locks.
#[tokio::test]
async fn installed_resources_share_the_store_operation_guard() {
    let root = std::env::temp_dir().join(format!(
        "kanto-resources-ops-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let resources = RuntimeResources::from_store(store, &root).unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &resources.handles.provider_operations,
        &resources.store.provider_operations
    ));
    // The same real file is witnessed by one handle: the custody owner is
    // the configuration handle, not a second open with its own lock.
    assert!(resources
        .credential_store
        .shares_lock_with(resources.credentials.store()));
    assert!(std::sync::Arc::ptr_eq(
        resources.credentials.operations(),
        &resources.store.provider_operations
    ));
    drop(resources);
    std::fs::remove_dir_all(root).unwrap();
}

// On one shared Tokio executor, shutdown of A closes A's admission gate,
// joins A's cooperative execution, aborts A's uncooperative provider task
// and leaves isolated B fully usable. Repeated shutdown is idempotent.
#[tokio::test(start_paused = true)]
async fn shutdown_quiesces_admission_joins_owned_work_and_spares_an_isolated_runtime() {
    let first_root =
        std::env::temp_dir().join(format!("kanto-shutdown-a-{:032x}", rand::random::<u128>()));
    let second_root =
        std::env::temp_dir().join(format!("kanto-shutdown-b-{:032x}", rand::random::<u128>()));
    let first = fixture(&first_root);
    let second = fixture(&second_root);

    // Admission before shutdown: A owns a held slot and both runtimes
    // admit, then A registers its owned work before the gate closes.
    let held = first
        .lifecycle
        .try_admit()
        .expect("A admits before shutdown");
    assert!(second.lifecycle.try_admit().is_some());

    // A cooperative execution observes the gate before the fixture releases it.
    let (stopped, observed_stop) = tokio::sync::oneshot::channel();
    let (settled, mut settlement) = tokio::sync::oneshot::channel();
    let release = Arc::new(tokio::sync::Notify::new());
    let execution = Arc::clone(&first.lifecycle);
    let release_in_task = Arc::clone(&release);
    let completed = first
        .lifecycle
        .spawn(OwnedWork::Execution, Some("run-a".into()), async move {
            execution.wait_for_stop().await;
            stopped.send(()).unwrap();
            release_in_task.notified().await;
            let _ = settled.send("interrupted");
        })
        .expect("A registers before shutdown");
    // A provider task that ignores the gate must be physically aborted.
    first
        .lifecycle
        .spawn(
            OwnedWork::ProviderStream,
            None,
            std::future::pending::<()>(),
        )
        .expect("A registers before shutdown");
    // B's own execution still completes normally after A stops.
    let (b_done, b_received) = tokio::sync::oneshot::channel();
    second
        .lifecycle
        .spawn(OwnedWork::Execution, Some("run-b".into()), async move {
            let _ = b_done.send("completed");
        })
        .expect("B admits while A stops");

    // A closes: no further admission or registration may follow, while B
    // stays open.
    drop(held);
    let mut shutdown = Box::pin(first.lifecycle.shutdown(Duration::from_secs(5)));
    assert!(
        futures_util::poll!(shutdown.as_mut()).is_pending(),
        "shutdown must wait for the still-registered execution"
    );
    assert!(
        first.lifecycle.try_admit().is_none(),
        "A must not admit after stop"
    );
    assert!(
        first
            .lifecycle
            .spawn(OwnedWork::Effect, None, std::future::ready(()))
            .is_none(),
        "A must not register new work after stop"
    );
    assert!(second.lifecycle.try_admit().is_some(), "B is unaffected");

    tokio::time::timeout(Duration::from_secs(5), observed_stop)
        .await
        .expect("A's execution must observe stop")
        .unwrap();
    release.notify_one();
    let report = shutdown.await;
    completed.await.unwrap();
    assert!(report.admission_quiesced, "A's admission gate must quiesce");
    assert_eq!(report.completed, 1, "the cooperative execution joined");
    assert_eq!(report.executions_aborted, 0);
    assert_eq!(
        report.provider_tasks_aborted, 1,
        "the held provider task was aborted"
    );
    assert_eq!(report.effects_aborted, 0);
    assert!(
        report.forced_stop,
        "the held provider task forced a bounded abort"
    );
    assert_eq!(report.unjoined, 0);
    assert!(!report.lock_poisoned);
    assert!(
        !report.clean(),
        "a forced provider abort drops uncommitted capture state and is not clean: {report:?}"
    );
    assert_eq!(settlement.try_recv(), Ok("interrupted"));
    assert_eq!(first.lifecycle.outstanding(), 0, "A retains no owned task");
    assert!(first.lifecycle.try_admit().is_none(), "A stays closed");

    // Repeating shutdown is a no-op, not a second cleanup or panic.
    let repeated = first.lifecycle.shutdown(Duration::from_millis(50)).await;
    assert!(repeated.admission_quiesced);
    assert_eq!(repeated.completed, 0);
    assert_eq!(repeated.executions_aborted, 0);
    assert_eq!(repeated.unjoined, 0);

    // B completed its own work and still admits new execution.
    assert_eq!(b_received.await, Ok("completed"));
    assert!(second.lifecycle.try_admit().is_some());
    assert_eq!(
        second
            .lifecycle
            .shutdown(Duration::from_millis(50))
            .await
            .completed,
        0
    );

    drop(first);
    drop(second);
    std::fs::remove_dir_all(&first_root).unwrap();
    std::fs::remove_dir_all(&second_root).unwrap();
}

// An execution that ignores the gate must be reported as aborted and
// unfinished work must remain explicit instead of claimed complete.
#[tokio::test]
async fn shutdown_reports_execution_abort_instead_of_claiming_clean() {
    let root = std::env::temp_dir().join(format!(
        "kanto-shutdown-abort-{:032x}",
        rand::random::<u128>()
    ));
    let handles = fixture(&root);
    struct DropMarker(Arc<AtomicBool>);
    impl Drop for DropMarker {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let dropped = Arc::new(AtomicBool::new(false));
    let marker = DropMarker(Arc::clone(&dropped));
    let task = handles
        .lifecycle
        .spawn(OwnedWork::Execution, Some("run-stuck".into()), async move {
            let _marker = marker;
            std::future::pending::<()>().await;
        })
        .expect("runtime admits before shutdown");
    let report = handles.lifecycle.shutdown(Duration::from_millis(50)).await;
    assert!(
        !report.clean(),
        "an aborted execution is not a clean shutdown"
    );
    assert!(report.forced_stop);
    assert_eq!(report.executions_aborted, 1);
    assert_eq!(
        report.completed, 0,
        "an aborted execution is not a cooperative completion"
    );
    assert_eq!(report.unjoined, 0, "abort is delivered and observed");
    assert_eq!(handles.lifecycle.outstanding(), 0);
    assert!(
        task.await.is_err(),
        "the ignored task was aborted, not detached"
    );
    assert!(
        dropped.load(Ordering::SeqCst),
        "abort dropped the ignored task"
    );
    drop(handles);
    std::fs::remove_dir_all(&root).unwrap();
}

// A caller abort before the first poll drops the real owned future and
// retires its registration: cancel is a real drop, never a permanent
// registry entry or an uncounted leftover at bounded shutdown.
#[test]
fn abort_before_first_poll_drops_the_owned_future_and_retires_the_registration() {
    struct DropProbe(Arc<AtomicBool>);
    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let lifecycle = RuntimeLifecycle::new_shared();
        let dropped = Arc::new(AtomicBool::new(false));
        let probe = DropProbe(Arc::clone(&dropped));
        let task = lifecycle
            .spawn(OwnedWork::Effect, None, async move {
                let _probe = probe;
                std::future::pending::<()>().await;
            })
            .expect("runtime admits before shutdown");
        assert_eq!(
            lifecycle.outstanding(),
            1,
            "the task registered before any poll"
        );
        assert!(
            !dropped.load(Ordering::SeqCst),
            "the task has not been polled yet"
        );

        // No yield between spawn and abort: the runtime never polled the
        // task, so only the captured future's own drop can clean up.
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(
            dropped.load(Ordering::SeqCst),
            "cancel dropped the real inner future"
        );
        assert_eq!(
            lifecycle.outstanding(),
            0,
            "the registration retired with its future"
        );

        let report = lifecycle.shutdown(Duration::from_millis(50)).await;
        assert!(report.admission_quiesced);
        assert_eq!(
            report.completed, 0,
            "a cancelled task is not a cooperative completion"
        );
        assert_eq!(report.effects_aborted, 0, "shutdown found no task to abort");
        assert!(
            !report.forced_stop,
            "the bounded stop had no leftover to force"
        );
        assert_eq!(
            report.unjoined, 0,
            "an observed cancel leaves no unjoined cleanup"
        );
        assert!(
            report.clean(),
            "shutdown truth after an observed unpolled cancel: {report:?}"
        );
        assert_eq!(lifecycle.outstanding(), 0);
    });
}

// Tasks that finish before registration must still retire exactly once:
// repeated immediate completions never leave a stale entry or an
// unobserved drop behind, whichever side wins the registration race.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn immediate_completions_retire_without_stale_registrations() {
    let lifecycle = RuntimeLifecycle::new_shared();
    for _ in 0..64 {
        lifecycle
            .spawn(OwnedWork::Effect, None, async {})
            .expect("runtime admits before shutdown");
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while lifecycle.outstanding() != 0 && tokio::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        lifecycle.outstanding(),
        0,
        "every immediate completion retired"
    );
    let report = lifecycle.shutdown(Duration::from_millis(50)).await;
    assert_eq!(report.unjoined, 0);
    assert!(!report.forced_stop);
    assert!(
        report.clean(),
        "all completed effects were observed: {report:?}"
    );
}

// Closing the gate is atomic with task registration: an admission that
// still holds a slot cannot register work once stop was requested, and the
// refused effect never runs. Repeating shutdown stays a no-op.
#[tokio::test]
async fn stop_gate_refuses_registration_atomically_with_admission() {
    let lifecycle = RuntimeLifecycle::new_shared();
    let admission = lifecycle.try_admit().expect("runtime admits before stop");
    lifecycle.request_stop();
    assert!(
        lifecycle.try_admit().is_none(),
        "no new admission after stop"
    );

    let ran = Arc::new(AtomicBool::new(false));
    let ran_in_task = Arc::clone(&ran);
    let refused = lifecycle.spawn(OwnedWork::Effect, None, async move {
        ran_in_task.store(true, Ordering::SeqCst);
    });
    assert!(
        refused.is_none(),
        "a stopped runtime must refuse a new effect"
    );
    drop(admission);

    let report = lifecycle.shutdown(Duration::from_millis(20)).await;
    assert!(report.admission_quiesced);
    assert!(
        !report.forced_stop,
        "refusal before any effect is not an abort"
    );
    assert_eq!(report.completed, 0);
    assert_eq!(report.unjoined, 0);
    assert!(!ran.load(Ordering::SeqCst), "the refused effect never ran");
    assert!(
        report.clean(),
        "refusal with no owned effect is clean: {report:?}"
    );

    let repeated = lifecycle.shutdown(Duration::from_millis(20)).await;
    assert!(repeated.admission_quiesced);
    assert_eq!(repeated.completed, 0);
    assert_eq!(repeated.unjoined, 0);
    assert!(repeated.clean());
}

// The first stop captures the cooperative-completion boundary under the
// same lock that freezes registration, before any waiter is woken. A task
// that retires because of that stop is therefore counted even when it
// finishes before `shutdown` is called; a repeated shutdown reports only
// completions observed after its previous report.
#[tokio::test]
async fn first_stop_accounts_completions_that_retire_before_shutdown_starts() {
    let lifecycle = RuntimeLifecycle::new_shared();
    let (release, wait) = tokio::sync::oneshot::channel::<()>();
    let task = lifecycle
        .spawn(OwnedWork::Effect, None, async move {
            let _ = wait.await;
        })
        .expect("runtime admits before stop");
    // Close the gate first, then let the registered task complete. Its
    // retirement happens after the boundary the stop captured, even though
    // it is observed before shutdown samples anything.
    lifecycle.request_stop();
    release.send(()).expect("the task is still waiting");
    task.await.expect("the admitted effect completes");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while lifecycle.outstanding() != 0 && tokio::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert_eq!(lifecycle.outstanding(), 0);

    let report = lifecycle.shutdown(Duration::from_millis(50)).await;
    assert_eq!(
        report.completed, 1,
        "the completion after the first stop is accounted exactly once: {report:?}"
    );
    assert_eq!(report.unjoined, 0);
    assert!(!report.forced_stop);
    assert!(report.clean(), "the task stopped cooperatively: {report:?}");

    let repeated = lifecycle.shutdown(Duration::from_millis(50)).await;
    assert_eq!(
        repeated.completed, 0,
        "a repeated shutdown never double-reports the earlier completion"
    );
    assert!(repeated.clean());
}

#[tokio::test]
async fn forced_shutdown_joins_git_merge_without_aborting_it() {
    let lifecycle = RuntimeLifecycle::new_shared();
    let (release, wait) = tokio::sync::oneshot::channel();
    let merge = lifecycle
        .spawn(
            OwnedWork::GitMerge,
            None,
            async move { wait.await.unwrap() },
        )
        .unwrap();
    let other = lifecycle
        .spawn(OwnedWork::Effect, None, std::future::pending::<()>())
        .unwrap();

    let owner = lifecycle.clone();
    let shutdown = tokio::spawn(async move { owner.shutdown(Duration::ZERO).await });
    assert!(other.await.unwrap_err().is_cancelled());
    assert!(!shutdown.is_finished());
    release.send(()).unwrap();
    merge.await.unwrap();
    let report = shutdown.await.unwrap();
    assert_eq!(report.effects_aborted, 1);
    assert_eq!(report.completed, 1);
    assert_eq!(report.unjoined, 0);
}

// A task that does not reach an await point during the abort window keeps
// its registration and is reported as unjoined/uncertain, never as a
// completed join. Once it yields, cleanup is observed and the entry clears.
struct ReleaseFlag(Arc<AtomicBool>);
impl Drop for ReleaseFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn shutdown_reports_unjoined_and_never_claims_clean_when_abort_is_unobserved() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let lifecycle = RuntimeLifecycle::new_shared();
        let started = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let release_guard = ReleaseFlag(release.clone());
        let started_in_task = Arc::clone(&started);
        let release_in_task = Arc::clone(&release);
        let task = lifecycle
            .spawn(OwnedWork::Effect, None, async move {
                started_in_task.store(true, Ordering::SeqCst);
                while !release_in_task.load(Ordering::SeqCst) {
                    std::hint::spin_loop();
                }
            })
            .expect("runtime admits before shutdown");
        tokio::time::timeout(Duration::from_secs(2), async {
            while !started.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("spinning worker must start");

        let report = lifecycle.shutdown(Duration::from_millis(50)).await;
        let outstanding_before_release = lifecycle.outstanding();
        drop(release_guard);
        let _ = task.await;
        assert!(report.admission_quiesced);
        assert!(report.forced_stop);
        assert_eq!(report.effects_aborted, 1);
        assert_eq!(report.completed, 0);
        assert_eq!(
            report.unjoined, 1,
            "unobserved abort cleanup is never claimed joined"
        );
        assert!(!report.clean(), "unjoined cleanup is uncertain: {report:?}");
        assert_eq!(outstanding_before_release, 1);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while lifecycle.outstanding() != 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            lifecycle.outstanding(),
            0,
            "drop cleanup clears the registration"
        );
    });
}

// A poisoned admission lock must recover the real gate state, close it,
// and report the poison instead of silently claiming a clean drain.
#[tokio::test]
async fn poisoned_gate_is_recovered_reported_and_never_clean() {
    let lifecycle = RuntimeLifecycle::new_shared();
    let guard = lifecycle
        .admission
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _held = guard;
        panic!("fixture poisons the admission lock");
    }));
    assert!(lifecycle.admission.is_poisoned());

    lifecycle.request_stop();
    assert!(lifecycle.is_stopping(), "the recovered gate still closes");
    assert!(lifecycle.try_admit().is_none());
    let report = lifecycle.shutdown(Duration::from_millis(20)).await;
    assert!(
        report.admission_quiesced,
        "real admitted count is recovered, not defaulted"
    );
    assert!(report.lock_poisoned);
    assert!(
        !report.clean(),
        "poisoned state must never report clean: {report:?}"
    );
    assert!(lifecycle
        .spawn(OwnedWork::Execution, None, std::future::pending::<()>())
        .is_none());
}

// A poisoned registry still exposes its real contents, and shutdown joins
// the task it was actually tracking while reporting the poison.
#[tokio::test]
async fn poisoned_task_registry_still_reports_and_joins_real_tasks() {
    let lifecycle = RuntimeLifecycle::new_shared();
    let task = lifecycle
        .spawn(
            OwnedWork::Execution,
            Some("poisoned-run".into()),
            std::future::pending::<()>(),
        )
        .expect("runtime admits before stop");
    let guard = lifecycle
        .registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _held = guard;
        panic!("fixture poisons the task registry");
    }));
    assert!(lifecycle.registry.is_poisoned());
    assert_eq!(
        lifecycle.outstanding(),
        1,
        "poisoned registry reports its real contents"
    );

    let report = lifecycle.shutdown(Duration::from_millis(50)).await;
    assert!(report.lock_poisoned);
    assert_eq!(report.executions_aborted, 1);
    assert_eq!(report.completed, 0);
    assert_eq!(
        report.unjoined, 0,
        "the tracked task was actually aborted and joined"
    );
    assert!(
        !report.clean(),
        "poisoned registry is uncertain even when the task joins"
    );
    assert!(task.await.is_err());
}

// A real held TCP stream owned by a provider-stream registration is
// physically closed by the bounded abort; the loopback peer observes EOF.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_aborts_a_held_loopback_stream_and_closes_the_connection() {
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (accepted, wait_accepted) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let _ = accepted.send(());
        let mut byte = [0u8; 1];
        matches!(socket.read(&mut byte).await, Ok(0))
    });
    let lifecycle = RuntimeLifecycle::new_shared();
    let task = lifecycle
        .spawn(OwnedWork::ProviderStream, None, async move {
            let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
            let mut byte = [0u8; 1];
            let _ = socket.read(&mut byte).await;
        })
        .expect("runtime admits before shutdown");
    wait_accepted.await.unwrap();

    let report = lifecycle.shutdown(Duration::from_millis(50)).await;
    assert!(report.admission_quiesced);
    assert!(report.forced_stop);
    assert_eq!(report.provider_tasks_aborted, 1);
    assert_eq!(report.unjoined, 0);
    assert!(task.await.is_err(), "the held stream task was aborted");
    assert!(
        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .expect("loopback peer must observe close")
            .unwrap(),
        "aborting the owned provider task must close the physical loopback connection"
    );
}

struct TemporaryRoot(std::path::PathBuf);
impl std::ops::Deref for TemporaryRoot {
    type Target = std::path::PathBuf;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl AsRef<std::path::Path> for TemporaryRoot {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TemporaryRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temporary_root(name: &str) -> TemporaryRoot {
    let root = std::env::temp_dir().join(format!(
        "kanto-resources-{name}-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::create_dir_all(&root).unwrap();
    TemporaryRoot(root)
}

#[test]
fn temporary_roots_are_removed_on_success_and_unwind() {
    for panic in [false, true] {
        let root = temporary_root("drop");
        let path = root.0.clone();
        let result = std::panic::catch_unwind(move || {
            let _owned = root;
            if panic {
                panic!("fixture failure");
            }
        });
        assert_eq!(result.is_err(), panic);
        assert!(!path.exists());
    }
}

// Startup reads environment overrides before composing storage. Keep those
// tests in children rather than changing the parallel test process's environment.
const STARTUP_STORAGE_OVERRIDES: [&str; 3] = [
    "KANTO_DATABASE_URL",
    "KANTO_STORAGE_PATH",
    "KANTO_STORAGE_KIND",
];
const NAMED_SECRET_STARTUP_CASE: &str =
    "exclusive_startup_drains_named_secret_orphans_and_preserves_active_values";
const NAMED_SECRET_STARTUP_FINISHED: &str = "isolated named secret startup finished";

fn isolated_startup_test(name: &str) -> bool {
    let full_name = format!("resources::tests::{name}");
    if std::env::var("KANTO_STARTUP_TEST").as_deref() == Ok(full_name.as_str())
        && STARTUP_STORAGE_OVERRIDES
            .iter()
            .all(|key| std::env::var_os(key).is_none())
    {
        return false;
    }
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", &full_name, "--nocapture"])
        .env("KANTO_STARTUP_TEST", &full_name);
    for key in STARTUP_STORAGE_OVERRIDES {
        child.env_remove(key);
    }
    let status = child.status().unwrap();
    assert!(status.success(), "isolated startup test failed: {name}");
    true
}

#[tokio::test]
async fn startup_preserves_invalid_legacy_provider_usage() {
    if isolated_startup_test("startup_preserves_invalid_legacy_provider_usage") {
        return;
    }
    let root = temporary_root("legacy-provider-snapshots");
    let resources = RuntimeResources::open(&root).await.unwrap();
    let pool = resources.store.database.sqlite_pool().unwrap();
    sqlx::query("insert into provider_remote_usage(provider_id,account_id,usage_json,cached_at) values('openrouter','legacy','invalid usage JSON',7)")
        .execute(pool).await.unwrap();
    // Force app metadata to run its seed path as well as ordinary startup.
    sqlx::query("delete from canonical_schema_migrations where version=3")
        .execute(pool)
        .await
        .unwrap();
    pool.close().await;
    drop(resources);

    let restarted = RuntimeResources::open(&root).await.unwrap();
    let pool = restarted.store.database.sqlite_pool().unwrap();
    let usage: String = sqlx::query_scalar(
        "select usage_json from provider_remote_usage where provider_id='openrouter'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(usage, "invalid usage JSON");
    pool.close().await;
    drop(restarted);
}

#[test]
fn startup_fixtures_leave_inherited_sentinel_stores_unchanged() {
    let root = temporary_root("startup-sentinels");
    let database = root.join("sentinel.sqlite3");
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "create table sentinel(value text); insert into sentinel values('untouched');",
        )
        .unwrap();
    drop(connection);
    let blobs = root.join("sentinel-blobs");
    std::fs::create_dir(&blobs).unwrap();
    std::fs::write(blobs.join("sentinel"), "untouched").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&blobs, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let case = format!("resources::tests::{NAMED_SECRET_STARTUP_CASE}");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &case, "--nocapture"])
        .env("KANTO_STARTUP_TEST", &case)
        .env(
            "KANTO_DATABASE_URL",
            format!("sqlite://{}", database.display()),
        )
        .env("KANTO_STORAGE_PATH", &blobs)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(NAMED_SECRET_STARTUP_FINISHED),
        "the isolated startup case must finish: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let connection = rusqlite::Connection::open(&database).unwrap();
    let tables: i64 = connection
        .query_row(
            "select count(*) from sqlite_master where type='table'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1);
    assert_eq!(
        std::fs::read_to_string(blobs.join("sentinel")).unwrap(),
        "untouched"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&blobs).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
    drop(connection);
}

#[tokio::test]
async fn exclusive_startup_drains_named_secret_orphans_and_preserves_active_values() {
    if isolated_startup_test(NAMED_SECRET_STARTUP_CASE) {
        return;
    }
    use crate::credentials::named::NamedSecrets;
    use crate::storage::db::queries::credentials::named as queries;
    use kanto_contracts::secrets::*;
    let root = temporary_root("named-startup");
    let opened = RuntimeResources::open(&root).await.unwrap();
    crate::storage::db::test_support::seed_user(&opened.store.database, "owner").await;
    let secrets = NamedSecrets::new(opened.store.database.clone(), opened.credentials.clone());
    let saved = secrets
        .save(
            &crate::identity::Principal::verified("owner".into(), "admin".into()),
            SaveSecretRequest {
                id: "active".into(),
                expected_revision: None,
                definition: SecretDefinition {
                    owner: kanto_contracts::secrets::SecretOwner::You,
                    metadata: None,
                    name: "Active".into(),
                    expires_at: None,
                    consumers: vec![SecretConsumer {
                        kind: SecretConsumerKind::HookEnvironment,
                        id: "hook".into(),
                        slot: "TOKEN".into(),
                    }],
                },
                replacement: Some(SecretInput::new("keep-me".into())),
            },
            1,
        )
        .await
        .unwrap();
    let mut tx = opened.store.database.write_transaction().await.unwrap();
    for index in 0..205 {
        let key = format!("named.orphan{index}");
        queries::insert_value(&mut tx, &key, "remove-me")
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    drop(secrets);
    drop(opened);
    let gate = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("daemon.lock"))
        .unwrap();
    let lease = Arc::new(InstallationLease::try_lock(gate).unwrap());
    let reopened = RuntimeResources::open_exclusive(&root, lease)
        .await
        .unwrap();
    let mut tx = reopened.store.database.transaction().await.unwrap();
    for index in 0..205 {
        assert_eq!(
            queries::value(&mut tx, &format!("named.orphan{index}"))
                .await
                .unwrap(),
            None
        );
    }
    let active = queries::record(&mut tx, "owner", &saved.reference.id, 3)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        queries::value(&mut tx, active.value_key.as_deref().unwrap())
            .await
            .unwrap()
            .as_deref(),
        Some("keep-me")
    );
    tx.commit().await.unwrap();
    drop(reopened);
    println!("{NAMED_SECRET_STARTUP_FINISHED}");
}
