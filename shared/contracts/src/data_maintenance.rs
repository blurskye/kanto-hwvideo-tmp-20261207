//! Scoped maintenance intent and safe views. No credentials, sessions or replay.
use serde::{Deserialize, Serialize};

pub const MAX_BACKUP_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_BACKUP_CHATS: usize = 128;
pub const MAX_BACKUP_MESSAGES: usize = 4096;
pub const MAX_CLEANUP_ROWS: u16 = 256;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ByteMeasurement {
    pub bytes: Option<u64>,
    pub observed_at: i64,
    pub complete: bool,
    pub explanation: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorageUsageView {
    pub sqlite: ByteMeasurement,
    pub wal: ByteMeasurement,
    pub shared_memory: ByteMeasurement,
    pub local_files: ByteMeasurement,
    /// Logical content bytes of the caller's retained Saved files, once per
    /// backing body; not disk allocation or the total size of all attachments.
    pub saved_bytes: ByteMeasurement,
    /// Apparent on-disk file sizes of the local memory index, not allocated blocks.
    pub memory_index_bytes: ByteMeasurement,
    pub attachment_stored_bytes: u64,
    pub attachment_count: u64,
    pub saved_count: u64,
    pub retention: RetentionPolicy,
    pub preservation: Vec<String>,
}
/// Cleanup retention applies to provider usage snapshots and stored response events. No automatic
/// transcript, Saved, draft or blob expiration is enabled by this policy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RetentionPolicy {
    pub revision: i64,
    pub usage_cache_days: u16,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SaveRetentionRequest {
    pub expected_revision: i64,
    pub usage_cache_days: u16,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CleanupPreviewRequest {
    pub expected_retention_revision: i64,
    pub max_rows: u16,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanupPreview {
    pub id: String,
    pub revision: i64,
    pub retention_revision: i64,
    pub expires_at: i64,
    pub candidate_rows: u16,
    pub usage_snapshot_rows: u16,
    pub response_event_rows: u16,
    pub candidate_bytes: u64,
    pub more_available: bool,
    pub preservation: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApplyCleanupRequest {
    pub preview_id: String,
    pub expected_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MaintenanceOutcome {
    Applied,
    Cancelled,
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanupResult {
    pub preview_id: String,
    pub outcome: MaintenanceOutcome,
    pub deleted_rows: u16,
    /// Logical cache payload bytes removed, not SQLite file shrinkage.
    pub deleted_payload_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum BackupScope {
    /// Machine-owned agent profile configuration only; no defaults/identity.
    AgentProfiles,
    /// Visible text from conversations owned by one existing durable Bot.id.
    BotTranscripts { bot_id: String },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    pub scope: BackupScope,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PortableRole {
    User,
    Assistant,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PortableMessage {
    pub role: PortableRole,
    pub text: String,
    pub created_at: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PortableChat {
    pub source_id: i64,
    pub title: String,
    pub messages: Vec<PortableMessage>,
}
/// Deliberately smaller than a Bot or admitted execution snapshot. Import does
/// not activate roles, run work, transfer history or change model defaults.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PortableAgent {
    pub id: String,
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub provider: String,
    pub model: String,
    pub thinking_variant: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PortableData {
    AgentProfiles(Vec<PortableAgent>),
    Transcripts(Vec<PortableChat>),
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PortableBackup {
    pub format_version: u16,
    pub exported_at: i64,
    pub data: PortableData,
    /// SHA-256 verifies transport/storage integrity, NOT authenticity or encryption.
    pub sha256: String,
    pub exclusions: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ImportPreviewRequest {
    pub backup: PortableBackup,
    /// Required for transcripts. Must be an owned existing Bot.id; no identity import.
    pub destination_bot_id: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportPreview {
    pub id: String,
    pub revision: i64,
    pub expires_at: i64,
    pub items: u16,
    pub messages: u16,
    pub collisions: Vec<ImportCollision>,
    pub can_apply: bool,
    pub blocked_reason: Option<String>,
    pub preservation: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApplyImportRequest {
    pub preview_id: String,
    pub expected_revision: i64,
    pub decisions: Vec<ImportDecision>,
    /// Read an already-settled result without accepting an unapplied preview.
    #[serde(default)]
    pub observe_only: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImportItemKind {
    AgentProfile,
    Transcript,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ImportItemKey {
    pub preview_id: String,
    pub revision: i64,
    pub kind: ImportItemKind,
    pub position: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ImportCollision {
    pub key: ImportItemKey,
    pub name: String,
    pub copy_name: String,
    /// Replace is offered: an agent profile that matches exactly one existing
    /// agent, which no other imported item touches.
    pub can_replace: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImportChoice {
    Skip,
    KeepBoth,
    /// Swap the existing agent for the imported one, keeping the existing id.
    /// Only where the collision says `can_replace`.
    Replace,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ImportDecision {
    pub key: ImportItemKey,
    pub choice: ImportChoice,
}

impl ApplyImportRequest {
    /// Canonical ordering is part of the persisted acknowledgement. Duplicate
    /// positions and keys from a different preview are never accepted.
    pub fn normalized_decisions(&self) -> Option<Vec<ImportDecision>> {
        if self.decisions.len() > 128 || self.expected_revision < 1 || self.preview_id.is_empty() {
            return None;
        }
        let mut decisions = self.decisions.clone();
        decisions.sort_by_key(|d| d.key.position);
        if decisions.iter().any(|d| {
            d.key.preview_id != self.preview_id || d.key.revision != self.expected_revision
        }) || decisions
            .windows(2)
            .any(|pair| pair[0].key.position == pair[1].key.position)
        {
            return None;
        }
        Some(decisions)
    }
}

impl ImportPreview {
    pub fn ready(&self, decisions: &[ImportDecision]) -> bool {
        let request = self.apply_request(decisions, false);
        self.can_apply
            && request.normalized_decisions().is_some()
            && self
                .collisions
                .iter()
                .all(|c| request.decisions.iter().any(|d| c.key == d.key))
    }

    pub fn apply_request(
        &self,
        decisions: &[ImportDecision],
        observe_only: bool,
    ) -> ApplyImportRequest {
        ApplyImportRequest {
            preview_id: self.id.clone(),
            expected_revision: self.revision,
            decisions: decisions
                .iter()
                .filter(|d| self.collisions.iter().any(|c| c.key == d.key))
                .cloned()
                .collect(),
            observe_only,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportResult {
    pub preview_id: String,
    pub expected_revision: i64,
    pub decisions: Vec<ImportDecision>,
    pub outcome: MaintenanceOutcome,
    pub new_chat_ids: Vec<i64>,
    pub imported_agent_ids: Vec<String>,
    pub verified: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiagnosticEvent {
    pub at: i64,
    pub operation: String,
    pub outcome: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiagnosticCheck {
    pub name: String,
    pub state: String,
    pub explanation: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeMetadata {
    pub runtime_id: String,
    pub platform: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiagnosticsView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_metadata: Option<RuntimeMetadata>,
    pub observed_at: i64,
    pub runtime_version: String,
    pub checks: Vec<DiagnosticCheck>,
    pub events: Vec<DiagnosticEvent>,
    pub exclusions: Vec<String>,
    pub protected_backup_support: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crafted_authority_and_private_replay_are_not_portable_fields() {
        let value = serde_json::json!({"scope":"agent_profiles","principal_id":"owner"});
        assert!(serde_json::from_value::<ExportRequest>(value).is_err());
        let value = serde_json::json!({"role":"assistant","text":"kept","created_at":"now","provider_payload_json":"secret"});
        assert!(serde_json::from_value::<PortableMessage>(value).is_err());
    }
    #[test]
    fn portable_text_roundtrips_without_normalizing_unicode_or_newlines() {
        let text = "\r\n日本語 e\u{301} 👩🏽‍💻\r\n\n";
        let msg = PortableMessage {
            role: PortableRole::User,
            text: text.into(),
            created_at: "now".into(),
        };
        let back: PortableMessage =
            serde_json::from_slice(&serde_json::to_vec(&msg).unwrap()).unwrap();
        assert_eq!(back.text.as_bytes(), text.as_bytes());
    }
}
