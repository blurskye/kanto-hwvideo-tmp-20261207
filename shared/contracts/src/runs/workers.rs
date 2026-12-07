//! Durable execution-tree inspection; views do not own these workers.
use super::{RunLifecycleState, RunPhase};
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkerTree {
    pub root_run_id: Option<String>,
    /// The conversation named in worker updates, even when inspecting a child chat.
    pub root_chat_id: Option<i64>,
    pub workers: Vec<Worker>,
    pub more: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Worker {
    pub run_id: String,
    pub root_run_id: String,
    pub chat_id: i64,
    pub parent_run_id: Option<String>,
    pub depth: i64,
    pub agent_id: Option<String>,
    pub name: String,
    pub bot_id: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub status: RunLifecycleState,
    pub phase: RunPhase,
    /// Unix seconds when the run record was created, not when it began executing.
    pub created_at: Option<i64>,
    /// Unix seconds of the first recorded run start, not a provider request time.
    pub started_at: Option<i64>,
    /// Unix seconds of the recorded terminal outcome, absent when not recorded.
    pub ended_at: Option<i64>,
    pub assignment: String,
    #[serde(default)]
    pub assignment_truncated: bool,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(status: &str, phase: &str) -> serde_json::Value {
        serde_json::json!({
            "run_id": "run-1",
            "root_run_id": "run-1",
            "chat_id": 1,
            "parent_run_id": null,
            "depth": 0,
            "agent_id": null,
            "name": "Worker",
            "bot_id": null,
            "provider_id": null,
            "model_id": null,
            "status": status,
            "phase": phase,
            "assignment": "assignment",
            "error": null
        })
    }

    #[test]
    fn worker_status_and_phase_decode_to_the_shared_typed_owner() {
        let worker: Worker = serde_json::from_value(wire("cancelling", "tool")).unwrap();
        assert_eq!(worker.status, RunLifecycleState::Cancelling);
        assert!(worker.status.is_active());
        assert_eq!(worker.phase, RunPhase::Tool);

        let encoded = serde_json::to_value(&worker).unwrap();
        assert_eq!(encoded["status"], "cancelling");
        assert_eq!(encoded["phase"], "tool");
    }

    #[test]
    fn worker_requires_its_root_run_id() {
        let mut value = wire("queued", "queued");
        let worker: Worker = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(worker.root_run_id, "run-1");
        value.as_object_mut().unwrap().remove("root_run_id");
        assert!(serde_json::from_value::<Worker>(value).is_err());
    }

    #[test]
    fn worker_rejects_unknown_lifecycle_and_phase_spellings() {
        assert!(serde_json::from_value::<Worker>(wire("sideways", "queued")).is_err());
        assert!(serde_json::from_value::<Worker>(wire("queued", "sideways")).is_err());
    }
}
