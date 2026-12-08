//! One owner for JavaScript names, shorthand, prompt signatures and discovery.
use kanto_contracts::providers::wire::ToolDefinition;
pub(crate) struct Method {
    pub namespace: &'static str,
    pub method: &'static str,
    pub tool: &'static str,
    pub positional: &'static [&'static str],
    pub signature: &'static str,
    pub summary: &'static str,
    pub listed: bool,
}
macro_rules! method {
    ($ns:literal, $method:literal, $tool:literal, [$($arg:literal),*], $sig:literal, $summary:literal, $listed:literal) => {
        Method { namespace: $ns, method: $method, tool: $tool, positional: &[$($arg),*], signature: $sig, summary: $summary, listed: $listed }
    };
}
pub(crate) const NAMES: &[&str] = &[
    "file", "shell", "secret", "subagent", "todo", "search", "user", "tools", "project",
];

/// Namespaces whose tools exist only in bot runs. Other runs neither see their
/// prompt lines nor get their JavaScript methods.
pub(crate) fn bot_only(namespace: &str) -> bool {
    namespace == "project"
}
pub(crate) const METHODS: &[Method] = &[
    method!(
        "file",
        "read",
        "file_read",
        ["path"],
        "path | {path, offset?, limit?}",
        "numbered lines",
        true
    ),
    method!(
        "file",
        "write",
        "file_write",
        ["path"],
        "{path, content}",
        "create or replace a file",
        true
    ),
    method!(
        "file",
        "patch",
        "file_patch",
        ["patch"],
        "patch | {patch}",
        "apply a patch",
        true
    ),
    method!(
        "file",
        "grep",
        "grep",
        ["pattern"],
        "pattern | {pattern, path?, include?, max_results?, case_insensitive?}",
        "search file text",
        false
    ),
    method!(
        "file",
        "glob",
        "glob",
        ["pattern"],
        "pattern | {pattern, path?, max_results?, max_depth?}",
        "find paths",
        false
    ),
    method!(
        "shell",
        "execute",
        "command_run",
        ["command"],
        "command | {command, secrets?, background?, timeout_seconds?, cwd?, notify?}",
        "run a command",
        true
    ),
    method!(
        "secret",
        "list",
        "secret_list",
        [],
        "",
        "list saved secret names",
        true
    ),
    method!(
        "shell",
        "status",
        "command_output",
        ["job_id"],
        "job_id | {job_id, offset?, wait_seconds?}",
        "read command output",
        true
    ),
    method!(
        "shell",
        "kill",
        "command_stop",
        ["job_id"],
        "job_id | {job_id}",
        "stop a command",
        true
    ),
    method!(
        "shell",
        "ls",
        "command_list",
        [],
        "{before?: {started_at, id}}?",
        "list background commands",
        true
    ),
    method!(
        "subagent",
        "spawn",
        "subagent_start",
        [],
        "{agent_id, task, background?, isolation?: 'worktree'}",
        "start a worker",
        true
    ),
    method!(
        "subagent",
        "message",
        "subagent_message",
        [],
        "{run_id, message, background?}",
        "message a worker",
        true
    ),
    method!(
        "subagent",
        "kill",
        "subagent_stop",
        ["run_id"],
        "run_id | {run_id}",
        "stop a worker",
        true
    ),
    method!(
        "subagent",
        "list",
        "subagent_list",
        [],
        "{offset?}?",
        "list workers",
        true
    ),
    method!(
        "todo",
        "write",
        "todo_write",
        [],
        "{todos: {content, status, activeForm?, reason?}[]}",
        "replace todos",
        true
    ),
    method!(
        "todo",
        "list",
        "todo_list",
        [],
        "",
        "read current todos",
        true
    ),
    method!(
        "search",
        "web",
        "web_search",
        ["query"],
        "query | {query}",
        "search the web",
        true
    ),
    method!(
        "search",
        "fetch",
        "web_fetch",
        ["url"],
        "url | {url, offset?, max_chars?}",
        "read a web page",
        true
    ),
    method!(
        "user",
        "ask",
        "ask_user",
        ["question"],
        "question | {questions: {question, header?, options: {label, description?}[], multi_select?}[], handoff?: 'browser' | 'desktop'}",
        "ask and wait for the answer",
        true
    ),
    method!(
        "tools",
        "search",
        "tool_search",
        ["query"],
        "query | {query, offset?}",
        "find tool calls and arguments; pass next_offset to read the next page",
        true
    ),
    method!(
        "tools",
        "call",
        "call_tool",
        ["name"],
        "name, args?",
        "call any allowed tool by name",
        true
    ),
    method!(
        "project",
        "list",
        "project_list",
        [],
        "",
        "list the projects this bot can use",
        true
    ),
    method!(
        "project",
        "open",
        "project_open",
        ["name"],
        "name | {name} | {directory_id}",
        "confirm the project this run works in by directory ID or unique name",
        true
    ),
    method!(
        "project",
        "diff",
        "project_diff",
        ["name"],
        "name | {name} | {directory_id}",
        "show what a project copy changed by directory ID or unique name",
        true
    ),
];
/// The JavaScript name a script uses for `tool`, such as `shell.execute`.
pub(crate) fn script_name(tool: &str) -> Option<String> {
    METHODS
        .iter()
        .find(|method| method.tool == tool)
        .map(|method| format!("{}.{}", method.namespace, method.method))
}
pub(crate) fn prompt(bot: bool, tools: &[ToolDefinition]) -> String {
    let native_fetch = tools.iter().any(|tool| tool.name == "web_fetch");
    METHODS
        .iter()
        .filter(|m| m.listed && (bot || !bot_only(m.namespace)))
        .filter(|m| native_fetch || m.tool != "web_fetch")
        .map(|m| {
            format!(
                "{}.{}({}): Promise<string>  // {}",
                m.namespace, m.method, m.signature, m.summary
            )
        })
        .chain(
            tools
                .iter()
                .filter(|tool| {
                    super::registry::is_provider_reader(&tool.name)
                        || tool.name == super::schedule_outcome::NAME
                })
                .map(call_line),
        )
        .collect::<Vec<_>>()
        .join("\n")
}
pub(crate) fn call_line(tool: &ToolDefinition) -> String {
    let summary: String = tool
        .description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect();
    if let Some(m) = METHODS.iter().find(|m| m.tool == tool.name) {
        return format!(
            "{}.{}({}): Promise<string>  // {}",
            m.namespace, m.method, m.signature, summary
        );
    }
    if super::registry::is_provider_reader(&tool.name) {
        return format!(
            "tools.call(\"{}\", args): Promise<string>  // {summary}\n  args schema: {}",
            tool.name, tool.parameters
        );
    }
    let params = tool.parameters["properties"]
        .as_object()
        .map(|p| {
            p.keys()
                .map(|n| format!("{n}: ..."))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    format!(
        "tools.call(\"{}\", {{{params}}}): Promise<string>  // {summary}",
        tool.name
    )
}
