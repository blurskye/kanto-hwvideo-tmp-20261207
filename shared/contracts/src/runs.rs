//! Durable run read/event wire contracts. No execution or transport ownership.
use crate::{decimal, providers::ProviderFailureReason};
use serde::{Deserialize, Serialize};
pub mod access;
pub mod history;
pub mod pieces;
pub mod questions;
pub mod submissions;
pub mod workers;

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunMode {
    #[default]
    Build,
    Plan,
}

/// Durable attempt lifecycle states. The wire spelling is the stored
/// `lifecycle_status` value; unknown values fail parsing instead of being
/// coerced into a terminal or active state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunLifecycleState {
    Queued,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl RunLifecycleState {
    pub const ALL: [Self; 7] = [
        Self::Queued,
        Self::Running,
        Self::Cancelling,
        Self::Completed,
        Self::Failed,
        Self::Cancelled,
        Self::Interrupted,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    /// Non-terminal states that still own an attempt. Views derive liveness
    /// from this instead of string-matching the wire spelling.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Cancelling)
    }
}

impl std::str::FromStr for RunLifecycleState {
    type Err = UnknownRunLifecycleState;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "cancelling" => Ok(Self::Cancelling),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "interrupted" => Ok(Self::Interrupted),
            _ => Err(UnknownRunLifecycleState),
        }
    }
}

/// Stored lifecycle values outside the known set are a data error, never a
/// default outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownRunLifecycleState;

impl std::fmt::Display for UnknownRunLifecycleState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Unknown attempt lifecycle state")
    }
}

impl std::error::Error for UnknownRunLifecycleState {}

/// Durable attempt phase values. One typed owner shared by storage, the worker
/// inspection contract and frontend projection; unknown values fail parsing
/// instead of being coerced into a phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunPhase {
    Queued,
    Provider,
    Tool,
    Checks,
    Compaction,
    Settling,
    Cancelling,
    Terminal,
}

impl RunPhase {
    pub const ALL: [Self; 8] = [
        Self::Queued,
        Self::Provider,
        Self::Tool,
        Self::Checks,
        Self::Compaction,
        Self::Settling,
        Self::Cancelling,
        Self::Terminal,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Provider => "provider",
            Self::Tool => "tool",
            Self::Checks => "checks",
            Self::Compaction => "compaction",
            Self::Settling => "settling",
            Self::Cancelling => "cancelling",
            Self::Terminal => "terminal",
        }
    }
}

impl std::str::FromStr for RunPhase {
    type Err = UnknownRunPhase;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "queued" => Ok(Self::Queued),
            "provider" => Ok(Self::Provider),
            "tool" => Ok(Self::Tool),
            "checks" => Ok(Self::Checks),
            "compaction" => Ok(Self::Compaction),
            "settling" => Ok(Self::Settling),
            "cancelling" => Ok(Self::Cancelling),
            "terminal" => Ok(Self::Terminal),
            _ => Err(UnknownRunPhase),
        }
    }
}

/// Stored phase values outside the known set are a data error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownRunPhase;

impl std::fmt::Display for UnknownRunPhase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Unknown attempt phase")
    }
}

impl std::error::Error for UnknownRunPhase {}

/// Public execution intent submitted by a frontend. It contains only user
/// selections and intent; backend authority (principal, frozen configuration,
/// instruction snapshot, tool accounts, attachment manifest, catalog revision)
/// is never representable here. Unknown fields are rejected so a client cannot
/// smuggle backend-shaped fields into admission.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentChatIntent {
    /// Authorized project identity. Auto (None) can bind once to an existing grant;
    /// the backend persists that choice and later runs inherit the chat's project.
    #[serde(default)]
    #[serde(rename = "workspace_id")]
    pub project_directory_id: Option<String>,
    #[serde(default)]
    pub preferred_account_id: Option<String>,
    /// Explicit saved routing intent. Absent keeps existing exact-pin semantics.
    /// Stable IDs/revision, not a pseudo-provider or an authority snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_selection: Option<crate::providers::pools::ModelSelection>,
    #[serde(default)]
    pub chat_id: i64,
    /// The durable bot that answers this turn. Backend-validated against the
    /// principal and the chat's bots; None lets the backend route by @mention,
    /// then to the chat's lead bot.
    #[serde(default)]
    pub bot_id: Option<String>,
    /// Explicit requested restriction under current backend authorization. Missing,
    /// null or unknown public wire intent is rejected, never defaulted. Frontends
    /// resolve new-send/saved preferences before submitting to versioned admission.
    pub access_scope: access::AccessScope,
    /// Build normally or perform one planning turn; independent of access scope.
    #[serde(default)]
    pub mode: AgentRunMode,
    pub prompt: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub preferred_provider_id: Option<String>,
    #[serde(default)]
    pub preferred_model_id: Option<String>,
    #[serde(default)]
    pub thinking_variant: Option<crate::providers::ThinkingVariant>,
    /// Requested speed preference; admission validates availability and freezes
    /// the effective value for the attempt.
    #[serde(default)]
    pub speed_variant: Option<crate::providers::SpeedVariant>,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    /// This run's codemode choice. None keeps the machine's saved setting. The
    /// choice is frozen into this run's configuration snapshot only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codemode: Option<crate::configuration::Codemode>,
    /// The chat's worktree as a path inside the project. None (Agent picks) starts on
    /// the current checkout in the project folder without moving HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartedAgentRun {
    pub run_id: String,
    pub chat_id: i64,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActiveAgentRun {
    pub run_id: String,
    pub chat_id: i64,
    pub status: RunLifecycleState,
    pub mode: AgentRunMode,
    /// Event high-water mark captured with `transcript_message_id`.
    pub snapshot_sequence: i64,
    /// Highest canonical transcript message visible at the same snapshot.
    pub transcript_message_id: i64,
    /// Completed answers already have canonical transcript rows; replay only the unfinished tail.
    #[serde(default)]
    pub replay_after: i64,
    #[serde(default)]
    pub pending_questions: Vec<questions::PendingQuestion>,
}

impl ActiveAgentRun {
    /// Bounds shared by active discovery and exact run snapshots.
    pub fn has_valid_bounds(&self) -> bool {
        valid_run_id(&self.run_id)
            && self.chat_id > 0
            && self.snapshot_sequence >= 0
            && self.transcript_message_id >= 0
            && (0..=self.snapshot_sequence).contains(&self.replay_after)
    }
}

/// Whether a run ID fits the observation wire.
pub fn valid_run_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentRunInspection {
    pub run_id: String,
    pub chat_id: i64,
    pub status: RunLifecycleState,
    pub phase: RunPhase,
    pub parent_run_id: Option<String>,
    pub root_run_id: String,
    pub depth: i64,
    pub attempt: i64,
    pub last_sequence: i64,
    /// Highest stored message ID when this run settled, if captured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_through: Option<i64>,
    /// Bounded elapsed time on the serving machine at observation, for live runs only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    /// Latest linked successor in this conversation, including terminal runs.
    #[serde(default)]
    pub latest_continuation_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_limit: Option<UsageLimitResume>,
    /// The bot this run answered as; None for a run without a bot.
    #[serde(default)]
    pub bot_id: Option<String>,
}

pub const MAX_LIVE_ELAPSED_MS: u64 = 365 * 24 * 60 * 60 * 1_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SequencedAgentEvent {
    pub sequence: i64,
    pub event: AgentEvent,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    Success,
    CommandExitNonzero,
    Failure,
    BlockedByRule,
    /// An external/physical effect is not known to have failed or completed.
    /// Inspect/reconcile its accepted identity; never treat this as safe replay.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunStop {
    UsageLimit {
        provider: String,
        account_id: String,
        account_label: String,
        model: String,
        /// Unix seconds, when reported.
        resets_at: Option<i64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UsageLimitResume {
    pub stop: RunStop,
    /// The stopped run remains eligible; admission still checks current authority and inputs.
    pub can_resume: bool,
    pub resume_at_reset: bool,
    pub resumed: Option<ResumedRun>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResumedRun {
    /// Unix seconds, when saved.
    pub at: Option<i64>,
    pub account_label: Option<String>,
    /// Absent when the saved history does not establish how the run resumed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<ResumeTrigger>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResumeTrigger {
    AtReset,
    OtherAccount,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeAtReset {
    pub on: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeRun {
    pub account_id: String,
}

impl RunStop {
    pub const fn message(&self) -> &'static str {
        match self {
            Self::UsageLimit { .. } => "Usage limit reached.",
        }
    }
}

impl std::fmt::Display for RunStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    RunStarted {
        #[serde(default)]
        parent_run_id: Option<String>,
        depth: i64,
    },
    TurnStarted {
        turn: usize,
        attempt: usize,
    },
    TurnCompleted {
        turn: usize,
    },
    RetryScheduled {
        turn: usize,
        attempt: u32,
        max: u32,
        delay_ms: u64,
        reason: ProviderFailureReason,
        /// Only retries from an interactive run are shown as chat activity.
        user_started: bool,
    },
    QuestionUpdated {
        question: questions::PendingQuestion,
    },
    BotAskUpdated {
        ask: crate::bots::BotAsk,
        waiting: Option<crate::bots::ToolWaiting>,
        outcome: Option<crate::bots::BotAskAnswer>,
    },
    CancellationRequested,
    RunCancelled {
        message: String,
    },
    RunInterrupted {
        message: String,
    },
    RunCompleted,
    RunFailed {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop: Option<RunStop>,
        /// Only a stop in a person-started run is shown in the chat.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        user_started: bool,
    },
    /// The chosen model or its account is gone for good; the user must pick another model.
    ModelUnavailable {
        provider_id: String,
        model_id: String,
    },
    ChildRunStarted {
        run_id: String,
        agent_id: String,
        agent_name: String,
        task: String,
        depth: i64,
    },
    ChildRunProgress {
        run_id: String,
        agent_id: String,
        status: String,
        detail: String,
    },
    ChildRunCompleted {
        run_id: String,
        agent_id: String,
        ok: bool,
        summary: String,
    },
    ChatCreated {
        chat_id: i64,
        title: String,
    },
    RuntimeSelected {
        provider_id: String,
        model_id: String,
    },
    ThinkingDelta {
        text: String,
    },
    ThinkingCompleted,
    ThinkingPromotedToAnswer,
    AssistantDelta {
        text: String,
    },
    AssistantMessageCompleted,
    ContextCompaction {
        completed: bool,
    },
    ContextUsage {
        provider_id: String,
        model_id: String,
        input_tokens: u64,
        output_tokens: u64,
        /// Per-request provider counts; absent means the provider did not report it.
        #[serde(default)]
        cache_read_tokens: Option<u64>,
        #[serde(default)]
        cache_write_tokens: Option<u64>,
        context_window: Option<u64>,
        #[serde(default, deserialize_with = "decimal::optional")]
        input_cost: Option<f64>,
        #[serde(default, deserialize_with = "decimal::optional")]
        output_cost: Option<f64>,
        #[serde(default, deserialize_with = "decimal::optional")]
        cache_read_cost: Option<f64>,
        #[serde(default, deserialize_with = "decimal::optional")]
        cache_write_cost: Option<f64>,
    },
    ToolStarted {
        call_id: String,
        name: String,
        #[serde(default)]
        target: Option<String>,
        #[serde(default)]
        presentation_json: Option<String>,
    },
    ToolArgumentsDelta {
        call_id: String,
        delta: String,
    },
    ToolResult {
        call_id: String,
        name: String,
        #[serde(default)]
        target: Option<String>,
        #[serde(default)]
        presentation_json: Option<String>,
        output: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<ToolOutcome>,
        #[serde(default)]
        duration_ms: Option<u64>,
    },
    Error {
        message: String,
    },
    Done,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_usage_replays_decimal_costs() {
        let event = AgentEvent::ContextUsage {
            provider_id: "test-provider".into(),
            model_id: "test-model".into(),
            input_tokens: 32,
            output_tokens: 16,
            cache_read_tokens: Some(7),
            cache_write_tokens: Some(4),
            context_window: Some(1024),
            input_cost: Some(0.0000125),
            output_cost: Some(0.0002),
            cache_read_cost: Some(0.0),
            cache_write_cost: None,
        };
        let saved = serde_json::to_string(&event).expect("serialize context usage");
        assert_eq!(
            serde_json::from_str::<AgentEvent>(&saved).expect("replay context usage"),
            event
        );
    }

    #[test]
    fn run_mode_is_backward_compatible_and_explicit() {
        let build: AgentChatIntent = serde_json::from_value(
            serde_json::json!({"prompt":"inspect","access_scope":"workspace_write"}),
        )
        .unwrap();
        let plan: AgentChatIntent = serde_json::from_value(
            serde_json::json!({"prompt":"inspect","mode":"plan","access_scope":"workspace_write"}),
        )
        .unwrap();
        assert_eq!(build.mode, AgentRunMode::Build);
        assert_eq!(plan.mode, AgentRunMode::Plan);
        assert_eq!(build.access_scope, access::AccessScope::WorkspaceWrite);
        assert_eq!(plan.access_scope, access::AccessScope::WorkspaceWrite);
        let read_only: AgentChatIntent = serde_json::from_value(
            serde_json::json!({"prompt":"inspect","access_scope":"read_only"}),
        )
        .unwrap();
        assert_eq!(read_only.mode, AgentRunMode::Build);
        assert_eq!(read_only.access_scope, access::AccessScope::ReadOnly);
        assert_eq!(serde_json::to_value(plan).unwrap()["mode"], "plan");
        assert_eq!(
            serde_json::to_value(AgentChatIntent {
                codemode: None,
                project_directory_id: Some("dir".into()),
                ..build.clone()
            })
            .unwrap()["workspace_id"],
            "dir"
        );
    }

    #[test]
    fn public_admission_requires_explicit_scope_independent_of_run_mode() {
        for mode in [AgentRunMode::Build, AgentRunMode::Plan] {
            for scope in [
                access::AccessScope::ReadOnly,
                access::AccessScope::WorkspaceWrite,
                access::AccessScope::FullAccess,
            ] {
                let value =
                    serde_json::json!({"prompt":"inspect","mode":mode,"access_scope":scope});
                let intent: AgentChatIntent = serde_json::from_value(value).unwrap();
                assert_eq!(intent.mode, mode);
                assert_eq!(intent.access_scope, scope);
            }
            for scope in [
                None,
                Some(serde_json::Value::Null),
                Some(serde_json::json!("auto")),
                Some(serde_json::json!("admin")),
            ] {
                let mut value = serde_json::json!({"prompt":"inspect","mode":mode});
                if let Some(scope) = scope {
                    value["access_scope"] = scope;
                }
                assert!(serde_json::from_value::<AgentChatIntent>(value.clone()).is_err());
                let task = serde_json::json!({
                    "operation_id":"scope-fixture","request":value,
                    "acceptance_criteria":[],
                    "limits":{"model_attempts":1,"tool_calls":0,"parallel_workers":0,"elapsed_seconds":60}
                });
                assert!(serde_json::from_value::<crate::tasks::SubmitTask>(task).is_err());
            }
        }
    }

    #[test]
    fn public_intent_rejects_backend_authority_fields() {
        for field in [
            "execution_principal",
            "instructions",
            "configuration",
            "catalog_revision",
            "tool_accounts",
            "connector_delegation",
            "tool_policy_revision",
            "installed_tools",
            "instruction_bundles",
            "memory_settings",
            "attachments",
            "goal",
        ] {
            let mut value =
                serde_json::json!({"prompt":"inspect","access_scope":"workspace_write"});
            value[field] = serde_json::json!(null);
            assert!(
                serde_json::from_value::<AgentChatIntent>(value).is_err(),
                "public intent must reject backend field {field}"
            );
        }
    }

    #[test]
    fn uncertain_tool_effect_and_pending_checks_are_not_failure_or_completion() {
        assert_eq!(
            serde_json::to_value(ToolOutcome::Unknown).unwrap(),
            "unknown"
        );
        assert_eq!(
            serde_json::from_value::<ToolOutcome>(serde_json::json!("unknown")).unwrap(),
            ToolOutcome::Unknown
        );
        assert_ne!(ToolOutcome::Unknown, ToolOutcome::Failure);
        assert_ne!(ToolOutcome::Unknown, ToolOutcome::Success);
        assert_eq!(RunPhase::Checks.as_str(), "checks");
        assert_ne!(RunPhase::Checks, RunPhase::Terminal);
    }

    #[test]
    fn run_phase_round_trips_spelling_and_rejects_unknown() {
        for phase in RunPhase::ALL {
            assert_eq!(phase.as_str().parse::<RunPhase>().unwrap(), phase);
        }
        assert!("sideways".parse::<RunPhase>().is_err());
    }

    #[test]
    fn stored_runtime_selected_events_ignore_the_removed_harness_field() {
        // Events persisted with the removed harness field must keep decoding.
        let stored: AgentEvent = serde_json::from_value(serde_json::json!({
            "type": "runtime_selected",
            "provider_id": "openai",
            "model_id": "gpt-5",
            "harness": "codex"
        }))
        .unwrap();
        let AgentEvent::RuntimeSelected {
            provider_id,
            model_id,
        } = stored
        else {
            panic!("expected runtime_selected");
        };
        assert_eq!(provider_id, "openai");
        assert_eq!(model_id, "gpt-5");
    }
}
