//! The settings words for tool rules: the approval a rule asks for, the restrictions a rule can
//! hold, and the built-in tools a rule can name. The graphical and native settings both use these.

use kanto_contracts::tools::policy::{
    parse_restriction, Restriction, RestrictionError, ToolApproval, ToolRule,
};

/// The tools Kanto itself offers, in the order the settings list them.
pub const BUILTIN_TOOLS: &[&str] = &[
    "list_projects",
    "tool_search",
    "glob",
    "grep",
    "file_read",
    "read_attachment",
    "file_patch",
    "command_run",
    "todo_write",
    "set_chat_project",
    "propose_plan",
    "create_project",
    "create_task",
    "subagent_start",
    "subagent_list",
    "subagent_stop",
    "subagent_message",
    "memory",
    "web_fetch",
    "command_output",
    "command_stop",
    "ask_user",
    "show",
];

/// The order of the prominent built-in rules. Other rules follow them.
pub fn tool_order(id: &str) -> u8 {
    match id {
        "command_run" => 0,
        "file_patch" => 1,
        "web_search" | "web_fetch" => 2,
        "browser" => 3,
        "subagent_start" => 4,
        "todo_write" => 5,
        _ => 6,
    }
}

/// Display text for built-ins with a named row in Settings.
pub fn tool_display(id: &str) -> Option<(&'static str, &'static str)> {
    Some(match id {
        "command_run" => ("Run commands", "Shell commands on this machine"),
        "file_patch" => ("Edit files", "Create, change and delete files"),
        "file_write" => ("Write files", "Create or replace files"),
        "web_search" => ("Web search", "Search and read web pages"),
        "web_fetch" => ("Read web pages", "Fetch and read web pages"),
        "browser" => ("Browser", "Loads the browser skill to open and use pages"),
        "subagent_start" => ("Subagents", "Hand separate work to another agent"),
        "todo_write" => ("Todo list", "Track steps for longer work"),
        _ => return None,
    })
}

/// The label for a saved tool rule choice.
pub fn rule_label(choice: ToolApproval) -> &'static str {
    match choice {
        ToolApproval::Default => "Default",
        ToolApproval::AlwaysAllow => "Always allow",
        ToolApproval::Off => "Off",
    }
}

/// The words a restriction shows.
pub fn restriction_label(restriction: Restriction) -> &'static str {
    match restriction {
        Restriction::Projects => "Project directory IDs",
        Restriction::Paths => "Project-relative path prefixes",
        Restriction::Programs => "Exact executor program identities",
        Restriction::Hosts => "Exact network hosts",
    }
}

/// The list a rule restricts this way. `None` means the rule adds no restriction of this kind.
pub fn restriction_list(rule: &ToolRule, restriction: Restriction) -> Option<&Vec<String>> {
    match restriction {
        Restriction::Projects => rule.projects.as_ref(),
        Restriction::Paths => rule.paths.as_ref(),
        Restriction::Programs => rule.programs.as_ref(),
        Restriction::Hosts => rule.hosts.as_ref(),
    }
}

/// Sets the list a rule restricts this way. `None` removes the restriction; an empty list permits
/// nothing.
pub fn set_restriction(rule: &mut ToolRule, restriction: Restriction, values: Option<Vec<String>>) {
    match restriction {
        Restriction::Projects => rule.projects = values,
        Restriction::Paths => rule.paths = values,
        Restriction::Programs => rule.programs = values,
        Restriction::Hosts => rule.hosts = values,
    }
}

/// Parse an editor's lines, ignoring rows that are blank before normalization.
pub fn parse_entries(
    restriction: Restriction,
    text: &str,
) -> Result<Vec<String>, RestrictionError> {
    parse_restriction(
        restriction,
        text.lines()
            .map(str::trim)
            .filter(|entry| !entry.is_empty()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule() -> ToolRule {
        ToolRule {
            tool: "file_read".into(),
            approval: ToolApproval::Off,
            previous_approval: None,
            projects: None,
            paths: None,
            programs: None,
            hosts: None,
        }
    }

    #[test]
    fn an_empty_restriction_permits_nothing_and_none_removes_it() {
        let mut rule = rule();
        set_restriction(&mut rule, Restriction::Paths, Some(Vec::new()));
        assert_eq!(
            restriction_list(&rule, Restriction::Paths),
            Some(&Vec::new())
        );
        set_restriction(&mut rule, Restriction::Paths, None);
        assert_eq!(restriction_list(&rule, Restriction::Paths), None);
    }

    #[test]
    fn a_trailing_slash_and_blank_lines_are_not_saved() {
        let cleaned = parse_entries(Restriction::Paths, "  src/  \n\nlib").unwrap();
        assert_eq!(cleaned, ["src", "lib"]);
    }

    #[test]
    fn paths_must_stay_inside_the_project() {
        for path in ["/", "///", "/etc", "src/../x", "src//x"] {
            assert!(parse_entries(Restriction::Paths, path).is_err());
        }
        assert_eq!(
            parse_entries(Restriction::Paths, "src/lib").unwrap(),
            ["src/lib"]
        );
    }

    #[test]
    fn hosts_are_exact_lower_case_names() {
        assert!(parse_entries(Restriction::Hosts, "API.example.com").is_err());
        assert_eq!(
            parse_entries(Restriction::Hosts, "api.example.com").unwrap(),
            ["api.example.com"]
        );
    }

    #[test]
    fn built_in_tool_names_are_unique() {
        let mut names = BUILTIN_TOOLS.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), BUILTIN_TOOLS.len());
    }
}
