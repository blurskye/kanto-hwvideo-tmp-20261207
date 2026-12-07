//! Settings intent, never a grant to an executor. Existing runtime authority is an upper bound.
use serde::{Deserialize, Serialize};

/// Includes remembered Off choices and restrictions for disabled integrations.
pub const MAX_TOOL_RULES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolApproval {
    Off,
    Default,
    AlwaysAllow,
}

impl ToolApproval {
    /// The effective approval when the owner has not saved a rule.
    pub fn for_tool(tool: &str) -> Self {
        if tool.starts_with("mcp:") || tool.starts_with("extension:") {
            Self::Off
        } else {
            Self::Default
        }
    }

    /// Whether the tool is available, subject to the run's other restrictions.
    pub fn is_on(self) -> bool {
        self != Self::Off
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolRule {
    pub tool: String,
    pub approval: ToolApproval,
    /// A switch (as opposed to an explicit picker choice) remembers Always allow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_approval: Option<ToolApproval>,
    /// None adds no restriction; empty explicitly permits no targets.
    pub projects: Option<Vec<String>>,
    /// Canonical descriptor-relative path prefixes, not globs or cwd confinement.
    pub paths: Option<Vec<String>>,
    /// Exact executable identities measured by the protected supervisor.
    pub programs: Option<Vec<String>>,
    /// Exact lower-case hosts measured at dispatch; redirects must be checked too.
    pub hosts: Option<Vec<String>>,
}
impl ToolRule {
    /// The default editable rule, without additional project, path, program or host limits.
    pub fn unrestricted(tool: String) -> Self {
        Self {
            approval: ToolApproval::for_tool(&tool),
            tool,
            previous_approval: None,
            projects: None,
            paths: None,
            programs: None,
            hosts: None,
        }
    }
    /// Explicit picker selection replaces the previous approval.
    pub fn set_approval(&mut self, approval: ToolApproval) {
        self.approval = approval;
        self.previous_approval = None;
    }

    /// Change availability without losing a previously selected Always allow.
    pub fn set_on(&mut self, on: bool) {
        match (self.approval, on) {
            (ToolApproval::Off, true) => {
                self.approval = self
                    .previous_approval
                    .take()
                    .unwrap_or(ToolApproval::Default);
            }
            (ToolApproval::AlwaysAllow, false) => {
                self.previous_approval = Some(ToolApproval::AlwaysAllow);
                self.approval = ToolApproval::Off;
            }
            (ToolApproval::Default, false) => self.set_approval(ToolApproval::Off),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolPolicy {
    pub rules: Vec<ToolRule>,
    pub internet: bool,
}

impl ToolPolicy {
    /// The current tool approval, whether explicit or implicit.
    pub fn approval(&self, tool: &str) -> ToolApproval {
        self.rules
            .iter()
            .find(|rule| rule.tool == tool)
            .map_or_else(|| ToolApproval::for_tool(tool), |rule| rule.approval)
    }

    /// Change availability in the single rule record.
    pub fn set_tool_on(&mut self, tool: &str, on: bool) {
        if let Some(rule) = self.rules.iter_mut().find(|rule| rule.tool == tool) {
            rule.set_on(on);
        } else if self.approval(tool).is_on() != on {
            let mut rule = ToolRule::unrestricted(tool.to_owned());
            rule.set_on(on);
            self.rules.push(rule);
        }
    }
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            internet: true,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolPolicyView {
    /// Public built-in tool identities supported by the selected runtime.
    pub tools: Vec<String>,
    pub revision: i64,
    pub policy: ToolPolicy,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveToolPolicy {
    pub expected_revision: i64,
    pub policy: ToolPolicy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restriction {
    Projects,
    Paths,
    Programs,
    Hosts,
}

impl Restriction {
    pub const ALL: [Self; 4] = [Self::Projects, Self::Paths, Self::Programs, Self::Hosts];
}

const MAX_RESTRICTION_ENTRIES: usize = 128;
const MAX_RESTRICTION_BYTES: usize = 4096;

#[derive(Debug)]
pub enum RestrictionError {
    TooMany,
    InvalidEntry,
    Path(String),
    Host(String),
}

impl std::fmt::Display for RestrictionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooMany => write!(
                f,
                "A restriction holds at most {MAX_RESTRICTION_ENTRIES} entries."
            ),
            Self::InvalidEntry => f.write_str(
                "An entry is empty, too long or contains a character that is not allowed.",
            ),
            Self::Path(path) => write!(
                f,
                "\"{path}\" is not a path inside the project. Use a relative path such as src/lib, with no leading /, no backslash, and no . or .. parts."
            ),
            Self::Host(host) => write!(
                f,
                "\"{host}\" is not an exact lower-case host name, such as api.example.com."
            ),
        }
    }
}
impl std::error::Error for RestrictionError {}

/// Validate the list and normalize trailing slashes on relative path prefixes.
pub fn parse_restriction<'a>(
    kind: Restriction,
    entries: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<String>, RestrictionError> {
    let mut parsed = Vec::new();
    for entry in entries {
        if parsed.len() == MAX_RESTRICTION_ENTRIES {
            return Err(RestrictionError::TooMany);
        }
        if entry.is_empty() || entry.len() > MAX_RESTRICTION_BYTES || entry.contains('\0') {
            return Err(RestrictionError::InvalidEntry);
        }
        let normalized = match kind {
            Restriction::Paths => {
                let path = entry.strip_suffix('/').unwrap_or(entry);
                if entry.starts_with('/') || !relative_path(path) {
                    return Err(RestrictionError::Path(entry.to_owned()));
                }
                path
            }
            Restriction::Hosts
                if !entry.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'.' | b'-')
                }) =>
            {
                return Err(RestrictionError::Host(entry.to_owned()));
            }
            _ => entry,
        };
        parsed.push(normalized.to_owned());
    }
    Ok(parsed)
}

/// Check the canonical relative path syntax used for both prefixes and measured paths.
pub fn relative_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_save_and_load_share_the_rule_wire_format() {
        let request: SaveToolPolicy = serde_json::from_str(
            r#"{"expected_revision":3,"policy":{"internet":false,"rules":[{"tool":"file_write","approval":"off","projects":null,"paths":null,"programs":null,"hosts":null}]}}"#,
        )
        .unwrap();
        let view = ToolPolicyView {
            revision: 4,
            tools: vec!["file_write".into()],
            policy: request.policy.clone(),
        };
        let wire = serde_json::to_value(view).unwrap();
        assert_eq!(wire["policy"]["rules"][0]["approval"], "off");
        assert_eq!(wire["policy"]["internet"], false);
        assert_eq!(
            serde_json::from_value::<ToolPolicyView>(wire)
                .unwrap()
                .policy,
            request.policy
        );
    }

    #[test]
    fn rejects_claimed_authority_and_round_trips_all_approvals() {
        assert!(serde_json::from_str::<SaveToolPolicy>(
            r#"{"expected_revision":0,"policy":{"rules":[],"internet":false},"principal":"admin"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<SaveToolPolicy>(
            r#"{"expected_revision":0,"policy":{"rules":[]}}"#
        )
        .is_err());
        let mut r = ToolRule::unrestricted("file_read".into());
        r.paths = Some(vec![]);
        for (choice, wire) in [
            (ToolApproval::Default, "default"),
            (ToolApproval::AlwaysAllow, "always_allow"),
            (ToolApproval::Off, "off"),
        ] {
            r.set_approval(choice);
            let json = serde_json::to_value(&r).unwrap();
            assert_eq!(json["approval"], wire);
            assert_eq!(serde_json::from_value::<ToolRule>(json).unwrap(), r);
        }
    }
    #[test]
    fn switching_a_tool_off_and_back_restores_its_approval_and_limits() {
        let mut policy = ToolPolicy::default();
        assert_eq!(policy.approval("browser"), ToolApproval::Default);
        let key = "mcp:server:search";
        assert_eq!(policy.approval(key), ToolApproval::Off);
        policy.set_tool_on(key, true);
        assert_eq!(policy.approval(key), ToolApproval::Default);
        policy.rules[0].hosts = Some(vec!["example.test".into()]);
        policy.rules[0].set_approval(ToolApproval::AlwaysAllow);
        policy.set_tool_on(key, false);
        let mut policy: ToolPolicy =
            serde_json::from_str(&serde_json::to_string(&policy).unwrap()).unwrap();
        assert_eq!(policy.approval(key), ToolApproval::Off);
        policy.set_tool_on(key, true);
        assert_eq!(policy.approval(key), ToolApproval::AlwaysAllow);
        assert_eq!(policy.rules[0].hosts.as_ref().unwrap(), &["example.test"]);
        policy.rules[0].set_approval(ToolApproval::Off);
        policy.set_tool_on(key, true);
        assert_eq!(policy.approval(key), ToolApproval::Default);
    }
}
