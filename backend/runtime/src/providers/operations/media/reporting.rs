//! Media traffic uses the same account request history as inference.
use crate::{
    providers::usage_reporting::{now, AttemptObservation, UsageReporting},
    storage::db::{queries::providers::usage_reporting as queries, Transaction},
};
use kanto_contracts::{
    media_settings::{MediaOperationView, MediaState},
    providers::{pools::ModelSelection, usage::reporting::*},
};

pub(super) async fn admit(
    tx: &mut Transaction<'_>,
    principal: &str,
    view: &MediaOperationView,
    concrete: &ModelSelection,
    run: Option<&str>,
) -> anyhow::Result<()> {
    let ModelSelection::Direct { protocol, .. } = concrete else {
        anyhow::bail!("Media reporting requires a concrete model.");
    };
    let at = now();
    let (pool_id, alias_id, pool_revision) = match &view.selection {
        ModelSelection::PoolAlias {
            pool_id,
            alias_id,
            revision,
        } => (
            Some(pool_id.clone()),
            Some(alias_id.clone()),
            Some(u64::try_from(*revision)?),
        ),
        _ => (None, None, None),
    };
    let observation = AttemptObservation {
        principal_id: principal.into(),
        attempt: AttemptView {
            logical_id: view.operation_id.clone(),
            attempt_id: view.operation_id.clone(),
            revision: 0,
            logical_started_at: at,
            started_at: at,
            observed_at: at,
            run_id: run.map(str::to_owned),
            project_id: Some(view.project_id.clone()),
            agent_id: None,
            operation: view.kind.operation().id().into(),
            origin: if run.is_some() {
                Origin::Tool
            } else {
                Origin::Other
            },
            route: Route {
                provider_id: view.provider_id.clone(),
                account_id: view.account_id.clone(),
                account_label: queries::account_label_in(
                    tx,
                    principal,
                    &view.provider_id,
                    &view.account_id,
                )
                .await?,
                model_id: view.model_id.clone(),
                protocol: protocol.label().into(),
                pool_id,
                alias_id,
                pool_revision,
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
    UsageReporting::record_attempt_in(tx, &observation).await
}

pub(super) async fn settle(
    tx: &mut Transaction<'_>,
    principal: &str,
    view: &MediaOperationView,
    provider_state: MediaState,
) -> anyhow::Result<()> {
    let outcome = match provider_state {
        MediaState::Completed => Outcome::Succeeded,
        MediaState::Failed | MediaState::FailedBeforeDispatch => Outcome::Failed,
        MediaState::CancelledBeforeDispatch => Outcome::Cancelled,
        MediaState::OutcomeUnknown => Outcome::Unknown,
        _ => return Ok(()),
    };
    // Operations accepted before reporting was introduced have no attempt.
    let Some(mut attempt) = queries::attempt_in(tx, principal, &view.operation_id).await? else {
        return Ok(());
    };
    let expected = attempt.revision;
    attempt.revision += 1;
    attempt.observed_at = now().max(attempt.observed_at);
    attempt.outcome = outcome;
    attempt.tokens = Tokens {
        input: view.usage.input_tokens,
        output: view.usage.output_tokens,
        total: view.usage.total_tokens,
        cached_input: view.usage.cached_input_tokens,
        source: if view.usage == Default::default() {
            String::new()
        } else {
            "provider_media_usage".into()
        },
        ..Default::default()
    };
    UsageReporting::settle_attempt_in(
        tx,
        &AttemptObservation {
            principal_id: principal.into(),
            attempt,
        },
        expected,
    )
    .await
}
