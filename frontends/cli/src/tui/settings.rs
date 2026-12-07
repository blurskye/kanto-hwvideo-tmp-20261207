//! Retained terminal settings panels.
pub(in crate::tui) mod context;
pub(in crate::tui) mod hub;
mod input;
pub(in crate::tui) mod mcp;
pub(in crate::tui) mod memory;
mod mount;
mod render;
mod request;
#[cfg(test)]
pub(in crate::tui) mod root_tests;
pub(in crate::tui) mod skills;
#[cfg(test)]
mod tests;

use super::{events::RequestOwner, sessions::ResourceBlockers};
use kanto_client::connection::ClientError;
pub(super) use mount::{current_pin, resources, NO_MODEL_STATUS};
pub(super) use render::draw;
pub(in crate::tui) const SETTINGS_CHANGED_ELSEWHERE: &str =
    "Settings changed elsewhere. Reloaded; try again.";

#[derive(Default)]
pub(super) struct SettingsOwner {
    hub: hub::Owner,
    context: context::Owner,
    mcp: mcp::Owner,
    memory: memory::Owner,
    skills: skills::Owner,
}
impl SettingsOwner {
    pub(super) fn with_device(device: &super::device_preferences::DeviceSettings) -> Self {
        Self {
            hub: hub::Owner::with_device(device),
            ..Default::default()
        }
    }
}

fn same_source(origin: &RequestOwner, owner: &RequestOwner) -> bool {
    origin.tab == owner.tab
        && origin.source_chat == owner.source_chat
        && origin.session.context() == owner.session.context()
        && origin
            .session
            .reply(Ok(()))
            .into_current(&owner.session)
            .is_ok()
}

fn matches_request(expected: &RequestOwner, received: &RequestOwner) -> bool {
    same_source(expected, received)
        && expected.is_current(
            received.tab,
            &received.session,
            received.selection_generation,
            received.request_generation,
        )
}

fn refused(error: &ClientError) -> bool {
    // A transport/invalid acknowledgement/5xx does NOT establish rollback.
    matches!(
        error,
        ClientError::Unauthorized
            | ClientError::Forbidden
            | ClientError::Conflict
            | ClientError::InvalidRequest
            | ClientError::Refused { .. }
            | ClientError::Incompatible
            | ClientError::Rejected(400 | 401 | 403 | 404 | 405 | 409 | 422 | 428)
    )
}

impl SettingsOwner {
    pub(super) fn visible(&self) -> bool {
        self.hub.visible
            || self.context.visible
            || self.mcp.visible
            || self.memory.visible
            || self.skills.visible
    }
    pub(super) fn blockers(&self) -> ResourceBlockers {
        let hub = self.hub.blockers();
        let context = self.context.blockers();
        let mcp = self.mcp.blockers();
        let memory = self.memory.blockers();
        let skills = self.skills.blockers();
        ResourceBlockers {
            dirty: hub.dirty || context.dirty || mcp.dirty || memory.dirty,
            live: false,
            pending_effect: hub.pending_effect
                || context.pending_effect
                || mcp.pending_effect
                || memory.pending_effect
                || skills.pending_effect,
        }
    }
    /// Shows the one panel that still holds unsaved or unconfirmed work.
    pub(super) fn retained(&mut self) {
        let held = |blockers: ResourceBlockers| blockers.dirty || blockers.pending_effect;
        let (hub, mcp, memory, context, skills) = (
            held(self.hub.blockers()),
            held(self.mcp.blockers()),
            held(self.memory.blockers()),
            held(self.context.blockers()),
            held(self.skills.blockers()),
        );
        self.hub.visible = hub;
        self.mcp.visible = !hub && mcp;
        self.memory.visible = !hub && !mcp && memory;
        self.context.visible = !hub && !mcp && !memory && context;
        self.skills.visible = !hub && !mcp && !memory && !context && skills;
    }
    pub(super) fn hide_all(&mut self) {
        self.hub.hide();
        self.context.visible = false;
        self.mcp.visible = false;
        self.memory.visible = false;
        self.skills.visible = false;
    }
}
