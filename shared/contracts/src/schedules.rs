//! User intent for machine-owned timed prompts. No authority or execution snapshot.
use crate::{
    runs::access::AccessScope,
    tasks::{TaskExecutionStatus, TaskHandle, TaskLimits},
    workflows::Reference,
};
use serde::{Deserialize, Serialize};

pub const PAGE_SIZE: usize = 32;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScheduleSelection {
    Direct {
        provider_id: String,
        account_id: String,
        model_id: String,
    },
    /// Stable saved identity; display slugs never resolve authority.
    Pool {
        pool_id: String,
        alias_id: String,
        revision: i64,
    },
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AmbiguousTime {
    Earlier,
    Later,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GapTime {
    Skip,
    NextValid,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScheduleTiming {
    Once {
        at: i64,
        timezone: String,
    },
    Daily {
        timezone: String,
        hour: u8,
        minute: u8,
        ambiguous: AmbiguousTime,
        gap: GapTime,
    },
    Weekly {
        days: Vec<ScheduleWeekday>,
        timezone: String,
        hour: u8,
        minute: u8,
        ambiguous: AmbiguousTime,
        gap: GapTime,
    },
}
/// Days in the schedule's own timezone.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleWeekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OverlapPolicy {
    SkipWhileActive,
    QueueOne,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MissedPolicy {
    /// Skip occurrences due while the scheduler was offline.
    Skip,
    /// Run once on return, coalescing missed occurrences without a time limit.
    CatchUp,
}
/// Whether a timed occurrence may start without an owner's decision.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleApproval {
    #[default]
    AskEachTime,
    RunByItself,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScheduleDefinition {
    pub name: String,
    pub prompt: String,
    pub project_directory_id: Option<String>,
    /// Existing local root chat; absent means a new chat for each run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_chat_id: Option<i64>,
    #[serde(default)]
    pub approval: ScheduleApproval,
    /// Existing durable Bot.id, distinct from agent profile.
    pub bot_id: Option<String>,
    pub agent_id: Option<String>,
    pub selection: ScheduleSelection,
    pub access_scope: AccessScope,
    pub timing: ScheduleTiming,
    pub overlap: OverlapPolicy,
    pub missed: MissedPolicy,
    pub limits: TaskLimits,
    pub paused: bool,
    /// Exact saved workflow version each occurrence runs. Absent for prompt
    /// schedules, whose stored definition bytes stay unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<ScheduledWorkflow>,
}
/// Immutable saved-version pin. Changing it means saving a new schedule revision.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScheduledWorkflow {
    pub reference: Reference,
    pub args: serde_json::Value,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SaveSchedule {
    /// New schedules use a client-generated UUID, stable across a lost save ACK.
    pub id: String,
    /// Zero means create; conflicts never overwrite newer settings.
    pub expected_revision: i64,
    pub definition: ScheduleDefinition,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScheduleMutation {
    pub id: String,
    pub expected_revision: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PauseSchedule {
    pub target: ScheduleMutation,
    pub paused: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RunScheduleNow {
    pub target: ScheduleMutation,
    /// Stable across uncertain admission; never generate a new ID to retry.
    pub operation_id: String,
}
/// An owner's decision on one occurrence of the exact saved revision.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DecideScheduleOccurrence {
    pub target: ScheduleMutation,
    pub occurrence_id: String,
    pub decision: ScheduleDecision,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleDecision {
    Confirm,
    Skip,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OccurrenceState {
    PendingConfirmation,
    Queued,
    Admitting,
    CheckingAdmission,
    Submitted,
    Skipped,
    Blocked,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleOutcome {
    Done,
    NothingChanged,
    Skipped,
    Blocked,
    Failed,
}
impl ScheduleOutcome {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Done => "Done",
            Self::NothingChanged => "Nothing changed",
            Self::Skipped => "Skipped",
            Self::Blocked => "Blocked",
            Self::Failed => "Failed",
        }
    }

    pub const fn is_quiet(self) -> bool {
        matches!(self, Self::NothingChanged | Self::Skipped)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResultDelivery {
    /// The recipient's client acknowledged the committed result.
    Sent,
    /// No result was sent (for example, an intentionally quiet run).
    NotSent,
    /// Saved or queued does not prove the recipient got the result.
    Unknown,
}
impl ResultDelivery {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sent => "Sent",
            Self::NotSent => "Not sent",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OccurrenceView {
    pub id: String,
    pub schedule_id: String,
    pub schedule_revision: i64,
    pub due_at: i64,
    pub observed_at: i64,
    pub manual: bool,
    /// Coalesced/omitted wall-clock days, not assistant turns.
    pub omitted: u32,
    pub state: OccurrenceState,
    /// Fixed safe reason, never upstream errors or transcript content.
    pub reason: Option<String>,
    pub work: Option<TaskHandle>,
    pub execution_status: Option<TaskExecutionStatus>,
    /// UTC Unix seconds of the linked attempt's recorded start, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// UTC Unix seconds of the linked attempt's recorded terminal event, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    /// Absent while work is queued or running without a human blocker.
    pub outcome: Option<ScheduleOutcome>,
    pub delivery: ResultDelivery,
    /// Durable terminal report high-water mark, linked to normal run inspection.
    pub result_through_message_id: Option<i64>,
    /// First nonblank line of the report, up to 160 characters.
    pub summary: Option<String>,
    /// The terminal report, up to 4096 characters.
    pub report: Option<String>,
    /// Source run retained for activity recorded before event triggers were removed.
    pub source_run_id: Option<String>,
}
impl OccurrenceView {
    pub fn label(&self) -> &'static str {
        if let Some(outcome) = self.outcome {
            return outcome.label();
        }
        match self.state {
            OccurrenceState::PendingConfirmation => "Waiting for approval",
            OccurrenceState::Queued => "Queued",
            OccurrenceState::Admitting | OccurrenceState::CheckingAdmission => "Starting",
            OccurrenceState::Submitted => "Running",
            OccurrenceState::Skipped => "Skipped",
            OccurrenceState::Blocked => "Blocked",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduleView {
    pub id: String,
    pub revision: i64,
    pub definition: ScheduleDefinition,
    pub retired: bool,
    pub next_at: Option<i64>,
    pub last: Option<OccurrenceView>,
    pub support_reason: Option<String>,
}
/// A saved schedule whose definition cannot be read. Its activity is still available by ID.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnavailableSchedule {
    pub id: String,
    pub revision: i64,
    pub retired: bool,
    pub reason: String,
    pub last: Option<OccurrenceView>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleListFilter {
    ActivePrompts,
    RemovedPrompts,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchedulePage {
    pub schedules: Vec<ScheduleView>,
    #[serde(default)]
    pub unavailable: Vec<UnavailableSchedule>,
    pub next_after: Option<String>,
}

/// A scheduled occurrence shown on the dashboard, without its prompt or settings.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpcomingSchedule {
    pub id: String,
    pub name: String,
    pub bot_id: Option<String>,
    pub next_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OccurrencePage {
    pub occurrences: Vec<OccurrenceView>,
    pub next_before: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ResolveScheduleTime {
    /// ISO local date/time YYYY-MM-DDTHH:MM. Conversion issues no effects.
    pub local_datetime: String,
    pub timezone: String,
    pub ambiguous: AmbiguousTime,
    pub gap: GapTime,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolvedScheduleTime {
    pub request: ResolveScheduleTime,
    /// None means the explicit gap-skip policy omitted this local time.
    pub at: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduleSupport {
    pub timezones: Vec<String>,
    pub iana_reason: Option<String>,
    pub pool_reason: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authority_is_not_public_intent() {
        for field in [
            "principal_id",
            "grants",
            "credentials",
            "instructions",
            "configuration",
        ] {
            let value = serde_json::json!({"id":"schedule", "expected_revision":0, field:"owner"});
            assert!(serde_json::from_value::<ScheduleMutation>(value).is_err());
        }
    }
    #[test]
    fn reference_identity_is_not_a_display_slug() {
        let value = ScheduleSelection::Pool {
            pool_id: "stable".into(),
            alias_id: "stable-alias".into(),
            revision: 4,
        };
        let encoded = serde_json::to_string(&value).unwrap();
        assert_eq!(
            serde_json::from_str::<ScheduleSelection>(&encoded).unwrap(),
            value
        );
        assert!(serde_json::from_str::<ScheduleSelection>(
            r#"{"kind":"direct","provider_id":"p","account_id":"a","model_id":"m","fallback":true}"#
        )
        .is_err());
    }
    #[test]
    fn retired_event_timing_is_not_accepted_on_the_wire() {
        assert!(serde_json::from_str::<ScheduleTiming>(
            r#"{"kind":"after_project_work","outcomes":["failed"]}"#
        )
        .is_err());
    }
}
