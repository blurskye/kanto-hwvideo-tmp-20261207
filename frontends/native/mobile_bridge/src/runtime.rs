//! One tokio runtime runs every network task the bridge starts. Flutter's own
//! executor does not provide the reactor and timers kanto-client relies on.

use std::{future::Future, sync::LazyLock};
use tokio::{runtime::Runtime, task::AbortHandle};

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("kanto-mobile")
        .enable_all()
        .build()
        .expect("the Kanto mobile runtime starts")
});

/// Runs `future` on the bridge runtime and returns its result. Dropping the
/// returned future aborts the task.
pub(crate) async fn run<T, F>(future: F) -> Result<T, String>
where
    F: Future<Output = Result<T, String>> + Send + 'static,
    T: Send + 'static,
{
    let task = RUNTIME.spawn(future);
    let _abort_on_drop = AbortOnDrop(task.abort_handle());
    match task.await {
        Ok(result) => result,
        Err(error) => Err(format!("The native task stopped unexpectedly: {error}")),
    }
}

/// Like [`run`] for work that reports through its own sink.
pub(crate) async fn run_until_done<F>(future: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let task = RUNTIME.spawn(future);
    let _abort_on_drop = AbortOnDrop(task.abort_handle());
    let _ = task.await;
}

/// Cancelling a watch drops its entire future, including an idle transport reader
/// or a pending subscribe/retry, without cancelling the run it observes.
pub(crate) async fn until_cancelled(
    mut cancelled: tokio::sync::watch::Receiver<bool>,
    future: impl Future<Output = ()>,
) {
    tokio::select! {
        biased;
        _ = cancelled.wait_for(|cancelled| *cancelled) => {}
        _ = future => {}
    }
}

/// Starts a task that nothing awaits. The guard aborts it when dropped.
pub(crate) fn spawn_detached<F>(future: F) -> AbortOnDrop
where
    F: Future<Output = ()> + Send + 'static,
{
    AbortOnDrop(RUNTIME.spawn(future).abort_handle())
}

/// Starts a short task that nothing waits for and nothing cancels.
pub(crate) fn spawn_quietly<F>(future: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    drop(RUNTIME.spawn(future));
}

pub(crate) struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelling_a_quiet_watch_drops_its_reader() {
        for _ in 0..20 {
            let (cancel, cancelled) = tokio::sync::watch::channel(false);
            let (started, ready) = tokio::sync::oneshot::channel();
            let (dropped, closed) = tokio::sync::oneshot::channel::<()>();
            let watch = tokio::spawn(until_cancelled(cancelled, async move {
                let _reader = spawn_detached(async move {
                    let _dropped = dropped;
                    let _ = started.send(());
                    std::future::pending::<()>().await;
                });
                std::future::pending::<()>().await;
            }));
            ready.await.unwrap();
            cancel.send_replace(true);
            tokio::time::timeout(std::time::Duration::from_secs(1), watch)
                .await
                .unwrap()
                .unwrap();
            assert!(
                tokio::time::timeout(std::time::Duration::from_secs(1), closed)
                    .await
                    .unwrap()
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn cancelling_before_subscribe_does_not_start_work() {
        let (cancel, cancelled) = tokio::sync::watch::channel(false);
        cancel.send_replace(true);
        until_cancelled(cancelled, async { panic!("cancelled watch started") }).await;
    }
}
