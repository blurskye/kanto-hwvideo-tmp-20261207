//! Access restrictions for the native adapter. Exact dispatch semantics, not a
//! tool-name regex or cwd sandbox. Unknown/external effects require FullAccess;
//! restricted chat commands use the platform's sandbox when supported.
use crate::execution::command_platform::{self, CommandLane, Platform};
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::Database;
use kanto_contracts::providers::wire::ToolCall;
use kanto_contracts::runs::{access::AccessScope, AgentRunMode, RunLifecycleState};

pub(crate) const UNKNOWN_SCOPE: &str =
    "This run's access level is unknown. Send a new message and choose access.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Effect {
    Inspection,
    ScopedFileEdit,
    AppMutation,
    ResourceCreation,
    Delegation,
    /// exec: a script whose every tool call is checked on its own.
    Script,
    Network,
    SandboxedCommand,
    HostCommand,
    UnconfinedExternal,
}

/// Only these concrete native executors are known to honor the given boundary.
/// New dispatch arms must be classified here or remain unavailable to restricted
/// runs. Project files use Directory's descriptor-relative NOFOLLOW operations.
pub(crate) fn tool_effect(name: &str) -> Effect {
    match name {
        crate::tools::schedule_outcome::NAME
        | "ask_user"
        | "show"
        | "list_projects"
        | "project_list"
        | "project_open"
        | "project_diff"
        | "glob"
        | "grep"
        | "file_read"
        | "read_attachment"
        | "tool_search" => Effect::Inspection,
        // Rename writes; call_effect narrows the other operations to reads.
        "lsp" => Effect::Inspection,
        "file_patch" | "file_write" => Effect::ScopedFileEdit,
        "set_chat_project" | "propose_plan" | "todo_write" | "memory" | "tell_memory" => {
            Effect::AppMutation
        }
        "create_project" | "create_task" => Effect::ResourceCreation,
        // ask_memory waits for the memory agent's answer, like a foreground subagent.
        "subagent_start" | "ask_memory" | "start_workflow" | crate::runs::project_agent::NAME => {
            Effect::Delegation
        }
        "list_workflows" | "load_workflow" => Effect::Inspection,
        "save_workflow" => Effect::AppMutation,
        // A browser can reach any public page and act on it, so it needs the network scope.
        "web_fetch" | "web_search" | "generate_media" | "browser" => Effect::Network,
        // Reads only: parallel-safe and cancelled without side effects.
        "subagent_list" => Effect::Inspection,
        // Changes a run's state, so these never run beside other calls.
        "subagent_stop" | "subagent_message" => Effect::AppMutation,
        "desktop" => Effect::AppMutation,
        "command_run" => Effect::SandboxedCommand,
        "command_output" | "command_list" | "todo_list" | "secret_list" => Effect::Inspection,
        "command_stop" => Effect::AppMutation,
        // The script itself reaches nothing; each inner call carries its own effect.
        "exec" => Effect::Script,
        name if crate::tools::registry::provider_web_tool(name) => Effect::Network,
        // Includes other exported provider tools and MCP/extensions.
        // Names/descriptions/claimed risk are not proof of physical enforcement.
        _ => Effect::UnconfinedExternal,
    }
}

pub(crate) fn permits(scope: AccessScope, effect: Effect) -> bool {
    match effect {
        Effect::Inspection | Effect::Delegation | Effect::Script | Effect::SandboxedCommand => true,
        Effect::ScopedFileEdit | Effect::AppMutation | Effect::HostCommand | Effect::Network => {
            scope != AccessScope::ReadOnly
        }
        Effect::ResourceCreation | Effect::UnconfinedExternal => scope.permits_unconfined_tools(),
    }
}

/// The effect of one call. `tool_effect` is the most the tool can do; a
/// generate_media call that only lists models is an inspection.
pub(crate) fn call_effect(call: &ToolCall) -> Effect {
    if call.name == "generate_media" && crate::tools::generate_media::only_lists(&call.arguments) {
        Effect::Inspection
    } else if is_rename(call) {
        Effect::ScopedFileEdit
    } else {
        tool_effect(&call.name)
    }
}

/// The lsp tool's one operation that changes files.
pub(crate) fn is_rename(call: &ToolCall) -> bool {
    call.name == "lsp"
        && call
            .arguments
            .get("operation")
            .and_then(serde_json::Value::as_str)
            == Some("rename")
}

pub(crate) const MAX_PARALLEL_TOOL_CALLS: usize = 8;

/// Scheduling only; authorization and cancellation still use their normal gates.
pub(crate) fn parallel_safe(call: &ToolCall) -> bool {
    match call_effect(call) {
        // ask_user and the interactive pieces wait on the person, and command_output
        // advances a job's read cursor, and direct tool_search loads tools.
        Effect::Inspection => {
            !(matches!(
                call.name.as_str(),
                "ask_user" | "command_output" | "tool_search"
            ) || asks_person(call))
        }
        // A generation spends money, and browser calls share one page, so both run alone.
        Effect::Network => !matches!(call.name.as_str(), "generate_media" | "browser"),
        Effect::Delegation => call
            .arguments
            .get("background")
            .is_none_or(|v| v.as_bool() == Some(false)),
        _ => memory_read(call),
    }
}

/// A `show` call whose piece waits for the person's answer.
pub(crate) fn asks_person(call: &ToolCall) -> bool {
    call.name == "show"
        && matches!(
            call.arguments
                .get("kind")
                .and_then(serde_json::Value::as_str),
            Some("choices" | "form")
        )
}

/// File search and record search/view are inspections in their respective modes.
fn memory_inspection(request: &AdmittedRunRequest, call: &ToolCall) -> bool {
    memory_read(call)
        && request.memory_settings.as_ref().is_some_and(|memory| {
            let bot = request.memory_bot_id().is_some() && request.connector_delegation.is_none();
            (request.memory_worker && (bot || memory.settings.layers.agent))
                || ((bot || memory.settings.layers.file) && call.arguments["operation"] == "search")
        })
}

/// Memory search and view only read, so they run beside other reads. Save,
/// update and forget write and keep their order.
pub(crate) fn memory_read(call: &ToolCall) -> bool {
    call.name == "memory"
        && matches!(
            call.arguments
                .get("operation")
                .and_then(serde_json::Value::as_str),
            Some("search" | "view")
        )
}

pub(crate) fn captured(request: &AdmittedRunRequest) -> anyhow::Result<AccessScope> {
    request
        .access_scope
        .ok_or_else(|| anyhow::anyhow!(UNKNOWN_SCOPE))
}

pub(crate) fn require_effect(scope: AccessScope, effect: Effect) -> anyhow::Result<()> {
    anyhow::ensure!(
        permits(scope, effect) || effect != Effect::ResourceCreation,
        "Access {} can't create projects or tasks; that needs full access. No action was taken.",
        scope.as_str()
    );
    anyhow::ensure!(
        permits(scope, effect) || effect != Effect::HostCommand,
        "Read only can't run commands outside the sandbox. Choose another access level."
    );
    if permits(scope, effect) {
        return Ok(());
    }
    let message = match effect {
        Effect::ScopedFileEdit => {
            "Read only can't edit files. Choose Workspace write or Full access."
        }
        Effect::AppMutation => "Read only can't save changes. Choose another access level.",
        Effect::Network => "Read only can't use the internet. Choose another access level.",
        Effect::UnconfinedExternal => {
            "This tool needs Auto-review or Full access. Choose another access level."
        }
        _ => "This action needs another access level.",
    };
    anyhow::bail!("{message}")
}

pub(crate) fn require_run_effect(
    request: &AdmittedRunRequest,
    effect: Effect,
) -> anyhow::Result<()> {
    require_effect(captured(request)?, effect)?;
    anyhow::ensure!(
        effect != Effect::Network || request.internet,
        "Internet access is turned off."
    );
    Ok(())
}

pub(crate) fn command_effect(request: &AdmittedRunRequest) -> Effect {
    command_effect_for(Platform::CURRENT, request.bot_id().is_some())
}

fn command_effect_for(platform: Platform, bot: bool) -> Effect {
    if matches!(
        command_platform::select(platform, Some(AccessScope::ReadOnly), bot),
        Ok(CommandLane::Bubblewrap | CommandLane::Seatbelt)
    ) {
        Effect::SandboxedCommand
    } else {
        // A bot's engine may be the host or may have a writable private home.
        Effect::HostCommand
    }
}

fn require_command(platform: Platform, scope: AccessScope, bot: bool) -> anyhow::Result<()> {
    require_effect(scope, command_effect_for(platform, bot))?;
    command_platform::select(platform, Some(scope), bot)?;
    Ok(())
}

pub(crate) fn require_tool(request: &AdmittedRunRequest, call: &ToolCall) -> anyhow::Result<()> {
    anyhow::ensure!(
        crate::policy::access::permits_agent_tool(request, &call.name),
        "Tool was not allowed for this agent."
    );
    if let Some(authority) = &request.connector_delegation {
        if call.name == "memory" && crate::policy::connector_delegation::permits_memory(request) {
            // Thread-scoped records need no file grant or write access.
            return Ok(());
        }
        crate::policy::connector_delegation::require_tool(authority, call)?;
    }
    if request.mode == AgentRunMode::Plan {
        anyhow::ensure!(
            crate::policy::access::PLAN_TOOLS.contains(&call.name.as_str()),
            "Planning mode cannot execute this tool."
        );
    }
    if call.name == "command_run" {
        return require_command(
            Platform::CURRENT,
            captured(request)?,
            request.bot_id().is_some(),
        );
    }
    let effect = if memory_inspection(request, call) {
        Effect::Inspection
    } else {
        call_effect(call)
    };
    require_run_effect(request, effect)
}

pub(crate) fn require_child(
    parent: &AdmittedRunRequest,
    child: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    anyhow::ensure!(parent.connector_delegation.is_none() && child.connector_delegation.is_none(),
        "Connector sender-scoped child enforcement is unavailable; delegated input cannot create a worker or expand grants.");
    let parent_scope = captured(parent)?;
    let child_scope = captured(child)?;
    anyhow::ensure!(
        parent.mode != AgentRunMode::Plan,
        "Planning mode cannot delegate execution."
    );
    anyhow::ensure!(
        parent_scope.permits_child(child_scope)
            && parent.execution_principal.as_deref().is_some_and(|p| !p.is_empty())
            && parent.execution_principal == child.execution_principal
            && parent.project_directory_id == child.project_directory_id,
        "Child authority must retain the parent's principal and project with equal or narrower access."
    );
    Ok(())
}

/// Recheck the DURABLE run's current grants, cancellation and immutable scope
/// before tools, including direct executor and exec entry points. A wider in-memory
/// request cannot override the restriction persisted at admission.
/// Which run state an effect requires. A background command outlives the run
/// that accepted it, so only the run-status check differs; every grant check stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunStatusRequirement {
    Running,
    BackgroundCommand,
}

pub(crate) async fn require_bound(
    database: &Database,
    request: &AdmittedRunRequest,
    run_id: &str,
    chat_id: i64,
) -> anyhow::Result<()> {
    require_bound_for(
        database,
        request,
        run_id,
        chat_id,
        RunStatusRequirement::Running,
    )
    .await
}

pub(crate) async fn require_bound_for(
    database: &Database,
    request: &AdmittedRunRequest,
    run_id: &str,
    chat_id: i64,
    status_requirement: RunStatusRequirement,
) -> anyhow::Result<()> {
    let (status, stored, _, _, _) = crate::runs::service::load_execution(database, run_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("This run no longer has access. Nothing was done."))?;
    anyhow::ensure!(
        status_requirement == RunStatusRequirement::BackgroundCommand
            || status == RunLifecycleState::Running,
        "Run stopped; no new effect was started."
    );
    anyhow::ensure!(
        !crate::storage::db::queries::runs::cancellation::is_cancelled(database, run_id).await?,
        "Run cancelled; no new effect was started."
    );
    anyhow::ensure!(
        stored.connector_delegation == request.connector_delegation,
        "Effect does not match the run's frozen connector authority. No action was taken."
    );
    crate::schedules::admission::require_current_effect(database, run_id).await?;
    if stored.connector_delegation.is_some() {
        if let Some(reason) = crate::runs::service::incomplete_snapshot_reason(&stored) {
            anyhow::bail!("{reason}");
        }
        Box::pin(crate::policy::connector_delegation::require_bound(
            database, &stored, run_id,
        ))
        .await?;
    } else if let Some(reason) =
        crate::runs::service::current_authority_denial(database, run_id, &stored).await?
    {
        anyhow::bail!("{reason}");
    }
    #[cfg(unix)]
    if let Ok(Some(directory)) = crate::projects::lease::selected_id() {
        anyhow::ensure!(
            stored.project_directory_id.as_deref() == if crate::projects::lease::is_container_home(&directory) {
                None
            } else {
                Some(directory.as_str())
            },
            "Effect project does not match the run's durable directory binding. No action was taken."
        );
    }
    anyhow::ensure!(
        chat_id > 0
            && stored.chat_id == chat_id
            && request.chat_id == chat_id
            && stored.execution_principal == request.execution_principal
            && stored.allowed_tools == request.allowed_tools
            && stored.internet == request.internet
            && stored.worktree == request.worktree
            && captured(&stored)? == captured(request)?
            && stored.mode == request.mode,
        "Effect does not match the run's frozen authority. No action was taken."
    );
    Ok(())
}

/// Persist a next-send preference through a verified caller, changing ONLY
/// access_scope. Transport owners must call this rather than saving a stale
/// model/agent selection to change access. Existing admitted runs are untouched.
pub async fn save_chat_access(
    resources: &crate::resources::RuntimeResources,
    caller: &crate::identity::caller::AuthenticatedCaller,
    chat_id: i64,
    scope: AccessScope,
) -> anyhow::Result<()> {
    use crate::storage::db::queries::conversations::runtime_selections as preferences;
    use crate::storage::db::queries::runs::chat_admission;
    anyhow::ensure!(
        chat_id > 0 && caller.runtime_matches(resources),
        "Chat access preference is not authorized."
    );
    let mut tx = resources.store.database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    anyhow::ensure!(
        chat_admission::lock_chat(&mut tx, chat_id).await?,
        "Chat was not found."
    );
    anyhow::ensure!(
        preferences::access_preference_authorized(&mut tx, chat_id, caller.principal().user_id(),)
            .await?,
        "Chat access preference is no longer authorized."
    );
    anyhow::ensure!(
        preferences::initialize_runtime_for_access(&mut tx, chat_id).await?,
        "Choose a model first. Access is saved when you send the first message."
    );
    chat_admission::save_access_scope(&mut tx, chat_id, scope).await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) fn context(scope: AccessScope, request: &AdmittedRunRequest) -> &'static str {
    let sandbox = command_effect(request) == Effect::SandboxedCommand;
    match scope {
        AccessScope::ReadOnly if !sandbox => "Access: Read only. Inspect allowed files and information; do not edit files or run commands.",
        AccessScope::WorkspaceWrite if !sandbox => "Access: Workspace write. Edit project files and use the web when allowed. Follow the command restrictions for this run.",
        AccessScope::ReadOnly => "Access: Read only. Inspect allowed files and run sandboxed commands. Commands can't change the project.",
        AccessScope::WorkspaceWrite => "Access: Workspace write. Edit project files and run sandboxed commands. Commands can write only in the project and temporary folder.",
        AccessScope::AutoReview => "Access: Auto-review. Commands are not sandboxed. The reviewer checks commands outside the project and other risky commands. If blocked, continue without the command.",
        AccessScope::FullAccess => "Access: Full access. Commands are not sandboxed. Existing project and account permissions still apply.",
    }
}

#[cfg(test)]
mod behavior_tests;

#[cfg(all(unix, feature = "test-support"))]
#[path = "access/behavior_tests/native_effect_fixture.rs"]
pub mod native_effect_fixture;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_gate_and_selection_never_launch_restricted_commands() {
        use AccessScope::*;
        let platform = Platform::Windows;
        let effect = command_effect_for(platform, false);
        assert_eq!(effect, Effect::HostCommand);
        assert!(require_command(platform, ReadOnly, false).is_err());
        assert!(require_effect(WorkspaceWrite, Effect::ScopedFileEdit).is_ok());
        let refusal = require_command(platform, WorkspaceWrite, false).unwrap_err();
        assert!(refusal.is::<command_platform::SandboxUnavailable>());
        let result = crate::tools::presentation::failed_with_error(refusal);
        assert!(!result.ok);
        assert_eq!(
            result.output,
            "Commands need Auto-review or Full access on Windows for now."
        );
        assert_eq!(
            serde_json::to_value(result.project_details).unwrap()["refusal"]["type"],
            "SANDBOX_UNAVAILABLE"
        );
        for scope in [AutoReview, FullAccess] {
            assert!(require_command(platform, scope, false).is_ok());
            assert_eq!(
                command_platform::select(platform, Some(scope), false),
                Ok(CommandLane::Host)
            );
        }
    }

    #[test]
    fn read_only_refusals_name_what_was_blocked() {
        assert_eq!(
            require_effect(AccessScope::ReadOnly, Effect::ScopedFileEdit)
                .unwrap_err()
                .to_string(),
            "Read only can't edit files. Choose Workspace write or Full access."
        );
    }

    #[test]
    fn restricted_effect_matrix_is_closed_for_unknown_and_shell_effects() {
        use AccessScope::*;
        use Effect::*;
        for scope in [ReadOnly, WorkspaceWrite, AutoReview, FullAccess] {
            assert!(permits(scope, Inspection));
            assert!(permits(scope, Delegation));
            assert_eq!(permits(scope, AppMutation), scope != ReadOnly);
            assert_eq!(permits(scope, ScopedFileEdit), scope != ReadOnly);
            assert_eq!(tool_effect("command_run"), SandboxedCommand);
            assert!(permits(scope, SandboxedCommand));
            assert_eq!(permits(scope, HostCommand), scope != ReadOnly);
            assert_eq!(permits(scope, Network), scope != ReadOnly);
            assert_eq!(
                permits(scope, ResourceCreation),
                matches!(scope, AutoReview | FullAccess)
            );
            assert_eq!(
                permits(scope, UnconfinedExternal),
                matches!(scope, AutoReview | FullAccess)
            );
            for name in [
                "web_fetch",
                "web_search",
                "browser",
                "generate_media",
                "zai__web_reader",
                "kimi__fetch_url",
                "gemini__web_fetch",
                "anthropic__web_fetch",
                "zai__web_search",
                "kimi__web_search",
                "gemini__web_search",
                "anthropic__web_search",
                "openai__web_search",
                "xai__web_search",
            ] {
                assert_eq!(tool_effect(name), Network, "{name}");
                assert_eq!(
                    permits(scope, tool_effect(name)),
                    scope != ReadOnly,
                    "{name}"
                );
            }
            for name in [
                "create_project",
                "create_task",
                "provider_reader",
                "mcp_read_file",
                "extension_inspect",
                "provider_search",
                "new_builtin",
            ] {
                assert_eq!(
                    permits(scope, tool_effect(name)),
                    matches!(scope, AutoReview | FullAccess),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn builtin_effects_follow_real_dispatch_not_planning_labels() {
        assert_eq!(tool_effect("propose_plan"), Effect::AppMutation);
        assert_eq!(tool_effect("set_chat_project"), Effect::AppMutation);
        assert_eq!(tool_effect("file_patch"), Effect::ScopedFileEdit);
        assert_eq!(tool_effect("read_attachment"), Effect::Inspection);
    }
}

pub const PLAN_TOOLS: &[&str] = &[
    "tool_search",
    "ask_user",
    "show",
    "list_projects",
    "set_chat_project",
    "glob",
    "grep",
    "file_read",
    "read_attachment",
    "web_fetch",
    "web_search",
    "propose_plan",
    "subagent_list",
];

pub(crate) fn permits_agent_tool(
    request: &crate::runs::context::AdmittedRunRequest,
    name: &str,
) -> bool {
    request
        .allowed_tools
        .as_ref()
        .is_none_or(|tools| tools.iter().any(|tool| tool == name))
        && request
            .configuration
            .as_ref()
            .and_then(|configuration| {
                configuration
                    .agents
                    .iter()
                    .find(|agent| Some(&agent.id) == request.agent_id.as_ref())
            })
            .and_then(|agent| agent.tools.as_ref())
            .is_none_or(|tools| permits_profile_tool(request, tools, name))
}

pub(crate) fn permits_profile_tool(
    request: &AdmittedRunRequest,
    tools: &[String],
    name: &str,
) -> bool {
    let group = agent_tool_group(request, name);
    tools
        .iter()
        .any(|tool| tool == name || group == Some(tool.as_str()))
}

fn agent_tool_group(request: &AdmittedRunRequest, name: &str) -> Option<&'static str> {
    let group = match name {
        "glob" | "grep" | "file_read" | "read_attachment" | "project_list" | "project_diff"
        | "list_projects" => "read",
        "file_patch" | "file_write" | "lsp" => "edit",
        "command_run" | "command_list" | "command_output" | "command_stop" => "shell",
        "web_fetch" | "web_search" => "web",
        "browser" | "desktop" => "browser",
        "subagent_start"
        | "subagent_list"
        | "subagent_message"
        | "subagent_stop"
        | crate::runs::project_agent::NAME => "subagents",
        _ if crate::tools::registry::provider_web_tool(name) => "web",
        _ if request.installed_tools.iter().any(|tool| {
            tool.definition().name == name && tool.discovery_source().0 .0 == "MCP server"
        }) =>
        {
            "mcp"
        }
        _ => return None,
    };
    Some(group)
}

#[cfg(test)]
#[test]
fn agent_tool_groups_match_mock_and_never_confer_run_access() {
    let request = AdmittedRunRequest::from_intent(
        serde_json::from_value(
            serde_json::json!({"chat_id":1,"prompt":"test","access_scope":"read_only"}),
        )
        .unwrap(),
    );
    for (tool, group) in [
        ("file_read", "read"),
        ("file_patch", "edit"),
        ("command_run", "shell"),
        ("web_search", "web"),
        ("browser", "browser"),
        ("subagent_start", "subagents"),
    ] {
        assert_eq!(agent_tool_group(&request, tool), Some(group));
    }
    assert_eq!(agent_tool_group(&request, "mcp_not_a_captured_tool"), None);
    assert!(!permits(AccessScope::ReadOnly, tool_effect("file_patch")));
}
