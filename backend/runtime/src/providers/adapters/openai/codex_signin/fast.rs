//! Speed as an advertised Codex service tier, never a separate model slug.
//! Protocol reference: openai/codex rust-v0.153.4, protocol/src/{openai_models,
//! config_types}.rs: Fast maps to `priority`; reasoning is independent.
use super::Model;
use crate::providers::{
    CapabilityStatus, ModelCapabilities, SpeedCapabilities, SpeedVariant, SpeedWireFormat,
};
use serde_json::Value;

pub(super) const NOTICE: &str = "Fast mode uses more allowance. Acceleration is not guaranteed.";

fn supported(metadata: &Value) -> bool {
    metadata
        .get("service_tiers")
        .and_then(Value::as_array)
        .is_some_and(|tiers| {
            tiers
                .iter()
                .any(|tier| tier.get("id").and_then(Value::as_str) == Some("priority"))
        })
}

/// Advertise the speed dimension on the base model. No `-fast` alias is minted:
/// speed is a per-model configuration the adapter declares here.
pub(super) fn capabilities(metadata: &Value, capabilities: &mut ModelCapabilities) {
    if capabilities.speed.value().is_some() || !supported(metadata) {
        return;
    }
    capabilities.speed = CapabilityStatus::available(SpeedCapabilities {
        supported: true,
        variants: vec![SpeedVariant::Normal, SpeedVariant::Fast],
        wire_format: CapabilityStatus::available(SpeedWireFormat::OpenAiResponsesServiceTier),
        notice: Some(NOTICE.to_owned()),
    });
}

/// Encode the selected speed on the wire; fail closed when the model never
/// advertised the tier.
pub(super) fn lower(
    model: &Model,
    speed: Option<SpeedVariant>,
    body: &mut Value,
) -> anyhow::Result<()> {
    anyhow::ensure!(body.is_object(), "Invalid Codex request body");
    let supports_fast = model.capabilities.speed.value().is_some_and(|speed| {
        speed.supported
            && speed.variants.contains(&SpeedVariant::Fast)
            && matches!(
                speed.wire_format.value(),
                Some(SpeedWireFormat::OpenAiResponsesServiceTier)
            )
    });
    match speed.unwrap_or(SpeedVariant::Default).resolve() {
        SpeedVariant::Fast => {
            anyhow::ensure!(
                supports_fast,
                "Selected speed is no longer supported; refresh the catalog and choose a model explicitly"
            );
            body["service_tier"] = Value::String("priority".into());
        }
        _ => {
            // Standard is never automatically opted into a catalog default tier.
            body.as_object_mut()
                .ok_or_else(|| anyhow::anyhow!("Invalid Codex request body"))?
                .remove("service_tier");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{
        ChatMessage, ChatRequest, ChatRole, ProviderAdapter, ThinkingVariant, ToolChoice,
        ToolDefinition,
    };
    use serde_json::json;

    fn catalog() -> Vec<Model> {
        super::super::parse_models(&json!({"models":[
            {"slug":"gpt-fixture","display_name":"GPT Fixture","visibility":"list",
             "service_tiers":[{"id":"priority","name":"Fast"}],
             "supported_reasoning_levels":[{"effort":"high"}],
             "cost":{"input":2.0},"models_dev":{"cost":{"input":2.0}}},
            {"slug":"ordinary","visibility":"list"},
            {"slug":"hidden","visibility":"hide","service_tiers":[{"id":"priority"}]}
        ]}))
        .unwrap()
    }

    #[test]
    fn speed_is_advertised_per_model_without_minting_a_slug() {
        let models = catalog();
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            [
                "gpt-fixture",
                "ordinary",
                "gpt-image-2",
                "chatgpt-transcribe"
            ]
        );
        let speed = models[0].capabilities.speed.value().unwrap();
        assert!(speed.supported);
        assert_eq!(speed.variants, [SpeedVariant::Normal, SpeedVariant::Fast]);
        assert_eq!(speed.notice.as_deref(), Some(NOTICE));
        assert!(models[1].capabilities.speed.value().is_none());
        assert!(!supported(
            &json!({"service_tiers":[], "additional_speed_tiers":["fast"]})
        ));
        assert!(!supported(&json!({"service_tiers":"priority"})));
        assert!(!supported(&json!({"additional_speed_tiers":["fast"]})));
        assert!(!supported(&json!({"service_tiers":[{"id":"flex"}]})));
    }

    #[test]
    fn fast_and_standard_only_change_the_requested_service_tier() {
        let models = catalog();
        let request = ChatRequest {
            operation_output_budget: None,
            cache_key: None,
            realtime_call: None,
            realtime_text_only: false,
            provider_id: "openai".into(),
            model_id: models[0].id.clone(),
            account_id: None,
            api_key: String::new(),
            messages: vec![ChatMessage::text(ChatRole::User, "hello")],
            thinking_variant: Some(ThinkingVariant::High),
            speed_variant: Some(SpeedVariant::Normal),
            tools: vec![ToolDefinition {
                name: "inspect".into(),
                description: "Read a file".into(),
                parameters: json!({"type":"object","properties":{}}),
            }],
            tool_choice: ToolChoice::Auto,
        };
        for stream in [false, true] {
            let standard = super::super::ADAPTER
                .prepare_request(&models[0], &request, stream)
                .unwrap();
            let mut fast_request = request.clone();
            fast_request.speed_variant = Some(SpeedVariant::Fast);
            let fast = super::super::ADAPTER
                .prepare_request(&models[0], &fast_request, stream)
                .unwrap();
            assert_eq!(fast.body["model"], "gpt-fixture");
            assert_eq!(fast.body["service_tier"], "priority");
            assert_eq!(fast.body["reasoning"]["effort"], "high");
            assert_eq!(fast.body["store"], false);
            assert!(standard.body.get("service_tier").is_none());
        }
    }

    #[test]
    fn unsupported_speed_fails_closed_and_never_leaks_a_tier() {
        let models = catalog();
        let mut body = json!({"model":"gpt-fixture"});
        assert!(lower(&models[1], Some(SpeedVariant::Fast), &mut body).is_err());
        assert!(body.get("service_tier").is_none());
        let request = ChatRequest {
            operation_output_budget: None,
            cache_key: None,
            realtime_call: None,
            realtime_text_only: false,
            provider_id: "openai".into(),
            model_id: models[1].id.clone(),
            account_id: None,
            api_key: String::new(),
            messages: vec![ChatMessage::text(ChatRole::User, "hello")],
            thinking_variant: None,
            speed_variant: None,
            tools: vec![],
            tool_choice: ToolChoice::Auto,
        };
        let prepared = super::super::ADAPTER
            .prepare_request(&models[1], &request, false)
            .unwrap();
        assert!(prepared.body.get("service_tier").is_none());
        let mut standard = json!({"model":"gpt-fixture"});
        lower(&models[0], Some(SpeedVariant::Normal), &mut standard).unwrap();
        assert!(standard.get("service_tier").is_none());
    }
}
