//! Explicit optional ASR is a separately reserved/accounted native effect.
//! It finishes before the realtime generation reservation, so an account with
//! concurrency one cannot deadlock against its own response slot.
use super::session::MediaEnded;
use crate::{
    providers::{
        operations::media::dispatch::{Reservation, ReservedDispatch},
        pools,
        usage_reporting::{AttemptObservation, UsageReporting},
    },
    runs::{context::AdmittedRunRequest, coordinator::RunContext},
    storage::db::queries::conversations::calls as queries,
};
use kanto_contracts::{
    media_settings::{MediaKind, MediaState},
    providers::{
        pools::ModelSelection,
        usage::reporting::*,
        wire::{ChatContentPart, ChatMessage, ChatRequest, ToolDefinition},
    },
};
use std::sync::Arc;

pub(crate) async fn pending(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
    text_only: bool,
) -> anyhow::Result<()> {
    let Some(call) = request.voice_call.as_deref() else {
        return Ok(());
    };
    let principal = request
        .execution_principal()
        .ok_or_else(|| anyhow::anyhow!("Voice run has no principal."))?;
    let retained = context
        .handles
        .provider_sessions
        .1
        .retained(call, principal)?;
    let view = crate::storage::db::queries::conversations::calls::binding(
        context.database,
        principal,
        call,
    )
    .await?;
    anyhow::ensure!(
        request.preferred_provider_id.as_deref() == Some(view.provider_id.as_str())
            && request.preferred_model_id.as_deref() == Some(view.model.as_str())
            && request.preferred_account_id.as_deref() == Some(view.account_id.as_str()),
        "Voice run exact route changed."
    );
    let Some(model) = view.transcription_model.as_deref() else {
        return Ok(());
    };
    // Hang-up never opens a fresh ASR effect. The text dial validates its own
    // frame, which may have to replace retained audio with text.
    let Some(session) = retained.filter(|session| session.is_live()) else {
        return Ok(());
    };
    let preflight = ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: Some(call.into()),
        realtime_text_only: text_only,
        provider_id: view.provider_id.clone(),
        account_id: Some(view.account_id.clone()),
        model_id: view.model.clone(),
        api_key: String::new(),
        messages: messages.to_vec(),
        thinking_variant: None,
        speed_variant: None,
        tools: tools.to_vec(),
        tool_choice: Default::default(),
    };
    // Check this actual native turn before ASR can incur its separate cost.
    super::check_response(&preflight, !text_only, |id, turn| {
        anyhow::ensure!(id == call, "Voice input belongs to another call.");
        session.pcm_optional(turn)
    })?;
    for part in messages.iter().flat_map(|m| &m.content_parts) {
        let ChatContentPart::VoiceInput { call_id, turn, .. } = part else {
            continue;
        };
        if call_id != call {
            continue;
        }
        match queries::transcription_state(context.database, call, *turn, run)
            .await?
            .as_deref()
        {
            None | Some("completed" | "not_sent") => continue,
            Some("not_started") => {}
            _ => anyhow::bail!(
                "Input transcription outcome is unknown; original audio was not replayed."
            ),
        }
        session.caller.verify().await?;
        let asr = crate::providers::inference::client::selected_model(
            context.database,
            &kanto_contracts::providers::wire::ChatRequest {
                operation_output_budget: None,
                cache_key: None,
                realtime_call: None,
                realtime_text_only: true,
                provider_id: view.provider_id.clone(),
                account_id: Some(view.account_id.clone()),
                model_id: model.into(),
                api_key: String::new(),
                messages: vec![],
                thinking_variant: None,
                speed_variant: None,
                tools: vec![],
                tool_choice: Default::default(),
            },
            principal,
            None,
        )
        .await?;
        let selection = ModelSelection::Direct {
            provider_id: view.provider_id.clone(),
            account_id: view.account_id.clone(),
            model_id: model.into(),
            protocol: asr.protocol,
        };
        let operation = format!("voice-asr-{}-{}", call, turn);
        let reservation = Arc::new(
            Reservation::take(
                context.database,
                session.caller.principal(),
                pools::Owner::Run(run.into()),
                &operation,
                &selection,
                MediaKind::Transcription,
            )
            .await?,
        );
        let prepared = async {
            let mut tx = context.database.write_transaction().await?;
            session.caller.verify_in_transaction(&mut tx).await?;
            crate::runs::admission::original_authority::require_accepted_in(
                context, &mut tx, run, request,
            )
            .await?;
            queries::claim_transcription(&mut tx, call, *turn, run).await?;
            let now = crate::providers::usage_reporting::now();
            let label = crate::storage::db::queries::providers::usage_reporting::account_label_in(
                &mut tx,
                principal,
                &view.provider_id,
                &view.account_id,
            )
            .await?;
            let observation = AttemptObservation {
                principal_id: principal.into(),
                attempt: AttemptView {
                    logical_id: operation.clone(),
                    attempt_id: operation,
                    revision: 0,
                    logical_started_at: now,
                    started_at: now,
                    observed_at: now,
                    run_id: Some(run.into()),
                    project_id: request.project_directory_id.clone(),
                    agent_id: request.agent_id.clone(),
                    operation: "transcription".into(),
                    origin: Origin::Chat,
                    route: Route {
                        provider_id: view.provider_id.clone(),
                        account_id: view.account_id.clone(),
                        account_label: label,
                        model_id: model.into(),
                        protocol: "realtime_input_transcription".into(),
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
            tx.commit().await?;
            anyhow::Ok(observation)
        }
        .await;
        let mut observation = match prepared {
            Ok(observation) => observation,
            Err(error) => {
                reservation.settle(None, None).await;
                return Err(error);
            }
        };
        let guard = Arc::new(ReservedDispatch::new(
            Some(context.provider_effect_authority(request, run)),
            reservation.clone(),
        ));
        let started = std::time::Instant::now();
        let result = session
            .transcribe(
                *turn,
                run,
                request,
                guard,
                reservation.clone(),
                Box::new(context.capture_provider_context()),
            )
            .await;
        let dispatched = reservation.dispatch_started().await;
        let ended_before_dispatch =
            !dispatched && result.as_ref().is_err_and(|error| error.is::<MediaEnded>());
        reservation
            .settle(result.as_ref().ok().map(|_| MediaState::Completed), None)
            .await;
        let mut tx = context.database.write_transaction().await?;
        // Revocation stops publication, not bookkeeping for an effect already sent.
        let publication = async {
            session.caller.verify_in_transaction(&mut tx).await?;
            crate::runs::admission::original_authority::require_accepted_in(
                context, &mut tx, run, request,
            )
            .await
        }
        .await;
        observation.attempt.revision = 1;
        observation.attempt.observed_at = crate::providers::usage_reporting::now();
        observation.attempt.duration_ms =
            Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64);
        match &result {
            Ok((text, usage)) => {
                if publication.is_ok() {
                    queries::fill_transcript(&mut tx, call, *turn, text).await?;
                }
                queries::settle_transcription(
                    &mut tx,
                    call,
                    *turn,
                    queries::TranscriptionOutcome::Completed(usage),
                )
                .await?;
                observation.attempt.outcome = Outcome::Succeeded;
                observation.attempt.tokens.input = usage["input_tokens"].as_u64();
                observation.attempt.tokens.output = usage["output_tokens"].as_u64();
                observation.attempt.tokens.total = usage["total_tokens"].as_u64();
                observation.attempt.tokens.source = if usage["type"] == "duration" {
                    format!(
                        "Provider ASR duration {} seconds; token counts unavailable",
                        usage["seconds"]
                    )
                } else {
                    "Provider ASR tokens; charged separately from realtime inference".into()
                };
            }
            Err(_) => {
                let (state, outcome) = if dispatched {
                    (queries::TranscriptionOutcome::Unknown, Outcome::Unknown)
                } else if ended_before_dispatch {
                    (queries::TranscriptionOutcome::NotSent, Outcome::Cancelled)
                } else {
                    (queries::TranscriptionOutcome::NotSent, Outcome::Failed)
                };
                queries::settle_transcription(&mut tx, call, *turn, state).await?;
                observation.attempt.outcome = outcome;
            }
        }
        UsageReporting::settle_attempt_in(&mut tx, &observation, 0).await?;
        tx.commit().await?;
        publication?;
        if ended_before_dispatch {
            return Ok(());
        }
        result?;
    }
    Ok(())
}
