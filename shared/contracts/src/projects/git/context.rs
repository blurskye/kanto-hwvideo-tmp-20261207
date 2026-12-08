//! Observed repository identity, not a path-based grant or mutation preview.
use super::{GitRef, GitScope};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitMetadataIdentity {
    /// Opaque runtime/principal-bound identity. Never accepted as authority.
    pub id: String,
    /// Canonical backend path for display/copy only; not an operation target.
    pub display_path: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitRepositoryLayout {
    Ordinary,
    Relocated,
    LinkedWorktree,
    Bare,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitHeadState {
    Unborn {
        reference: String,
    },
    Attached {
        reference: String,
        object_id: String,
    },
    Detached {
        object_id: String,
    },
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitObjectFormat {
    Sha1,
    Sha256,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitVersionPolicy {
    /// Repository commands require Git 2.54.0 or newer; format checks are separate.
    Git254OrNewer,
    Unsupported {
        observed: String,
        supported: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRepositoryFacts {
    pub object_format: GitObjectFormat,
    pub shallow: bool,
    /// Configured promisor names only. No URLs/credentials and no lazy fetch.
    pub promisor_remotes: Vec<String>,
    /// Present promisor pack markers are facts, not a missing-object inventory.
    pub promisor_packs: bool,
    /// Inspected core.sparseCheckout setting, not a directory coverage claim.
    pub sparse_checkout: bool,
    /// Explicit cone setting; None means unset, not a guessed Git default.
    pub sparse_cone: Option<bool>,
    /// Configured sparse-index mode; does not claim every index entry is sparse.
    pub sparse_index: bool,
    pub worktree_config: bool,
    /// Administrative worktrees directory exists (possibly empty/stale).
    /// Actual checkout occupancy belongs to the separate worktree inventory.
    pub has_linked_worktrees: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitCapability {
    Context,
    LocalHistory,
    SavedIndexSnapshot,
    StandaloneMutations,
    SparseConfiguration,
    FetchMissingObjects,
    Init,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitUnavailableReason {
    UnsupportedGitVersion,
    NoWorkingTree,
    RequiresSharedRepositoryLease,
    RelocatedMetadataReadOnly,
    SparseSnapshotUnsupported,
    PartialSnapshotUnsupported,
    ConfigurationReadOnly,
    ActiveOperation,
    NotImplemented,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitAvailability {
    /// Eligibility only; each operation still checks authority, limits and evidence.
    Available { limits: String },
    Unavailable {
        reason: GitUnavailableReason,
        remedy: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCapabilityState {
    pub capability: GitCapability,
    pub availability: GitAvailability,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRepositoryContext {
    pub scope: GitScope,
    /// Read observation only; NEVER usable as snapshot/preview authorization.
    pub state: String,
    pub layout: GitRepositoryLayout,
    pub worktree: Option<GitMetadataIdentity>,
    pub git_directory: GitMetadataIdentity,
    pub common_directory: GitMetadataIdentity,
    /// Index SLOT identity, even in a bare/unborn repository. This location does
    /// not assert that an index file exists, is readable or is a worktree snapshot.
    pub index: GitMetadataIdentity,
    pub installed_git: String,
    pub version_policy: GitVersionPolicy,
    pub head: GitHeadState,
    /// Local branch references from the HEAD observation, or None if unavailable
    /// or too large to include. An empty list means no local branches exist.
    pub local_branches: Option<Vec<GitRef>>,
    /// None on an unsupported Git protocol, not fabricated SHA-1/clean facts.
    pub facts: Option<GitRepositoryFacts>,
    pub active_operations: Vec<String>,
    pub capabilities: Vec<GitCapabilityState>,
    pub notices: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_facts_and_unborn_are_distinct_from_empty_clean_repository() {
        assert_ne!(
            GitHeadState::Unavailable,
            GitHeadState::Unborn {
                reference: "refs/heads/main".into()
            }
        );
        let policy = GitVersionPolicy::Unsupported {
            observed: "git version 3.0.0".into(),
            supported: "2.54.0".into(),
        };
        assert_eq!(
            serde_json::from_slice::<GitVersionPolicy>(&serde_json::to_vec(&policy).unwrap())
                .unwrap(),
            policy
        );
        assert!(serde_json::from_str::<super::super::GitQuery>(
            r#"{"Context":{"path":"/outside"}}"#
        )
        .is_err());
    }
}
