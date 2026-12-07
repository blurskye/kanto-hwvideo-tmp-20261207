//! One Claude family; connection methods select real transports, never aliases.
pub(super) use super::*;
pub mod agent_sdk;
pub mod api_key;
pub mod claude_code;
mod codec;
pub mod direct;
mod oauth;
pub(crate) use oauth::{access_token, AccessToken, LAUNCH_MARGIN_SECONDS};

static ADAPTERS: [&'static dyn ProviderAdapter; 4] = [
    &claude_code::ADAPTER,
    &agent_sdk::ADAPTER,
    &direct::ADAPTER,
    &api_key::ADAPTER,
];
pub(crate) fn adapters() -> &'static [&'static dyn ProviderAdapter] {
    &ADAPTERS
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dispatches_each_method_without_old_provider_ids() {
        for method in ["claude_code", "agent_sdk", "direct", "api_key"] {
            let adapter = super::super::find_adapter("claude", method).unwrap();
            assert_eq!(adapter.connection_method(), method);
            assert_eq!(
                adapter.session_provider().is_some(),
                matches!(method, "claude_code" | "agent_sdk")
            );
            // Every Claude method signs in: subscription methods through Kanto's own sign-in.
            assert!(
                adapter.requires_credential(),
                "{method} needs a stored sign-in"
            );
        }
        assert!(super::super::find_adapter("claude", "unknown").is_none());
        for id in ["anthropic", "anthropic_subscription", "claude_agent_sdk"] {
            assert!(super::super::find_adapter(id, "").is_none());
        }
    }
}
