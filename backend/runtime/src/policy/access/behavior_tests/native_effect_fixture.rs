//! Fixture-only installation of the ORIGINAL accepted native effect scope.
//! This same leaf is exported under `test-support`; no authority constructor,
//! hook registry, SQL, provider loop or generic production command API is added.
use crate::{
    identity::caller::AuthenticatedCaller, projects::lease, resources::RuntimeResources,
    runs::context::AdmittedRunRequest,
};
use anyhow::{ensure, Result};
use std::{future::Future, sync::Arc};

/// Compose direct-dispatch fixtures without looking for an OS credential key.
#[cfg(unix)]
pub async fn in_memory_resources(data_dir: &std::path::Path) -> Result<RuntimeResources> {
    use crate::{credentials::store::CredentialStore, storage::installed::DurableStore};

    let store = DurableStore::connect_at("sqlite::memory:", data_dir).await?;
    let credentials = CredentialStore::open_with_vault(
        data_dir.join("kanto.sqlite3"),
        Some(store.database.vault()?.clone()),
    )?;
    RuntimeResources::from_store_and_credential_store(store, credentials, data_dir)
}

/// The future uses the existing tool adapter. It cannot install a newer capture
/// or claim that equal principal/snapshot bytes are accepted execution authority.
#[cfg(unix)]
pub async fn scope<T>(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    request: &AdmittedRunRequest,
    run: &str,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    ensure!(
        caller.runtime_matches(resources),
        "Native fixture caller belongs to another runtime."
    );
    let context = resources
        .run_context()
        .with_authenticated_admission(caller.clone());
    caller.require_original_context(&context, caller.principal())?;
    let _admission = caller
        .admit_for(
            &resources.store.database,
            caller.principal().user_id(),
            &resources.credentials,
        )
        .await?;
    let (status, stored, _, _, _) =
        crate::runs::service::load_execution(&resources.store.database, run)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Native fixture requires its original accepted run."))?;
    ensure!(
        status == kanto_contracts::runs::RunLifecycleState::Running
            && stored == *request
            && request.execution_principal() == Some(caller.principal().user_id()),
        "Native fixture differs from the stored Running request."
    );
    crate::policy::access::require_bound(
        &resources.store.database,
        request,
        run,
        request.chat_id(),
    )
    .await?;
    ensure!(request.connector_delegation.is_none(),
        "Connector native effects require their existing protected connector custody, not an ordinary fixture scope.");
    let owner = crate::runs::coordinator::try_acquire_run_owner(&resources.data_dir, run)?
        .ok_or_else(|| anyhow::anyhow!("Original native run is already physically owned."))?;
    let project = match request.project_directory_id() {
        Some(id) => Some((
            id.to_owned(),
            Arc::new(
                crate::tools::dispatch::open_run_directory(
                    &resources.store.database,
                    Some(&resources.data_dir),
                    caller.principal().user_id(),
                    id,
                    request,
                )
                .await?,
            ),
        )),
        None => None, // An unbound run cannot add project authority later.
    };
    // The installed dependency set is copied, never a synthetic/default empty
    // event installation. All three scopes retain this SAME physical run claim.
    let installation = context.admission_hook_installation()?.cloned();
    lease::scope_run_owner(
        Some(owner.clone()),
        Box::pin(lease::scope(project.clone(), async {
            let hooks = match installation {
                Some(installation) => Some(
                    crate::hooks::native::load_with_project(
                        resources,
                        request,
                        run,
                        &installation,
                        project,
                    )
                    .await?
                    .retain_owner(Some(owner)),
                ),
                None => {
                    crate::hooks::native::absent(&resources.store.database, request, run).await?;
                    None
                }
            };
            crate::hooks::native::scope(hooks, future).await
        })),
    )
    .await
}
