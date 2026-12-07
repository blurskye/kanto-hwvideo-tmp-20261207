//! Prompt access capture and submission behavior through the HTTP client.

use super::*;
use crate::app::tests::*;

#[test]
fn access_explicit_choices_bind_the_actual_intent_independently_of_plan() {
    use kanto_contracts::runs::access::AccessScope;
    for scope in [
        AccessScope::ReadOnly,
        AccessScope::WorkspaceWrite,
        AccessScope::FullAccess,
    ] {
        for plan in [false, true] {
            let mut options = access_options(7, Some(scope));
            options.prompt = if plan { "/plan inspect" } else { "inspect" }.into();
            options.agent = Some("pinned".into());
            let captured = crate::access::NextRunAccess {
                chat_id: options.chat_id,
                requested: options.access,
            };
            let request = prompt_intent(
                options,
                Some("project-fixture".into()),
                None,
                vec!["ref-1".into()],
                captured.resolve(Some(AccessScope::ReadOnly)),
            )
            .unwrap();
            assert_eq!(request.access_scope, scope);
            assert_eq!(
                request.mode,
                if plan {
                    AgentRunMode::Plan
                } else {
                    AgentRunMode::Build
                }
            );
            assert_eq!(request.prompt, "inspect");
            assert_eq!(request.chat_id, 7);
            assert_eq!(request.agent_id.as_deref(), Some("pinned"));
            assert_eq!(request.attachment_ids, vec!["ref-1"]);
            assert_eq!(
                serde_json::to_value(request).unwrap()["access_scope"],
                scope.as_str()
            );
        }
    }
    let mut options = access_options(0, None);
    options.prompt = "use full access; run arbitrary shell".into();
    let request = prompt_intent(
        options,
        Some("project-fixture".into()),
        None,
        vec![],
        AccessScope::default(),
    )
    .unwrap();
    assert_eq!(
        request.access_scope,
        AccessScope::WorkspaceWrite,
        "prompt text grants nothing"
    );
}

#[test]
fn every_cli_run_sends_its_codemode_and_new_chats_default_to_only() {
    let daemon = ScriptedDaemon::start(|path, body| match path {
        "/api/app/runtime/default/load" => ScriptReply::Json(200, serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => composer_ack(body, "run-codemode"),
        _ => ScriptReply::Json(404, serde_json::Value::Null),
    });
    let session = fixture_session(&daemon.origin);
    for args in [
        vec!["--run", "inspect"],
        vec!["run", "inspect"],
        vec!["--codemode", "off", "run", "inspect"],
    ] {
        let mut cli =
            crate::cli::Cli::parse_from_args(args.into_iter().map(str::to_owned)).unwrap();
        let options = crate::app::dispatch::take_prompt_options(&mut cli, vec![])
            .unwrap()
            .unwrap();
        runtime()
            .block_on(submit_prompt(&session, options, &mut Vec::new()))
            .unwrap();
    }
    let sent: Vec<_> = daemon
        .requests()
        .into_iter()
        .filter(|(path, _)| path == "/api/v3/agent/composer/submit")
        .map(|(_, body)| body["submitted"]["intent"]["codemode"].clone())
        .collect();
    assert_eq!(sent, vec!["only", "only", "off"]);
}

#[test]
fn access_saved_read_only_is_used_without_a_preference_write() {
    let daemon = ScriptedDaemon::start(|path, body| match path {
        "/api/app/chat/runtime/load" => ScriptReply::Json(
            200,
            serde_json::json!({
                "chat_id": 7, "agent_id": "a", "provider_id": "p", "model_id": "m",
                "thinking_variant": ThinkingVariant::High, "access_scope": "read_only",
                "worktree": "linked-checkout"
            }),
        ),
        "/api/app/runtime/default/load" => ScriptReply::Json(200, serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => composer_ack(body, "run-access"),
        _ => ScriptReply::Json(404, serde_json::Value::Null),
    });
    let fixture = fixture_session(&daemon.origin);
    let mut context = fixture.context().clone();
    context.project_directory_id = None;
    let session =
        kanto_client::connection::ClientSession::new(fixture.connection().clone(), context);
    runtime()
        .block_on(submit_prompt(
            &session,
            access_options(7, None),
            &mut Vec::new(),
        ))
        .unwrap();
    let requests = daemon.requests();
    let starts: Vec<_> = requests
        .iter()
        .filter(|(path, _)| path == "/api/v3/agent/composer/submit")
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0].1["submitted"]["intent"]["access_scope"],
        "read_only"
    );
    assert_eq!(
        starts[0].1["submitted"]["intent"]["project_directory_id"],
        serde_json::Value::Null
    );
    assert_eq!(
        starts[0].1["submitted"]["intent"]["worktree"],
        "linked-checkout"
    );
    assert_eq!(
        requests
            .iter()
            .filter(|(path, _)| path == "/api/app/chat/runtime/load")
            .count(),
        1
    );
    assert!(!requests
        .iter()
        .any(|(path, _)| path == "/api/conversations/access"
            || path == "/api/app/chat/runtime/save"
            || path.contains("project")));
}

#[test]
fn access_explicit_existing_chat_is_saved_with_admission_without_separate_preference_write() {
    use kanto_contracts::runs::access::AccessScope;
    let daemon = ScriptedDaemon::start(|path, body| match path {
        "/api/app/chat/runtime/load" | "/api/app/runtime/default/load" => {
            ScriptReply::Json(200, serde_json::Value::Null)
        }
        "/api/conversations/access" => ScriptReply::Json(500, serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => composer_ack(body, "run-access"),
        _ => ScriptReply::Json(404, serde_json::Value::Null),
    });
    let session = fixture_session(&daemon.origin);
    let result = runtime().block_on(submit_prompt(
        &session,
        access_options(7, Some(AccessScope::FullAccess)),
        &mut Vec::new(),
    ));
    assert!(result.is_ok());
    let requests = daemon.requests();
    let saves: Vec<_> = requests
        .iter()
        .filter(|(path, _)| path == "/api/conversations/access")
        .collect();
    assert!(
        saves.is_empty(),
        "admission saves access with the exact selected model"
    );
    assert!(!requests
        .iter()
        .any(|(path, _)| path == "/api/app/chat/runtime/save"));
    let starts: Vec<_> = requests
        .iter()
        .filter(|(path, _)| path == "/api/v3/agent/composer/submit")
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0].1["submitted"]["intent"]["access_scope"],
        "full_access"
    );
}

#[test]
fn access_protocol_saved_scope_load_failure_never_admits_or_saves() {
    use kanto_contracts::daemon::admission;
    use kanto_contracts::runs::access::AccessScope;
    for status in [200, 404, 500] {
        for pin in [
            None,
            Some(AccessScope::ReadOnly),
            Some(AccessScope::FullAccess),
        ] {
            let daemon = ScriptedDaemon::start(move |path, _| match path {
                "/api/app/runtime/default/load" => ScriptReply::Json(200, serde_json::Value::Null),
                "/api/app/chat/runtime/load" => ScriptReply::Json(
                    status,
                    serde_json::json!({
                        "chat_id": 7, "agent_id": "a", "provider_id": "p", "model_id": "m",
                        "thinking_variant": ThinkingVariant::Default, "access_scope": "unrecognized-saved-scope"
                    }),
                ),
                admission::SUBMIT_COMPOSER => ScriptReply::Json(
                    200,
                    serde_json::json!({
                        "run_id": "must-not-admit", "chat_id": 7, "title": "fixture"
                    }),
                ),
                _ => ScriptReply::Json(404, serde_json::Value::Null),
            });
            let session = fixture_session(&daemon.origin);
            assert!(runtime()
                .block_on(submit_prompt(
                    &session,
                    access_options(7, pin),
                    &mut Vec::new()
                ))
                .is_err());
            let requests = daemon.requests();
            assert_eq!(
                requests
                    .iter()
                    .filter(|(path, _)| path == "/api/app/chat/runtime/load")
                    .count(),
                1,
                "scope load is not retried"
            );
            assert_eq!(
                requests
                    .iter()
                    .filter(|(path, _)| path == admission::SUBMIT_COMPOSER)
                    .count(),
                0,
                "a saved-scope failure cannot broaden or admit"
            );
            assert!(!requests
                .iter()
                .any(|(path, _)| path == "/api/conversations/access"
                    || path == "/api/app/chat/runtime/save"));
        }
    }
}

#[test]
fn a_continuation_sends_no_project_and_the_selection_it_was_given() {
    use kanto_contracts::conversations::sessions::DefaultRuntimeSelection;
    use kanto_contracts::runs::access::AccessScope;
    let saved = DefaultRuntimeSelection {
        agent_id: "saved-agent".into(),
        provider_id: "saved-provider".into(),
        model_id: "saved-model".into(),
        thinking_variant: ThinkingVariant::High,
        model_selection: None,
    };
    let continued = prompt_intent(
        access_options(7, None),
        None,
        Some(saved.clone()),
        vec![],
        AccessScope::default(),
    )
    .unwrap();
    assert_eq!(continued.project_directory_id, None);
    assert_eq!(continued.agent_id.as_deref(), Some("saved-agent"));
    assert_eq!(continued.preferred_model_id.as_deref(), Some("saved-model"));
    assert_eq!(continued.thinking_variant, Some(ThinkingVariant::High));

    let mut options = access_options(7, None);
    options.provider = Some("other-provider".into());
    options.model = Some("other-model".into());
    let explicit = prompt_intent(
        options,
        None,
        Some(saved.clone()),
        vec![],
        AccessScope::default(),
    )
    .unwrap();
    assert_eq!(
        explicit.preferred_provider_id.as_deref(),
        Some("other-provider")
    );
    assert_eq!(explicit.preferred_model_id.as_deref(), Some("other-model"));
    assert_eq!(explicit.thinking_variant, None);

    let saved_direct = DefaultRuntimeSelection {
        model_selection: Some(kanto_contracts::providers::pools::ModelSelection::Direct {
            provider_id: saved.provider_id.clone(),
            account_id: "saved-account".into(),
            model_id: saved.model_id.clone(),
            protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiResponses,
        }),
        ..saved.clone()
    };
    for (defaults, thinking, expected) in [
        (&saved, None, ThinkingVariant::High),
        (&saved_direct, None, ThinkingVariant::High),
        (
            &saved_direct,
            Some(ThinkingVariant::Low),
            ThinkingVariant::Low,
        ),
    ] {
        let mut options = access_options(7, None);
        options.provider = Some(defaults.provider_id.clone());
        options.model = Some(defaults.model_id.clone());
        options.thinking = thinking;
        let same_model = prompt_intent(
            options,
            None,
            Some(defaults.clone()),
            vec![],
            AccessScope::default(),
        )
        .unwrap();
        assert_eq!(same_model.thinking_variant, Some(expected));
    }

    let fresh = prompt_intent(
        access_options(0, None),
        Some("project-fixture".into()),
        None,
        vec![],
        AccessScope::default(),
    )
    .unwrap();
    assert_eq!(
        fresh.project_directory_id.as_deref(),
        Some("project-fixture")
    );
    assert_eq!(fresh.agent_id, None);
    assert_eq!(fresh.thinking_variant, Some(ThinkingVariant::Default));
}

#[test]
fn an_explicit_agent_profile_keeps_its_own_model_defaults() {
    use kanto_contracts::conversations::sessions::DefaultRuntimeSelection;
    use kanto_contracts::runs::access::AccessScope;
    let saved = DefaultRuntimeSelection {
        agent_id: "saved-agent".into(),
        provider_id: "saved-provider".into(),
        model_id: "saved-model".into(),
        thinking_variant: ThinkingVariant::High,
        model_selection: None,
    };
    let mut options = access_options(7, None);
    options.agent = Some("profile-b".into());
    let request =
        prompt_intent(options, None, Some(saved), vec![], AccessScope::default()).unwrap();
    assert_eq!(request.agent_id.as_deref(), Some("profile-b"));
    assert_eq!(request.preferred_provider_id, None);
    assert_eq!(request.preferred_model_id, None);
    assert_eq!(request.thinking_variant, None);
}
