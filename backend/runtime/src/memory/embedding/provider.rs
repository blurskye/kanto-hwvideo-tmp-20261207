//! Opt-in provider embeddings using the memory queue and shared provider limits.
use crate::{
    configuration::network::{HttpDispatchEffect, HttpDispatchGuard},
    credentials::CredentialCustody,
    providers::{
        adapter::{EmbeddingOutput, MediaCall},
        adapters::openai::embeddings,
        data::AdapterClient,
        pools,
        usage_reporting::{AttemptObservation, UsageReporting},
    },
    resources::{OwnedWork, RuntimeLifecycle},
    storage::db::{queries::memory::provider_embeddings as queries, Database},
};
use kanto_contracts::{
    memory::{EmbeddingDescriptor, ProviderEmbeddingConsent},
    providers::{
        operations::ProviderOperation,
        pools::{CapabilityRequirements, ModelSelection},
        usage::reporting::*,
    },
};
use sha2::{Digest, Sha256};
use std::{future::Future, pin::Pin, sync::Arc};

pub fn validate_binding(binding: &ProviderEmbeddingConsent) -> anyhow::Result<()> {
    anyhow::ensure!(
        binding.provider_id == "openai"
            && !binding.account_id.is_empty()
            && binding.account_id.len() <= 200
            && binding.consented_revision > 0,
        "Unsupported embedding binding."
    );
    let max = crate::providers::adapters::openai::embeddings::max_dimensions(&binding.model_id)
        .ok_or_else(|| anyhow::anyhow!("Unsupported embedding model."))?;
    anyhow::ensure!(
        (1..=max).contains(&binding.dimensions),
        "Invalid embedding dimensions."
    );
    Ok(())
}
pub fn space_id(principal: &str, binding: &ProviderEmbeddingConsent) -> anyhow::Result<String> {
    validate_binding(binding)?;
    Ok(format!(
        "provider-{}",
        data_encoding::HEXLOWER.encode(&Sha256::digest(serde_json::to_vec(&(principal, binding))?))
    ))
}
fn selection(binding: &ProviderEmbeddingConsent) -> ModelSelection {
    ModelSelection::Direct {
        provider_id: binding.provider_id.clone(),
        account_id: binding.account_id.clone(),
        model_id: binding.model_id.clone(),
        protocol: binding.protocol,
    }
}

/// Only observed, enabled, credential-bearing owned accounts. No provider call.
pub async fn descriptors(
    database: &Database,
    data_dir: &std::path::Path,
    principal: &crate::identity::Principal,
    lifecycle: &Arc<RuntimeLifecycle>,
) -> anyhow::Result<Vec<EmbeddingDescriptor>> {
    let saved = crate::storage::db::queries::settings_context_memory::settings(
        database,
        principal.user_id(),
    )
    .await?;
    let root = data_dir.to_path_buf();
    let owner = lifecycle.clone();
    let ready =
        match lifecycle.spawn_blocking_effect(None, move || owner.local_embedding.ready(&root)) {
            Some(task) => task.await.unwrap_or(false),
            None => false,
        };
    let mut choices = vec![super::descriptor(ready)];
    let reusable = if let Some(id) = saved
        .settings
        .embedding_descriptor
        .as_deref()
        .filter(|_| saved.settings.provider_embedding.is_some())
    {
        let mut tx = database.transaction().await?;
        let space = queries::space_in(&mut tx, id).await?;
        let live=crate::storage::db::queries::memory::original_operations::require_original_authority_in(&mut tx,&space.settings_operation,principal.user_id()).await.is_ok();
        tx.rollback().await?;
        live
    } else {
        false
    };
    for account in crate::providers::accounts::observation::owned_accounts(
        database,
        principal.user_id(),
        "openai",
    )
    .await?
    .into_iter()
    .take(100)
    {
        if !account.enabled || !account.credential_present {
            continue;
        }
        let Ok((_, observation)) = crate::providers::accounts::scoped::account_observation(
            database,
            principal.user_id(),
            "openai",
            &account.id,
        )
        .await
        else {
            continue;
        };
        for model in observation
            .models
            .iter()
            .filter(|m| m.supports(ProviderOperation::Embeddings))
        {
            let Some(dimensions) =
                crate::providers::adapters::openai::embeddings::max_dimensions(&model.id)
            else {
                continue;
            };
            let mut consent = ProviderEmbeddingConsent {
                provider_id: "openai".into(),
                account_id: account.id.clone(),
                model_id: model.id.clone(),
                protocol: model.protocol,
                dimensions,
                consented_revision: saved
                    .revision
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("Memory revision exhausted."))?,
            };
            if let Some(current) = saved
                .settings
                .provider_embedding
                .as_ref()
                .filter(|_| reusable)
                .filter(|b| {
                    b.account_id == consent.account_id
                        && b.model_id == consent.model_id
                        && b.protocol == consent.protocol
                })
            {
                consent = current.clone();
            }
            choices.push(EmbeddingDescriptor {
                id: space_id(principal.user_id(), &consent)?,
                label: format!("{} / {}", model.name, account.label),
                source: "OpenAI · provider request".into(),
                dimensions: consent.dimensions,
                ready: true,
                provider: Some(consent),
            });
        }
    }
    Ok(choices)
}

struct Dispatch {
    database: Database,
    lifecycle: Arc<RuntimeLifecycle>,
    request: queries::Request,
    accepted: pools::AcceptedSelection,
    reserved: pools::ReservedOperation,
    authority: Option<crate::projects::effect::LiveAuthority>,
}
impl Dispatch {
    async fn check(&self) -> anyhow::Result<()> {
        if let Some(authority) = &self.authority {
            authority().await?;
        }
        anyhow::ensure!(
            !self.lifecycle.is_stopping(),
            "Embedding runtime is stopping."
        );
        pools::check_owned_dispatch(
            &self.database,
            &self.accepted,
            &self.reserved,
            &pools::Owner::MemoryEmbedding(self.request.id.clone()),
        )
        .await
    }
    async fn send(&self) -> anyhow::Result<()> {
        self.check().await?;
        let mut tx = self.database.write_transaction().await?;
        pools::begin_owned_dispatch_in(
            &mut tx,
            &self.accepted,
            &self.reserved,
            &pools::Owner::MemoryEmbedding(self.request.id.clone()),
        )
        .await?;
        queries::dispatch_in(&mut tx, &self.request.id, &self.request.principal_id).await?;
        anyhow::ensure!(
            !self.lifecycle.is_stopping(),
            "Embedding runtime stopped before dispatch."
        );
        tx.commit().await
    }
}
impl HttpDispatchGuard for Dispatch {
    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.send())
    }
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.check())
    }
    fn authorize_effect(
        &self,
        effect: HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            if effect == HttpDispatchEffect::Current {
                self.check().await
            } else {
                self.send().await
            }
        })
    }
}

fn observation(
    request: &queries::Request,
    reserved: &pools::ReservedOperation,
) -> AttemptObservation {
    let now = crate::providers::usage_reporting::now();
    let route = &reserved.route;
    AttemptObservation {
        principal_id: request.principal_id.clone(),
        attempt: AttemptView {
            logical_id: request.id.clone(),
            attempt_id: reserved.id.clone(),
            revision: 0,
            logical_started_at: now,
            started_at: now,
            observed_at: now,
            run_id: request.run_id.clone(),
            project_id: None,
            agent_id: None,
            operation: "embeddings".into(),
            origin: if request.run_id.is_some() {
                Origin::Tool
            } else {
                Origin::Other
            },
            route: Route {
                provider_id: route.provider_id.clone(),
                account_id: route.account_id.clone(),
                account_label: route.account_id.clone(),
                model_id: route.model_id.clone(),
                protocol: route.protocol.label().into(),
                pool_id: None,
                alias_id: None,
                pool_revision: None,
                requested_tier: None,
                observed_tier: None,
            },
            outcome: Outcome::Pending,
            duration_ms: None,
            first_token_ms: None,
            generation_ms: None,
            tokens: Tokens::default(),
            costs: vec![],
            cost_parts: None,
            failover_reason: None,
        },
    }
}

async fn execute(
    database: &Database,
    custody: &CredentialCustody,
    lifecycle: &Arc<RuntimeLifecycle>,
    request: &queries::Request,
    text: String,
    authority: Option<crate::projects::effect::LiveAuthority>,
) -> anyhow::Result<EmbeddingOutput> {
    let (space, model) = {
        let mut tx = database.transaction().await?;
        let (_, space, model) =
            queries::require_request_in(&mut tx, &request.id, &request.principal_id).await?;
        tx.rollback().await?;
        (space, model)
    };
    let binding = &space.consent;
    let texts = vec![text];
    let input = embeddings::preflight(&binding.model_id, &texts, binding.dimensions)
        .map_err(|_| anyhow::anyhow!("Invalid provider embedding input; nothing was sent."))?;
    let transport = crate::providers::inference::network::capture(
        database,
        custody,
        custody.operations(),
        &space.principal,
        &binding.provider_id,
        Some(&binding.account_id),
    )
    .await?;
    let accepted = pools::accept_selection(
        database,
        &space.principal,
        selection(binding),
        pools::EngineRouting::ExactOnly,
    )
    .await?;
    pools::synchronize_usage_quota(
        database,
        &space.principal,
        &binding.provider_id,
        &binding.account_id,
        crate::providers::usage_reporting::now(),
    )
    .await?;
    let required = CapabilityRequirements {
        operation: ProviderOperation::Embeddings,
        input_tokens: texts[0].len() as u64,
        output_tokens: 0,
        input_modalities: vec![],
        output_modalities: vec![],
        tools: false,
        forced_tool_choice: false,
        reasoning: None,
    };
    let owner = pools::Owner::MemoryEmbedding(request.id.clone());
    // Shared route commitment and Pending usage are atomic; there is no private
    // embedding budget, fallback account or provider retry loop.
    let (reserved, mut usage) = {
        let mut tx = database.write_transaction().await?;
        let reserved = pools::reserve_owned_in(
            &mut tx,
            &accepted,
            &owner,
            &request.id,
            &required,
            &pools::Continuity::Portable { preferred: None },
            crate::providers::usage_reporting::now(),
        )
        .await?;
        let usage = observation(request, &reserved);
        UsageReporting::record_attempt_in(&mut tx, &usage).await?;
        tx.commit().await?;
        (reserved, usage)
    };
    let dispatch = Arc::new(Dispatch {
        database: database.clone(),
        lifecycle: lifecycle.clone(),
        request: request.clone(),
        accepted,
        reserved,
        authority,
    });
    let result = async {
        if let Some(run)=&request.run_id {crate::tasks::limits::reserve_model(database,run).await?;}
        let operation=tokio::select! {biased; _=lifecycle.wait_for_stop()=>anyhow::bail!("Embedding runtime stopped."), lock=custody.operations().clone().lock_owned()=>lock};
        let refresh=custody.try_lock_account(&binding.account_id).map_err(|_|anyhow::anyhow!("Embedding account is busy; nothing was sent."))?;
        let locks=crate::providers::operations::media::RefreshLocks::held(operation,refresh);
        dispatch.check().await?;
        let credential = crate::credentials::service::credential(
            database,
            custody.store(),
            &binding.account_id,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Embedding credential is unavailable."))?;
        let adapter=crate::providers::adapters::account_adapter(database,&binding.provider_id,Some(&binding.account_id)).await.map_err(|_|anyhow::anyhow!("Embedding adapter is unavailable."))?;
        let client=AdapterClient::from_captured(transport,database.clone(),adapter).with_dispatch_guard(dispatch.clone());
        let call=MediaCall {client:&client,model:&model,credential:&credential,locks:&locks};
        let outcome = adapter.embed(call, input).await;
        locks.release();
        outcome.map_err(anyhow::Error::from)
    }.await;
    // Even revoked callers must settle received usage. Authority gates the
    // publication below, never erases a paid provider's actual outcome.
    let mut tx = database.write_transaction().await?;
    let actual = queries::request_in(&mut tx, &request.id).await?;
    let (route_outcome, report_outcome) = match &result {
        Ok(output) => (
            pools::AttemptOutcome::Completed {
                reported_tokens: Some(output.total_tokens),
            },
            Outcome::Succeeded,
        ),
        Err(error)
            if actual.state == "dispatching"
                && !error
                    .downcast_ref::<crate::providers::operations::media::Failure>()
                    .is_some_and(|f| {
                        matches!(
                            f,
                            crate::providers::operations::media::Failure::Invalid
                                | crate::providers::operations::media::Failure::Unsupported
                        )
                    }) =>
        {
            (pools::AttemptOutcome::Unknown, Outcome::Unknown)
        }
        Err(_) if actual.state == "dispatching" => (
            pools::AttemptOutcome::Completed {
                reported_tokens: None,
            },
            Outcome::Failed,
        ),
        Err(_) => (pools::AttemptOutcome::NotSent, Outcome::Rejected),
    };
    usage.attempt.revision = 1;
    usage.attempt.observed_at = crate::providers::usage_reporting::now();
    usage.attempt.outcome = report_outcome;
    if let Ok(output) = &result {
        usage.attempt.tokens = Tokens {
            input: Some(output.prompt_tokens),
            total: Some(output.total_tokens),
            source: "OpenAI embeddings usage.prompt_tokens/total_tokens".into(),
            ..Default::default()
        };
    }
    pools::settle_operation_in(
        &mut tx,
        &dispatch.accepted,
        &dispatch.reserved,
        route_outcome,
        crate::providers::usage_reporting::now(),
    )
    .await?;
    UsageReporting::settle_attempt_in(&mut tx, &usage, 0).await?;
    if result.is_err() {
        queries::settle_in(
            &mut tx,
            &request.id,
            if report_outcome == Outcome::Unknown {
                "unknown"
            } else {
                "failed"
            },
        )
        .await?;
    }
    tx.commit().await?;
    result
}

async fn fail_open(
    database: &Database,
    request: &queries::Request,
    known_response: bool,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let current = queries::request_in(&mut tx, &request.id).await?;
    if matches!(current.state.as_str(), "accepted" | "dispatching") {
        queries::settle_in(
            &mut tx,
            &request.id,
            if current.state == "dispatching" && !known_response {
                "unknown"
            } else {
                "failed"
            },
        )
        .await?;
    }
    tx.commit().await
}

// Maximum dimensions of any provider space created by this runtime.
const MAX_ERASURE_DIMENSIONS: usize = 3072;

pub(crate) async fn process_pending(
    database: &Database,
    data_dir: &std::path::Path,
    credential_store: &crate::credentials::store::CredentialStore,
    custody: &CredentialCustody,
    lifecycle: &Arc<RuntimeLifecycle>,
    limit: usize,
) -> anyhow::Result<usize> {
    let mut committed = 0;
    for job in queries::deletions(database, limit).await? {
        let credential_store = credential_store.clone();
        let root = data_dir.to_path_buf();
        let id = job.id.clone();
        // Erasure of this memory's old vectors has no provider effect. It is
        // allowed to finish even after consent/account access was withdrawn.
        if let Some(task) = lifecycle.spawn_blocking_effect(None, move || {
            #[derive(serde::Deserialize)]
            struct ErasureBinding {
                dimensions: usize,
            }

            let ErasureBinding { dimensions } = serde_json::from_slice(&job.binding_json)?;
            anyhow::ensure!(
                (1..=MAX_ERASURE_DIMENSIONS).contains(&dimensions),
                "Invalid embedding dimensions."
            );
            crate::memory::vector_store::delete_versions(
                &credential_store,
                &root,
                &job.embedding_space,
                dimensions,
                &job.memory_id,
                1..=job.memory_version.max(0) as u64,
            )?;
            Ok::<_, anyhow::Error>(())
        }) {
            let erased = matches!(task.await, Ok(Ok(())));
            queries::finish_deletion(database, &id, erased).await?;
        }
    }
    for job in queries::pending(database, limit).await? {
        if lifecycle.is_stopping() {
            break;
        }
        let Some((request, space, memory)) = queries::claim_job(database, &job).await? else {
            continue;
        };
        let mut text = crate::memory::service::embedding_text(
            &memory.folder,
            memory.when.as_deref(),
            &memory.title,
            &memory.content,
        );
        // Only the derived index uses a prefix; the saved record stays intact.
        text.truncate(text.floor_char_boundary(embeddings::MAX_INPUT_BYTES));
        let result = execute(database, custody, lifecycle, &request, text, None).await;
        let known_response = result.is_ok();
        if let Ok(mut output) = result {
            let db = database.clone();
            let root = data_dir.to_path_buf();
            let credential_store = credential_store.clone();
            let owner = lifecycle.clone();
            let captured = request.clone();
            let runtime = tokio::runtime::Handle::current();
            let vector = output.vectors.remove(0);
            let publish = lifecycle.spawn_blocking_effect(None, move || {
                anyhow::ensure!(!owner.is_stopping(), "Embedding publication stopped.");
                // Derived-index I/O must not hold SQLite's sole writer. Retrieval
                // excludes this point until the rechecked publication commits.
                let written = crate::memory::vector_store::upsert(
                    &credential_store,
                    &root,
                    &space.id,
                    space.consent.dimensions,
                    &memory.id,
                    memory.version,
                    vector,
                );
                let publication = written.and_then(|()| {
                    runtime.block_on(async {
                        let mut tx = db.write_transaction().await?;
                        queries::require_request_in(&mut tx, &captured.id, &captured.principal_id)
                            .await?;
                        anyhow::ensure!(!owner.is_stopping(), "Embedding publication stopped.");
                        queries::settle_in(&mut tx, &captured.id, "completed").await?;
                        tx.commit().await
                    })
                });
                if let Err(error) = publication {
                    // A failed commit may already have published the point. If
                    // the DB cannot confirm either way, leave the point alone.
                    let published = runtime.block_on(async {
                        let mut tx = db.transaction().await?;
                        let published = queries::has_publication_in(
                            &mut tx,
                            &captured.principal_id,
                            &space.id,
                            &memory.id,
                            memory.version,
                        )
                        .await?;
                        tx.rollback().await?;
                        Ok::<_, anyhow::Error>(published)
                    })?;
                    if !published {
                        crate::memory::vector_store::delete_versions(
                            &credential_store,
                            &root,
                            &space.id,
                            space.consent.dimensions,
                            &memory.id,
                            memory.version..=memory.version,
                        )?;
                        return Err(error);
                    }
                }
                if let Err(error) = crate::memory::vector_store::delete_versions(
                    &credential_store,
                    &root,
                    &space.id,
                    space.consent.dimensions,
                    &memory.id,
                    1..=memory.version.saturating_sub(1),
                ) {
                    tracing::warn!(%error, "Older memory vectors could not be removed");
                }
                Ok(())
            });
            if let Some(task) = publish {
                if matches!(task.await, Ok(Ok(()))) {
                    committed += 1;
                    continue;
                }
            }
        }
        fail_open(database, &request, known_response).await?;
    }
    Ok(committed)
}

pub(crate) async fn query(
    database: &Database,
    custody: &CredentialCustody,
    lifecycle: &Arc<RuntimeLifecycle>,
    principal: &str,
    space: &str,
    run: &str,
    chat: i64,
    operation: &str,
    text: &str,
) -> anyhow::Result<Vec<f32>> {
    let authority = crate::tools::dispatch::current_effect_authority().ok_or_else(|| {
        anyhow::anyhow!("Embedding query requires the original tool effect authority.")
    })?;
    authority().await?;
    let request = queries::claim_query(database, principal, space, run, chat, operation).await?;
    let db = database.clone();
    let custody = custody.clone();
    let owner = lifecycle.clone();
    let captured = request.clone();
    let text = text.to_owned();
    let task = lifecycle
        .spawn(OwnedWork::Effect, None, async move {
            let received = execute(
                &db,
                &custody,
                &owner,
                &captured,
                text,
                Some(authority.clone()),
            )
            .await;
            let known_response = received.is_ok();
            let published = async {
                let mut output = received?;
                authority().await?;
                let mut tx = db.write_transaction().await?;
                anyhow::ensure!(!owner.is_stopping(), "Embedding query publication stopped.");
                queries::require_request_in(&mut tx, &captured.id, &captured.principal_id).await?;
                queries::settle_in(&mut tx, &captured.id, "completed").await?;
                tx.commit().await?;
                Ok::<_, anyhow::Error>(output.vectors.remove(0))
            }
            .await;
            if published.is_err() {
                fail_open(&db, &captured, known_response).await?;
            }
            published.map_err(|_| {
                anyhow::anyhow!("Provider semantic search is unavailable; use text search.")
            })
        })
        .ok_or_else(|| anyhow::anyhow!("Embedding runtime is stopping."))?;
    task.await
        .map_err(|_| anyhow::anyhow!("Embedding query outcome is unconfirmed."))?
}
