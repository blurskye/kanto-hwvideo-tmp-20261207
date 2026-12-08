//! Exact original memory operations. References describe intent, never grants.
use super::*;

pub const SUBMIT: &str = "/api/settings/context/memory/operations/submit";
pub const STATUS: &str = "/api/settings/context/memory/operations/status";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryOperationReference {
    pub runtime_id: String,
    pub operation_id: String,
    pub fingerprint: String,
}
impl MemoryOperationReference {
    pub fn valid(&self) -> bool {
        crate::identity::valid_runtime_id(&self.runtime_id)
            && hex(&self.fingerprint, 64)
            && !self.operation_id.is_empty()
            && self.operation_id.len() <= 200
            && !self.operation_id.chars().any(char::is_control)
            && !self.operation_id.trim().is_empty()
    }
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// No Debug: exact user memory text is not diagnostic data.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveMemorySettings {
    pub operation_id: String,
    pub value: MemorySettingsSnapshot,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteMemory {
    /// Zero selects only user-owned memories without requiring a saved chat.
    pub chat_id: i64,
    pub id: String,
    pub expected_version: u64,
    pub mutation_id: String,
    pub confirmed: bool,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    content = "intent",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum MemoryOperationIntent {
    Settings(SaveMemorySettings),
    Correct(UpdateMemoryRequest),
    Delete(DeleteMemory),
    Remember(RememberMemoryRequest),
}
impl MemoryOperationIntent {
    pub fn operation_id(&self) -> &str {
        match self {
            Self::Settings(v) => &v.operation_id,
            Self::Correct(v) => &v.mutation_id,
            Self::Delete(v) => &v.mutation_id,
            Self::Remember(v) => &v.mutation_id,
        }
    }
    pub fn chat_id(&self) -> Option<i64> {
        match self {
            Self::Settings(_) => None,
            Self::Correct(v) => Some(v.chat_id),
            Self::Delete(v) => Some(v.chat_id),
            Self::Remember(v) => Some(v.chat_id),
        }
    }
    pub fn expected_revision(&self) -> i64 {
        match self {
            Self::Settings(v) => v.value.revision,
            Self::Correct(v) => i64::try_from(v.expected_version).unwrap_or(-1),
            Self::Delete(v) => i64::try_from(v.expected_version).unwrap_or(-1),
            Self::Remember(_) => 0,
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Settings(_) => "settings",
            Self::Correct(_) => "correct",
            Self::Delete(_) => "delete",
            Self::Remember(_) => "remember",
        }
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitMemoryOperation {
    pub reference: MemoryOperationReference,
    pub intent: MemoryOperationIntent,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryOperationRefusal {
    VersionConflict,
    Disabled,
    InvalidIntent,
    ScopeChanged,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    content = "result",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum MemoryOperationOutcome {
    ConfirmedSettings(MemorySettingsSnapshot),
    ConfirmedMemory(StoredMemory),
    Refused(MemoryOperationRefusal),
    Unknown,
    NotObserved,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryOperationStatus {
    pub reference: MemoryOperationReference,
    pub expected_revision: Option<i64>,
    pub outcome: MemoryOperationOutcome,
}
impl MemoryOperationStatus {
    pub fn definitive(&self) -> bool {
        matches!(
            self.outcome,
            MemoryOperationOutcome::ConfirmedSettings(_)
                | MemoryOperationOutcome::ConfirmedMemory(_)
                | MemoryOperationOutcome::Refused(_)
        )
    }
    pub fn valid_for(&self, reference: &MemoryOperationReference) -> bool {
        self.reference == *reference
            && reference.valid()
            && match &self.outcome {
                MemoryOperationOutcome::ConfirmedSettings(v) => self
                    .expected_revision
                    .is_some_and(|e| e >= 0 && e.checked_add(1) == Some(v.revision)),
                MemoryOperationOutcome::ConfirmedMemory(v) => {
                    self.expected_revision.is_some_and(|e| {
                        e >= 0
                            && e.checked_add(1).and_then(|n| u64::try_from(n).ok())
                                == Some(v.version)
                    })
                }
                MemoryOperationOutcome::Refused(_) => self.expected_revision.is_some(),
                MemoryOperationOutcome::Unknown | MemoryOperationOutcome::NotObserved => true,
            }
    }
    pub fn matches(&self, submitted: &SubmitMemoryOperation) -> bool {
        if !self.valid_for(&submitted.reference) {
            return false;
        }
        if self.definitive() && self.expected_revision != Some(submitted.intent.expected_revision())
        {
            return false;
        }
        match (&submitted.intent, &self.outcome) {
            (MemoryOperationIntent::Settings(r), MemoryOperationOutcome::ConfirmedSettings(v)) => {
                v.settings == r.value.settings
            }
            (MemoryOperationIntent::Correct(r), MemoryOperationOutcome::ConfirmedMemory(v)) => {
                v.id == r.id
                    && v.title == r.title
                    && v.folder == r.folder
                    && v.kind == r.kind
                    && v.when == r.when
                    && v.content == r.content
                    && v.pinned == r.pinned
                    && v.lifecycle == MemoryLifecycle::Active
            }
            (MemoryOperationIntent::Delete(r), MemoryOperationOutcome::ConfirmedMemory(v)) => {
                r.confirmed
                    && v.id == r.id
                    && v.lifecycle == MemoryLifecycle::Deleted
                    && v.content.is_empty()
            }
            (MemoryOperationIntent::Remember(r), MemoryOperationOutcome::ConfirmedMemory(v)) => {
                r.scope.map_or(
                    matches!(v.scope, MemoryScope::User | MemoryScope::Bot),
                    |scope| scope == v.scope,
                ) && match v.scope {
                    MemoryScope::Session => v.scope_id == r.chat_id,
                    MemoryScope::User | MemoryScope::Bot => {
                        v.scope_id == 0 && !v.owner_id.is_empty()
                    }
                    MemoryScope::Project => true,
                } && v.title == r.title
                    && v.folder == r.folder
                    && v.kind == r.kind
                    && v.when == r.when
                    && v.content == r.content
                    && v.pinned == r.pinned
                    && v.lifecycle == MemoryLifecycle::Active
            }
            (
                _,
                MemoryOperationOutcome::Refused(_)
                | MemoryOperationOutcome::Unknown
                | MemoryOperationOutcome::NotObserved,
            ) => true,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests;
