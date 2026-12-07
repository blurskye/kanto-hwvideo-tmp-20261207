use serde_json::{json, Value};

pub const AGENTFOX_CLI_SKILL: &str = include_str!("../skills/agentfox/SKILL.md");
pub const AGENTFOX_MCP_SKILL: &str = include_str!("../skills/agentfox/MCP.md");
pub const AGENTFOX_SKILL_URI: &str = "agentfox://skill/agentfox";
pub const SKILL_SECTIONS: &[&str] = &[
    "core",
    "observation",
    "interaction",
    "state",
    "advanced",
    "debugging",
];

#[derive(Clone, Copy)]
pub enum SkillSurface {
    Cli,
    Mcp,
}

impl SkillSurface {
    fn name(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Mcp => "mcp",
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::Cli => AGENTFOX_CLI_SKILL,
            Self::Mcp => AGENTFOX_MCP_SKILL,
        }
    }
}

pub fn skill_uri(surface: SkillSurface, section: &str) -> String {
    format!("{AGENTFOX_SKILL_URI}/{}/{section}", surface.name())
}

pub fn skill_index(surface: SkillSurface) -> Value {
    json!({
        "success": true,
        "surface": surface.name(),
        "uri": format!("{AGENTFOX_SKILL_URI}/{}", surface.name()),
        "sections": SKILL_SECTIONS,
        "start": "core",
        "get": match surface {
            SkillSurface::Cli => json!("agentfox skill get SECTION"),
            SkillSurface::Mcp => json!({"name":"browser.state","arguments":{"op":"skill","action":"get","section":"SECTION"}}),
        },
    })
}

pub fn skill_page(surface: SkillSurface, section: &str) -> Option<Value> {
    if !SKILL_SECTIONS.contains(&section) {
        return None;
    }
    let marker = format!("\n## {section}\n");
    let source = surface.source();
    let start = source.find(&marker)? + marker.len();
    let end = source[start..]
        .find("\n## ")
        .map_or(source.len(), |offset| start + offset);
    let position = SKILL_SECTIONS.iter().position(|value| *value == section)?;
    Some(json!({
        "success": true,
        "surface": surface.name(),
        "section": section,
        "previous": position.checked_sub(1).map(|index| SKILL_SECTIONS[index]),
        "next": SKILL_SECTIONS.get(position + 1),
        "uri": skill_uri(surface, section),
        "text": source[start..end].trim(),
        "sections": SKILL_SECTIONS,
    }))
}

pub fn skill_response(
    surface: SkillSurface,
    action: &str,
    section: Option<&str>,
) -> Result<Value, String> {
    match action {
        "list" => Ok(skill_index(surface)),
        "get" => {
            let section = section.unwrap_or("core");
            skill_page(surface, section).ok_or_else(|| {
                format!(
                    "unknown skill section {section:?}; choose {}",
                    SKILL_SECTIONS.join(", ")
                )
            })
        }
        "full" => Ok(json!({
            "success": true,
            "surface": surface.name(),
            "section": "full",
            "uri": format!("{}/{}/full", AGENTFOX_SKILL_URI, surface.name()),
            "text": surface.source().trim(),
            "sections": SKILL_SECTIONS,
        })),
        _ => Err("skill action must be list, get, or full".into()),
    }
}

pub fn read_mcp_skill_uri(uri: &str) -> Option<Value> {
    if uri == AGENTFOX_SKILL_URI {
        return Some(skill_index(SkillSurface::Mcp));
    }
    let section = uri.strip_prefix(&format!("{AGENTFOX_SKILL_URI}/mcp/"))?;
    skill_page(SkillSurface::Mcp, section)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_bounded_distinct_and_complete() {
        for surface in [SkillSurface::Cli, SkillSurface::Mcp] {
            for section in SKILL_SECTIONS {
                let page = skill_page(surface, section).unwrap();
                let text = page["text"].as_str().unwrap();
                assert!(!text.is_empty());
                assert!(text.len() < 5000, "{section} page is too large");
            }
        }
        assert_ne!(
            skill_page(SkillSurface::Cli, "core").unwrap()["text"],
            skill_page(SkillSurface::Mcp, "core").unwrap()["text"]
        );
        assert!(skill_page(SkillSurface::Cli, "missing").is_none());
        assert_eq!(
            skill_response(SkillSurface::Cli, "full", None).unwrap()["text"],
            AGENTFOX_CLI_SKILL.trim()
        );
        assert_eq!(
            skill_response(SkillSurface::Mcp, "full", None).unwrap()["text"],
            AGENTFOX_MCP_SKILL.trim()
        );
    }
}
