//! Project/directory sidebar state owned by the projects feature.
use crate::features::conversations::state::SidebarChat;
use crate::models::AppState;
use kanto_contracts::conversations::sessions::StoredProject;
use kanto_contracts::runs::access::AccessScope;

/// Invalidate the cached chat list epoch after a membership/order change.
pub(crate) fn invalidate_chat_list_epoch(state: &mut AppState) {
    state.projects.chat_list_epoch = crate::features::draft::Edit::default();
}

#[derive(Clone, PartialEq, Default)]
pub(crate) struct ProjectState {
    pub(crate) selected_id: Option<String>,
    pub(crate) registered: Vec<kanto_contracts::projects::ProjectDirectory>,
    pub(crate) pending: Option<crate::features::draft::Edit>,
    pub(crate) chats: Vec<SidebarChat>,
    pub(crate) chat_list_epoch: crate::features::draft::Edit,
    pub(crate) chat_order_revision: i64,
    /// When each listed chat last moved and which bots are in it, by chat id.
    pub(crate) chat_activity:
        std::collections::BTreeMap<usize, crate::features::conversations::browse::ChatActivity>,
    pub(crate) items: Vec<SidebarItem>,
    pub(crate) editor_tabs: crate::features::projects::editor::EditorTabs,
    /// The access last picked in each project and in Chat.
    pub(crate) remembered: RememberedAccess,
}

/// Whose remembered access it is: the machine and the signed-in person.
pub(crate) type AccessOwner = (String, String);

pub(crate) fn access_owner(state: &AppState) -> Option<AccessOwner> {
    let owner = state.auth.owner_identity()?;
    Some((owner.runtime_id, owner.principal_id))
}

/// Applies an owner's remembered-access read (`None`: it failed) while that
/// owner is still the one signed in.
pub(crate) fn settle_remembered(
    state: &mut AppState,
    owner: AccessOwner,
    saved: Option<kanto_contracts::projects::RememberedAccess>,
) {
    if access_owner(state).as_ref() == Some(&owner) {
        state.projects.remembered.settle(owner, saved);
    }
}

/// The access last picked in each project (by folder id) and in Chat (none):
/// new chats there start with it. Kept on the server, read with the projects;
/// it only answers for the owner it was read or picked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RememberedAccess {
    owner: Option<AccessOwner>,
    chat: Option<AccessScope>,
    projects: std::collections::BTreeMap<String, AccessScope>,
    /// Reads run in this app, so new chats wait for the owner's (see `ready`).
    tracked: bool,
    /// The owner's read arrived or failed.
    settled: bool,
}

impl RememberedAccess {
    pub(crate) fn loaded(
        owner: AccessOwner,
        saved: kanto_contracts::projects::RememberedAccess,
    ) -> Self {
        Self {
            owner: Some(owner),
            chat: saved.chat,
            projects: saved.projects,
            tracked: false,
            settled: true,
        }
    }
    /// A read started: until the owner's settles, new chats not picked by hand
    /// can't send, since the default may be wider than the remembered level.
    pub(crate) fn track(&mut self) {
        self.tracked = true;
    }
    /// Whether a new chat of `owner` may start from this list (or the default).
    pub(crate) fn ready(&self, owner: Option<&AccessOwner>) -> bool {
        !self.tracked || (owner.is_some() && self.owner.as_ref() == owner && self.settled)
    }
    /// The owner's read arrived, or failed (`None`): a failure keeps what is
    /// known and lets new chats fall back to the default, so nothing waits forever.
    pub(crate) fn settle(
        &mut self,
        owner: AccessOwner,
        saved: Option<kanto_contracts::projects::RememberedAccess>,
    ) {
        let tracked = self.tracked;
        match saved {
            Some(saved) => *self = Self::loaded(owner, saved),
            None if self.owner.as_ref() == Some(&owner) => {}
            None => {
                *self = Self {
                    owner: Some(owner),
                    ..Self::default()
                }
            }
        }
        self.tracked = tracked;
        self.settled = true;
    }
    pub(crate) fn get(
        &self,
        owner: Option<&AccessOwner>,
        project: Option<&str>,
    ) -> Option<AccessScope> {
        if owner.is_none() || self.owner.as_ref() != owner {
            return None;
        }
        match project {
            None => self.chat,
            Some(id) => self.projects.get(id).copied(),
        }
    }
    pub(crate) fn set(&mut self, owner: AccessOwner, project: Option<&str>, scope: AccessScope) {
        if self.owner.as_ref() != Some(&owner) {
            *self = Self {
                owner: Some(owner),
                tracked: self.tracked,
                ..Self::default()
            };
        }
        match project {
            None => self.chat = Some(scope),
            Some(id) => {
                self.projects.insert(id.to_owned(), scope);
            }
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct SidebarItem {
    pub(crate) id: usize,
    pub(crate) directory_id: Option<String>,
    pub(crate) title: String,
    pub(crate) location: Option<String>,
    /// The bot that made it, if one did.
    pub(crate) made_by: Option<String>,
}

pub(crate) fn sidebar_project_from_store(project: StoredProject) -> Option<SidebarItem> {
    let id = usize::try_from(project.id).ok().filter(|id| *id > 0)?;
    Some(SidebarItem {
        directory_id: None,
        id,
        title: project.title,
        location: project.location,
        made_by: project.made_by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_project_projection_keeps_store_identity_and_location() {
        let project = sidebar_project_from_store(StoredProject {
            made_by: Some("scout".into()),
            id: 4,
            title: "Kanto".into(),
            location: Some("/srv/kanto".into()),
        })
        .unwrap();
        assert_eq!(project.id, 4);
        assert_eq!(project.title, "Kanto");
        assert_eq!(project.location.as_deref(), Some("/srv/kanto"));
        assert_eq!(project.directory_id, None);
        assert_eq!(project.made_by.as_deref(), Some("scout"));
    }
}
