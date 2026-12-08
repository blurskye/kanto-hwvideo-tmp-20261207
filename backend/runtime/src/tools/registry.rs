//! The tool registry: one frozen list of built-in tool definitions and the
//! declaration surface (including JavaScript codemode). Dispatch
//! lives with the execution layer.
use crate::memory::tools::{
    memory_file_search_tool, memory_read_tool, memory_record_tool, memory_tools,
};
use crate::policy::access::{permits_agent_tool, PLAN_TOOLS};
use crate::runs::workers::delegation_tool;
use crate::tools::codemode::expose;
use kanto_contracts::memory::MemoryLayers;
use kanto_contracts::providers::wire::ToolDefinition;

/// Native project tool declarations.
#[cfg(unix)]
pub fn edit_definition() -> ToolDefinition {
    tool(
        "file_patch",
        crate::projects::edits::DESCRIPTION,
        crate::projects::edits::schema(),
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn command_definition() -> ToolDefinition {
    tool(
        "command_run",
        crate::execution::command::DESCRIPTION,
        crate::execution::command::schema(),
    )
}
use serde_json::{json, Value};

/// One tool definition.
pub fn tool(name: &str, description: &str, parameters: serde_json::Value) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        description: description.into(),
        parameters,
    }
}

fn bot_project_selection() -> serde_json::Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "name": {"type": "string", "minLength": 1, "maxLength": 256},
            "directory_id": {"type": "string", "minLength": 1, "maxLength": 256}
        },
        "oneOf": [{"required": ["name"]}, {"required": ["directory_id"]}]
    })
}

pub fn builtin_tools() -> &'static [ToolDefinition] {
    static TOOLS: std::sync::OnceLock<Vec<ToolDefinition>> = std::sync::OnceLock::new();
    TOOLS.get_or_init(|| vec![
        tool(
            "list_projects",
            "List existing projects and their IDs. An ordinary chat without a project works in its own private scratch folder, which is not a project and is not listed here. Only a bot without a project chooses one of these with set_chat_project; that choice is kept for later messages in the chat.",
            json!({"type":"object","properties":{}}),
        ),
        tool(
            "set_chat_project",
            "Choose one existing authorized project by ID from list_projects. This binds filesystem tools now and saves the project to this chat for later messages. Do not create a directory or switch away from a chosen project.",
            json!({"type":"object","properties":{"project_id":{"type":"integer","minimum":1}},"required":["project_id"]}),
        ),
        tool(
            "project_list",
            "List the projects this bot can use, each with its directory ID, folder and whether the bot works live or in a copy.",
            json!({"type":"object","additionalProperties":false,"properties":{}}),
        ),
        tool(
            "project_open",
            "Confirm the granted project this run works in. Pass either directory_id or a unique name from project_list. This cannot switch projects.",
            bot_project_selection(),
        ),
        tool(
            "project_diff",
            "Show what a granted project copy changed. Pass either directory_id or a unique name from project_list. Live projects and plain copies have no diff.",
            bot_project_selection(),
        ),
        crate::runs::project_agent::definition(),
        #[cfg(target_os = "linux")]
        crate::desktops::definition(),
        crate::runs::workers::list_definition(),
        crate::runs::workers::stop_definition(),
        crate::runs::workers::message_definition(),
        tool(
            "create_project",
            "Create a project from an existing folder on this machine; `~/` means this machine's home folder. Same as the user's Create project. It does not move this chat or change the user's selected project.",
            json!({"type":"object","additionalProperties":false,"properties":{"title":{"type":"string","minLength":1,"maxLength":256},"directory":{"type":"string","minLength":1,"maxLength":4096,"description":"Absolute path or ~/path of an existing folder."}},"required":["title","directory"]}),
        ),
        tool(
            "create_task",
            "Create a title-only task note. This does not admit executable work or spawn a worker.",
            named_item_schema(),
        ),
        tool(
            "glob",
            "Find files and directories by glob pattern; directories end in /. Searches recursively without following symlinks and skips common dependency/build directories. Results are sorted and project-relative. To list one directory, use pattern * with max_depth 1.",
            json!({"type":"object","additionalProperties":false,"properties":{"pattern":{"type":"string","minLength":1,"maxLength":1024},"path":{"type":"string","default":"."},"max_results":{"type":"integer","minimum":1,"maximum":2000,"default":500},"max_depth":{"type":"integer","minimum":1,"description":"Directory levels to enter; 1 lists only what is directly under path. Scans at most 64 levels."}},"required":["pattern"]}),
        ),
        tool(
            "grep",
            "Search a project-relative file or directory with a regular expression. Returns UTF-8 matches as path, line number, and line. Use include to restrict files with a glob such as **/*.rs. Search is bounded and never follows symlinks.",
            json!({"type":"object","additionalProperties":false,"properties":{"pattern":{"type":"string","minLength":1,"maxLength":1024},"path":{"type":"string","default":"."},"include":{"type":"string","maxLength":1024},"max_results":{"type":"integer","minimum":1,"maximum":1000,"default":200},"case_insensitive":{"type":"boolean","default":false}},"required":["pattern"]}),
        ),
        tool(
            "file_read",
            crate::projects::read::DESCRIPTION,
            crate::projects::read::schema(),
        ),
        crate::tools::web_fetch::definition(),
        crate::tools::web_search::definition(),
        tool(
            "read_attachment",
            "Read an admitted attachment by ID: UTF-8 text (default), or exact base64 binary chunks of up to 16 KiB. Binary bytes do not imply audio/video/document understanding.",
            json!({"type":"object","properties":{"attachment_id":{"type":"string"},"offset":{"type":"integer","minimum":0,"description":"Byte offset for the next bounded chunk"},"encoding":{"type":"string","enum":["utf8","base64"]}},"required":["attachment_id"]}),
        ),
        #[cfg(unix)]
        edit_definition(),
        #[cfg(unix)]
        tool("file_write", "Create or replace a whole UTF-8 file inside the project. Paths and edit permissions are the same as file_patch. Maximum 512 KiB.", json!({"type":"object","additionalProperties":false,"properties":{"path":{"type":"string","minLength":1},"content":{"type":"string"}},"required":["path","content"]})),
        tool("todo_list", "Read this chat's current todo list.", json!({"type":"object","additionalProperties":false,"properties":{}})),
        tool("secret_list", "List the names of saved secrets this run may use. Names only: a value is never shown. Pass a name to shell.execute({secrets:[...]}) to use it.", json!({"type":"object","additionalProperties":false,"properties":{}})),
        #[cfg(target_os = "linux")]
        crate::tools::jobs::list_definition(),
        #[cfg(unix)]
        tool(
            "lsp",
            crate::tools::project::code_tools::DESCRIPTION,
            crate::tools::project::code_tools::schema(),
        ),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        command_definition(),
        crate::browser::tools::definition(),
        tool(
            "todo_write",
            crate::todos::DESCRIPTION,
            crate::todos::schema(),
        ),
        tool(
            "propose_plan",
            "Present a structured implementation plan for the user to review and approve. In planning mode, call this with an objective and ordered steps describing how you will do the task. Never put the task's output or answer here: describe the work instead. This does not edit files or begin implementation.",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "objective":{"type":"string","minLength":1,"description":"What the plan will accomplish, in one or two sentences."},
                    "steps":{
                        "type":"array",
                        "minItems":1,
                        "items":{
                            "type":"object",
                            "additionalProperties":false,
                            "properties":{
                                "action":{"type":"string","minLength":1,"description":"One concrete change or phase of work."},
                                "files":{"type":"array","items":{"type":"string"},"description":"Project-relative files this step touches."},
                                "verification":{"type":"string","description":"How this step is verified."}
                            },
                            "required":["action"]
                        }
                    },
                    "risks":{"type":"string","description":"Genuine unresolved decisions or risks, if any."}
                },
                "required":["objective","steps"]
            }),
        ),
    ])
}

/// Safe tool identities for permission editors, without running discovery or tools.
/// Conditional tools remain selectable even when this run does not offer them.
pub(crate) fn supported_tool_names() -> Vec<String> {
    let mut tools = builtin_tools().to_vec();
    tools.extend(crate::workflows::tools::definitions());
    tools.extend(memory_tools(MemoryLayers::BOTH));
    tools.extend([
        tool_search_definition(""),
        crate::tools::generate_media::definition(),
        crate::tools::ask_user::definition(),
        crate::tools::show::definition(),
    ]);
    // Background command jobs exist only where the command supervisor runs.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    tools.extend([
        crate::tools::jobs::output_definition(),
        crate::tools::jobs::stop_definition(),
    ]);
    let mut names: Vec<_> = tools.into_iter().map(|tool| tool.name).collect();
    names.push(crate::tools::schedule_outcome::NAME.into());
    names.push("subagent_start".into());
    names.push("exec".into());
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod inventory_tests {
    use super::*;

    #[test]
    fn permission_inventory_includes_every_builtin_and_conditional_tool() {
        let names = supported_tool_names();
        for tool in builtin_tools()
            .iter()
            .cloned()
            .chain(crate::workflows::tools::definitions())
            .chain(memory_tools(MemoryLayers::LEARNER))
            .chain([crate::tools::generate_media::definition()])
        {
            assert!(names.contains(&tool.name), "{} missing", tool.name);
        }
    }
}

type OfferedTools<'a> = [(
    &'a dyn crate::providers::adapter::ProviderAdapter,
    kanto_contracts::providers::metadata::ProviderExportedTool,
)];

/// A provider's own page reader, which takes web_fetch's place.
pub(crate) fn is_provider_reader(name: &str) -> bool {
    matches!(
        name,
        "zai__web_reader" | "kimi__fetch_url" | "gemini__web_fetch" | "anthropic__web_fetch"
    )
}

pub(crate) fn is_provider_search(name: &str) -> bool {
    matches!(
        name,
        "zai__web_search"
            | "kimi__web_search"
            | "gemini__web_search"
            | "anthropic__web_search"
            | "openai__web_search"
            | "xai__web_search"
    )
}

pub(crate) fn provider_web_tool(name: &str) -> bool {
    is_provider_search(name) || is_provider_reader(name)
}

/// The selected provider's page reader. Search is always the native web_search.
pub(crate) fn default_web_tools(
    preferred_provider: Option<&str>,
    offered: &OfferedTools,
) -> Vec<String> {
    offered
        .iter()
        .filter(|(adapter, tool)| {
            Some(adapter.spec().id) == preferred_provider
                && is_provider_reader(&tool.definition.name)
        })
        .map(|(_, tool)| tool.definition.name.clone())
        .collect()
}

/// Chats start with the tools most work needs (read, edit, run, todos, web,
/// browser, subagents); these wait behind `tool_search`. Models solved as many
/// tasks with the small set and spent fewer tokens. Bots get them all at once.
const ON_SEARCH: &[&str] = &[
    "list_projects",
    "create_project",
    "create_task",
    "glob",
    "grep",
    "generate_media",
    "list_workflows",
    "load_workflow",
    "save_workflow",
    "start_workflow",
];

/// More installed (MCP/extension) tools than this stay behind `tool_search`, even for bots.
const MAX_DIRECT_INSTALLED: usize = 40;

/// What a run may call, split by how the model first sees it. `deferred` tools
/// are found with `tool_search`; `direct` already includes `tool_search` when
/// anything is deferred.
pub struct ToolSet {
    pub direct: Vec<ToolDefinition>,
    pub deferred: Vec<ToolDefinition>,
    /// `tool_search` for scripts. A script searches the whole catalog even when
    /// every tool is already direct, so this is set whenever the run may search.
    pub search: Option<ToolDefinition>,
}

impl ToolSet {
    pub fn all(mut self) -> Vec<ToolDefinition> {
        self.direct.append(&mut self.deferred);
        self.direct
    }

    /// Everything a script may call: `all`, plus `tool_search` when permitted.
    pub fn callable(mut self) -> Vec<ToolDefinition> {
        let search = self.search.take();
        let mut tools = self.all();
        if let Some(search) = search {
            if !tools.iter().any(|tool| tool.name == search.name) {
                tools.push(search);
            }
        }
        tools
    }
}

pub fn tool_search_definition(sources: &str) -> ToolDefinition {
    tool(
        "tool_search",
        &format!("Find more tools. Only the common tools are loaded at first. Query with words from a tool or source name, description, or input parameters. Use next_offset as offset when the result has another page. When matches are loaded into the chat, repeat without offset to load more.{sources}"),
        json!({
            "type":"object",
            "additionalProperties":false,
            "properties":{
                "query":{"type":"string","maxLength":256,"description":"Words to look for (at most 256 UTF-8 bytes). Use an empty string to browse."},
                "offset":{"type":"integer","minimum":0,"description":"Start at next_offset from the previous page of the same query."}
            },
            "required":["query"]
        }),
    )
}

/// `command_output` and `command_stop` for chat-owned background commands, including
/// retained output after a command has ended. Dispatch rechecks current authority.
pub fn job_tools(request: &crate::runs::context::AdmittedRunRequest) -> Vec<ToolDefinition> {
    #[cfg(target_os = "linux")]
    {
        let Ok(scope) = crate::policy::access::captured(request) else {
            return Vec::new();
        };
        if request.mode == kanto_contracts::runs::AgentRunMode::Plan || request.memory_worker {
            return Vec::new();
        }
        [
            crate::tools::jobs::output_definition(),
            crate::tools::jobs::stop_definition(),
        ]
        .into_iter()
        .filter(|tool| {
            permits_agent_tool(request, &tool.name)
                && crate::policy::access::permits(
                    scope,
                    crate::policy::access::tool_effect(&tool.name),
                )
        })
        .collect()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = request;
        Vec::new()
    }
}

/// Every tool name a worker may be granted from this run: the catalog plus
/// the job controls, which can also inspect retained output after a job ends.
pub async fn grantable_names(
    database: &crate::storage::db::Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    request: &crate::runs::context::AdmittedRunRequest,
) -> anyhow::Result<Vec<String>> {
    let mut tools = declared_tools(database, credentials, operation, request)
        .await?
        .all();
    tools.extend(job_tools(request));
    let mut names: Vec<_> = tools.into_iter().map(|tool| tool.name).collect();
    if crate::tools::codemode::available_mode(database, request).await?
        != kanto_contracts::configuration::Codemode::Off
    {
        names.push("exec".into());
    }
    Ok(names)
}

pub(crate) fn available_at_depth(tool: &ToolDefinition, depth: i64) -> bool {
    depth < crate::runs::children::MAX_SUBAGENT_DEPTH
        || !matches!(
            tool.name.as_str(),
            "subagent_start" | "ask_memory" | "tell_memory" | crate::runs::project_agent::NAME
        )
}

pub async fn declared_tools(
    database: &crate::storage::db::Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    request: &crate::runs::context::AdmittedRunRequest,
) -> anyhow::Result<ToolSet> {
    let scope = crate::policy::access::captured(request)?;
    let policy = crate::policy::settings::ToolPolicies::new(database.clone())
        .snapshot(
            request
                .execution_principal
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Run has no tool authority."))?,
            request.project_directory_id(),
            request.tool_policy_revision.unwrap_or(0),
        )
        .await?;
    let allowed = |name: &str| {
        // Without Internet access, generate_media is declared for listing models only.
        (request.internet
            || name == "generate_media"
            || crate::policy::access::tool_effect(name) != crate::policy::access::Effect::Network)
            && crate::policy::settings::catalog_allows(&policy, name)
    };
    let bot = request.bot_id.is_some();
    if request.mode == kanto_contracts::runs::AgentRunMode::Plan {
        let direct = builtin_tools()
            .iter()
            .filter(|tool| {
                permits_agent_tool(request, &tool.name)
                    && allowed(&tool.name)
                    && PLAN_TOOLS.contains(&tool.name.as_str())
                    && (bot || !matches!(tool.name.as_str(), "set_chat_project" | "list_projects"))
                    && crate::policy::access::permits(
                        scope,
                        crate::policy::access::tool_effect(&tool.name),
                    )
            })
            .cloned()
            .collect();
        return Ok(ToolSet {
            direct,
            deferred: Vec::new(),
            search: None,
        });
    }
    // The memory agent's only tool is the record tool, whatever the main agent's mode.
    if request.memory_worker {
        let enabled = request.memory_layers().agent;
        let direct = if enabled && allowed("memory") {
            vec![if crate::policy::access::permits(
                scope,
                crate::policy::access::Effect::AppMutation,
            ) {
                memory_record_tool()
            } else {
                memory_read_tool()
            }]
        } else {
            Vec::new()
        };
        return Ok(ToolSet {
            direct,
            deferred: Vec::new(),
            search: None,
        });
    }
    // Access selection is captured, never inferred from prompt intent. Memory
    // remains disabled, and uncertain external effects are omitted, not sandboxed.
    let mut tools = builtin_tools()
        .iter()
        .filter(|tool| {
            use crate::policy::access::{command_effect, permits, tool_effect};
            let effect = if tool.name == "command_run" {
                command_effect(request)
            } else {
                tool_effect(&tool.name)
            };
            permits_agent_tool(request, &tool.name) && permits(scope, effect)
        })
        .filter(|tool| match tool.name.as_str() {
            crate::runs::project_agent::NAME => {
                bot && request.connector_delegation.is_none()
                    && request.project_message_grant.is_none()
            }
            #[cfg(target_os = "linux")]
            crate::desktops::TOOL => {
                bot && request.connector_delegation.is_none()
                    && matches!(
                        request.engine(),
                        Some(kanto_contracts::bots::EngineConfig::Container { desktop: true, .. })
                    )
            }
            "set_chat_project" => bot,
            "project_list" | "project_open" | "project_diff" => bot,
            "propose_plan" => false,
            #[cfg(unix)]
            "lsp" => crate::tools::project::code_tools::enabled(request),
            _ => true,
        })
        .cloned()
        .collect::<Vec<_>>();
    tools.extend(
        crate::workflows::tools::definitions()
            .into_iter()
            .filter(|tool| {
                permits_agent_tool(request, &tool.name)
                    && crate::policy::access::permits(
                        scope,
                        crate::policy::access::tool_effect(&tool.name),
                    )
            }),
    );
    if request.connector_delegation.is_none() {
        let layers = request.memory_layers();
        let can_write =
            crate::policy::access::permits(scope, crate::policy::access::Effect::AppMutation);
        if can_write {
            tools.extend(
                memory_tools(layers)
                    .into_iter()
                    .filter(|tool| permits_agent_tool(request, &tool.name)),
            );
        } else {
            if layers.file && permits_agent_tool(request, "memory") {
                tools.push(memory_file_search_tool());
            }
            if layers.agent {
                tools.extend(
                    memory_tools(MemoryLayers::LEARNER)
                        .into_iter()
                        .filter(|tool| {
                            tool.name == "ask_memory" && permits_agent_tool(request, &tool.name)
                        }),
                );
            }
        }
    }
    let configuration = request
        .configuration
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Run has no frozen configuration."))?;
    if configuration.preferences.subagents_enabled {
        let subagents = configuration
            .agents
            .iter()
            .cloned()
            .filter(|agent| agent.is_subagent)
            .collect::<Vec<_>>();
        if let Some(delegation) = delegation_tool(&subagents) {
            if permits_agent_tool(request, &delegation.name) {
                tools.push(delegation);
            }
        }
    }
    if request.connector_delegation.is_some() {
        // Memory is not a file grant: a sender thread gets the record tool when
        // the owner runs Direct mode, limited to that thread's own memories.
        tools.retain(|tool| tool.name != "memory");
        if crate::policy::connector_delegation::permits_memory(request)
            && permits_agent_tool(request, "memory")
        {
            tools.push(memory_record_tool());
        }
        tools.retain(|tool| {
            // Argument-specific checks still run in dispatch; declarations only
            // intersect sealed tool kinds, never owner's provider/worker grants.
            tool.name == "memory"
                || request
                    .connector_delegation
                    .as_ref()
                    .is_some_and(|a| a.restrictions.permits_tool(&tool.name))
        });
        return Ok(ToolSet {
            direct: tools
                .into_iter()
                .filter(|tool| allowed(&tool.name))
                .collect(),
            deferred: Vec::new(),
            search: None,
        });
    }
    if permits_agent_tool(request, "generate_media")
        && allowed("generate_media")
        && crate::policy::access::permits(
            scope,
            crate::policy::access::tool_effect("generate_media"),
        )
        && crate::tools::generate_media::offered(database, request).await
    {
        tools.push(if request.internet {
            crate::tools::generate_media::definition()
        } else {
            crate::tools::generate_media::list_definition()
        });
    }
    // Everything past the small default set, MCP servers and provider tools wait
    // behind `tool_search`. A bot has them at once, unless it has a large MCP catalog.
    let (mut deferred, builtin): (Vec<_>, Vec<_>) = tools
        .into_iter()
        .partition(|tool| !bot && ON_SEARCH.contains(&tool.name.as_str()));
    let mut direct = builtin;
    if scope != kanto_contracts::runs::access::AccessScope::ReadOnly {
        let mut offered = crate::tools::exported::offered(
            database,
            credentials,
            operation,
            request
                .execution_principal
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Run has no provider authority."))?,
            &request.tool_accounts,
        )
        .await?;
        // A provider reader the agent may not use must not replace native web_fetch.
        offered.retain(|(_, tool)| {
            permits_agent_tool(request, &tool.definition.name) && allowed(&tool.definition.name)
        });
        let preferred = request.preferred_provider_id.as_deref();
        let web = default_web_tools(preferred, &offered);
        if !web.is_empty() {
            direct.retain(|tool| tool.name != "web_fetch");
            deferred.retain(|tool| tool.name != "web_fetch");
        }
        // Provider search tools are backends only, never chat tools.
        for (_, tool) in offered {
            if is_provider_search(&tool.definition.name) {
                continue;
            }
            if scope == kanto_contracts::runs::access::AccessScope::WorkspaceWrite
                && !web.contains(&tool.definition.name)
            {
                continue;
            }
            if bot || web.contains(&tool.definition.name) {
                direct.push(tool.definition);
            } else {
                deferred.push(tool.definition);
            }
        }
    }
    let mut installed = Vec::new();
    append_installed(request, &mut installed)?;
    let names = direct
        .iter()
        .chain(&deferred)
        .map(|tool| tool.name.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    anyhow::ensure!(
        installed
            .iter()
            .all(|tool| !names.contains(tool.name.as_str())),
        "Frozen tool definition identity collision."
    );
    if bot && installed.len() <= MAX_DIRECT_INSTALLED {
        direct.extend(installed);
    } else {
        deferred.extend(installed);
    }
    direct.retain(|tool| permits_agent_tool(request, &tool.name) && allowed(&tool.name));
    deferred.retain(|tool| permits_agent_tool(request, &tool.name) && allowed(&tool.name));
    let search_permitted = permits_agent_tool(request, "tool_search") && allowed("tool_search");
    if !deferred.is_empty() {
        if search_permitted {
            direct.push(tool_search_definition(&crate::tools::search::source_list(
                request, &deferred,
            )));
        } else {
            // A restricted agent without search keeps what it is allowed to use.
            direct.append(&mut deferred);
        }
    }
    Ok(ToolSet {
        direct,
        deferred,
        // The model's list above is unchanged; a script can still search when every tool is direct.
        search: search_permitted.then(|| tool_search_definition("")),
    })
}

/// Exact definitions frozen by admission; never recapture discovery/current schemas.
pub(crate) fn append_installed(
    request: &crate::runs::context::AdmittedRunRequest,
    tools: &mut Vec<ToolDefinition>,
) -> anyhow::Result<()> {
    if request.mode == kanto_contracts::runs::AgentRunMode::Plan
        || request.connector_delegation.is_some()
        || !request
            .access_scope
            .is_some_and(kanto_contracts::runs::access::AccessScope::permits_unconfined_tools)
    {
        anyhow::ensure!(
            request.installed_tools.is_empty(),
            "Installed catalog exceeds accepted mode/sender/access authority."
        );
        return Ok(());
    }
    let mut names = tools
        .iter()
        .map(|tool| tool.name.clone())
        .collect::<std::collections::BTreeSet<_>>();
    for binding in &request.installed_tools {
        let definition = binding.definition();
        crate::providers::validate_tool_name(&definition.name)?;
        anyhow::ensure!(
            names.insert(definition.name.clone()),
            "Frozen tool definition identity collision."
        );
        tools.push(definition.clone());
    }
    Ok(())
}

pub async fn definitions(
    database: &crate::storage::db::Database,
    credentials: &crate::credentials::CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    request: &crate::runs::context::AdmittedRunRequest,
) -> anyhow::Result<Vec<ToolDefinition>> {
    Ok(expose(
        request,
        crate::tools::codemode::available_mode(database, request).await?,
        declared_tools(database, credentials, operation, request)
            .await?
            .direct,
    ))
}

pub fn named_item_schema() -> Value {
    json!({"type":"object","properties":{"title":{"type":"string"},"location":{"type":"string"}},"required":["title"]})
}
