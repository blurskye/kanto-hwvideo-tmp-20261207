//! Actual file owner/lease/installed-Wasm tests; no provider/shell/network effect.
use super::*;
use kanto_contracts::tools::policy::*;

#[tokio::test]
async fn captured_instruction_reference_rechecks_without_substituting_current_text() {
    use kanto_contracts::extension_settings::*;
    let mut fixture = TestProject::unaccepted().await;
    let principal = fixture.caller.principal().clone();
    let owner =
        crate::extensions::settings::ExtensionSettings::new(fixture.fixture.database.clone());
    let caller = fixture.caller.clone();
    let original = "日本\r\n👩‍💻\n\n";
    let installed = owner
        .install(
            &caller,
            InstallExtension {
                expected_revision: None,
                bundle: ExtensionBundle::Instructions {
                    id: "selected-rules".into(),
                    name: "Rules".into(),
                    version: "1".into(),
                    text: original.into(),
                },
            },
        )
        .await
        .unwrap();
    let granted = owner
        .configure(
            &caller,
            ConfigureExtension {
                reference: installed.reference,
                policy_revision: installed.policy_revision,
                enabled: true,
                allowed_tools: vec![],
                instructions_granted: true,
            },
        )
        .await
        .unwrap();
    let mut saved = crate::configuration::service::load(&fixture.fixture.database, &principal)
        .await
        .unwrap();
    saved.preferences.instruction_bundles = vec![granted.reference.clone()];
    crate::configuration::service::save_verified(&fixture.resources, &fixture.caller, saved)
        .await
        .unwrap();
    fixture
        .accept("instruction-run", AccessScope::WorkspaceWrite)
        .await;
    let context = accepted_fixture::context(&fixture.resources, &fixture.caller);
    let effect = context.provider_effect_authority(&fixture.request, "instruction-run");
    effect().await.unwrap();
    crate::extensions::bindings::require_captured_instructions(
        &fixture.fixture.database,
        &fixture.request,
        "instruction-run",
    )
    .await
    .unwrap();
    assert!(
        crate::extensions::bindings::instruction_context(&fixture.request.instruction_bundles)
            .ends_with(original)
    );
    let disabled = owner
        .configure(
            &caller,
            ConfigureExtension {
                reference: granted.reference,
                policy_revision: granted.policy_revision,
                enabled: false,
                allowed_tools: vec![],
                instructions_granted: true,
            },
        )
        .await
        .unwrap();
    owner
        .configure(
            &caller,
            ConfigureExtension {
                reference: disabled.reference,
                policy_revision: disabled.policy_revision,
                enabled: true,
                allowed_tools: vec![],
                instructions_granted: true,
            },
        )
        .await
        .unwrap();
    assert!(crate::extensions::bindings::require_captured_instructions(
        &fixture.fixture.database,
        &fixture.request,
        "instruction-run"
    )
    .await
    .is_err());
    assert!(
        effect().await.is_err(),
        "captured provider callback cannot use re-enabled replacement reference"
    );
    assert_eq!(
        fixture.request.instruction_bundles[0].text.as_bytes(),
        original.as_bytes()
    );
}
#[tokio::test]
async fn exact_frozen_registry_binding_executes_wasm_then_revocation_denies_without_rebinding() {
    use kanto_contracts::{extension_settings::*, extensions::*};
    let mut fixture = TestProject::unaccepted().await;
    let principal = fixture.caller.principal().clone();
    let bytes=wat::parse_str(r#"(module (memory (export "memory") 1)
        (func (export "kanto_alloc") (param i32) (result i32) i32.const 1024)
        (func (export "kanto_free") (param i32 i32))
        (func (export "echo") (param i32 i32) (result i64) local.get 0 i64.extend_i32_u i64.const 32 i64.shl local.get 1 i64.extend_i32_u i64.or))"#).unwrap();
    let manifest = ExtensionManifest {
        id: "echo-extension".into(),
        name: "Echo".into(),
        version: "1".into(),
        description: None,
        author: None,
        capabilities: Default::default(),
        wasm: vec![WasmModule {
            id: "main".into(),
            path: "main.wasm".into(),
            abi: "kanto:json-v0".into(),
            permissions: Default::default(),
        }],
        contributes: ExtensionContributions {
            tools: vec![ToolContribution {
                id: "echo".into(),
                title: "Echo".into(),
                description: "Echo JSON".into(),
                parameters: json!({"type":"object"}),
                module: "main".into(),
                function: "echo".into(),
            }],
            ..Default::default()
        },
    };
    let owner =
        crate::extensions::settings::ExtensionSettings::new(fixture.fixture.database.clone());
    let caller = fixture.caller.clone();
    let installed = owner
        .install(
            &caller,
            InstallExtension {
                expected_revision: None,
                bundle: ExtensionBundle::Wasm {
                    manifest,
                    modules: vec![ModuleBytes {
                        id: "main".into(),
                        bytes,
                    }],
                },
            },
        )
        .await
        .unwrap();
    let granted = owner
        .configure(
            &caller,
            ConfigureExtension {
                reference: installed.reference,
                policy_revision: installed.policy_revision,
                enabled: true,
                allowed_tools: vec!["echo".into()],
                instructions_granted: false,
            },
        )
        .await
        .unwrap();
    fixture
        .accept("installed-run", AccessScope::FullAccess)
        .await;
    assert_eq!(
        fixture.request.tool_policy_revision,
        Some(granted.policy_revision)
    );
    let mut definitions = crate::tools::registry::builtin_tools().to_vec();
    crate::tools::registry::append_installed(&fixture.request, &mut definitions).unwrap();
    let binding = fixture.request.installed_tools[0].clone();
    assert!(definitions.contains(binding.definition()));
    let call = ToolCall {
        id: "installed-call".into(),
        name: binding.definition().name.clone(),
        arguments: json!({"marker":"界\r\n"}),
    };
    crate::runs::events::append_event(
        &fixture.fixture.database,
        "installed-run",
        &kanto_contracts::runs::AgentEvent::ToolStarted {
            call_id: call.id.clone(),
            name: call.name.clone(),
            target: None,
            presentation_json: None,
        },
    )
    .await
    .unwrap();
    let result = fixture
        .dispatch_call(false, call.clone(), None)
        .await
        .unwrap();
    assert!(result.ok, "{}", result.output);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&result.output).unwrap(),
        call.arguments
    );
    owner
        .configure(
            &caller,
            ConfigureExtension {
                reference: granted.reference,
                policy_revision: granted.policy_revision,
                enabled: false,
                allowed_tools: vec![],
                instructions_granted: false,
            },
        )
        .await
        .unwrap();
    let result = fixture
        .dispatch_call(false, call.clone(), None)
        .await
        .unwrap();
    assert!(!result.ok);
    let mut after = vec![];
    crate::tools::registry::append_installed(&fixture.request, &mut after).unwrap();
    assert_eq!(
        after[0],
        *binding.definition(),
        "current revocation must not replace frozen schema"
    );
    let mut planned = fixture.request.clone();
    planned.mode = kanto_contracts::runs::AgentRunMode::Plan;
    assert!(crate::tools::registry::append_installed(&planned, &mut vec![]).is_err());
    crate::runs::events::append_event(
        &fixture.fixture.database,
        "installed-run",
        &kanto_contracts::runs::AgentEvent::ToolResult {
            call_id: call.id.clone(),
            name: call.name.clone(),
            target: None,
            presentation_json: None,
            output: "original settled result".into(),
            ok: true,
            outcome: None,
            duration_ms: None,
        },
    )
    .await
    .unwrap();
    assert!(
        !crate::storage::db::queries::hooks::installed_tool_started(
            &fixture.fixture.database,
            "installed-run",
            &call.id,
            &call.name
        )
        .await
        .unwrap(),
        "a durable ordinary settlement prevents replay"
    );
}

#[tokio::test]
async fn captured_provider_callback_denies_current_stop_cancel_principal_and_project_revocation_without_effects(
) {
    for change in [
        Revocation::Cancel,
        Revocation::Principal,
        Revocation::Grant,
        Revocation::Stop,
    ] {
        let fixture = TestProject::new().await;
        let context = accepted_fixture::context(&fixture.resources, &fixture.caller);
        let effect = context.provider_effect_authority(&fixture.request, "effect-run");
        effect().await.unwrap();
        revoke(&fixture, change).await;
        assert!(
            effect().await.is_err(),
            "late provider callback denies {change:?}"
        );
        assert_eq!(fixture.bytes().as_bytes(), "original 日本\r\n".as_bytes());
        assert_eq!(fixture.handles.lifecycle.outstanding(), 0);
    }
}

#[path = "../../../policy/access/behavior_tests/native_effect_fixture.rs"]
mod script_effect_fixture;

#[tokio::test]
async fn exec_saved_rules_deny_before_starting_a_worker() {
    for (enabled, choice) in [(false, ToolApproval::Default), (true, ToolApproval::Off)] {
        let mut fixture = TestProject::unaccepted().await;
        let mut config = crate::configuration::service::load(
            &fixture.fixture.database,
            fixture.caller.principal(),
        )
        .await
        .unwrap();
        config.preferences.model_rules.all.codemode =
            Some(kanto_contracts::configuration::Codemode::Only);
        crate::configuration::service::save_verified(&fixture.resources, &fixture.caller, config)
            .await
            .unwrap();
        let mut saved = rule("exec");
        saved.set_approval(choice);
        if !enabled {
            saved.set_on(false);
        }
        crate::policy::settings::ToolPolicies::new(fixture.fixture.database.clone())
            .save(
                &fixture.caller,
                SaveToolPolicy {
                    expected_revision: 0,
                    policy: ToolPolicy {
                        internet: true,
                        rules: vec![saved],
                    },
                },
            )
            .await
            .unwrap();
        fixture
            .accept("script-policy", AccessScope::FullAccess)
            .await;
        let call = ToolCall {
            id: "outer".into(),
            name: "exec".into(),
            arguments: json!({"code":"1 + 1"}),
        };
        let budget = std::sync::atomic::AtomicUsize::new(0);
        script_effect_fixture::scope(
            &fixture.resources,
            &fixture.caller,
            &fixture.request,
            &fixture.run,
            async {
                let expected = crate::tools::dispatch::late_effect_authority(
                    &fixture.fixture.database,
                    &fixture.handles,
                    &fixture.request,
                    &fixture.run,
                    fixture.request.chat_id(),
                    &call,
                )()
                .await
                .unwrap_err()
                .to_string();
                let result = crate::tools::codemode::execute(
                    &fixture.fixture.database,
                    &fixture.fixture.root,
                    &fixture.credential_store,
                    &fixture.credentials,
                    &fixture.handles,
                    &fixture.request,
                    fixture.request.chat_id(),
                    &fixture.run,
                    0,
                    &call,
                    &budget,
                    crate::tools::registry::builtin_tools(),
                )
                .await;
                assert!(!result.ok);
                assert_eq!(result.output, expected);
                Ok(())
            },
        )
        .await
        .unwrap();
    }
}

/// A bot sees every built-in tool directly, so none is deferred and the model
/// gets no `tool_search`. A script must still search the whole catalog.
#[tokio::test]
async fn exec_search_works_when_every_tool_is_already_direct() {
    use kanto_contracts::configuration::Codemode;

    for mode in [Codemode::On, Codemode::Only] {
        // The source project must be outside the runtime's private data.
        let source = test_support::TestDirectory::new();
        let mut fixture =
            TestProject::unaccepted_at(Fixture::sqlite().await, source.join("project")).await;
        let mut config = crate::configuration::service::load(
            &fixture.fixture.database,
            fixture.caller.principal(),
        )
        .await
        .unwrap();
        config.preferences.model_rules.all.codemode = Some(mode);
        let agent_id = config.agents[0].id.clone();
        crate::configuration::service::save_verified(&fixture.resources, &fixture.caller, config)
            .await
            .unwrap();
        let bot = crate::bots::create(
            &fixture.fixture.database,
            fixture.caller.principal(),
            &kanto_contracts::bots::NewBot {
                name: "Search fixture".into(),
                agent_id,
                provider: "custom".into(),
                model: "fixture".into(),
                thinking_variant: "Default".into(),
                ask_first: vec![],
                tag: None,
                browser: false,
                projects: kanto_contracts::bots::BotProjects {
                    any_project: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
        // A thread keeps the bot it was given: bind the chat first, so admission resolves
        // the same identity the stored run carries.
        crate::bots::set_chat_bot(
            &fixture.fixture.database,
            fixture.caller.principal(),
            fixture.intent.chat_id,
            &bot.id,
        )
        .await
        .unwrap();
        fixture
            .accept("script-search", AccessScope::FullAccess)
            .await;
        assert_eq!(fixture.request.bot_id(), Some(bot.id.as_str()));
        assert_eq!(
            fixture.request.project_directory_id(),
            Some(fixture.id.as_str())
        );

        // Queued acceptance doesn't run startup, which provisions the copy
        // before dispatch reopens it. Use that same access-checked path here.
        Box::pin(crate::bots::grants::frozen_directory(
            &fixture.fixture.database,
            &fixture.resources.data_dir,
            fixture.caller.principal().user_id(),
            &fixture.request,
            &fixture.id,
        ))
        .await
        .expect("first FullAccess run must provision the bot's project copy");
        let copy =
            crate::bots::grants::copy_path(&fixture.resources.data_dir, &bot.id, &fixture.id);
        assert_eq!(
            std::fs::read_to_string(copy.join("file")).unwrap(),
            fixture.bytes()
        );

        let tools = crate::tools::registry::declared_tools(
            &fixture.fixture.database,
            &fixture.credentials,
            &fixture.handles.provider_operations,
            &fixture.request,
        )
        .await
        .unwrap();
        assert!(
            !tools.direct.iter().any(|tool| tool.name == "tool_search"),
            "the model's own list does not change"
        );
        assert!(tools.deferred.is_empty());
        assert!(tools.direct.iter().any(|tool| tool.name == "grep"));
        assert_eq!(crate::tools::codemode::scripting(&fixture.request), mode);
        let declared = crate::tools::codemode::expose(&fixture.request, mode, tools.direct);
        assert!(!declared.iter().any(|tool| tool.name == "tool_search"));
        #[cfg(target_os = "linux")]
        let code = "[await tools.search('grep'), await tools.search('command_output')]";
        #[cfg(not(target_os = "linux"))]
        let code = "await tools.search('grep')";
        let call = ToolCall {
            id: "outer".into(),
            name: "exec".into(),
            arguments: json!({"code": code}),
        };
        let budget = std::sync::atomic::AtomicUsize::new(0);
        script_effect_fixture::scope(
            &fixture.resources,
            &fixture.caller,
            &fixture.request,
            &fixture.run,
            async {
                let result = crate::tools::codemode::execute(
                    &fixture.fixture.database,
                    &fixture.fixture.root,
                    &fixture.credential_store,
                    &fixture.credentials,
                    &fixture.handles,
                    &fixture.request,
                    fixture.request.chat_id(),
                    &fixture.run,
                    0,
                    &call,
                    &budget,
                    &declared,
                )
                .await;
                assert!(result.ok, "{}", result.output);
                assert!(result.output.contains("file.grep"), "{}", result.output);
                #[cfg(target_os = "linux")]
                assert!(result.output.contains("shell.status"), "{}", result.output);
                Ok(())
            },
        )
        .await
        .unwrap();
    }
}

fn rule(name: &str) -> ToolRule {
    ToolRule {
        tool: name.into(),
        approval: ToolApproval::Default,
        previous_approval: None,
        projects: None,
        paths: None,
        programs: None,
        hosts: None,
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_permission_aba_after_real_lease_wait_denies_both_dispatchers_without_touching_bytes()
{
    for direct in [false, true] {
        let fixture = TestProject::new().await;
        let lease = fixture.directory.mutation_lease().unwrap();
        let probe = Probe::new(Stage::LeaseWait);
        let release = Release(probe.clone());
        fixture
            .handles
            .lifecycle
            .install_file_effect_probe(probe.clone());
        let task = fixture.dispatch(direct, None);
        reached(&probe).await;
        let owner = crate::policy::settings::ToolPolicies::new(fixture.fixture.database.clone());
        let mut denied = rule("file_patch");
        denied.set_on(false);
        let first = owner
            .save(
                &fixture.caller,
                SaveToolPolicy {
                    expected_revision: 0,
                    policy: ToolPolicy {
                        internet: true,
                        rules: vec![denied],
                    },
                },
            )
            .await
            .unwrap();
        owner
            .save(
                &fixture.caller,
                SaveToolPolicy {
                    expected_revision: first.revision,
                    policy: ToolPolicy {
                        internet: true,
                        rules: vec![rule("file_patch")],
                    },
                },
            )
            .await
            .unwrap();
        drop(lease);
        drop(release);
        let result = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        assert!(
            !result.ok,
            "A-B-A must not resurrect accepted historical revision"
        );
        assert_eq!(fixture.bytes().as_bytes(), "original 日本\r\n".as_bytes());
        assert_eq!(fixture.handles.lifecycle.outstanding(), 0);
    }
}
#[tokio::test]
async fn admitted_path_rule_is_applied_to_actual_native_read_and_edit_targets() {
    let mut fixture = TestProject::unaccepted().await;
    let owner = crate::policy::settings::ToolPolicies::new(fixture.fixture.database.clone());
    let mut read = rule("file_read");
    read.paths = Some(vec!["allowed".into()]);
    let mut write = rule("file_patch");
    write.paths = Some(vec!["allowed".into()]);
    let view = owner
        .save(
            &fixture.caller,
            SaveToolPolicy {
                expected_revision: 0,
                policy: ToolPolicy {
                    internet: true,
                    rules: vec![read, write],
                },
            },
        )
        .await
        .unwrap();
    fixture
        .accept("policy-run", AccessScope::WorkspaceWrite)
        .await;
    assert_eq!(fixture.request.tool_policy_revision, Some(view.revision));
    for (name, args) in [
        ("file_read", json!({"path":"file"})),
        (
            "file_patch",
            json!({"patch":"*** Begin Patch\n*** Add File: file\n+lost\n*** End Patch"}),
        ),
    ] {
        let call = ToolCall {
            id: format!("call-{name}"),
            name: name.into(),
            arguments: args,
        };
        let result = lease::scope(
            Some((fixture.id.clone(), fixture.directory.clone())),
            async {
                Ok::<_, anyhow::Error>(
                    crate::tools::orchestrator::execute_in_store(
                        &fixture.fixture.database,
                        &fixture.fixture.root,
                        &fixture.credential_store,
                        &fixture.credentials,
                        &fixture.handles,
                        &fixture.request,
                        1,
                        "policy-run",
                        0,
                        &call,
                        &[],
                        crate::tools::web_fetch::public_only,
                    )
                    .await,
                )
            },
        )
        .await
        .unwrap();
        assert!(!result.ok);
        assert!(!result.output.contains("original 日本"));
        assert_eq!(fixture.bytes(), "original 日本\r\n");
    }
}
#[tokio::test]
async fn in_memory_policy_capture_cannot_replace_the_stored_revision() {
    let fixture = TestProject::new().await;
    let mut forged = fixture.request.clone();
    forged.tool_policy_revision = Some(999);
    let call = ToolCall {
        id: "forged".into(),
        name: "file_patch".into(),
        arguments: json!({"patch":"*** Begin Patch\n*** Add File: file\n+lost\n*** End Patch"}),
    };
    let result = lease::scope(
        Some((fixture.id.clone(), fixture.directory.clone())),
        async {
            Ok::<_, anyhow::Error>(
                execute(
                    &fixture.fixture.database,
                    &fixture.fixture.root,
                    &fixture.handles,
                    &fixture.credentials,
                    &forged,
                    1,
                    "effect-run",
                    &call,
                )
                .await,
            )
        },
    )
    .await
    .unwrap();
    assert!(!result.ok);
    assert_eq!(fixture.bytes(), "original 日本\r\n");
}
