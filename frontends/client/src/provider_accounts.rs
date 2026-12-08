//! Fixed account routes over the same authenticated transport as other services.
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{Deadline, ServiceConnection, Transport, MAX_RESPONSE};
use crate::{connection::ClientError, providers::ProviderAccountsConnection};
use kanto_contracts::providers::{accounts::*, usage::ProviderUsageView};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use serde_json::json;

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ProviderAccountsConnection for ServiceConnection<T> {
    async fn exported_tools(
        &self,
    ) -> Result<Vec<kanto_contracts::providers::tools::ExportedToolBindingView>, ClientError> {
        self.json("/api/provider/exported-tools/list", json!({}))
            .await
    }
    async fn update_exported_tool(
        &self,
        mut request: kanto_contracts::providers::tools::UpdateExportedToolBindingRequest,
    ) -> Result<kanto_contracts::providers::tools::ExportedToolBindingView, ClientError> {
        let account_id = request.account_id.trim();
        if account_id.is_empty() {
            return Err(ClientError::InvalidRequest);
        }
        if account_id.len() != request.account_id.len() {
            request.account_id = account_id.to_owned();
        }
        let row: kanto_contracts::providers::tools::ExportedToolBindingView = self
            .json(
                "/api/provider/exported-tools/update",
                json!({"request":request}),
            )
            .await?;
        if row.name != request.tool_name
            || row.account_id.as_deref() != Some(request.account_id.as_str())
            || row.enabled != request.enabled
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(row)
    }
    async fn claim_provider_account(
        &self,
        provider: String,
        account: String,
    ) -> Result<(), ClientError> {
        self.json(
            "/api/provider/accounts/claim",
            json!({"provider_id":provider,"account_id":account}),
        )
        .await
    }
    async fn list_provider_accounts(
        &self,
        provider: String,
    ) -> Result<Vec<ProviderAccountView>, ClientError> {
        let rows: Vec<ProviderAccountView> = self
            .json(
                "/api/provider/accounts/list",
                json!({"provider_id":provider}),
            )
            .await?;
        let mut ids = std::collections::BTreeSet::new();
        if rows
            .iter()
            .any(|row| row.provider_id != provider || row.id.is_empty() || !ids.insert(&row.id))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(rows)
    }
    async fn connect_provider_account(
        &self,
        request: ConnectProviderAccountRequest,
    ) -> Result<ProviderAccountView, ClientError> {
        if !valid_operation_id(&request.operation_id)
            || request.expected_revision.is_some_and(|r| r < 0)
        {
            return Err(ClientError::InvalidRequest);
        }
        let expected = (
            request.provider_id.clone(),
            request.id.clone(),
            request.operation_id.clone(),
            request.expected_revision,
            request.label.clone(),
        );
        let body = json!({"request":request});
        drop(request);
        // Discovery may take 30 s; allow the backend to settle and return its reason.
        let row: ProviderAccountView = self
            .json_with(
                "/api/provider/accounts/connect",
                body,
                Deadline::Unary(std::time::Duration::from_secs(45)),
                MAX_RESPONSE,
            )
            .await?;
        if row.provider_id != expected.0
            || row.id.is_empty()
            || (!expected.1.is_empty() && row.id != expected.1)
            || row.operation_id.as_deref() != Some(expected.2.as_str())
            || row.label != expected.4
            || row
                .revision
                .is_none_or(|r| r < 0 || expected.3.is_some_and(|old| r <= old))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(row)
    }
    async fn update_provider_account(
        &self,
        request: UpdateProviderAccountRequest,
    ) -> Result<ProviderAccountView, ClientError> {
        if !valid_operation_id(&request.operation_id) || request.expected_revision < 0 {
            return Err(ClientError::InvalidRequest);
        }
        let row: ProviderAccountView = self
            .json("/api/provider/accounts/update", json!({"request":request}))
            .await?;
        if row.provider_id != request.provider_id
            || row.id != request.id
            || row.revision != request.expected_revision.checked_add(1)
            || row.label != request.label
            || row.enabled != request.enabled
            || row.operation_id.as_deref() != Some(request.operation_id.as_str())
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(row)
    }
    async fn provider_account_delete_impact(
        &self,
        provider: String,
        account: String,
    ) -> Result<AccountRemoval, ClientError> {
        self.json(
            "/api/provider/accounts/delete-impact",
            json!({"provider_id":provider,"account_id":account}),
        )
        .await
    }
    async fn delete_provider_account(
        &self,
        provider: String,
        account: String,
    ) -> Result<AccountRemoval, ClientError> {
        self.json(
            "/api/provider/accounts/delete",
            json!({"provider_id":provider,"account_id":account}),
        )
        .await
    }
    async fn refresh_provider_account(
        &self,
        request: RefreshProviderAccountRequest,
    ) -> Result<AccountRefreshView, ClientError> {
        if !valid_operation_id(&request.operation_id) || request.expected_revision < 0 {
            return Err(ClientError::InvalidRequest);
        }
        let view: AccountRefreshView = self
            .json_with(
                "/api/provider/accounts/refresh",
                json!({"request":request}),
                Deadline::Unary(std::time::Duration::from_secs(45)),
                MAX_RESPONSE,
            )
            .await?;
        if view.operation_id != request.operation_id
            || view.revision <= request.expected_revision
            || view.usage.provider_id != request.provider_id
            || view.usage.account_id != request.account_id
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn pending_provider_account_operations(
        &self,
    ) -> Result<AccountOperationPage, ClientError> {
        let page: AccountOperationPage = self
            .json("/api/provider/accounts/operations", json!({}))
            .await?;
        let mut ids = std::collections::BTreeSet::new();
        if page.operations.len() > 64
            || page
                .operations
                .iter()
                .any(|r| r.id.is_empty() || r.provider_id.is_empty() || !ids.insert(&r.id))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn provider_account_operation_status(
        &self,
        id: String,
    ) -> Result<AccountOperationView, ClientError> {
        let view: AccountOperationView = self
            .json("/api/provider/accounts/operation", json!({"id":id}))
            .await?;
        if view.id != id || view.provider_id.is_empty() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn load_provider_usage(
        &self,
        provider: String,
        account: String,
    ) -> Result<ProviderUsageView, ClientError> {
        let usage: ProviderUsageView = self
            .json(
                "/api/provider/usage",
                json!({"provider_id":provider,"account_id":account}),
            )
            .await?;
        if usage.provider_id != provider || usage.account_id != account {
            return Err(ClientError::InvalidResponse);
        }
        Ok(usage)
    }
    async fn start_provider_oauth(
        &self,
        request: OAuthStartIntent,
    ) -> Result<OAuthAttemptView, ClientError> {
        if !valid_operation_id(&request.attempt_id)
            || request
                .target
                .as_ref()
                .is_some_and(|target| target.account_id.is_empty() || target.expected_revision < 0)
        {
            return Err(ClientError::InvalidRequest);
        }
        // Allow the runtime's egress setup and its full provider handshake.
        let row: OAuthAttemptView = self
            .json_with(
                "/api/provider/oauth/start",
                json!({"request":request}),
                Deadline::Unary(std::time::Duration::from_secs(90)),
                MAX_RESPONSE,
            )
            .await?;
        if !request.matches_acknowledgement(&row) {
            return Err(ClientError::InvalidResponse);
        }
        check_oauth_link(row)
    }
    async fn provider_oauth_status(
        &self,
        attempt: String,
    ) -> Result<OAuthAttemptView, ClientError> {
        let row: OAuthAttemptView = self
            .json("/api/provider/oauth/status", json!({"attempt_id":attempt}))
            .await?;
        if row.id != attempt {
            return Err(ClientError::InvalidResponse);
        }
        check_oauth_link(row)
    }
    async fn submit_provider_oauth_redirect(
        &self,
        attempt: String,
        redirect: String,
    ) -> Result<(), ClientError> {
        self.json(
            "/api/provider/oauth/redirect",
            json!({"attempt_id":attempt,"redirect_url":redirect}),
        )
        .await
    }
}

/// An authorization link on the expected provider's HTTPS host.
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
#[derive(Clone)]
pub struct OAuthVerificationUrl(url::Url);

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl OAuthVerificationUrl {
    pub fn decode(view: &OAuthAttemptView) -> Result<Self, ClientError> {
        let host = match view.provider_id.as_str() {
            "alibaba" => "chat.qwen.ai",
            "claude" => "claude.ai",
            "github_copilot" => "github.com",
            "google" => "accounts.google.com",
            "moonshotai" => "auth.kimi.com",
            "openai" => "auth.openai.com",
            "xai" => "auth.x.ai",
            _ => return Err(ClientError::InvalidResponse),
        };
        let url = view
            .verification_uri
            .as_deref()
            .and_then(|value| url::Url::parse(value).ok())
            .filter(|url| {
                url.scheme() == "https"
                    && url.host_str() == Some(host)
                    && url.port().is_none()
                    && url.username().is_empty()
                    && url.password().is_none()
            })
            .ok_or(ClientError::InvalidResponse)?;
        Ok(Self(url))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
fn check_oauth_link(mut row: OAuthAttemptView) -> Result<OAuthAttemptView, ClientError> {
    if row.verification_uri.is_some() {
        row.verification_uri = Some(OAuthVerificationUrl::decode(&row)?.as_str().to_owned());
    }
    Ok(row)
}

fn valid_operation_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

#[cfg(all(
    test,
    any(
        feature = "native-client",
        feature = "browser-client",
        feature = "iroh-client",
        feature = "in-process-client"
    )
))]
mod tests;
