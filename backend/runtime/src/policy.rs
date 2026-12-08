//! Owns tool access settings and tool cancellation choices. `cancellation_policy`
//! and the `access` and `settings` modules provide these decisions.
//! It does not execute tools; `execution` applies cancellation rules and owns
//! command execution.

pub mod access;
pub(crate) mod connector_delegation;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) mod review;
pub use crate::storage::db::queries::connectors::delegation::SenderGrantRevisionConflict;
pub use connector_delegation::GrantRefused;
pub mod settings;

/// Cancellation policy for one tool call: built-in names first, then the
/// provider-exported catalog, defaulting to settle.
pub async fn cancellation_policy(
    call: &kanto_contracts::providers::wire::ToolCall,
) -> kanto_contracts::tools::ToolCancellation {
    use kanto_contracts::tools::ToolCancellation;
    match call.name.as_str() {
        "exec" | "ask_user" | "tool_search" => ToolCancellation::Settle,
        // A pending choices or form is cancelled with its question, like ask_user.
        "show" if crate::policy::access::asks_person(call) => ToolCancellation::Settle,
        "memory" if crate::policy::access::memory_read(call) => ToolCancellation::DropReadOnly,
        // Listing changes nothing. A generation settles, so what was sent is recorded.
        "generate_media" if crate::tools::generate_media::only_lists(&call.arguments) => {
            ToolCancellation::DropReadOnly
        }
        "generate_media" => ToolCancellation::Settle,
        // Reads may be dropped; a browser action settles so its outcome is recorded.
        "browser" if crate::browser::tools::is_observation(&call.arguments) => {
            ToolCancellation::DropReadOnly
        }
        "browser" => ToolCancellation::Settle,
        "lsp" if crate::policy::access::is_rename(call) => ToolCancellation::Settle,
        "lsp" | "glob" | "grep" | "file_read" | "read_attachment" | "list_projects"
        | "project_list" | "project_open" | "project_diff" | "command_output" | "command_list"
        | "todo_list" | "web_fetch" | "subagent_list" | "list_workflows" | "load_workflow"
        | "show" => ToolCancellation::DropReadOnly,
        "file_patch" | "file_write" | "command_run" | "command_stop" | "todo_write"
        | "propose_plan" | "memory" | "ask_memory" | "tell_memory" | "subagent_start"
        | "start_workflow" | "save_workflow" | "subagent_message" | "subagent_stop"
        | "set_chat_project" | "create_project" | "create_task" => ToolCancellation::Settle,
        _ => crate::tools::exported::cancellation_policy(&call.name).await,
    }
}
