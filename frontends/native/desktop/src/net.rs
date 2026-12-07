//! Network work runs on a tokio runtime owned by the app. GPUI awaits the
//! results on its own executor, so typing and painting never wait on I/O.

use gpui::{App, Global, Task};
use kanto_client::connection::ClientError;
use std::{future::Future, time::Duration};

/// Handle to the tokio runtime that drives kanto-client's HTTP futures.
pub struct Runtime(pub tokio::runtime::Handle);

impl Global for Runtime {}

struct OwnedTask<T>(tokio::task::JoinHandle<T>);
impl<T> Drop for OwnedTask<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Retry a transient read once. A refusal or malformed response is final.
pub async fn retry_read<T, F>(mut read: impl FnMut() -> F) -> Result<T, ClientError>
where
    F: Future<Output = Result<T, ClientError>>,
{
    match read().await {
        Err(error) if is_transient(&error) => {
            tokio::time::sleep(Duration::from_secs(1)).await;
            read().await
        }
        result => result,
    }
}

pub(crate) fn is_transient(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Offline
            | ClientError::Rejected(408 | 425 | 429 | 500..=599)
            | ClientError::Refused {
                status: 408 | 425 | 429 | 500..=599,
                ..
            }
    )
}

/// Run view-owned work on Tokio. Dropping the GPUI task drops its network work.
/// Detached callers retain the task until it finishes.
pub fn spawn<T>(cx: &App, future: impl Future<Output = T> + Send + 'static) -> Task<T>
where
    T: Send + 'static,
{
    let handle = cx.global::<Runtime>().0.clone();
    cx.background_executor().spawn(async move {
        let mut task = OwnedTask(handle.spawn(future));
        match (&mut task.0).await {
            Ok(output) => output,
            // The runtime is dropped only as the app shuts down, when nothing waits for the
            // answer any more. The task then simply never finishes.
            Err(error) if error.is_cancelled() => std::future::pending().await,
            // A request that panicked is a bug, so its panic carries on to the caller.
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dropping_view_work_drops_a_quiet_reader() {
        let (started, ready) = tokio::sync::oneshot::channel();
        let (closed, dropped) = tokio::sync::oneshot::channel::<()>();
        let task = OwnedTask(tokio::spawn(async move {
            let _body = closed;
            let _ = started.send(());
            std::future::pending::<()>().await;
        }));
        ready.await.unwrap();
        drop(task);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), dropped)
                .await
                .unwrap()
                .is_err()
        );
    }
}

/// Run network work that should finish even if the originating view closes.
pub fn run<V: 'static, T: Send + 'static>(
    cx: &mut gpui::Context<V>,
    work: impl Future<Output = Result<T, String>> + Send + 'static,
    done: impl FnOnce(&mut V, Result<T, String>, &mut gpui::Context<V>) + 'static,
) {
    run_owned(cx, work, done).detach();
}

/// Apply the result to the view that started the request. Retain the task in that view
/// to cancel the network work when it closes or starts a replacement read.
pub fn run_owned<V: 'static, T: Send + 'static, E: Send + 'static>(
    cx: &mut gpui::Context<V>,
    work: impl Future<Output = Result<T, E>> + Send + 'static,
    done: impl FnOnce(&mut V, Result<T, E>, &mut gpui::Context<V>) + 'static,
) -> Task<()> {
    let pending = spawn(cx, work);
    cx.spawn(async move |this, cx| {
        let result = pending.await;
        this.update(cx, |page, cx| done(page, result, cx)).ok();
    })
}
