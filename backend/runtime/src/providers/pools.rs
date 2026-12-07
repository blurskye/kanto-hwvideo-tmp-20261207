//! Saved-route policy and durable reservations for the existing provider loop.
//! No provider calls, second scheduler, credential read or private-history transfer.
use crate::storage::db::{queries::providers::pools as queries, Database, Transaction};
use kanto_contracts::providers::{catalog::ModelProtocol, pools::*};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

mod admission;
mod capabilities;
mod capacity;
mod configuration;
mod quota;
mod reservations;
pub(crate) mod reset_demand;
mod routing;

pub use admission::preflight;
pub(crate) use admission::{accept_selection, admission_route, admit_selection, recheck_admission};
pub(crate) use capabilities::{direct_reservation_ceilings, ReservationCeilings};
pub(crate) use capacity::{
    capacity_reasons, record_rejection_cooldown, record_rejection_cooldown_in, target_capacity_key,
    CapacityCheck,
};
pub use configuration::{activity, duplicate, list, load, retire, save};
pub(crate) use quota::{refresh_pool_usage, refresh_resumed_usage, synchronize_usage_quota};
pub(crate) use reservations::{
    begin_dispatch, begin_owned_dispatch, begin_owned_dispatch_in, check_owned_dispatch,
    check_owned_dispatch_in, end_abandoned_operations, require_current_session,
    reserve_native_operation_in, reserve_operation, reserve_owned, reserve_owned_in,
    settle_operation, settle_operation_in, MediaOwner, Owner,
};
#[cfg(test)]
mod settings_consumers_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::seed_capacity;

#[derive(Debug)]
pub enum Failure {
    Denied,
    Conflict,
    Invalid(&'static str),
    Unavailable(RouteUnavailable),
    /// Concurrent operations can release this slot; lifetime limits cannot.
    PoolBusy,
    NoRoutes(Vec<RoutePreflight>),
    RetryUnsafe,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Denied => f.write_str("Pool or account is not authorized."),
            Self::Conflict => {
                f.write_str("The pool or account changed. Check your edits before saving.")
            }
            Self::Invalid(message) => f.write_str(message),
            Self::Unavailable(reason) => f.write_str(reason.label()),
            Self::PoolBusy => {
                f.write_str("Pool concurrency limit reached; waiting for an operation to finish.")
            }
            Self::NoRoutes(routes) if model_gone(routes) => {
                f.write_str("The selected model isn't available anymore. Pick another model.")
            }
            Self::NoRoutes(_) => {
                f.write_str("No account in this pool can take this request right now.")
            }
            Self::RetryUnsafe => f.write_str("This change can't be retried. Reload to check it."),
        }
    }
}
impl std::error::Error for Failure {}

/// Every route lost its model or account for good, so waiting or retrying can't help.
pub(crate) fn model_gone(routes: &[RoutePreflight]) -> bool {
    !routes.is_empty()
        && routes.iter().all(|route| {
            route.reasons.iter().any(|reason| {
                matches!(
                    reason,
                    RouteUnavailable::ModelMissing
                        | RouteUnavailable::ProtocolChanged
                        | RouteUnavailable::AccountDisabled
                        | RouteUnavailable::OwnershipLost
                )
            })
        })
}
async fn authorize(tx: &mut Transaction<'_>, principal: &str) -> anyhow::Result<()> {
    if !queries::principal_allowed(tx, principal).await? {
        return Err(Failure::Denied.into());
    }
    Ok(())
}
fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}
/// Backend-only accepted policy. Never part of public operation DTOs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AcceptedSelection {
    principal: String,
    selection: ModelSelection,
    pool: Option<PoolView>,
    alias: Option<AliasDraft>,
}
#[derive(Clone, Copy)]
pub(crate) enum EngineRouting {
    NativePerOperation,
    ExactOnly,
}
impl AcceptedSelection {
    pub(crate) fn principal(&self) -> &str {
        &self.principal
    }
    pub(crate) fn intent(&self) -> &ModelSelection {
        &self.selection
    }
    pub(crate) fn requirements(&self) -> CapabilityRequirements {
        self.alias
            .as_ref()
            .map(|alias| alias.requirements.clone())
            .unwrap_or_default()
    }
    pub(crate) fn is_pool(&self) -> bool {
        self.pool.is_some()
    }
    fn no_routes(&self, routes: Vec<RoutePreflight>) -> anyhow::Error {
        let message = if let ModelSelection::Direct { model_id, .. } = &self.selection {
            let reason = routes.iter().flat_map(|r| &r.reasons).next();
            let reason = match reason {
                Some(RouteUnavailable::InputUnsupported) => "Can't read this input",
                Some(RouteUnavailable::OutputUnsupported) => "Can't produce this output",
                Some(RouteUnavailable::OutputBoundUnsupported) => "Can't set this reply length",
                Some(RouteUnavailable::ProtocolChanged) => "Refresh the account's models",
                Some(reason) => reason.label(),
                None => "Can't take this request right now",
            };
            Some(format!("{model_id}: {reason}."))
        } else {
            None
        };
        let error = anyhow::Error::new(Failure::NoRoutes(routes));
        // Keep the typed reasons for retry and model-removal handling.
        match message {
            Some(message) => error.context(message),
            None => error,
        }
    }
    pub(crate) fn require_session_limits(&self) -> anyhow::Result<()> {
        if let Some(pool) = &self.pool {
            anyhow::ensure!(pool.configuration.limits.physical_attempts.is_none()
                && pool.configuration.limits.reserved_tokens.is_none(),
                "SDK sessions cannot enforce per-HTTP-attempt or token-reservation pool limits. Use a compatible session-capacity pool or direct Claude API.");
        }
        let required = self.requirements();
        anyhow::ensure!(required.input_tokens == 0 && required.output_tokens == 0 && !required.forced_tool_choice,
            "SDK internal context/output cannot satisfy a per-request alias ceiling or forced tool choice. Select an alias with session-compatible requirements or use direct Claude API.");
        Ok(())
    }
    pub(crate) fn exact_targets(&self) -> Vec<ExactRoute> {
        self.targets(false)
    }

    pub(crate) fn enabled_targets(&self) -> Vec<ExactRoute> {
        self.targets(true)
    }

    fn targets(&self, enabled_only: bool) -> Vec<ExactRoute> {
        match &self.selection {
            ModelSelection::Direct {
                provider_id,
                account_id,
                model_id,
                protocol,
            } => vec![ExactRoute {
                provider_id: provider_id.clone(),
                account_id: account_id.clone(),
                model_id: model_id.clone(),
                protocol: *protocol,
            }],
            ModelSelection::PoolAlias { .. } => self
                .alias
                .as_ref()
                .into_iter()
                .flat_map(|a| a.targets.iter())
                .filter(|target| !enabled_only || self.target_enabled(target))
                .map(|t| ExactRoute {
                    provider_id: t.provider_id.clone(),
                    account_id: t.account_id.clone(),
                    model_id: t.model_id.clone(),
                    protocol: t.protocol,
                })
                .collect(),
        }
    }

    fn target_member(&self, target: &TargetDraft) -> Option<&PoolMember> {
        self.pool
            .as_ref()?
            .configuration
            .members
            .iter()
            .find(|member| {
                member.account_id == target.account_id && member.provider_id == target.provider_id
            })
    }

    fn target_enabled(&self, target: &TargetDraft) -> bool {
        target.enabled
            && self
                .target_member(target)
                .is_none_or(|member| member.enabled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ExactRoute {
    pub provider_id: String,
    pub account_id: String,
    pub model_id: String,
    pub protocol: ModelProtocol,
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Continuity {
    Portable {
        preferred: Option<ExactRoute>,
    },
    /// Protected/encrypted history must match exactly; loss fails closed.
    Opaque(ExactRoute),
    /// A direct-HTTP loop may only route among HTTP-shaped targets.
    Http {
        preferred: Option<ExactRoute>,
    },
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct ConcreteRoute {
    pub provider_id: String,
    pub account_id: String,
    pub model_id: String,
    pub protocol: ModelProtocol,
    pub target_id: String,
    pub pool_id: Option<String>,
    pub alias_id: Option<String>,
    pub pool_revision: Option<i64>,
    pub pool_slug_at_selection: Option<String>,
    pub alias_slug_at_selection: Option<String>,
    pub routing_strategy: Option<RoutingStrategy>,
    pub continuity_preserved: bool,
    pub account_capacity_revision: Option<i64>,
    pub subject_capacity_revision: Option<i64>,
    pub account_revision: i64,
    pub model_revision: i64,
    pub subject_key: Option<String>,
    pub subject_revision: Option<i64>,
}
impl ConcreteRoute {
    pub fn exact(&self) -> ExactRoute {
        ExactRoute {
            provider_id: self.provider_id.clone(),
            account_id: self.account_id.clone(),
            model_id: self.model_id.clone(),
            protocol: self.protocol,
        }
    }
}
/// Adapter-proven issuer + allowance identity. Different gateways may publish
/// the SAME verified issuer/identity; labels or similar account names never do.
/// No public operation accepts this type or grants a caller subject authority.
pub(crate) struct VerifiedQuotaSubject {
    pub issuer: String,
    pub identity: String,
}
impl VerifiedQuotaSubject {
    fn key(&self) -> anyhow::Result<String> {
        if !valid_id(&self.issuer) || !valid_id(&self.identity) {
            return Err(Failure::Denied.into());
        }
        let bytes = serde_json::to_vec(&(&self.issuer, &self.identity))?;
        Ok(format!(
            "subject:{}",
            uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, &bytes)
        ))
    }
}
/// Safe factual pressure used internally. Actual subject keys are backend-owned,
/// not provider raw account IDs or credential material.
#[derive(Clone)]
pub(crate) struct CapacityFacts {
    pub key: String,
    pub revision: i64,
    pub max_concurrent: u16,
    pub quota_blocked: Option<bool>,
    pub quota_observed_at: Option<f64>,
    pub comparison_group: Option<String>,
    pub remaining_ppm: Option<u32>,
    pub next_reset_at: Option<i64>,
    pub recovery_at: Option<i64>,
    pub quota_account: Option<String>,
    pub quota_revision: Option<i64>,
    pub cooldown_until: Option<i64>,
    /// Unix seconds, retaining the fractional allowance read time.
    pub observed_at: f64,
    pub valid_until: i64,
}
#[derive(Clone)]
pub(crate) struct ReservedOperation {
    pub id: String,
    pub route: ConcreteRoute,
    pub ordinal: u8,
}

/// Proven adapter failure domains, not arbitrary upstream error/headers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) enum FailureDomain {
    Account(String),
    QuotaSubject(String),
    Provider(String),
    Target(ExactRoute),
}
impl FailureDomain {
    fn capacity_key(&self) -> anyhow::Result<String> {
        Ok(match self {
            Self::Account(id) => format!("account:{id}"),
            Self::QuotaSubject(key) => key.clone(),
            Self::Provider(id) => format!("provider:{id}"),
            Self::Target(exact) => target_capacity_key(exact)?,
        })
    }
    pub(crate) fn blocks(&self, route: &ConcreteRoute) -> bool {
        match self {
            Self::Account(id) => route.account_id == *id,
            Self::QuotaSubject(id) => route.subject_key.as_ref() == Some(id),
            Self::Provider(id) => route.provider_id == *id,
            Self::Target(exact) => route.exact() == *exact,
        }
    }
}
/// Adapter-issued proof of explicit nonacceptance, not inferred from HTTP
/// status, timeout or lack of text. Exact binding prevents another account's
/// failure from authorizing retries. Network/provider adapters create this only
/// after their supported protocol proves no provider/tool effect was accepted.
#[derive(Debug, Clone)]
pub(crate) struct ConfirmedRejection {
    pub route: ExactRoute,
    pub domain: FailureDomain,
    pub cooldown_until: Option<i64>,
}
impl std::fmt::Display for ConfirmedRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Provider explicitly rejected this operation before acceptance.")
    }
}
impl std::error::Error for ConfirmedRejection {}

/// These values are backend adapter evidence, never accepted from an API route.
pub(crate) enum AttemptOutcome {
    NotSent,
    /// The original sender explicitly refused before attempting the send.
    ConfirmedNotSent,
    ConfirmedRejected {
        safe_to_retry: bool,
        failure_domain: FailureDomain,
    },
    Completed {
        reported_tokens: Option<u64>,
    },
    PartialResponse,
    Unknown,
}
