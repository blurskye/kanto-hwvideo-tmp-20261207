use super::*;
use crate::providers::accounts::OAuthFlow;
use crate::providers::metadata::{
    AuthType, MethodSupport, ModelCatalog, UNKNOWN_PROVIDER_LOGO_SVG,
};

/// Ids merged into a company or removed. They must not resolve: no aliases.
const REMOVED_IDS: &[&str] = &[
    "openai_codex",
    "gemini_subscription",
    "google_vertex",
    "antigravity_subscription",
    "xai_subscription",
    "qwen_subscription",
    "qwen_token_plan",
    "qwen_token_plan_cn",
    "alibaba_coding_plan",
    "xiaomi_token_plan_ams",
    "xiaomi_token_plan_cn",
    "xiaomi_token_plan_sgp",
    "zai_coding",
    "zai_coding_cn",
    "moonshotai_cn",
    "kimi_coding",
    "minimax_cn",
    "copilot_acp",
];

/// Companies whose default method cannot be Official yet. GitHub's Copilot
/// terms could not be read, so its only method stays Unofficial. Remove the
/// entry once the terms are checked.
const UNVERIFIED_DEFAULT: &[&str] = &["github_copilot"];

fn assert_safe_provider_svg(label: &str, svg: &str) {
    let svg = svg.trim();
    let lower = svg.to_ascii_lowercase();
    assert!(svg.starts_with("<svg"), "{label} has no SVG root");
    assert!(svg.ends_with("</svg>"), "{label} has no closing SVG root");
    assert!(svg.contains("currentColor"), "{label} is not themeable");

    let view_box = svg
        .split_once("viewBox=\"")
        .and_then(|(_, value)| value.split_once('"'))
        .map(|(value, _)| value)
        .unwrap_or_else(|| panic!("{label} has no viewBox"));
    let values = view_box
        .split_ascii_whitespace()
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|_| panic!("{label} has an invalid viewBox"));
    assert_eq!(values.len(), 4, "{label} has an invalid viewBox");
    assert!(
        values[2] > 0.0 && values[3] > 0.0,
        "{label} has an empty viewBox"
    );

    for forbidden in ["<script", "<text", "<foreignobject", "href=", "url("] {
        assert!(!lower.contains(forbidden), "{label} contains {forbidden}");
    }
    for tag in lower
        .split('<')
        .skip(1)
        .filter_map(|value| value.split_once('>').map(|v| v.0))
    {
        for attribute in tag.split_ascii_whitespace().skip(1) {
            let name = attribute.split('=').next().unwrap_or_default();
            assert!(!name.starts_with("on"), "{label} contains an event handler");
        }
    }
}

#[test]
fn removed_provider_ids_do_not_resolve() {
    for id in REMOVED_IDS {
        assert!(find_provider(id).is_none(), "{id} must not resolve");
    }
    assert_eq!(
        all_providers()
            .iter()
            .filter(|provider| provider.id == "github_copilot")
            .count(),
        1
    );
}

#[test]
fn default_method_is_official_except_documented_exceptions() {
    for provider in PROVIDERS {
        let default = provider.default_method();
        if UNVERIFIED_DEFAULT.contains(&provider.id) {
            assert!(!default.is_official(), "{} exception is stale", provider.id);
        } else {
            assert!(
                default.is_official(),
                "{} default method must be Official",
                provider.id
            );
        }
    }
}

#[test]
fn method_ids_are_unique_and_unofficial_methods_warn() {
    for provider in PROVIDERS {
        let mut ids = std::collections::BTreeSet::new();
        for method in provider.methods {
            assert!(
                ids.insert(method.id),
                "{} repeats {}",
                provider.id,
                method.id
            );
            if let MethodSupport::Unofficial { warning } = method.support {
                assert!(
                    !warning.trim().is_empty(),
                    "{}/{} needs a warning",
                    provider.id,
                    method.id
                );
            }
        }
    }
}

#[test]
fn every_provider_owns_a_safe_themeable_logo() {
    let providers = PROVIDERS;
    assert_eq!(providers.len(), 40);
    let mut ids = std::collections::BTreeSet::new();

    for provider in providers {
        assert!(
            ids.insert(provider.id),
            "duplicate provider id {}",
            provider.id
        );
        assert_safe_provider_svg(provider.id, provider.logo_svg);
        let root = provider.logo_svg.split_once('>').unwrap().0;
        if provider.id == "custom" {
            assert!(root.contains("fill=\"none\""));
            assert!(provider.logo_svg.contains("stroke=\"currentColor\""));
            assert_eq!(provider.logo_svg, include_str!("../assets/custom.svg"));
        } else {
            assert!(
                root.contains("fill=\"currentColor\""),
                "{} must use the filled provider-mark CSS path",
                provider.id
            );
        }
    }

    assert_safe_provider_svg("unknown provider fallback", UNKNOWN_PROVIDER_LOGO_SVG);
    assert!(UNKNOWN_PROVIDER_LOGO_SVG
        .split_once('>')
        .unwrap()
        .0
        .contains("fill=\"none\""));
}

#[test]
fn commonly_confused_provider_logos_remain_distinct() {
    for (left, right) in [
        ("openai", "opencode-free"),
        ("google", "alibaba"),
        ("zai", "moonshotai"),
        ("gmi", "radius"),
    ] {
        assert_ne!(
            find_provider(left).unwrap().logo_svg,
            find_provider(right).unwrap().logo_svg,
            "{left} and {right} must not share a mark"
        );
    }
}

#[test]
fn provider_specs_only_describe_remote_catalog_sources() {
    assert!(PROVIDERS.len() > 35);
    for provider in PROVIDERS {
        for method in provider.methods {
            let catalogs = std::iter::once(method.catalog)
                .filter(|_| method.regions.is_empty())
                .chain(method.regions.iter().map(|region| region.catalog));
            for catalog in catalogs {
                match catalog {
                    ModelCatalog::OpenAi {
                        models_endpoint, ..
                    }
                    | ModelCatalog::OpenAiIdSuffix {
                        models_endpoint, ..
                    }
                    | ModelCatalog::Google { models_endpoint } => {
                        assert!(models_endpoint.starts_with("https://"));
                    }
                    ModelCatalog::Routed {
                        models_endpoint, ..
                    } => {
                        assert!(models_endpoint.starts_with("https://"));
                    }
                    ModelCatalog::Adapter => {}
                }
            }
        }
    }
}

#[test]
fn registers_zen_and_go_as_distinct_remote_catalogs() {
    let zen = find_provider("opencode-zen").expect("Zen adapter");
    let go = find_provider("opencode-go").expect("Go adapter");
    assert_ne!(zen.id, go.id);
    assert_ne!(zen.default_method().catalog, go.default_method().catalog);
}

#[test]
fn regions_pick_their_own_catalog() {
    let token = find_provider("xiaomi")
        .unwrap()
        .method("token_plan")
        .unwrap();
    assert!(
        token.catalog_for("").is_none(),
        "a regional method needs a region"
    );
    assert!(token.catalog_for("missing").is_none());
    assert!(matches!(
        token.catalog_for("cn"),
        Some(ModelCatalog::OpenAi { models_endpoint, .. })
            if models_endpoint == "https://token-plan-cn.xiaomimimo.com/v1/models"
    ));
    let openai = find_provider("openai").unwrap().default_method();
    assert!(openai.catalog_for("").is_some());
    assert!(
        openai.catalog_for("cn").is_none(),
        "a single-region method has no region ids"
    );
}

#[test]
fn sign_in_methods_declare_their_flows() {
    for provider in PROVIDERS {
        for method in provider.methods {
            if matches!(method.auth, AuthType::OAuth { .. }) {
                assert!(
                    !method.auth.oauth_flows().is_empty(),
                    "{}/{}",
                    provider.id,
                    method.id
                );
            }
        }
    }
    let codex = find_provider("openai")
        .unwrap()
        .method("codex_signin")
        .unwrap();
    assert!(codex.auth.supports_oauth_flow(OAuthFlow::Browser));
    assert!(codex.auth.supports_oauth_flow(OAuthFlow::DeviceCode));
}

/// No built-in provider is exempt from storing a credential. Claude signs in
/// through Kanto for every connection method. Flipping an entry to false is a
/// product decision: it must be deliberate, and the api-side consistency test
/// then proves the adapter agrees.
#[test]
fn every_provider_stores_a_sign_in() {
    let exempt: Vec<&str> = PROVIDERS
        .iter()
        .filter(|provider| !provider.requires_credential)
        .map(|provider| provider.id)
        .collect();
    assert!(
        exempt.is_empty(),
        "{exempt:?} signs in without a stored credential"
    );
}

#[test]
fn registry_lookup_returns_the_same_static_entry() {
    for provider in PROVIDERS {
        let found = find_provider(provider.id).expect("registered provider must be found");
        assert!(
            std::ptr::eq(found, *provider),
            "{} lookup diverged",
            provider.id
        );
    }
    assert!(find_provider("missing-provider").is_none());
    assert_eq!(default_provider().id, "opencode-zen");
}

#[test]
fn companies_list_their_methods_in_order() {
    let ids = |id: &str| -> Vec<&'static str> {
        find_provider(id)
            .unwrap()
            .methods
            .iter()
            .map(|method| method.id)
            .collect()
    };
    assert_eq!(
        ids("google"),
        ["api_key", "vertex", "gemini_signin", "antigravity_signin"]
    );
    assert_eq!(ids("openai"), ["api_key", "codex_signin"]);
    assert_eq!(
        ids("alibaba"),
        ["api_key", "coding_plan", "qwen_signin", "token_plan"]
    );
    assert_eq!(ids("xiaomi"), ["api_key", "token_plan"]);
    assert!(find_provider("google").unwrap().method("").is_some());
    assert!(find_provider("google").unwrap().method("unknown").is_none());
}
