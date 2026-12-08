//! Codemode: the `exec` tool runs JavaScript on QuickJS and calls the run's tools.
//! This module owns the setting, what the model is offered, and the `exec` executor.
mod exec;
pub use exec::execute;
#[cfg(target_os = "linux")]
pub(crate) use exec::trim_audit;
pub(crate) use exec::{inference_output, inner, saved_todos};

use kanto_contracts::providers::wire::ToolDefinition;

pub(crate) fn scripting(
    request: &crate::runs::context::AdmittedRunRequest,
) -> kanto_contracts::configuration::Codemode {
    use kanto_contracts::configuration::Codemode;
    // Sender grants, memory workers and planning expose direct tools only.
    if request.connector_delegation.is_some()
        || request.memory_worker
        || request.mode == kanto_contracts::runs::AgentRunMode::Plan
    {
        return Codemode::Off;
    }
    request
        .configuration
        .as_ref()
        .map_or(Codemode::Off, |c| c.preferences.model_rules.all.codemode())
}

pub(crate) async fn available_mode(
    database: &crate::storage::db::Database,
    request: &crate::runs::context::AdmittedRunRequest,
) -> anyhow::Result<kanto_contracts::configuration::Codemode> {
    use kanto_contracts::configuration::Codemode;
    let mode = scripting(request);
    if mode == Codemode::Off {
        return Ok(mode);
    }
    let call = kanto_contracts::providers::wire::ToolCall {
        id: String::new(),
        name: "exec".into(),
        arguments: serde_json::Value::Null,
    };
    if crate::policy::access::require_tool(request, &call).is_err() {
        return Ok(Codemode::Off);
    }
    let policy = crate::policy::settings::ToolPolicies::new(database.clone())
        .snapshot(
            request
                .execution_principal()
                .ok_or_else(|| anyhow::anyhow!("Run has no tool authority."))?,
            request.project_directory_id(),
            request.tool_policy_revision.unwrap_or(0),
        )
        .await?;
    // Exec itself has no file, command or network target. Its host calls
    // still check their own measured effects at dispatch.
    let effect = crate::policy::settings::MeasuredEffect {
        project: request.project_directory_id(),
        path: None,
        program: None,
        host: None,
        path_confined: false,
        program_confined: false,
        network_confined: false,
    };
    Ok(
        if crate::policy::settings::intersect(&policy, "exec", &effect).is_ok() {
            mode
        } else {
            Codemode::Off
        },
    )
}

pub(crate) fn expose(
    request: &crate::runs::context::AdmittedRunRequest,
    mode: kanto_contracts::configuration::Codemode,
    mut tools: Vec<ToolDefinition>,
) -> Vec<ToolDefinition> {
    use kanto_contracts::configuration::Codemode;
    if mode == Codemode::Off {
        return tools;
    }
    let signatures = super::namespaces::prompt(request.bot_id.is_some(), &tools);
    if mode == Codemode::Only {
        tools.clear();
    }
    let description = format!(
        "Run JavaScript with QuickJS.\n{signatures}\nEach call starts fresh; keep what you need in files or in the call's output.\nTop-level await works; use Promise.all for parallel tool calls.\nPass an options object with the tool's JSON parameter names; use string shorthand only where shown.\nResults are text; errors throw. Console output and the final expression are returned (30000 characters).\nUse tools.search for more tools and arguments; only host tools can access the machine. Memory is limited to 256 MB; CPU budget is 60 seconds excluding waits."
    );
    tools.push(super::registry::tool("exec", &description, serde_json::json!({
        "type":"object", "properties":{
            "code":{"type":"string","minLength":1,"description":format!("JavaScript source, up to {} bytes.", crate::codemode::MAX_CODE)},
            "timeout_seconds":{"type":"integer","minimum":1,"maximum":exec::MAX_TIMEOUT_SECONDS,"default":1200,"description":"Overall deadline in seconds, excluding time waiting for the user to answer."}
        },"required":["code"],"additionalProperties":false
    })));
    tools
}

#[cfg(test)]
mod tests {
    use super::expose;
    use crate::tools::registry::builtin_tools;
    use kanto_contracts::configuration::Codemode;
    use serde_json::json;

    #[test]
    fn only_offers_exec_with_compact_js_signatures() {
        let request = serde_json::from_value(json!({
            "chat_id": 1,
            "prompt": "fixture",
            "execution_principal": "owner",
            "access_scope": "full_access"
        }))
        .unwrap();
        let tools = builtin_tools().to_vec();
        let exposed = expose(&request, Codemode::Only, tools.clone());
        assert_eq!(exposed.len(), 1);
        assert_eq!(exposed[0].name, "exec");
        assert!(exposed[0]
            .description
            .contains("file.read(path | {path, offset?, limit?}): Promise<string>"));
        assert!(!exposed[0].description.contains("file.grep"));
        assert!(!exposed[0].description.contains("\"properties\""));
        let direct = expose(&request, Codemode::Off, tools.clone());
        assert_eq!(direct, tools);
    }
}
