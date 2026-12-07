//! Skill changes sent to the selected machine.
use crate::features::session;
use kanto_client::{connection::ClientError, skills::SkillsConnection};
use kanto_contracts::skills::*;

#[derive(Clone)]
pub(super) enum Change {
    Enable(SetSkillEnabled),
    Install(InstallSkill),
    Update(SkillTarget),
    Remove(SkillTarget),
    Transfer(TransferSkill),
}

pub(super) async fn apply(endpoint: &session::Endpoint, change: Change) -> Result<(), ClientError> {
    match change {
        Change::Enable(request) => endpoint.set_skill_enabled(request).await,
        Change::Install(request) => endpoint.install_skill(request).await,
        Change::Update(target) => endpoint.update_skill(target).await,
        Change::Remove(target) => endpoint.remove_skill(target).await,
        Change::Transfer(request) => endpoint.transfer_skill(request).await,
    }
}
