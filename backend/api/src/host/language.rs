//! Supplied installed-runtime composition, not a request-local parser factory.
use super::{axum, HttpState, Router, RuntimeResources};
use anyhow::{ensure, Context, Result};
use kanto_runtime::{
    projects::language::LanguageService,
    resources::{OwnedWork, RuntimeLifecycle},
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

#[derive(Clone)]
pub struct LanguageRuntime(Arc<InstalledLanguage>);
struct InstalledLanguage {
    owner: Arc<LanguageService>,
    lifecycle: Arc<RuntimeLifecycle>,
    maintenance: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    cleanup_failed: AtomicBool,
    started: AtomicBool,
}
impl LanguageRuntime {
    /// Exactly once at daemon composition, before any router is cloned. The
    /// verified installation identity comes from HttpState, not selected UI
    /// machine state. All transports receive this instance via the same router.
    pub fn new(resources: &RuntimeResources, security: &HttpState) -> Result<Self> {
        ensure!(
            resources.data_dir == security.data_dir,
            "Language servers can't be managed from here."
        );
        ensure!(
            !security.runtime_id.is_empty(),
            "Language runtime identity is missing."
        );
        let owner = Arc::new(LanguageService::new(
            security.runtime_id.clone(),
            resources.store.database.clone(),
            resources.data_dir.clone(),
            resources.handles.lifecycle.clone(),
        ));
        // The agent's code tools use these same servers, not a second set.
        resources
            .handles
            .language
            .set(owner.clone())
            .map_err(|_| anyhow::anyhow!("Language service is already installed."))?;
        Ok(Self(Arc::new(InstalledLanguage {
            owner,
            lifecycle: resources.handles.lifecycle.clone(),
            maintenance: tokio::sync::Mutex::new(None),
            cleanup_failed: AtomicBool::new(false),
            started: AtomicBool::new(false),
        })))
    }
    /// Extension extraction deliberately has no fallback. Cloning this router
    /// (HTTP, private Unix, Iroh RPC, in-process SSR) shares the exact same Arc.
    pub fn attach(&self, router: Router) -> Router {
        router.layer(axum::Extension(self.0.owner.clone()))
    }
    /// Start after fallible ingress startup. RuntimeLifecycle retains task and
    /// installation lease ownership; no unregistered detached interval task.
    pub fn start(&self) -> Result<()> {
        ensure!(
            !self.0.started.swap(true, Ordering::AcqRel),
            "Language maintenance already started."
        );
        let mut maintenance = self
            .0
            .maintenance
            .try_lock()
            .context("Language server cleanup is in progress.")?;
        let installed = self.0.clone();
        let task = self
            .0
            .lifecycle
            .spawn(OwnedWork::Effect, None, async move {
                loop {
                    tokio::select! {
                        _ = installed.lifecycle.wait_for_stop() => break,
                        _ = tokio::time::sleep(Duration::from_secs(30)) => {
                            if installed.owner.maintenance().await.is_err() {
                                // Do not log request content, server stderr or config.
                                eprintln!("Language server cleanup failed.");
                            }
                        }
                    }
                }
            })
            .context("The server stopped before language server cleanup.")?;
        *maintenance = Some(task);
        Ok(())
    }
    /// Called while the daemon still holds canonical resources/executor/lease.
    /// Timeout or failed join is an error, not proof of physical server cleanup.
    pub async fn shutdown(&self, bound: Duration) -> Result<()> {
        let deadline = tokio::time::Instant::now() + bound;
        // A second clone cannot report success while the actual owner still
        // awaits cleanup. Process-stop retries remain owned by the service.
        let mut maintenance = tokio::time::timeout_at(deadline, self.0.maintenance.lock())
            .await
            .context("Language server cleanup timed out.")?;
        let joining = async {
            let Some(task) = maintenance.as_mut() else {
                return Ok(());
            };
            let joined = match tokio::time::timeout_at(deadline, &mut *task).await {
                Ok(joined) => {
                    *maintenance = None;
                    joined.context("Language maintenance was forced or panicked.")
                }
                Err(_) => {
                    task.abort();
                    Err(anyhow::anyhow!("Language maintenance join timed out."))
                }
            };
            // Record failure before the other half of join can yield again.
            if joined.is_err() {
                self.0.cleanup_failed.store(true, Ordering::Release);
            }
            joined
        };
        // A failed/timed-out service stop must not skip maintenance cleanup,
        // and a failed maintenance join must not skip the service stop.
        let (stopped, joined) = tokio::join!(
            async {
                tokio::time::timeout_at(deadline, self.0.owner.shutdown())
                    .await
                    .context("Language server cleanup timed out.")?
            },
            joining,
        );
        let result = match (stopped, joined) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(error), Err(join_error)) => Err(error.context(format!(
                "Language maintenance cleanup also failed: {join_error:#}"
            ))),
        };
        result?;
        ensure!(
            !self.0.cleanup_failed.load(Ordering::Acquire),
            "An earlier language server cleanup didn't finish. Restart the server."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
