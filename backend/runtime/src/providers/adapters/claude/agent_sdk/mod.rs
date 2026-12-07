//! Official Claude Agent SDK on the account's Kanto sign-in and a pinned private transport.
pub(crate) mod input;
pub mod packaging;
pub(super) mod transport;

use super::oauth;
use crate::providers::{
    adapter::{
        OAuthConnection, OAuthDeviceAuthorization, ProviderAdapter, ProviderFuture,
        ProviderRemoteState,
    },
    data::AdapterClient,
    session::{OpenedSession, SessionOpen, SessionProvider},
    Model, ModelProtocol, Provider, ProviderCapability,
};

pub struct Adapter;
pub static ADAPTER: Adapter = Adapter;
impl ProviderAdapter for Adapter {
    fn connection_method(&self) -> &'static str {
        "agent_sdk"
    }

    fn spec(&self) -> &'static Provider {
        &kanto_contracts::providers::inventory::CLAUDE
    }
    fn requires_credential(&self) -> bool {
        true
    }
    fn session_provider(&self) -> Option<&dyn SessionProvider> {
        Some(self)
    }
    fn capabilities(&self) -> &'static [ProviderCapability] {
        &[
            ProviderCapability::ModelCatalog,
            ProviderCapability::ToolCalling,
            ProviderCapability::Reasoning,
            ProviderCapability::Vision,
        ]
    }
    fn model_selection_notice(&self, _model: &Model) -> Option<&'static str> {
        Some("Official Claude Agent SDK with Kanto tools. Uses your Claude sign-in and the installed pinned helper. Individual HTTP inference attempts/output caps and token-reservation pool limits cannot be enforced inside the SDK; finite model-attempt limits are refused. Tool/time limits and session capacity remain enforced. SDK private sessions stay bound to this account, model and captured instructions.")
    }
    fn start_oauth<'a>(
        &'a self,
        _client: &'a AdapterClient,
        _enterprise_domain: Option<&'a str>,
    ) -> ProviderFuture<'a, OAuthDeviceAuthorization> {
        Box::pin(oauth::start_browser_login())
    }

    fn abandon_oauth_flow(&self, authorization: &OAuthDeviceAuthorization) {
        oauth::abandon(authorization);
    }

    fn finish_oauth<'a>(
        &'a self,
        client: &'a AdapterClient,
        authorization: OAuthDeviceAuthorization,
    ) -> ProviderFuture<'a, OAuthConnection> {
        Box::pin(async move {
            let credential = oauth::complete(client, &authorization).await?;
            client.token_received(serde_json::to_string(&credential)?).await?;
            let remote = discover_remote(client, &credential).await?;
            oauth::connection(&credential, remote)
        })
    }

    fn refresh_remote<'a>(
        &'a self,
        client: &'a AdapterClient,
        credential: &'a str,
        _region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            let mut credential = oauth::Credential::parse(credential)?;
            let rotated =
                oauth::refresh(client, &mut credential, oauth::REQUEST_MARGIN_SECONDS).await?;
            let mut remote = discover_remote(client, &credential).await?;
            if rotated {
                remote.updated_credential = Some(serde_json::to_string(&credential)?);
            }
            Ok(remote)
        })
    }
}

async fn discover_remote(
    client: &AdapterClient,
    credential: &oauth::Credential,
) -> anyhow::Result<ProviderRemoteState> {
    let catalog = packaging::catalog(client, &credential.access_token).await?;
    let mut remote = super::claude_code::parse_catalog(&catalog, "claude-agent-sdk://session")?;
    for model in &mut remote.models {
        // The SDK's effort/thinking knobs are not direct HTTP controls.
        model.thinking_variants = vec![crate::providers::ThinkingVariant::Default];
        model.capabilities.reasoning = Default::default();
        model.capabilities.speed = Default::default();
    }
    Ok(super::direct::observe_account(client, credential, remote.models).await)
}

impl SessionProvider for Adapter {
    fn protocol(&self) -> ModelProtocol {
        ModelProtocol::ClaudeAgentSdk
    }
    fn runtime_compatibility(&self) -> &'static str {
        static COMPATIBILITY: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            let (sdk, cli) = packaging::versions();
            format!("claude-agent-sdk/{sdk};cli/{cli};kanto/1")
        });
        COMPATIBILITY.as_str()
    }
    fn open<'a>(&'a self, request: SessionOpen) -> ProviderFuture<'a, OpenedSession> {
        Box::pin(transport::open(request))
    }
}
