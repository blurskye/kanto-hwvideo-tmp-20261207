//! Genuine one-operation admission for direct provider ingress. This delegates
//! inference to the SAME client and lifecycle; no agent run/loop is fabricated.
use crate::providers::usage_reporting::{
    observe_token_count, valid_token_count, AttemptObservation, UsageReporting,
};
use crate::{
    configuration::network::{HttpDispatchEffect, HttpDispatchGuard},
    identity::caller::AuthenticatedCaller,
    providers::{inference::client, pools},
    resources::{Admission, RuntimeResources},
    storage::db::queries::providers::{inference as queries, pools as route_queries},
};
use kanto_contracts::providers::usage::reporting::{AttemptView, Origin, Outcome, Route, Tokens};
use kanto_contracts::providers::wire::{ChatRequest, ChatResponse, ChatStreamEvent, ToolChoice};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    io::Write,
    pin::Pin,
    sync::{Arc, Mutex},
};

/// Interactive and serving callers share capacity/usage handling without
/// granting serving keys any of the interactive caller's other privileges.
#[derive(Clone)]
pub(crate) enum InferenceCaller {
    Interactive(AuthenticatedCaller),
    Serving(crate::model_serving::ServingGrant),
}
impl InferenceCaller {
    pub(crate) fn principal_id(&self) -> &str {
        match self {
            Self::Interactive(caller) => caller.principal().user_id(),
            Self::Serving(grant) => grant.principal(),
        }
    }
    fn runtime_matches(&self, resources: &RuntimeResources) -> bool {
        match self {
            Self::Interactive(caller) => caller.runtime_matches(resources),
            Self::Serving(grant) => grant.runtime_matches(resources),
        }
    }
    async fn verify(&self) -> anyhow::Result<()> {
        match self {
            Self::Interactive(caller) => caller.verify().await,
            Self::Serving(grant) => grant.verify().await,
        }
    }
    async fn verify_in_transaction(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
    ) -> anyhow::Result<()> {
        match self {
            Self::Interactive(caller) => caller.verify_in_transaction(tx).await,
            Self::Serving(grant) => grant.verify_in(tx).await,
        }
    }
    async fn admit(&self, resources: &RuntimeResources) -> anyhow::Result<Admission> {
        match self {
            Self::Interactive(caller) => {
                caller
                    .admit_for(
                        &resources.store.database,
                        self.principal_id(),
                        &resources.credentials,
                    )
                    .await
            }
            Self::Serving(grant) => {
                grant.verify().await?;
                resources
                    .handles
                    .lifecycle
                    .try_admit()
                    .ok_or_else(|| anyhow::anyhow!("Runtime stopped before admission."))
            }
        }
    }
}

#[derive(Clone)]
struct Binding {
    provider: String,
    account: String,
    model: String,
    protocol: crate::providers::ModelProtocol,
    account_revision: i64,
    model_revision: i64,
    subject: Option<String>,
    subject_revision: Option<i64>,
    account_capacity_revision: Option<i64>,
    subject_capacity_revision: Option<i64>,
}
/// Backend-only accepted scope. No Debug/serde/raw credential/session projection.
#[derive(Clone)]
pub struct AcceptedOperation {
    resources: RuntimeResources,
    caller: InferenceCaller,
    operation: String,
    hash: String,
    binding: Binding,
    deadline: i64,
    observation: Arc<Mutex<AttemptObservation>>,
    started: std::time::Instant,
}

fn intent_hash(request: &ChatRequest, elapsed_seconds: u32) -> anyhow::Result<String> {
    struct BoundedHash {
        hash: Sha256,
        remaining: usize,
    }
    impl Write for BoundedHash {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.remaining = self.remaining.checked_sub(bytes.len()).ok_or_else(|| {
                std::io::Error::other("Provider intent exceeds the supported bound.")
            })?;
            self.hash.update(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = BoundedHash {
        hash: Sha256::new(),
        remaining: 8 * 1024 * 1024,
    };
    // Keep the JSON tuple framing so previously accepted IDs compare the same.
    writer.hash.update(b"[");
    serde_json::to_writer(&mut writer, request)?;
    writer
        .hash
        .update(format!(",{elapsed_seconds}]").as_bytes());
    Ok(data_encoding::HEXLOWER.encode(&writer.hash.finalize()))
}

/// The stable operation ID and elapsed limit supplied at provider ingress.
pub struct IntentBounds {
    operation: String,
    elapsed_seconds: u32,
}

impl IntentBounds {
    /// Checks the operation ID syntax and elapsed limit without looking up an account.
    pub fn new(operation: &str, elapsed_seconds: u32) -> Result<Self, InvalidIntentBounds> {
        if operation.is_empty()
            || operation.len() > 128
            || !operation
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(InvalidIntentBounds(
                "Choose a stable provider operation identity.",
            ));
        }
        if !(1..=3600).contains(&elapsed_seconds) {
            return Err(InvalidIntentBounds(
                "Choose an explicit provider elapsed bound from 1 to 3600 seconds.",
            ));
        }
        Ok(Self {
            operation: operation.to_owned(),
            elapsed_seconds,
        })
    }
}

/// Invalid operation identity or elapsed limit at provider ingress.
#[derive(Debug)]
pub struct InvalidIntentBounds(&'static str);

impl std::fmt::Display for InvalidIntentBounds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for InvalidIntentBounds {}

/// Explicit elapsed bound and stable operation identity are intent, not grants.
/// Any existing identity is inspect-only: neither failed ACK nor Unknown replay.
pub async fn accept(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    bounds: IntentBounds,
    request: &ChatRequest,
) -> anyhow::Result<(AcceptedOperation, Admission)> {
    accept_for(
        resources,
        &InferenceCaller::Interactive(caller.clone()),
        bounds,
        request,
    )
    .await
}

pub(crate) async fn accept_for(
    resources: &RuntimeResources,
    caller: &InferenceCaller,
    bounds: IntentBounds,
    request: &ChatRequest,
) -> anyhow::Result<(AcceptedOperation, Admission)> {
    let operation = bounds.operation.as_str();
    let elapsed_seconds = bounds.elapsed_seconds;
    anyhow::ensure!(
        caller.runtime_matches(resources),
        "Provider caller belongs to another installed runtime."
    );
    let admission = caller.admit(resources).await?;
    anyhow::ensure!(
        std::sync::Arc::ptr_eq(
            resources.credentials.operations(),
            &resources.store.provider_operations
        ) && std::sync::Arc::ptr_eq(
            &resources.handles.provider_operations,
            &resources.store.provider_operations
        ),
        "Provider request and captured runtime custody do not match."
    );
    anyhow::ensure!(
        request.api_key.is_empty()
            && request.cache_key.is_none()
            && request.messages.iter().all(|m| m.native.is_none()),
        "Direct provider intent cannot supply credentials or protected continuation."
    );
    let hash = intent_hash(request, elapsed_seconds)?;
    let principal = caller.principal_id();
    // Reconcile accepted identity BEFORE resolving today's account/model.
    let mut tx = resources.store.database.write_transaction().await?;
    if let Some((old_hash, _)) = queries::existing(&mut tx, principal, operation).await? {
        anyhow::ensure!(
            old_hash == hash,
            "Provider operation identity has different intent."
        );
        anyhow::bail!("This provider request was already sent.");
    }
    tx.rollback().await?;
    match &request.tool_choice {
        ToolChoice::Required => {
            anyhow::ensure!(
                !request.tools.is_empty(),
                "Required tool choice needs tools."
            );
        }
        ToolChoice::Tool(name) => anyhow::ensure!(
            request.tools.iter().any(|tool| &tool.name == name),
            "The chosen tool is not in the request."
        ),
        ToolChoice::Auto => {}
    }
    let model = client::selected_model(&resources.store.database, request, principal, None).await?;
    let adapter = crate::providers::adapters::account_adapter(
        &resources.store.database,
        &request.provider_id,
        request.account_id.as_deref(),
    )
    .await?;
    crate::providers::session::require_http(adapter, &model)?;
    crate::providers::require_model_operation(
        &model,
        crate::providers::ProviderOperation::Conversation,
    )?;
    // No exact tokenizer is installed. Conservatively reserve the real model's
    // full known input ceiling, not a caller-declared small token measurement.
    let ceilings = pools::direct_reservation_ceilings(&model, request.operation_output_budget)?;
    let (input, output) = (ceilings.input, ceilings.output);
    let account = request
        .account_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Choose a provider account."))?;
    let now = now()?;
    pools::synchronize_usage_quota(
        &resources.store.database,
        principal,
        &request.provider_id,
        account,
        now,
    )
    .await?;
    let deadline = now
        .checked_add(i64::from(elapsed_seconds))
        .ok_or_else(|| anyhow::anyhow!("Provider deadline overflow."))?;
    caller.verify().await?;
    let mut tx = resources.store.database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    anyhow::ensure!(
        queries::existing(&mut tx, principal, operation)
            .await?
            .is_none(),
        "This provider request was already sent."
    );
    let snapshot = route_queries::account_snapshot(&mut tx, principal, account, true)
        .await?
        .filter(|a| a.provider_id == request.provider_id && a.enabled && a.valid)
        .ok_or_else(|| anyhow::anyhow!("The provider account changed. Try again."))?;
    let observed = crate::providers::accounts::observation::Observation::from_persisted(
        snapshot
            .observation
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("The provider account isn't available."))?,
    )?;
    anyhow::ensure!(
        observed.models.iter().any(|m| m == &model),
        "The model changed. Try again."
    );
    let subject = route_queries::subject_binding(&mut tx, account).await?;
    let account_capacity_revision =
        route_queries::capacity_facts(&mut tx, &format!("account:{account}"))
            .await?
            .map(|facts| facts.revision);
    let subject_capacity_revision = match &subject {
        Some((key, _)) => route_queries::capacity_facts(&mut tx, key)
            .await?
            .map(|facts| facts.revision),
        None => None,
    };
    let binding = Binding {
        provider: request.provider_id.clone(),
        account: account.into(),
        model: request.model_id.clone(),
        protocol: model.protocol,
        account_revision: snapshot.revision,
        model_revision: snapshot.model_revision,
        subject: subject.as_ref().map(|(key, _)| key.clone()),
        subject_revision: subject.map(|(_, revision)| revision),
        account_capacity_revision,
        subject_capacity_revision,
    };
    capacity(&mut tx, &binding, pools::CapacityCheck::Reserving, now).await?;
    queries::accept(
        &mut tx,
        &queries::AcceptedIntent {
            principal,
            operation,
            hash: &hash,
            provider: &binding.provider,
            account: &binding.account,
            model: &binding.model,
            model_revision: binding.model_revision,
            account_revision: binding.account_revision,
            subject: binding.subject.as_deref(),
            subject_revision: binding.subject_revision,
            input_ceiling: input,
            output_ceiling: output,
            deadline,
            now,
        },
    )
    .await?;
    let label = crate::storage::db::queries::providers::usage_reporting::account_label_in(
        &mut tx,
        principal,
        &binding.provider,
        &binding.account,
    )
    .await?;
    let attempt_id =
        crate::storage::db::queries::providers::inference::usage_attempt_id(principal, operation)?;
    let observation = AttemptObservation {
        principal_id: principal.into(),
        attempt: AttemptView {
            logical_id: attempt_id.clone(),
            attempt_id,
            revision: 0,
            logical_started_at: now,
            started_at: now,
            observed_at: now,
            run_id: None,
            project_id: None,
            agent_id: None,
            operation: "conversation".into(),
            origin: Origin::Other,
            route: Route {
                provider_id: binding.provider.clone(),
                account_id: binding.account.clone(),
                account_label: label,
                model_id: binding.model.clone(),
                protocol: binding.protocol.label().into(),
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
    };
    UsageReporting::record_attempt_in(&mut tx, &observation).await?;
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    Ok((
        AcceptedOperation {
            resources: resources.clone(),
            caller: caller.clone(),
            operation: operation.into(),
            hash,
            binding,
            deadline,
            observation: Arc::new(Mutex::new(observation)),
            started: std::time::Instant::now(),
        },
        admission,
    ))
}

async fn capacity(
    tx: &mut crate::storage::db::Transaction<'_>,
    binding: &Binding,
    check: pools::CapacityCheck,
    now: i64,
) -> anyhow::Result<()> {
    use kanto_contracts::providers::pools::RouteUnavailable;

    let account =
        route_queries::capacity_facts(tx, &format!("account:{}", binding.account)).await?;
    let subject = match &binding.subject {
        Some(key) => route_queries::capacity_facts(tx, key).await?,
        None => None,
    };
    if matches!(check, pools::CapacityCheck::Dispatching) {
        anyhow::ensure!(
            account.as_ref().map(|facts| facts.revision) == binding.account_capacity_revision,
            "Captured provider account capacity changed."
        );
        anyhow::ensure!(
            subject.as_ref().map(|facts| facts.revision) == binding.subject_capacity_revision,
            "Captured provider quota-subject capacity changed."
        );
    }
    let account_active = route_queries::active_slots(tx, Some(&binding.account), None).await?;
    let subject_active = match &binding.subject {
        Some(key) if subject.is_some() => route_queries::active_slots(tx, None, Some(key)).await?,
        _ => 0,
    };
    let route = pools::ExactRoute {
        provider_id: binding.provider.clone(),
        account_id: binding.account.clone(),
        model_id: binding.model.clone(),
        protocol: binding.protocol,
    };
    let reasons = pools::capacity_reasons(
        tx,
        &route,
        (account.as_ref(), account_active),
        (subject.as_ref(), subject_active),
        check,
        now,
    )
    .await?;
    if let Some(reason) = reasons.first() {
        anyhow::bail!(match reason {
            RouteUnavailable::SharedCapacity => "Provider shared capacity is committed.",
            RouteUnavailable::QuotaExhausted => {
                "This account's usage limit is reached. Try again later."
            }
            RouteUnavailable::CoolingDown => "This account is rate limited. Try again later.",
            _ => "The provider account is unavailable.",
        });
    }
    Ok(())
}

impl AcceptedOperation {
    pub async fn verify_caller(&self) -> anyhow::Result<()> {
        self.caller.verify().await
    }
    pub fn deadline(&self) -> i64 {
        self.deadline
    }
    pub fn catalog_revision(&self) -> i64 {
        self.binding.model_revision
    }
    pub fn operation_id(&self) -> &str {
        &self.operation
    }
    pub async fn cancel(&self) -> anyhow::Result<()> {
        queries::cancel(
            &self.resources.store.database,
            self.caller.principal_id(),
            &self.operation,
            now()?,
        )
        .await
    }
    pub async fn settle(&self, completed: bool) -> anyhow::Result<()> {
        let now = now()?;
        let mut tx = self.resources.store.database.write_transaction().await?;
        if let Some(state) = queries::settle_in(
            &mut tx,
            self.caller.principal_id(),
            &self.operation,
            completed,
            now,
        )
        .await?
        {
            let mut observation = {
                let stored = self
                    .observation
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Provider observation custody unavailable."))?;
                AttemptObservation {
                    principal_id: stored.principal_id.clone(),
                    attempt: stored.attempt.clone(),
                }
            };
            observation.attempt.revision = 1;
            observation.attempt.observed_at = now;
            observation.attempt.duration_ms =
                Some(self.started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64);
            observation.attempt.outcome = match state.as_str() {
                "completed" => Outcome::Succeeded,
                "not_sent" => Outcome::Rejected,
                _ => Outcome::Unknown,
            };
            UsageReporting::settle_attempt_in(&mut tx, &observation, 0).await?;
        }
        tx.commit().await
    }
    pub async fn record(&self, event: &mut ChatStreamEvent) -> anyhow::Result<()> {
        let ChatStreamEvent::Usage {
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
        } = event
        else {
            anyhow::ensure!(
                !matches!(event, ChatStreamEvent::NativeReplay { .. }),
                "Protected replay cannot enter direct provider evidence."
            );
            return Ok(());
        };
        let usage = {
            let mut observation = self
                .observation
                .lock()
                .map_err(|_| anyhow::anyhow!("Provider observation custody unavailable."))?;
            let tokens = &mut observation.attempt.tokens;
            observe_token_count(&mut tokens.input, *input_tokens);
            observe_token_count(&mut tokens.output, *output_tokens);
            observe_token_count(&mut tokens.cached_input, *cache_read_tokens);
            observe_token_count(&mut tokens.cache_write, *cache_write_tokens);
            tokens.source =
                "Provider stream; cache/reasoning subset semantics and billed total unavailable"
                    .into();
            ChatStreamEvent::Usage {
                input_tokens: tokens.input,
                output_tokens: tokens.output,
                cache_read_tokens: tokens.cached_input,
                cache_write_tokens: tokens.cache_write,
            }
        };
        for count in [
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
        ] {
            *count = count.filter(valid_token_count);
        }
        queries::receive_usage(
            &self.resources.store.database,
            self.caller.principal_id(),
            &self.operation,
            &serde_json::to_string(&usage)?,
        )
        .await
    }
    pub async fn record_response(&self, response: &mut ChatResponse) -> anyhow::Result<()> {
        if let Some(usage) = &mut response.usage {
            let mut event = ChatStreamEvent::Usage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_read_tokens: usage.cache_read_tokens,
                cache_write_tokens: usage.cache_write_tokens,
            };
            self.record(&mut event).await?;
            if let ChatStreamEvent::Usage {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            } = event
            {
                usage.input_tokens = input_tokens;
                usage.output_tokens = output_tokens;
                usage.cache_read_tokens = cache_read_tokens;
                usage.cache_write_tokens = cache_write_tokens;
            }
        }
        Ok(())
    }
}
impl AcceptedOperation {
    async fn authorize_current(&self, effect: HttpDispatchEffect) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.caller.runtime_matches(&self.resources),
            "Provider operation runtime changed."
        );
        self.caller.verify().await?;
        let principal = self.caller.principal_id();
        let mut tx = self.resources.store.database.write_transaction().await?;
        // Waiting for the writer cannot borrow a fresh equal login. Claim,
        // capacity, exact binding and original session/device epochs agree.
        self.caller.verify_in_transaction(&mut tx).await?;
        let snapshot =
            route_queries::account_snapshot(&mut tx, principal, &self.binding.account, false)
                .await?;
        anyhow::ensure!(
            snapshot
                .as_ref()
                .is_some_and(|a| a.account_id == self.binding.account
                    && a.provider_id == self.binding.provider
                    && a.enabled
                    && a.valid
                    && a.revision == self.binding.account_revision
                    && a.model_revision == self.binding.model_revision),
            "Captured provider account/model changed."
        );
        let subject = route_queries::subject_binding(&mut tx, &self.binding.account).await?;
        anyhow::ensure!(
            subject.as_ref().map(|(key, _)| key) == self.binding.subject.as_ref()
                && subject.map(|(_, revision)| revision) == self.binding.subject_revision,
            "Captured quota subject changed."
        );
        capacity(
            &mut tx,
            &self.binding,
            pools::CapacityCheck::Dispatching,
            now()?,
        )
        .await?;
        match effect {
            HttpDispatchEffect::Current | HttpDispatchEffect::TransportProbe => {
                queries::check_current_in(&mut tx, principal, &self.operation, &self.hash, now()?)
                    .await?
            }
            HttpDispatchEffect::Generation => {
                queries::begin_generation_in(
                    &mut tx,
                    principal,
                    &self.operation,
                    &self.hash,
                    now()?,
                )
                .await?
            }
        }
        self.caller.verify_in_transaction(&mut tx).await?;
        tx.commit().await
    }
}
impl HttpDispatchGuard for AcceptedOperation {
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.authorize_current(HttpDispatchEffect::Current))
    }

    // Generic auxiliary HTTP effects retain conservative uncertainty. Only the
    // explicit no-generation path may check without changing the journal.
    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.authorize_current(HttpDispatchEffect::Generation))
    }
    fn authorize_effect(
        &self,
        effect: HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.authorize_current(effect))
    }
}
fn now() -> anyhow::Result<i64> {
    Ok(i64::try_from(crate::storage::unix_timestamp()?)?)
}

#[cfg(test)]
mod tests;
