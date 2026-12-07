//! Local Git intent and factual views. No raw commands, host paths or editor buffers.
use serde::{Deserialize, Serialize};

pub mod context;
pub mod operations;
pub use operations::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitScope {
    pub runtime_id: String,
    pub project_directory_id: String,
    pub chat_id: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum GitQuery {
    /// Independent repository identity/capability read; no saved-file snapshot.
    Context,
    /// Descriptor-bound checkout names only. Does not run Git or attest to object state.
    Checkout,
    Snapshot,
    /// Guarded HEAD and ref names without reading commit history or saved files.
    Refs,
    /// Linked and main worktrees, from `git worktree list --porcelain`.
    Worktrees,
    /// Durable authorized history; no repository snapshot prerequisite.
    Operations(GitOperationsQuery),
    /// Ref-bound history only: does not inspect or attest to working/index state.
    Graph {
        cursor: Option<GitHistoryCursor>,
        limit: u16,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitQueryRequest {
    pub scope: GitScope,
    pub query: GitQuery,
    /// Optional snapshot guard: the query fails when the repository state has moved.
    /// Graph rejects this field and uses its separate typed cursor guard.
    pub expected_state: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitEntry {
    pub path: String,
    pub mode: String,
    pub object_id: String,
    /// Nonzero stages represent an unresolved index, not staged changes.
    pub stage: u8,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitWorkingEntry {
    pub path: String,
    pub mode: Option<String>,
    /// Hash of exact saved bytes, not editor text or a Git clean-filter result.
    pub sha256: Option<String>,
    pub bytes: Option<u64>,
    pub unavailable: Option<String>,
}
/// One worktree of the repository. The main worktree is listed first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitWorktree {
    /// Distinct staged, unstaged, and untracked paths; absent when unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_files: Option<u32>,
    pub path: String,
    /// Short local branch name, or None when that worktree has no attached branch.
    pub branch: Option<String>,
    pub main: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRef {
    pub name: String,
    pub object_id: String,
    pub peeled_object_id: Option<String>,
    pub upstream: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSnapshot {
    pub scope: GitScope,
    pub state: String,
    pub head: Option<String>,
    pub head_ref: Option<String>,
    pub head_tree: Vec<GitEntry>,
    pub index: Vec<GitEntry>,
    pub working: Vec<GitWorkingEntry>,
    /// Porcelain v1 -z records are kept separate from exact trees. No rename guessing.
    pub status: String,
    pub refs: Vec<GitRef>,
    /// Actual repository recovery markers; mutations refuse an active operation.
    pub active_operations: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRefs {
    pub scope: GitScope,
    pub head_ref: Option<String>,
    pub refs: Vec<GitRef>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommit {
    pub object_id: String,
    pub parents: Vec<String>,
    pub tree: String,
    pub author: String,
    pub timestamp: i64,
    pub subject: String,
    pub message: String,
}
/// Observed refs/HEAD/config/shallow binding, scoped to runtime/principal/project/chat.
/// Not a file-state token, mutation authorization or persisted ref snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitHistoryGuard {
    pub state: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitHistoryCursor {
    pub guard: GitHistoryGuard,
    pub skip: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHistoryPage {
    pub scope: GitScope,
    pub guard: GitHistoryGuard,
    pub head: Option<String>,
    pub head_ref: Option<String>,
    pub refs: Vec<GitRef>,
    /// Actual shallow traversal boundaries. Commit.parents still contains RAW
    /// commit-object parents, including parents hidden by shallow traversal.
    pub shallow: Vec<String>,
    pub commits: Vec<GitCommit>,
    /// Echo unchanged; observed ref/metadata changes invalidate it. Pages are
    /// not silently rebased onto a new ref inventory. No cleanliness is implied.
    pub next_cursor: Option<GitHistoryCursor>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitQueryResult {
    Context(context::GitRepositoryContext),
    /// A context or checkout read for an authorized ordinary folder without a repository.
    NoRepository {
        scope: GitScope,
    },
    Checkout {
        scope: GitScope,
        checkouts: Vec<GitWorktree>,
    },
    Snapshot(GitSnapshot),
    Refs(GitRefs),
    Worktrees {
        scope: GitScope,
        worktrees: Vec<GitWorktree>,
    },
    Operations(GitOperationsResult),
    Graph(GitHistoryPage),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum GitOperation {
    /// Switches to an existing local branch. Its observed tip must match `object_id` before switching.
    SwitchBranch { branch: String, object_id: String },
    /// Save the reviewed index, working files and untracked files before switching.
    /// The stash remains available even if the subsequent switch is refused.
    SwitchBranchWithStash { branch: String, object_id: String },
    /// Adds a worktree at `.kanto/worktrees/<branch>` on a new branch starting at `commit`.
    AddWorktree { branch: String, commit: String },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitPreviewRequest {
    pub scope: GitScope,
    pub operation: GitOperation,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitPreview {
    /// Backend-issued identity for this prepared intent. Retain across lost ACKs.
    /// A deliberately new preview creates a new identity, never an apply retry.
    pub request_id: String,
    pub scope: GitScope,
    pub operation: GitOperation,
    /// Opaque binding of the full operation preview and the observed repository state.
    /// Distinct from GitSnapshot.state; required on every apply.
    pub expected_state: String,
    pub summary: String,
    pub notices: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitApplyRequest {
    /// Required; reuse the captured preview's identity unchanged. No retry default.
    pub request_id: String,
    pub scope: GitScope,
    pub operation: GitOperation,
    /// Forward GitPreview.expected_state unchanged, never the broad snapshot state.
    pub expected_state: String,
}
/// Notice in a successful SwitchBranch record if the observed checkout differs from the preview.
pub const SWITCH_MISMATCH: &str =
    "Git switched, but the current branch or tip does not match the preview.";

/// Notice in a successful AddWorktree record if its ignore rule could not be saved.
pub const WORKTREE_IGNORE_WARNING: &str =
    "Worktree created, but its ignore rule could not be saved.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitApplyResult {
    /// A retained durable fact (duplicate admission or no after-snapshot).
    /// This response does not start or replay any additional effect.
    Recorded { operation: GitOperationRecord },
    /// Echoes the admitted request ID and full preview binding, not a query guard.
    Applied {
        request_id: String,
        previous_state: String,
        snapshot: GitSnapshot,
    },
    /// A process/effect may have run. Refresh before another intent; never auto-replay.
    Uncertain { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn branch_and_worktree_intents_round_trip_exact_targets_and_refuse_extra_fields() {
        let switch = GitOperation::SwitchBranch {
            branch: "refs/heads/topic".into(),
            object_id: "a".repeat(40),
        };
        assert_eq!(
            serde_json::from_slice::<GitOperation>(&serde_json::to_vec(&switch).unwrap()).unwrap(),
            switch
        );
        let worktree = GitOperation::AddWorktree {
            branch: "topic".into(),
            commit: "b".repeat(40),
        };
        let value = serde_json::to_value(&worktree).unwrap();
        assert_eq!(
            serde_json::from_value::<GitOperation>(value.clone()).unwrap(),
            worktree
        );
        let mut signed = value;
        signed["AddWorktree"]["signed"] = true.into();
        assert!(serde_json::from_value::<GitOperation>(signed).is_err());
    }
    #[test]
    fn public_intent_cannot_contain_commands_or_unsaved_buffers() {
        let value = serde_json::json!({"scope":{"runtime_id":"r","project_directory_id":"p","chat_id":1},
            "request_id":"captured-request-0001","operation":{"SwitchBranch":{"branch":"topic","object_id":"a"}},"expected_state":"s","command":"git add ."});
        assert!(serde_json::from_value::<GitApplyRequest>(value).is_err());
        assert!(serde_json::from_value::<GitOperation>(
            serde_json::json!({"Shell":"git reset --hard"})
        )
        .is_err());
        assert!(serde_json::from_value::<GitOperation>(
            serde_json::json!({"SwitchBranch":{"branch":"topic","object_id":"a","content":"unsaved"}})
        )
        .is_err());
        // Removed operation kinds are unknown intents, never accepted as aliases.
        assert!(
            serde_json::from_value::<GitOperation>(serde_json::json!({"Stage":{"path":"x"}}))
                .is_err()
        );
    }
}
