//! Versioned egress applied to NEW Kanto-controlled reqwest transports only.
//! No proxy fallback, live probe, TLS downgrade or alternate inference route.
use crate::{
    credentials::{
        named::{query_failure, Failure, NamedSecrets},
        CredentialCustody,
    },
    identity::{caller::AuthenticatedCaller, Principal},
    storage::db::{is_driver_fault, queries::credentials::named as queries, Database, Transaction},
};
use kanto_contracts::{network_settings::*, secrets::*};
use std::{collections::BTreeSet, time::Duration};

pub mod http;
pub mod user_agent;
pub(crate) use http::RequestOutcomeUnknown;
pub use http::{CapturedRequest, HttpDispatchEffect, HttpDispatchGuard};

#[derive(Clone)]
pub struct NetworkSettings {
    database: Database,
    custody: CredentialCustody,
}
/// Construct from accepted runtime context, never public principal/grant fields.
#[derive(Clone, Debug, Default)]
pub struct NetworkTarget {
    pub provider_id: Option<String>,
    pub account_id: Option<String>,
    pub consumer: Option<NetworkScope>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffectiveEgress {
    Ambient,
    Direct,
    Proxy(ProxyEndpoint),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressPlan {
    pub revision: i64,
    pub egress: EffectiveEgress,
}
/// A captured transport retains the configuration revision through its session.
/// No Debug: future reqwest internal Debug changes cannot expose proxy auth.
#[derive(Clone)]
pub struct CapturedHttpClient {
    client: reqwest::Client,
    plan: EgressPlan,
    refuses_redirects: bool,
    database: Database,
    custody: CredentialCustody,
    principal: String,
    project: Option<String>,
    target: NetworkTarget,
    require_ready_account: bool,
    account_epoch: Option<i64>,
    identity_revision: Option<i64>,
    identity: reqwest::header::HeaderValue,
    authority_epochs: queries::http_identity::NetworkAuthorityEpochs,
    websocket: Result<(), Failure>,
}
impl CapturedHttpClient {
    pub fn plan(&self) -> &EgressPlan {
        &self.plan
    }
    pub fn identity_revision(&self) -> Option<i64> {
        self.identity_revision
    }
    pub(crate) fn user_agent(&self) -> Option<&reqwest::header::HeaderValue> {
        Some(&self.identity)
    }
    pub(crate) fn require_ready_account(mut self) -> Self {
        self.require_ready_account = true;
        self
    }
    pub(crate) fn apply_user_agent_headers(&self, headers: &mut reqwest::header::HeaderMap) {
        headers.insert(reqwest::header::USER_AGENT, self.identity.clone());
        for value in headers.values_mut() {
            value.set_sensitive(true);
        }
    }
    pub(crate) fn apply_user_agent_to(&self, headers: &mut Vec<crate::providers::HeaderPair>) {
        headers.retain(|header| !header.name.eq_ignore_ascii_case("user-agent"));
        headers.push(crate::providers::HeaderPair {
            name: "user-agent".into(),
            value: self
                .identity
                .to_str()
                .expect("validated ASCII identity")
                .into(),
        });
    }
    /// Pin checked DNS answers; a proxy could resolve the host again and reach
    /// a different, private address, so this transport requires direct egress.
    /// `websocket_support` is the existing check for direct egress.
    pub(crate) fn resolved_host(
        &self,
        host: &str,
        addresses: &[std::net::SocketAddr],
    ) -> anyhow::Result<Self> {
        self.websocket_support().map_err(|_| {
            anyhow::anyhow!(
                "web_fetch requires direct egress; proxy DNS cannot enforce public-only addresses."
            )
        })?;
        let mut capture = self.clone();
        capture.client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(30))
            .resolve_to_addrs(host, addresses)
            .user_agent(self.identity.clone())
            .build()?;
        Ok(capture)
    }

    pub(crate) fn public_metadata_get(&self, url: impl reqwest::IntoUrl) -> CapturedRequest {
        let mut capture = self.clone();
        capture.identity = reqwest::header::HeaderValue::from_str(&user_agent::kanto_default())
            .expect("package identity");
        CapturedRequest::new(capture.client.get(url), capture)
    }
    /// Physical requests retain this exact plan/identity and recheck current
    /// metadata before send. No raw request is exposed by this builder.
    pub fn request(&self, method: reqwest::Method, url: impl reqwest::IntoUrl) -> CapturedRequest {
        CapturedRequest::new(self.client.request(method, url), self.clone())
    }
    pub fn get(&self, url: impl reqwest::IntoUrl) -> CapturedRequest {
        self.request(reqwest::Method::GET, url)
    }
    pub fn post(&self, url: impl reqwest::IntoUrl) -> CapturedRequest {
        self.request(reqwest::Method::POST, url)
    }
    /// Positive proof is minted only by the known no-redirect MCP constructor.
    /// Other/unknown constructors must not advertise this enforcement capability.
    pub fn refuses_redirects(&self) -> bool {
        self.refuses_redirects
    }
    /// The actual direct-TLS dialer must honor this capture, not a freshly
    /// edited policy that could silently downgrade its earlier proxy route.
    pub fn websocket_support(&self) -> Result<(), Failure> {
        self.websocket
    }
    /// Call at EACH new external dispatch, after the actual resource owner has
    /// rechecked effect grants/cancellation. A cached proxy auth header is not
    /// permission to keep dispatching after named-reference or user revocation.
    pub async fn for_dispatch(&self, now: i64) -> Result<&reqwest::Client, Failure> {
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, &self.principal, self.project.as_deref(), false)
            .await
            .map_err(query_failure)?;
        let current_epochs = queries::http_identity::authority_epochs(
            &mut tx,
            &self.principal,
            self.project.as_deref(),
            self.target.account_id.as_deref(),
        )
        .await
        .map_err(query_failure)?;
        if self.authority_epochs != current_epochs {
            return Err(Failure::Conflict);
        }
        // A captured route is never rewritten to today's choice. New dispatch
        // must still belong to its original saved policy, including A→B→A.
        let revision = queries::network_revision(&mut tx)
            .await
            .map_err(query_failure)?;
        if revision != self.plan.revision {
            return Err(Failure::Conflict);
        }
        if let EffectiveEgress::Proxy(endpoint) = &self.plan.egress {
            // The capture already owns the password. Recheck metadata without
            // taking the credential rotation mutex or changing the capture.
            validate_proxy_password(&mut tx, &self.principal, endpoint, now).await?;
        }
        drop(tx);
        if let Some(provider) = &self.target.provider_id {
            crate::providers::accounts::observation::provider_principal(
                &self.database,
                &self.principal,
            )
            .await
            .map_err(|_| Failure::Forbidden)?;
            if let Some(account_id) = &self.target.account_id {
                let account = crate::providers::accounts::service::own_account(
                    &self.database,
                    &self.principal,
                    provider,
                    account_id,
                )
                .await
                .map_err(|_| Failure::Forbidden)?;
                let epoch = crate::storage::db::queries::providers::publication_payload(
                    &self.database,
                    &self.principal,
                    account_id,
                )
                .await
                .map_err(|_| Failure::Unavailable)?
                .ok_or(Failure::Forbidden)?
                .1;
                if self.account_epoch != Some(epoch) {
                    return Err(Failure::Conflict);
                }
                if self.require_ready_account {
                    let adapter =
                        crate::providers::adapters::find_adapter(provider, &account.method)
                            .ok_or(Failure::Unavailable)?;
                    if !account.enabled
                        || (adapter.requires_credential() && !account.credential_present)
                    {
                        return Err(Failure::Forbidden);
                    }
                    crate::providers::accounts::observation::account_observation(
                        &self.database,
                        &self.principal,
                        provider,
                        account_id,
                    )
                    .await
                    .map_err(|_| Failure::Forbidden)?;
                }
            }
        }
        Ok(&self.client)
    }
}
fn caller_failure(error: anyhow::Error) -> Failure {
    if error.chain().any(is_driver_fault) {
        Failure::Unavailable
    } else {
        Failure::Forbidden
    }
}

impl NetworkSettings {
    pub fn new(database: Database, custody: CredentialCustody) -> Self {
        Self { database, custody }
    }
    pub async fn load(&self, principal: &Principal) -> Result<NetworkSettingsView, Failure> {
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, principal.user_id(), None, true)
            .await
            .map_err(query_failure)?;
        let (revision, configuration) = queries::load_network(&mut tx)
            .await
            .map_err(query_failure)?;
        Ok(NetworkSettingsView {
            revision,
            configuration,
            applicability: applicability(),
        })
    }
    pub async fn save(
        &self,
        caller: &AuthenticatedCaller,
        request: SaveNetworkSettingsRequest,
    ) -> Result<NetworkSettingsView, Failure> {
        if request.expected_revision < 0 || request.expected_revision == i64::MAX {
            return Err(Failure::Invalid);
        }
        validate(&request.configuration)?;
        let principal = caller.principal();
        caller
            .require_resources(&self.database, principal.user_id(), &self.custody)
            .map_err(|_| Failure::Forbidden)?;
        let _guard = self.custody.operations().lock().await;
        let mut tx = self
            .database
            .write_transaction()
            .await
            .map_err(query_failure)?;
        caller
            .verify_in_transaction(&mut tx)
            .await
            .map_err(caller_failure)?;
        let now = crate::storage::unix_timestamp()
            .ok()
            .and_then(|now| i64::try_from(now).ok())
            .ok_or(Failure::Unavailable)?;
        validate_secret_bindings(&mut tx, principal.user_id(), &request.configuration, now).await?;
        let revision = queries::save_network(
            &mut tx,
            principal.user_id(),
            request.expected_revision,
            &request.configuration,
            now,
        )
        .await
        .map_err(query_failure)?;
        tx.commit().await.map_err(query_failure)?;
        Ok(NetworkSettingsView {
            revision,
            configuration: request.configuration,
            applicability: applicability(),
        })
    }
    /// Local metadata validation only; no DNS, socket, credential transmission,
    /// inference, secret read-back, or pretend connectivity result.
    pub async fn check(
        &self,
        principal: &Principal,
        expected_revision: i64,
        now: i64,
    ) -> Result<NetworkCheck, Failure> {
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, principal.user_id(), None, true)
            .await
            .map_err(query_failure)?;
        let (revision, configuration) = queries::load_network(&mut tx)
            .await
            .map_err(query_failure)?;
        if revision != expected_revision {
            return Err(Failure::Conflict);
        }
        validate(&configuration)?;
        validate_secret_bindings(&mut tx, principal.user_id(), &configuration, now).await?;
        Ok(NetworkCheck {
            revision,
            valid: true,
            explanation: "Settings are valid. Connection not tested.".into(),
        })
    }
    /// Verify direct TLS WebSocket applicability before any socket is dialled.
    /// An HTTP proxy client is not a WebSocket proxy implementation. Ambient
    /// proxy settings cannot silently become a direct WebSocket route either.
    pub async fn websocket_support(
        &self,
        principal: &str,
        project: Option<&str>,
        target: &NetworkTarget,
    ) -> Result<(), Failure> {
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, principal, project, false)
            .await
            .map_err(query_failure)?;
        let (revision, configuration) = queries::load_network(&mut tx)
            .await
            .map_err(query_failure)?;
        validate(&configuration)?;
        let plan = effective_egress(revision, &configuration, target)?;
        websocket_egress(&plan)
    }

    /// Effect owners authorize exact account/connector/MCP resource and current
    /// cancellation first, then capture this transport. Editing settings NEVER
    /// migrates a running session. Revoked proxy references deny new transports.
    pub async fn http_client(
        &self,
        principal: &str,
        project: Option<&str>,
        target: &NetworkTarget,
        now: i64,
    ) -> Result<CapturedHttpClient, Failure> {
        let (plan, authority_epochs) = {
            let mut tx = self.database.transaction().await.map_err(query_failure)?;
            queries::authorize(&mut tx, principal, project, false)
                .await
                .map_err(query_failure)?;
            let (revision, configuration) = queries::load_network(&mut tx)
                .await
                .map_err(query_failure)?;
            validate(&configuration)?;
            (
                effective_egress(revision, &configuration, target)?,
                queries::http_identity::authority_epochs(
                    &mut tx,
                    principal,
                    project,
                    target.account_id.as_deref(),
                )
                .await
                .map_err(query_failure)?,
            )
        };
        let (identity_revision, identity) = if let Some(provider) = &target.provider_id {
            let (revision, value) = user_agent::capture(
                &self.database,
                principal,
                provider,
                target.account_id.as_deref(),
            )
            .await?;
            (Some(revision), value)
        } else {
            (
                None,
                reqwest::header::HeaderValue::from_str(&user_agent::kanto_default())
                    .map_err(|_| Failure::Invalid)?,
            )
        };
        let account_epoch = if let Some(account) = &target.account_id {
            Some(
                crate::storage::db::queries::providers::publication_payload(
                    &self.database,
                    principal,
                    account,
                )
                .await
                .map_err(|_| Failure::Unavailable)?
                .ok_or(Failure::Forbidden)?
                .1,
            )
        } else {
            None
        };
        let websocket = websocket_egress(&plan);
        let refuses_redirects = matches!(target.consumer.as_ref(), Some(NetworkScope::Mcp(_)));
        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .user_agent(identity.clone());
        match &plan.egress {
            EffectiveEgress::Ambient => {} // preserves existing daemon environment until explicitly changed
            EffectiveEgress::Direct => {
                builder = builder.no_proxy();
            }
            EffectiveEgress::Proxy(endpoint) => {
                let url = safe_proxy_url(&endpoint.url)?;
                let bypass = endpoint.bypass_hosts.clone();
                let mut proxy = reqwest::Proxy::custom(move |destination| {
                    if destination.host_str().is_some_and(|host| {
                        bypass.iter().any(|entry| entry.eq_ignore_ascii_case(host))
                    }) {
                        None
                    } else {
                        Some(url.clone())
                    }
                });
                if let Some(reference) = &endpoint.password {
                    let consumer = proxy_password_consumer(endpoint);
                    // Machine-scoped proxy credentials only. No every-secret inheritance.
                    let secret = NamedSecrets::new(self.database.clone(), self.custody.clone())
                        .resolve_for_consumer(principal, None, reference, &consumer, now)
                        .await?;
                    proxy = proxy.basic_auth(
                        endpoint.username.as_deref().ok_or(Failure::Invalid)?,
                        secret.expose(),
                    );
                }
                builder = builder.no_proxy().proxy(proxy);
            }
        }
        let client = builder.build().map_err(|_| Failure::Unavailable)?;
        Ok(CapturedHttpClient {
            client,
            plan,
            refuses_redirects,
            database: self.database.clone(),
            custody: self.custody.clone(),
            principal: principal.into(),
            project: project.map(str::to_owned),
            target: target.clone(),
            require_ready_account: false,
            account_epoch,
            identity_revision,
            identity,
            authority_epochs,
            websocket,
        })
    }
}

fn websocket_egress(plan: &EgressPlan) -> Result<(), Failure> {
    match &plan.egress {
        EffectiveEgress::Proxy(_) => Err(Failure::Unavailable),
        EffectiveEgress::Direct => Ok(()),
        EffectiveEgress::Ambient => {
            let proxy_present = [
                "HTTP_PROXY",
                "http_proxy",
                "HTTPS_PROXY",
                "https_proxy",
                "ALL_PROXY",
                "all_proxy",
            ]
            .iter()
            .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()));
            if proxy_present {
                Err(Failure::Unavailable)
            } else {
                Ok(())
            }
        }
    }
}

pub fn effective_egress(
    revision: i64,
    configuration: &NetworkConfiguration,
    target: &NetworkTarget,
) -> Result<EgressPlan, Failure> {
    let mut scopes = Vec::new();
    if let Some(consumer) = &target.consumer {
        scopes.push(consumer.clone());
    }
    if let Some(account) = &target.account_id {
        scopes.push(NetworkScope::Account(account.clone()));
    }
    if let Some(provider) = &target.provider_id {
        scopes.push(NetworkScope::Provider(provider.clone()));
    }
    let binding = scopes
        .iter()
        .filter_map(|scope| {
            configuration
                .overrides
                .iter()
                .find(|r| &r.scope == scope)
                .map(|r| &r.binding)
        })
        .find(|binding| !matches!(binding, EgressBinding::Inherit))
        .unwrap_or(&configuration.default_egress);
    let egress = match binding {
        EgressBinding::Inherit => EffectiveEgress::Ambient,
        EgressBinding::Direct => EffectiveEgress::Direct,
        EgressBinding::Proxy(id) => EffectiveEgress::Proxy(
            configuration
                .proxies
                .iter()
                .find(|p| &p.id == id)
                .ok_or(Failure::Invalid)?
                .clone(),
        ),
    };
    Ok(EgressPlan { revision, egress })
}
fn safe_proxy_url(value: &str) -> Result<reqwest::Url, Failure> {
    if !safe_proxy_url_text(value) {
        return Err(Failure::Invalid);
    }
    let url = url::Url::parse(value).map_err(|_| Failure::Invalid)?;
    // Reject even empty userinfo syntax, encoded credentials and paths. SOCKS
    // needs reqwest's unenabled feature and is NOT advertised supported.
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(Failure::Invalid);
    }
    Ok(url)
}
pub fn validate(configuration: &NetworkConfiguration) -> Result<(), Failure> {
    if configuration.proxies.len() > 32 || configuration.overrides.len() > 256 {
        return Err(Failure::Invalid);
    }
    let mut ids = BTreeSet::new();
    for proxy in &configuration.proxies {
        if !valid_network_id(&proxy.id)
            || !ids.insert(&proxy.id)
            || proxy.label.trim().is_empty()
            || proxy.label.len() > 256
            || proxy.label.chars().any(char::is_control)
            || proxy.bypass_hosts.len() > 64
        {
            return Err(Failure::Invalid);
        }
        safe_proxy_url(&proxy.url)?;
        if proxy.username.is_some() != proxy.password.is_some()
            || proxy.username.as_ref().is_some_and(|u| {
                u.is_empty() || u.len() > 256 || u.contains(':') || u.chars().any(char::is_control)
            })
        {
            return Err(Failure::Invalid);
        }
        if let Some(reference) = &proxy.password {
            crate::credentials::named::validate_reference(reference)?;
        }
        let mut bypass = BTreeSet::new();
        for host in &proxy.bypass_hosts {
            if host.is_empty()
                || host.len() > 253
                || host.contains('*')
                || host.contains('/')
                || host.contains('@')
                || host.chars().any(char::is_whitespace)
                || host.chars().any(char::is_control)
                || reqwest::Url::parse(&format!("https://{host}/"))
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .is_none_or(|h| !h.eq_ignore_ascii_case(host))
                || !bypass.insert(host.to_ascii_lowercase())
            {
                return Err(Failure::Invalid);
            }
        }
    }
    let validate_binding = |binding: &EgressBinding| -> Result<(), Failure> {
        if let EgressBinding::Proxy(id) = binding {
            if !ids.contains(id) {
                return Err(Failure::Invalid);
            }
        }
        Ok(())
    };
    validate_binding(&configuration.default_egress)?;
    let mut scopes = Vec::new();
    for row in &configuration.overrides {
        let valid = match &row.scope {
            NetworkScope::Provider(id)
            | NetworkScope::Account(id)
            | NetworkScope::Connector(id) => valid_network_id(id),
            NetworkScope::Mcp(id) => crate::integrations::mcp::settings::valid_server_id(id),
        };
        if !valid || scopes.contains(&row.scope) {
            return Err(Failure::Invalid);
        }
        scopes.push(row.scope.clone());
        validate_binding(&row.binding)?;
    }
    Ok(())
}
pub(crate) fn valid_network_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}
fn proxy_password_consumer(endpoint: &ProxyEndpoint) -> SecretConsumer {
    SecretConsumer {
        kind: SecretConsumerKind::ProxyPassword,
        id: endpoint.id.clone(),
        slot: "password".into(),
    }
}
async fn validate_proxy_password(
    tx: &mut Transaction<'_>,
    principal: &str,
    endpoint: &ProxyEndpoint,
    now: i64,
) -> Result<(), Failure> {
    let Some(reference) = &endpoint.password else {
        return Ok(());
    };
    let record = queries::record(tx, principal, &reference.id, now)
        .await
        .map_err(query_failure)?
        .ok_or(Failure::Forbidden)?;
    if record.view.reference != *reference {
        return Err(Failure::Conflict);
    }
    if !record.view.can_supply_proxy_password(&endpoint.id) {
        return Err(Failure::Forbidden);
    }
    Ok(())
}
async fn validate_secret_bindings(
    tx: &mut Transaction<'_>,
    principal: &str,
    configuration: &NetworkConfiguration,
    now: i64,
) -> Result<(), Failure> {
    for endpoint in &configuration.proxies {
        validate_proxy_password(tx, principal, endpoint, now).await?;
    }
    Ok(())
}
fn applicability() -> Vec<NetworkApplicability> {
    vec![
        NetworkApplicability { transport: "Kanto HTTP(S)".into(), support: NetworkSupport::AvailableAtApplicationSeam,
            reason: "Supported HTTP connections use the selected proxy or direct connection. If the proxy fails, the request fails.".into() },
        NetworkApplicability { transport: "WebSocket".into(), support: NetworkSupport::Unsupported,
            reason: "Direct secure WebSocket connections are supported. WebSocket connections through a proxy are not supported.".into() },
        NetworkApplicability { transport: "Git / browser sign-in".into(), support: NetworkSupport::Unsupported,
            reason: "Git and browser sign-in connections do not use these proxy settings.".into() },
        NetworkApplicability { transport: "SOCKS / rotating proxy groups / custom TLS trust".into(), support: NetworkSupport::Unsupported,
            reason: "SOCKS proxies, rotating proxy groups and custom certificates are not supported. Connections always verify TLS certificates.".into() },
    ]
}

#[cfg(test)]
mod consumer_tests;
#[cfg(test)]
mod dispatch_tests;
#[cfg(test)]
mod original_revision_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn configuration() -> NetworkConfiguration {
        NetworkConfiguration {
            default_egress: EgressBinding::Direct,
            proxies: vec![ProxyEndpoint {
                id: "proxy".into(),
                label: "Egress".into(),
                url: "https://proxy.example:8443".into(),
                username: None,
                password: None,
                bypass_hosts: vec!["exact.example".into()],
            }],
            overrides: vec![
                NetworkOverride {
                    scope: NetworkScope::Provider("provider".into()),
                    binding: EgressBinding::Proxy("proxy".into()),
                },
                NetworkOverride {
                    scope: NetworkScope::Account("account".into()),
                    binding: EgressBinding::Inherit,
                },
            ],
        }
    }
    #[test]
    fn account_inherits_provider_not_default_and_direct_never_falls_back() {
        let mut config = configuration();
        validate(&config).unwrap();
        let target = NetworkTarget {
            provider_id: Some("provider".into()),
            account_id: Some("account".into()),
            consumer: None,
        };
        assert!(matches!(
            effective_egress(3, &config, &target).unwrap().egress,
            EffectiveEgress::Proxy(_)
        ));
        config.overrides[1].binding = EgressBinding::Direct;
        assert_eq!(
            effective_egress(4, &config, &target).unwrap().egress,
            EffectiveEgress::Direct
        );
        let mcp_scope = NetworkScope::Mcp("a".repeat(160));
        config.overrides.push(NetworkOverride {
            scope: mcp_scope.clone(),
            binding: EgressBinding::Proxy("proxy".into()),
        });
        validate(&config).unwrap();
        let mcp_target = NetworkTarget {
            consumer: Some(mcp_scope),
            ..target.clone()
        };
        assert!(matches!(
            effective_egress(4, &config, &mcp_target).unwrap().egress,
            EffectiveEgress::Proxy(_)
        ));
        config.overrides[1].binding = EgressBinding::Proxy("missing".into());
        assert_eq!(effective_egress(4, &config, &target), Err(Failure::Invalid));
    }
    #[tokio::test]
    async fn proxy_auth_custody_revoke_and_saved_cas_are_real_without_external_requests() {
        let root = std::env::temp_dir().join(format!("kanto-network-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        crate::storage::db::queries::identity::create_initial_admin(
            &db, "owner", "owner", "hash", 1,
        )
        .await
        .unwrap();
        let store = crate::storage::installed::DurableStore::from_test_database(
            db.clone(),
            root.to_path_buf(),
        );
        let resources = crate::resources::RuntimeResources::from_store(store, &root).unwrap();
        let caller = crate::identity::caller::test_support::caller(&resources, "owner")
            .await
            .unwrap();
        let principal = caller.principal().clone();
        let custody = resources.credentials.clone();
        let secrets = NamedSecrets::new(db.clone(), custody.clone());
        let secret = secrets
            .save(
                &principal,
                SaveSecretRequest {
                    id: "proxy-secret".into(),
                    expected_revision: None,
                    definition: SecretDefinition {
                        owner: kanto_contracts::secrets::SecretOwner::You,
                        metadata: None,
                        name: "Proxy".into(),
                        expires_at: None,
                        consumers: vec![SecretConsumer {
                            kind: SecretConsumerKind::ProxyPassword,
                            id: "proxy.work".into(),
                            slot: "password".into(),
                        }],
                    },
                    replacement: Some(SecretInput::new("private-proxy-password".into())),
                },
                1,
            )
            .await
            .unwrap();
        let owner = NetworkSettings::new(db.clone(), custody);
        assert_eq!(owner.load(&principal).await.unwrap().revision, 0);
        let mut config = configuration();
        config.proxies[0].id = "proxy.work".into();
        config.overrides[0].binding = EgressBinding::Proxy("proxy.work".into());
        config.default_egress = EgressBinding::Proxy("proxy.work".into());
        config.proxies[0].username = Some("user".into());
        config.proxies[0].password = Some(secret.reference.clone());
        let saved = owner
            .save(
                &caller,
                SaveNetworkSettingsRequest {
                    expected_revision: 0,
                    configuration: config.clone(),
                },
            )
            .await
            .unwrap();
        assert_eq!(saved.revision, 1);
        assert!(!format!("{saved:?}").contains("private-proxy-password"));
        let check = owner.check(&principal, 1, 3).await.unwrap();
        assert!(check.valid);
        assert_eq!(
            check.explanation,
            "Settings are valid. Connection not tested."
        );
        assert_eq!(
            owner
                .save(
                    &caller,
                    SaveNetworkSettingsRequest {
                        expected_revision: 0,
                        configuration: NetworkConfiguration::default(),
                    },
                )
                .await,
            Err(Failure::Conflict)
        );
        let transport = owner
            .http_client("owner", None, &NetworkTarget::default(), 3)
            .await
            .unwrap();
        assert!(transport.for_dispatch(3).await.is_ok());
        let held_rotation = owner.custody.operations().lock().await;
        assert!(tokio::time::timeout(Duration::from_secs(1), transport.for_dispatch(3)).await.unwrap().is_ok(),
            "current proxy metadata checks must not re-decrypt under the shared credential rotation mutex");
        drop(held_rotation);
        let mut direct = NetworkConfiguration::default();
        direct.default_egress = EgressBinding::Direct;
        owner
            .save(
                &caller,
                SaveNetworkSettingsRequest {
                    expected_revision: 1,
                    configuration: direct,
                },
            )
            .await
            .unwrap();
        assert_eq!(transport.plan.revision, 1);
        assert!(
            matches!(&transport.plan.egress, EffectiveEgress::Proxy(_)),
            "active capture is not migrated"
        );
        assert!(matches!(transport.for_dispatch(4).await, Err(Failure::Conflict)), "the original saved policy cannot dispatch after replacement, even before its credential is revoked");
        let new_transport = owner
            .http_client("owner", None, &NetworkTarget::default(), 4)
            .await
            .unwrap();
        assert_eq!(new_transport.plan.revision, 2);
        assert_eq!(new_transport.plan.egress, EffectiveEgress::Direct);
        secrets
            .revoke(&principal, &secret.reference, 4)
            .await
            .unwrap();
        assert!(matches!(
            transport.for_dispatch(5).await,
            Err(Failure::Conflict)
        ));
        assert!(new_transport.for_dispatch(5).await.is_ok());
        assert!(matches!(
            owner.check(&principal, 1, 5).await,
            Err(Failure::Conflict)
        ));
        assert_eq!(
            owner
                .load(&principal)
                .await
                .unwrap()
                .configuration
                .default_egress,
            EgressBinding::Direct
        );
        crate::storage::db::queries::settings_fixtures::disable_principal(&db, "owner").await;
        assert_eq!(owner.load(&principal).await, Err(Failure::Forbidden));
        drop(new_transport);
        drop(transport);
        drop(owner);
        drop(secrets);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn credentials_tls_switches_and_unsupported_proxy_protocols_are_rejected() {
        for value in [
            "http://user:secret@proxy.example",
            "https://@proxy.example",
            "https://proxy.example/?password=secret",
            "https://proxy.example/#secret",
            "socks5://proxy.example",
            "https://proxy.example/path",
        ] {
            assert!(
                safe_proxy_url(value).is_err(),
                "must reject credential-bearing/unsupported endpoint"
            );
        }
        assert!(serde_json::from_str::<NetworkConfiguration>(
            r#"{"default_egress":{"kind":"direct"},"proxies":[],"overrides":[],"disable_tls":true}"#
        )
        .is_err());
        let mut config = configuration();
        config.proxies[0].bypass_hosts = vec!["*.example".into()];
        assert!(validate(&config).is_err());
        config.proxies[0].bypass_hosts = vec!["host:443".into()];
        assert!(validate(&config).is_err());
    }
}
