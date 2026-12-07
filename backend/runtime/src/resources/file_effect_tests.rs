//! Physical-blocking retirement tests; all locks/files are disposable fixtures.
use super::*;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "kanto-file-custody-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn lock_file(path: &Path) -> std::fs::File {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocking_retirement_handles_immediate_completion_and_closed_gate() {
    let lifecycle = RuntimeLifecycle::new_shared();
    for _ in 0..64 {
        lifecycle
            .spawn_blocking_effect(None, || ())
            .unwrap()
            .await
            .unwrap();
    }
    assert_eq!(lifecycle.outstanding(), 0);
    lifecycle.request_stop();
    let ran = Arc::new(AtomicBool::new(false));
    let effect = Arc::clone(&ran);
    assert!(lifecycle
        .spawn_blocking_effect(None, move || effect.store(true, Ordering::SeqCst))
        .is_none());
    assert!(!ran.load(Ordering::SeqCst));
    assert!(lifecycle.shutdown(Duration::ZERO).await.clean());
}

#[test]
fn physical_begin_never_waits_on_contended_gate_and_refuses_a_closed_gate() {
    let lifecycle = RuntimeLifecycle::new_shared();
    use std::{sync::mpsc, thread};

    let (locked, wait_locked) = mpsc::sync_channel(1);
    let (release, wait_release) = mpsc::sync_channel(1);
    let (result, observed) = mpsc::sync_channel(1);
    let contended = thread::scope(|scope| {
        let gate = &lifecycle;
        let holder = scope.spawn(move || {
            let _held = gate.lock_admission();
            locked.send(()).unwrap();
            let _ = wait_release.recv();
        });
        wait_locked.recv().unwrap();
        let probe = scope.spawn(move || {
            let contended = gate
                .try_begin_file_effect()
                .is_ok_and(|effect| effect.is_none());
            result.send(contended).unwrap();
        });
        let contended = observed.recv_timeout(Duration::from_secs(5));
        let _ = release.send(());
        holder.join().unwrap();
        probe.join().unwrap();
        contended
    });
    assert!(contended.expect("file-effect admission blocked on the held gate"));
    let begun = lifecycle.try_begin_file_effect().unwrap().unwrap();
    assert_eq!(lifecycle.lock_admission().admitted, 1);
    lifecycle.request_stop();
    assert!(lifecycle.try_begin_file_effect().is_err());
    drop(begun);
    assert_eq!(lifecycle.lock_admission().admitted, 0);
}

#[test]
fn abort_before_blocking_start_drops_captured_owners_before_retirement() {
    struct DropProbe(Arc<AtomicBool>);
    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    // The pool belongs only to this fixture; no global blocking pool starvation.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let lifecycle = RuntimeLifecycle::new_shared();
        let (started, reached) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let first = lifecycle
            .spawn_blocking_effect(None, move || {
                started.send(()).unwrap();
                held.recv().unwrap();
            })
            .unwrap();
        reached.await.unwrap();
        let dropped = Arc::new(AtomicBool::new(false));
        let probe = DropProbe(Arc::clone(&dropped));
        let ran = Arc::new(AtomicBool::new(false));
        let effect = Arc::clone(&ran);
        let queued = lifecycle
            .spawn_blocking_effect(None, move || {
                let _probe = probe;
                effect.store(true, Ordering::SeqCst);
            })
            .unwrap();
        queued.abort();
        release.send(()).unwrap();
        first.await.unwrap();
        assert!(queued.await.unwrap_err().is_cancelled());
        assert!(dropped.load(Ordering::SeqCst));
        assert!(!ran.load(Ordering::SeqCst));
        assert_eq!(lifecycle.outstanding(), 0);
        assert!(lifecycle.shutdown(Duration::ZERO).await.clean());
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn aborted_async_waiter_cannot_retire_running_blocking_effect_or_release_physical_leases() {
    let root = Root::new();
    let installation_path = root.0.join("daemon.lock");
    let installation =
        Arc::new(InstallationLease::try_lock(lock_file(&installation_path)).unwrap());
    let lifecycle = RuntimeLifecycle::new_shared();
    lifecycle.bind_installation(installation);
    // Bind a disposable store lease without opening the store.
    let database_path = root.0.join("disposable.sqlite3");
    let url = format!("sqlite://{}", database_path.display());
    let store = Arc::new(StoreLease::try_acquire(&url).await.unwrap());
    lifecycle.bind_store_lease(store);
    let (started, reached) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let job = lifecycle
        .spawn_blocking_effect(Some("real-physical-effect".into()), move || {
            started.send(()).unwrap();
            held.recv().unwrap();
        })
        .unwrap();
    let waiter = tokio::spawn(async move { job.await });
    reached.await.unwrap();
    waiter.abort();
    assert!(waiter.await.unwrap_err().is_cancelled());
    assert_eq!(
        lifecycle.outstanding(),
        1,
        "the closure, not its waiter, owns retirement"
    );
    let report = lifecycle.shutdown(Duration::ZERO).await;
    assert!(
        !report.clean(),
        "AbortHandle cannot stop a running blocking closure: {report:?}"
    );
    assert_eq!(report.effects_aborted, 1);
    assert_eq!(report.unjoined, 1);
    assert_eq!(report.completed, 0);
    assert!(InstallationLease::try_lock(lock_file(&installation_path)).is_err());
    assert!(StoreLease::try_acquire(&url).await.is_err());
    let observer = Arc::downgrade(&lifecycle);
    drop(lifecycle); // composition released everything; physical work has not.
    assert!(InstallationLease::try_lock(lock_file(&installation_path)).is_err());
    assert!(StoreLease::try_acquire(&url).await.is_err());
    release.send(()).unwrap();
    // Retirement is observed, not guessed with sleeps. Holding an upgraded
    // lifecycle while waiting would itself retain the installation lease.
    tokio::time::timeout(Duration::from_secs(5), async {
        while observer.upgrade().is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // Arc's weak count can become unavailable just before its fields finish
    // dropping; observe the OS locks themselves rather than guessing that gap.
    let _reclaimed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let (Ok(installation), Ok(store)) = (
                InstallationLease::try_lock(lock_file(&installation_path)),
                StoreLease::try_acquire(&url).await,
            ) {
                break (installation, store);
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("all physical leases released only after actual closure completion");
}
