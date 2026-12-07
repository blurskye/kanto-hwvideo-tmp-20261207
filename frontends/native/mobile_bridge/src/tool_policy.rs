//! The Tools & permissions page's calls: the tool rules a machine keeps, and one change to
//! a rule at a time.

use crate::api::{
    PhoneApproval, PhoneRuleSave, PhoneToolLimit, PhoneToolRuleChange, ToolPolicySnapshot,
    ToolRuleChoice, ToolRuleRow,
};
use crate::machines::{self, describe};
use kanto_client::{
    connection::ClientError, extension_settings::ExtensionSettingsConnection, iroh::IrohConnection,
    mcp_settings::McpSettingsConnection, permissions_settings::PermissionsSettingsConnection,
};
use kanto_contracts::{
    extension_settings::tool_key,
    tools::policy::{
        parse_restriction, Restriction, RestrictionError, SaveToolPolicy, ToolApproval, ToolPolicy,
        ToolPolicyView, ToolRule,
    },
};

/// The page's built-in rows, as the mock names them, and the runtime tools each stands for.
/// A row is named by its first tool; a change to it saves every member the machine has.
const GROUPS: [&[&str]; 6] = [
    &[
        "command_run",
        "command_list",
        "command_output",
        "command_stop",
    ],
    &["file_patch", "file_write"],
    &["web_search", "web_fetch"],
    &["browser"],
    &[
        "subagent_start",
        "subagent_list",
        "subagent_message",
        "subagent_stop",
    ],
    &["todo_write", "todo_list"],
];

pub(crate) async fn rules(machine_id: String) -> Result<ToolPolicySnapshot, String> {
    let connection = machines::connection(&machine_id)?;
    let view = connection.load_tool_policy().await.map_err(describe)?;
    Ok(snapshot(view))
}

fn snapshot(view: ToolPolicyView) -> ToolPolicySnapshot {
    let mut rows: Vec<_> = GROUPS
        .iter()
        .filter_map(|group| {
            let rules: Vec<_> = members(group[0], &view.tools)
                .iter()
                .map(|tool| effective(&view.policy, tool))
                .collect();
            (!rules.is_empty()).then(|| row(group[0].to_owned(), true, &rules))
        })
        .collect();
    rows.extend(
        view.policy
            .rules
            .iter()
            .filter(|rule| !view.tools.contains(&rule.tool))
            .map(|rule| row(rule.tool.clone(), false, std::slice::from_ref(rule))),
    );
    ToolPolicySnapshot {
        revision: view.revision,
        tools: view.tools,
        rows,
    }
}

/// The tools a row stands for on this machine: a group's members it has, or the one tool.
fn members(tool: &str, tools: &[String]) -> Vec<String> {
    match GROUPS.iter().find(|group| group[0] == tool) {
        Some(group) => group
            .iter()
            .filter(|member| tools.iter().any(|tool| tool == *member))
            .map(|member| (*member).to_owned())
            .collect(),
        None => vec![tool.to_owned()],
    }
}

/// The saved rule, or the default one when there is none.
fn effective(policy: &ToolPolicy, tool: &str) -> ToolRule {
    policy
        .rules
        .iter()
        .find(|rule| rule.tool == tool)
        .cloned()
        .unwrap_or_else(|| ToolRule::unrestricted(tool.to_owned()))
}

/// The limits the mock offers each tool: Run commands programs and folders, Edit files
/// folders, Web search websites. Every tool can apply to one project.
fn takes(tool: &str, limit: Restriction) -> bool {
    match limit {
        Restriction::Projects => true,
        Restriction::Programs => tool == "command_run",
        Restriction::Paths => matches!(tool, "command_run" | "file_patch" | "file_write"),
        Restriction::Hosts => matches!(tool, "web_search" | "web_fetch"),
    }
}

fn slot(rule: &mut ToolRule, limit: Restriction) -> &mut Option<Vec<String>> {
    match limit {
        Restriction::Projects => &mut rule.projects,
        Restriction::Paths => &mut rule.paths,
        Restriction::Programs => &mut rule.programs,
        Restriction::Hosts => &mut rule.hosts,
    }
}

pub(crate) async fn save(
    machine_id: String,
    tool: String,
    revision: i64,
    change: PhoneToolRuleChange,
) -> Result<PhoneRuleSave, String> {
    let connection = machines::connection(&machine_id)?;
    let view = connection.load_tool_policy().await.map_err(describe)?;
    if view.revision != revision {
        return Ok(PhoneRuleSave::Changed);
    }
    let members = members(&tool, &view.tools);
    let known = view.tools.contains(&tool) || view.policy.rules.iter().any(|r| r.tool == tool);
    if members.is_empty() || (!known && !offered(&connection, &tool).await?) {
        return Err("That tool is no longer available.".into());
    }
    let mut policy = view.policy;
    if let Err(error) = apply(&mut policy, &members, &change) {
        return Ok(PhoneRuleSave::Invalid {
            message: error.to_string(),
        });
    }
    match connection
        .save_tool_policy(SaveToolPolicy {
            expected_revision: revision,
            policy,
        })
        .await
    {
        Ok(view) => Ok(PhoneRuleSave::Saved {
            snapshot: snapshot(view),
        }),
        Err(ClientError::Conflict) => Ok(PhoneRuleSave::Changed),
        Err(error) => Err(describe(error)),
    }
}

/// Whether an installed extension or MCP server still offers the tool.
async fn offered(connection: &IrohConnection, tool: &str) -> Result<bool, String> {
    let choices = match tool.split_once(':').map(|(kind, _)| kind) {
        Some("extension") => extension_choices(connection).await?,
        Some("mcp") => mcp_choices(connection).await?,
        _ => Vec::new(),
    };
    Ok(choices.iter().any(|choice| choice.tool == tool))
}

/// Makes the change to each member's rule. A rule that says only what the tool does anyway
/// is removed.
fn apply(
    policy: &mut ToolPolicy,
    members: &[String],
    change: &PhoneToolRuleChange,
) -> Result<(), RestrictionError> {
    let project = match change {
        PhoneToolRuleChange::Project { project: Some(id) } => {
            Some(parse_restriction(Restriction::Projects, [id.as_str()])?)
        }
        _ => None,
    };
    let list = match change {
        PhoneToolRuleChange::Limit { limit, text } => {
            let kind = (*limit).into();
            let entries = match text {
                Some(text) => {
                    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
                    Some(parse_restriction(kind, lines)?)
                }
                None => None,
            };
            Some((kind, entries))
        }
        _ => None,
    };
    for member in members {
        let mut rule = effective(policy, member);
        match change {
            PhoneToolRuleChange::Turn { on } => rule.set_on(*on),
            PhoneToolRuleChange::Approval { approval } => rule.set_approval((*approval).into()),
            PhoneToolRuleChange::Project { .. } => rule.projects = project.clone(),
            PhoneToolRuleChange::Limit { .. } => {
                if let Some((kind, entries)) = &list {
                    if takes(member, *kind) {
                        *slot(&mut rule, *kind) = entries.clone();
                    }
                }
            }
            PhoneToolRuleChange::Reset => rule = ToolRule::unrestricted(member.clone()),
        }
        let tidy = rule == ToolRule::unrestricted(member.clone());
        match policy.rules.iter().position(|other| other.tool == *member) {
            Some(at) if tidy => {
                policy.rules.remove(at);
            }
            Some(at) => policy.rules[at] = rule,
            None if !tidy => policy.rules.push(rule),
            None => {}
        }
    }
    Ok(())
}

pub(crate) async fn choices(machine_id: String) -> Result<Vec<ToolRuleChoice>, String> {
    let connection = machines::connection(&machine_id)?;
    let (mut extensions, servers) =
        futures_util::try_join!(extension_choices(&connection), mcp_choices(&connection))?;
    extensions.extend(servers);
    extensions.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.tool.cmp(&b.tool)));
    Ok(extensions)
}

async fn extension_choices(connection: &IrohConnection) -> Result<Vec<ToolRuleChoice>, String> {
    let mut choices = Vec::new();
    let mut after = None;
    loop {
        let page = connection.list_extensions(after).await.map_err(describe)?;
        for extension in page.items {
            choices.extend(extension.available_tools.iter().map(|name| ToolRuleChoice {
                tool: tool_key(&extension.reference.id, name),
                label: format!("{} · {}", extension.name, tool_label(name)),
            }));
        }
        after = page.next_after;
        if after.is_none() {
            return Ok(choices);
        }
    }
}

async fn mcp_choices(connection: &IrohConnection) -> Result<Vec<ToolRuleChoice>, String> {
    let mut choices = Vec::new();
    let mut after = None;
    loop {
        let page = connection
            .list_mcp_settings(after)
            .await
            .map_err(describe)?;
        for server in page.items {
            choices.extend(server.tools.iter().map(|tool| ToolRuleChoice {
                tool: server.reference.tool_policy_key(&tool.name),
                label: format!(
                    "MCP {} · {}",
                    server.definition.label,
                    tool_label(&tool.name)
                ),
            }));
        }
        after = page.next_after;
        if after.is_none() {
            return Ok(choices);
        }
    }
}

fn tool_label(name: &str) -> String {
    let name = name.replace(['_', '-'], " ");
    let mut chars = name.trim().chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => "Tool".into(),
    }
}

pub(crate) async fn provider_tools(machine_id: String) -> Result<String, String> {
    use kanto_client::providers::ProviderAccountsConnection;
    let tools = machines::connection(&machine_id)?
        .exported_tools()
        .await
        .map_err(describe)?;
    serde_json::to_string(&tools).map_err(|e| e.to_string())
}

pub(crate) async fn update_provider_tool(
    machine_id: String,
    request: String,
) -> Result<(), String> {
    use kanto_client::providers::ProviderAccountsConnection;
    let request = serde_json::from_str(&request).map_err(|e| e.to_string())?;
    machines::connection(&machine_id)?
        .update_exported_tool(request)
        .await
        .map(|_| ())
        .map_err(describe)
}

fn row(tool: String, built_in: bool, rules: &[ToolRule]) -> ToolRuleRow {
    let first = &rules[0];
    let limit = |kind| {
        let mut rule = rules.iter().find(|rule| takes(&rule.tool, kind))?.clone();
        slot(&mut rule, kind).take()
    };
    ToolRuleRow {
        approval: first.approval.into(),
        built_in,
        saved: rules
            .iter()
            .any(|rule| *rule != ToolRule::unrestricted(rule.tool.clone())),
        projects: first.projects.clone(),
        paths: limit(Restriction::Paths),
        programs: limit(Restriction::Programs),
        hosts: limit(Restriction::Hosts),
        tool,
    }
}

impl From<ToolApproval> for PhoneApproval {
    fn from(approval: ToolApproval) -> Self {
        match approval {
            ToolApproval::Off => Self::Off,
            ToolApproval::Default => Self::Ask,
            ToolApproval::AlwaysAllow => Self::AlwaysAllow,
        }
    }
}

impl From<PhoneApproval> for ToolApproval {
    fn from(approval: PhoneApproval) -> Self {
        match approval {
            PhoneApproval::Off => Self::Off,
            PhoneApproval::Ask => Self::Default,
            PhoneApproval::AlwaysAllow => Self::AlwaysAllow,
        }
    }
}

impl From<PhoneToolLimit> for Restriction {
    fn from(limit: PhoneToolLimit) -> Self {
        match limit {
            PhoneToolLimit::Paths => Self::Paths,
            PhoneToolLimit::Programs => Self::Programs,
            PhoneToolLimit::Hosts => Self::Hosts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(rules: Vec<ToolRule>) -> ToolPolicyView {
        let tools = [
            "command_run",
            "command_list",
            "file_read",
            "web_search",
            "web_fetch",
        ];
        ToolPolicyView {
            tools: tools.map(str::to_owned).to_vec(),
            revision: 4,
            policy: ToolPolicy {
                rules,
                internet: false,
            },
        }
    }

    fn change(view: &mut ToolPolicyView, tool: &str, change: PhoneToolRuleChange) {
        let members = members(tool, &view.tools);
        apply(&mut view.policy, &members, &change).expect("a valid change");
    }

    fn row<'a>(view: &'a ToolPolicySnapshot, tool: &str) -> &'a ToolRuleRow {
        view.rows
            .iter()
            .find(|row| row.tool == tool)
            .expect("a row")
    }

    #[test]
    fn a_built_in_row_stands_for_its_group_and_only_shows_what_the_machine_has() {
        let snapshot = snapshot(view(Vec::new()));
        let tools: Vec<_> = snapshot.rows.iter().map(|row| row.tool.as_str()).collect();
        assert_eq!(tools, ["command_run", "web_search"]);
        assert!(snapshot.tools.contains(&"file_read".to_owned()));
        assert_eq!(row(&snapshot, "web_search").approval, PhoneApproval::Ask);
        assert!(!row(&snapshot, "web_search").saved);
    }

    #[test]
    fn the_switch_turns_every_member_off_and_brings_always_allow_back() {
        let mut view = view(Vec::new());
        let approval = PhoneApproval::AlwaysAllow;
        change(
            &mut view,
            "command_run",
            PhoneToolRuleChange::Approval { approval },
        );
        change(
            &mut view,
            "command_run",
            PhoneToolRuleChange::Turn { on: false },
        );
        for tool in ["command_run", "command_list"] {
            assert_eq!(view.policy.approval(tool), ToolApproval::Off);
        }
        assert!(view
            .policy
            .rules
            .iter()
            .all(|rule| rule.tool.starts_with("command_")));
        change(
            &mut view,
            "command_run",
            PhoneToolRuleChange::Turn { on: true },
        );
        let snapshot = snapshot(view);
        assert_eq!(
            row(&snapshot, "command_run").approval,
            PhoneApproval::AlwaysAllow
        );
    }

    #[test]
    fn limits_go_to_the_tools_that_take_them_and_bad_entries_say_why() {
        let mut view = view(Vec::new());
        let limit = |limit, text: &str| PhoneToolRuleChange::Limit {
            limit,
            text: Some(text.into()),
        };
        change(
            &mut view,
            "web_search",
            limit(PhoneToolLimit::Hosts, " github.com\n\n"),
        );
        change(
            &mut view,
            "command_run",
            limit(PhoneToolLimit::Paths, "src/"),
        );
        let hosts = Some(vec!["github.com".to_owned()]);
        assert_eq!(effective(&view.policy, "web_fetch").hosts, hosts);
        assert_eq!(
            effective(&view.policy, "command_run").paths,
            Some(vec!["src".into()])
        );
        assert_eq!(effective(&view.policy, "command_list").paths, None);
        let members = members("web_search", &view.tools);
        let bad = limit(PhoneToolLimit::Hosts, "GitHub.com");
        let error = apply(&mut view.policy, &members, &bad).unwrap_err();
        assert!(error.to_string().contains("\"GitHub.com\""));
        let snapshot = snapshot(view);
        assert_eq!(row(&snapshot, "web_search").hosts, hosts);
        assert!(row(&snapshot, "web_search").saved);
    }

    #[test]
    fn a_rule_back_at_its_default_is_removed() {
        let mcp = "mcp:server-1:search".to_owned();
        let mut view = view(Vec::new());
        change(&mut view, &mcp, PhoneToolRuleChange::Turn { on: true });
        let project = Some("dir-1".to_owned());
        change(
            &mut view,
            "command_run",
            PhoneToolRuleChange::Project { project },
        );
        let snapshot_rows = snapshot(view.clone()).rows;
        let saved = snapshot_rows
            .iter()
            .find(|row| row.tool == mcp)
            .expect("its rule");
        assert_eq!(
            (saved.approval, saved.built_in),
            (PhoneApproval::Ask, false)
        );
        change(&mut view, &mcp, PhoneToolRuleChange::Turn { on: false });
        change(&mut view, "command_run", PhoneToolRuleChange::Reset);
        assert!(view.policy.rules.is_empty());
        assert!(!view.policy.internet);
    }
}
