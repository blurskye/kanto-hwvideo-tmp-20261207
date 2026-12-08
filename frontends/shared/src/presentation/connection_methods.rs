//! How a company's connection methods read and behave when a frontend adds or reconnects an
//! account: which methods to list, which need a region, which are Unofficial and must be confirmed
//! once, and how an account names its method. The CLI, web and desktop all use these.

use kanto_contracts::providers::accounts::ProviderAccountView;
use kanto_contracts::providers::inventory::{all_providers, find_provider};
use kanto_contracts::providers::metadata::{
    AuthType, ConnectionMethod, MethodSupport, Provider, Region,
};

/// What a connection method asks the person for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodKind {
    /// Paste a key.
    Key,
    /// Sign in through the browser or a device code.
    SignIn,
}

/// The companies a person can connect from an app, Claude first. At least one of their methods
/// must be supported; it need not be the default.
pub fn connectable_providers() -> Vec<&'static Provider> {
    let mut providers = all_providers();
    providers.retain(|provider| !provider.methods.is_empty());
    providers.sort_by_key(|provider| provider.id != "claude");
    providers
}

/// The methods the apps can collect.
pub fn supported_methods(provider: &Provider) -> impl Iterator<Item = &'static ConnectionMethod> {
    provider.methods.iter()
}

/// Every connection method of a company, the default first. Empty for an unknown company.
pub fn methods(provider: &str) -> &'static [ConnectionMethod] {
    find_provider(provider).map_or(&[], |provider| provider.methods)
}

/// Whether the person has a real choice of method. A company with one method skips the step.
pub fn offers_method_choice(provider: &str) -> bool {
    methods(provider).len() > 1
}

/// The method with this id, or the default one when the id is empty.
pub fn find_method(provider: &str, method: &str) -> Option<&'static ConnectionMethod> {
    find_provider(provider).and_then(|provider| provider.method(method))
}

/// What this method asks the person for.
pub fn method_kind(method: &ConnectionMethod) -> MethodKind {
    match method.auth {
        AuthType::ApiKey { .. } => MethodKind::Key,
        AuthType::OAuth { .. } => MethodKind::SignIn,
    }
}

/// The tag a method row shows.
pub fn support_tag(method: &ConnectionMethod) -> &'static str {
    if method.is_official() {
        "Official"
    } else {
        "Unofficial"
    }
}

/// The warning an Unofficial method shows before it is used. `None` for an Official one.
pub fn unofficial_warning(provider: &str, method: &str) -> Option<&'static str> {
    find_method(provider, method).and_then(|found| match found.support {
        MethodSupport::Unofficial { warning } => Some(warning),
        MethodSupport::Official => None,
    })
}

/// The regions to ask about: only when the method has several.
pub fn region_choices(method: &ConnectionMethod) -> &'static [Region] {
    if method.regions.len() > 1 {
        method.regions
    } else {
        &[]
    }
}

/// The region a new connection starts with: the first one, or empty when the method has none.
pub fn default_region(method: &ConnectionMethod) -> &'static str {
    method.regions.first().map_or("", |region| region.id)
}

/// A method's name, with its region when the method offers several.
pub fn connection_label(method: &ConnectionMethod, region: &str) -> String {
    match method.region(region) {
        Some(found) if method.regions.len() > 1 => format!("{} · {}", method.label, found.label),
        _ => method.label.to_owned(),
    }
}

/// The company name, then the connection method when the company has several, e.g.
/// "Claude · Agent SDK". An empty method means the default one.
pub fn provider_connection_label(provider_id: &str, method: &str, region: &str) -> String {
    let Some(provider) = find_provider(provider_id) else {
        return "Unknown provider".to_owned();
    };
    match provider.method(method) {
        Some(found) if provider.methods.len() > 1 || found.regions.len() > 1 => {
            format!("{} · {}", provider.label, connection_label(found, region))
        }
        _ => provider.label.to_owned(),
    }
}

/// The method and region an account was saved with. Reconnecting uses these, never the company's
/// default.
pub fn stored_connection(account: &ProviderAccountView) -> (&str, &str) {
    (&account.method, &account.region)
}

/// The Unofficial methods the person has already confirmed. Each is asked about once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfirmedMethods(Vec<(String, String)>);

impl ConfirmedMethods {
    /// The warning to show before this method may be used, or `None` when it is Official or was
    /// already confirmed.
    pub fn needs_confirm(&self, provider: &str, method: &str) -> Option<&'static str> {
        let id = find_method(provider, method)?.id;
        let warning = unofficial_warning(provider, id)?;
        let seen = self
            .0
            .iter()
            .any(|(done_provider, done)| done_provider == provider && done == id);
        (!seen).then_some(warning)
    }

    /// Records that the person accepted this method.
    pub fn confirm(&mut self, provider: &str, method: &str) {
        let Some(found) = find_method(provider, method) else {
            return;
        };
        if self.needs_confirm(provider, found.id).is_some() {
            self.0.push((provider.to_owned(), found.id.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(provider: &str) -> Vec<&'static str> {
        methods(provider).iter().map(|method| method.id).collect()
    }

    #[test]
    fn a_company_lists_its_methods_with_the_official_default_first() {
        assert_eq!(
            ids("claude"),
            ["claude_code", "agent_sdk", "direct", "api_key"]
        );
        assert_eq!(
            ids("google"),
            ["api_key", "vertex", "gemini_signin", "antigravity_signin"]
        );
        assert!(methods("claude")[0].is_official());
        assert_eq!(support_tag(&methods("claude")[2]), "Unofficial");
        assert_eq!(support_tag(&methods("claude")[3]), "Official");
        assert!(methods("unlisted").is_empty());
    }

    #[test]
    fn claude_comes_first_among_the_companies_to_connect() {
        let providers = connectable_providers();
        assert_eq!(providers[0].id, "claude");
        assert_eq!(
            providers.iter().filter(|p| p.id == "claude").count(),
            1,
            "Claude is listed once"
        );
        for id in ["google", "openai", "github_copilot", "deepseek"] {
            assert!(providers.iter().any(|p| p.id == id), "{id} is listed");
        }
    }

    #[test]
    fn a_company_with_one_method_skips_the_method_step() {
        assert!(offers_method_choice("claude"));
        assert!(offers_method_choice("google"));
        assert!(!offers_method_choice("github_copilot"));
        assert!(!offers_method_choice("deepseek"));
        assert!(!offers_method_choice("unlisted"));
    }

    #[test]
    fn a_method_with_several_regions_asks_for_one() {
        let zai = find_method("zai", "coding_plan").unwrap();
        assert!(region_choices(zai).len() > 1);
        assert_eq!(default_region(zai), zai.regions[0].id);
        let claude = find_method("claude", "agent_sdk").unwrap();
        assert!(region_choices(claude).is_empty());
        assert_eq!(default_region(claude), "");
        assert_eq!(method_kind(claude), MethodKind::SignIn);
        assert_eq!(
            method_kind(find_method("claude", "api_key").unwrap()),
            MethodKind::Key
        );
    }

    #[test]
    fn an_unofficial_method_needs_one_confirm() {
        let mut confirmed = ConfirmedMethods::default();
        assert!(confirmed.needs_confirm("claude", "claude_code").is_none());
        assert!(confirmed.needs_confirm("claude", "api_key").is_none());
        assert!(!confirmed
            .needs_confirm("claude", "direct")
            .unwrap()
            .is_empty());
        confirmed.confirm("claude", "direct");
        assert!(confirmed.needs_confirm("claude", "direct").is_none());
        // Another Unofficial method still asks.
        assert!(confirmed.needs_confirm("google", "gemini_signin").is_some());
        // So does a company whose only method is Unofficial.
        assert!(confirmed.needs_confirm("github_copilot", "").is_some());
    }

    #[test]
    fn an_account_names_its_method_under_the_company() {
        let sdk = find_method("claude", "agent_sdk").unwrap();
        assert_eq!(
            provider_connection_label("claude", "agent_sdk", ""),
            format!("Claude · {}", sdk.label)
        );
        // An empty method is the default one.
        assert_eq!(
            provider_connection_label("claude", "", ""),
            format!("Claude · {}", methods("claude")[0].label)
        );
        assert_eq!(
            provider_connection_label("deepseek", "api_key", ""),
            find_provider("deepseek").unwrap().label
        );
        assert_eq!(
            provider_connection_label("unlisted", "", ""),
            "Unknown provider"
        );
        let zai = find_method("zai", "coding_plan").unwrap();
        assert!(
            provider_connection_label("zai", "coding_plan", zai.regions[1].id)
                .ends_with(&format!("{} · {}", zai.label, zai.regions[1].label))
        );
    }

    #[test]
    fn a_reconnect_keeps_the_stored_method_and_region() {
        let account = ProviderAccountView {
            region: "cn".into(),
            connection_message: None,
            method: "agent_sdk".into(),
            revision: Some(1),
            operation_id: None,
            claim_required: false,
            id: "a".into(),
            provider_id: "claude".into(),
            label: "Work".into(),
            enabled: true,
            credential_present: true,
            signed_in_as: None,
            plan: None,
        };
        assert_eq!(stored_connection(&account), ("agent_sdk", "cn"));
    }
}
