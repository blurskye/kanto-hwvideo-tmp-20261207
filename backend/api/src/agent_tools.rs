//! Adapts runtime tool operations to the API's request-scoped resources and result types.
//! `declared_tools`, `definitions`, `execute` and `execute_in_store` are the
//! internal entry points used by API callers and tests.
//! It does not define tools or implement their dispatch rules;
//! `kanto_runtime::tools` owns those behaviors.

use dioxus::prelude::ServerFnError;
pub(crate) use kanto_runtime::policy::access::PLAN_TOOLS;
#[cfg(test)]
pub(crate) use kanto_runtime::runs::workers::delegation_tool;
pub(crate) use kanto_runtime::tools::presentation::{
    complete_presentation, inference_output, outcome, presentation, string_arg,
};
#[cfg(test)]
pub(crate) use kanto_runtime::tools::presentation::{
    display_tool_name, presentation_arguments, tool_target,
};
pub(crate) use kanto_runtime::tools::presentation::{failed, missing, ok};
#[cfg(test)]
pub(crate) use kanto_runtime::tools::registry::builtin_tools;

#[cfg(feature = "server")]
pub(crate) use kanto_runtime::policy::cancellation_policy;

use kanto_contracts::tools::ProjectToolResult;

#[cfg(all(test, feature = "server", unix))]
mod codemode_tests;
#[cfg(test)]
mod execution_tests;

/// The dioxus-typed result helper stays in the API.
fn server_result(
    result: Result<ProjectToolResult, dioxus::prelude::ServerFnError>,
) -> ProjectToolResult {
    result.unwrap_or_else(|error| failed(error.to_string()))
}

pub(crate) async fn declared_tools(
    request: &crate::agent_runtime::AdmittedRunRequest,
) -> anyhow::Result<Vec<kanto_contracts::providers::wire::ToolDefinition>> {
    let store = crate::resources::store().await?;
    let credentials = crate::resources::credentials()?;
    Ok(kanto_runtime::tools::registry::declared_tools(
        &store.database,
        &credentials,
        &store.provider_operations,
        request,
    )
    .await?
    .all())
}

pub(crate) async fn definitions(
    request: &crate::agent_runtime::AdmittedRunRequest,
) -> anyhow::Result<Vec<kanto_contracts::providers::wire::ToolDefinition>> {
    let store = crate::resources::store().await?;
    let credentials = crate::resources::credentials()?;
    kanto_runtime::tools::registry::definitions(
        &store.database,
        &credentials,
        &store.provider_operations,
        request,
    )
    .await
}

/// The run loop's tool entry point. Two arms stay here until their owners move.
#[cfg(feature = "server")]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute(
    request: &crate::agent_runtime::AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    depth: i64,
    call: &kanto_contracts::providers::wire::ToolCall,
    script_calls: &std::sync::atomic::AtomicUsize,
    declared: &[kanto_contracts::providers::wire::ToolDefinition],
) -> ProjectToolResult {
    orchestrator(
        request,
        chat_id,
        run_id,
        depth,
        call,
        script_calls,
        declared,
    )
    .await
}

/// The orchestrator adapter with the explicit composition resources; the
/// background run loop and the API's execution tests supply them directly.
#[cfg(feature = "server")]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_in_store(
    resources: &crate::resources::RuntimeResources,
    request: &crate::agent_runtime::AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    depth: i64,
    call: &kanto_contracts::providers::wire::ToolCall,
) -> ProjectToolResult {
    let declared = match kanto_runtime::tools::registry::definitions(
        &resources.store.database,
        &resources.credentials,
        &resources.store.provider_operations,
        request,
    )
    .await
    {
        Ok(definitions) => definitions,
        Err(error) => return failed(error.to_string()),
    };
    kanto_runtime::tools::orchestrator::execute_in_store(
        &resources.store.database,
        &resources.data_dir,
        &resources.credential_store,
        &resources.credentials,
        &resources.handles,
        request,
        chat_id,
        run_id,
        depth,
        call,
        &declared,
        kanto_runtime::tools::web_fetch::public_only,
    )
    .await
}

#[cfg(feature = "server")]
#[allow(clippy::too_many_arguments)]
async fn orchestrator(
    request: &crate::agent_runtime::AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    depth: i64,
    call: &kanto_contracts::providers::wire::ToolCall,
    script_calls: &std::sync::atomic::AtomicUsize,
    declared: &[kanto_contracts::providers::wire::ToolDefinition],
) -> ProjectToolResult {
    let resources = match crate::resources::current() {
        Ok(resources) => resources,
        Err(error) => return failed(error.to_string()),
    };
    kanto_runtime::tools::orchestrator::execute(
        &resources.store.database,
        &resources.data_dir,
        &resources.credential_store,
        &resources.credentials,
        &resources.handles,
        request,
        chat_id,
        run_id,
        depth,
        call,
        script_calls,
        declared,
        kanto_runtime::tools::web_fetch::public_only,
    )
    .await
}

#[cfg(test)]
mod tests {
    use crate::app_store::StoredAgent;
    use kanto_contracts::providers::wire::ToolCall;
    use serde_json::json;

    #[tokio::test]
    async fn tool_policy_ignores_model_supplied_presentation_and_risk() {
        use kanto_contracts::tools::ToolCancellation;
        for (name, expected) in [
            ("file_read", ToolCancellation::DropReadOnly),
            ("glob", ToolCancellation::DropReadOnly),
            ("file_patch", ToolCancellation::Settle),
            ("command_run", ToolCancellation::Settle),
            ("subagent_start", ToolCancellation::Settle),
            ("todo_write", ToolCancellation::Settle),
            ("memory", ToolCancellation::Settle),
            ("ask_memory", ToolCancellation::Settle),
            ("tell_memory", ToolCancellation::Settle),
        ] {
            let call = crate::provider_client::ToolCall {
                id: "test".into(),
                name: name.into(),
                arguments: serde_json::json!({"kind":"read","cancellation":"drop_read_only"}),
            };
            assert_eq!(super::cancellation_policy(&call).await, expected);
        }
    }

    use super::*;
    use crate::resources::RuntimeResourceScope;

    #[tokio::test]
    async fn plan_mode_declares_only_read_only_tools_and_never_writers() {
        let request: crate::agent_runtime::AdmittedRunRequest = serde_json::from_value(
            serde_json::json!({"chat_id":1,"prompt":"x","instructions":"rules","mode":"plan","access_scope":"workspace_write","execution_principal":"owner","tool_policy_revision":0}),
        )
        .unwrap();
        let store = kanto_runtime::storage::installed::DurableStore::connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,1,1)")
            .execute(store.database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
        let data_dir =
            std::env::temp_dir().join(format!("kanto-agent-tools-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&data_dir).unwrap();
        let resources = crate::resources::RuntimeResources::from_store(store, &data_dir).unwrap();
        let names = resources
            .scope(declared_tools(&request))
            .await
            .unwrap()
            .into_iter()
            .map(|tool| tool.name)
            .collect::<Vec<_>>();
        assert!(names.iter().any(|name| name == "propose_plan"));
        assert!(names.iter().any(|name| name == "file_read"));
        for forbidden in [
            "file_patch",
            "command_run",
            "todo_write",
            "memory",
            "subagent_start",
            "create_project",
            "create_task",
        ] {
            assert!(
                !names.iter().any(|name| name == forbidden),
                "{forbidden} must not be declared in plan mode"
            );
        }
        assert!(!PLAN_TOOLS.contains(&"file_patch"));
    }

    #[test]
    fn plan_markdown_requires_an_objective_and_steps_and_renders_the_work() {
        let plan = kanto_runtime::tools::presentation::plan_markdown(&json!({
            "objective": "Add retry to the uploader",
            "steps": [
                {"action": "Wrap the upload call", "files": ["src/upload.rs"], "verification": "cargo test -p upload"},
                {"action": "Handle cancellation"}
            ],
            "risks": "The time limit isn't set."
        }))
        .unwrap();
        assert!(plan.starts_with("## Objective"));
        assert!(plan.contains("1. Wrap the upload call"));
        assert!(plan.contains("2. Handle cancellation"));
        assert!(plan.contains("   - Files: src/upload.rs"));
        assert!(plan.contains("   - Verify: cargo test -p upload"));
        assert!(plan.contains("## Risks / open decisions"));
        assert!(kanto_runtime::tools::presentation::plan_markdown(
            &json!({"objective": "x", "steps": []})
        )
        .is_none());
        assert!(kanto_runtime::tools::presentation::plan_markdown(
            &json!({"steps": [{"action": "x"}]})
        )
        .is_none());
        assert!(kanto_runtime::tools::presentation::plan_markdown(
            &json!({"objective": "", "steps": [{"action": "x"}]})
        )
        .is_none());
    }

    #[test]
    fn outcomes_distinguish_nonzero_commands_from_tool_failures() {
        use kanto_contracts::{
            runs::ToolOutcome,
            tools::project::{CommandOutcome, CommandStatus, ProjectToolDetails},
        };
        let result = ProjectToolResult {
            ok: false,
            output: "tests failed".into(),
            sources: None,
            project_details: Some(ProjectToolDetails::Command(CommandOutcome {
                scope: "test".into(),
                status: CommandStatus::Exited,
                exit_code: Some(1),
                signal: None,
                stdout_bytes: 0,
                stderr_bytes: 0,
                output_lossy: false,
                output_truncated: false,
                cleanup_confirmed: true,
            })),
        };
        assert_eq!(outcome(&result), ToolOutcome::CommandExitNonzero);
        assert_eq!(outcome(&failed("bad path")), ToolOutcome::Failure);
        assert_eq!(outcome(&ok("done")), ToolOutcome::Success);
    }

    #[test]
    fn presentation_targets_use_declared_arguments() {
        let call = ToolCall {
            id: "call".into(),
            name: "subagent_start".into(),
            arguments: serde_json::json!({"agent_id":"review","task":"Inspect the diff"}),
        };
        assert_eq!(tool_target(&call).as_deref(), Some("review"));
        assert_eq!(display_tool_name("provider__opaque_tool"), "Opaque tool");
    }

    #[test]
    fn durable_presentation_arguments_are_bounded() {
        let arguments = json!({"content": "x".repeat(20_000), "path": "src/lib.rs"});
        let bounded = presentation_arguments(&arguments);
        assert_eq!(bounded["content"], "<20000 bytes>");
        assert_eq!(bounded["path"], "<10 bytes>");
        assert!(serde_json::to_vec(&bounded).unwrap().len() < 1_000);

        let long_key = json!({("x".repeat(20_000)): true});
        let many_keys = (0..2_000)
            .map(|number| (format!("field_{number}"), json!(true)))
            .collect::<serde_json::Map<_, _>>();
        for arguments in [long_key, serde_json::Value::Object(many_keys)] {
            assert_eq!(
                presentation_arguments(&arguments),
                json!("Arguments omitted because they exceed 16 KB.")
            );
        }
    }

    #[test]
    fn delegation_advertises_every_subagent_profile_even_without_a_model() {
        let agent = StoredAgent {
            tools: None,
            id: "review".into(),
            name: "Review".into(),
            is_main_agent: false,
            is_subagent: true,
            description: "Review changes".into(),
            icon: "agent".into(),
            provider: String::new(),
            model: String::new(),
            model_selection: None,
            default_thinking_variant: "Default".into(),
            prompt: String::new(),
            tail: None,
        };
        let mut hidden = agent.clone();
        hidden.id = "main".into();
        hidden.is_subagent = false;
        let tool = delegation_tool(&[agent, hidden]).unwrap();
        assert_eq!(
            tool.parameters["properties"]["agent_id"]["enum"],
            json!(["review"])
        );
    }

    #[test]
    fn delegation_tool_exposes_subagent_choice_and_usage_hint() {
        let definition = delegation_tool(&[StoredAgent {
            tools: None,
            id: "review".into(),
            name: "Review agent".into(),
            is_main_agent: false,
            is_subagent: true,
            description: "Review risky diffs".into(),
            icon: "agent".into(),
            provider: "provider".into(),
            model: "model".into(),
            model_selection: None,
            default_thinking_variant: "Default".into(),
            prompt: "Find regressions".into(),
            tail: None,
        }])
        .unwrap();

        assert_eq!(definition.name, "subagent_start");
        assert!(definition.description.contains("Review risky diffs"));
        assert_eq!(
            definition.parameters["properties"]["agent_id"]["enum"],
            serde_json::json!(["review"])
        );
    }
}
