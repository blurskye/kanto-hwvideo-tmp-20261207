//! The Providers & accounts page's calls. Accounts are read the way the app's
//! startup reads them, and their words and blocking rules come from the shared
//! presentation module, so the phone shows what the web and desktop show.

use crate::api::{
    AccountsPage, ProviderAccountRow, ProviderAccountTarget, ProviderChoice, ProviderMark,
    ProviderOperation, ProviderOperationKind, ProviderOperations, ProviderRefresh,
    ProviderSignInAttempt, ProviderSignInFlow, ProviderSignInIntent, ProviderSignInMethod,
};
use crate::machines::{self, describe};
use futures_util::future::join_all;
use kanto_client::providers::{self, ProviderAccountsConnection};
use kanto_contracts::providers::{
    accounts::{
        AccountOperationKind, AccountOperationView, ConnectProviderAccountRequest,
        OAuthAttemptView, OAuthFlow, OAuthStartIntent, OAuthTarget, ProviderAccountView,
        RefreshProviderAccountRequest, UpdateProviderAccountRequest,
    },
    inventory::{all_providers, find_provider},
    metadata::{AuthType, ConnectionMethod},
    usage::ProviderUsageView,
};
use kanto_frontend_shared::presentation::provider_accounts::{
    account_status_line, blocks_connection, operation_id, pause_label, pending_label,
};
use std::time::{SystemTime, UNIX_EPOCH};

/// Every account on the machine, with its state, actions and any blocking change.
pub(crate) async fn page(machine_id: String) -> Result<AccountsPage, String> {
    let connection = machines::connection(&machine_id)?;
    let lists = join_all(
        all_providers()
            .into_iter()
            .map(|provider| connection.list_provider_accounts(provider.id.to_owned())),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()
    .map_err(describe)?;
    let pending = connection
        .pending_provider_account_operations()
        .await
        .map_err(describe)?;
    let accounts = lists
        .into_iter()
        .flatten()
        .map(|account| {
            let blocked = blocks_connection(&pending, &account.provider_id, &account.id);
            let pending_change = pending
                .operations
                .iter()
                .find(|operation| {
                    operation.provider_id == account.provider_id
                        && (operation.account_id.is_none()
                            || operation.account_id.as_deref() == Some(account.id.as_str()))
                })
                .filter(|_| blocked)
                .map(pending_label);
            account_row(account, blocked, pending_change)
        })
        .collect();
    Ok(AccountsPage { accounts })
}

/// The official API-key methods the phone can add, in inventory order.
pub(crate) fn api_key_providers() -> Vec<ProviderChoice> {
    all_providers()
        .into_iter()
        .flat_map(|provider| {
            provider
                .methods
                .iter()
                .filter(|method| {
                    method.is_official() && matches!(method.auth, AuthType::ApiKey { .. })
                })
                .map(move |method| ProviderChoice {
                    id: provider.id.to_owned(),
                    label: if method.id == provider.default_method().id {
                        provider.label.to_owned()
                    } else {
                        format!("{} · {}", provider.label, method.label)
                    },
                    mark: provider_mark(provider.id),
                    method: method.id.to_owned(),
                })
        })
        .collect()
}

/// Pauses or resumes an account. The change names the revision the page read, so a
/// change made elsewhere since then is refused rather than overwritten.
pub(crate) async fn set_enabled(
    machine_id: String,
    provider_id: String,
    account_id: String,
    label: String,
    enabled: bool,
    revision: i64,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .update_provider_account(UpdateProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: operation_id(now_nanos()),
            expected_revision: revision,
            id: account_id,
            provider_id,
            label,
            enabled,
        })
        .await
        .map(|_| ())
        .map_err(describe)
}

/// Adds an API-key connection or checks the outcome of its original operation.
pub(crate) async fn connect_api_key(
    machine_id: String,
    provider_id: String,
    method: String,
    label: String,
    credential: String,
    operation_id: String,
    retry: bool,
) -> Result<bool, String> {
    let connection = match machines::connection(&machine_id) {
        Ok(connection) => connection,
        Err(error) if retry => return Err(error),
        Err(_) => return Ok(false),
    };
    let allowed = find_provider(&provider_id)
        .and_then(|provider| provider.method(&method))
        .is_some_and(|choice| {
            choice.id == method
                && choice.is_official()
                && matches!(choice.auth, AuthType::ApiKey { .. })
        });
    if !retry && allowed {
        match connection
            .connect_provider_account(ConnectProviderAccountRequest {
                region: String::new(),
                method,
                operation_id: operation_id.clone(),
                expected_revision: None,
                id: String::new(),
                provider_id: provider_id.clone(),
                label,
                credential,
            })
            .await
        {
            Ok(_) => return Ok(true),
            Err(error) if error.definitely_rejected() => return Ok(false),
            Err(_) => {}
        }
    } else if !retry {
        return Ok(false);
    }
    let row = operation_status_for(
        &connection,
        &provider_id,
        None,
        ProviderOperationKind::CredentialReplacement,
        &operation_id,
    )
    .await?;
    match row.status.as_str() {
        "connected" if row.account_id.is_some() => Ok(true),
        "failed" | "expired" => Ok(false),
        _ => Err("Couldn't confirm the connection.".into()),
    }
}

pub(crate) async fn delete(
    machine_id: String,
    provider_id: String,
    account_id: String,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .delete_provider_account(provider_id, account_id)
        .await
        .map(|_| ())
        .map_err(describe)
}

fn provider_mark(id: &str) -> Option<ProviderMark> {
    let svg = find_provider(id)?.logo_svg;
    Some(ProviderMark {
        svg: svg.to_owned(),
        outline: svg
            .split_once('>')
            .is_some_and(|(root, _)| root.contains("fill=\"none\"")),
    })
}

fn account_row(
    account: ProviderAccountView,
    blocked: bool,
    pending: Option<String>,
) -> ProviderAccountRow {
    let provider = find_provider(&account.provider_id);
    let method = provider.and_then(|provider| provider.method(&account.method));
    let can_change = !blocked && !account.claim_required && account.revision.is_some();
    ProviderAccountRow {
        mark: provider_mark(&account.provider_id),
        provider_label: provider
            .map_or(account.provider_id.as_str(), |p| p.label)
            .to_owned(),
        status_line: account_status_line(&account),
        pause_label: pause_label(&account).to_owned(),
        can_change,
        can_replace_key: Some(
            can_change && method.is_some_and(|m| matches!(m.auth, AuthType::ApiKey { .. })),
        ),
        sign_in: if can_change {
            provider
                .zip(method)
                .and_then(|(p, m)| sign_in_method(p.id, p.label, m))
        } else {
            None
        },
        provider_id: account.provider_id,
        account_id: account.id,
        label: account.label,
        enabled: account.enabled,
        revision: account.revision,
        method: method.map(|m| m.id.to_owned()),
        region: Some(account.region),
        signed_in_as: account.signed_in_as,
        plan: account.plan,
        pending,
    }
}

fn usage_json(usage: &ProviderUsageView) -> Result<String, String> {
    serde_json::to_string(usage)
        .map_err(|_| describe(kanto_client::connection::ClientError::InvalidResponse))
}

pub(crate) async fn usage(
    machine_id: String,
    provider_id: String,
    account_id: String,
) -> Result<String, String> {
    let usage = machines::connection(&machine_id)?
        .load_provider_usage(provider_id, account_id)
        .await
        .map_err(describe)?;
    usage_json(&usage)
}

fn account_target_valid(target: &ProviderAccountTarget) -> bool {
    !target.account_id.trim().is_empty() && target.revision >= 0
}

pub(crate) async fn rename(
    machine_id: String,
    target: ProviderAccountTarget,
    operation_id: String,
    label: String,
    enabled: bool,
) -> Result<ProviderAccountRow, String> {
    if !account_target_valid(&target) {
        return Err(describe(
            kanto_client::connection::ClientError::InvalidRequest,
        ));
    }
    let row = machines::connection(&machine_id)?
        .update_provider_account(UpdateProviderAccountRequest {
            region: String::new(),
            method: String::new(), // Preserve the saved method and region.
            operation_id,
            expected_revision: target.revision,
            id: target.account_id,
            provider_id: target.provider_id,
            label,
            enabled,
        })
        .await
        .map_err(describe)?;
    Ok(account_row(row, false, None))
}

pub(crate) async fn replace_key(
    machine_id: String,
    target: ProviderAccountTarget,
    operation_id: String,
    label: String,
    credential: String,
) -> Result<ProviderAccountRow, String> {
    replace_key_on(
        &machines::connection(&machine_id)?,
        target,
        operation_id,
        label,
        credential,
    )
    .await
}

async fn replace_key_on(
    connection: &impl ProviderAccountsConnection,
    target: ProviderAccountTarget,
    operation_id: String,
    label: String,
    credential: String,
) -> Result<ProviderAccountRow, String> {
    let problem = || "Couldn't confirm the save.".to_owned();
    let method = find_provider(&target.provider_id).and_then(|p| p.method(&target.method));
    if !account_target_valid(&target)
        || credential.trim().is_empty()
        || !method.is_some_and(|method| matches!(method.auth, AuthType::ApiKey { .. }))
    {
        return Err(describe(
            kanto_client::connection::ClientError::InvalidRequest,
        ));
    }
    let method = method.expect("checked above").id.to_owned();
    let row = connection
        .connect_provider_account(ConnectProviderAccountRequest {
            region: target.region.clone(),
            method: method.clone(),
            operation_id,
            expected_revision: Some(target.revision),
            id: target.account_id,
            provider_id: target.provider_id,
            label,
            credential,
        })
        .await
        .map_err(|_| problem())?;
    if row.method != method || row.region != target.region {
        return Err(problem());
    }
    Ok(account_row(row, false, None))
}

pub(crate) async fn refresh(
    machine_id: String,
    target: ProviderAccountTarget,
    operation_id: String,
) -> Result<ProviderRefresh, String> {
    refresh_on(&machines::connection(&machine_id)?, target, operation_id).await
}

async fn refresh_on(
    connection: &impl ProviderAccountsConnection,
    target: ProviderAccountTarget,
    operation_id: String,
) -> Result<ProviderRefresh, String> {
    if !account_target_valid(&target) {
        return Err(describe(
            kanto_client::connection::ClientError::InvalidRequest,
        ));
    }
    let view = connection
        .refresh_provider_account(RefreshProviderAccountRequest {
            provider_id: target.provider_id,
            account_id: target.account_id,
            operation_id: operation_id.clone(),
            expected_revision: target.revision,
        })
        .await
        .map_err(|error| {
            if providers::refresh_was_rejected(&error) {
                describe(error)
            } else {
                format!("Couldn't confirm refresh {operation_id}. Check whether it finished.")
            }
        })?;
    Ok(ProviderRefresh {
        operation_id: view.operation_id,
        revision: view.revision,
        usage: usage_json(&view.usage)?,
    })
}

fn operation_prefix(kind: ProviderOperationKind) -> Option<&'static str> {
    Some(match kind {
        ProviderOperationKind::CredentialReplacement => "credential-edit:",
        ProviderOperationKind::MetadataUpdate => "account-metadata:",
        ProviderOperationKind::ObservationRefresh => "observation-refresh:",
        ProviderOperationKind::OAuthRedirect => "oauth-redirect:",
        ProviderOperationKind::OAuthSignIn => "",
        ProviderOperationKind::Unknown => return None,
    })
}

fn operation_row(view: AccountOperationView) -> Result<ProviderOperation, String> {
    let kind = match view.kind {
        AccountOperationKind::CredentialReplacement => ProviderOperationKind::CredentialReplacement,
        AccountOperationKind::MetadataUpdate => ProviderOperationKind::MetadataUpdate,
        AccountOperationKind::ObservationRefresh => ProviderOperationKind::ObservationRefresh,
        AccountOperationKind::OAuthRedirect => ProviderOperationKind::OAuthRedirect,
        AccountOperationKind::OAuthSignIn => ProviderOperationKind::OAuthSignIn,
        AccountOperationKind::Unknown => ProviderOperationKind::Unknown,
    };
    let id = view
        .id
        .strip_prefix(operation_prefix(kind).unwrap_or(""))
        .filter(|id| !id.is_empty())
        .ok_or_else(|| describe(kanto_client::connection::ClientError::InvalidResponse))?;
    Ok(ProviderOperation {
        id: id.to_owned(),
        kind,
        provider_id: view.provider_id,
        account_id: view.account_id,
        status: view.status,
    })
}

pub(crate) async fn pending_operations(machine_id: String) -> Result<ProviderOperations, String> {
    let page = machines::connection(&machine_id)?
        .pending_provider_account_operations()
        .await
        .map_err(describe)?;
    Ok(ProviderOperations {
        operations: page
            .operations
            .into_iter()
            .map(operation_row)
            .collect::<Result<_, _>>()?,
        has_more: page.has_more,
    })
}

pub(crate) async fn operation_status(
    machine_id: String,
    provider_id: String,
    account_id: Option<String>,
    kind: ProviderOperationKind,
    operation_id: String,
) -> Result<ProviderOperation, String> {
    let connection = machines::connection(&machine_id)?;
    operation_status_for(
        &connection,
        &provider_id,
        account_id.as_deref(),
        kind,
        &operation_id,
    )
    .await
}

async fn operation_status_for(
    connection: &impl ProviderAccountsConnection,
    provider_id: &str,
    account_id: Option<&str>,
    kind: ProviderOperationKind,
    operation_id: &str,
) -> Result<ProviderOperation, String> {
    let prefix = operation_prefix(kind)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| describe(kanto_client::connection::ClientError::InvalidRequest))?;
    let view = connection
        .provider_account_operation_status(format!("{prefix}{operation_id}"))
        .await
        .map_err(describe)?;
    let row = operation_row(view)?;
    let matches_account =
        if kind == ProviderOperationKind::CredentialReplacement && account_id.is_none() {
            row.status != "connected" || row.account_id.as_ref().is_some_and(|id| !id.is_empty())
        } else {
            row.account_id.as_deref() == account_id
        };
    if row.id != operation_id
        || row.kind != kind
        || row.provider_id != provider_id
        || !matches_account
    {
        return Err(describe(
            kanto_client::connection::ClientError::InvalidResponse,
        ));
    }
    Ok(row)
}

// Browser methods known to use the runtime's existing paste-and-forward route.
fn paste_redirect_supported(provider: &str, method: &str) -> bool {
    matches!(
        (provider, method),
        ("openai", "codex_signin") | ("google", "gemini_signin" | "antigravity_signin")
    )
}

fn sign_in_method(
    provider: &str,
    label: &str,
    method: &ConnectionMethod,
) -> Option<ProviderSignInMethod> {
    let mut flows = Vec::new();
    if method.auth.supports_oauth_flow(OAuthFlow::DeviceCode) {
        flows.push(ProviderSignInFlow::DeviceCode);
    }
    if paste_redirect_supported(provider, method.id)
        && method.auth.supports_oauth_flow(OAuthFlow::Browser)
    {
        flows.push(ProviderSignInFlow::PasteRedirect);
    }
    (!flows.is_empty()).then(|| ProviderSignInMethod {
        provider_id: provider.to_owned(),
        provider_label: label.to_owned(),
        method: method.id.to_owned(),
        label: method.label.to_owned(),
        flows,
        official: method.is_official(),
    })
}

pub(crate) fn sign_in_methods() -> Vec<ProviderSignInMethod> {
    all_providers()
        .into_iter()
        .flat_map(|p| {
            p.methods
                .iter()
                .filter_map(|m| sign_in_method(p.id, p.label, m))
        })
        .collect()
}

fn sign_in_request(intent: &ProviderSignInIntent) -> Result<OAuthStartIntent, String> {
    let p = find_provider(&intent.provider_id);
    let method = p.and_then(|p| {
        p.methods
            .iter()
            .find(|m| m.id == intent.method)
            .and_then(|m| sign_in_method(p.id, p.label, m))
    });
    if !method.is_some_and(|m| m.flows.contains(&intent.flow))
        || intent
            .target
            .as_ref()
            .is_some_and(|t| t.account_id.trim().is_empty() || t.revision < 0)
    {
        return Err(describe(
            kanto_client::connection::ClientError::InvalidRequest,
        ));
    }
    Ok(OAuthStartIntent {
        provider_id: intent.provider_id.clone(),
        method: intent.method.clone(),
        attempt_id: intent.attempt_id.clone(),
        flow: match intent.flow {
            ProviderSignInFlow::DeviceCode => OAuthFlow::DeviceCode,
            ProviderSignInFlow::PasteRedirect => OAuthFlow::Browser,
        },
        target: intent.target.as_ref().map(|t| OAuthTarget {
            account_id: t.account_id.clone(),
            expected_revision: t.revision,
        }),
    })
}

fn sign_in_attempt(
    request: &OAuthStartIntent,
    view: OAuthAttemptView,
) -> Result<ProviderSignInAttempt, String> {
    let invalid = || describe(kanto_client::connection::ClientError::InvalidResponse);
    let expected_account = request
        .target
        .as_ref()
        .map(|t| t.account_id.as_str())
        .or_else(|| (view.status == "connected").then_some(request.attempt_id.as_str()));
    if view.id != request.attempt_id
        || view.provider_id != request.provider_id
        || view.account_id.as_deref() != expected_account
    {
        return Err(invalid());
    }
    let (verification_url, user_code) = match (view.status.as_str(), request.flow) {
        ("device_code_required", OAuthFlow::DeviceCode)
        | ("browser_authorization_required", OAuthFlow::Browser) => {
            let url = kanto_client::provider_accounts::OAuthVerificationUrl::decode(&view)
                .map_err(describe)?;
            let code = if request.flow == OAuthFlow::DeviceCode {
                Some(
                    view.user_code
                        .filter(|code| !code.trim().is_empty())
                        .ok_or_else(invalid)?,
                )
            } else {
                None
            };
            (Some(url.as_str().to_owned()), code)
        }
        ("device_code_required" | "browser_authorization_required", _) => return Err(invalid()),
        _ => (None, None),
    };
    Ok(ProviderSignInAttempt {
        attempt_id: view.id,
        provider_id: view.provider_id,
        status: view.status,
        account_id: view.account_id,
        verification_url,
        user_code,
    })
}

pub(crate) async fn start_sign_in(
    machine_id: String,
    intent: ProviderSignInIntent,
) -> Result<ProviderSignInAttempt, String> {
    start_sign_in_on(&machines::connection(&machine_id)?, intent).await
}

async fn start_sign_in_on(
    connection: &impl ProviderAccountsConnection,
    intent: ProviderSignInIntent,
) -> Result<ProviderSignInAttempt, String> {
    let request = sign_in_request(&intent)?;
    let view = connection
        .start_provider_oauth(request.clone())
        .await
        .map_err(|_| "Couldn't start sign-in.".to_owned())?;
    sign_in_attempt(&request, view)
}

pub(crate) async fn sign_in_status(
    machine_id: String,
    intent: ProviderSignInIntent,
) -> Result<ProviderSignInAttempt, String> {
    sign_in_status_on(&machines::connection(&machine_id)?, intent).await
}

async fn sign_in_status_on(
    connection: &impl ProviderAccountsConnection,
    intent: ProviderSignInIntent,
) -> Result<ProviderSignInAttempt, String> {
    let request = sign_in_request(&intent)?;
    let view = connection
        .provider_oauth_status(request.attempt_id.clone())
        .await
        .map_err(describe)?;
    sign_in_attempt(&request, view)
}

pub(crate) async fn submit_sign_in_redirect(
    machine_id: String,
    intent: ProviderSignInIntent,
    redirect_url: String,
) -> Result<(), String> {
    let problem = || "Couldn't send the sign-in link.".to_owned();
    if intent.flow != ProviderSignInFlow::PasteRedirect {
        return Err(problem());
    }
    let connection = machines::connection(&machine_id)?;
    let attempt = sign_in_status_on(&connection, intent)
        .await
        .map_err(|_| problem())?;
    if attempt.status != "browser_authorization_required" {
        return Err(problem());
    }
    connection
        .submit_provider_oauth_redirect(attempt.attempt_id, redirect_url)
        .await
        .map_err(|_| problem())
}

pub(crate) fn new_operation_id() -> String {
    operation_id(now_nanos())
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::api::ProviderSignInTarget;
    use kanto_client::in_process::{InProcessBody, InProcessConnection};
    use serde_json::{json, Value};

    fn saved_row() -> Value {
        json!({
            "id":"saved", "provider_id":"google","label":"Work","enabled":false,
            "credential_present":true,"method":"vertex","region":"","revision":8,"operation_id":"retained"
        })
    }

    fn saved_target(id: &str) -> ProviderAccountTarget {
        ProviderAccountTarget {
            provider_id: "google".into(),
            account_id: id.into(),
            method: "vertex".into(),
            region: String::new(),
            revision: 7,
        }
    }

    #[test]
    fn an_account_gets_only_its_providers_mark() {
        let mut view: ProviderAccountView = serde_json::from_value(saved_row()).unwrap();
        assert_eq!(
            account_row(view.clone(), false, None).mark.unwrap().svg,
            find_provider("google").unwrap().logo_svg
        );
        view.provider_id = "unknown-test-provider".into();
        assert!(account_row(view, false, None).mark.is_none());
        assert!(provider_mark("custom").unwrap().outline);
    }

    #[tokio::test]
    async fn key_replacement_uses_the_saved_id_method_and_revision() {
        let connection = InProcessConnection::from_dispatch(|path, body, _| {
            assert_eq!(path, "/api/provider/accounts/connect");
            assert_eq!(
                body["request"],
                json!({
                    "id":"saved","provider_id":"google","expected_revision":7,"method":"vertex",
                    "region":"","operation_id":"retained","label":"Work","credential":"synthetic-key"
                })
            );
            Box::pin(async {
                Ok(InProcessBody::from_bytes(
                    saved_row().to_string().into_bytes(),
                ))
            })
        });
        for (id, key) in [("", "synthetic-key"), ("saved", "  ")] {
            assert!(replace_key_on(
                &connection,
                saved_target(id),
                "retained".into(),
                "Work".into(),
                key.into()
            )
            .await
            .is_err());
        }
        let row = replace_key_on(
            &connection,
            saved_target("saved"),
            "retained".into(),
            "Work".into(),
            "synthetic-key".into(),
        )
        .await
        .unwrap();
        assert_eq!(
            (row.account_id.as_str(), row.revision, row.enabled),
            ("saved", Some(8), false)
        );
    }

    #[tokio::test]
    async fn refresh_accepts_only_the_saved_accounts_acknowledgement() {
        for account_id in ["saved", "other"] {
            let connection = InProcessConnection::from_dispatch(move |path, body, _| {
                assert_eq!(path, "/api/provider/accounts/refresh");
                assert_eq!(
                    body["request"],
                    json!({
                        "account_id":"saved","provider_id":"google","operation_id":"retained","expected_revision":7
                    })
                );
                let view = json!({"operation_id":"retained","revision":8,"usage":{
                    "provider_id":"google","account_id":account_id,"cached_at":1,
                    "subscription_quota":{"status":"unavailable"},"payg":{"status":"unavailable"}
                }});
                Box::pin(
                    async move { Ok(InProcessBody::from_bytes(view.to_string().into_bytes())) },
                )
            });
            let result = refresh_on(&connection, saved_target("saved"), "retained".into()).await;
            if account_id == "saved" {
                let view = result.unwrap();
                assert_eq!(view.operation_id, "retained");
                assert_eq!(
                    serde_json::from_str::<Value>(&view.usage).unwrap()["account_id"],
                    "saved"
                );
            } else {
                assert_eq!(
                    result.err().as_deref(),
                    Some("Couldn't confirm refresh retained. Check whether it finished.")
                );
            }
        }
    }

    #[tokio::test]
    async fn device_sign_in_reloads_the_original_bound_attempt() {
        let connection = InProcessConnection::from_dispatch(|path, body, _| {
            match path {
                "/api/provider/oauth/start" => assert_eq!(
                    body["request"],
                    json!({
                        "provider_id":"openai","method":"codex_signin","attempt_id":"retained",
                        "flow":"DeviceCode","target":{"account_id":"saved","expected_revision":7}
                    })
                ),
                "/api/provider/oauth/status" => assert_eq!(body["attempt_id"], "retained"),
                _ => panic!("unexpected call: {path}"),
            }
            let view = json!({
                "id":"retained","provider_id":"openai","account_id":"saved","status":"device_code_required",
                "verification_uri":"https://auth.openai.com/codex/device","user_code":"TEST-CODE"
            });
            Box::pin(async move { Ok(InProcessBody::from_bytes(view.to_string().into_bytes())) })
        });
        let intent = ProviderSignInIntent {
            provider_id: "openai".into(),
            method: "codex_signin".into(),
            attempt_id: "retained".into(),
            flow: ProviderSignInFlow::DeviceCode,
            target: Some(ProviderSignInTarget {
                account_id: "saved".into(),
                revision: 7,
            }),
        };
        let started = start_sign_in_on(&connection, intent.clone()).await.unwrap();
        let reloaded = sign_in_status_on(&connection, intent.clone())
            .await
            .unwrap();
        assert_eq!(reloaded.attempt_id, started.attempt_id);
        assert_eq!(reloaded.verification_url, started.verification_url);
        assert_eq!(reloaded.user_code.as_deref(), Some("TEST-CODE"));
        assert_eq!(reloaded.account_id.as_deref(), Some("saved"));
        assert!(start_sign_in_on(
            &connection,
            ProviderSignInIntent {
                provider_id: "claude".into(),
                method: "claude_code".into(),
                flow: ProviderSignInFlow::PasteRedirect,
                ..intent
            }
        )
        .await
        .is_err());
    }

    #[test]
    fn the_api_key_choices_are_the_providers_that_take_a_key() {
        let choices = api_key_providers();
        assert!(!choices.is_empty());
        assert!(choices
            .iter()
            .any(|choice| choice.id == "google" && choice.method == "vertex"));
        for choice in &choices {
            let provider = all_providers()
                .into_iter()
                .find(|provider| provider.id == choice.id)
                .expect("a choice is a provider of the inventory");
            assert!(matches!(
                provider.method(&choice.method).unwrap().auth,
                AuthType::ApiKey { .. }
            ));
        }
    }
}
