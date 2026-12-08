//! Own language-server stop tasks until the processes exit. A request timeout
//! does not release a still-running process or its capacity slot.
use super::{Document, DocumentServer, DocumentState, RuntimeLifecycle};
use anyhow::{ensure, Context, Result};
use futures_util::{future::join_all, FutureExt};
use kanto_contracts::projects::language::{DocumentVersion, LanguageScope};
use std::{
    panic::AssertUnwindSafe,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    sync::{watch, OwnedSemaphorePermit},
    task::JoinHandle,
};

const OBSERVATION_BOUND: Duration = Duration::from_secs(3);
const STOP_UNCONFIRMED: &str =
    "Language server stop is not confirmed. Try again to check whether it has stopped.";

#[derive(Default)]
struct History {
    interrupted: AtomicBool,
}

pub(super) struct CleanupTasks {
    lifecycle: Arc<RuntimeLifecycle>,
    jobs: Mutex<Vec<Arc<Job>>>,
    observation: tokio::sync::Mutex<()>,
    history: Arc<History>,
}
impl CleanupTasks {
    pub(super) fn new(lifecycle: Arc<RuntimeLifecycle>) -> Self {
        Self {
            lifecycle,
            jobs: Mutex::new(Vec::new()),
            observation: tokio::sync::Mutex::new(()),
            history: Arc::new(History::default()),
        }
    }
    fn jobs(&self) -> std::sync::MutexGuard<'_, Vec<Arc<Job>>> {
        match self.jobs.lock() {
            Ok(jobs) => jobs,
            Err(poisoned) => {
                self.interrupted();
                poisoned.into_inner()
            }
        }
    }
    pub(super) fn interrupted(&self) {
        self.history.interrupted.store(true, Ordering::Release);
    }
    /// Called while the document lock is held. No await between taking an
    /// actual server/permit and installing its independent stop task.
    pub(super) fn retire_cached(&self, document: &Document, state: &mut DocumentState) {
        let cached = Cached {
            server: state.server.take(),
            permit: state.server_permit.take(),
            #[cfg(test)]
            control: state.stop_control.take(),
        };
        state.server_caller.take();
        self.start(document.into(), Target::Cached(cached));
    }
    pub(super) fn retire_document(&self, document: Arc<Document>) {
        self.start(document.as_ref().into(), Target::Document(document));
    }
    /// A request borrows a stream exclusively, but does not own permission to
    /// drop its physical process on error/timeout/ingress cancellation. Install
    /// this guard before spawning or awaiting any protocol operation.
    pub(super) fn request<'a>(
        &'a self,
        document: &'a Document,
        state: &mut DocumentState,
        permit: OwnedSemaphorePermit,
    ) -> RequestOwner<'a> {
        let cached = Cached {
            server: state.server.take(),
            permit: Some(permit),
            #[cfg(test)]
            control: state.stop_control.take(),
        };
        state.server_caller.take();
        RequestOwner {
            cleanup: self,
            document,
            cached: Some(cached),
        }
    }
    fn start(&self, document: DocumentKey, target: Target) -> Arc<Job> {
        let (phase, _) = watch::channel(Phase::Pending);
        let job = Arc::new(Job {
            document,
            target: tokio::sync::Mutex::new(target),
            phase,
            joined: AtomicBool::new(false),
            task: tokio::sync::Mutex::new(None),
        });
        let owned = job.clone();
        let lifecycle = self.lifecycle.clone();
        // This is cleanup of existing requests, not new admission.
        // RuntimeLifecycle::spawn refuses after request_stop and may abort its
        // tasks. This private, non-abortable owner instead retains the exact
        // lifecycle's installation/physical leases until physical confirmation.
        let task = tokio::spawn(async move {
            loop {
                let stopped = AssertUnwindSafe(owned.stop()).catch_unwind().await;
                if matches!(stopped, Ok(Ok(()))) {
                    owned.phase.send_replace(Phase::Stopped);
                    break;
                }
                // Cleanup diagnostics never include adapter errors, panic
                // payloads, config or stderr. Keep the actual target to retry.
                owned.phase.send_replace(Phase::Failed);
                #[cfg(not(test))]
                tokio::time::sleep(Duration::from_millis(100)).await;
                #[cfg(test)]
                tokio::task::yield_now().await;
            }
            drop(lifecycle);
        });
        // No task can observe its JoinHandle before this synchronous install.
        *job.task
            .try_lock()
            .expect("new cleanup job has no task waiter") = Some(task);
        self.jobs().push(job.clone());
        job
    }
    pub(super) async fn wait(&self) -> Result<()> {
        self.wait_for(OBSERVATION_BOUND).await
    }
    pub(super) async fn wait_for_document(
        &self,
        principal: &str,
        version: &DocumentVersion,
    ) -> Result<()> {
        tokio::time::timeout(OBSERVATION_BOUND, async {
            loop {
                let jobs: Vec<_> = self
                    .jobs()
                    .iter()
                    .filter(|job| {
                        let key = &job.document;
                        key.id == version.document_id
                            && key.principal == principal
                            && key.scope == version.scope
                    })
                    .cloned()
                    .collect();
                if jobs.is_empty() {
                    return Ok(());
                }
                join_all(jobs.iter().map(|job| job.observe(&self.history))).await;
                self.jobs()
                    .retain(|job| !job.joined.load(Ordering::Acquire));
                ensure!(
                    jobs.iter().all(|job| job.joined.load(Ordering::Acquire)),
                    "{STOP_UNCONFIRMED}"
                );
                // A busy document can hand off its active server before its
                // own stop finishes. Observe that job within the same bound.
            }
        })
        .await
        .context(STOP_UNCONFIRMED)?
    }
    #[cfg(test)]
    pub(super) async fn join_stopped_for_test(&self) {
        let jobs = self.jobs().clone();
        join_all(jobs.iter().map(|job| async {
            let mut phase = job.phase.subscribe();
            phase
                .wait_for(|phase| *phase == Phase::Stopped)
                .await
                .unwrap();
            job.observe(&self.history).await;
        }))
        .await;
    }
    async fn wait_for(&self, bound: Duration) -> Result<()> {
        // Include serialization in the shared bound too: concurrent callers
        // must not accumulate one observation window per preceding caller.
        let timed_out = tokio::time::timeout(bound, async {
            let _serial = self.observation.lock().await;
            loop {
                let jobs = self.jobs().clone();
                // All targets are already installed and running; observe them
                // in one shared window, never N per-process timeout windows.
                join_all(jobs.iter().map(|job| job.observe(&self.history))).await;
                let empty = {
                    let mut current = self.jobs();
                    current.retain(|job| !job.joined.load(Ordering::Acquire));
                    current.is_empty()
                };
                // An aborted active request transfers its stream before its
                // document lock releases. Shutdown's drained-document job may
                // have been in our earlier snapshot: include the newly installed
                // stream job in this SAME deadline instead of claiming clean.
                if empty
                    || self
                        .jobs()
                        .iter()
                        .any(|job| *job.phase.borrow() == Phase::Failed)
                {
                    break;
                }
            }
        })
        .await
        .is_err();
        let pending = self.jobs().len();
        let failed = self
            .jobs()
            .iter()
            .filter(|job| *job.phase.borrow() == Phase::Failed)
            .count();
        let interrupted = self.history.interrupted.load(Ordering::Acquire);
        // A timeout or pending jobs fail only this wait. The jobs stay tracked, so a
        // later wait observes them again and reports their real outcome.
        ensure!(
            failed == 0 && !interrupted && !timed_out && pending == 0,
            "{STOP_UNCONFIRMED}"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Pending,
    Failed,
    Stopped,
}
struct DocumentKey {
    id: String,
    principal: String,
    scope: LanguageScope,
}
impl From<&Document> for DocumentKey {
    fn from(document: &Document) -> Self {
        Self {
            id: document.id.clone(),
            principal: document.principal.clone(),
            scope: document.scope.clone(),
        }
    }
}
struct Job {
    document: DocumentKey,
    target: tokio::sync::Mutex<Target>,
    phase: watch::Sender<Phase>,
    joined: AtomicBool,
    task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
}
impl Job {
    async fn stop(&self) -> Result<()> {
        let mut target = self.target.lock().await;
        match &mut *target {
            Target::Cached(cached) => cached.stop().await?,
            Target::Document(document) => {
                let mut state = document.state.lock().await;
                state.closed = true;
                #[cfg(test)]
                if let Some(control) = &mut state.stop_control {
                    control.attempt().await?;
                }
                if let Some(server) = &mut state.server {
                    server.stop().await?;
                }
                // The target/document and permit are retained through every
                // failure or dropped stop future; only confirmation releases.
                state.server.take();
                state.server_permit.take();
                state.server_caller.take();
                #[cfg(test)]
                state.stop_control.take();
            }
            Target::Stopped => return Ok(()),
        }
        *target = Target::Stopped;
        Ok(())
    }
    async fn observe(&self, history: &History) {
        let mut phase = self.phase.subscribe();
        if phase
            .wait_for(|phase| *phase != Phase::Pending)
            .await
            .is_err()
        {
            history.interrupted.store(true, Ordering::Release);
            return;
        }
        if *phase.borrow() != Phase::Stopped {
            return;
        }
        let mut task = self.task.lock().await;
        if let Some(handle) = task.as_mut() {
            // Await by reference so cancellation retains the handle for an
            // actual later join, rather than detaching an unobserved task.
            let joined = handle.await;
            task.take();
            if joined.is_err() {
                self.phase.send_replace(Phase::Failed);
                history.interrupted.store(true, Ordering::Release);
            }
        }
        self.joined.store(true, Ordering::Release);
    }
}
enum Target {
    Cached(Cached),
    Document(Arc<Document>),
    Stopped,
}
struct Cached {
    server: Option<DocumentServer>,
    permit: Option<OwnedSemaphorePermit>,
    #[cfg(test)]
    control: Option<StopControl>,
}
impl Cached {
    fn is_empty(&self) -> bool {
        #[cfg(test)]
        if self.control.is_some() {
            return false;
        }
        self.server.is_none() && self.permit.is_none()
    }
    async fn stop(&mut self) -> Result<()> {
        #[cfg(test)]
        if let Some(control) = &mut self.control {
            control.attempt().await?;
        }
        if let Some(server) = &mut self.server {
            server.stop().await?;
        }
        self.server.take();
        self.permit.take();
        #[cfg(test)]
        self.control.take();
        Ok(())
    }
}

pub(super) struct RequestOwner<'a> {
    cleanup: &'a CleanupTasks,
    document: &'a Document,
    cached: Option<Cached>,
}
impl RequestOwner<'_> {
    pub(super) fn server(&mut self) -> &mut Option<DocumentServer> {
        &mut self
            .cached
            .as_mut()
            .expect("request owns its server until cache return")
            .server
    }
    pub(super) fn cache(mut self, state: &mut DocumentState, caller: super::LiveLanguageCaller) {
        let mut cached = self.cached.take().expect("request owns its cache return");
        state.server = cached.server.take();
        state.server_permit = cached.permit.take();
        state.server_caller = Some(caller);
        #[cfg(test)]
        {
            state.stop_control = cached.control.take();
        }
    }
}
impl Drop for RequestOwner<'_> {
    fn drop(&mut self) {
        if let Some(cached) = self.cached.take() {
            // Synchronous transfer precedes release of the document lock.
            // No discarded JoinHandle or kill request stands in for stop/join.
            self.cleanup
                .start(self.document.into(), Target::Cached(cached));
        }
    }
}

/// A private test handshake runs before (never instead of) the actual stop.
/// Helper-only tests can omit a physical server and explicitly test cleanup.
#[cfg(test)]
pub(super) struct StopControl {
    attempts: tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<bool>>,
}
#[cfg(test)]
impl StopControl {
    pub(super) fn new() -> (
        Self,
        tokio::sync::mpsc::UnboundedReceiver<tokio::sync::oneshot::Sender<bool>>,
    ) {
        let (attempts, receive) = tokio::sync::mpsc::unbounded_channel();
        (Self { attempts }, receive)
    }
    async fn attempt(&mut self) -> Result<()> {
        let (reply, receive) = tokio::sync::oneshot::channel();
        self.attempts
            .send(reply)
            .map_err(|_| anyhow::anyhow!("Controlled cleanup receiver closed."))?;
        ensure!(
            receive.await.unwrap_or(false),
            "Controlled cleanup failure."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
