//! The rules a provider account follows: its status and the words its row shows, the actions it
//! offers, and the helpers for starting and tracking changes. Each frontend uses these, so an
//! account reads and behaves the same in all of them.

use super::connection_methods::provider_connection_label;
use kanto_contracts::providers::accounts::{
    AccountOperationKind, AccountOperationPage, AccountOperationView, OAuthFlow,
    ProviderAccountView,
};
use kanto_contracts::providers::inventory::find_provider;
use std::sync::atomic::{AtomicU64, Ordering};

/// An account's state, as its row shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountStatus {
    ClaimRequired,
    /// The claim was acknowledged, but the roster could not be read afterward.
    Claimed,
    Ready,
    Disabled,
    Unavailable,
}

/// Who the account is signed in as and its plan, e.g. "you@mail.com · Plus".
/// The name is left out when the account's own label already shows it.
pub fn account_detail(view: &ProviderAccountView) -> Option<String> {
    let name = view
        .signed_in_as
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !view.label.contains(name));
    let plan = view
        .plan
        .as_deref()
        .map(str::trim)
        .filter(|plan| !plan.is_empty())
        .map(|plan| {
            let mut chars = plan.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        });
    let parts = name
        .map(str::to_owned)
        .into_iter()
        .chain(plan)
        .collect::<Vec<_>>();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

impl AccountStatus {
    /// The word for this state.
    pub fn label(self) -> &'static str {
        match self {
            Self::ClaimRequired => "Claim required",
            Self::Claimed => "Claimed",
            Self::Ready => "Ready",
            Self::Disabled => "Disabled",
            Self::Unavailable => "Unavailable",
        }
    }
}

/// The state the server reports for an account.
pub fn account_status(account: &ProviderAccountView) -> AccountStatus {
    if account.claim_required {
        AccountStatus::ClaimRequired
    } else if !account.enabled {
        AccountStatus::Disabled
    } else if account.connection_message.is_some() {
        AccountStatus::Unavailable
    } else {
        AccountStatus::Ready
    }
}

/// The line under an account's name: its provider, then its state. An account with no credential
/// needs a reconnect unless it first needs to be claimed.
pub fn account_status_line(account: &ProviderAccountView) -> String {
    let provider = find_provider(&account.provider_id).map_or("Unknown provider", |p| p.label);
    status_line(account, provider)
}

/// The same line with the account's connection method after the provider, e.g.
/// "Claude · Claude Agent SDK · Ready". A company with one method reads as above.
pub fn account_connection_line(account: &ProviderAccountView) -> String {
    let provider =
        provider_connection_label(&account.provider_id, &account.method, &account.region);
    status_line(account, &provider)
}

fn status_line(account: &ProviderAccountView, provider: &str) -> String {
    let state = account_status_text(account);
    match account_detail(account) {
        Some(detail) => format!("{provider} · {detail} · {state}"),
        None => format!("{provider} · {state}"),
    }
}

/// The status or action needed for a saved account.
pub fn account_status_text(account: &ProviderAccountView) -> &str {
    match account_status(account) {
        AccountStatus::ClaimRequired => AccountStatus::ClaimRequired.label(),
        _ if !account.credential_present => "Reconnect required",
        AccountStatus::Unavailable => account
            .connection_message
            .as_deref()
            .unwrap_or("Unavailable"),
        status => status.label(),
    }
}

/// The label of the pause action: a disabled account offers to resume.
pub fn pause_label(account: &ProviderAccountView) -> &'static str {
    if account_status(account) == AccountStatus::Disabled {
        "Resume"
    } else {
        "Pause"
    }
}

/// The sign-in flow a connection method starts with: the browser when it offers one, else a
/// device code. An empty method id means the company's default method.
pub fn default_oauth_flow(provider: &str, method: &str) -> OAuthFlow {
    if find_provider(provider)
        .and_then(|p| p.method(method))
        .is_some_and(|m| m.auth.supports_oauth_flow(OAuthFlow::Browser))
    {
        OAuthFlow::Browser
    } else {
        OAuthFlow::DeviceCode
    }
}

/// Unconfirmed older outcomes do not prevent an explicitly new operation.
pub fn blocks_connection(page: &AccountOperationPage, provider: &str, account: &str) -> bool {
    page.operations.iter().any(|r| {
        r.status != "outcome_unknown"
            && r.provider_id == provider
            && matches!(
                r.kind,
                AccountOperationKind::CredentialReplacement
                    | AccountOperationKind::ObservationRefresh
                    | AccountOperationKind::Unknown
            )
            && (account.is_empty()
                || r.account_id.as_deref() == Some(account)
                || r.account_id.is_none())
    })
}

/// What a pending change says: its provider, then what it is waiting for.
pub fn pending_label(operation: &AccountOperationView) -> String {
    let provider = find_provider(&operation.provider_id)
        .map_or(operation.provider_id.as_str(), |provider| provider.label);
    let status = match (operation.kind, operation.status.as_str()) {
        (_, "outcome_unknown") => "Change not confirmed",
        (
            AccountOperationKind::OAuthSignIn,
            "browser_authorization_required" | "device_code_required",
        ) => "Waiting for sign-in",
        (AccountOperationKind::OAuthSignIn, _) => "Sign-in in progress",
        _ => "Change in progress",
    };
    format!("{provider} · {status}")
}

/// A new operation id, unique within this process. `now_nanos` is the frontend's clock.
pub fn operation_id(now_nanos: u128) -> String {
    static SERIAL: AtomicU64 = AtomicU64::new(1);
    format!(
        "account_{now_nanos}_{}",
        SERIAL.fetch_add(1, Ordering::Relaxed)
    )
}

/// Whether a new connection can be submitted: a label, and a key when one is required.
pub fn new_connection_ready(label: &str, credential: &str, requires_credential: bool) -> bool {
    !label.trim().is_empty() && (!requires_credential || !credential.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_connection_needs_a_label_and_a_key_when_one_is_required() {
        assert!(new_connection_ready("Work", "", false));
        assert!(!new_connection_ready("  ", "", false));
        assert!(!new_connection_ready("Work", "  ", true));
        assert!(new_connection_ready("Work", "sk-1", true));
    }

    fn account(
        enabled: bool,
        credential_present: bool,
        claim_required: bool,
    ) -> ProviderAccountView {
        ProviderAccountView {
            region: String::new(),
            connection_message: None,
            method: String::new(),
            revision: Some(1),
            operation_id: None,
            claim_required,
            id: "account".into(),
            provider_id: "unlisted".into(),
            label: "Account".into(),
            enabled,
            credential_present,
            signed_in_as: None,
            plan: None,
        }
    }

    #[test]
    fn a_row_shows_the_method_under_the_provider_name() {
        let mut view = account(true, true, false);
        view.provider_id = "claude".into();
        view.method = "agent_sdk".into();
        let line = account_connection_line(&view);
        assert!(line.starts_with("Claude · "), "{line}");
        assert!(line.contains("Agent SDK"), "{line}");
        assert!(line.ends_with("· Ready"), "{line}");
        // The phone's line is unchanged.
        assert_eq!(account_status_line(&view), "Claude · Ready");
    }

    #[test]
    fn the_row_names_who_is_signed_in_and_the_plan() {
        let mut view = account(true, true, false);
        assert_eq!(account_detail(&view), None);
        view.signed_in_as = Some("you@example.com".into());
        view.plan = Some("plus".into());
        assert_eq!(
            account_detail(&view).as_deref(),
            Some("you@example.com · Plus")
        );
        assert!(account_status_line(&view).ends_with("· you@example.com · Plus · Ready"));
        view.label = "OpenAI Codex (you@example.com)".into();
        assert_eq!(account_detail(&view).as_deref(), Some("Plus"));
    }

    #[test]
    fn a_missing_credential_reads_as_reconnect_required() {
        let line = account_status_line(&account(true, false, false));
        assert!(line.ends_with("· Reconnect required"), "{line}");
        assert!(account_status_line(&account(true, true, false)).ends_with("· Ready"));
    }

    #[test]
    fn a_claim_comes_before_the_switch_and_pause_offers_resume_only_when_disabled() {
        assert_eq!(
            account_status(&account(false, true, true)),
            AccountStatus::ClaimRequired
        );
        assert!(account_status_line(&account(false, false, true)).ends_with("· Claim required"));
        assert_eq!(pause_label(&account(false, true, false)), "Resume");
        assert_eq!(pause_label(&account(true, true, false)), "Pause");
    }
}
