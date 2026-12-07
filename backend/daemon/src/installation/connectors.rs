//! Narrow installation assembly. Root lifecycle owns start/recovery/stop and
//! supplies its one coordinator callback; this leaf creates no scheduler/loop.
use kanto_runtime::{
    integrations::communication::{ConnectorRuntime, SettingsConnectorHttp},
    resources::RuntimeResources,
    runs::{
        admission::delegated_connectors::{DelegatedConnectorAdmission, StartAccepted},
        coordinator::RunContext,
    },
};
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock, Weak},
};

/// Additional roots MUST be actual private engine/history/artifact custody roots
/// not already under resources.data_dir's credential or SQLite directories.
/// The supplied StartAccepted must retain AcceptedConnectorRun::context() and
/// guarded_project() through the existing coordinator owner/lease.
#[cfg(unix)]
pub async fn assemble(
    resources: RuntimeResources,
    context: &RunContext<'_>,
    start: StartAccepted,
    additional_private_roots: &[PathBuf],
) -> anyhow::Result<Arc<ConnectorRuntime>> {
    anyhow::ensure!(
        !resources.handles.lifecycle.is_stopping(),
        "Runtime stopped before connector assembly."
    );
    let mut roots = vec![
        resources.data_dir.clone(),
        resources.handles.blobs.root().to_owned(),
        resources.store.credential_custody_dir(&resources.data_dir),
    ];
    for file in [
        Some(resources.credential_store.path()),
        Some(resources.credentials.path()),
    ]
    .into_iter()
    .flatten()
    {
        roots.push(
            file.parent()
                .ok_or_else(|| anyhow::anyhow!("Protected runtime file has no custody directory."))?
                .to_owned(),
        );
    }
    roots.extend(resources.vault_file_root()?);
    roots.extend_from_slice(additional_private_roots);
    let protection = async {
        let data_dir = resources.data_dir.clone();
        let (send, receive) = tokio::sync::oneshot::channel();
        // A metadata call might never return. The thread owns only paths, so
        // neither runtime shutdown nor installation custody needs to join it.
        std::thread::Builder::new()
            .name("protected-file-scan".into())
            .spawn(move || {
                let _ = send.send(
                    kanto_runtime::projects::files::protection::ProtectedFiles::capture_with_bot_projects(
                        &roots, &data_dir,
                    ),
                );
            })?;
        tokio::time::timeout(std::time::Duration::from_secs(2), receive).await??
    }
    .await;
    let mut admission =
        DelegatedConnectorAdmission::from_context(resources.clone(), context, start)?;
    match protection {
        Ok(protection) => admission = admission.with_file_protection(protection),
        Err(error) => {
            eprintln!("Delegated file tools are disabled: protected runtime files could not be inspected ({error}). Ordinary chats remain available.")
        }
    }
    let admission = Arc::new(admission);
    let http = Arc::new(SettingsConnectorHttp::new(
        kanto_runtime::configuration::network::NetworkSettings::new(
            resources.store.database.clone(),
            resources.credentials.clone(),
        ),
    ));
    let early = resources.clone();
    let final_writer = resources.clone();
    let runtime = ConnectorRuntime::new(
        resources.store.database.clone(),
        resources.credentials.clone(),
        resources.handles.lifecycle.clone(),
        http,
        admission.clone(),
    )
    .with_notification_gate(Arc::new(move |invocation| {
        let resources = early.clone();
        Box::pin(async move {
            kanto_runtime::hooks::require_notification_effect(&resources, &invocation).await
        })
    }))
    .with_notification_claim_gate(Arc::new(move |tx, invocation| {
        let resources = final_writer.clone();
        Box::pin(async move {
            kanto_runtime::hooks::require_notification_effect_in(&resources, tx, invocation).await
        })
    }));
    Ok(Arc::new(runtime))
}
/// Compose actual capabilities before router/discovery startup. The captured
/// resources/admission keep the original installation, not a cyclic adapter
/// registry or a second runtime. Every later API/task context sees these hooks.
#[cfg(target_os = "linux")]
pub(crate) async fn install(
    mut resources: RuntimeResources,
) -> anyhow::Result<(RuntimeResources, Arc<ConnectorRuntime>)> {
    // Both ordinary and delegated captures see the SAME installed adapter.
    // The weak slot closes the adapter -> admission -> adapter cycle; it never
    // substitutes a transport. Discovery retains the real root until shutdown.
    let slot: Arc<OnceLock<Weak<ConnectorRuntime>>> = Arc::new(OnceLock::new());
    let notify = slot.clone();
    let mut hooks = kanto_runtime::hooks_effects::command_installation(resources.clone());
    hooks.notification = Some(Arc::new(move |dispatch| {
        let runtime = notify.get().and_then(Weak::upgrade);
        Box::pin(async move {
            let runtime = runtime.ok_or_else(|| {
                anyhow::anyhow!("Installed connector notification owner is unavailable.")
            })?;
            let adapter = kanto_runtime::hooks_effects::notification_adapter(runtime);
            adapter(dispatch).await
        })
    }));
    resources.hook_installation = Some(hooks);
    let context = resources.run_context();
    let start: StartAccepted = Arc::new(kanto_runtime::runs::coordinator::start_accepted_connector);
    let installed = assemble(resources.clone(), &context, start, &[]).await?;
    slot.set(Arc::downgrade(&installed))
        .map_err(|_| anyhow::anyhow!("Connector notification owner was already installed."))?;
    Ok((resources, installed))
}

/// Hook enable and test preview read the installed hook capabilities from the
/// router. Every production composition must carry them, or those routes report
/// every event as unsupported.
#[cfg(target_os = "linux")]
pub(crate) fn with_hook_capabilities(
    app: dioxus::server::axum::Router,
    resources: &RuntimeResources,
) -> dioxus::server::axum::Router {
    match &resources.hook_installation {
        Some(hooks) => app.layer(dioxus::server::axum::Extension(hooks.clone())),
        None => app,
    }
}
