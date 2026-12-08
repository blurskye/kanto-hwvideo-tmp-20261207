//! Spawns and tracks owned async tasks and blocking effects through their actual cleanup.

use super::*;

/// The daemon joins its discovery loops after requesting runtime shutdown.
pub(crate) struct DispatchLoop {
    name: &'static str,
    task: Option<JoinHandle<()>>,
}

impl DispatchLoop {
    pub(crate) fn new(name: &'static str, task: Option<JoinHandle<()>>) -> Self {
        Self { name, task }
    }

    pub(crate) async fn stop(mut self, bound: Duration) -> bool {
        let Some(task) = self.task.as_mut() else {
            return true;
        };
        match tokio::time::timeout(bound, &mut *task).await {
            Ok(result) => {
                self.task.take();
                if let Err(error) = result {
                    tracing::error!(dispatcher = self.name, %error, "Dispatch loop ended abnormally");
                    return false;
                }
                true
            }
            Err(_) => {
                task.abort();
                let _ = tokio::time::timeout(bound, task).await;
                self.task.take();
                false
            }
        }
    }
}

impl Drop for DispatchLoop {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// Owns one spawned task future together with its registration retirement.
/// Fields drop in declaration order, so the real future's cleanup always
/// completes before the registration retires — including the abort-before-
/// first-poll path, where tokio drops this whole value without the async body
/// ever running.
struct OwnedFuture<F> {
    future: std::pin::Pin<Box<F>>,
    retirement: Retirement,
}

/// The physical blocking closure owns its retirement, not an abortable async
/// waiter. Tokio can discard a queued closure, but cannot stop a running one.
/// In either case the captured operation (including its leases) drops first.
struct OwnedBlocking<F> {
    operation: Option<F>,
    retirement: Retirement,
}

impl<F> OwnedBlocking<F> {
    fn run<T>(mut self) -> T
    where
        F: FnOnce() -> T,
    {
        let output = (self.operation.take().expect("owned blocking operation"))();
        self.retirement.completed.store(true, Ordering::SeqCst);
        output
    }
}

impl<F: Future> Future for OwnedFuture<F> {
    type Output = F::Output;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let owned = self.get_mut();
        match owned.future.as_mut().poll(cx) {
            std::task::Poll::Ready(output) => {
                // Record the real completion before the retirement can run, so
                // a task dropped before finishing is never counted as a
                // cooperative completion.
                owned.retirement.completed.store(true, Ordering::SeqCst);
                std::task::Poll::Ready(output)
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

/// One task registration's retirement. Dropping it removes the registry entry
/// after the owned future's cleanup, wherever the task's future was dropped.
struct Retirement {
    id: u64,
    lifecycle: Arc<RuntimeLifecycle>,
    /// Set before the registry lock is attempted. When the task dropped before
    /// `spawn` inserted its entry, `spawn` sees this under the same lock and
    /// performs the retirement itself, so the entry never leaks.
    retired: Arc<AtomicBool>,
    /// Set when the owned future actually returned `Ready`.
    completed: Arc<AtomicBool>,
}

impl Drop for Retirement {
    fn drop(&mut self) {
        self.retired.store(true, Ordering::SeqCst);
        self.lifecycle
            .retire(self.id, self.completed.load(Ordering::SeqCst));
    }
}

#[cfg(target_os = "linux")]
struct TerminalCleanup(Arc<RuntimeLifecycle>);

#[cfg(target_os = "linux")]
impl Drop for TerminalCleanup {
    fn drop(&mut self) {
        self.0.lock_registry().terminal_cleanups -= 1;
        self.0.tasks_idle.notify_one();
    }
}

impl RuntimeLifecycle {
    /// Finish the stop of an existing PTY even after admission closes. Its
    /// owner registers this before retiring, and shutdown waits for both.
    #[cfg(target_os = "linux")]
    pub(crate) fn spawn_terminal_cleanup(
        self: &Arc<Self>,
        cleanup: impl Future<Output = ()> + Send + 'static,
    ) {
        self.lock_registry().terminal_cleanups += 1;
        let guard = TerminalCleanup(Arc::clone(self));
        drop(tokio::spawn(async move {
            cleanup.await;
            drop(guard);
        }));
    }

    /// Retire one registration after the owned future's cleanup and wake
    /// shutdown waiters. Called by the task's own retirement and, for a task
    /// that finished before registration, by `spawn`.
    fn retire(&self, id: u64, completed: bool) {
        {
            let mut registry = self.lock_registry();
            Self::remove_task(&mut registry, id, completed);
        }
        self.tasks_idle.notify_waiters();
    }

    /// Remove a registration and bookkeep an observed completion. Every
    /// retirement path calls it under the registry lock, so exactly one of
    /// them observes and counts each entry.
    fn remove_task(registry: &mut TaskRegistry, id: u64, completed: bool) {
        if let Some(task) = registry.tasks.remove(&id) {
            if !task.aborted && completed {
                registry.cooperatively_completed += 1;
            }
        }
    }
    /// Spawn owned work and retain an abort handle until the owned future is
    /// dropped. Returns `None` when the runtime has stopped: the caller must
    /// treat the effect as never started, not as started-and-joined. The
    /// returned `JoinHandle` belongs to the caller for its own awaiting;
    /// shutdown observes completion through the registry.
    pub fn spawn<F, T>(
        self: &Arc<Self>,
        work: OwnedWork,
        run_id: Option<String>,
        future: F,
    ) -> Option<JoinHandle<T>>
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        // Gate check and registration happen under the admission lock: a
        // concurrent `request_stop` either observes this registered task or
        // refuses this registration, never both.
        let admission = self.lock_admission();
        if admission.stopping {
            return None;
        }
        let handle = self.spawn_registered(work, run_id, future);
        drop(admission);
        Some(handle)
    }

    /// Finish saving a rotation already received by an owned account refresh,
    /// even if shutdown closes admission or sends abort during token receipt.
    pub(crate) fn spawn_account_rotation<F, T>(self: &Arc<Self>, write: F) -> JoinHandle<T>
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        self.spawn_registered(OwnedWork::AccountRotation, None, write)
    }

    fn spawn_registered<F, T>(
        self: &Arc<Self>,
        work: OwnedWork,
        run_id: Option<String>,
        future: F,
    ) -> JoinHandle<T>
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let id = self.next_task.fetch_add(1, Ordering::Relaxed);
        // The real future and its retirement are one owner created before the
        // task can run. Whatever drops that owner — normal completion, a
        // shutdown abort, or an abort before the first poll that drops the
        // task future without executing a line — drops the real future first
        // and retires the registration second.
        let retired = Arc::new(AtomicBool::new(false));
        let completed = Arc::new(AtomicBool::new(false));
        let handle = tokio::spawn(OwnedFuture {
            future: Box::pin(future),
            retirement: Retirement {
                id,
                lifecycle: Arc::clone(self),
                retired: Arc::clone(&retired),
                completed: Arc::clone(&completed),
            },
        });
        self.register_task(
            id,
            work,
            run_id,
            handle.abort_handle(),
            &retired,
            &completed,
        );
        handle
    }

    fn register_task(
        &self,
        id: u64,
        work: OwnedWork,
        run_id: Option<String>,
        abort: AbortHandle,
        retired: &AtomicBool,
        completed: &AtomicBool,
    ) {
        let mut registry = self.lock_registry();
        registry.tasks.insert(
            id,
            OwnedTask {
                work,
                run_id,
                abort,
                aborted: false,
            },
        );
        // Retirement can win the insertion race for async or blocking work.
        if retired.load(Ordering::SeqCst) {
            Self::remove_task(&mut registry, id, completed.load(Ordering::SeqCst));
            drop(registry);
            self.tasks_idle.notify_waiters();
        }
    }

    /// Register the blocking effect itself. A running closure retains this
    /// lifecycle (and its installation/physical leases) despite request abort,
    /// JoinHandle drop or shutdown's ineffective blocking AbortHandle. It only
    /// retires after the real closure and all of its captured owners drop.
    pub(crate) fn spawn_blocking_effect<F, T>(
        self: &Arc<Self>,
        run_id: Option<String>,
        operation: F,
    ) -> Option<JoinHandle<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let admission = self.lock_admission();
        if admission.stopping {
            return None;
        }
        let id = self.next_task.fetch_add(1, Ordering::Relaxed);
        let retired = Arc::new(AtomicBool::new(false));
        let completed = Arc::new(AtomicBool::new(false));
        let owned = OwnedBlocking {
            operation: Some(operation),
            retirement: Retirement {
                id,
                lifecycle: Arc::clone(self),
                retired: Arc::clone(&retired),
                completed: Arc::clone(&completed),
            },
        };
        let handle = tokio::task::spawn_blocking(move || owned.run());
        self.register_task(
            id,
            OwnedWork::Effect,
            run_id,
            handle.abort_handle(),
            &retired,
            &completed,
        );
        drop(admission);
        Some(handle)
    }
    /// Number of owned tasks whose completion or drop cleanup has not been
    /// observed yet.
    pub fn outstanding(&self) -> usize {
        let registry = self.lock_registry();
        let count = registry.tasks.len();
        #[cfg(target_os = "linux")]
        let count = count + registry.terminal_cleanups;
        count
    }

    /// Whether this runtime still owns a provider stream for `run_id`. The
    /// aborted-child fallback uses this to distinguish this runtime's own
    /// provider cleanup (which must finish before the child is settled) from a
    /// foreign lock holder that keeps authority.
    pub fn owns_provider_stream(&self, run_id: &str) -> bool {
        self.lock_registry().tasks.values().any(|task| {
            task.work == OwnedWork::ProviderStream && task.run_id.as_deref() == Some(run_id)
        })
    }

    /// Test-only: abort this runtime's registered execution task for `run_id`,
    /// the same physical abort a forced owned shutdown delivers. A fixture uses
    /// this to drive the real JoinError rescue path deterministically instead
    /// of racing the cooperative cancellation window.
    #[cfg(test)]
    pub(crate) fn abort_execution_for_run(&self, run_id: &str) -> bool {
        let mut registry = self.lock_registry();
        let Some(task) = registry.tasks.values_mut().find(|task| {
            task.work == OwnedWork::Execution && task.run_id.as_deref() == Some(run_id)
        }) else {
            return false;
        };
        task.abort.abort();
        true
    }
}
