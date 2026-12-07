//! Controls runtime admission, stop notifications and runtime-local effect capacity.

use super::*;

impl RuntimeLifecycle {
    /// Shared lifecycle for one runtime instance.
    pub fn new_shared() -> Arc<Self> {
        let (stop, _) = watch::channel(false);
        Arc::new(Self {
            admission: Mutex::new(AdmissionState {
                stopping: false,
                admitted: 0,
            }),
            stop,
            admission_idle: Notify::new(),
            registry: Mutex::new(TaskRegistry::default()),
            tasks_idle: Notify::new(),
            next_task: AtomicU64::new(1),
            poisoned: AtomicBool::new(false),
            stop_completed_baseline: AtomicUsize::new(usize::MAX),
            completed_reported: AtomicUsize::new(0),
            shutdown_reported: AtomicBool::new(false),
            installation: Mutex::new(None),
            store_lease: Mutex::new(None),
            command_vault: Default::default(),
            file_capacity: Arc::new(tokio::sync::Semaphore::new(16)),
            #[cfg(target_os = "linux")]
            containers: Default::default(),
            local_embedding: Default::default(),
            #[cfg(all(unix, any(test, feature = "test-support")))]
            file_probe: Mutex::new(None),
            #[cfg(all(target_os = "linux", test))]
            command_probe: Mutex::new(None),
        })
    }

    /// Binds the one installation lease owned by this runtime. The lifecycle
    /// keeps the same `Arc` as `RuntimeHandles`, so the file still has exactly
    /// one owner and an unjoined owned task cannot release the lock through a
    /// dropped composition handle.
    pub(super) fn bind_installation(&self, lease: Arc<InstallationLease>) {
        let mut installation = match self.installation.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert!(
            installation.is_none(),
            "a runtime lifecycle owns exactly one installation lease"
        );
        *installation = Some(lease);
    }

    /// Keeps the canonical store locked for as long as an owned task holds this lifecycle.
    pub(super) fn bind_store_lease(&self, lease: Arc<StoreLease>) {
        let mut store_lease = match self.store_lease.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert!(
            store_lease.is_none(),
            "a runtime lifecycle owns exactly one store lease"
        );
        *store_lease = Some(lease);
    }

    pub(super) fn bind_command_vault(&self, database: crate::storage::db::Database) {
        let _ = self.command_vault.set(database);
    }

    pub(crate) fn command_vault(&self) -> Option<&crate::storage::db::Database> {
        self.command_vault.get()
    }

    /// Recover the real gate state even if a panic poisoned the lock.
    pub(super) fn lock_admission(&self) -> std::sync::MutexGuard<'_, AdmissionState> {
        match self.admission.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                self.poisoned.store(true, Ordering::SeqCst);
                poisoned.into_inner()
            }
        }
    }

    /// Recover the real task registry even if a panic poisoned the lock.
    pub(super) fn lock_registry(&self) -> std::sync::MutexGuard<'_, TaskRegistry> {
        match self.registry.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                self.poisoned.store(true, Ordering::SeqCst);
                poisoned.into_inner()
            }
        }
    }
    /// True once this runtime has closed its admission gate. Reads the gate
    /// itself so it agrees atomically with `try_admit`/`spawn` even in the
    /// instant before cooperative waiters are notified.
    pub fn is_stopping(&self) -> bool {
        self.lock_admission().stopping
    }

    /// Resolves once this runtime has requested shutdown, or immediately when
    /// it already had. Isolated runtimes keep waiting independently.
    pub async fn wait_for_stop(&self) {
        let mut receiver = self.stop.subscribe();
        if *receiver.borrow() {
            return;
        }
        let _ = receiver.wait_for(|stopping| *stopping).await;
    }

    /// Reserve one admission slot. `None` once shutdown has been requested:
    /// no new attempt may begin after the gate closes.
    pub fn try_admit(self: &Arc<Self>) -> Option<Admission> {
        let mut state = self.lock_admission();
        if state.stopping {
            return None;
        }
        state.admitted += 1;
        drop(state);
        Some(Admission {
            owner: Arc::clone(self),
        })
    }

    /// Close the admission gate and wake cooperative waiters. Idempotent.
    /// Closing is atomic with respect to `spawn`: this writes the same gate
    /// `try_admit` and `spawn` read under the admission lock, so once this
    /// returns no task can register. The first stop also captures the exact
    /// cooperative-completion baseline under that same lock, before any waiter
    /// can retire, so a later shutdown reports every completion the stop
    /// caused instead of racing the sample against the wake-up.
    pub fn request_stop(&self) {
        {
            let mut state = self.lock_admission();
            state.stopping = true;
            let completed = self.lock_registry().cooperatively_completed;
            let _ = self.stop_completed_baseline.compare_exchange(
                usize::MAX,
                completed,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
        self.stop.send_replace(true);
    }
    /// Physical file-start admission never waits on the gate after its live
    /// authority check. Contention returns None so dispatch rechecks authority
    /// after waiting; a closed gate is an honest never-started error. Stop and
    /// begin linearize under this same mutex without holding it over IO/SQL.
    pub(crate) fn try_begin_file_effect(self: &Arc<Self>) -> anyhow::Result<Option<Admission>> {
        let mut state = match self.admission.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                self.poisoned.store(true, Ordering::SeqCst);
                poisoned.into_inner()
            }
        };
        anyhow::ensure!(!state.stopping, "Runtime stopped; no file mutation began.");
        state.admitted += 1;
        drop(state);
        Ok(Some(Admission {
            owner: Arc::clone(self),
        }))
    }

    pub(crate) fn file_capacity(&self) -> Arc<tokio::sync::Semaphore> {
        Arc::clone(&self.file_capacity)
    }

    #[cfg(all(unix, any(test, feature = "test-support")))]
    pub fn install_file_effect_probe(&self, probe: Arc<crate::projects::effect::Probe>) {
        *self.file_probe.lock().expect("fixture probe lock") = Some(probe);
    }

    #[cfg(all(unix, any(test, feature = "test-support")))]
    pub(crate) fn file_effect_probe(&self) -> Option<Arc<crate::projects::effect::Probe>> {
        self.file_probe.lock().expect("fixture probe lock").clone()
    }

    #[cfg(all(target_os = "linux", test))]
    pub(crate) fn install_command_probe(&self, probe: Arc<crate::execution::command::Probe>) {
        *self.command_probe.lock().expect("fixture command probe") = Some(probe);
    }

    #[cfg(all(target_os = "linux", test))]
    pub(crate) fn command_probe(&self) -> Option<Arc<crate::execution::command::Probe>> {
        self.command_probe
            .lock()
            .expect("fixture command probe")
            .clone()
    }

    /// A fixture holds only its own runtime's capacity, never a global gate.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn hold_file_effect_capacity(&self) -> tokio::sync::OwnedSemaphorePermit {
        Arc::clone(&self.file_capacity)
            .acquire_many_owned(16)
            .await
            .expect("fixture capacity open")
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        let mut state = self.owner.lock_admission();
        state.admitted = state.admitted.saturating_sub(1);
        let drained = state.admitted == 0;
        drop(state);
        if drained {
            self.owner.admission_idle.notify_one();
        }
    }
}
