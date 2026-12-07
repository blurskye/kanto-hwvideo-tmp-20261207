//! Local indexing and erasure, called only by the installation's blocking worker.
use crate::{
    credentials::store::CredentialStore,
    memory::{embedding, service::embedding_text, vector_store},
    resources::RuntimeLifecycle,
    storage::db::{queries::memory as queries, Database},
};
use std::path::Path;

pub(super) async fn process_pending(
    database: &Database,
    root: &Path,
    credential_store: &CredentialStore,
    lifecycle: &RuntimeLifecycle,
    limit: usize,
) -> anyhow::Result<usize> {
    anyhow::ensure!(
        (1..=100).contains(&limit),
        "Embedding job limit must be between 1 and 100."
    );
    let mut committed = 0;
    // A full batch of unready upserts must never starve erasure.
    for action in ["delete", "upsert"] {
        let jobs = queries::pending_embedding_jobs(database, action, limit).await?;
        if action == "upsert"
            && !jobs.is_empty()
            && (vector_store::backend_status(credential_store).is_err()
                || !lifecycle.local_embedding.ready(root))
        {
            continue;
        }
        for job in jobs {
            if lifecycle.is_stopping() {
                return Ok(committed);
            }
            let descriptor = &job.embedding_space;
            let version = job.memory_version.max(0) as u64;
            if !queries::lease_embedding_job(database, &job.id).await? {
                continue;
            }
            let result = async {
                let dimensions = embedding::dimensions(descriptor)
                    .ok_or_else(|| anyhow::anyhow!("Embedding descriptor is not registered."))?;
                if action == "upsert" {
                    let text = embedding_text(
                        &job.folder,
                        job.applies_when.as_deref(),
                        &job.title,
                        &job.content,
                    );
                    let vector = lifecycle
                        .local_embedding
                        .embed(root, descriptor, vec![text])?
                        .into_iter()
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Embedding model returned no vector."))?;
                    // Recheck after inference, not just when the batch was selected.
                    if !queries::local_embedding_current(database, &job.id).await? {
                        return Ok(false);
                    }
                    vector_store::upsert(
                        credential_store,
                        root,
                        descriptor,
                        dimensions,
                        &job.memory_id,
                        version,
                        vector,
                    )?;
                    // A concurrent edit/forget may have superseded this version during disk I/O.
                    if !queries::local_embedding_current(database, &job.id).await? {
                        vector_store::delete_versions(
                            credential_store,
                            root,
                            descriptor,
                            dimensions,
                            &job.memory_id,
                            version..=version,
                        )?;
                        return Ok(false);
                    }
                }
                vector_store::delete_versions(
                    credential_store,
                    root,
                    descriptor,
                    dimensions,
                    &job.memory_id,
                    1..=version.saturating_sub(1),
                )?;
                Ok::<_, anyhow::Error>(true)
            }
            .await;
            match result {
                Ok(published) => {
                    let generation = format!("{}:{}", job.memory_id, version);
                    queries::finish_embedding_job(
                        database,
                        &job.id,
                        published.then_some(generation.as_str()),
                        None,
                    )
                    .await?;
                    committed += usize::from(published);
                }
                Err(error) => {
                    let error = error.to_string().chars().take(500).collect::<String>();
                    queries::finish_embedding_job(database, &job.id, None, Some(&error)).await?;
                }
            }
        }
    }
    Ok(committed)
}
