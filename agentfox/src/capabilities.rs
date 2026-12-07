//! Canonical typed operation contracts shared by native admission, CLI/HTTP metadata, and MCP.

use serde_json::{json, Map, Value};

pub(crate) use contract::{
    bash_completion, native_daemon_commands, EVENT_KINDS, NATIVE_COMMAND_COUNT,
};

pub(crate) const MAX_OPERATION_TIMEOUT_SECONDS: f64 = 21_600.0;

pub const KNOWN_COMMANDS: &[&str] = &[
    "version",
    "identity",
    "daemon",
    "mcp",
    "events",
    "bidi-render",
    "bidi-raw",
    "bidi-inspect",
    "bidi-probe",
    "open",
    "goto",
    "navigate",
    "back",
    "forward",
    "reload",
    "read",
    "click",
    "dblclick",
    "fill",
    "type",
    "press",
    "key",
    "keyboard",
    "website-scroll-snapshot",
    "scroll-packed-snapshot",
    "scroll-snapshot",
    "scrollshot",
    "keydown",
    "keyup",
    "hover",
    "focus",
    "select",
    "check",
    "uncheck",
    "scroll",
    "scrollintoview",
    "drag",
    "upload",
    "screenshot",
    "pdf",
    "snapshot",
    "eval",
    "get",
    "find",
    "wait",
    "download",
    "downloads",
    "mouse",
    "clipboard",
    "permissions",
    "browsing-data",
    "set",
    "cookies",
    "storage",
    "net",
    "network",
    "tab",
    "tab-resource",
    "frame",
    "dialog",
    "console",
    "errors",
    "inspect",
    "dom",
    "runtime",
    "debug",
    "debuggee-status",
    "close",
    "command",
    "batch",
    "skill",
    "skills",
    "help",
    "doctor",
    "completion",
    "session",
];

pub const UNSUPPORTED_COMMAND_NAMES: &[&str] = &[
    "connect",
    "stream",
    "state",
    "profiles",
    "dashboard",
    "auth",
    "plugin",
    "confirm",
    "deny",
    "trace",
    "profiler",
    "record",
    "highlight",
    "window",
    "chat",
    "react",
    "vitals",
    "addinitscript",
    "removeinitscript",
];

mod contract;

pub use contract::{
    help, is_native_command, manifest, mcp_tools, native_default_number, native_default_u64,
    native_dispatch_plan, native_effective_default, native_maximum_u64, normalize_mcp_call,
    prepare_native_invocation, validate_native_payload, McpTerminal, NativeDispatchPlan,
    NativeRoute, NormalizedMcpCall, PreparedNativeInvocation,
};
pub(crate) use contract::{
    json_i64, json_u64, valid_help_action, validate_account_name, validate_session_id,
};

pub(crate) fn discover(topic: Option<&str>) -> Value {
    let Some(topic) = topic else {
        return manifest();
    };
    let parts = topic.split('.').collect::<Vec<_>>();
    let operation = parts.last().copied().unwrap_or(topic);
    let tool_name = (parts.len() >= 2).then(|| format!("{}.{}", parts[0], parts[1]));
    let full = manifest();
    let command = full
        .get("nativeCommandHelp")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("name").and_then(Value::as_str) == Some(operation))
        })
        .cloned()
        .or_else(|| {
            full.get("commandHelp")
                .and_then(Value::as_array)
                .and_then(|items| {
                    items
                        .iter()
                        .find(|item| item.get("name").and_then(Value::as_str) == Some(operation))
                })
                .cloned()
        });
    let tool = tool_name.as_deref().and_then(|name| {
        full.get("mcpToolSchemas")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item.get("name").and_then(Value::as_str) == Some(name))
            })
            .cloned()
    });
    let help_path = vec![operation.to_string()];
    json!({
        "topic": topic,
        "supported": command.is_some() || tool.is_some() || KNOWN_COMMANDS.contains(&operation),
        "surfaceGeneration": "native-contract-v3",
        "help": help(&help_path),
        "command": command,
        "tool": tool,
    })
}
#[cfg(test)]
pub use contract::{native_enum_values, registered_examples, HTTP_COMMAND_ROUTES};

#[cfg(test)]
mod discovery_tests {
    use super::*;

    #[test]
    fn targeted_discovery_links_mcp_tool_and_native_command() {
        let value = discover(Some("browser.act.click"));
        assert_eq!(value.get("supported"), Some(&json!(true)));
        assert_eq!(
            value.pointer("/command/name").and_then(Value::as_str),
            Some("click")
        );
        assert_eq!(
            value.pointer("/tool/name").and_then(Value::as_str),
            Some("browser.act")
        );
        assert_eq!(
            value.get("surfaceGeneration").and_then(Value::as_str),
            Some("native-contract-v3")
        );
    }
}
