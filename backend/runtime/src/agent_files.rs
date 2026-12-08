//! Agents written as markdown files in Claude Code's format: `name`,
//! `description`, `tools` and `model` in the header, the prompt as the body.
//! They come from the personal agents folders and the project's
//! `.claude/agents/`, and are read-only: the file is the source of truth.
use crate::skills::files::Root;
use crate::skills::Locations;
use kanto_contracts::configuration::StoredAgent;
use kanto_contracts::skills::{FileAgent, SkillScope};
use std::path::Path;

const FILE_LIMIT: usize = 256 * 1024;
/// Every agent is stored with each run, so the files taken are bounded together.
const MAX_AGENTS: usize = 32;
const TOTAL_LIMIT: usize = 256 * 1024;

/// Agent files of both scopes. A project file wins over a personal one of the
/// same name. Loading stops taking files once the count or the stored size is
/// used up. A linked folder or file is left out.
pub fn load(locations: &Locations) -> Vec<FileAgent> {
    let mut agents: Vec<FileAgent> = Vec::new();
    let mut total = 0;
    for scope in [SkillScope::Project, SkillScope::Personal] {
        for root in locations.agent_roots(scope) {
            for name in root.list().files {
                if agents.len() >= MAX_AGENTS {
                    break;
                }
                let Some(agent) = read(&root, &name, scope) else {
                    continue;
                };
                // The size the run snapshot will take, escaping included.
                let size = serde_json::to_string(&agent).map_or(usize::MAX, |json| json.len());
                if total + size > TOTAL_LIMIT || agents.iter().any(|other| other.id == agent.id) {
                    continue;
                }
                total += size;
                agents.push(agent);
            }
        }
    }
    agents.sort_by(|a, b| a.id.cmp(&b.id));
    agents
}

fn read(root: &Root, file_name: &str, scope: SkillScope) -> Option<FileAgent> {
    let file = Path::new(file_name);
    if file.extension()? != "md" {
        return None;
    }
    let (bytes, _) = root.read_limited(file, FILE_LIMIT + 1)?;
    if bytes.len() > FILE_LIMIT {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let document = crate::frontmatter::parse(&text)?;
    let name = document
        .text("name")
        .or_else(|| file.file_stem()?.to_str().map(str::to_owned))?;
    if !crate::skills::valid_name(&name) {
        return None;
    }
    Some(FileAgent {
        id: name.clone(),
        description: document.text("description").unwrap_or_default(),
        tools: document.list("tools").map(|tools| {
            let mut mapped: Vec<String> = Vec::new();
            for tool in tools.iter().flat_map(|tool| kanto_tools(tool)) {
                if !mapped.contains(&tool) {
                    mapped.push(tool);
                }
            }
            mapped
        }),
        model: document.text("model"),
        prompt: document.body.trim().to_owned(),
        path: root.path().join(file).display().to_string(),
        name,
        scope,
    })
}

/// Kanto's tools for one Claude Code tool name. A name that is already a
/// Kanto tool name is kept; anything else Kanto does not have maps to nothing.
fn kanto_tools(name: &str) -> Vec<String> {
    let mapped: &[&str] = match name {
        "Read" => &["file_read"],
        "Grep" => &["grep"],
        "Glob" => &["glob"],
        "LS" => &["glob"],
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => &["file_patch"],
        "Bash" => &["command_run", "command_output", "command_stop"],
        "BashOutput" | "KillShell" => &["command_output", "command_stop"],
        "WebFetch" => &["web_fetch"],
        "WebSearch" => &["web_search"],
        "Task" | "Agent" => &["subagent_start"],
        "TodoWrite" => &["todo_write"],
        other => return vec![other.to_owned()],
    };
    mapped.iter().map(|tool| (*tool).to_owned()).collect()
}

/// Resolve supported aliases; keep explicit pins for worker admission to validate.
pub fn into_subagent(
    agent: &FileAgent,
    chat_provider: &str,
    _chat_model: &str,
    available_models: &[String],
) -> StoredAgent {
    let inherits = agent
        .model
        .as_deref()
        .is_none_or(|model| model == "inherit");
    let wanted = agent.model.as_deref().unwrap_or("inherit").to_lowercase();
    let model = if inherits {
        ""
    } else {
        available_models
            .iter()
            .find(|model| model.eq_ignore_ascii_case(&wanted))
            .or_else(|| unique_claude_model(&wanted, available_models))
            .map(String::as_str)
            .unwrap_or_else(|| agent.model.as_deref().unwrap_or_default())
    };
    StoredAgent {
        id: agent.id.clone(),
        name: agent.name.clone(),
        is_main_agent: false,
        is_subagent: true,
        description: agent.description.clone(),
        icon: String::new(),
        provider: if inherits {
            String::new()
        } else {
            chat_provider.to_owned()
        },
        model: model.to_owned(),
        default_thinking_variant: "Default".into(),
        prompt: agent.prompt.clone(),
        tools: agent.tools.clone(),
        tail: None,
        model_selection: None,
    }
}

fn unique_claude_model<'a>(alias: &str, available_models: &'a [String]) -> Option<&'a String> {
    if !matches!(alias, "sonnet" | "opus" | "haiku") {
        return None;
    }
    let mut matches = available_models.iter().filter(|id| {
        let id = id.rsplit('/').next().unwrap_or(id).to_ascii_lowercase();
        id.strip_prefix("claude-")
            .is_some_and(|name| name.split('-').any(|part| part == alias))
    });
    let model = matches.next()?;
    // An unresolved alias is rejected as an unavailable pin at worker admission.
    matches.next().is_none().then_some(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(text: &str) -> FileAgent {
        let dir = std::env::temp_dir().join(format!("kanto-agent-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("reviewer.md"), text).unwrap();
        let root = Root::new(&dir).unwrap();
        let agent = read(&root, "reviewer.md", SkillScope::Project).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        agent
    }

    #[test]
    fn reads_claude_code_format_and_maps_tools() {
        let agent = agent("---\nname: code-reviewer\ndescription: Reviews diffs\ntools: Read, Grep, Bash, WebSearch, WebFetch, mcp__x__y\nmodel: sonnet\n---\nYou review code.\n");
        assert_eq!(agent.id, "code-reviewer");
        assert_eq!(agent.prompt, "You review code.");
        assert_eq!(
            agent.tools.unwrap(),
            [
                "file_read",
                "grep",
                "command_run",
                "command_output",
                "command_stop",
                "web_search",
                "web_fetch",
                "mcp__x__y"
            ]
        );
        assert_eq!(agent.model.as_deref(), Some("sonnet"));
    }

    #[test]
    fn a_file_without_tools_inherits_every_tool_and_the_name_falls_back_to_the_file() {
        let agent = agent("---\ndescription: Helper\n---\nHelp.\n");
        assert_eq!(agent.id, "reviewer");
        assert_eq!(agent.tools, None);
    }

    #[test]
    fn oversized_files_and_too_many_agents_are_dropped() {
        let dir = std::env::temp_dir().join(format!("kanto-agents-{}", uuid::Uuid::new_v4()));
        let agents = dir.join("project/.claude/agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(
            agents.join("huge.md"),
            format!("---\nname: huge\n---\n{}", "x".repeat(FILE_LIMIT + 1)),
        )
        .unwrap();
        for index in 0..MAX_AGENTS + 5 {
            std::fs::write(
                agents.join(format!("a{index:02}.md")),
                format!("---\nname: a{index:02}\n---\nHi.\n"),
            )
            .unwrap();
        }
        let locations = Locations {
            data_dir: dir.join("data"),
            home: Some(dir.join("home")),
            project: Some(dir.join("project")),
            opened_project: None,
        };
        let loaded = load(&locations);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(loaded.len(), MAX_AGENTS);
        assert!(loaded.iter().all(|agent| agent.id != "huge"));
    }

    #[cfg(unix)]
    #[test]
    fn linked_agent_files_and_roots_are_not_read_and_tools_are_deduplicated() {
        let dir = std::env::temp_dir().join(format!("kanto-agents-{}", uuid::Uuid::new_v4()));
        let agents = dir.join("project/.claude/agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::create_dir_all(dir.join("outside")).unwrap();
        std::fs::write(
            dir.join("outside/secret.md"),
            "---\nname: secret\n---\nPrivate.",
        )
        .unwrap();
        std::os::unix::fs::symlink(dir.join("outside/secret.md"), agents.join("secret.md"))
            .unwrap();
        std::fs::write(
            agents.join("busy.md"),
            "---\nname: busy\ntools: Read, Read, Grep, Read\n---\nWork.\n",
        )
        .unwrap();
        let locations = Locations {
            data_dir: dir.join("data"),
            home: Some(dir.join("home")),
            project: Some(dir.join("project")),
            opened_project: None,
        };
        let loaded = load(&locations);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].tools.as_deref().unwrap(), ["file_read", "grep"]);

        std::fs::remove_dir_all(dir.join("project/.claude")).unwrap();
        std::os::unix::fs::symlink(dir.join("outside"), dir.join("project/.claude")).unwrap();
        assert!(load(&locations).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_agent_is_counted_by_its_stored_size() {
        let dir = std::env::temp_dir().join(format!("kanto-agents-{}", uuid::Uuid::new_v4()));
        let agents = dir.join("project/.claude/agents");
        std::fs::create_dir_all(&agents).unwrap();
        // Each control character is stored as six bytes, so this body is too big
        // although the file itself is under the file limit.
        std::fs::write(
            agents.join("escaped.md"),
            format!(
                "---\nname: escaped\n---\n{}",
                "\u{1}".repeat(FILE_LIMIT / 2)
            ),
        )
        .unwrap();
        let locations = Locations {
            data_dir: dir.join("data"),
            home: Some(dir.join("home")),
            project: Some(dir.join("project")),
            opened_project: None,
        };
        let loaded = load(&locations);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(loaded.is_empty());
    }

    #[test]
    fn model_aliases_resolve_and_unavailable_pins_are_not_replaced() {
        let agent = agent("---\nname: a\nmodel: opus\n---\nx\n");
        let available = vec!["gpt-x".to_owned(), "claude-opus-5".to_owned()];
        assert_eq!(
            into_subagent(&agent, "p", "gpt-x", &available).model,
            "claude-opus-5"
        );
        assert_eq!(into_subagent(&agent, "p", "gpt-x", &[]).model, "opus");
        let ambiguous = ["anthropic/claude-opus-5", "claude-3-opus-20240229"].map(str::to_owned);
        assert_eq!(
            into_subagent(&agent, "p", "gpt-x", &ambiguous).model,
            "opus"
        );
        let unrelated = ["my-opus-model"].map(str::to_owned);
        assert_eq!(
            into_subagent(&agent, "p", "gpt-x", &unrelated).model,
            "opus"
        );
        let inherit = FileAgent {
            model: Some("inherit".into()),
            ..agent.clone()
        };
        assert_eq!(into_subagent(&inherit, "p", "gpt-x", &available).model, "");
        assert!(into_subagent(&inherit, "p", "gpt-x", &available)
            .provider
            .is_empty());
        let omitted = FileAgent {
            model: None,
            ..inherit.clone()
        };
        let profile = into_subagent(&omitted, "p", "gpt-x", &available);
        assert!(profile.provider.is_empty() && profile.model.is_empty());
        let unknown = FileAgent {
            model: Some("no-such".into()),
            ..agent
        };
        assert_eq!(
            into_subagent(&unknown, "p", "gpt-x", &available).model,
            "no-such"
        );
    }
}
