//! Egress proxy endpoints are network routing, not inference account pools.
use crate::secrets::SecretRef;
use serde::{Deserialize, Serialize};

/// Shared text restrictions before parsing or displaying a proxy origin.
pub fn safe_proxy_url_text(value: &str) -> bool {
    value.len() <= 2048
        && !value.chars().any(char::is_control)
        && !value.contains(['@', '?', '#'])
        && value
            .trim_matches(' ')
            .split_once(':')
            .is_some_and(|(scheme, rest)| {
                (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                    && !rest.is_empty()
            })
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "proxy_id", rename_all = "snake_case")]
pub enum EgressBinding {
    #[default]
    Inherit,
    Direct,
    Proxy(String),
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyEndpoint {
    pub id: String,
    pub label: String,
    /// HTTP(S) URL without userinfo/query/fragment; password uses custody.
    pub url: String,
    pub username: Option<String>,
    pub password: Option<SecretRef>,
    /// Exact hosts only. No suffix/wildcard or implicit loopback exceptions.
    pub bypass_hosts: Vec<String>,
}
impl std::fmt::Debug for ProxyEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // An INVALID write request might contain userinfo before validation.
        // Never Debug the URL/username, even though accepted safe views reject it.
        f.debug_struct("ProxyEndpoint")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("url", &"[REDACTED ENDPOINT]")
            .field("authentication_configured", &self.password.is_some())
            .field("password_reference", &self.password)
            .field("bypass_hosts", &self.bypass_hosts)
            .finish()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum NetworkScope {
    Provider(String),
    Account(String),
    Connector(String),
    Mcp(String),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkOverride {
    pub scope: NetworkScope,
    pub binding: EgressBinding,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkConfiguration {
    pub default_egress: EgressBinding,
    pub proxies: Vec<ProxyEndpoint>,
    pub overrides: Vec<NetworkOverride>,
}
impl Default for NetworkConfiguration {
    fn default() -> Self {
        Self {
            default_egress: EgressBinding::Inherit,
            proxies: vec![],
            overrides: vec![],
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkSettingsView {
    /// Zero means not configured: existing ambient transport remains untouched.
    pub revision: i64,
    pub configuration: NetworkConfiguration,
    pub applicability: Vec<NetworkApplicability>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkSupport {
    AvailableAtApplicationSeam,
    Unsupported,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkApplicability {
    pub transport: String,
    pub support: NetworkSupport,
    pub reason: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveNetworkSettingsRequest {
    pub expected_revision: i64,
    pub configuration: NetworkConfiguration,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkCheck {
    pub revision: i64,
    pub valid: bool,
    /// Structural validation only: never "connected" or an external probe.
    pub explanation: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserAgentSettings {
    pub default: Option<String>,
    pub providers: std::collections::BTreeMap<String, String>,
    pub accounts: std::collections::BTreeMap<String, AccountUserAgent>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountUserAgent {
    pub provider_id: String,
    pub value: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserAgentView {
    pub revision: i64,
    pub settings: UserAgentSettings,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveUserAgentSettings {
    pub expected_revision: i64,
    pub settings: UserAgentSettings,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_prevalidation_proxy_debug_does_not_print_embedded_credentials() {
        let proxy = ProxyEndpoint {
            id: "p".into(),
            label: "Proxy".into(),
            url: "https://user:embedded-secret@proxy.example".into(),
            username: Some("private-username".into()),
            password: None,
            bypass_hosts: vec![],
        };
        let debug = format!("{proxy:?}");
        assert!(!debug.contains("embedded-secret"));
        assert!(!debug.contains("private-username"));
        assert!(debug.contains("REDACTED ENDPOINT"));
    }
    #[test]
    fn public_network_intent_rejects_tls_downgrade_and_caller_grants() {
        let base = serde_json::json!({"expected_revision":0,"configuration":{"default_egress":{"kind":"inherit"},"proxies":[],"overrides":[]}});
        assert!(serde_json::from_value::<SaveNetworkSettingsRequest>(base.clone()).is_ok());
        let mut tls = base.clone();
        tls["configuration"]["disable_tls"] = serde_json::json!(true);
        assert!(serde_json::from_value::<SaveNetworkSettingsRequest>(tls).is_err());
        let mut grants = base;
        grants["principal_id"] = serde_json::json!("forged");
        assert!(serde_json::from_value::<SaveNetworkSettingsRequest>(grants).is_err());
    }
}
