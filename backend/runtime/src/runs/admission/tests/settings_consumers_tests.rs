//! Common-writer regressions for settings consumers in chat admission.
use super::*;
use kanto_contracts::{
    configuration::{Configuration, StoredAgent},
    conversations::sessions::DefaultRuntimeSelection,
    providers::pools::ModelSelection,
};

fn alias(id: &str) -> ModelSelection {
    ModelSelection::PoolAlias {
        pool_id: id.into(),
        alias_id: "alias".into(),
        revision: 7,
    }
}
fn configuration() -> Configuration {
    Configuration {
        agents: vec![StoredAgent {
            tools: None,
            id: "main".into(),
            name: "Main".into(),
            is_main_agent: true,
            is_subagent: false,
            description: String::new(),
            icon: String::new(),
            provider: "exact-provider".into(),
            model: "exact-model".into(),
            default_thinking_variant: crate::providers::ThinkingVariant::Default.label().into(),
            prompt: "日本\r\n👩‍💻\n\n".into(),
            tail: None,
            model_selection: Some(alias("profile")),
        }],
        default_runtime: Some(DefaultRuntimeSelection {
            agent_id: "main".into(),
            provider_id: "default-provider".into(),
            model_id: "default-model".into(),
            thinking_variant: crate::providers::ThinkingVariant::Default,
            model_selection: Some(alias("future-default")),
        }),
        ..Default::default()
    }
}
#[test]
fn explicit_main_profile_and_future_defaults_have_one_precedence_without_repinning() {
    let config = configuration();
    let mut request = AdmittedRunRequest::from_intent(intent(None, None, None));
    request.agent_id = Some("main".into());
    apply_saved_selection(&mut request, &config).unwrap();
    assert_eq!(request.model_selection, Some(alias("profile")));
    let mut request =
        AdmittedRunRequest::from_intent(intent(Some("pin"), Some("model"), Some("account")));
    request.agent_id = Some("main".into());
    apply_saved_selection(&mut request, &config).unwrap();
    assert!(request.model_selection.is_none());
    assert_eq!(request.preferred_account_id.as_deref(), Some("account"));
    let mut request = AdmittedRunRequest::from_intent(intent(None, None, None));
    request.model_selection = Some(alias("composer"));
    request.agent_id = Some("main".into());
    apply_saved_selection(&mut request, &config).unwrap();
    assert_eq!(request.model_selection, Some(alias("composer")));
    let mut request = AdmittedRunRequest::from_intent(intent(None, None, None));
    apply_saved_selection(&mut request, &config).unwrap();
    assert_eq!(request.model_selection, Some(alias("future-default")));
    assert_eq!(
        config.agents[0].prompt.as_bytes(),
        "日本\r\n👩‍💻\n\n".as_bytes()
    );
}
#[test]
fn default_agent_names_a_run_without_taking_the_saved_model() {
    // With no agent named, the default main agent supplies only its identity. The
    // saved runtime still chooses the model, exactly as it does without an agent.
    let config = configuration();
    let mut request = AdmittedRunRequest::from_intent(intent(None, None, None));
    apply_saved_selection(&mut request, &config).unwrap();
    apply_default_agent(&mut request, &config);
    assert_eq!(request.agent_id(), Some("main"));
    assert_eq!(request.model_selection, Some(alias("future-default")));
}

#[test]
fn a_main_profile_with_no_model_uses_the_default_instead_of_failing() {
    let mut config = configuration();
    config.agents[0].model_selection = None;
    config.agents[0].model = String::new();
    let mut request = AdmittedRunRequest::from_intent(intent(None, None, None));
    request.agent_id = Some("main".into());
    apply_saved_selection(&mut request, &config).unwrap();
    assert_eq!(request.model_selection, Some(alias("future-default")));
    config.default_runtime = None;
    let mut request = AdmittedRunRequest::from_intent(intent(None, None, None));
    request.agent_id = Some("main".into());
    apply_saved_selection(&mut request, &config).unwrap();
    assert!(request.model_selection.is_none() && request.preferred_provider_id.is_none());
}
#[test]
fn disabled_main_and_malformed_saved_direct_never_fall_back_to_a_default_pool() {
    let mut config = configuration();
    config.agents[0].is_main_agent = false;
    let mut request = AdmittedRunRequest::from_intent(intent(None, None, None));
    request.agent_id = Some("main".into());
    assert!(apply_saved_selection(&mut request, &config).is_err());
    assert!(request.model_selection.is_none());
    config.agents[0].is_main_agent = true;
    config.agents[0].model_selection = None;
    config.agents[0].model = " ".into();
    assert!(apply_saved_selection(&mut request, &config).is_err());
    assert!(request.model_selection.is_none());
}
#[tokio::test]
async fn ordinary_chat_cannot_strip_connector_isolation_even_for_a_local_admin() {
    let db = admission_fixture().await;
    let root = original_fixture::OwnedRoot::new();
    let resources = original_fixture::resources(&db, root.path());
    let caller = original_fixture::caller(&resources, "owner").await;
    let context = original_fixture::context(&resources, &caller)
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let chat = crate::storage::db::queries::conversations::create_chat(&db, "external")
        .await
        .unwrap();
    sqlx::query("insert into connector_conversations(conversation_key,connection_id,binding_revision,chat_id) values('thread','connection',1,$1)")
        .bind(chat).execute(db.sqlite_pool().unwrap()).await.unwrap();
    let mut request =
        AdmittedRunRequest::from_intent(intent(Some("fixture"), Some("fixture"), Some("fixture")));
    request.chat_id = chat;
    request.execution_principal = Some("owner".into());
    let error = persist_chat_admission_with_draft(
        &context,
        caller.principal(),
        PreparedChat {
            request,
            project_record: None,
            bot_members: None,
            unbound_scratch: None,
        },
        None,
    )
    .await
    .err()
    .unwrap();
    assert!(error.to_string().contains("isolated delegated admission"));
    assert_eq!(run_count(&db).await, 0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from messages")
            .fetch_one(db.sqlite_pool().unwrap())
            .await
            .unwrap(),
        0
    );
}
#[tokio::test]
async fn installed_context_freezes_empty_hooks_and_tool_policy_in_the_same_acceptance_writer() {
    let db = admission_fixture().await;
    let root = original_fixture::OwnedRoot::new();
    let resources = original_fixture::resources(&db, root.path());
    let caller = original_fixture::caller(&resources, "owner").await;
    let context = original_fixture::context(&resources, &caller)
        .with_hooks(
            resources.clone(),
            crate::hooks::HookInstallation {
                events: crate::hooks::NATIVE_EVENTS.to_vec(),
                ..Default::default()
            },
        )
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let mut request =
        AdmittedRunRequest::from_intent(intent(Some("fixture"), Some("fixture"), Some("fixture")));
    request.execution_principal = Some("owner".into());
    request.prompt = "\r\n é 👩‍💻\n\n".into();
    request.configuration = Some(Box::new(Configuration::default()));
    let expected = request.prompt.clone();
    let admitted = persist_chat_admission_with_draft(
        &context,
        caller.principal(),
        PreparedChat {
            request,
            project_record: None,
            bot_members: None,
            unbound_scratch: None,
        },
        None,
    )
    .await
    .unwrap();
    let (_, stored, _, _, _) = crate::runs::service::load_execution(&db, &admitted.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.prompt.as_bytes(), expected.as_bytes());
    assert_eq!(stored.tool_policy_revision, Some(0));
    assert!(stored.installed_tools.is_empty());
    assert!(stored.instruction_bundles.is_empty());
    let mut tx = db.transaction().await.unwrap();
    let capture = crate::storage::db::queries::hooks::load_capture(
        &mut tx,
        "owner",
        &crate::hooks::run_capture_id(&admitted.run_id),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(capture.run_id.as_deref(), Some(admitted.run_id.as_str()));
    assert!(capture.hooks.is_empty());
    tx.rollback().await.unwrap();
}
#[tokio::test]
async fn admitted_run_keeps_internet_off_after_machine_setting_turns_on() {
    use kanto_contracts::tools::policy::{SaveToolPolicy, ToolPolicy};

    let db = admission_fixture().await;
    let root = original_fixture::OwnedRoot::new();
    let resources = original_fixture::resources(&db, root.path());
    let caller = original_fixture::caller(&resources, "owner").await;
    let context = original_fixture::context(&resources, &caller)
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let principal = caller.principal();
    let settings = crate::policy::settings::ToolPolicies::new(db.clone());
    let off = settings
        .save(
            &caller,
            SaveToolPolicy {
                expected_revision: 0,
                policy: ToolPolicy {
                    internet: false,
                    ..Default::default()
                },
            },
        )
        .await
        .unwrap();

    let mut request =
        AdmittedRunRequest::from_intent(intent(Some("fixture"), Some("fixture"), Some("fixture")));
    request.execution_principal = Some("owner".into());
    request.configuration = Some(Box::new(Configuration::default()));
    let admitted = persist_chat_admission_with_draft(
        &context,
        principal,
        PreparedChat {
            request,
            project_record: None,
            bot_members: None,
            unbound_scratch: None,
        },
        None,
    )
    .await
    .unwrap();

    let on = settings
        .save(
            &caller,
            SaveToolPolicy {
                expected_revision: off.revision,
                policy: ToolPolicy::default(),
            },
        )
        .await
        .unwrap();
    assert!(on.policy.internet);
    let (_, stored, _, _, _) = crate::runs::service::load_execution(&db, &admitted.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.tool_policy_revision, Some(off.revision));
    assert!(!stored.internet);
    assert_eq!(
        crate::policy::access::require_run_effect(&stored, crate::policy::access::Effect::Network)
            .unwrap_err()
            .to_string(),
        "Internet access is turned off."
    );
}

#[tokio::test]
async fn required_hook_denial_rolls_back_chat_turn_selection_capture_and_run() {
    let db = admission_fixture().await;
    let pool = db.sqlite_pool().unwrap();
    let root = original_fixture::OwnedRoot::new();
    let resources = original_fixture::resources(&db, root.path());
    let caller = original_fixture::caller(&resources, "owner").await;
    // Keep the intended missing hook installation, not missing authentication.
    let context = RunContext::new(
        &db,
        &resources.data_dir,
        &resources.credential_store,
        &resources.credentials,
        resources.handles.clone(),
    )
    .with_authenticated_admission(caller.clone())
    .with_chat_budget_policy(fixture_chat_budget_policy());
    sqlx::query(
        "insert into workspaces(id,principal_id,label,path,device,inode) values('directory','owner','fixture','/disposable','0','0')",
    )
    .execute(pool)
    .await
    .unwrap();
    let draft = crate::hooks::tests::draft(kanto_contracts::hooks::HookEventKind::BeforeRun);
    let definition = kanto_contracts::hooks::HookDefinition {
        id: "required".into(),
        revision: 1,
        enabled: true,
        draft,
    };
    sqlx::query("insert into hook_definitions(id,principal_id,revision,activation,enabled,scope_kind,event_kind,sort_order,payload) values('required','owner',1,1,1,'machine','before_run',0,$1)")
        .bind(serde_json::to_string(&definition).unwrap()).execute(pool).await.unwrap();
    let mut request =
        AdmittedRunRequest::from_intent(intent(Some("fixture"), Some("fixture"), Some("fixture")));
    request.execution_principal = Some("owner".into());
    let error = persist_chat_admission_with_draft(
        &context,
        caller.principal(),
        PreparedChat {
            request,
            project_record: None,
            bot_members: None,
            unbound_scratch: None,
        },
        None,
    )
    .await
    .err()
    .expect("an unobservable required hook must refuse admission");
    assert!(error
        .to_string()
        .contains("Engine cannot enforce required hook required"));
    for query in [
        "select count(*) from chats",
        "select count(*) from messages",
        "select count(*) from chat_runtime_selections",
        "select count(*) from hook_captures",
        "select count(*) from agent_runs",
    ] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(query)
                .fetch_one(pool)
                .await
                .unwrap(),
            0,
            "{query}"
        );
    }
}

#[tokio::test]
async fn verified_saved_policy_uses_original_root_and_preserves_unrelated_configuration_bytes() {
    let db = admission_fixture().await;
    let root = original_fixture::OwnedRoot::new();
    let resources = original_fixture::resources(&db, root.path());
    let caller = original_fixture::caller(&resources, "owner").await;
    let before = crate::configuration::service::load(&db, caller.principal())
        .await
        .unwrap();
    assert!(
        before.preferences.chat_budget.is_none(),
        "no ordinary budget may be invented by composition"
    );
    let mut draft = before.clone();
    draft.preferences.chat_budget = Some(kanto_contracts::configuration::OrdinaryChatBudget {
        model_attempts: 3,
        tool_calls: 2,
        elapsed_seconds: 60,
    });
    let saved = crate::configuration::service::save_verified(&resources, &caller, draft)
        .await
        .unwrap();
    let mut unrelated = saved.clone();
    unrelated.revision = before.revision;
    unrelated.preferences.chat_budget = before.preferences.chat_budget;
    assert_eq!(
        serde_json::to_vec(&unrelated).unwrap(),
        serde_json::to_vec(&before).unwrap()
    );
    let context = original_fixture::context(&resources, &caller);
    let mut request =
        AdmittedRunRequest::from_intent(intent(Some("fixture"), Some("fixture"), Some("fixture")));
    request.execution_principal = Some(caller.principal().user_id().to_owned());
    request.configuration = Some(Box::new(saved.clone()));
    request.instructions = Some("Original rules 雪 e\u{301}\r\n\rfinal\n▎".into());
    request.prompt = "Saved-policy original 日本\r\n\r\n▎\n".into();
    let expected = request.clone();
    let accepted = persist_chat_admission_with_draft(
        &context,
        caller.principal(),
        PreparedChat {
            request,
            project_record: None,
            bot_members: None,
            unbound_scratch: None,
        },
        None,
    )
    .await
    .unwrap();
    let (_, stored, _, _, _) = crate::runs::service::load_execution(&db, &accepted.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.prompt.as_bytes(), expected.prompt.as_bytes());
    assert_eq!(
        stored.instructions,
        Some(format!(
            "{}\n\n{}",
            expected.instructions.as_deref().unwrap(),
            crate::runs::coordinator::SECRET_RULE,
        )),
    );
    assert_eq!(stored.configuration.as_deref(), Some(&saved));
    assert!(stored
        .memory_settings
        .as_ref()
        .is_none_or(|s| !s.settings.layers.agent));
    assert_eq!(
        crate::configuration::service::load(&db, caller.principal())
            .await
            .unwrap(),
        saved
    );
}

#[tokio::test]
async fn missing_and_other_resource_callers_are_rejected_without_any_acceptance_fact() {
    let db = admission_fixture().await;
    let root = original_fixture::OwnedRoot::new();
    let resources = original_fixture::resources(&db, root.path());
    let caller = original_fixture::caller(&resources, "owner").await;
    let make_prepared = || {
        let mut request = AdmittedRunRequest::from_intent(intent(
            Some("fixture"),
            Some("fixture"),
            Some("fixture"),
        ));
        request.execution_principal = Some(caller.principal().user_id().to_owned());
        request.prompt = "Never accepted 雪\r\n▎\n".into();
        PreparedChat {
            request,
            project_record: None,
            bot_members: None,
            unbound_scratch: None,
        }
    };
    let missing = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    assert!(missing.admission_caller.is_none());
    let error =
        persist_chat_admission_with_draft(&missing, caller.principal(), make_prepared(), None)
            .await
            .err()
            .unwrap();
    assert!(error
        .to_string()
        .contains("original authenticated session/device caller"));
    let other_root = original_fixture::OwnedRoot::new();
    let other = original_fixture::resources(&db, other_root.path());
    assert!(!caller.runtime_matches(&other));
    let mismatched = original_fixture::context(&other, &caller)
        .with_chat_budget_policy(fixture_chat_budget_policy());
    assert!(persist_chat_admission_with_draft(
        &mismatched,
        caller.principal(),
        make_prepared(),
        None
    )
    .await
    .is_err());
    let pool = db.sqlite_pool().unwrap();
    for query in [
        "select count(*) from chats",
        "select count(*) from messages",
        "select count(*) from chat_runtime_selections",
        "select count(*) from agent_runs",
        "select count(*) from run_original_authority_roots",
        "select count(*) from run_original_authority_bindings",
        "select count(*) from accepted_settings_chat_effect_budgets",
    ] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(query)
                .fetch_one(pool)
                .await
                .unwrap(),
            0,
            "{query}"
        );
    }
}
