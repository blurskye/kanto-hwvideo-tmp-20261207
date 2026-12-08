use super::*;
use crate::policy::access::{call_effect, parallel_safe, permits, tool_effect, Effect};
use kanto_contracts::providers::catalog::ModelProtocol;
use kanto_contracts::providers::wire::ToolCall;
use kanto_contracts::runs::access::AccessScope;
use kanto_contracts::tools::ToolCancellation;

fn selection(account: &str, model: &str) -> ModelSelection {
    ModelSelection::Direct {
        provider_id: "openai".into(),
        account_id: account.into(),
        model_id: model.into(),
        protocol: ModelProtocol::OpenAiResponses,
    }
}

fn choice(kind: MediaKind, selection: ModelSelection) -> MediaChoice {
    MediaChoice {
        supports_image_edit: false,
        kind,
        label: "Model / Work".into(),
        model_name: "Model".into(),
        selection,
        available: true,
        reason: None,
    }
}

fn call(arguments: Value) -> ToolCall {
    ToolCall {
        id: "call".into(),
        name: "generate_media".into(),
        arguments,
    }
}

fn options(value: Value) -> Option<Map<String, Value>> {
    value.as_object().cloned()
}

fn parses(arguments: Value) -> bool {
    serde_json::from_value::<Arguments>(arguments).is_ok()
}

#[test]
fn definition_says_to_list_first_and_names_no_models() {
    let tool = definition();
    assert_eq!(tool.name, "generate_media");
    assert!(tool.description.contains("action list first"));
    assert!(tool.description.contains("action generate"));
    let description = tool.description.to_lowercase();
    for catalog in ["gpt-image", "whisper", "chatgpt", "codex", "openai"] {
        assert!(!description.contains(catalog), "{catalog}");
    }
    assert_eq!(tool.parameters["required"], json!(["action"]));
    assert_eq!(tool.parameters["additionalProperties"], json!(false));
    assert_eq!(
        tool.parameters["properties"]["options"]["additionalProperties"],
        json!(false)
    );
}

#[test]
fn arguments_accept_list_and_generate_and_reject_everything_else() {
    assert!(matches!(
        serde_json::from_value(json!({"action": "list"})),
        Ok(Arguments::List { kind: None })
    ));
    assert!(matches!(
        serde_json::from_value(json!({"action": "list", "kind": "video"})),
        Ok(Arguments::List {
            kind: Some(Kind::Video)
        })
    ));
    let Ok(Arguments::Generate(generate)) = serde_json::from_value(json!({
        "action": "generate", "kind": "speech", "prompt": "hello", "model": "abc",
        "options": {"voice": "nova", "speed_percent": 125}
    })) else {
        panic!("a full generate call parses");
    };
    assert_eq!(generate.prompt, "hello");
    assert_eq!(generate.model.as_deref(), Some("abc"));
    assert!(generate.options.is_some());

    assert!(parses(
        json!({"action": "generate", "kind": "image", "prompt": "a crab"})
    ));
    for bad in [
        json!({}),
        json!({"action": "edit"}),
        json!({"action": "list", "extra": 1}),
        json!({"action": "generate", "kind": "image"}),
        json!({"action": "generate", "prompt": "x"}),
        json!({"action": "generate", "kind": "image", "prompt": "x", "size": "1024x1024"}),
        json!({"action": "generate", "kind": "transcription", "prompt": "x"}),
        json!({"action": "list", "kind": "realtime"}),
    ] {
        assert!(!parses(bad.clone()), "{bad}");
    }
}

#[test]
fn only_lists_is_true_for_nothing_but_the_list_action() {
    assert!(only_lists(&json!({"action": "list"})));
    assert!(only_lists(&json!({"action": "list", "kind": "image"})));
    for other in [
        json!({"action": "generate"}),
        json!({}),
        json!("list"),
        json!({"action": ["list"]}),
        json!({"Action": "list"}),
    ] {
        assert!(!only_lists(&other), "{other}");
    }
}

#[tokio::test]
async fn list_is_an_inspection_and_generate_is_a_write_access_network_effect() {
    let list = call(json!({"action": "list"}));
    let generate = call(json!({"action": "generate", "kind": "image", "prompt": "x"}));
    let unreadable = call(json!({"action": 7}));
    assert_eq!(tool_effect("generate_media"), Effect::Network);
    assert_eq!(call_effect(&list), Effect::Inspection);
    assert_eq!(call_effect(&generate), Effect::Network);
    assert_eq!(call_effect(&unreadable), Effect::Network);
    for scope in [
        AccessScope::ReadOnly,
        AccessScope::WorkspaceWrite,
        AccessScope::FullAccess,
    ] {
        assert!(permits(scope, call_effect(&list)));
        assert_eq!(
            permits(scope, call_effect(&generate)),
            scope != AccessScope::ReadOnly
        );
        assert_eq!(
            permits(scope, tool_effect("generate_media")),
            scope != AccessScope::ReadOnly
        );
    }
    assert!(parallel_safe(&list));
    assert!(!parallel_safe(&generate));
    assert!(!parallel_safe(&unreadable));
    assert_eq!(
        crate::policy::cancellation_policy(&list).await,
        ToolCancellation::DropReadOnly
    );
    assert_eq!(
        crate::policy::cancellation_policy(&generate).await,
        ToolCancellation::Settle
    );
    assert_eq!(
        crate::policy::cancellation_policy(&unreadable).await,
        ToolCancellation::Settle
    );
}

#[test]
fn model_ids_are_stable_digests_without_account_ids() {
    let one = selection("account-secret-id", "gpt-image-2");
    let id = model_id(&one);
    assert_eq!(id, model_id(&one));
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(!id.contains("account"));
    assert_ne!(id, model_id(&selection("account-secret-id", "other")));
    assert_ne!(id, model_id(&selection("another", "gpt-image-2")));
}

#[test]
fn a_model_must_be_in_the_current_list_and_so_must_the_default() {
    let image = selection("acct-1", "gpt-image-2");
    let other = selection("acct-2", "other-image");
    let speech = selection("acct-1", "speech-1");
    let models = vec![
        choice(MediaKind::Image, image.clone()),
        choice(MediaKind::Image, other.clone()),
        choice(MediaKind::Speech, speech.clone()),
    ];
    let mut settings = MediaSettings::default();

    let first = pick(&models, &settings, MediaKind::Image, None).unwrap();
    assert_eq!(
        first.selection, image,
        "with no default the first listed model is used"
    );
    let error = pick(&models, &settings, MediaKind::Video, None).unwrap_err();
    assert_eq!(error.to_string(), NO_MODEL);

    settings
        .selections
        .set(MediaKind::Image, Some(other.clone()));
    let chosen = pick(&models, &settings, MediaKind::Image, None).unwrap();
    assert_eq!(chosen.selection, other);
    let asked = pick(
        &models,
        &settings,
        MediaKind::Image,
        Some(&model_id(&image)),
    )
    .unwrap();
    assert_eq!(
        asked.selection, image,
        "an id from the list beats the default"
    );

    let decoded = serde_json::to_string(&other).unwrap();
    for id in [
        model_id(&speech),
        "gpt-image-2".to_owned(),
        decoded,
        String::new(),
    ] {
        let error = pick(&models, &settings, MediaKind::Image, Some(&id)).unwrap_err();
        assert_eq!(error.to_string(), UNKNOWN_MODEL, "{id}");
    }

    settings
        .selections
        .set(MediaKind::Speech, Some(selection("gone", "speech-1")));
    let error = pick(&models, &settings, MediaKind::Speech, None).unwrap_err();
    assert_eq!(
        error.to_string(),
        NO_MODEL,
        "a default that is gone is not used"
    );
}

#[test]
fn options_left_out_come_from_the_saved_media_settings() {
    let mut settings = MediaSettings::default();
    settings.image.quality = "high".into();
    settings.speech.voice = "nova".into();

    let Ok(MediaBody::Image {
        prompt,
        options: image,
    }) = body(
        Kind::Image,
        "a crab".into(),
        options(json!({"size": "1536x1024"})),
        &settings,
    )
    else {
        panic!("an image body");
    };
    assert_eq!(prompt, "a crab");
    assert_eq!(
        image,
        ImageOptions {
            size: "1536x1024".into(),
            quality: "high".into(),
            format: "png".into(),
            background: "auto".into(),
        }
    );

    let Ok(MediaBody::Speech {
        text,
        options: speech,
    }) = body(
        Kind::Speech,
        "hello".into(),
        options(json!({"speed_percent": 150, "format": "mp3"})),
        &settings,
    )
    else {
        panic!("a speech body");
    };
    assert_eq!(text, "hello");
    assert_eq!(
        speech,
        SpeechOptions {
            voice: "nova".into(),
            format: "mp3".into(),
            speed_percent: 150,
        }
    );
    assert!(body(Kind::Image, "x".into(), None, &settings).is_ok());
}

#[test]
fn options_the_request_cannot_carry_are_refused_before_anything_is_sent() {
    let settings = MediaSettings::default();
    let refused = |kind, prompt: &str, given: Value| {
        body(kind, prompt.into(), options(given), &settings)
            .err()
            .map(|error| error.to_string())
    };
    // Fields the request shape does not have.
    assert!(refused(Kind::Image, "x", json!({"seed": 1}))
        .unwrap()
        .starts_with("Invalid image options"));
    assert!(refused(Kind::Image, "x", json!({"voice": "nova"})).is_some());
    assert!(refused(Kind::Speech, "x", json!({"size": "1024x1024"}))
        .unwrap()
        .starts_with("Invalid speech options"));
    assert!(refused(Kind::Video, "x", json!({"seconds": 4}))
        .unwrap()
        .contains("no options"));
    // Values outside what the settings accept.
    for (kind, given) in [
        (Kind::Image, json!({"size": "huge"})),
        (
            Kind::Image,
            json!({"background": "transparent", "format": "jpeg"}),
        ),
        (Kind::Speech, json!({"speed_percent": 1000})),
        (Kind::Speech, json!({"voice": "nobody"})),
    ] {
        assert_eq!(
            refused(kind, "x", given.clone()).as_deref(),
            Some(INVALID_INPUT),
            "{given}"
        );
    }
    assert!(refused(Kind::Speech, "x", json!({"speed_percent": 70000}))
        .unwrap()
        .starts_with("Invalid speech options"));
    // Prompts the operation would not take.
    assert_eq!(
        refused(Kind::Image, "", json!({})).as_deref(),
        Some(INVALID_INPUT)
    );
    let long = "a".repeat(4097);
    assert_eq!(
        refused(Kind::Speech, &long, json!({})).as_deref(),
        Some(INVALID_INPUT)
    );
    assert!(refused(Kind::Image, &long, json!({})).is_none());
}

fn view(state: MediaState, explanation: Option<&str>) -> MediaOperationView {
    MediaOperationView {
        operation_id: "media-1".into(),
        revision: 1,
        kind: MediaKind::Image,
        state,
        attachments: vec![],
        explanation: explanation.map(str::to_owned),
        usage: Default::default(),
        selection: selection("acct", "gpt-image-2"),
        provider_id: "openai".into(),
        account_id: "acct".into(),
        model_id: "gpt-image-2".into(),
        project_id: "project".into(),
        chat_id: None,
    }
}

#[test]
fn generation_failure_messages_explain_the_outcome() {
    for state in [
        MediaState::Failed,
        MediaState::CancelledBeforeDispatch,
        MediaState::OutcomeUnknown,
        MediaState::Importing,
    ] {
        let text = failure(&view(state, Some("The provider said no.")));
        assert!(text.contains("The provider said no."), "{state:?}");
        assert!(text.ends_with("It was not retried."), "{state:?}");
    }
    assert!(failure(&view(MediaState::Failed, None)).starts_with("Media generation failed."));
    assert!(failure(&view(MediaState::OutcomeUnknown, None)).contains("not confirmed"));
}
