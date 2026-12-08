//! Installation-owned processing of the existing local embedding queue.
mod local;
use crate::runs::coordinator::RunContext;
use std::time::Duration;

const BATCH_SIZE: usize = 4;
const IDLE_INTERVAL: Duration = Duration::from_secs(1);

pub struct Worker {
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Worker {
    pub fn start(context: &RunContext<'_>) -> Self {
        let database = context.database.clone();
        let data_dir = context.data_dir.clone();
        let credential_store = context.credential_store.clone();
        let credentials = context.credentials.clone();
        let lifecycle = context.handles.lifecycle.clone();
        let executor = tokio::runtime::Handle::current();
        let task = tokio::spawn(async move {
            while !lifecycle.is_stopping() {
                // Erasure is independent of indexing consent. The provider
                // queue itself admits upserts only in an active records mode.
                let provider_db = database.clone();
                let provider_root = data_dir.clone();
                let provider_credential_store = credential_store.clone();
                let custody = credentials.clone();
                let provider_owner = lifecycle.clone();
                let Some(provider_batch) =
                    lifecycle.spawn(crate::resources::OwnedWork::Effect, None, async move {
                        super::embedding::provider::process_pending(
                            &provider_db,
                            &provider_root,
                            &provider_credential_store,
                            &custody,
                            &provider_owner,
                            BATCH_SIZE,
                        )
                        .await
                    })
                else {
                    break;
                };
                match provider_batch.await {
                    Ok(Ok(_)) => {}
                    _ => tracing::warn!("Memory provider embedding batch did not complete"),
                }

                let db = database.clone();
                let root = data_dir.clone();
                let settings = credential_store.clone();
                let owner = lifecycle.clone();
                let executor = executor.clone();
                // Erasure runs in every mode, without loading MiniLM. Only
                // current, consented upserts can be selected and leased.
                let Some(batch) = lifecycle.spawn_blocking_effect(None, move || {
                    executor.block_on(local::process_pending(
                        &db, &root, &settings, &owner, BATCH_SIZE,
                    ))
                }) else {
                    break;
                };
                match batch.await {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => tracing::warn!(%error, "Memory embedding batch failed"),
                    Err(error) => tracing::error!(%error, "Memory embedding batch panicked"),
                }
                tokio::select! {
                    _ = tokio::time::sleep(IDLE_INTERVAL) => {}
                    _ = lifecycle.wait_for_stop() => break,
                }
            }
        });
        Self { task: Some(task) }
    }

    pub async fn stop(mut self, bound: Duration) -> bool {
        let Some(mut task) = self.task.take() else {
            return true;
        };
        match tokio::time::timeout(bound, &mut task).await {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                tracing::error!(%error, "Memory embedding loop ended abnormally");
                false
            }
            Err(_) => {
                task.abort();
                let _ = task.await;
                false
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests;
