//! Durable routing/usage custody attached to the EXISTING provider pump.
//! The pump observes all frames (including cleanup drains) and settles before
//! releasing its run-owner lease, even when the consumer is abandoned.
use crate::providers::{
    pools::{
        self, AcceptedSelection, AttemptOutcome, ConcreteRoute, ConfirmedRejection, Continuity,
        ExactRoute, ReservedOperation,
    },
    usage_reporting::{AttemptObservation, UsageReporting},
};
use crate::runs::{
    context::AdmittedRunRequest,
    coordinator::{cache_identity, RunContext, RuntimeCandidate},
};
use crate::storage::db::Database;
use kanto_contracts::providers::{
    catalog::ModelProtocol,
    pools::{CapabilityRequirements, ModelSelection, RouteUnavailable},
    usage::reporting::{AttemptView, Origin, Outcome, Route, Subset, Tokens},
    wire::{
        completes_turn, ChatContentPart, ChatMessage, ChatStreamEvent, FinishReason, ToolDefinition,
    },
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a run waits for another operation to release shared account
/// capacity before the unavailability is reported.
pub(in crate::runs) const CAPACITY_WAIT: Duration = Duration::from_secs(600);
const CAPACITY_POLL: Duration = Duration::from_millis(200);

pub(crate) struct LogicalOperation {
    pub selected: AcceptedSelection,
    pub request: AdmittedRunRequest,
    pub logical_id: String,
    pub started_at: i64,
    pub continuity: Continuity,
    pub required: CapabilityRequirements,
    origin: Origin,
    purpose: super::super::TurnPurpose,
    wait_deadline: Instant,
}
impl LogicalOperation {
    pub async fn load(
        context: &RunContext<'_>,
        runtime: &RuntimeCandidate,
        model_id: &str,
        account_id: &str,
        run_id: &str,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        thinking: Option<crate::providers::ThinkingVariant>,
        purpose: super::super::TurnPurpose,
    ) -> anyhow::Result<Self> {
        let (_, request, parent, _, depth) =
            crate::runs::service::load_execution(context.database, run_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Admitted provider operation is unavailable."))?;
        let principal = request
            .execution_principal()
            .ok_or_else(|| anyhow::anyhow!("Operation has no verified principal."))?;
        anyhow::ensure!(
            principal == runtime.principal_id,
            "Provider operation authority changed."
        );
        let model = runtime
            .models
            .iter()
            .find(|m| m.id == model_id)
            .ok_or_else(|| anyhow::anyhow!("Exact model unavailable."))?;
        let selected = if let Some(pool) = &request.selected_pool {
            pool.clone()
        } else {
            anyhow::ensure!(
                request.catalog_revision == Some(runtime.catalog_revision)
                    && request.preferred_provider_id.as_deref()
                        == Some(runtime.provider_id.as_str())
                    && request.preferred_model_id.as_deref() == Some(model_id)
                    && request.preferred_account_id.as_deref() == Some(account_id),
                "Frozen direct selection changed."
            );
            let give_up = Instant::now() + CAPACITY_WAIT;
            loop {
                match pools::admit_selection(
                    context.database,
                    principal,
                    ModelSelection::Direct {
                        provider_id: runtime.provider_id.clone(),
                        account_id: account_id.into(),
                        model_id: model_id.into(),
                        protocol: model.protocol,
                    },
                    pools::EngineRouting::ExactOnly,
                )
                .await
                {
                    Err(error) => {
                        report_model_gone(context, run_id, &error).await?;
                        wait_or_fail(context, run_id, give_up, error).await?
                    }
                    Ok(selected) => break selected,
                }
            }
        };
        let preferred = crate::storage::db::queries::providers::pools::chat_route(
            context.database,
            principal,
            request.chat_id,
        )
        .await?;
        let continuity = continuity(&selected, messages, preferred, |account| {
            cache_identity(
                &context.data_dir.to_string_lossy(),
                principal,
                account,
                request.chat_id,
            )
        })?;
        let continuity = match continuity {
            Continuity::Portable { preferred } => Continuity::Http { preferred },
            other => other,
        };
        let mut required = selected.requirements();
        required.tools |= !tools.is_empty();
        required.reasoning = thinking
            .filter(|v| *v != crate::providers::ThinkingVariant::Default)
            .or(required.reasoning);
        if selected.is_pool() && purpose == super::super::TurnPurpose::Answer {
            required.input_tokens = required
                .input_tokens
                .max(crate::runs::compaction::minimum_instruction_input(&request));
        }
        if messages.iter().flat_map(|m| &m.content_parts).any(|part| {
            matches!(
                part,
                ChatContentPart::Image { .. } | ChatContentPart::ImageUrl { .. }
            )
        }) && !required.input_modalities.iter().any(|v| v == "image")
        {
            required.input_modalities.push("image".into());
        }
        if request.voice_call.as_deref().is_some_and(|call| {
            messages
                .iter()
                .flat_map(|m| &m.content_parts)
                .any(|part| matches!(part,ChatContentPart::VoiceInput{call_id,..} if call_id==call))
        }) && !required.input_modalities.iter().any(|v| v == "audio")
        {
            required.input_modalities.push("audio".into());
        }
        // The native engine has no exact pre-dispatch tokenizer/image counter.
        // Direct accounting reserves finite physical maxima SEPARATELY from
        // capability demand: full context + max output is not a consumable prompt.
        // Zero input demand means unmeasured, never zero/unlimited reservation.
        if !selected.is_pool() {
            pools::direct_reservation_ceilings(model, None)?;
        }
        let origin = crate::storage::db::queries::providers::usage_reporting::run_origin(
            context.database,
            principal,
            run_id,
            parent.is_some() || depth > 0,
        )
        .await?;
        let started_at = crate::providers::usage_reporting::now();
        let wait_deadline = Instant::now() + CAPACITY_WAIT;
        Ok(Self {
            wait_deadline,
            selected,
            request,
            logical_id: uuid::Uuid::new_v4().to_string(),
            started_at,
            continuity,
            required,
            origin,
            purpose,
        })
    }

    /// Reserve a route. A root and its background workers share their
    /// account's simultaneous-operation capacity; see [`wait_or_fail`].
    pub async fn reserve(
        &self,
        context: &RunContext<'_>,
        run_id: &str,
    ) -> anyhow::Result<(RuntimeCandidate, Arc<Receipt>)> {
        loop {
            match self.reserve_once(context, run_id).await {
                Err(error) => wait_or_fail(context, run_id, self.wait_deadline, error).await?,
                reserved => return reserved,
            }
        }
    }

    async fn reserve_once(
        &self,
        context: &RunContext<'_>,
        run_id: &str,
    ) -> anyhow::Result<(RuntimeCandidate, Arc<Receipt>)> {
        crate::runs::service::require_current_authority(context.database, run_id).await?;
        crate::runs::cancellation::ensure_not_cancelled(
            context.database,
            run_id,
            &context.handles.lifecycle,
        )
        .await?;
        for route in self.selected.enabled_targets() {
            // Unavailable quota is not permission to erase a previous exhaustion fact.
            if crate::providers::accounts::observation::owned_account(
                context.database,
                self.selected.principal(),
                &route.provider_id,
                &route.account_id,
            )
            .await
            .is_ok_and(|a| a.enabled)
            {
                pools::synchronize_usage_quota(
                    context.database,
                    self.selected.principal(),
                    &route.provider_id,
                    &route.account_id,
                    crate::providers::usage_reporting::now(),
                )
                .await?;
            }
        }
        pools::refresh_pool_usage(
            context,
            &self.request,
            run_id,
            &self.selected,
            &self.required,
            &self.continuity,
        )
        .await;
        let now = crate::providers::usage_reporting::now();
        let mut tx = context.database.write_transaction().await?;
        let reservation = match pools::reserve_native_operation_in(
            &mut tx,
            &self.selected,
            run_id,
            &self.logical_id,
            &self.required,
            &self.continuity,
            now,
        )
        .await
        {
            Ok(reservation) => reservation,
            Err(error) => {
                tx.rollback().await?;
                let exhausted = matches!(
                    error.downcast_ref::<pools::Failure>(),
                    Some(pools::Failure::NoRoutes(_))
                );
                if !exhausted
                    || !pools::reset_demand::try_for_operation(
                        context,
                        &self.selected,
                        run_id,
                        &self.required,
                        &self.continuity,
                    )
                    .await?
                {
                    return Err(error);
                }
                // A verified new allowance sample permits ONE fresh reservation,
                // never replay of an unknown physical attempt/reset operation.
                tx = context.database.write_transaction().await?;
                pools::reserve_native_operation_in(
                    &mut tx,
                    &self.selected,
                    run_id,
                    &self.logical_id,
                    &self.required,
                    &self.continuity,
                    crate::providers::usage_reporting::now(),
                )
                .await?
            }
        };
        let label = crate::storage::db::queries::providers::usage_reporting::account_label_in(
            &mut tx,
            self.selected.principal(),
            &reservation.route.provider_id,
            &reservation.route.account_id,
        )
        .await?;
        let observation = AttemptObservation {
            principal_id: self.selected.principal().into(),
            attempt: AttemptView {
                logical_id: self.logical_id.clone(),
                attempt_id: reservation.id.clone(),
                revision: 0,
                logical_started_at: self.started_at,
                started_at: now,
                observed_at: now,
                run_id: Some(run_id.into()),
                project_id: self.request.project_directory_id.clone(),
                agent_id: self.request.agent_id.clone(),
                operation: match self.purpose {
                    super::super::TurnPurpose::Answer => "conversation",
                    super::super::TurnPurpose::Compaction => "compaction",
                }
                .into(),
                origin: match self.purpose {
                    super::super::TurnPurpose::Answer => self.origin,
                    super::super::TurnPurpose::Compaction => Origin::Compaction,
                },
                route: report_route(&reservation.route, &label),
                outcome: Outcome::Pending,
                duration_ms: None,
                first_token_ms: None,
                generation_ms: None,
                tokens: Tokens::default(),
                costs: vec![],
                cost_parts: None,
                failover_reason: (reservation.ordinal > 0).then(|| "confirmed_rejection".into()),
            },
        };
        UsageReporting::record_attempt_in(&mut tx, &observation).await?;
        tx.commit().await?;
        let receipt = Arc::new(Receipt {
            selected: self.selected.clone(),
            reservation,
            observation,
            pricing: std::sync::OnceLock::new(),
            chat_id: self.request.chat_id,
            state: Mutex::new(Received::default()),
            started: std::time::Instant::now(),
        });
        let exact = receipt.reservation.route.exact();
        let result = crate::runs::coordinator::resolve_runtimes(
            context,
            self.selected.principal(),
            Some(&exact.provider_id),
            Some(&exact.model_id),
            Some(&exact.account_id),
        )
        .await;
        let runtime = match result.and_then(|mut rows| {
            rows.pop()
                .ok_or_else(|| anyhow::anyhow!("Reserved account catalog unavailable."))
        }) {
            Ok(runtime) => runtime,
            Err(error) => {
                receipt.not_sent(context.database).await?;
                return Err(error);
            }
        };
        if runtime.catalog_revision != receipt.reservation.route.model_revision
            || runtime
                .accounts
                .first()
                .is_none_or(|a| a.id != exact.account_id)
            || !runtime
                .models
                .iter()
                .any(|m| m.id == exact.model_id && m.protocol == exact.protocol)
        {
            receipt.not_sent(context.database).await?;
            anyhow::bail!("Reserved exact account/model/protocol changed; no request was sent.");
        }
        if let Some(model) = runtime.models.iter().find(|model| {
            model.id == exact.model_id
                && !model.supports(crate::providers::ProviderOperation::Realtime)
        }) {
            let _ = receipt.pricing.set(model.pricing());
        }
        Ok((runtime, receipt))
    }
}

/// Accounts and pools admit limited simultaneous operations, and a root and
/// its background workers share them. When capacity held by another operation
/// is the only obstacle, it frees when that operation ends: wait one poll
/// (cancellable; authority is rechecked by the retried step) instead of failing
/// a healthy run. Anything else, cancellation or the wait running out returns
/// the error.
pub(in crate::runs) async fn wait_or_fail(
    context: &RunContext<'_>,
    run_id: &str,
    give_up: Instant,
    error: anyhow::Error,
) -> anyhow::Result<()> {
    // A cancellation can commit after reserve_once's own check and before its
    // transaction. The transaction then refuses the run as no longer allowed, so
    // report the cancellation instead.
    if let Err(cancelled) = crate::runs::cancellation::ensure_not_cancelled(
        context.database,
        run_id,
        &context.handles.lifecycle,
    )
    .await
    {
        if cancelled
            .downcast_ref::<crate::runs::cancellation::RunCancelled>()
            .is_some()
        {
            return Err(cancelled);
        }
    }
    if let Some(pools::Failure::NoRoutes(routes)) = error.downcast_ref::<pools::Failure>() {
        let mut usable = false;
        let mut all_blocked_by_ancestor = true;
        for route in routes.iter().filter(|route| {
            !route.reasons.is_empty()
                && route
                    .reasons
                    .iter()
                    .all(|reason| *reason == RouteUnavailable::SharedCapacity)
        }) {
            usable = true;
            all_blocked_by_ancestor &=
                crate::storage::db::queries::runs::provider_sessions::ancestor_blocks_account(
                    context.database,
                    run_id,
                    &route.account_id,
                )
                .await?;
        }
        if usable && all_blocked_by_ancestor {
            anyhow::bail!("Worker capacity is held by an ancestor provider session. Choose a different permitted account/provider or raise configured concurrent-session capacity; no child request was sent.");
        }
    }
    if !waits_for_capacity(&error) || Instant::now() >= give_up {
        return Err(error);
    }
    tokio::select! {
        _ = tokio::time::sleep(CAPACITY_POLL) => Ok(()),
        cancelled = crate::runs::cancellation::wait_for_cancellation(
            context.database,
            run_id,
            &context.handles.lifecycle,
        ) => Err(cancelled
            .err()
            .unwrap_or_else(|| crate::runs::cancellation::RunCancelled.into())),
    }
}

/// When the chosen model or its account is gone for good, tell the chat so it can
/// ask for another model instead of only showing the error text.
pub(in crate::runs) async fn report_model_gone(
    context: &RunContext<'_>,
    run_id: &str,
    error: &anyhow::Error,
) -> anyhow::Result<()> {
    if let Some(pools::Failure::NoRoutes(routes)) = error.downcast_ref::<pools::Failure>() {
        if let (true, Some(route)) = (pools::model_gone(routes), routes.first()) {
            crate::runs::events::append_event(
                context.database,
                run_id,
                &kanto_contracts::runs::AgentEvent::ModelUnavailable {
                    provider_id: route.provider_id.clone(),
                    model_id: route.model_id.clone(),
                },
            )
            .await?;
        }
    }
    Ok(())
}

/// Wait only for slots a running operation releases, never lifetime limits.
fn waits_for_capacity(error: &anyhow::Error) -> bool {
    match error.downcast_ref::<pools::Failure>() {
        Some(pools::Failure::PoolBusy) => true,
        Some(pools::Failure::NoRoutes(routes)) => routes.iter().any(|route| {
            !route.reasons.is_empty()
                && route
                    .reasons
                    .iter()
                    .all(|reason| *reason == RouteUnavailable::SharedCapacity)
        }),
        _ => false,
    }
}

pub(crate) fn continuity(
    selected: &AcceptedSelection,
    messages: &[ChatMessage],
    preferred: Option<ExactRoute>,
    scope_for: impl Fn(&str) -> String,
) -> anyhow::Result<Continuity> {
    let mut owner: Option<ExactRoute> = None;
    for native in messages.iter().filter_map(|m| m.native.as_ref()) {
        let exact = selected.exact_targets().into_iter().find(|r| r.model_id == native.model_id
            && r.protocol == native.protocol && scope_for(&r.account_id) == native.scope)
            .ok_or_else(|| anyhow::anyhow!("Private provider history belongs to an exact account/model/protocol outside this selection. Start from explicitly authorized portable history instead."))?;
        anyhow::ensure!(
            owner.as_ref().is_none_or(|old| old == &exact),
            "Private provider histories have different continuity owners."
        );
        owner = Some(exact);
    }
    Ok(match owner {
        Some(owner) => Continuity::Opaque(owner),
        None => Continuity::Portable { preferred },
    })
}
fn report_route(route: &ConcreteRoute, label: &str) -> Route {
    Route {
        provider_id: route.provider_id.clone(),
        account_id: route.account_id.clone(),
        account_label: label.into(),
        model_id: route.model_id.clone(),
        protocol: route.protocol.label().into(),
        pool_id: route.pool_id.clone(),
        alias_id: route.alias_id.clone(),
        pool_revision: route.pool_revision.and_then(|r| u64::try_from(r).ok()),
        requested_tier: None,
        observed_tier: None,
    }
}

#[derive(Default)]
struct Received {
    tokens: Tokens,
    output: bool,
    first: Option<u64>,
    last: Option<u64>,
    finish: Option<FinishReason>,
    tool_calls: usize,
    failed: bool,
    rejection: Option<ConfirmedRejection>,
    confirmed_unsent: bool,
    retry: bool,
    dispatching: bool,
    settled: bool,
}
impl Received {
    /// The attempt validator's reading of termination (`completes_turn`): a
    /// clean Stop, or tool calls that arrived, completes the operation whether
    /// or not a separate Done frame followed. A failure never does.
    fn completed(&self) -> bool {
        !self.failed && completes_turn(self.finish.as_ref(), self.tool_calls)
    }
}
pub(crate) struct Receipt {
    pub selected: AcceptedSelection,
    pub reservation: ReservedOperation,
    observation: AttemptObservation,
    pricing: std::sync::OnceLock<kanto_contracts::providers::catalog::ModelPricing>,
    chat_id: i64,
    state: Mutex<Received>,
    started: std::time::Instant,
}
impl Receipt {
    /// Late current route checks share the existing reservation and captured
    /// binding. No new route, debit or catalog/default substitution is allowed.
    pub async fn authorize_current(&self, database: &Database, run: &str) -> anyhow::Result<()> {
        pools::check_owned_dispatch(
            database,
            &self.selected,
            &self.reservation,
            &pools::Owner::Run(run.to_owned()),
        )
        .await
    }
    pub fn observe(&self, event: &ChatStreamEvent) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let output = match event {
            ChatStreamEvent::Delta { text } | ChatStreamEvent::ThinkingDelta { text } => {
                !text.is_empty()
            }
            ChatStreamEvent::ToolCallStart { .. }
            | ChatStreamEvent::ToolCallArgumentsDelta { .. }
            | ChatStreamEvent::ToolCall { .. }
            | ChatStreamEvent::NativeReplay { .. } => true,
            _ => false,
        };
        if output {
            let elapsed = millis(self.started.elapsed());
            state.first.get_or_insert(elapsed);
            state.last = Some(elapsed);
            state.output = true;
        }
        match event {
            ChatStreamEvent::Usage {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            } => {
                use crate::providers::usage_reporting::observe_token_count;
                observe_token_count(&mut state.tokens.input, *input_tokens);
                observe_token_count(&mut state.tokens.output, *output_tokens);
                observe_token_count(&mut state.tokens.cached_input, *cache_read_tokens);
                observe_token_count(&mut state.tokens.cache_write, *cache_write_tokens);
                // The Anthropic and Radius parsers fold both cache counters into
                // normalized input. OpenAI-shaped usage includes cache reads.
                let protocol = self.reservation.route.protocol;
                if matches!(
                    protocol,
                    ModelProtocol::OpenAiResponses
                        | ModelProtocol::OpenAiCompatible
                        | ModelProtocol::AlibabaChatCompletions
                        | ModelProtocol::AnthropicMessages
                        | ModelProtocol::RadiusMessages
                ) {
                    state.tokens.cached_input_semantics = Subset::Included;
                }
                if matches!(
                    protocol,
                    ModelProtocol::AnthropicMessages | ModelProtocol::RadiusMessages
                ) {
                    state.tokens.cache_write_semantics = Subset::Included;
                } else if matches!(
                    protocol,
                    ModelProtocol::OpenAiResponses | ModelProtocol::OpenAiCompatible
                ) && state.tokens.cache_write.is_none()
                {
                    // These usage responses have no cache-write counter.
                    state.tokens.cache_write = Some(0);
                    state.tokens.cache_write_semantics = Subset::Additional;
                }
                state.tokens.source = format!(
                    "{} / {} stream usage",
                    self.reservation.route.provider_id,
                    protocol.label()
                );
            }
            ChatStreamEvent::ToolCall { .. } => state.tool_calls += 1,
            ChatStreamEvent::Finish { reason } => state.finish = Some(reason.clone()),
            ChatStreamEvent::Error { .. } => state.failed = true,
            _ => {}
        }
    }
    pub fn failure(&self, error: &anyhow::Error) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.failed = true;
        state.confirmed_unsent = error
            .downcast_ref::<crate::providers::inference::session::SessionFailure>()
            .is_some_and(|failure| {
                failure
                    .0
                    .is::<crate::providers::operations::realtime::session::AudioUploadRefused>()
            });
        let authentication_rejection = error
            .downcast_ref::<crate::providers::inference::ProviderHttpError>()
            .filter(|error| error.authentication_rejected)
            .map(|_| ConfirmedRejection {
                route: self.reservation.route.exact(),
                domain: pools::FailureDomain::Account(self.reservation.route.account_id.clone()),
                cooldown_until: Some(crate::providers::usage_reporting::now().saturating_add(60)),
            });
        state.rejection = authentication_rejection.or_else(|| {
            error
                .downcast_ref::<ConfirmedRejection>()
                .filter(|e| {
                    e.route == self.reservation.route.exact()
                        && e.domain.blocks(&self.reservation.route)
                })
                .cloned()
        });
    }
    /// Parent's SAME run effect guard invokes this only at a real frame/body
    /// send attempt (generic uncertain auxiliary effects also stay conservative).
    /// A GET transport probe checks authority without consuming this marker.
    pub async fn begin_generation(&self, database: &Database, run: &str) -> anyhow::Result<()> {
        let dispatched = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            anyhow::ensure!(
                !state.settled,
                "Provider operation is already settled; no retry was sent."
            );
            state.dispatching
        };
        anyhow::ensure!(!dispatched, "This original provider operation already claimed generation; no second send was authorized.");
        // The SAME writer's conditional reserved -> dispatching marker is also
        // authoritative when two callbacks both observed the volatile flag off.
        pools::begin_dispatch(database, &self.selected, &self.reservation, run).await?;
        self.mark_dispatching();
        Ok(())
    }
    pub fn mark_dispatching(&self) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .dispatching = true;
    }
    pub async fn close_unsent(&self, database: &Database) -> anyhow::Result<()> {
        let closed = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.dispatching || state.settled
        };
        if !closed {
            self.not_sent(database).await?;
        }
        Ok(())
    }
    /// Whether a send to the provider began; before that, nothing was spent.
    pub fn dispatched(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .dispatching
    }
    pub fn retry_allowed(&self) -> bool {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).retry
    }
    pub async fn not_sent(&self, database: &Database) -> anyhow::Result<()> {
        self.settle_not_sent(database, false).await
    }

    async fn settle_not_sent(&self, database: &Database, confirmed: bool) -> anyhow::Result<()> {
        {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.settled {
                return Ok(());
            }
            anyhow::ensure!(
                !state.dispatching || confirmed,
                "A generation send was attempted; its uncertain capacity cannot be refunded."
            );
        }
        let mut observation = self.copy_observation();
        observation.attempt.revision = 1;
        observation.attempt.observed_at = crate::providers::usage_reporting::now();
        observation.attempt.outcome = Outcome::Rejected;
        let mut tx = database.write_transaction().await?;
        let changed = pools::settle_operation_in(
            &mut tx,
            &self.selected,
            &self.reservation,
            if confirmed {
                AttemptOutcome::ConfirmedNotSent
            } else {
                AttemptOutcome::NotSent
            },
            observation.attempt.observed_at,
        )
        .await?;
        anyhow::ensure!(changed,
            "Original reservation is not independently confirmed unsent; its dispatch/Unknown custody was not refunded.");
        UsageReporting::settle_attempt_in(&mut tx, &observation, 0).await?;
        tx.commit().await?;
        self.state.lock().unwrap_or_else(|p| p.into_inner()).settled = true;
        Ok(())
    }
    fn copy_observation(&self) -> AttemptObservation {
        AttemptObservation {
            principal_id: self.observation.principal_id.clone(),
            attempt: self.observation.attempt.clone(),
        }
    }
    pub(in crate::runs::execution) fn compaction_chat(&self) -> Option<i64> {
        (self.observation.attempt.operation == "compaction").then_some(self.chat_id)
    }

    pub async fn settle(&self, database: &Database) -> anyhow::Result<()> {
        let (unsent, confirmed) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.settled {
                return Ok(());
            }
            (
                !state.dispatching || state.confirmed_unsent,
                state.confirmed_unsent,
            )
        };
        if unsent {
            return self.settle_not_sent(database, confirmed).await;
        }
        let (outcome, pool_outcome, tokens, first, last, rejection) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let completed = state.completed();
            let rejected = (!state.output && state.finish.is_none())
                .then(|| state.rejection.clone())
                .flatten();
            let outcome = if completed {
                Outcome::Succeeded
            } else if rejected.is_some() {
                Outcome::Rejected
            } else {
                Outcome::Unknown
            };
            let pool = if completed {
                AttemptOutcome::Completed {
                    reported_tokens: None,
                }
            } else if let Some(rejection) = &rejected {
                AttemptOutcome::ConfirmedRejected {
                    safe_to_retry: true,
                    failure_domain: rejection.domain.clone(),
                }
            } else if state.output {
                AttemptOutcome::PartialResponse
            } else {
                AttemptOutcome::Unknown
            };
            (
                outcome,
                pool,
                state.tokens.clone(),
                state.first,
                state.last,
                rejected,
            )
        };
        let now = crate::providers::usage_reporting::now();
        // No measured total is available in the stream contract. Conservative
        // declared token commitment stays until real adapter totals reconcile.
        let mut observation = self.copy_observation();
        let row = &mut observation.attempt;
        row.revision = 1;
        row.observed_at = now;
        row.outcome = outcome;
        row.tokens = tokens;
        row.cost_parts = self
            .pricing
            .get()
            .and_then(|pricing| crate::runs::usage::catalog_cost_parts(&row.tokens, pricing));
        row.duration_ms = Some(millis(self.started.elapsed()));
        row.first_token_ms = first;
        row.generation_ms = first.zip(last).map(|(a, b)| b.saturating_sub(a));
        let mut tx = database.write_transaction().await?;
        UsageReporting::settle_attempt_in(&mut tx, &observation, 0).await?;
        pools::settle_operation_in(
            &mut tx,
            &self.selected,
            &self.reservation,
            pool_outcome,
            now,
        )
        .await?;
        if let Some(rejection) = &rejection {
            pools::record_rejection_cooldown_in(&mut tx, rejection, &self.reservation.route, now)
                .await?;
        }
        tx.commit().await?;
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.retry = rejection.is_some();
        state.settled = true;
        Ok(())
    }
}
fn millis(duration: std::time::Duration) -> u64 {
    duration.as_millis().min(u128::from(u64::MAX)) as u64
}

#[cfg(test)]
mod termination_tests {
    use super::*;
    use crate::runs::execution::{validate_completed_answer, TurnPurpose};

    /// The usage receipt and the attempt validator read one stream ending the
    /// same way: whatever the reason, tool-call count or separate Done frame,
    /// the receipt settles the operation completed exactly when the attempt
    /// accepts the answer.
    #[test]
    fn the_receipt_and_the_attempt_agree_on_every_stream_ending() {
        let reasons = [
            None,
            Some(FinishReason::Stop),
            Some(FinishReason::ToolCalls),
            Some(FinishReason::Length),
            Some(FinishReason::ContentFilter),
            Some(FinishReason::Error),
            Some(FinishReason::Unknown),
        ];
        for finish in reasons {
            for tool_calls in [0, 1] {
                for done_frame in [false, true] {
                    let received = Received {
                        finish: finish.clone(),
                        tool_calls,
                        ..Default::default()
                    };
                    let accepted = validate_completed_answer(
                        &TurnPurpose::Answer,
                        &finish,
                        tool_calls,
                        done_frame,
                    )
                    .is_ok();
                    assert_eq!(
                        received.completed(),
                        accepted,
                        "{finish:?} with {tool_calls} tool calls (done frame: {done_frame})"
                    );
                }
            }
        }
    }

    #[test]
    fn a_clean_stop_needs_no_done_frame_and_a_failure_never_completes() {
        let stop = Received {
            finish: Some(FinishReason::Stop),
            ..Default::default()
        };
        assert!(stop.completed(), "a clean Stop is a complete end");
        let failed = Received {
            finish: Some(FinishReason::Stop),
            failed: true,
            ..Default::default()
        };
        assert!(!failed.completed(), "a failed stream never completes");
    }
}

#[cfg(test)]
mod tests;
