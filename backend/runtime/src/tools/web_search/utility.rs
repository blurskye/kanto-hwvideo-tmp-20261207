//! Non-streaming side request using the existing inference and usage owners.
use super::*;
use crate::configuration::network::{HttpDispatchEffect, HttpDispatchGuard};
use crate::providers::usage_reporting::{AttemptObservation, UsageReporting};
use kanto_contracts::providers::{
    catalog::ModelProtocol,
    usage::reporting::{AttemptView, Origin, Outcome, Route, Subset, Tokens},
};
use std::{pin::Pin, sync::Arc, time::Instant};

struct SearchDispatch {
    authority: crate::projects::effect::LiveAuthority,
}
impl HttpDispatchGuard for SearchDispatch {
    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        (self.authority)()
    }
    fn authorize_effect(
        &self,
        _effect: HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        self.authorize()
    }
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        self.authorize()
    }
}

pub(super) async fn combine(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    request: &AdmittedRunRequest,
    run: &str,
    settings: &SearchSettings,
    prompt: String,
) -> anyhow::Result<String> {
    let mut input = utility_request(request, settings, prompt)?;
    let principal = request
        .execution_principal
        .as_deref()
        .context("Run has no principal")?;
    use crate::providers::inference::client::selected_model;
    let model = if input.account_id.is_some() {
        selected_model(database, &input, principal, None).await?
    } else {
        let accounts = crate::providers::accounts::observation::owned_accounts(
            database,
            principal,
            &input.provider_id,
        )
        .await?;
        let mut selected = None;
        for account in accounts.into_iter().filter(|account| account.enabled) {
            let Some(adapter) =
                crate::providers::adapters::find_adapter(&input.provider_id, &account.method)
            else {
                continue;
            };
            if adapter.requires_credential() && !account.credential_present {
                continue;
            }
            input.account_id = Some(account.id);
            if let Ok(model) = selected_model(database, &input, principal, None).await {
                selected = Some(model);
                break;
            }
        }
        selected.context("Search answer model is unavailable on any enabled account.")?
    };
    let authority = crate::tools::dispatch::current_effect_authority()
        .context("Search answer requires the run's authority")?;
    authority().await?;
    let started = Instant::now();
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    let id = uuid::Uuid::new_v4().to_string();
    let account_id = input
        .account_id
        .as_ref()
        .context("Search answer account is unavailable")?;
    let mut tx = database.write_transaction().await?;
    let account_label = crate::storage::db::queries::providers::usage_reporting::account_label_in(
        &mut tx,
        principal,
        &input.provider_id,
        account_id,
    )
    .await?;
    ensure!(
        crate::storage::db::queries::tasks::reserve_model_effect_in(&mut tx, run).await?,
        "The chat's model request limit has been reached."
    );
    let mut observation = AttemptObservation {
        principal_id: principal.into(),
        attempt: AttemptView {
            logical_id: id.clone(),
            attempt_id: id,
            revision: 0,
            logical_started_at: now,
            started_at: now,
            observed_at: now,
            run_id: Some(run.into()),
            project_id: request.project_directory_id.clone(),
            agent_id: request.agent_id.clone(),
            operation: "search answer".into(),
            origin: Origin::Tool,
            route: Route {
                provider_id: input.provider_id.clone(),
                account_id: account_id.clone(),
                account_label,
                model_id: input.model_id.clone(),
                protocol: model.protocol.label().into(),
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
            costs: Vec::new(),
            cost_parts: None,
            failover_reason: None,
        },
    };
    UsageReporting::record_attempt_in(&mut tx, &observation).await?;
    tx.commit().await?;
    let reporting = UsageReporting::new(database.clone());
    let result = crate::providers::inference::client::send_chat(
        database,
        credentials,
        operation,
        input.clone(),
        principal,
        Arc::new(SearchDispatch { authority }),
    )
    .await;
    observation.attempt.revision = 1;
    observation.attempt.observed_at = i64::try_from(crate::storage::unix_timestamp()?)?;
    observation.attempt.duration_ms =
        Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64);
    observation.attempt.outcome = if result.as_ref().is_ok_and(|r| r.completed()) {
        Outcome::Succeeded
    } else {
        Outcome::Unknown
    };
    let usage = result
        .as_ref()
        .ok()
        .and_then(|response| response.usage.clone())
        .unwrap_or_default();
    // The non-stream Anthropic normalizer already includes both cache counts in input.
    let cache_semantics = if model.protocol == ModelProtocol::AnthropicMessages {
        Subset::Included
    } else {
        Subset::Unknown
    };
    observation.attempt.tokens = Tokens {
        input: usage.input_tokens,
        output: usage.output_tokens,
        cached_input: usage.cache_read_tokens,
        cache_write: usage.cache_write_tokens,
        cached_input_semantics: cache_semantics,
        cache_write_semantics: cache_semantics,
        source: "Provider search answer request".into(),
        ..Default::default()
    };
    // Use the same token pricing as other side requests, without replacing the
    // chat's active context-window counters.
    let pricing = model.pricing();
    observation.attempt.cost_parts =
        crate::runs::usage::catalog_cost_parts(&observation.attempt.tokens, &pricing);
    let read = usage.cache_read_tokens.unwrap_or(0);
    let write = usage.cache_write_tokens.unwrap_or(0);
    let cost = usage
        .input_tokens
        .zip(usage.output_tokens)
        .and_then(|(input, output)| {
            Some(
                crate::runs::usage::token_cost(
                    input.saturating_sub(read.saturating_add(write)),
                    pricing.input,
                )? + crate::runs::usage::token_cost(output, pricing.output)?
                    + crate::runs::usage::token_cost(read, pricing.cache_read)?
                    + crate::runs::usage::token_cost(write, pricing.cache_write)?,
            )
        });
    // Claude bills a subscription only through its Claude Code method; its API methods bill per use.
    let subscription = match input.provider_id.as_str() {
        "openai" | "google" | "xai" | "moonshotai" | "zai" => true,
        "claude" => match input.account_id.as_deref() {
            Some(account) => {
                crate::storage::db::queries::providers::account(database, "claude", account)
                    .await?
                    .is_some_and(|account| account.method == "claude_code")
            }
            None => false,
        },
        _ => false,
    };
    if let Some(cost) = cost.filter(|cost| cost.is_finite() && *cost >= 0.0 && *cost <= 1_000_000.0)
    {
        use kanto_contracts::providers::usage::reporting::{Cost, CostBasis};
        observation.attempt.costs.push(Cost {
            millionths: (cost * 1_000_000.0).round() as u64,
            currency: "USD".into(),
            basis: if subscription {
                CostBasis::SubscriptionApiEquivalent
            } else {
                CostBasis::EstimatedApi
            },
            source: "Account model catalog".into(),
            price_version: Some(model.id.clone()),
            priced_at: Some(now),
        });
    }
    reporting.settle_attempt(&observation, 0).await?;
    crate::conversations::inspection::record_metrics(
        database,
        request.chat_id,
        &kanto_contracts::inspection::RequestMetrics {
            provider: input.provider_id,
            model: input.model_id,
            purpose: "search answer".into(),
            elapsed_ms: observation.attempt.duration_ms.unwrap_or(0),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            ..Default::default()
        },
    )
    .await?;
    let response = result?;
    ensure!(response.completed(), "The search answer did not finish.");
    Ok(response.text)
}
