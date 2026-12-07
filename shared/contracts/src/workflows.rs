//! Saved orchestration scripts. A definition carries no execution authority,
//! credentials or provider-private history. Scripts coordinate Kanto workers;
//! they do not implement another agent loop.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub title: String,
    pub description: String,
    /// Bounded JavaScript for Kanto's isolated QuickJS runtime. Inputs are supplied as
    /// `args`; filesystem, shell and network effects belong to admitted workers.
    pub code: String,
}

impl Definition {
    /// Intrinsic limits for both local editing and daemon validation.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.title.trim().is_empty() || self.title.len() > 256 {
            return Err("Give the workflow a title of up to 256 bytes.");
        }
        if self.description.len() > 8192 {
            return Err("Keep the description to 8192 bytes or fewer.");
        }
        if self.code.trim().is_empty() || self.code.len() > 128 * 1024 || self.code.contains('\0') {
            return Err("Write a JavaScript script of up to 128 KiB, without NUL characters.");
        }
        let encoded = serde_json::to_vec(self).map_err(|_| "Invalid workflow definition.")?;
        if encoded.len() > 256 * 1024 {
            return Err("The workflow exceeds 256 KiB when encoded.");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub id: String,
    pub revision: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SaveWorkflow {
    /// Stable caller-generated identity, retained after a lost acknowledgement.
    pub id: String,
    /// Zero creates. A saved script is never overwritten on conflict.
    pub expected_revision: i64,
    pub definition: Definition,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkflowView {
    pub reference: Reference,
    pub definition: Definition,
    pub retired: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkflowPage {
    pub workflows: Vec<WorkflowView>,
    pub next_after: Option<String>,
}

/// Run exactly one immutable saved version as an ordinary bounded task.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StartWorkflow {
    pub reference: Reference,
    pub args: serde_json::Value,
    /// Ordinary authority/assignment and explicitly chosen shared limits.
    /// Model selection is optional: the script root never requests inference.
    pub task: crate::tasks::SubmitTask,
}

/// Canonical run inspection; events and workers use the existing run surfaces.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WorkflowRunView {
    pub run_id: String,
    pub chat_id: i64,
    pub reference: Reference,
    pub definition: Definition,
    pub args: serde_json::Value,
    pub status: crate::runs::RunLifecycleState,
    /// New host calls wait while true; running children keep their own owners.
    pub paused: bool,
    pub error: Option<String>,
    pub result: Option<serde_json::Value>,
}

/// Keyset position for the newest-first run list. A page continues strictly
/// after this `(created_at, run_id)` pair.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRunCursor {
    /// Unix seconds when the run was created.
    pub created_at: i64,
    pub run_id: String,
}

/// One row of the run list. Args, script code, results and errors come from
/// inspecting the run.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkflowRunSummary {
    pub run_id: String,
    pub chat_id: i64,
    pub reference: Reference,
    pub title: String,
    pub status: crate::runs::RunLifecycleState,
    /// Only an active run can be paused; a finished run always reports false.
    pub paused: bool,
    pub created_at: i64,
}

/// At most 32 runs. `next_before` is present only when older runs remain.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkflowRunPage {
    pub runs: Vec<WorkflowRunSummary>,
    pub next_before: Option<WorkflowRunCursor>,
}
