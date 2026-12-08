//! Project scope helpers for run tests.
pub(crate) use kanto_runtime::projects::lease::{bind_selected, selected_id};

pub(crate) async fn scope<T>(
    resources: &crate::resources::RuntimeResources,
    request: &crate::agent_runtime::AdmittedRunRequest,
    future: impl std::future::Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    let directory = match (
        request.execution_principal(),
        request.project_directory_id(),
    ) {
        (Some(principal), Some(id)) => Some((
            id.to_owned(),
            std::sync::Arc::new(
                kanto_runtime::projects::Projects::new(resources.store.database.clone())
                    .open_frozen(principal, id)
                    .await?,
            ),
        )),
        (_, None) => None,
        _ => anyhow::bail!("This run has no project."),
    };
    kanto_runtime::projects::lease::scope(directory, future).await
}
