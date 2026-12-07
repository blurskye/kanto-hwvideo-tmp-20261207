//! Workspace pages bind only to tabs created for them or opened during this session.
use super::state::{Entry, Tool};
use kanto_contracts::browser::{BrowserCommand, BrowserPhase, BrowserSessionView};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub profile: String,
    pub session: u64,
    pub tab: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Session {
    pub profile: String,
    pub id: u64,
    pub highest_tab: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Page {
    pub binding: Option<Binding>,
    pub title: String,
    pub url: String,
    pub icon: Option<String>,
    /// The page is loading: its tab shows the turning ring in place of the site icon.
    pub loading: bool,
    pub audible: bool,
    pub muted: bool,
    pub mute_requested: Option<bool>,
}
impl Page {
    pub(super) fn label(&self) -> String {
        if self.url.is_empty() || self.url == "about:blank" {
            return "Browser".into();
        }
        if !self.title.trim().is_empty() {
            return self.title.clone();
        }
        self.url
            .split("://")
            .nth(1)
            .unwrap_or(&self.url)
            .split('/')
            .next()
            .unwrap_or("Browser")
            .to_owned()
    }
}

impl Entry {
    /// Selection and panel visibility do not own the browser connection.
    pub(crate) fn keeps_browser(&self) -> bool {
        self.tabs
            .iter()
            .any(|tab| tab.tool == Tool::Browser && tab.visited)
            || !self.browser_closed.is_empty()
    }

    pub(crate) fn browser_missing(&mut self, profile: &str) -> bool {
        let had_session = self
            .browser_sessions
            .iter()
            .any(|session| session.profile == profile);
        let gone: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| tab.page_text.is_none())
            .filter(|tab| {
                tab.browser
                    .binding
                    .as_ref()
                    .map_or(had_session && tab.tool == Tool::Browser, |binding| {
                        binding.profile == profile
                    })
            })
            .map(|tab| tab.id)
            .collect();
        let changed = had_session
            || !gone.is_empty()
            || self
                .browser_closed
                .iter()
                .any(|binding| binding.profile == profile);
        for id in gone {
            self.tabs
                .iter_mut()
                .find(|tab| tab.id == id)
                .unwrap()
                .browser
                .binding = None;
            self.close_tab(id);
        }
        self.browser_closed
            .retain(|binding| binding.profile != profile);
        self.browser_sessions
            .retain(|session| session.profile != profile);
        changed
    }

    /// A NewTab reply binds only the workspace page that requested it.
    pub(crate) fn browser_created(&mut self, page: u64, view: &BrowserSessionView) {
        let Some(id) = view.created_tab else {
            return;
        };
        let binding = Binding {
            profile: view.profile.clone(),
            session: view.session,
            tab: id,
        };
        if let Some(tab) = self.tabs.iter_mut().find(|tab| {
            tab.id == page && tab.tool == Tool::Browser && tab.browser.binding.is_none()
        }) {
            tab.browser.binding = Some(binding);
        } else {
            // The person closed the workspace page while NewTab was in flight.
            self.browser_closed.push(binding);
        }
    }

    pub(crate) fn sync_browser(&mut self, view: &BrowserSessionView, visible: bool) {
        // Only the opener that was on screen may bring a popup forward.
        let selected = (visible && self.worker.is_none())
            .then(|| self.tab(self.active))
            .flatten()
            .and_then(|tab| tab.browser.binding.as_ref())
            .filter(|binding| binding.profile == view.profile && binding.session == view.session)
            .map(|binding| binding.tab);
        let replaced = self
            .browser_sessions
            .iter()
            .any(|session| session.profile == view.profile && session.id != view.session)
            || self.tabs.iter().any(|tab| {
                tab.page_text.is_none()
                    && tab.browser.binding.as_ref().is_some_and(|binding| {
                        binding.profile == view.profile && binding.session != view.session
                    })
            });
        if view.phase != BrowserPhase::Running || replaced {
            self.browser_missing(&view.profile);
        }
        if view.phase != BrowserPhase::Running {
            return;
        }
        self.browser_closed.retain(|binding| {
            binding.profile != view.profile
                || (binding.session == view.session
                    && view.tabs.iter().any(|remote| remote.id == binding.tab))
        });
        let previous = self
            .browser_sessions
            .iter()
            .find(|session| session.profile == view.profile)
            .map(|session| session.highest_tab);
        let gone: Vec<_> = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let binding = tab.browser.binding.as_ref()?;
                (tab.page_text.is_none()
                    && binding.profile == view.profile
                    && !view.tabs.iter().any(|remote| remote.id == binding.tab))
                .then_some(tab.id)
            })
            .collect();
        for id in gone {
            self.tabs
                .iter_mut()
                .find(|tab| tab.id == id)
                .unwrap()
                .browser
                .binding = None;
            self.close_tab(id);
        }
        for remote in &view.tabs {
            if self
                .browser_closed
                .iter()
                .any(|binding| binding.profile == view.profile && binding.tab == remote.id)
            {
                continue;
            }
            let bound = self.tabs.iter().position(|tab| {
                tab.browser.binding.as_ref().is_some_and(|binding| {
                    binding.profile == view.profile
                        && binding.session == view.session
                        && binding.tab == remote.id
                })
            });
            let index = match bound {
                Some(index) => index,
                None => {
                    // The first view is a baseline, never a source of pages to adopt.
                    if previous.is_none_or(|highest| remote.id <= highest)
                        || self.add_blocker(Tool::Browser).is_some()
                    {
                        continue;
                    }
                    let id = self.push(Tool::Browser);
                    if remote.opener.is_some() && remote.opener == selected {
                        self.select(id);
                    }
                    self.tabs.len() - 1
                }
            };
            let tab = &mut self.tabs[index];
            tab.browser.binding = Some(Binding {
                profile: view.profile.clone(),
                session: view.session,
                tab: remote.id,
            });
            tab.browser.title = remote.title.clone();
            tab.browser.url = remote.url.clone();
            tab.browser.icon = remote.icon.clone();
            tab.browser.loading = remote.loading;
            tab.browser.audible = remote.audible;
            tab.browser.muted = remote.muted;
            if tab.browser.mute_requested == Some(remote.muted) {
                tab.browser.mute_requested = None;
            }
        }
        let highest_tab = view.tabs.iter().map(|tab| tab.id).max().unwrap_or(0);
        if let Some(session) = self
            .browser_sessions
            .iter_mut()
            .find(|session| session.profile == view.profile)
        {
            session.highest_tab = session.highest_tab.max(highest_tab);
        } else {
            self.browser_sessions.push(Session {
                profile: view.profile.clone(),
                id: view.session,
                highest_tab,
            });
        }
    }

    pub(crate) fn pending_browser(&self) -> Option<u64> {
        self.tabs
            .iter()
            .find(|tab| {
                tab.tool == Tool::Browser
                    && tab.visited
                    && tab.browser.binding.is_none()
                    && tab.page_text.is_none()
            })
            .map(|tab| tab.id)
    }

    /// One ordered action at a time; replies are bound before reconciling the next view.
    pub(crate) fn browser_command(&self, view: &BrowserSessionView) -> Option<BrowserCommand> {
        if let Some(binding) = self
            .browser_closed
            .iter()
            .find(|binding| binding.profile == view.profile && binding.session == view.session)
        {
            return Some(BrowserCommand::CloseTab { tab: binding.tab });
        }
        if let Some((binding, muted)) = self.tabs.iter().find_map(|tab| {
            let binding = tab.browser.binding.as_ref()?;
            (binding.profile == view.profile && binding.session == view.session).then_some(())?;
            Some((binding, tab.browser.mute_requested?))
        }) {
            return Some(BrowserCommand::MuteTab {
                tab: binding.tab,
                muted,
            });
        }
        if self.pending_browser().is_some() {
            return Some(BrowserCommand::NewTab { url: None });
        }
        let binding = self.tab(self.active)?.browser.binding.as_ref()?;
        (binding.profile == view.profile
            && binding.session == view.session
            && view
                .tabs
                .iter()
                .any(|remote| remote.id == binding.tab && !remote.active))
        .then_some(BrowserCommand::SelectTab { tab: binding.tab })
    }
}

#[cfg(test)]
mod tests {
    use super::super::state::{Scope, State};
    use super::*;
    use dioxus::prelude::ReadableExt;

    fn workspace() -> (State, Scope) {
        let scope = Scope {
            runtime_id: "runtime".into(),
            principal_id: "owner".into(),
            chat_id: 7,
            project_directory_id: None,
            owner: None,
        };
        let mut state = State::default();
        state.toggle(scope.clone());
        (state, scope)
    }
    fn view(ids: &[u32], active: u32) -> BrowserSessionView {
        serde_json::from_value(serde_json::json!({
            "profile": "sandbox", "session": 7, "revision": 1, "phase": "running", "detail": null,
            "agent_grant": "read_only", "input_owner": "agent", "input_lease": null,
            "file_chooser": null, "url": "https://example.com/", "title": "Example",
            "viewport_width": 1280, "viewport_height": 800,
            "tabs": ids.iter().map(|id| serde_json::json!({ "id": id, "url": format!("https://example.com/{id}"), "title": format!("Page {id}"), "active": *id == active, "icon": "data:image/png;base64,AA==" })).collect::<Vec<_>>()
        })).unwrap()
    }
    fn created(entry: &mut Entry, page: u64, ids: &[u32], id: u32) {
        let mut reply = view(ids, id);
        reply.created_tab = Some(id);
        entry.browser_created(page, &reply);
        entry.sync_browser(&reply, true);
    }

    #[test]
    fn missing_session_does_not_invalidate_an_unbound_browser_tab() {
        let (mut state, scope) = workspace();
        let tab = state.add(&scope, Tool::Browser).unwrap();
        let mut app = crate::models::AppState::default();
        app.workspace = state;
        let before = app.workspace.clone();

        let mut dom = dioxus::prelude::VirtualDom::new(|| dioxus::prelude::VNode::empty());
        dom.rebuild_in_place();
        dom.in_scope(dioxus::prelude::ScopeId::APP, || {
            let app = dioxus::prelude::Signal::new(app);
            super::super::browser_missing(app, &scope, "sandbox");
            assert!(app.peek().workspace == before);
            assert_eq!(
                app.peek().workspace.get(&scope).unwrap().pending_browser(),
                Some(tab)
            );
        });
    }

    #[test]
    fn hidden_keeps_the_viewer_close_and_session_end_release_it() {
        let (mut state, scope) = workspace();
        let entry = state.get_mut(&scope).unwrap();
        let page = entry.add(Tool::Browser).unwrap();
        entry.sync_browser(&view(&[1], 1), true);
        created(entry, page, &[1, 2], 2);
        let terminal = entry.add(Tool::Terminal).unwrap();
        assert_eq!(entry.active, terminal);
        assert!(entry.keeps_browser(), "a hidden browser keeps its viewer");
        entry.close_tab(page);
        assert!(
            entry.keeps_browser(),
            "deliver CloseTab before disposing the viewer"
        );
        entry.browser_closed.clear();
        assert!(!entry.keeps_browser());
        let page = entry.add(Tool::Browser).unwrap();
        created(entry, page, &[1, 3], 3);
        let mut ended = view(&[], 0);
        ended.phase = BrowserPhase::Ended;
        entry.sync_browser(&ended, true);
        assert!(!entry.keeps_browser());
    }

    #[test]
    fn background_audio_and_mute_follow_the_bound_page_not_selection() {
        let (mut state, scope) = workspace();
        let entry = state.get_mut(&scope).unwrap();
        let page = entry.add(Tool::Browser).unwrap();
        entry.sync_browser(&view(&[1], 1), true);
        created(entry, page, &[1, 2], 2);
        entry.add(Tool::Terminal).unwrap();
        let mut playing = view(&[1, 2], 1);
        playing.tabs[1].audible = true;
        entry.sync_browser(&playing, true);
        assert!(entry.tab(page).unwrap().browser.audible);
        entry
            .tabs
            .iter_mut()
            .find(|tab| tab.id == page)
            .unwrap()
            .browser
            .mute_requested = Some(true);
        assert_eq!(
            entry.browser_command(&playing),
            Some(BrowserCommand::MuteTab {
                tab: 2,
                muted: true
            })
        );
        playing.tabs[1].muted = true;
        entry.sync_browser(&playing, true);
        let page = &entry.tab(page).unwrap().browser;
        assert!(page.muted);
        assert!(page.mute_requested.is_none());
        assert!(entry.browser_command(&playing).is_none());
    }

    #[test]
    fn new_pages_bind_only_the_tab_named_by_their_reply() {
        let (mut state, scope) = workspace();
        let entry = state.get_mut(&scope).unwrap();
        let first = entry.add(Tool::Browser).unwrap();
        entry.sync_browser(&view(&[1, 2], 2), true);
        assert!(entry.tab(first).unwrap().browser.binding.is_none());
        assert_eq!(entry.tabs.len(), 1);
        assert_eq!(
            entry.browser_command(&view(&[1, 2], 2)),
            Some(BrowserCommand::NewTab { url: None })
        );
        // An agent tab and the requested tab can arrive together, in either order.
        created(entry, first, &[1, 2, 3, 4], 4);
        assert_eq!(
            entry
                .tab(first)
                .unwrap()
                .browser
                .binding
                .as_ref()
                .unwrap()
                .tab,
            4
        );
        assert_eq!(entry.active, first);
        assert_eq!(entry.tabs.len(), 2);
        assert_eq!(entry.tab(first).unwrap().label(), "Page 4");
        assert!(entry.tab(first).unwrap().browser.icon.is_some());
        let second = entry.add(Tool::Browser).unwrap();
        entry.sync_browser(&view(&[1, 2, 3, 4], 1), true);
        assert!(entry.tab(second).unwrap().browser.binding.is_none());
        created(entry, second, &[1, 2, 3, 4, 5], 5);
        entry.select(first);
        assert_eq!(
            entry.browser_command(&view(&[1, 2, 3, 4, 5], 1)),
            Some(BrowserCommand::SelectTab { tab: 4 })
        );
        entry.close_tab(second);
        assert_eq!(
            entry.browser_command(&view(&[1, 2, 3, 4, 5], 4)),
            Some(BrowserCommand::CloseTab { tab: 5 })
        );
        entry.sync_browser(&view(&[1, 2, 3, 4, 5], 5), true);
        assert_eq!(entry.active, first);
        assert_eq!(entry.tabs.len(), 2, "closed and pre-existing tabs stay out");
        entry.sync_browser(&view(&[1, 2, 3, 4], 4), true);
        assert!(entry.browser_closed.is_empty());
        assert!(entry.browser_command(&view(&[1, 2, 3, 4], 4)).is_none());
    }

    #[test]
    fn agent_tabs_appear_in_background_only_selected_pages_popups_select() {
        let (mut state, scope) = workspace();
        let entry = state.get_mut(&scope).unwrap();
        let first = entry.add(Tool::Browser).unwrap();
        entry.sync_browser(&view(&[1], 1), true);
        created(entry, first, &[1, 2], 2);
        entry.sync_browser(&view(&[1, 2, 3], 3), true);
        assert_eq!(entry.active, first);
        assert_eq!(entry.tabs.len(), 2);
        let mut popup = view(&[1, 2, 3, 4], 4);
        popup.tabs[3].opener = Some(3);
        entry.sync_browser(&popup, true);
        assert_eq!(
            entry.active, first,
            "a background page's popup cannot steal focus"
        );
        popup.tabs.push(popup.tabs[3].clone());
        popup.tabs[4].id = 5;
        popup.tabs[4].opener = Some(2);
        entry.sync_browser(&popup, true);
        assert_eq!(
            entry
                .tab(entry.active)
                .unwrap()
                .browser
                .binding
                .as_ref()
                .unwrap()
                .tab,
            5
        );
        entry.sync_browser(&view(&[1, 3, 4, 5], 1), true);
        assert!(entry.tab(first).is_none());
        assert!(entry.browser_closed.is_empty());
    }

    #[test]
    fn ended_and_replaced_sessions_close_their_pages_without_restoring_old_tabs() {
        for replacement in [false, true] {
            let (mut state, scope) = workspace();
            let entry = state.get_mut(&scope).unwrap();
            let first = entry.add(Tool::Browser).unwrap();
            entry.sync_browser(&view(&[1], 1), true);
            created(entry, first, &[1, 2], 2);
            let terminal = entry.add(Tool::Terminal).unwrap();
            let mut next = view(&[1, 2], 1);
            if replacement {
                next.session += 1;
            } else {
                next.phase = BrowserPhase::Ended;
            }
            entry.sync_browser(&next, true);
            assert!(entry.tab(first).is_none());
            assert_eq!(entry.active, terminal);
            assert!(entry.browser_closed.is_empty());
            next.phase = BrowserPhase::Running;
            entry.sync_browser(&next, true);
            assert_eq!(entry.tabs.len(), 1);
        }
    }

    #[test]
    fn closed_pending_page_does_not_leak_the_created_runtime_tab() {
        let (mut state, scope) = workspace();
        let entry = state.get_mut(&scope).unwrap();
        let first = entry.add(Tool::Browser).unwrap();
        entry.sync_browser(&view(&[1], 1), true);
        entry.close_tab(first);
        created(entry, first, &[1, 2], 2);
        assert_eq!(
            entry.browser_command(&view(&[1, 2], 2)),
            Some(BrowserCommand::CloseTab { tab: 2 })
        );
    }

    #[test]
    fn browser_tabs_and_popups_respect_limits_and_blank_labels() {
        let (mut state, scope) = workspace();
        let entry = state.get_mut(&scope).unwrap();
        for _ in 0..kanto_contracts::browser::MAX_TABS {
            entry.add(Tool::Browser).unwrap();
        }
        assert_eq!(entry.add(Tool::Browser), None);
        assert!(entry.tabs.iter().all(|tab| tab.label() == "Browser"));
        entry.add(Tool::Terminal).unwrap();
        let before = entry.tabs.len();
        entry.sync_browser(&view(&[1], 1), true);
        entry.sync_browser(&view(&[1, 2, 3], 3), true);
        assert_eq!(
            entry.tabs.len(),
            before,
            "popups stop at the runtime's page limit"
        );
    }
}
