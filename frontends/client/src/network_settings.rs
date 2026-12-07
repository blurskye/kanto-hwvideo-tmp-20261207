//! Network configuration, with no external connectivity/inference test route.
use crate::connection::ClientError;
use kanto_contracts::network_settings::*;
use std::future::Future;
pub trait NetworkSettingsConnection {
    fn load_user_agent_settings(&self) -> impl Future<Output = Result<UserAgentView, ClientError>>;
    fn save_user_agent_settings(
        &self,
        request: SaveUserAgentSettings,
    ) -> impl Future<Output = Result<UserAgentView, ClientError>>;
    fn load_network_settings(
        &self,
    ) -> impl Future<Output = Result<NetworkSettingsView, ClientError>>;
    fn save_network_settings(
        &self,
        request: SaveNetworkSettingsRequest,
    ) -> impl Future<Output = Result<NetworkSettingsView, ClientError>>;
    fn check_network_settings(
        &self,
        expected_revision: i64,
    ) -> impl Future<Output = Result<NetworkCheck, ClientError>>;
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> NetworkSettingsConnection
    for crate::service::ServiceConnection<T>
{
    async fn load_user_agent_settings(&self) -> Result<UserAgentView, ClientError> {
        self.json(
            "/api/settings/network/user-agent/load",
            serde_json::json!({}),
        )
        .await
    }
    async fn save_user_agent_settings(
        &self,
        request: SaveUserAgentSettings,
    ) -> Result<UserAgentView, ClientError> {
        let view: UserAgentView = self
            .json(
                "/api/settings/network/user-agent/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        if request.expected_revision.checked_add(1) != Some(view.revision)
            || view.settings != request.settings
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn load_network_settings(&self) -> Result<NetworkSettingsView, ClientError> {
        let view: NetworkSettingsView = self
            .json("/api/settings/network/load", serde_json::json!({}))
            .await?;
        validate(&view)?;
        Ok(view)
    }
    async fn save_network_settings(
        &self,
        request: SaveNetworkSettingsRequest,
    ) -> Result<NetworkSettingsView, ClientError> {
        let revision = request
            .expected_revision
            .checked_add(1)
            .ok_or(ClientError::InvalidRequest)?;
        let view: NetworkSettingsView = self
            .json(
                "/api/settings/network/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        validate(&view)?;
        if view.revision != revision || view.configuration != request.configuration {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn check_network_settings(
        &self,
        expected_revision: i64,
    ) -> Result<NetworkCheck, ClientError> {
        let check: NetworkCheck = self
            .json(
                "/api/settings/network/check",
                serde_json::json!({"expected_revision":expected_revision}),
            )
            .await?;
        if check.revision != expected_revision || check.explanation.is_empty() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(check)
    }
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
fn validate(view: &NetworkSettingsView) -> Result<(), ClientError> {
    if view.revision < 0
        || view.configuration.proxies.len() > 32
        || view.configuration.overrides.len() > 256
        || view.applicability.len() > 32
    {
        return Err(ClientError::InvalidResponse);
    }
    // The text guard excludes credentials, queries and fragments. The same
    // HTTP(S) parser used by the runtime requires a host; only the root path is allowed.
    if view.configuration.proxies.iter().any(|p| {
        !safe_proxy_url_text(&p.url) || !url::Url::parse(&p.url).is_ok_and(|url| url.path() == "/")
    }) {
        return Err(ClientError::InvalidResponse);
    }
    Ok(())
}
#[cfg(all(test, feature = "in-process-client"))]
mod tests {
    use super::*;
    use crate::in_process::{InProcessBody, InProcessConnection};
    #[tokio::test]
    async fn metadata_check_sends_only_expected_revision() {
        let c = InProcessConnection::from_dispatch(|path, body, streaming| {
            assert_eq!(path, "/api/settings/network/check");
            assert!(!streaming);
            assert_eq!(body, serde_json::json!({"expected_revision":4}));
            let bytes = serde_json::to_vec(&NetworkCheck {
                revision: 4,
                valid: true,
                explanation: "Local configuration only; no connectivity checked".into(),
            })
            .unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        assert_eq!(c.check_network_settings(4).await.unwrap().revision, 4);
    }
    #[test]
    fn ordinary_view_accepts_proxy_origins_but_refuses_credentials() {
        let mut view = NetworkSettingsView {
            revision: 1,
            configuration: NetworkConfiguration {
                default_egress: EgressBinding::Direct,
                proxies: vec![ProxyEndpoint {
                    id: "p".into(),
                    label: "P".into(),
                    url: "https://secret@proxy.example".into(),
                    username: None,
                    password: None,
                    bypass_hosts: vec![],
                }],
                overrides: vec![],
            },
            applicability: vec![],
        };
        assert_eq!(validate(&view), Err(ClientError::InvalidResponse));
        for malformed in ["https:/", "https:/proxy.example/path"] {
            view.configuration.proxies[0].url = malformed.into();
            assert_eq!(validate(&view), Err(ClientError::InvalidResponse));
        }
        view.configuration.proxies[0].url = "https:/proxy.example".into();
        assert_eq!(validate(&view), Ok(()));
    }
}
