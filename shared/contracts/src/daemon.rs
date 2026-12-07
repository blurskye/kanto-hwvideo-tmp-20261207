//! Managed installation protocol. Session credentials are never wire metadata.
use serde::{Deserialize, Serialize};
/// Exact managed attach/package version. Version 3 requires the v3 composer,
/// retry and read-only run observation routes below.
pub const API_VERSION: u32 = 3;

/// Access-aware mutation paths. These are the admission compatibility boundary,
/// not a capability probe: an older daemon has no execution handler here. Never
/// retry against an unversioned admission URL after a missing/rejected route.
pub mod admission {
    pub const START_RUN: &str = "/api/v2/agent/run/start";
    pub const SUBMIT_TASK: &str = "/api/v2/tasks/submit";
    /// Original-identity admission/read boundary. Missing support never falls
    /// back to legacy non-deduplicating admission.
    pub const RETRY_RUN: &str = "/api/v3/agent/run/retry";
    pub const RETRY_STATUS: &str = "/api/v3/agent/run/retry/status";
    pub const SUBMIT_COMPOSER: &str = "/api/v3/agent/composer/submit";
    pub const COMPOSER_STATUS: &str = "/api/v3/agent/composer/submission/status";
    /// Retry or remove a message a signed-out send kept in its chat.
    pub const SEND_UNSENT: &str = "/api/v3/agent/unsent/send";
    pub const DISCARD_UNSENT: &str = "/api/v3/agent/unsent/discard";
}
/// Read-only observation boundary. Older stream routes could recover/start
/// effects; these paths never fall back to those handlers.
pub mod observation {
    /// Whether the response carries Kanto's framed JSON stream.
    pub fn is_json_stream(content_type: &str) -> bool {
        content_type.split(';').next().map(str::trim) == Some("application/stream+json")
    }

    pub const RUN_SNAPSHOT: &str = "/api/v3/agent/run/snapshot";
    pub const RUN_EVENTS: &str = "/api/v3/agent/run/stream";
}
pub const DEFAULT_PORT: u16 = 8192;

/// How long shutdown can wait for its writer reservation before reporting busy.
pub const SHUTDOWN_WRITER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Maximum decoded application request body over HTTP or Iroh.
pub const MAX_APPLICATION_BODY: usize = 40 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DaemonReady {
    pub api_version: u32,
    pub installation_id: String,
    pub instance_id: String,
    pub origin: String,
    pub setup_required: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DaemonPrincipal {
    pub user_id: String,
}

/// A one-time browser sign-in link. Its URL carries the secret, so it has no
/// Debug output and should be handed straight to the browser.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebSignIn {
    pub url: String,
}
