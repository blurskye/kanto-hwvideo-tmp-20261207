//! The frozen run project lease. A run's tool scope can select one authorized
//! directory; it can never be retargeted while the scope is running.
#[cfg(unix)]
use crate::projects::Directory;
#[cfg(unix)]
use std::sync::{Arc, OnceLock};

#[cfg(unix)]
tokio::task_local! { static RUN_OWNER: Option<Arc<crate::runs::coordinator::RunOwner>>; }

/// Execution composition supplies its existing physical claim; file effects
/// retain a clone so aborting the run waiter cannot release that claim early.
#[cfg(unix)]
pub(crate) async fn scope_run_owner<T>(
    owner: Option<Arc<crate::runs::coordinator::RunOwner>>,
    future: impl std::future::Future<Output = T>,
) -> T {
    RUN_OWNER.scope(owner, future).await
}

#[cfg(unix)]
tokio::task_local! { static PROJECT: Arc<OnceLock<(String, Arc<Directory>)>>; }

#[cfg(unix)]
pub fn selected_id() -> anyhow::Result<Option<String>> {
    PROJECT
        .try_with(|slot| slot.get().map(|(id, _)| id.clone()))
        .map_err(|_| anyhow::anyhow!("Project selection requires a running tool scope."))
}

/// Auto may acquire one existing grant; a running scope can never be retargeted.
#[cfg(unix)]
pub fn bind_selected(id: String, directory: Directory) -> anyhow::Result<()> {
    PROJECT
        .try_with(|slot| {
            if let Some((current, _)) = slot.get() {
                anyhow::ensure!(
                    current == &id,
                    "This run already selected a different project."
                );
            } else {
                slot.set((id, Arc::new(directory)))
                    .map_err(|_| anyhow::anyhow!("Project was already selected."))?;
            }
            Ok(())
        })
        .map_err(|_| anyhow::anyhow!("Project selection requires a running tool scope."))?
}

/// Run `future` with the given frozen project bound to this task.
#[cfg(unix)]
pub fn scope<T, E>(
    directory: Option<(String, Arc<Directory>)>,
    future: impl std::future::Future<Output = Result<T, E>>,
) -> impl std::future::Future<Output = Result<T, E>> {
    let slot = Arc::new(OnceLock::new());
    if let Some((id, directory)) = directory {
        let _ = slot.set((id, directory));
    }
    // File-authority revalidation runs here too. Allocate its original future
    // before the task-local wrapper so its full frame is not copied through
    // the scope constructor and poll stack on every pre-begin check.
    PROJECT.scope(slot, Box::pin(future))
}

/// The SAME native owner's Auto/frozen project slot across separate MCP HTTP
/// polls. Selection can bind once, never reconstruct or retarget each call.
#[cfg(unix)]
pub(crate) fn scope_retained<T, E>(
    slot: Arc<OnceLock<(String, Arc<Directory>)>>,
    future: impl std::future::Future<Output = Result<T, E>>,
) -> impl std::future::Future<Output = Result<T, E>> {
    PROJECT.scope(slot, Box::pin(future))
}

#[cfg(unix)]
pub fn with_project<T>(
    operation: impl FnOnce(&Directory) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    PROJECT
        .try_with(|project_directory| {
            operation(
                project_directory
                    .get()
                    .map(|(_, directory)| directory.as_ref())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "This run has no project folder, so file tools are unavailable."
                        )
                    })?,
            )
        })
        .map_err(|_| anyhow::anyhow!("Filesystem access requires a frozen run project."))?
}

#[cfg(unix)]
pub async fn file_operation<T: Send + 'static>(
    operation: impl FnOnce(&Directory) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
    let (_, project_directory) = captured_project()?;
    let permit = WORKERS.acquire().await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation(&project_directory)
    })
    .await?
}

/// Retain the actual native owner's frozen/Auto slot. Absence is an ownership
/// error, never permission to reopen a today's equal project descriptor.
#[cfg(unix)]
pub(crate) fn captured_slot() -> anyhow::Result<Arc<OnceLock<(String, Arc<Directory>)>>> {
    PROJECT
        .try_with(Arc::clone)
        .map_err(|_| anyhow::anyhow!("Native MCP requires its original project scope."))
}

#[cfg(unix)]
pub(crate) fn captured_project() -> anyhow::Result<(String, Arc<Directory>)> {
    PROJECT
        .try_with(|slot| slot.get().cloned())
        .ok()
        .flatten()
        .ok_or_else(|| {
            anyhow::anyhow!("This run has no project folder, so file tools are unavailable.")
        })
}

#[cfg(unix)]
pub(crate) fn is_container_home(id: &str) -> bool {
    #[cfg(target_os = "linux")]
    return id == crate::execution::engine::podman::HOME_PROJECT;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = id;
        false
    }
}

/// A private captured effect binding, constructed from the real run executor
/// and its frozen project scope, never from model arguments or current cwd.
#[cfg(unix)]
pub(crate) struct RunFileAuthority {
    database: crate::storage::db::Database,
    home_data_dir: Option<std::path::PathBuf>,
    handles: crate::resources::RuntimeHandles,
    request: crate::runs::context::AdmittedRunRequest,
    chat_id: i64,
    run_id: String,
    project_id: String,
    directory: Arc<Directory>,
    run_owner: Option<Arc<crate::runs::coordinator::RunOwner>>,
    effect_authority: Option<super::effect::LiveAuthority>,
}

#[cfg(unix)]
impl RunFileAuthority {
    pub(crate) fn capture(
        database: &crate::storage::db::Database,
        handles: &crate::resources::RuntimeHandles,
        request: &crate::runs::context::AdmittedRunRequest,
        chat_id: i64,
        run_id: &str,
    ) -> anyhow::Result<Self> {
        let (project_id, directory) = captured_project()?;
        let run_owner = RUN_OWNER.try_with(Clone::clone).ok().flatten();
        let effect_authority = crate::tools::dispatch::current_effect_authority();
        #[cfg(not(any(test, feature = "test-support")))]
        anyhow::ensure!(
            run_owner.is_some() && effect_authority.is_some(),
            "Original run/tool physical owner is unavailable; no file mutation began."
        );
        Ok(Self {
            database: database.clone(),
            home_data_dir: None,
            handles: handles.clone(),
            request: request.clone(),
            chat_id,
            run_id: run_id.to_owned(),
            project_id,
            directory,
            run_owner,
            effect_authority,
        })
    }

    pub(crate) fn with_home_data_dir(mut self, data_dir: &std::path::Path) -> Self {
        if is_container_home(&self.project_id) {
            self.home_data_dir = Some(data_dir.to_owned());
        }
        self
    }

    /// Intersect a captured hook permit with this SAME physical owner's final
    /// pre-begin check. No live authority wait is permitted after physical begin.
    pub(crate) fn with_pre_begin_check(mut self, check: super::effect::LiveAuthority) -> Self {
        let original = self.effect_authority.take();
        self.effect_authority = Some(Arc::new(move || {
            let original = original.clone();
            let check = check.clone();
            Box::pin(async move {
                if let Some(original) = original {
                    original().await?;
                }
                check().await
            })
        }));
        self
    }

    fn revalidate(&self) -> impl std::future::Future<Output = anyhow::Result<()>> + '_ {
        // Task-local selection does not propagate into spawn_blocking. Install
        // ONLY the descriptor/id captured above for existing durable checks.
        scope(
            Some((self.project_id.clone(), Arc::clone(&self.directory))),
            async {
                crate::policy::access::require_effect(
                    crate::policy::access::captured(&self.request)?,
                    crate::policy::access::Effect::ScopedFileEdit,
                )?;
                anyhow::ensure!(
                    self.request.mode != kanto_contracts::runs::AgentRunMode::Plan,
                    "Planning mode cannot mutate project files."
                );
                let (_, stored, _, _, _) =
                    crate::runs::service::load_execution(&self.database, &self.run_id)
                        .await?
                        .ok_or_else(|| anyhow::anyhow!("Run authority is unavailable."))?;
                let mut admitted = self.request.clone();
                // Backend Auto resolution may freeze this one previously-unbound
                // directory; no other immutable admitted field may be substituted.
                if admitted.project_directory_id.is_none() && !is_container_home(&self.project_id) {
                    admitted.project_directory_id = Some(self.project_id.clone());
                }
                anyhow::ensure!(
                    stored == admitted,
                    "File mutation does not match the immutable admitted run request."
                );
                let principal =
                    crate::tools::dispatch::authorize(&self.database, &self.request, self.chat_id)
                        .await?;
                crate::tools::dispatch::authorize_project(
                    &self.database,
                    self.home_data_dir.as_deref(),
                    principal,
                    &self.request,
                )
                .await?;
                // Last durable read follows identity/root-resolution waits. This
                // owner has no shared cancellation mutex: durable cancellation is
                // observed here; it is not made atomic with arbitrary host IO.
                crate::policy::access::require_bound(
                    &self.database,
                    &self.request,
                    &self.run_id,
                    self.chat_id,
                )
                .await?;
                // Captured tool/hook authority follows the identity and descriptor
                // waits. It belongs to this owner's pre-begin check, not begun IO.
                if let Some(check) = &self.effect_authority {
                    check().await?;
                }
                // require_bound itself awaits current-grant lookups after loading
                // status. Cancellation during those reads must not use that older
                // Running observation as the final physical-start check.
                anyhow::ensure!(
                    crate::runs::lifecycle::status(&self.database, &self.run_id).await?
                        == Some(kanto_contracts::runs::RunLifecycleState::Running),
                    "Run stopped; no file mutation began."
                );
                Ok(())
            },
        )
    }

    pub(crate) async fn mutate<T: Send + 'static>(
        self,
        operation: impl FnOnce(&Directory) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let lifecycle = Arc::clone(&self.handles.lifecycle);
        let directory = Arc::clone(&self.directory);
        let run_id = self.run_id.clone();
        let captured = Arc::new(self);
        let authority: super::effect::LiveAuthority = Arc::new(move || {
            let captured = Arc::clone(&captured);
            Box::pin(async move {
                // Also retain the real run owner through this authority capture.
                let _owner = &captured.run_owner;
                captured.revalidate().await
            })
        });
        super::effect::mutate(lifecycle, Some(run_id), directory, authority, operation).await
    }
}
