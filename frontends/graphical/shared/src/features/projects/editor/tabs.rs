//! Editor tabs in the chat tab strip. A tab is one editor view bound to the chat
//! that opened it. Open files and their text stay in the editor store.
use crate::features::chat_sessions::EditorOwner;
use kanto_frontend_shared::editor::link::EditorLink;

/// Editor tabs use their own view ids. Workspace tool tabs count up from 1 and
/// must never share a Workspace entry with an Editor tab.
const FIRST_VIEW: u64 = 1 << 48;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EditorTab {
    pub(crate) id: u64,
    pub(crate) owner: EditorOwner,
    pub(crate) project: String,
    pub(crate) label: String,
    /// A file to open once this tab's project is the selected one.
    pub(crate) pending_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct EditorTabs {
    pub(crate) items: Vec<EditorTab>,
    /// The tab whose view is shown. It is on screen only while its chat is active.
    pub(crate) selected: Option<u64>,
    next: u64,
}

impl EditorTabs {
    pub(crate) fn tab(&self, id: u64) -> Option<&EditorTab> {
        self.items.iter().find(|tab| tab.id == id)
    }

    /// Opens the project's tab for this chat, or focuses it when it exists.
    /// A link with a file queues that file; the tab then opens or focuses it.
    pub(crate) fn open(&mut self, owner: EditorOwner, link: &EditorLink, label: String) -> u64 {
        let file = link.path.clone();
        let existing = self
            .items
            .iter()
            .position(|tab| tab.owner == owner && tab.project == link.project);
        let id = match existing {
            Some(index) => {
                let tab = &mut self.items[index];
                if file.is_some() {
                    tab.pending_path = file;
                }
                tab.id
            }
            None => {
                let id = FIRST_VIEW + self.next;
                self.next += 1;
                self.items.push(EditorTab {
                    id,
                    owner,
                    project: link.project.clone(),
                    label,
                    pending_path: file,
                });
                id
            }
        };
        self.selected = Some(id);
        id
    }

    /// The shown tab, only while its chat is the active one.
    pub(crate) fn visible(&self, active: Option<EditorOwner>) -> Option<&EditorTab> {
        self.tab(self.selected?)
            .filter(|tab| Some(tab.owner) == active)
    }

    pub(crate) fn select(&mut self, id: u64) {
        if self.tab(id).is_some() {
            self.selected = Some(id);
        }
    }

    /// A chat tab or a sidebar chat takes over the main area again.
    pub(crate) fn show_chat(&mut self) {
        self.selected = None;
    }

    pub(crate) fn take_pending(&mut self, id: u64) -> Option<String> {
        self.items
            .iter_mut()
            .find(|tab| tab.id == id)?
            .pending_path
            .take()
    }

    pub(crate) fn close(&mut self, id: u64) {
        self.items.retain(|tab| tab.id != id);
        if self.selected == Some(id) {
            self.selected = None;
        }
    }

    /// Closing a chat drops its Editor tabs. Returns their view ids.
    pub(crate) fn remove_owner(&mut self, owner: EditorOwner) -> Vec<u64> {
        let removed: Vec<u64> = self
            .items
            .iter()
            .filter(|tab| tab.owner == owner)
            .map(|tab| tab.id)
            .collect();
        for id in &removed {
            self.close(*id);
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(project: &str, path: &str) -> EditorLink {
        EditorLink {
            project: project.into(),
            path: (!path.is_empty()).then(|| path.into()),
        }
    }

    #[test]
    fn a_link_for_the_same_chat_and_project_focuses_its_tab_and_queues_the_file() {
        let mut tabs = EditorTabs::default();
        let first = tabs.open(7, &link("kanto", "a.rs"), "kanto".into());
        let again = tabs.open(7, &link("kanto", "b.rs"), "kanto".into());
        assert_eq!(first, again);
        assert_eq!(tabs.items.len(), 1);
        assert_eq!(
            tabs.tab(first).unwrap().pending_path.as_deref(),
            Some("b.rs")
        );
        assert_eq!(tabs.selected, Some(first));
    }

    #[test]
    fn a_project_only_link_focuses_without_queueing_a_file() {
        let mut tabs = EditorTabs::default();
        let id = tabs.open(7, &link("kanto", "a.rs"), "kanto".into());
        assert_eq!(tabs.take_pending(id).as_deref(), Some("a.rs"));
        tabs.show_chat();
        let again = tabs.open(7, &link("kanto", ""), "kanto".into());
        assert_eq!(again, id);
        assert_eq!(tabs.selected, Some(id));
        assert_eq!(tabs.take_pending(id), None);
    }

    #[test]
    fn other_chats_and_projects_get_their_own_tabs() {
        let mut tabs = EditorTabs::default();
        let a = tabs.open(7, &link("kanto", "a.rs"), "kanto".into());
        let b = tabs.open(8, &link("kanto", "a.rs"), "kanto".into());
        let c = tabs.open(7, &link("other", "a.rs"), "other".into());
        assert_eq!(tabs.items.len(), 3);
        assert!(a != b && a != c && b != c);
        assert!(
            a >= FIRST_VIEW,
            "editor views never share a workspace tool id"
        );
    }

    #[test]
    fn a_tab_is_shown_only_while_its_chat_is_active() {
        let mut tabs = EditorTabs::default();
        let id = tabs.open(7, &link("kanto", "a.rs"), "kanto".into());
        assert_eq!(tabs.visible(Some(7)).map(|tab| tab.id), Some(id));
        assert!(tabs.visible(Some(8)).is_none());
        assert!(tabs.visible(None).is_none());
        tabs.show_chat();
        assert!(tabs.visible(Some(7)).is_none());
    }

    #[test]
    fn closing_the_shown_tab_returns_to_chat_and_closing_a_chat_drops_its_tabs() {
        let mut tabs = EditorTabs::default();
        let a = tabs.open(7, &link("kanto", "a.rs"), "kanto".into());
        let b = tabs.open(8, &link("kanto", "a.rs"), "kanto".into());
        tabs.close(b);
        assert_eq!(tabs.selected, None);
        tabs.select(a);
        assert_eq!(tabs.remove_owner(7), vec![a]);
        assert!(tabs.items.is_empty());
        assert_eq!(tabs.selected, None);
    }
}
