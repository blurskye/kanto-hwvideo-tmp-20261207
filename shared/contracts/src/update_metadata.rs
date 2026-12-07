//! Installed artifact metadata and bounded installation-owner operations.
use serde::{Deserialize, Serialize};

/// Candidate, preview and operation IDs share the same wire bounds.
pub fn valid_update_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledBuild {
    pub version: String,
    pub build_id: String,
    pub source_revision: String,
    pub target: String,
    pub installed_at: Option<String>,
}
impl InstalledBuild {
    pub fn valid(&self) -> bool {
        [
            &self.version,
            &self.build_id,
            &self.source_revision,
            &self.target,
        ]
        .iter()
        .all(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
            && self
                .installed_at
                .as_ref()
                .is_none_or(|s| s.len() <= 64 && !s.chars().any(char::is_control))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum UpdateSupport {
    Manual { reason: String },
    InstallationOwner { policy: String },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallationMetadata {
    pub runtime_id: String,
    pub revision: u64,
    pub daemon: InstalledBuild,
    pub update_support: UpdateSupport,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum UpdateCheck {
    Current {
        checked_at: String,
    },
    Available {
        checked_at: String,
        candidate: InstalledBuild,
        candidate_id: String,
    },
    Unavailable {
        reason: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartImpact {
    pub frontend_reconnect: bool,
    pub daemon_restart: bool,
    pub active_work_blocks_apply: bool,
    pub retained_drafts_block_apply: bool,
    pub explanation: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatePreview {
    pub expected_revision: u64,
    pub candidate_id: String,
    pub preview_id: String,
    pub impact: RestartImpact,
    pub can_apply: bool,
    pub blocked_reason: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyUpdate {
    pub operation_id: String,
    pub expected_revision: u64,
    pub preview_id: String,
    pub candidate_id: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum UpdateOutcome {
    Accepted {
        operation_id: String,
    },
    Applied {
        operation_id: String,
        installed: InstalledBuild,
    },
    Blocked {
        operation_id: String,
        reason: String,
    },
    Unknown {
        operation_id: String,
    },
}
/// Packaging-supplied notices for this exact artifact, not a guessed source tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LicenceNotice {
    pub package: String,
    pub version: String,
    pub expression: String,
    pub notice: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledLicences {
    pub build_id: String,
    pub complete: bool,
    pub notices: Vec<LicenceNotice>,
}
impl InstalledLicences {
    pub fn valid(&self) -> bool {
        !self.build_id.is_empty()
            && self.build_id.len() <= 256
            && !self.build_id.chars().any(char::is_control)
            && self.notices.len() <= 4096
            && !self.notices.is_empty()
            && self.notices.iter().all(|n| {
                [&n.package, &n.version, &n.expression]
                    .iter()
                    .all(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
                    && !n.notice.is_empty()
                    && n.notice.len() <= 262144
            })
            && self.notices.iter().map(|n| n.notice.len()).sum::<usize>() <= 8 * 1024 * 1024
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn licences_preserve_exact_notice_bytes_and_never_invent_packaging_completeness() {
        let v = InstalledLicences {
            build_id: "actual-build".into(),
            complete: false,
            notices: vec![LicenceNotice {
                package: "fixture".into(),
                version: "1".into(),
                expression: "MIT".into(),
                notice: "Ω notice\r\n你好\n\n".into(),
            }],
        };
        assert!(v.valid());
        let round: InstalledLicences =
            serde_json::from_slice(&serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!(round, v);
        assert!(!round.complete);
        let mut invalid = v;
        invalid.notices.clear();
        assert!(!invalid.valid());
        assert!(serde_json::from_str::<ApplyUpdate>(r#"{"operation_id":"one","expected_revision":7,"preview_id":"preview","candidate_id":"candidate","principal_id":"admin"}"#).is_err());
    }
    #[test]
    fn actual_build_fields_are_required_not_inferred_from_protocol_version() {
        assert!(serde_json::from_str::<InstalledBuild>(r#"{"version":"0.1"}"#).is_err());
        let b = InstalledBuild {
            version: "0.1".into(),
            build_id: "artifact-sha".into(),
            source_revision: "source-sha".into(),
            target: "aarch64-linux-android".into(),
            installed_at: None,
        };
        assert!(b.valid());
        let mut invalid = b;
        invalid.build_id = "\n".into();
        assert!(!invalid.valid());
    }
}
