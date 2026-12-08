//! Turn execution: one provider attempt per turn, streaming events, usage and
//! runtime announcement. The loop that drives turns lives in `coordinator`.
use crate::credentials::scrub::Scrubber;
use crate::credentials::service::RotationPersistenceFailure;
use crate::providers::accounts::ProviderAccount;
use crate::providers::inference::attempt::{AttemptCancelled, AttemptControl};
use crate::providers::inference::client::{RetryRecording, STREAM_QUEUE};
use crate::providers::inference::ProviderTimeout;
use crate::runs::cancellation::RunCancelled;
use crate::runs::coordinator::{cache_identity, AgentTurn, RunContext, RuntimeCandidate};
use crate::runs::execution::stream::ProviderStream;
use futures_util::FutureExt as _;
use kanto_contracts::providers::wire::{
    completes_turn, ChatMessage, ChatRequest, ChatResponse, ChatStreamEvent, ToolCall,
    ToolDefinition,
};
use kanto_contracts::runs::AgentEvent;
use std::collections::HashSet;
use std::sync::Arc;

mod capture;
pub(crate) mod dispatch;
pub(crate) mod stream;

pub async fn send_turn(
    context: &RunContext<'_>,
    runtimes: &[RuntimeCandidate],
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
    thinking_variant: Option<crate::providers::ThinkingVariant>,
    speed_variant: Option<crate::providers::SpeedVariant>,
    run_id: &str,
    chat_id: i64,
    turn: usize,
    accepted_call_ids: &HashSet<String>,
    parent_progress: Option<(&str, &str)>,
) -> anyhow::Result<AgentTurn> {
    let (runtime, model_id, account) = runtimes
        .iter()
        .find_map(|runtime| {
            Some((
                runtime,
                runtime.model_ids.first()?,
                runtime.accounts.first()?,
            ))
        })
        .ok_or_else(|| anyhow::anyhow!("No provider runtime accepted the request."))?;
    // No output does not prove no delivery. Resolve one authorized candidate,
    // then submit once: neither transient errors nor timeouts authorize replay
    // or changing accounts/models. Proven pre-delivery transport fallback stays
    // inside the adapter-owned session implementation.
    crate::runs::cancellation::ensure_not_cancelled(
        context.database,
        run_id,
        &context.handles.lifecycle,
    )
    .await?;
    crate::runs::lifecycle::update_phase(
        context.database,
        run_id,
        crate::runs::lifecycle::RunPhase::Provider,
        1,
    )
    .await?;
    crate::runs::events::append_event(
        context.database,
        run_id,
        &AgentEvent::TurnStarted { turn, attempt: 1 },
    )
    .await?;
    if let Some((parent_run_id, agent_id)) = parent_progress {
        crate::runs::events::append_event(
            context.database,
            parent_run_id,
            &AgentEvent::ChildRunProgress {
                run_id: run_id.into(),
                agent_id: agent_id.into(),
                status: "running".into(),
                detail: "Working".into(),
            },
        )
        .await?;
    }
    send_runtime_attempt(
        context,
        runtime,
        model_id,
        account,
        messages,
        tools,
        thinking_variant,
        speed_variant,
        run_id,
        chat_id,
        TurnPurpose::Answer,
        Some(turn),
        Some(accepted_call_ids),
    )
    .await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TurnPurpose {
    Answer,
    Compaction,
}

#[allow(clippy::too_many_arguments)]
pub async fn send_runtime_attempt(
    context: &RunContext<'_>,
    runtime: &RuntimeCandidate,
    model_id: &str,
    account: &ProviderAccount,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
    thinking_variant: Option<crate::providers::ThinkingVariant>,
    speed_variant: Option<crate::providers::SpeedVariant>,
    run_id: &str,
    chat_id: i64,
    purpose: TurnPurpose,
    answer_turn: Option<usize>,
    accepted_call_ids: Option<&HashSet<String>>,
) -> anyhow::Result<AgentTurn> {
    let logical = stream::operation::LogicalOperation::load(
        context,
        runtime,
        model_id,
        &account.id,
        run_id,
        messages,
        tools,
        thinking_variant,
        purpose,
    )
    .await?;
    if logical.request.voice_call.is_some() {
        crate::providers::operations::realtime::transcription::pending(
            context,
            &logical.request,
            run_id,
            messages,
            tools,
            purpose == TurnPurpose::Compaction,
        )
        .await?;
    }
    // Only an exact-bound adapter rejection with no output unlocks alternatives
    // inside this accepted logical operation. Partial/unknown never qualify.
    let mut changed_before_send = 0;
    loop {
        let (concrete, receipt) = match logical.reserve(context, run_id).await {
            Ok(reserved) => reserved,
            Err(error) => {
                stream::operation::report_model_gone(context, run_id, &error).await?;
                return Err(error);
            }
        };
        let concrete_model = receipt.reservation.route.model_id.clone();
        let concrete_account = concrete
            .accounts
            .first()
            .ok_or_else(|| anyhow::anyhow!("Reserved account unavailable."))?;
        let concrete_cache = cache_identity(
            &context.data_dir.to_string_lossy(),
            &concrete.principal_id,
            &concrete_account.id,
            chat_id,
        );
        if messages
            .iter()
            .filter_map(|m| m.native.as_ref())
            .any(|native| {
                concrete
                    .models
                    .iter()
                    .find(|m| m.id == concrete_model)
                    .is_none_or(|m| m.endpoint != native.endpoint)
            })
        {
            receipt.not_sent(context.database).await?;
            anyhow::bail!("Private continuation endpoint changed; no request was sent.");
        }
        let result = send_concrete_attempt(
            context,
            &concrete,
            &concrete_model,
            concrete_account,
            messages,
            tools,
            thinking_variant,
            speed_variant,
            run_id,
            concrete_cache,
            chat_id,
            purpose,
            answer_turn,
            accepted_call_ids,
            Arc::clone(&receipt),
        )
        .await;
        if let Err(error) = &result {
            let closed = receipt.close_unsent(context.database).await;
            if error.is::<RotationPersistenceFailure>() {
                if closed.is_err() {
                    tracing::warn!(
                        %run_id,
                        "Unsent provider attempt could not be closed after credential rotation failed"
                    );
                }
                return result;
            }
            closed?;
        }
        // The account's model list or quota was refreshed between choosing the
        // route and sending, and nothing was sent: choose the route again.
        let changed = result.as_ref().err().is_some_and(|error| {
            matches!(
                error.downcast_ref::<crate::providers::pools::Failure>(),
                Some(crate::providers::pools::Failure::Conflict)
            )
        }) && !receipt.dispatched();
        match result {
            Err(_) if receipt.retry_allowed() => continue,
            Err(_) if changed && changed_before_send < 3 => {
                changed_before_send += 1;
                continue;
            }
            Err(error) => {
                if let Some(stop) = usage_limit_for_error(
                    &error,
                    context.database,
                    &concrete.principal_id,
                    &concrete.provider_id,
                    concrete_account,
                    &concrete_model,
                )
                .await
                {
                    return Err(error.context(stop));
                }
                return Err(error);
            }
            Ok(turn) => return Ok(turn),
        }
    }
}

async fn usage_limit_for_error(
    error: &anyhow::Error,
    database: &crate::storage::db::Database,
    principal: &str,
    provider: &str,
    account: &ProviderAccount,
    model: &str,
) -> Option<kanto_contracts::runs::RunStop> {
    use crate::providers::inference::{session::SessionFailure, ProviderHttpError};

    let failure = error
        .downcast_ref::<ProviderHttpError>()
        .or_else(|| error.downcast_ref::<SessionFailure>()?.0.downcast_ref())?;
    if failure.reason != kanto_contracts::providers::ProviderFailureReason::QuotaExceeded {
        return None;
    }
    let now = crate::providers::usage_reporting::now();
    let resets_at = match failure.retry_after {
        Some(delay) => i64::try_from(delay.as_secs())
            .ok()
            .and_then(|seconds| now.checked_add(seconds))
            .and_then(|reset| reset.checked_add(i64::from(delay.subsec_nanos() != 0))),
        None => crate::providers::usage_reporting::quota_decision(
            database,
            principal,
            provider,
            &account.id,
            now,
        )
        .await
        .ok()
        .flatten()
        .and_then(|quota| quota.recovery_at_after_rejection)
        .filter(|reset| *reset >= now),
    };
    Some(kanto_contracts::runs::RunStop::UsageLimit {
        provider: provider.into(),
        account_id: account.id.clone(),
        account_label: account.label.clone(),
        model: model.into(),
        resets_at,
    })
}

#[allow(clippy::too_many_arguments)]
async fn send_concrete_attempt(
    context: &RunContext<'_>,
    runtime: &RuntimeCandidate,
    model_id: &str,
    account: &ProviderAccount,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
    thinking_variant: Option<crate::providers::ThinkingVariant>,
    speed_variant: Option<crate::providers::SpeedVariant>,
    run_id: &str,
    cache_key: String,
    chat_id: i64,
    purpose: TurnPurpose,
    answer_turn: Option<usize>,
    accepted_call_ids: Option<&HashSet<String>>,
    receipt: Arc<stream::operation::Receipt>,
) -> anyhow::Result<AgentTurn> {
    // Effect-time revocation gate: a principal disabled or demoted, or a task,
    // project or bot grant moved since admission, must not reach the provider.
    crate::runs::service::require_current_authority(context.database, run_id).await?;
    dispatch::reserve_model(context, run_id).await?;
    let execution = crate::runs::service::load_execution(context.database, run_id).await?;
    let worker = execution
        .as_ref()
        .is_some_and(|(_, _, parent, _, _)| parent.is_some());
    // Fail closed before dispatch if the saved-secret check cannot run.
    let secrets = match Scrubber::load(context.database).await {
        Ok(scrub) => scrub,
        Err(error) => {
            receipt.not_sent(context.database).await?;
            return Err(error);
        }
    };
    let mut messages = messages.to_vec();
    let voice_call = execution.and_then(|(_, admitted, _, _, _)| {
        if purpose == TurnPurpose::Answer {
            messages.extend(crate::extensions::bindings::instruction_message(
                &admitted.instruction_bundles,
            ));
        }
        admitted.voice_call
    });
    let request = ChatRequest {
        operation_output_budget: {
            let tokens = receipt.selected.requirements().output_tokens;
            (tokens > 0).then_some(tokens)
        },
        cache_key: Some(cache_key.clone()),
        realtime_text_only: purpose != TurnPurpose::Answer || worker,
        realtime_call: voice_call,
        provider_id: runtime.provider_id.clone(),
        model_id: model_id.to_owned(),
        account_id: Some(account.id.clone()),
        api_key: String::new(),
        messages,
        thinking_variant,
        speed_variant,
        tools: tools.to_vec(),
        tool_choice: Default::default(),
    };
    if let Err(error) = crate::runs::cancellation::ensure_not_cancelled(
        context.database,
        run_id,
        &context.handles.lifecycle,
    )
    .await
    {
        receipt.not_sent(context.database).await?;
        return Err(error);
    }
    // The original effect guard journals dispatch at the actual body/frame,
    // not preparation or a no-generation transport probe.
    let request_started = std::time::Instant::now();
    let mut stream = match provider_stream(
        context,
        request,
        &runtime.principal_id,
        Some(runtime.catalog_revision),
        run_id,
        answer_turn,
        Some(Arc::clone(&receipt)),
    ) {
        Ok(stream) => stream,
        Err(error) => {
            receipt.not_sent(context.database).await?;
            return Err(error);
        }
    };
    let mut state = AttemptStreamState::default();
    let drive = drive_attempt(
        context,
        run_id,
        &purpose,
        runtime,
        model_id,
        &cache_key,
        request_started,
        accepted_call_ids,
        &mut stream,
        &secrets,
        &mut state,
    )
    .await;
    // One cleanup boundary: stop new local provider work, record everything
    // the producer already delivered, and join the producer task before this
    // attempt settles or returns.
    let cleanup = stream.quiesce(&purpose, &mut state.thinking).await;
    if let Err(error) = cleanup.and(drive) {
        persist_partial_reasoning(context, run_id, &purpose).await;
        return Err(error);
    }
    let selected_model = runtime.models.iter().find(|m| m.id == model_id);
    let context_window = selected_model
        .as_ref()
        .and_then(|model| model.capabilities.context_window.value().copied());
    let pricing = selected_model
        // Realtime reports aggregate audio/text token counts. Text rates cannot
        // price that mixture; retain counts while leaving these costs unknown.
        .filter(|model| !model.supports(crate::providers::ProviderOperation::Realtime))
        .map(|model| model.pricing())
        .unwrap_or_default();
    let milliseconds =
        |duration: std::time::Duration| duration.as_millis().min(u128::from(u64::MAX)) as u64;
    let metrics = kanto_contracts::inspection::RequestMetrics {
        provider: runtime.provider_id.clone(),
        model: model_id.to_owned(),
        purpose: match purpose {
            TurnPurpose::Answer => "answer",
            TurnPurpose::Compaction => "compaction",
        }
        .into(),
        ttft_ms: state.first_output.map(milliseconds),
        elapsed_ms: milliseconds(request_started.elapsed()),
        generation_ms: state
            .first_output
            .zip(state.last_output)
            .map(|(first, last)| milliseconds(last.saturating_sub(first))),
        input_tokens: state.input_tokens,
        output_tokens: state.output_tokens,
        cache_read_tokens: state.cache_read_tokens,
        cache_write_tokens: state.cache_write_tokens,
    };
    if crate::conversations::inspection::record_metrics(context.database, chat_id, &metrics)
        .await
        .is_err()
    {
        tracing::warn!("Request metrics could not be recorded");
    }
    if let Some(input_tokens) = state.input_tokens {
        let usage = crate::runs::usage::persist_context_usage(
            context.database,
            run_id,
            &runtime.provider_id,
            model_id,
            input_tokens,
            state.output_tokens.unwrap_or(0),
            state.cache_read_tokens.unwrap_or(0),
            state.cache_write_tokens.unwrap_or(0),
            context_window,
            &pricing,
        )
        .await?;
        crate::runs::events::append_event(
            context.database,
            run_id,
            &AgentEvent::ContextUsage {
                provider_id: usage.provider_id,
                model_id: usage.model_id,
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                context_window: usage.context_window,
                cache_read_tokens: state.cache_read_tokens,
                cache_write_tokens: state.cache_write_tokens,
                input_cost: usage.input_cost,
                output_cost: usage.output_cost,
                cache_read_cost: usage.cache_read_cost,
                cache_write_cost: usage.cache_write_cost,
            },
        )
        .await?;
    }
    if let Some(error) = state.stream_error {
        persist_partial_reasoning(context, run_id, &purpose).await;
        return Err(error);
    }
    // EOF after partial output is not a final answer. An answer attempt must
    // end through an explicitly completed upstream turn; a closed HTTP body,
    // a length cutoff, a content filter or an unknown protocol state must not
    // manufacture completion. A silent stream already failed inside the
    // provider client and surfaces through `stream_error` above.
    if let Err(error) = validate_completed_answer(
        &purpose,
        &state.finish_reason,
        state.tool_calls.len(),
        state.ended,
    ) {
        persist_partial_reasoning(context, run_id, &purpose).await;
        return Err(error);
    }
    announce_runtime(
        context,
        run_id,
        runtime,
        model_id,
        &mut state.selected_announced,
    )
    .await?;
    Ok(AgentTurn {
        replay: state.native_replay,
        public_tool_calls: (!state.public_tool_calls.is_empty()).then_some(state.public_tool_calls),
        context_tokens: state
            .input_tokens
            .map(|input| input.saturating_add(state.output_tokens.unwrap_or(0))),
        response: ChatResponse {
            finish_reason: None,
            text: state.text,
            tool_calls: state.tool_calls,
            ..Default::default()
        },
        thinking: state.thinking,
        finish_reason: state.finish_reason,
    })
}

/// Received attempt state owned by [`send_runtime_attempt`]. Keeping the
/// buffers here instead of inside the drive loop lets the cleanup drain extend
/// them with events the producer already queued when the attempt stopped
/// consuming.
#[derive(Default)]
struct AttemptStreamState {
    text: String,
    thinking: String,
    native_replay: Option<crate::providers::NativeReplay>,
    tool_calls: Vec<ToolCall>,
    public_tool_calls: Vec<ToolCall>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    finish_reason: Option<kanto_contracts::providers::wire::FinishReason>,
    stream_error: Option<anyhow::Error>,
    ended: bool,
    selected_announced: bool,
    first_output: Option<std::time::Duration>,
    last_output: Option<std::time::Duration>,
}

/// Drive one provider stream to its terminal frame or cancellation, recording
/// public events exactly as the attempt loop did. Every error return leaves the
/// received buffers in `state`, so the caller still materializes them and joins
/// the owned producer before settling.
#[allow(clippy::too_many_arguments)]
async fn drive_attempt(
    context: &RunContext<'_>,
    run_id: &str,
    purpose: &TurnPurpose,
    runtime: &RuntimeCandidate,
    model_id: &str,
    cache_key: &str,
    request_started: std::time::Instant,
    accepted_call_ids: Option<&HashSet<String>>,
    stream: &mut ProviderStream,
    secrets: &Scrubber,
    state: &mut AttemptStreamState,
) -> anyhow::Result<()> {
    let control = Arc::clone(&stream.control);
    let selected_model = runtime.models.iter().find(|model| model.id == model_id);
    loop {
        let event = tokio::select! {
            event = stream.next() => event,
            cancelled = crate::runs::cancellation::wait_for_cancellation(context.database, run_id, &context.handles.lifecycle) => {
                // Close the local send boundary before anything else: from here
                // on the producer refuses a new provider request, and the
                // caller's quiesce drains what it already received and joins
                // the task before this attempt settles.
                control.cancel();
                return Err(cancelled.err().unwrap_or_else(|| RunCancelled.into()));
            }
        };
        let Some(event) = event else { break };
        // Reject a reused ID before any start or argument delta can reopen a
        // settled invocation for failure cleanup. Final calls can arrive alone.
        if let Some(accepted) = accepted_call_ids {
            let duplicate = match &event {
                ChatStreamEvent::ToolCallStart { id, .. }
                | ChatStreamEvent::ToolCallArgumentsDelta { id, .. } => accepted.contains(id),
                ChatStreamEvent::ToolCall { call } => {
                    accepted.contains(&call.id)
                        || state.tool_calls.iter().any(|earlier| earlier.id == call.id)
                }
                _ => false,
            };
            anyhow::ensure!(!duplicate, "Provider reused a tool call ID.");
        }
        let model_output = match &event {
            ChatStreamEvent::Delta { text } | ChatStreamEvent::ThinkingDelta { text } => {
                !text.is_empty()
            }
            ChatStreamEvent::ToolCallStart { .. }
            | ChatStreamEvent::ToolCallArgumentsDelta { .. }
            | ChatStreamEvent::ToolCall { .. } => true,
            _ => false,
        };
        if model_output {
            let now = request_started.elapsed();
            state.first_output.get_or_insert(now);
            state.last_output = Some(now);
        }
        if *purpose != TurnPurpose::Answer {
            match &event {
                ChatStreamEvent::Delta { text: delta } => {
                    state.text.push_str(delta);
                    continue;
                }
                ChatStreamEvent::ThinkingDelta { text: delta } => {
                    state.thinking.push_str(delta);
                    continue;
                }
                ChatStreamEvent::ToolCallStart { .. }
                | ChatStreamEvent::ToolCallArgumentsDelta { .. } => continue,
                _ => {}
            }
        }
        match event {
            ChatStreamEvent::NativeReplay { protocol, items } => {
                state.native_replay = Some(crate::providers::NativeReplay {
                    checkpoint: None,
                    scope: cache_key.to_owned(),
                    model_id: model_id.to_owned(),
                    endpoint: selected_model
                        .map(|model| model.endpoint.clone())
                        .unwrap_or_default(),
                    protocol,
                    items,
                });
            }
            // Public reasoning deltas are recorded durably by the attempt-owned
            // capture before they are forwarded; the consumer only keeps the
            // exact received prefix in memory for the turn and transcript.
            ChatStreamEvent::Delta { text: delta } => {
                // Retain the received text before the fallible announce: if the
                // attempt fails here, the cleanup path must still materialize
                // every delta already recorded durably by the capture.
                state.text.push_str(&delta);
                announce_runtime(
                    context,
                    run_id,
                    runtime,
                    model_id,
                    &mut state.selected_announced,
                )
                .await?;
            }
            ChatStreamEvent::ThinkingDelta { text: delta } => {
                // Same received-evidence rule as the answer delta: the durable
                // capture has already appended this chunk, so a fallible
                // announce must not strand it outside the in-memory prefix the
                // cleanup materializes.
                state.thinking.push_str(&delta);
                announce_runtime(
                    context,
                    run_id,
                    runtime,
                    model_id,
                    &mut state.selected_announced,
                )
                .await?;
            }
            ChatStreamEvent::Usage {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            } => {
                use crate::providers::usage_reporting::observe_token_count;
                observe_token_count(&mut state.input_tokens, input_tokens);
                observe_token_count(&mut state.output_tokens, output_tokens);
                observe_token_count(&mut state.cache_read_tokens, cache_read_tokens);
                observe_token_count(&mut state.cache_write_tokens, cache_write_tokens);
            }
            ChatStreamEvent::ToolCallStart { id, name } => {
                announce_runtime(
                    context,
                    run_id,
                    runtime,
                    model_id,
                    &mut state.selected_announced,
                )
                .await?;
                crate::runs::events::append_event(
                    context.database,
                    run_id,
                    &AgentEvent::ToolStarted {
                        call_id: id,
                        name,
                        target: None,
                        presentation_json: None,
                    },
                )
                .await?;
            }
            ChatStreamEvent::ToolCallArgumentsDelta { id, delta } => {
                announce_runtime(
                    context,
                    run_id,
                    runtime,
                    model_id,
                    &mut state.selected_announced,
                )
                .await?;
                // With saved secrets, only publish a complete, decoded and
                // redacted argument value. A secret may span multiple deltas
                // or be written using JSON escapes.
                if secrets.is_empty() && !delta.is_empty() {
                    crate::runs::events::append_event(
                        context.database,
                        run_id,
                        &AgentEvent::ToolArgumentsDelta { call_id: id, delta },
                    )
                    .await?;
                }
            }
            ChatStreamEvent::ToolCall { call } => {
                announce_runtime(
                    context,
                    run_id,
                    runtime,
                    model_id,
                    &mut state.selected_announced,
                )
                .await?;
                if *purpose == TurnPurpose::Answer {
                    let mut public = call.clone();
                    let current = Scrubber::load(context.database).await?;
                    let scrub = secrets.combined(&current);
                    if !scrub.is_empty() {
                        scrub.redact_named_json(&mut public.arguments)?;
                        crate::runs::events::append_event(
                            context.database,
                            run_id,
                            &AgentEvent::ToolArgumentsDelta {
                                call_id: public.id.clone(),
                                delta: serde_json::to_string(&public.arguments)?,
                            },
                        )
                        .await?;
                    }
                    state.public_tool_calls.push(public);
                }
                state.tool_calls.push(call);
            }
            ChatStreamEvent::Finish { reason } => state.finish_reason = Some(reason),
            ChatStreamEvent::Error { message, .. } => {
                state.stream_error = Some(anyhow::anyhow!(message));
            }
            ChatStreamEvent::Done => {
                state.ended = true;
                break;
            }
        }
    }
    Ok(())
}

/// Received provider reasoning is durable even when its turn does not complete.
/// Cancellation, transport errors and truncated/filtered/unknown terminal
/// states keep the exact deltas in the run event log; this materializes the
/// same received text as a transcript message so reload and paging show what
/// the stream already showed. It reads the log, never this consumer's buffer:
/// after a cleanup timeout the provider task can still append, and a receipt
/// written from a shorter buffer would hide the suffix from recovery. A
/// completed turn persists its reasoning in the coordinator and never reaches
/// this helper. Compaction is internal and never becomes visible reasoning.
async fn persist_partial_reasoning(context: &RunContext<'_>, run_id: &str, purpose: &TurnPurpose) {
    if *purpose != TurnPurpose::Answer {
        return;
    }
    if let Err(error) = crate::storage::db::queries::runs::reasoning::materialize_pending_reasoning(
        context.database,
        run_id,
    )
    .await
    {
        // Durable deltas remain replayable even if the transcript write fails.
        // The root or child settlement reports the persistence failure.
        tracing::warn!(%error, "Partial provider reasoning could not be materialized");
    }
}

/// Only an explicitly completed upstream turn may become a normal answer, as
/// `completes_turn` reads it: `Stop` and, when the calls they announce actually
/// arrived, `ToolCalls`. The usage receipt asks the same rule. Length cutoffs,
/// content filters, transport errors and unknown/future finish states stay
/// incomplete: partial output remains in the durable event log, no unconfirmed
/// tool call executes, and the run fails instead of committing a half answer. A
/// terminal frame without a finish reason is likewise incomplete. Compaction
/// owns its own stricter check.
fn validate_completed_answer(
    purpose: &TurnPurpose,
    finish_reason: &Option<kanto_contracts::providers::wire::FinishReason>,
    tool_calls: usize,
    ended: bool,
) -> anyhow::Result<()> {
    use kanto_contracts::providers::wire::FinishReason;
    if *purpose != TurnPurpose::Answer || completes_turn(finish_reason.as_ref(), tool_calls) {
        return Ok(());
    }
    // Only non-completions remain; name the reason.
    Err(match finish_reason {
        Some(FinishReason::ToolCalls) => anyhow::anyhow!(
            "Provider announced tool calls but delivered none; no completion was accepted."
        ),
        Some(FinishReason::Length) => {
            anyhow::anyhow!("Provider stopped at the length limit; no completion was accepted.")
        }
        Some(FinishReason::ContentFilter) => {
            anyhow::anyhow!("Provider refused with a content filter; no completion was accepted.")
        }
        Some(FinishReason::Error) => {
            anyhow::anyhow!("Provider reported an error finish; no completion was accepted.")
        }
        Some(FinishReason::Unknown) => anyhow::anyhow!(
            "Provider reported an unknown finish state; no completion was accepted."
        ),
        None if ended => anyhow::anyhow!(
            "Provider terminal frame carried no finish reason; no completion was accepted."
        ),
        // `Stop` completed above, so only a missing reason without a terminal
        // frame reaches this arm.
        Some(FinishReason::Stop) | None => anyhow::anyhow!(
            "Provider stream ended without a terminal marker; no completion was accepted."
        ),
    })
}

pub async fn announce_runtime(
    context: &RunContext<'_>,
    run_id: &str,
    runtime: &RuntimeCandidate,
    model_id: &str,
    announced: &mut bool,
) -> anyhow::Result<()> {
    if !*announced {
        crate::runs::events::append_event(
            context.database,
            run_id,
            &AgentEvent::RuntimeSelected {
                provider_id: runtime.provider_id.clone(),
                model_id: model_id.to_owned(),
            },
        )
        .await?;
        *announced = true;
    }
    Ok(())
}

/// The run loop's provider stream. One attempt-owned cleanup task runs the
/// transport into a private bounded channel, records every received public
/// reasoning frame in the existing durable event log before forwarding it
/// through a second bounded channel, and keeps the physical run-owner clone
/// until that cleanup ends. The task is owned by the runtime lifecycle and
/// stays attached to the returned [`ProviderStream`] until the attempt
/// consumes its terminal frame or quiesces it, so aborting or unwinding the
/// consumer cannot detach a producer that still owns a local send boundary, an
/// in-flight request or a returned credential rotation. Returns
/// `RuntimeStopping` when the runtime closed its gate first, so no provider
/// request is started after shutdown.
fn provider_stream(
    context: &RunContext<'_>,
    request: ChatRequest,
    principal: &str,
    revision: Option<i64>,
    run_id: &str,
    answer_turn: Option<usize>,
    receipt: Option<Arc<stream::operation::Receipt>>,
) -> anyhow::Result<ProviderStream> {
    provider_stream_owned(
        context,
        request,
        principal,
        revision,
        run_id,
        answer_turn,
        AttemptControl::new(),
        receipt,
    )
}

#[allow(clippy::too_many_arguments)]
fn provider_stream_owned(
    context: &RunContext<'_>,
    request: ChatRequest,
    principal: &str,
    revision: Option<i64>,
    run_id: &str,
    answer_turn: Option<usize>,
    control: Arc<AttemptControl>,
    receipt: Option<Arc<stream::operation::Receipt>>,
) -> anyhow::Result<ProviderStream> {
    // Both queues are bounded: when the consumer or the durable log falls
    // behind, the pump stops reading the transport and the transport stops
    // reading the provider body, instead of buffering the rest of the stream.
    let (public_tx, public_rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let (attempt_tx, mut attempt_rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let producer_control = Arc::clone(&control);
    let database = context.database.clone();
    let credentials = context.credentials.clone();
    let provider_sessions = context.handles.provider_sessions.clone();
    let provider_operations = context.handles.provider_operations.clone();
    let lifecycle = context.handles.lifecycle.clone();
    let provider_context = context.capture_provider_context();
    let principal = principal.to_owned();
    let capture = Arc::new(capture::AttemptCapture::new(
        answer_turn.is_some(),
        context.run_owner(),
        Arc::clone(&lifecycle),
        receipt.clone(),
    ));
    let pump_capture = Arc::clone(&capture);
    let pump_run_id = run_id.to_owned();
    let Some(task) = lifecycle.spawn(
        crate::resources::OwnedWork::ProviderStream,
        Some(run_id.to_owned()),
        async move {
            // The transport future is the internal panic boundary. Wrapping the
            // single polled future in `catch_unwind` keeps this cleanup task,
            // its private frame queue, capture and run-owner clone alive when
            // the transport panics after already queuing public frames; the
            // previous shape unwound the whole pump and dropped all of them.
            let transport_tx = attempt_tx.clone();
            let mut attempt = Box::pin(std::panic::AssertUnwindSafe(async {
                let (_, admitted, _, _, _) = crate::runs::service::load_execution(&database, &pump_run_id).await?
                    .ok_or_else(|| anyhow::anyhow!("Accepted provider attempt is unavailable."))?;
                anyhow::ensure!(admitted.execution_principal() == Some(principal.as_str()), "Captured provider principal changed.");
                let context = provider_context.borrowed();
                let guard = dispatch::provider_http_guard_with_receipt(&context, &admitted, &pump_run_id, receipt);
                crate::providers::inference::client::stream_chat_attempt(
                    &database,
                    &credentials,
                    &provider_sessions,
                    &provider_operations,
                    request,
                    &principal,
                    revision,
                    &producer_control,
                    transport_tx.clone(),
                    guard,
                    answer_turn.map(|turn| RetryRecording {
                        run_id: &pump_run_id,
                        turn,
                        database: &database,
                    }),
                ).await
            }));
            // The transport owns its own sender clone; dropping ours lets the
            // drain below terminate once the attempt future is dropped.
            drop(attempt_tx);
            let mut failure: Option<anyhow::Error> = None;
            let mut output_error = None;
            loop {
                tokio::select! {
                    biased;
                    outcome = std::panic::AssertUnwindSafe(attempt.as_mut()).catch_unwind() => {
                        match outcome {
                            Ok(result) => failure = result.err(),
                            Err(_payload) => {
                                // Contained: the transport future was dropped by
                                // the unwind below, so the drain terminates after
                                // every frame it queued before panicking. The
                                // panic payload is arbitrary process data; never
                                // copy it into tracing, the durable capture or
                                // the public error.
                                tracing::warn!(
                                    run_id = %pump_run_id,
                                    "Provider transport panicked; the attempt is reported failed with no retry"
                                );
                                failure = Some(anyhow::anyhow!(
                                    "Provider transport panicked; the attempt is reported failed with no retry."
                                ));
                            }
                        }
                        break;
                    }
                    event = attempt_rx.recv() => {
                        match event {
                            Some(event) => {
                                if output_error.is_none() {
                                    output_error = pump_capture.publish(&database, &pump_run_id, event, &public_tx).await.err();
                                    if output_error.is_some() {
                                        producer_control.cancel();
                                    }
                                }
                            }
                            None => break,
                        }
                    }
                }
            }
            // Dropping the attempt releases its sender clone, so the drain sees
            // every frame the transport produced before it stopped or panicked.
            drop(attempt);
            drop(transport_tx);
            while let Some(event) = attempt_rx.recv().await {
                if output_error.is_none() {
                    output_error = pump_capture.publish(&database, &pump_run_id, event, &public_tx).await.err();
                }
            }
            let rotation_failure = failure
                .as_ref()
                .and_then(|error| error.downcast_ref::<RotationPersistenceFailure>())
                .copied();
            if let Some(error) = failure.as_ref() {
                let retryable = crate::providers::inference::provider_error_retryable(error);
                let message = if let Some(failure) = rotation_failure {
                    failure.to_string()
                } else if error.downcast_ref::<AttemptCancelled>().is_some()
                    || error
                        .downcast_ref::<crate::providers::inference::session::SessionFailure>()
                        .is_some()
                    || error.is::<ProviderTimeout>()
                    || error
                        .downcast_ref::<crate::providers::protocols::IncompatibleWindow>()
                        .is_some()
                    || error
                        .downcast_ref::<crate::providers::inference::ProviderHttpError>()
                        .is_some()
                {
                    error.to_string()
                } else {
                    "The provider request failed; the account or model may have changed."
                        .into()
                };
                let _ = public_tx
                    .send(ChatStreamEvent::Error { message, retryable })
                    .await;
                let _ = public_tx.send(ChatStreamEvent::Done).await;
            }
            let settlement = pump_capture.settle_operation(&database, failure.as_ref().or(output_error.as_ref())).await;
            let finished = pump_capture.finish(&database, &pump_run_id, &public_tx).await;
            if let Some(failure) = rotation_failure {
                if output_error.is_some() || settlement.is_err() || finished.is_err() {
                    tracing::warn!(
                        run_id = %pump_run_id,
                        "Provider attempt output or cleanup failed after credential rotation failed"
                    );
                }
                // Keep the re-sign-in instruction without exposing the write error.
                return Err(failure.into());
            }
            if let Some(error) = output_error {
                return Err(error);
            }
            settlement?;
            finished?;
            if let Some(error) = failure.filter(|e| e.downcast_ref::<AttemptCancelled>().is_none()) {
                if error.downcast_ref::<crate::providers::inference::session::SessionFailure>().is_some()
                    || error.downcast_ref::<crate::providers::inference::ProviderHttpError>().is_some()
                    || error.is::<ProviderTimeout>()
                {
                    return Err(error);
                }
                anyhow::bail!("Couldn't finish.");
            }
            Ok(())
        },
    ) else {
        return Err(crate::runs::cancellation::RuntimeStopping.into());
    };
    Ok(ProviderStream {
        rx: public_rx,
        task: Some(task),
        control,
        _capture: capture,
    })
}

#[cfg(test)]
mod tests;
