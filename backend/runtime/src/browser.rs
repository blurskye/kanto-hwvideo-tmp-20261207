//! Browser domain: one managed browser per owner and profile, used by that owner's
//! people and agents. `sessions` owns the running browsers, `service` applies grants and
//! input ownership for each caller, and `tools` exposes the agent's `browser` tool.
//! `launch` names a launch's steps and causes for the log, and `sweep` removes what a
//! stopped daemon's browsers left behind. Physical effects stay in `execution::browser`.
pub mod adblock;
pub mod downloads;
pub(crate) mod launch;
pub(crate) mod live;
pub mod navigation;
pub mod profiles;
pub mod service;
pub mod sessions;
pub(crate) mod sweep;
pub mod tools;
mod webrtc;
