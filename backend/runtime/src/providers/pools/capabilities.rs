//! Exact capability checks and intersection. Names never establish equivalence.
use super::Failure;
use crate::providers::{Model, ProviderAdapter};
use kanto_contracts::providers::{
    catalog::*, metadata::ProviderCapability, pools::*, ThinkingVariant,
};

/// Accounting bounds for an exact native operation, not a measured prompt or a
/// jointly consumable capability requirement. No tokenizer is implied.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReservationCeilings {
    pub input: u64,
    pub output: u64,
}
impl ReservationCeilings {
    pub(crate) fn total(self) -> anyhow::Result<u64> {
        anyhow::ensure!(
            self.input > 0 && self.output > 0,
            "Provider reservation needs positive catalog ceilings."
        );
        self.input
            .checked_add(self.output)
            .filter(|n| *n <= i64::MAX as u64)
            .ok_or_else(|| anyhow::anyhow!("Provider reservation exceeds storage range."))
    }
}

pub(crate) fn direct_reservation_ceilings(
    model: &Model,
    saved_output: Option<u64>,
) -> anyhow::Result<ReservationCeilings> {
    let known_context = model
        .capabilities
        .context_window
        .value()
        .copied()
        .filter(|n| *n > 0);
    let context = known_context.unwrap_or(crate::providers::DEFAULT_CONTEXT_WINDOW);
    let input = match model.capabilities.max_input_tokens.value().copied() {
        Some(0) => anyhow::bail!("Exact model input ceiling is zero; no request was sent."),
        Some(input) => input,
        None => context,
    };
    let maximum_output = model.capabilities.max_output_tokens.value().copied();
    let output = saved_output.or(maximum_output).unwrap_or(context);
    anyhow::ensure!(
        output > 0
            && maximum_output.is_none_or(|maximum| maximum > 0 && output <= maximum)
            && known_context.is_none_or(|context| output <= context),
        "Saved output bound exceeds this exact model's finite capability."
    );
    let ceilings = ReservationCeilings { input, output };
    ceilings.total()?;
    Ok(ceilings)
}

pub(super) fn validate_requirements(required: &CapabilityRequirements) -> anyhow::Result<()> {
    if required
        .input_tokens
        .checked_add(required.output_tokens)
        .is_none_or(|n| n > i64::MAX as u64)
        || required.input_modalities.len() > 8
        || required.output_modalities.len() > 8
        || required
            .input_modalities
            .iter()
            .chain(&required.output_modalities)
            .any(|s| !matches!(s.as_str(), "text" | "image" | "audio" | "video" | "file"))
    {
        return Err(Failure::Invalid(
            "Capabilities need bounded token ceilings and known modality names.",
        )
        .into());
    }
    Ok(())
}
pub(super) fn merge(
    base: Option<&CapabilityRequirements>,
    actual: &CapabilityRequirements,
) -> anyhow::Result<CapabilityRequirements> {
    let Some(base) = base else {
        return Ok(actual.clone());
    };
    if base.operation != actual.operation
        || (base.reasoning.is_some()
            && actual.reasoning.is_some()
            && base.reasoning != actual.reasoning)
    {
        return Err(Failure::Invalid(
            "Operation or reasoning conflicts with the selected alias contract.",
        )
        .into());
    }
    let mut required = actual.clone();
    required.input_tokens = required.input_tokens.max(base.input_tokens);
    required.output_tokens = required.output_tokens.max(base.output_tokens);
    required.tools |= base.tools;
    required.forced_tool_choice |= base.forced_tool_choice;
    required.reasoning = actual.reasoning.or(base.reasoning);
    for modality in &base.input_modalities {
        if !required.input_modalities.contains(modality) {
            required.input_modalities.push(modality.clone());
        }
    }
    for modality in &base.output_modalities {
        if !required.output_modalities.contains(modality) {
            required.output_modalities.push(modality.clone());
        }
    }
    validate_requirements(&required)?;
    Ok(required)
}

pub(super) fn reasons(
    adapter: &dyn ProviderAdapter,
    model: &Model,
    required: &CapabilityRequirements,
) -> Vec<RouteUnavailable> {
    let conversation = required.operation
        == kanto_contracts::providers::operations::ProviderOperation::Conversation;
    let mut reasons = vec![];
    if crate::providers::session::capability(adapter, model).is_err() {
        reasons.push(RouteUnavailable::OperationUnsupported);
    }
    if !model.supports(required.operation) {
        reasons.push(RouteUnavailable::OperationUnsupported);
    }
    let caps = &model.capabilities;
    let total = required.input_tokens.saturating_add(required.output_tokens);
    if total > 0 {
        match caps.context_window.value() {
            Some(n) if total <= *n => {}
            Some(_) => reasons.push(RouteUnavailable::ContextTooSmall),
            None if conversation => {}
            None => reasons.push(RouteUnavailable::ContextUnknown),
        }
    }
    if required.input_tokens > 0 {
        match caps.max_input_tokens.value() {
            Some(n) if required.input_tokens <= *n => {}
            Some(_) => reasons.push(RouteUnavailable::ContextTooSmall),
            None if conversation => {}
            None => reasons.push(RouteUnavailable::ContextUnknown),
        }
    }
    if required.output_tokens > 0 {
        if adapter.output_limit_field(model).is_none() {
            reasons.push(RouteUnavailable::OutputBoundUnsupported);
        }
        match caps.max_output_tokens.value() {
            Some(n) if required.output_tokens <= *n => {}
            Some(_) => reasons.push(RouteUnavailable::OutputTooSmall),
            None if conversation => {}
            None => reasons.push(RouteUnavailable::OutputUnknown),
        }
    }
    // Conversation catalogs often omit modalities. Text needs no extra evidence;
    // all other modalities (and non-conversation operations) still do.
    if required.input_modalities.iter().any(|v| {
        caps.input_modalities
            .value()
            .map_or(!(conversation && v == "text"), |m| !m.contains(v))
    }) {
        reasons.push(RouteUnavailable::InputUnsupported);
    }
    if required.output_modalities.iter().any(|v| {
        caps.output_modalities
            .value()
            .map_or(!(conversation && v == "text"), |m| !m.contains(v))
    }) {
        reasons.push(RouteUnavailable::OutputUnsupported);
    }
    if required.tools || required.forced_tool_choice {
        if !adapter
            .capabilities()
            .contains(&ProviderCapability::ToolCalling)
        {
            reasons.push(RouteUnavailable::ToolsUnsupported);
        } else {
            // An explicit denial stays authoritative even if forced choice was
            // advertised separately. Only absent evidence is unknown.
            let declared = [
                model
                    .metadata
                    .get("tool_call")
                    .and_then(serde_json::Value::as_bool),
                model
                    .metadata
                    .pointer("/models_dev/tool_call")
                    .and_then(serde_json::Value::as_bool),
            ];
            let tool_support = if declared.contains(&Some(false)) {
                Some(false)
            } else if model.supports_forced_tool_choice || declared.contains(&Some(true)) {
                Some(true)
            } else {
                None
            };
            match tool_support {
                Some(true) => {}
                Some(false) => reasons.push(RouteUnavailable::ToolsUnsupported),
                None => reasons.push(RouteUnavailable::ToolsUnknown),
            }
        }
    }
    if required.forced_tool_choice && !model.supports_forced_tool_choice {
        reasons.push(RouteUnavailable::ForcedChoiceUnsupported);
    }
    if let Some(reasoning) = required
        .reasoning
        .filter(|r| *r != ThinkingVariant::Default)
    {
        if !crate::providers::inference::client::allows_thinking(model, reasoning) {
            reasons.push(RouteUnavailable::ReasoningUnsupported);
        }
    }
    reasons
}
fn minimum(
    models: &[&ModelCapabilities],
    field: impl Fn(&ModelCapabilities) -> &CapabilityStatus<u64>,
) -> CapabilityStatus<u64> {
    let values: Option<Vec<u64>> = models.iter().map(|c| field(c).value().copied()).collect();
    values
        .and_then(|v| v.into_iter().min())
        .map(CapabilityStatus::available)
        .unwrap_or_default()
}
fn common_modalities(
    models: &[&ModelCapabilities],
    field: impl Fn(&ModelCapabilities) -> &CapabilityStatus<Vec<String>>,
) -> CapabilityStatus<Vec<String>> {
    let Some(mut common) = models.first().and_then(|m| field(m).value()).cloned() else {
        return CapabilityStatus::Unavailable;
    };
    for model in models.iter().skip(1) {
        let Some(values) = field(model).value() else {
            return CapabilityStatus::Unavailable;
        };
        common.retain(|v| values.contains(v));
    }
    CapabilityStatus::available(common)
}
pub(super) fn intersection(models: &[Option<&ModelCapabilities>]) -> ModelCapabilities {
    let Some(models) = models.iter().copied().collect::<Option<Vec<_>>>() else {
        return ModelCapabilities::default();
    };
    if models.is_empty() {
        return ModelCapabilities::default();
    }
    let mut result = ModelCapabilities {
        context_window: minimum(&models, |c| &c.context_window),
        max_input_tokens: minimum(&models, |c| &c.max_input_tokens),
        max_output_tokens: minimum(&models, |c| &c.max_output_tokens),
        input_modalities: common_modalities(&models, |c| &c.input_modalities),
        output_modalities: common_modalities(&models, |c| &c.output_modalities),
        ..Default::default()
    };
    if let Some(first) = models[0].reasoning.value() {
        let mut common = first.clone();
        let known = models.iter().all(|c| {
            c.reasoning
                .value()
                .is_some_and(|r| r.supported && r.wire_format == first.wire_format)
        });
        if known && first.supported {
            for c in &models {
                if let Some(r) = c.reasoning.value() {
                    common.variants.retain(|v| r.variants.contains(v));
                }
            }
            result.reasoning = CapabilityStatus::available(common);
        }
    }
    // Service tier/speed intentionally unavailable: routing must never silently
    // enable paid priority, even when some targets advertise it.
    result
}

#[cfg(test)]
mod tests;
