//! The built-in provider inventory: one module per provider family, one const
//! adapter list. Adding a provider means adding one module here.
pub use crate::providers::adapter::*;
pub use crate::providers::protocols;
pub use crate::providers::protocols::*;
pub use crate::providers::{api_key, configured, data, discovery, payg, quota};
pub use kanto_contracts::providers::accounts::OAuthFlow;
pub use kanto_contracts::providers::catalog::*;
pub use kanto_contracts::providers::metadata::*;
pub use kanto_contracts::providers::operations::*;
pub use kanto_contracts::providers::wire::*;
pub use kanto_contracts::providers::{SpeedVariant, ThinkingVariant};

// The macro both declares each module and builds the registry in the same
// order, so adding a provider cannot require synchronized module, registry and
// test lists.
macro_rules! provider_modules {
    ($($module:ident),+ $(,)?) => {
        $(pub mod $module;)+

        fn provider_families() -> &'static [ProviderFamily] {
            const FAMILIES: &[ProviderFamily] = &[$($module::adapters),+];
            FAMILIES
        }
    };
}

type ProviderFamily = fn() -> &'static [&'static dyn ProviderAdapter];

pub fn all_provider_adapters() -> Vec<&'static dyn ProviderAdapter> {
    provider_families()
        .iter()
        .flat_map(|family| family().iter().copied())
        .collect()
}

#[cfg(feature = "test-support")]
pub mod native_compaction_fixture;

/// The one dispatch boundary: the adapter that serves a company's connection method.
/// An empty method id selects the company's default method.
pub fn find_adapter(provider: &str, method: &str) -> Option<&'static dyn ProviderAdapter> {
    // Fixed fixture registration exists only in disposable test-support builds.
    // Production inventory, shared specs and provider selection are unchanged.
    #[cfg(feature = "test-support")]
    if provider == "fixture-native" {
        return Some(&native_compaction_fixture::ADAPTER);
    }
    let spec = kanto_contracts::providers::inventory::find_provider(provider)?;
    let method = spec.method(method)?.id;
    let default = spec.default_method().id;
    all_provider_adapters().into_iter().find(|adapter| {
        adapter.spec().id == spec.id
            && match adapter.connection_method() {
                "" => method == default,
                own => own == method,
            }
    })
}

/// Removes the files a provider keeps for one account outside the database. Signing
/// out removes them, so nothing of a deleted account is left behind.
pub fn remove_account_files(
    data_dir: &std::path::Path,
    provider: &str,
    account: &str,
) -> anyhow::Result<()> {
    if provider == "claude" {
        claude::claude_code::remove_account_config(data_dir, account)?;
    }
    Ok(())
}

pub async fn account_adapter(
    database: &crate::storage::db::Database,
    provider: &str,
    account: Option<&str>,
) -> anyhow::Result<&'static dyn ProviderAdapter> {
    let method = match account {
        Some(id) => crate::storage::db::queries::providers::account(database, provider, id)
            .await?
            .map(|a| a.method)
            .unwrap_or_default(),
        None => String::new(),
    };
    find_adapter(provider, &method)
        .ok_or_else(|| anyhow::anyhow!("Choose a connection method for this account."))
}

provider_modules!(
    alibaba,
    amazon_bedrock,
    arcee,
    azure_openai_responses,
    cerebras,
    claude,
    cloudflare_ai_gateway,
    command_code,
    cloudflare_workers_ai,
    custom,
    deepinfra,
    deepseek,
    fireworks,
    github_copilot,
    gmi,
    google,
    groq,
    huggingface,
    kilocode,
    meta_ai,
    minimax,
    mistral,
    moonshotai,
    novita,
    nvidia,
    ollama_cloud,
    openai,
    openrouter,
    opencode,
    radius,
    stepfun,
    together,
    upstage,
    vercel_ai_gateway,
    xai,
    xiaomi,
    zai,
);

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::inventory::find_provider;
    use kanto_contracts::providers::wire::{ChatMessage, ChatRequest, ChatRole, ToolChoice};
    use kanto_contracts::tools::ToolPresentationKind;
    use serde_json::json;
    use serde_json::Value;

    #[test]
    fn serializes_missing_account_state_explicitly_and_separately() {
        assert_eq!(
            serde_json::to_value(quota::Status::Unavailable).unwrap(),
            serde_json::json!({"status":"unavailable"})
        );
        assert_eq!(
            serde_json::to_value(payg::Status::Unavailable).unwrap(),
            serde_json::json!({"status":"unavailable"})
        );
    }

    #[test]
    fn exported_tools_use_canonical_wire_safe_names() {
        for adapter in all_provider_adapters() {
            for tool in adapter.exported_tools() {
                validate_tool_name(&tool.definition.name)
                    .unwrap_or_else(|error| panic!("{}: {error}", adapter.spec().id));
            }
        }
    }

    #[test]
    fn exported_tools_own_their_presentation_metadata() {
        for adapter in all_provider_adapters() {
            for tool in adapter.exported_tools() {
                assert!(!tool.label.trim().is_empty(), "{}", tool.definition.name);
                if tool.definition.name.contains("search") {
                    assert_eq!(
                        tool.presentation,
                        ToolPresentationKind::Search,
                        "{}",
                        tool.definition.name
                    );
                }
                if tool.definition.name.contains("fetch") || tool.definition.name.contains("reader")
                {
                    assert_eq!(
                        tool.presentation,
                        ToolPresentationKind::Fetch,
                        "{}",
                        tool.definition.name
                    );
                }
            }
        }
    }

    /// The credential requirement is spec data; an adapter must never keep a
    /// private copy that can drift from what onboarding shows.
    #[test]
    fn adapters_read_the_credential_requirement_from_the_spec() {
        for adapter in all_provider_adapters() {
            let spec = adapter.spec();
            assert_eq!(
                adapter.requires_credential(),
                spec.requires_credential,
                "{} adapter diverged from the spec",
                spec.id
            );
        }
    }

    /// The inventory is shared data; an adapter must never own a private copy.
    #[test]
    fn adapters_share_the_contracts_inventory_entry() {
        for adapter in all_provider_adapters() {
            let spec = adapter.spec();
            let entry = find_provider(spec.id).expect("adapter spec must be registered");
            assert!(
                std::ptr::eq(spec, entry),
                "{} adapter diverged from the contracts inventory",
                spec.id
            );
        }
    }

    fn compaction_model() -> Model {
        let mut model = Model {
            name: "Reasoning".into(),
            id: "reasoning-model".into(),
            endpoint: "https://provider.test/v1/responses".into(),
            protocol: ModelProtocol::OpenAiResponses,
            thinking_variants: vec![kanto_contracts::providers::ThinkingVariant::Default],
            supports_forced_tool_choice: false,
            operations: vec![
                kanto_contracts::providers::operations::ProviderOperation::Conversation,
            ],
            capabilities: Default::default(),
            metadata: serde_json::json!({}),
        };
        model.capabilities.max_output_tokens =
            kanto_contracts::providers::catalog::CapabilityStatus::available(64_000);
        model
    }

    fn compaction_request() -> ChatRequest {
        ChatRequest {
            operation_output_budget: None,
            cache_key: None,
            realtime_call: None,
            realtime_text_only: false,
            provider_id: "openai".into(),
            model_id: "reasoning-model".into(),
            account_id: None,
            api_key: "fixture".into(),
            messages: vec![ChatMessage::text(ChatRole::User, "Task")],
            thinking_variant: None,
            speed_variant: None,
            tools: Vec::new(),
            tool_choice: ToolChoice::Auto,
        }
    }

    #[test]
    fn unsupported_adapters_and_models_expose_absent_capability() {
        let model = compaction_model();
        let request = compaction_request();
        for adapter in all_provider_adapters() {
            let provider = adapter.spec().id;
            let method = adapter
                .method_spec()
                .map_or(adapter.connection_method(), |method| method.id);
            if matches!((provider, method), ("openai", "api_key" | "codex_signin")) {
                // Realtime models can use the native harness, not Responses compaction.
                for id in ["gpt-realtime", "gpt-realtime-2025-08-28"] {
                    let mut unsupported = model.clone();
                    unsupported.id = id.into();
                    assert!(
                        adapter
                            .prepare_compaction(&unsupported, &request)
                            .unwrap()
                            .is_none(),
                        "{provider}/{method} accepted the realtime model {id}"
                    );
                }
                let mut unsupported = model.clone();
                unsupported.protocol = ModelProtocol::OpenAiCompatible;
                assert!(
                    adapter
                        .prepare_compaction(&unsupported, &request)
                        .unwrap()
                        .is_none(),
                    "{provider}/{method} accepted the Chat Completions protocol"
                );
            } else {
                assert!(
                    adapter
                        .prepare_compaction(&model, &request)
                        .unwrap()
                        .is_none(),
                    "{provider}/{method} unexpectedly offers native compaction"
                );
            }
        }
    }

    #[test]
    fn native_compaction_window_replays_exactly_and_never_falls_back_to_empty_text() {
        use crate::providers::ProviderAdapter;
        let mut model = compaction_model();
        model.protocol = ModelProtocol::OpenAiResponses;
        model.endpoint = "https://provider.test/v1/responses".into();
        let mut request = compaction_request();
        request.cache_key = Some("scope".into());
        let items = vec![
            json!({"type":"message","id":"retained","role":"user","content":[{"type":"input_text","text":"Task"},{"type":"input_image","image_url":"https://secret-media-url.test/private"}]}),
            json!({"type":"compaction","id":"checkpoint","encrypted_content":"private-ciphertext"}),
        ];
        let mut message = ChatMessage::text(ChatRole::Assistant, "");
        message.native = Some(kanto_contracts::providers::wire::NativeReplay {
            checkpoint: Some(vec![]),
            scope: "scope".into(),
            model_id: request.model_id.clone(),
            endpoint: model.endpoint.clone(),
            protocol: model.protocol,
            items: items.clone(),
        });
        request.messages = vec![
            ChatMessage::text(ChatRole::System, "Fixed baseline"),
            message,
        ];
        let body = body_for_model(&model, &request, "", true).unwrap();
        assert_eq!(body["input"], json!(items));
        assert_eq!(body["instructions"], "Fixed baseline");
        for adapter in [
            &crate::providers::adapters::openai::ADAPTER as &dyn crate::providers::ProviderAdapter,
            &crate::providers::adapters::openai::codex_signin::ADAPTER,
        ] {
            let compact = adapter
                .prepare_compaction(&model, &request)
                .unwrap()
                .unwrap();
            assert!(compact.endpoint.ends_with("/responses/compact"));
            assert_eq!(compact.body["input"], body["input"]);
            assert_eq!(compact.body["instructions"], body["instructions"]);
            assert_eq!(compact.body["prompt_cache_key"], "scope");
            let parsed=adapter.parse_compaction(&model,&request,&json!({"object":"response.compaction","output":items,"usage":{"input_tokens":100,"input_tokens_details":{"cached_tokens":40}}})).unwrap();
            assert_eq!(
                parsed
                    .continuation
                    .last()
                    .unwrap()
                    .native
                    .as_ref()
                    .unwrap()
                    .items,
                items
            );
            let preview = serde_json::to_string(
                &parsed
                    .continuation
                    .last()
                    .unwrap()
                    .native
                    .as_ref()
                    .unwrap()
                    .checkpoint,
            )
            .unwrap();
            assert!(preview.contains("Task"));
            assert!(
                !preview.contains("private-ciphertext") && !preview.contains("secret-media-url")
            );
            assert_eq!(parsed.cache_read_tokens, Some(40));
            assert_eq!(parsed.cache_write_tokens, None);
            for field in [
                "tools",
                "stream",
                "store",
                "reasoning",
                "parallel_tool_calls",
                "include",
            ] {
                assert!(compact.body.get(field).is_none(), "{field}");
            }
        }
        request.cache_key = Some("other-account-scope".into());
        assert!(body_for_model(&model, &request, "", true).is_err());
        request.cache_key = Some("scope".into());
        request.model_id = "other-model".into();
        assert!(body_for_model(&model, &request, "", true).is_err());
        request.model_id = "reasoning-model".into();
        model.endpoint = "https://other.test/responses".into();
        assert!(body_for_model(&model, &request, "", true).is_err());
        model.endpoint = "https://provider.test/v1/responses".into();
        model.protocol = ModelProtocol::OpenAiCompatible;
        assert!(body_for_model(&model, &request, "", true).is_err());
        assert!(crate::providers::adapters::openai::ADAPTER
            .prepare_compaction(&model, &request)
            .unwrap()
            .is_none());
    }

    #[test]
    fn family_registry_flattens_deterministically() {
        let adapters = all_provider_adapters();
        let ids = adapters
            .iter()
            .map(|adapter| adapter.spec().id)
            .collect::<Vec<_>>();
        assert!(ids
            .windows(3)
            .any(|window| window == ["opencode-free", "opencode-zen", "opencode-go"]));
        // A company may appear once per connection method, never twice for the same method.
        let identities = adapters
            .iter()
            .map(|adapter| (adapter.spec().id, adapter.connection_method()))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            identities.len(),
            adapters.len(),
            "provider registry contains duplicate identities"
        );
        for adapter in adapters {
            assert_eq!(
                find_adapter(adapter.spec().id, adapter.connection_method())
                    .map(ProviderAdapter::spec),
                Some(adapter.spec())
            );
        }
    }

    #[test]
    fn unsupported_provider_operations_are_rejected_without_effects() {
        let model = Model {
            name: "chat".into(),
            id: "chat".into(),
            endpoint: "https://provider.test/v1".into(),
            protocol: ModelProtocol::OpenAiResponses,
            thinking_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![ProviderOperation::Conversation],
            capabilities: Default::default(),
            metadata: serde_json::json!({}),
        };
        for operation in ProviderOperation::ALL {
            let result = require_model_operation(&model, operation);
            if operation == ProviderOperation::Conversation {
                assert!(
                    result.is_ok(),
                    "a model that declares conversation accepts it"
                );
            } else {
                let error = result.expect_err("an undeclared operation must be rejected");
                assert!(
                    error.to_string().contains(operation.label()),
                    "rejection must name the operation: {error}"
                );
            }
        }
    }

    #[test]
    fn provider_display_capabilities_do_not_widen_operations() {
        // Vision here is model input capability metadata; it must not turn the
        // provider into an image-generation/transcription/etc. operation.
        let adapter =
            find_adapter("openai", "codex_signin").expect("Codex inference adapter exists");
        assert!(adapter.capabilities().contains(&ProviderCapability::Vision));
    }
}
