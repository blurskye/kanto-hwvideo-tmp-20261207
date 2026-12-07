//! Saved (banked) resets: the ones an account has left, the ones it used, and using one. The use
//! follows the CLI's `kanto resets`: check the allowance first, then use one reset.

use crate::api::{
    PhoneResetKind, PhoneResetOutcome, PhoneSavedReset, PhoneSavedResets, PhoneUsedReset,
};
use crate::machines::{self, describe};
use kanto_client::providers::usage_reporting::UsageReportingConnection;
use kanto_contracts::providers::usage::reporting::{
    AccountUsage, RedeemReset, RefreshResetQuota, ResetHistoryRequest, ResetState, ResetSupport,
    SavedResetKind,
};
use kanto_frontend_shared::presentation::resets::is_final;

/// What an account has left, the soonest to expire first; none when it can't save resets.
pub(crate) fn saved(row: &AccountUsage, now: i64) -> Option<PhoneSavedResets> {
    if !matches!(row.reset_support, ResetSupport::Supported { .. }) {
        return None;
    }
    let Some(quota) = row.quota.as_ref() else {
        return Some(PhoneSavedResets {
            saved: Vec::new(),
            usable: false,
        });
    };
    // The same resets the machine picks from: available, not expired, and restoring limits
    // the account reports.
    let mut saved: Vec<PhoneSavedReset> = quota
        .benefits
        .iter()
        .flatten()
        .filter(|benefit| {
            benefit.available
                && benefit.expires_at.is_none_or(|at| at > now)
                && !benefit.affected_windows.is_empty()
                && benefit.affected_windows.iter().all(|id| {
                    quota
                        .windows
                        .iter()
                        .any(|measured| &measured.window.id == id)
                })
        })
        .map(|benefit| PhoneSavedReset {
            id: benefit.id.clone(),
            kind: kind_of(&benefit.affected_windows),
            expires_at: benefit.expires_at,
        })
        .collect();
    saved.sort_by_key(|reset| reset.expires_at.unwrap_or(i64::MAX));
    let usable = row.enabled
        && quota.ordinary_usage_allowed == Some(false)
        && !saved.is_empty()
        && row
            .latest_reset
            .as_ref()
            .is_none_or(|operation| is_final(operation.state));
    Some(PhoneSavedResets { saved, usable })
}

/// What a reset restores, from the limits it names; the machine's own rule for used resets.
fn kind_of(windows: &[String]) -> Option<PhoneResetKind> {
    match windows {
        [one] if one == "primary" => Some(PhoneResetKind::Session),
        [one, two]
            if (one == "primary" && two == "secondary")
                || (one == "secondary" && two == "primary") =>
        {
            Some(PhoneResetKind::Full)
        }
        _ => None,
    }
}

/// The resets an account used, the latest first.
pub(crate) async fn history(
    machine_id: String,
    provider_id: String,
    account_id: String,
) -> Result<Vec<PhoneUsedReset>, String> {
    let connection = machines::connection(&machine_id)?;
    let request = ResetHistoryRequest {
        provider_id,
        account_id,
        before: None,
    };
    let page = connection.reset_history(request).await.map_err(describe)?;
    Ok(page
        .resets
        .into_iter()
        .map(|reset| PhoneUsedReset {
            id: reset.operation_id,
            kind: reset.kind.map(PhoneResetKind::from),
            used_at: reset.used_at,
        })
        .collect())
}

/// Uses the reset that expires soonest. A retry with the same operation id finds the first
/// attempt instead of using another reset.
pub(crate) async fn use_saved(
    machine_id: String,
    provider_id: String,
    account_id: String,
    operation_id: String,
) -> Result<PhoneResetOutcome, String> {
    let connection = machines::connection(&machine_id)?;
    let earlier = connection.inspect_reset(operation_id.clone());
    if let Some(operation) = earlier.await.map_err(describe)? {
        return Ok(outcome(operation.state));
    }
    let refresh = connection.refresh_reset_quota(RefreshResetQuota {
        provider_id: provider_id.clone(),
        account_id: account_id.clone(),
    });
    let quota = refresh.await.map_err(describe)?;
    let request = RedeemReset {
        provider_id,
        account_id,
        operation_id,
        expected_quota_revision: quota.revision,
    };
    let operation = connection.redeem_reset(request).await.map_err(describe)?;
    Ok(outcome(operation.state))
}

fn outcome(state: ResetState) -> PhoneResetOutcome {
    match state {
        ResetState::Confirmed | ResetState::RecoveryVerified => PhoneResetOutcome::Used,
        ResetState::NotConsumed => PhoneResetOutcome::NotUsed,
        ResetState::Claimed | ResetState::Dispatching | ResetState::CheckingOutcome => {
            PhoneResetOutcome::Checking
        }
    }
}

impl From<SavedResetKind> for PhoneResetKind {
    fn from(kind: SavedResetKind) -> Self {
        match kind {
            SavedResetKind::Full => Self::Full,
            SavedResetKind::Session => Self::Session,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn account(latest: serde_json::Value, allowed: bool) -> AccountUsage {
        serde_json::from_value(json!({
            "account_id": "work", "provider_id": "openai_codex", "label": "Work",
            "enabled": true, "plan": null, "cached_usage": null,
            "unpriced_credit_quantity": null,
            "reset_support": {"status": "supported", "protocol": "codex"},
            "latest_reset": latest,
            "quota": {
                "provider_id": "openai_codex", "account_id": "work", "verified_subject": null,
                "revision": 3, "observed_at": 1, "fresh_until": 2, "source": "provider",
                "ordinary_usage_allowed": allowed, "available_reset_count": 4,
                "windows": [
                    {"unit": "requests", "semantics": "plan", "model_ids": [],
                        "window": {"id": "primary", "label": "5 hours", "kind": "requests",
                        "period": {"kind": "rolling", "seconds": 18000}, "used_percent": 100.0}},
                    {"unit": "requests", "semantics": "plan", "model_ids": [],
                        "window": {"id": "secondary", "label": "Weekly", "kind": "requests",
                        "period": {"kind": "weekly"}, "used_percent": 100.0}}
                ],
                "benefits": [
                    {"id": "late", "expires_at": 900, "affected_windows": ["primary"],
                        "available": true},
                    {"id": "soon", "expires_at": 200,
                        "affected_windows": ["secondary", "primary"], "available": true},
                    {"id": "gone", "expires_at": 50, "affected_windows": ["primary"],
                        "available": true},
                    {"id": "spent", "expires_at": 800, "affected_windows": ["primary"],
                        "available": false},
                    {"id": "odd", "expires_at": 700, "affected_windows": ["monthly"],
                        "available": true}
                ]
            }
        }))
        .unwrap()
    }

    #[test]
    fn saved_resets_are_the_ones_the_machine_can_use_soonest_first() {
        let resets = saved(&account(json!(null), false), 100).unwrap();
        assert_eq!(
            resets
                .saved
                .iter()
                .map(|reset| (reset.id.as_str(), reset.kind, reset.expires_at))
                .collect::<Vec<_>>(),
            [
                ("soon", Some(PhoneResetKind::Full), Some(200)),
                ("late", Some(PhoneResetKind::Session), Some(900)),
            ]
        );
        assert!(resets.usable);
        // An allowance that still works, or a reset still settling, keeps them for later.
        assert!(!saved(&account(json!(null), true), 100).unwrap().usable);
        let settling = json!({
            "operation_id": "op", "provider_id": "openai_codex", "account_id": "work",
            "quota_revision": 2, "state": "checking_outcome", "revision": 1, "updated_at": 1
        });
        assert!(!saved(&account(settling, false), 100).unwrap().usable);
        let mut bare = account(json!(null), false);
        bare.reset_support = ResetSupport::Unavailable {
            reason: "unsupported".into(),
            evidence: None,
        };
        assert_eq!(saved(&bare, 100), None);
    }

    #[test]
    fn only_a_confirmed_reset_reads_as_used() {
        for (state, read) in [
            (ResetState::RecoveryVerified, PhoneResetOutcome::Used),
            (ResetState::Confirmed, PhoneResetOutcome::Used),
            (ResetState::NotConsumed, PhoneResetOutcome::NotUsed),
            (ResetState::Claimed, PhoneResetOutcome::Checking),
            (ResetState::Dispatching, PhoneResetOutcome::Checking),
            (ResetState::CheckingOutcome, PhoneResetOutcome::Checking),
        ] {
            assert_eq!(outcome(state), read, "{state:?}");
        }
    }
}
