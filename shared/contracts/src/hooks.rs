//! Safe hook configuration and activity. No public event dispatch or admitted grants.
use serde::{Deserialize, Serialize};

pub const HOOK_SCHEMA_VERSION: u16 = 1;
pub const MAX_HOOKS: usize = 200;
/// At most 32 definitions, each stored in at most 64 KiB of JSON.
pub const HOOK_LIST_PAGE_SIZE: usize = 32;
// A 4096-byte tool path can be escaped in both the target and snapshot.
pub const MAX_METADATA_BYTES: usize = 64 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEventKind {
    BeforeRun,
    BeforeTool,
    AfterTool,
    AfterFileEdit,
    BeforeSuccess,
    Finished,
    Failed,
    /// A new thing needs the owner: a bot ask, a question, a failed run, a connector that
    /// is down or a schedule that waits. It runs once per thing and never gates anything.
    NeedsYou,
}
impl HookEventKind {
    /// Every event, in the order the hook editor lists them.
    pub const ALL: [Self; 8] = [
        Self::BeforeRun,
        Self::BeforeTool,
        Self::AfterTool,
        Self::AfterFileEdit,
        Self::BeforeSuccess,
        Self::Finished,
        Self::Failed,
        Self::NeedsYou,
    ];
    pub fn has_tool_filters(self) -> bool {
        matches!(
            self,
            Self::BeforeTool | Self::AfterTool | Self::AfterFileEdit
        )
    }

    pub fn is_gate(self) -> bool {
        matches!(
            self,
            Self::BeforeRun | Self::BeforeTool | Self::BeforeSuccess
        )
    }
    /// Whether the event can match an exact file target.
    pub fn supports_file_globs(self) -> bool {
        matches!(
            self,
            Self::BeforeTool | Self::AfterTool | Self::AfterFileEdit
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::BeforeRun => "Before run",
            Self::BeforeTool => "Before tool",
            Self::AfterTool => "After tool",
            Self::AfterFileEdit => "After file edit",
            Self::BeforeSuccess => "Before successful finalization",
            Self::Finished => "Run finished",
            Self::Failed => "Run failed",
            Self::NeedsYou => "Needs you",
        }
    }
}
/// What a Needs you hook receives on its standard input. Names things; never a credential,
/// a message or a secret value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeedsYouPayload {
    /// The attention kind: `question`, `bot_ask`, `failed_run`, `connector_down`,
    /// `schedule_blocked`, `schedule_result`, `secret_expiring`,
    /// `account_sign_in`, `quota_low` or `reset_expiring`.
    pub kind: String,
    /// A short plain title for the thing.
    pub title: String,
    pub bot: Option<String>,
    pub project: Option<String>,
    /// The machine that raised it, by its name.
    pub machine: String,
    pub chat_id: Option<i64>,
    /// The same id the attention feed uses; a hook fires once per id.
    pub event_id: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HookScope {
    Machine,
    Project { directory_id: String },
    Bot { bot_id: String },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookOriginalOutcome {
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookFilter {
    pub tool_kinds: Vec<String>,
    /// Project-relative glob; matched against canonical path, never evaluated as code.
    pub file_globs: Vec<String>,
    pub outcomes: Vec<HookOriginalOutcome>,
    /// Match the full shell command, without evaluating it as code.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command_patterns: Vec<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookFailurePolicy {
    Required,
    Warn,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookSecretBinding {
    pub secret_id: String,
    pub expected_revision: i64,
    pub environment_name: String,
}
/// A program a hook runs. Its scope picks the folder: a hook for one project runs in
/// that project; any other runs in the project of the run that set it off, through that
/// run's own engine and access.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookCommand {
    pub executable: String,
    pub arguments: Vec<String>,
    pub cwd: String,
    pub secrets: Vec<HookSecretBinding>,
}
// Arguments are configuration, potentially sensitive; diagnostics never print them.
impl std::fmt::Debug for HookCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookCommand")
            .field("argument_count", &self.arguments.len())
            .field("secret_bindings", &self.secrets.len())
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HookCheck {
    /// Descriptor-relative read. Existence does not imply lint/test success.
    FileExists {
        directory_id: String,
        path: String,
    },
    /// Compare exact canonical disk bytes with the event's captured revision.
    FileRevisionUnchanged,
    Command {
        command: HookCommand,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HookAction {
    Command {
        command: HookCommand,
    },
    Check {
        check: HookCheck,
    },
    ManagedFormatter {
        command: HookCommand,
    },
    /// Durable Bot.id, not an agent profile or token. Connector owns binding/access.
    ConnectorNotification {
        bot_id: String,
        destination: crate::connectors::ExternalDestination,
    },
}
impl HookAction {
    pub fn command(&self) -> Option<&HookCommand> {
        match self {
            Self::Command { command }
            | Self::ManagedFormatter { command }
            | Self::Check {
                check: HookCheck::Command { command },
            } => Some(command),
            Self::Check {
                check: HookCheck::FileExists { .. } | HookCheck::FileRevisionUnchanged,
            }
            | Self::ConnectorNotification { .. } => None,
        }
    }

    /// The fixed project a file check reads. A command has none: its scope decides.
    pub fn directory_id(&self) -> Option<&str> {
        match self {
            Self::Check {
                check: HookCheck::FileExists { directory_id, .. },
            } => Some(directory_id),
            Self::Command { .. }
            | Self::Check {
                check: HookCheck::Command { .. } | HookCheck::FileRevisionUnchanged,
            }
            | Self::ManagedFormatter { .. }
            | Self::ConnectorNotification { .. } => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Command { .. } => "Command",
            Self::Check { .. } => "Check",
            Self::ManagedFormatter { .. } => "Managed formatter",
            Self::ConnectorNotification { .. } => "Connector notification",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookDraft {
    pub schema_version: u16,
    pub name: String,
    pub event: HookEventKind,
    pub scope: HookScope,
    pub filter: HookFilter,
    pub action: HookAction,
    pub timeout_seconds: u16,
    pub failure_policy: HookFailurePolicy,
    pub order: i32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookDefinition {
    pub id: String,
    pub revision: i64,
    pub enabled: bool,
    pub draft: HookDraft,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookSaveRequest {
    pub id: String,
    pub expected_revision: i64,
    pub mutation_id: String,
    pub draft: HookDraft,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookEnableRequest {
    pub id: String,
    pub expected_revision: i64,
    pub mutation_id: String,
    pub enabled: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookDeleteRequest {
    pub id: String,
    pub expected_revision: i64,
    pub mutation_id: String,
    pub confirmed: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookDuplicateRequest {
    pub source_id: String,
    pub expected_revision: i64,
    pub new_id: String,
    pub mutation_id: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookImportRequest {
    pub definitions: Vec<HookSaveRequest>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookInvocationState {
    Pending,
    Running,
    Passed,
    Warned,
    Blocked,
    Failed,
    Cancelled,
    Unknown,
}
impl HookInvocationState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Running => "Running",
            Self::Passed => "Passed",
            Self::Warned => "Warning",
            Self::Blocked => "Blocked",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Unknown => "Unknown",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookInvocationView {
    pub sequence: i64,
    pub id: String,
    pub hook_id: String,
    pub definition_revision: i64,
    pub event: HookEventKind,
    pub event_id: String,
    pub run_id: Option<String>,
    pub is_test: bool,
    pub state: HookInvocationState,
    pub original_outcome: Option<HookOriginalOutcome>,
    pub started_at: i64,
    pub duration_ms: Option<u64>,
    /// Safe runtime-generated diagnostic, never upstream error bodies.
    pub summary: String,
    /// Untrusted output may contain credentials even without secret injection.
    /// None means withheld, not empty output or a passing check.
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub output_withheld: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookActivityRequest {
    pub hook_id: Option<String>,
    pub before_sequence: Option<i64>,
    pub limit: u16,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookActivityPage {
    pub invocations: Vec<HookInvocationView>,
    pub next_before: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookTestRequest {
    pub id: String,
    pub expected_revision: i64,
    pub operation_id: String,
    pub confirmed_effects: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookTestPreview {
    pub definition: HookDefinition,
    pub support: HookSupport,
    pub consequence: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookSupport {
    pub available: bool,
    pub reason: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookGateView {
    pub allowed: bool,
    pub invocations: Vec<HookInvocationView>,
    pub explanation: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_events_have_stable_names_and_order() {
        assert_eq!(
            serde_json::to_value(HookEventKind::ALL).unwrap(),
            serde_json::json!([
                "before_run",
                "before_tool",
                "after_tool",
                "after_file_edit",
                "before_success",
                "finished",
                "failed",
                "needs_you"
            ])
        );
    }
    #[test]
    fn public_intent_rejects_authority_and_unknown_fields() {
        assert!(serde_json::from_str::<HookTestRequest>(r#"{"id":"h","expected_revision":1,"operation_id":"t","confirmed_effects":true,"principal":"owner"}"#).is_err());
        assert!(serde_json::from_str::<HookScope>(r#"{"kind":"bot","agent_id":"main"}"#).is_err());
    }
    #[test]
    fn command_debug_does_not_print_arguments_or_secret_references() {
        let command = HookCommand {
            executable: "sensitive-executable".into(),
            arguments: vec!["sensitive-argument".into()],
            cwd: ".".into(),
            secrets: vec![HookSecretBinding {
                secret_id: "secret-name".into(),
                expected_revision: 1,
                environment_name: "KEY".into(),
            }],
        };
        let text = format!("{command:?}");
        for value in [
            "sensitive-executable",
            "sensitive-argument",
            "secret-name",
            "KEY",
        ] {
            assert!(!text.contains(value));
        }
    }
}
