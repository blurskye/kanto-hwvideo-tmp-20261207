//! Gemini's token budgets and discrete levels are different wire controls.
use super::*;

fn options(model: &Model) -> impl Iterator<Item = &Value> {
    model
        .metadata
        .get("reasoning_options")
        .or_else(|| model.metadata.pointer("/models_dev/reasoning_options"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn budget_option(model: &Model) -> Option<&Value> {
    options(model).find(|option| option["type"] == "budget_tokens")
}

fn budget_range(model: &Model, option: &Value) -> Option<(u32, u32)> {
    let output_cap = model
        .capabilities
        .max_output_tokens
        .value()
        .map(|limit| limit.saturating_sub(1));
    let maximum = match option.get("max") {
        None | Some(Value::Null) => output_cap?,
        Some(maximum) => maximum.as_u64()?,
    };
    let maximum = output_cap.map_or(maximum, |cap| maximum.min(cap));
    // ThinkingConfig's wire budget is a signed 32-bit integer.
    let maximum = u32::try_from(maximum)
        .ok()
        .filter(|maximum| *maximum <= i32::MAX as u32)?;
    let minimum = match option.get("min") {
        None | Some(Value::Null) => 0,
        Some(minimum) => u32::try_from(minimum.as_u64()?).ok()?,
    };
    (maximum > 0 && minimum <= maximum).then_some((minimum, maximum))
}

pub(super) fn configure_model(model: &mut Model) {
    // Only chat models reach this hook. An explicit route restriction wins.
    let tools_restricted = [&model.metadata, &model.metadata["models_dev"]]
        .into_iter()
        .any(|raw| {
            [
                raw.get("tool_call"),
                raw.pointer("/capabilities/supports/forced_tool_choice"),
                raw.pointer("/capabilities/supports/tool_choice"),
            ]
            .into_iter()
            .flatten()
            .any(|value| value.as_bool() == Some(false))
                || raw
                    .get("supported_parameters")
                    .and_then(Value::as_array)
                    .is_some_and(|parameters| {
                        !parameters
                            .iter()
                            .any(|parameter| parameter == "tool_choice")
                    })
        });
    model.supports_forced_tool_choice = !tools_restricted;
    let explicit_no = [&model.metadata, &model.metadata["models_dev"]]
        .into_iter()
        .any(|raw| {
            [
                raw.get("reasoning"),
                raw.pointer("/capabilities/supports/reasoning"),
                raw.pointer("/capabilities/supports/reasoning_effort"),
            ]
            .into_iter()
            .flatten()
            .any(|value| value.as_bool() == Some(false))
        });
    let budget = budget_option(model);
    if explicit_no || budget.is_some_and(|option| budget_range(model, option).is_none()) {
        model.capabilities.reasoning =
            super::CapabilityStatus::available(super::ReasoningCapabilities {
                supported: false,
                variants: vec![],
                wire_format: Default::default(),
            });
        model.thinking_variants = vec![ThinkingVariant::Default];
        return;
    }
    let budget = budget.is_some();
    let older = model.id.starts_with("gemini-2.5-");
    let toggle = options(model).any(|option| option["type"] == "toggle");
    let mut reasoning = model.capabilities.reasoning.value().cloned();
    if budget {
        // The generic discovery parser cannot turn a token range into efforts.
        reasoning = Some(super::ReasoningCapabilities {
            supported: true,
            variants: vec![ThinkingVariant::High, ThinkingVariant::Max],
            wire_format: Default::default(),
        });
    }
    let Some(mut reasoning) = reasoning.filter(|reasoning| reasoning.supported) else {
        return;
    };
    let wire_format = if older || budget {
        if reasoning.variants.is_empty() && older {
            reasoning.variants = vec![
                ThinkingVariant::Minimal,
                ThinkingVariant::Low,
                ThinkingVariant::Medium,
                ThinkingVariant::High,
            ];
        }
        if toggle && !reasoning.variants.contains(&ThinkingVariant::None) {
            reasoning.variants.insert(0, ThinkingVariant::None);
        }
        // Gemini 2.5 Pro cannot disable thinking, even if generic metadata says toggle.
        if model.id.starts_with("gemini-2.5-pro") {
            reasoning
                .variants
                .retain(|variant| *variant != ThinkingVariant::None);
        }
        ReasoningWireFormat::GeminiThinkingBudget
    } else {
        reasoning
            .variants
            .retain(|variant| !matches!(variant, ThinkingVariant::None | ThinkingVariant::Max));
        ReasoningWireFormat::GeminiThinkingLevel
    };
    reasoning.wire_format = super::CapabilityStatus::available(wire_format);
    model.thinking_variants = std::iter::once(ThinkingVariant::Default)
        .chain(reasoning.variants.iter().copied())
        .collect();
    model.capabilities.reasoning = super::CapabilityStatus::available(reasoning);
}

pub(super) fn budget(model: &Model, effort: &str) -> anyhow::Result<i64> {
    if effort == "none" {
        anyhow::ensure!(
            !model.id.starts_with("gemini-2.5-pro"),
            "Selected model cannot disable thinking."
        );
        return Ok(0);
    }
    if let Some(option) = budget_option(model) {
        let (minimum, maximum) = budget_range(model, option)
            .ok_or_else(|| anyhow::anyhow!("Model thinking budget range is invalid."))?;
        let tokens = match effort {
            "high" => maximum.div_ceil(2).max(minimum),
            "max" => maximum,
            _ => anyhow::bail!("Selected thinking budget is not supported."),
        };
        return Ok(i64::from(tokens));
    }
    // Pi's documented Gemini 2.5 level-to-budget mapping, using the existing
    // thinking preference rather than introducing another user setting.
    let tokens = match effort {
        "minimal" if model.id.starts_with("gemini-2.5-flash-lite") => 512,
        "minimal" => 128,
        "low" => 2048,
        "medium" => 8192,
        "high" if model.id.starts_with("gemini-2.5-pro") => 32768,
        "high" => 24576,
        _ => anyhow::bail!("Selected thinking budget is not supported."),
    };
    anyhow::ensure!(
        model.id.starts_with("gemini-2.5-"),
        "Model thinking budget is not declared."
    );
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_forced_choice_restrictions_override_positive_metadata() {
        for restriction in [
            json!({"capabilities":{"supports":{"tool_choice":false,"forced_tool_choice":true}}}),
            json!({"capabilities":{"supports":{"tool_choice":true,"forced_tool_choice":false}}}),
            json!({"supported_parameters":["temperature"]}),
        ] {
            for metadata in [
                restriction.clone(),
                json!({"capabilities":{"supports":{"tool_choice":true,"forced_tool_choice":true}},"models_dev":restriction}),
            ] {
                let mut model = discovery::model_from_metadata(
                    &metadata,
                    "gemini-test",
                    "Gemini",
                    "https://test:generateContent",
                    ModelProtocol::OpenAiCompatible,
                );
                configure_model(&mut model);
                assert!(!model.supports_forced_tool_choice, "{metadata}");
            }
        }
    }

    #[test]
    fn gemini_reasoning_refusals_clear_previous_positive_capabilities() {
        for refusal in [
            json!({"reasoning":false}),
            json!({"capabilities":{"supports":{"reasoning":false}}}),
            json!({"capabilities":{"supports":{"reasoning_effort":false}}}),
        ] {
            for metadata in [refusal.clone(), json!({"models_dev":refusal})] {
                let mut model = discovery::model_from_metadata(
                    &json!({"reasoning":true,"supported_reasoning_levels":["high"]}),
                    "gemini-test",
                    "Gemini",
                    "https://test:generateContent",
                    ModelProtocol::OpenAiCompatible,
                );
                configure_model(&mut model);
                assert!(model.thinking_variants.contains(&ThinkingVariant::High));
                model.metadata = metadata;
                configure_model(&mut model);
                let reasoning = model.capabilities.reasoning.value().unwrap();
                assert!(!reasoning.supported);
                assert!(reasoning.variants.is_empty());
                assert!(reasoning.wire_format.value().is_none());
                assert_eq!(model.thinking_variants, [ThinkingVariant::Default]);
            }
        }
    }

    #[test]
    fn gemini_tool_call_restrictions_survive_discovery() {
        for metadata in [
            json!({"tool_call":false}),
            json!({"models_dev":{"tool_call":false}}),
            json!({"tool_call":true,"models_dev":{"tool_call":false}}),
            json!({"tool_call":false,"capabilities":{"supports":{"forced_tool_choice":true}}}),
        ] {
            let mut model = discovery::model_from_metadata(
                &metadata,
                "gemini-test",
                "Gemini",
                "https://test:generateContent",
                ModelProtocol::OpenAiCompatible,
            );
            configure_model(&mut model);
            assert!(!model.supports_forced_tool_choice, "{metadata}");
        }
    }
}
