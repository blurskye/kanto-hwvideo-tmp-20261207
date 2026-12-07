use super::*;
fn exact_model() -> Model {
    Model {
        id: "fixture-model".into(),
        name: "Fixture".into(),
        endpoint: "http://127.0.0.1/owned".into(),
        protocol: ModelProtocol::OpenAiResponses,
        thinking_variants: vec![],
        supports_forced_tool_choice: true,
        operations: vec![kanto_contracts::providers::operations::ProviderOperation::Conversation],
        capabilities: ModelCapabilities {
            context_window: CapabilityStatus::available(100000),
            max_output_tokens: CapabilityStatus::available(1000),
            input_modalities: CapabilityStatus::available(vec!["text".into()]),
            output_modalities: CapabilityStatus::available(vec!["text".into()]),
            ..Default::default()
        },
        metadata: serde_json::json!({"tool_call":true}),
    }
}
#[test]
fn original_context_plus_output_maxima_reserve_usage_not_joint_prompt_demand() {
    let model = exact_model();
    let ceilings = direct_reservation_ceilings(&model, None).unwrap();
    assert_eq!(
        (ceilings.input, ceilings.output, ceilings.total().unwrap()),
        (100000, 1000, 101000)
    );
    let adapter = crate::providers::adapters::find_adapter("openai", "").unwrap();
    assert!(reasons(adapter, &model, &CapabilityRequirements::default()).is_empty());
    let joint = CapabilityRequirements {
        input_tokens: 100000,
        output_tokens: 1000,
        ..Default::default()
    };
    let denied = reasons(adapter, &model, &joint);
    assert!(denied.contains(&RouteUnavailable::ContextTooSmall));
    assert!(!denied.contains(&RouteUnavailable::ContextUnknown));
}
#[test]
fn saved_output_is_exact_and_zero_overflow_bounds_refuse() {
    let model = exact_model();
    let ceilings = direct_reservation_ceilings(&model, Some(37)).unwrap();
    assert_eq!(
        (ceilings.input, ceilings.output, ceilings.total().unwrap()),
        (100000, 37, 100037)
    );
    assert!(direct_reservation_ceilings(&model, Some(0)).is_err());
    assert!(direct_reservation_ceilings(&model, Some(1001)).is_err());
    let mut unknown = model.clone();
    unknown.capabilities.context_window = CapabilityStatus::Unavailable;
    assert_eq!(
        direct_reservation_ceilings(&unknown, None).unwrap().input,
        crate::providers::DEFAULT_CONTEXT_WINDOW
    );
    unknown = model.clone();
    unknown.capabilities.max_output_tokens = CapabilityStatus::Unavailable;
    assert_eq!(
        direct_reservation_ceilings(&unknown, Some(37))
            .unwrap()
            .output,
        37
    );
    assert_eq!(
        direct_reservation_ceilings(&unknown, None).unwrap().output,
        100000
    );
    unknown = model.clone();
    unknown.capabilities.max_input_tokens = CapabilityStatus::available(0);
    assert!(direct_reservation_ceilings(&unknown, None).is_err());
    unknown = model.clone();
    unknown.capabilities.max_output_tokens = CapabilityStatus::available(0);
    assert!(direct_reservation_ceilings(&unknown, None).is_err());
    unknown = model.clone();
    unknown.capabilities.context_window = CapabilityStatus::available(i64::MAX as u64);
    assert!(direct_reservation_ceilings(&unknown, None).is_err());
    assert!(ReservationCeilings {
        input: u64::MAX,
        output: 1
    }
    .total()
    .is_err());
}
#[test]
fn joint_alias_checks_and_supported_wire_output_bounds_are_not_relaxed() {
    let model = exact_model();
    let adapter = crate::providers::adapters::find_adapter("custom", "").unwrap();
    let demand = CapabilityRequirements {
        output_tokens: 37,
        ..Default::default()
    };
    assert!(reasons(adapter, &model, &demand).is_empty());
    let mut alias = CapabilityRequirements::default();
    alias.input_tokens = 100000;
    alias.output_tokens = 1000;
    let merged = merge(Some(&alias), &CapabilityRequirements::default()).unwrap();
    assert_eq!((merged.input_tokens, merged.output_tokens), (100000, 1000));
    assert!(reasons(
        crate::providers::adapters::find_adapter("openai", "").unwrap(),
        &model,
        &merged
    )
    .contains(&RouteUnavailable::ContextTooSmall));
}

#[test]
fn unknown_modalities_allow_text_conversations() {
    let mut model = exact_model();
    model.capabilities.input_modalities = CapabilityStatus::Unavailable;
    model.capabilities.output_modalities = CapabilityStatus::Unavailable;
    let adapter = crate::providers::adapters::find_adapter("openai", "").unwrap();
    assert!(reasons(adapter, &model, &CapabilityRequirements::default()).is_empty());
}

#[test]
fn unknown_modalities_refuse_images() {
    let mut model = exact_model();
    model.capabilities.input_modalities = CapabilityStatus::Unavailable;
    let demand = CapabilityRequirements {
        input_modalities: vec!["text".into(), "image".into()],
        ..Default::default()
    };
    let adapter = crate::providers::adapters::find_adapter("openai", "").unwrap();
    assert_eq!(
        reasons(adapter, &model, &demand),
        vec![RouteUnavailable::InputUnsupported]
    );
}

#[test]
fn unknown_limits_do_not_refuse_text_routes_or_impose_output_bounds() {
    let mut model = exact_model();
    model.capabilities = ModelCapabilities::default();
    let adapter = crate::providers::adapters::find_adapter("custom", "").unwrap();
    let demand = CapabilityRequirements {
        input_tokens: 42,
        output_tokens: 37,
        ..Default::default()
    };
    assert!(reasons(adapter, &model, &demand).is_empty());
    let ceilings = direct_reservation_ceilings(&model, None).unwrap();
    assert_eq!(
        (ceilings.input, ceilings.output),
        (
            crate::providers::DEFAULT_CONTEXT_WINDOW,
            crate::providers::DEFAULT_CONTEXT_WINDOW
        )
    );
}
