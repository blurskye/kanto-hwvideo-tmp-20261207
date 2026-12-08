//! Bounded project mutations: cancelable waiting, then physically owned settlement.
//! Authority is captured before queueing and rechecked after capacity AND the
//! directory lease. The retained descriptor is never resolved from cwd/selection.
//! The authority types exist everywhere; project file mutation runs on Unix only.
#[cfg(unix)]
use super::Directory;
#[cfg(unix)]
use crate::resources::RuntimeLifecycle;
#[cfg(unix)]
use anyhow::ensure;
use anyhow::Result;
#[cfg(unix)]
use std::{fs::File, time::Duration};
use std::{future::Future, pin::Pin, sync::Arc};

pub type AuthorityFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
pub type LiveAuthority = Arc<dyn Fn() -> AuthorityFuture + Send + Sync>;
#[cfg(unix)]
const RECHECK: Duration = Duration::from_millis(25);

#[cfg(unix)]
/// No async wrapper owns the physical registration: it belongs to the blocking
/// closure. Losing this caller cancels only waiting-to-begin. Once admitted,
/// cancellation/stop cannot abandon an already started bounded publication.
pub(crate) async fn mutate<T: Send + 'static>(
    lifecycle: Arc<RuntimeLifecycle>,
    run_id: Option<String>,
    directory: Arc<Directory>,
    authority: LiveAuthority,
    operation: impl FnOnce(&Directory) -> Result<T> + Send + 'static,
) -> Result<T> {
    mutate_inner(lifecycle, run_id, directory, None, authority, operation).await
}

#[cfg(unix)]
/// Use an already held project mutation lease without waiting for capacity:
/// regular file mutations can hold that capacity while waiting for this lease.
pub(crate) async fn mutate_with_lease<T: Send + 'static>(
    lifecycle: Arc<RuntimeLifecycle>,
    run_id: Option<String>,
    directory: Directory,
    lease: File,
    authority: LiveAuthority,
    operation: impl FnOnce(&Directory) -> Result<T> + Send + 'static,
) -> Result<T> {
    mutate_inner(
        lifecycle,
        run_id,
        Arc::new(directory),
        Some(lease),
        authority,
        operation,
    )
    .await
}

#[cfg(unix)]
async fn mutate_inner<T: Send + 'static>(
    lifecycle: Arc<RuntimeLifecycle>,
    run_id: Option<String>,
    directory: Arc<Directory>,
    lease: Option<File>,
    authority: LiveAuthority,
    operation: impl FnOnce(&Directory) -> Result<T> + Send + 'static,
) -> Result<T> {
    check(&lifecycle, &authority).await?;
    let mut operation = operation;
    let mut lease = lease;
    let executor = tokio::runtime::Handle::current();
    loop {
        let permit = if lease.is_none() {
            Some(acquire_capacity(&lifecycle, &authority).await?)
        } else {
            None
        };
        let held = lease.take();
        check(&lifecycle, &authority).await?;
        let executor = executor.clone();
        let physical_lifecycle = Arc::clone(&lifecycle);
        let directory = Arc::clone(&directory);
        let physical_authority = Arc::clone(&authority);
        // Dropping the async waiter closes the channel, but only cancels work
        // that hasn't begun. The blocking task still owns a begun publication.
        let (caller, mut abandoned) = tokio::sync::oneshot::channel::<()>();
        let job = lifecycle
            .spawn_blocking_effect(run_id.clone(), move || {
                let _capacity = permit;
                executor.block_on(check_waiting(
                    &physical_lifecycle,
                    &physical_authority,
                    &mut abandoned,
                ))?;
                let _lease = match held.map_or_else(|| directory.mutation_lease(), Ok) {
                    Ok(lease) => lease,
                    Err(error) if busy(&error) => return Ok(Err(operation)),
                    Err(error) => return Err(error),
                };
                // Revocation during any wait must deny at physical begin.
                let _begun = executor.block_on(async {
                    loop {
                        check_waiting(&physical_lifecycle, &physical_authority, &mut abandoned)
                            .await?;
                        ensure!(
                            matches!(abandoned.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty)),
                            "File mutation caller left before begin."
                        );
                        if let Some(begun) = physical_lifecycle.try_begin_file_effect()? {
                            break Ok::<_, anyhow::Error>(begun);
                        }
                        tokio::select! {
                            biased;
                            _ = &mut abandoned => anyhow::bail!("File mutation caller left before begin."),
                            _ = physical_lifecycle.wait_for_stop() => anyhow::bail!("Runtime stopped; no file mutation began."),
                            _ = tokio::time::sleep(RECHECK) => {}
                        }
                    }
                })?;
                // Retain caller and runtime custody through the physical operation.
                let _authority = physical_authority;
                #[cfg(any(test, feature = "test-support"))]
                executor.block_on(checkpoint(&physical_lifecycle, Stage::Begun));
                operation(&directory).map(Ok)
            })
            .ok_or_else(|| anyhow::anyhow!("Runtime stopped; no file mutation was dispatched."))?;
        let result = job.await?;
        drop(caller);
        match result? {
            Ok(outcome) => return Ok(outcome),
            Err(retry) => operation = retry,
        }
        // A contended project owns neither a global slot nor a blocking thread
        // between attempts. Reacquire capacity and recheck before the next try.
        #[cfg(any(test, feature = "test-support"))]
        checkpoint(&lifecycle, Stage::LeaseWait).await;
        tokio::select! {
            biased;
            _ = lifecycle.wait_for_stop() => anyhow::bail!("Runtime stopped; no file mutation began."),
            _ = tokio::time::sleep(RECHECK) => {}
        }
        check(&lifecycle, &authority).await?;
    }
}

#[cfg(unix)]
async fn acquire_capacity(
    lifecycle: &RuntimeLifecycle,
    authority: &LiveAuthority,
) -> Result<tokio::sync::OwnedSemaphorePermit> {
    let capacity = lifecycle.file_capacity();
    match capacity.clone().try_acquire_owned() {
        Ok(permit) => Ok(permit),
        Err(tokio::sync::TryAcquireError::Closed) => {
            anyhow::bail!("File effect capacity is closed.")
        }
        Err(tokio::sync::TryAcquireError::NoPermits) => {
            #[cfg(any(test, feature = "test-support"))]
            checkpoint(lifecycle, Stage::CapacityWait).await;
            let acquire = capacity.acquire_owned();
            tokio::pin!(acquire);
            loop {
                tokio::select! {
                    biased;
                    _ = lifecycle.wait_for_stop() => anyhow::bail!("Runtime stopped; no file mutation began."),
                    permit = &mut acquire => return permit.map_err(Into::into),
                    _ = tokio::time::sleep(RECHECK) => check(lifecycle, authority).await?,
                }
            }
        }
    }
}

#[cfg(unix)]
async fn check(lifecycle: &RuntimeLifecycle, authority: &LiveAuthority) -> Result<()> {
    ensure!(
        !lifecycle.is_stopping(),
        "Runtime stopped; no file mutation began."
    );
    tokio::select! {
        biased;
        _ = lifecycle.wait_for_stop() => anyhow::bail!("Runtime stopped; no file mutation began."),
        result = authority() => result?,
    }
    // Final gate acquisition happens at physical begin, without blocking after
    // this live check. Dispatch/spawn gates also refuse a newly stopped runtime.
    Ok(())
}

#[cfg(unix)]
async fn check_waiting(
    lifecycle: &RuntimeLifecycle,
    authority: &LiveAuthority,
    abandoned: &mut tokio::sync::oneshot::Receiver<()>,
) -> Result<()> {
    tokio::select! {
        biased;
        _ = abandoned => anyhow::bail!("File mutation caller left before begin."),
        result = check(lifecycle, authority) => result,
    }
}

#[cfg(unix)]
fn busy(error: &anyhow::Error) -> bool {
    error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::WOULDBLOCK)
}

/// Per-runtime handshakes, absent from production; no process-global starvation
/// or sleep-based guesses in the regression fixtures.
#[cfg(all(unix, any(test, feature = "test-support")))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    CapacityWait,
    LeaseWait,
    Begun,
}

#[cfg(all(unix, any(test, feature = "test-support")))]
pub struct Probe {
    stage: Stage,
    reached: tokio::sync::Notify,
    release: tokio::sync::Semaphore,
}

#[cfg(all(unix, any(test, feature = "test-support")))]
impl Probe {
    pub fn new(stage: Stage) -> Arc<Self> {
        Arc::new(Self {
            stage,
            reached: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        })
    }
    pub async fn reached(&self) {
        self.reached.notified().await;
    }
    pub fn release(&self) {
        self.release.add_permits(1);
    }
    async fn pause(&self, stage: Stage) {
        if stage == self.stage {
            self.reached.notify_one();
            self.release
                .acquire()
                .await
                .expect("fixture probe open")
                .forget();
        }
    }
}

#[cfg(all(unix, any(test, feature = "test-support")))]
async fn checkpoint(lifecycle: &RuntimeLifecycle, stage: Stage) {
    if let Some(probe) = lifecycle.file_effect_probe() {
        probe.pause(stage).await;
    }
}
