//! Read-only, view-owned paging. Query changes/unmounts cannot publish stale results.
use crate::{
    features::{conversations::state::SidebarChat, draft::Edit, run_view},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, conversations::ConversationConnection};
use kanto_contracts::conversations::browse::*;
use kanto_contracts::conversations::sessions::StoredChatSummary;
use std::{collections::HashSet, rc::Rc};

/// What a sidebar row shows beside a chat's title: when it last moved, and
/// the bots in it (more than one makes it a group chat).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ChatActivity {
    /// Unix seconds.
    pub updated_at: Option<i64>,
    /// In order; the first one leads.
    pub bot_ids: Vec<String>,
    pub summary: Option<StoredChatSummary>,
}

/// Remember a listed chat's activity for its row, tab and bot rows.
pub(crate) fn record_activity(state: &mut AppState, chat: &StoredChatSummary) {
    use kanto_frontend_shared::presentation::relative_time::parse_timestamp;
    state.projects.chat_activity.insert(
        chat.id as usize,
        ChatActivity {
            updated_at: parse_timestamp(&chat.updated_at),
            bot_ids: chat.bot_ids.clone(),
            summary: Some(chat.clone()),
        },
    );
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct PageState {
    pub rows: Vec<SidebarChat>,
    pub next: Option<ChatCursor>,
    pub project_count: Option<u64>,
    pub revision: i64,
    pub loading: bool,
    pub started: bool,
    pub has_loaded: bool,
    // A stop marker only; raw transport errors never reach the view.
    pub error: Option<()>,
    generation: Edit,
    refresh_len: usize,
    refreshing: Vec<SidebarChat>,
    seen: HashSet<usize>,
}
impl PageState {
    pub(crate) fn refresh_failed(&self) -> bool {
        self.refresh_len > 0 && self.error.is_some()
    }

    fn publish(&mut self, rows: &[SidebarChat], first: bool) {
        if first {
            self.seen.clear();
            if self.refresh_len == 0 {
                self.rows.clear();
            }
        }
        let target = if self.refresh_len > 0 {
            &mut self.refreshing
        } else {
            &mut self.rows
        };
        let before = target.len();
        let seen = &mut self.seen;
        target.extend(rows.iter().filter(|row| seen.insert(row.id)).cloned());
        if !first && target.len() == before && self.next.is_some() {
            self.error = Some(());
            return;
        }
        if self.refresh_len > 0 && (target.len() >= self.refresh_len || self.next.is_none()) {
            self.rows = std::mem::take(&mut self.refreshing);
            self.refresh_len = 0;
        }
    }

    fn can_load(&self, single_page: bool) -> bool {
        !self.loading
            && self.error.is_none()
            && (!self.started || (!single_page && self.next.is_some()))
    }
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Pager {
    pub state: Signal<PageState>,
    pub root: Signal<Option<Rc<MountedData>>>,
    pub end: Signal<Option<Rc<MountedData>>>,
    config: Signal<(ChatGroup, String, Option<u16>)>,
    app: Signal<AppState>,
}

/// A fixed limit is a single-page picker; None enables screenful scroll paging.
pub(crate) fn use_pages(group: ChatGroup, query: String, first_page_limit: Option<u16>) -> Pager {
    let app = use_context::<Signal<AppState>>();
    let state = use_signal(PageState::default);
    let root = use_signal(|| None);
    let end = use_signal(|| None);
    let mut config = use_signal(|| (group.clone(), query.clone(), first_page_limit));
    let pager = Pager {
        state,
        root,
        end,
        config,
        app,
    };
    let epoch = app.read().projects.chat_list_epoch.clone();
    let binding = app.read().auth.owner_identity();
    let root_epoch = try_use_context::<crate::features::authority_retirement::RootAuthority>()
        .map(|root| root.epoch());
    let mut authority = use_signal(|| (epoch.clone(), binding.clone(), root_epoch.clone()));
    use_effect(use_reactive!(|(
        group,
        query,
        first_page_limit,
        epoch,
        binding,
        root_epoch,
    )| {
        let next = (group, query, first_page_limit);
        let identity = (epoch, binding, root_epoch);
        // onmounted may already have started page one. The initial effect is
        // not an invalidation: resetting here discards it and fetches it again.
        if *config.peek() != next || *authority.peek() != identity {
            if *config.peek() != next || authority.peek().1 != identity.1 {
                let mut state = state;
                state.set(PageState::default());
            }
            config.set(next);
            authority.set(identity);
            pager.reset();
        }
    }));
    use_effect(move || {
        let snapshot = state.read();
        let _ = (snapshot.rows.len(), snapshot.loading);
        drop(snapshot);
        pager.check();
    });
    pager
}
impl Pager {
    pub fn snapshot(self, group: &ChatGroup, query: &str) -> PageState {
        let config = self.config.peek();
        if &config.0 == group && config.1 == query {
            self.state.read().clone()
        } else {
            PageState::default()
        }
    }
    pub fn reset(self) {
        self.reset_prefix(None);
    }

    fn reset_prefix(mut self, limit: Option<usize>) {
        // The action cache is not an ordered page (startup and other groups
        // populate it independently). Keep this page until its own refresh;
        // sorting it by that cache introduces a spurious first-drop order.
        let rows = self.state.peek().rows.clone();
        let revision = self.state.peek().revision;
        let refresh_len = rows.len().min(limit.unwrap_or(usize::MAX));
        let has_loaded = self.state.peek().has_loaded;
        self.state.set(PageState {
            rows,
            revision,
            refresh_len,
            has_loaded,
            ..Default::default()
        });
        self.check();
    }
    pub fn retry(self) {
        if self.state.peek().error.is_some() {
            self.reset();
        }
    }

    fn release_loading(mut self, generation: &Edit) {
        if let Ok(mut state) = self.state.try_write() {
            if &state.generation == generation {
                state.loading = false;
            }
        }
    }

    pub fn mount(mut self, event: MountedEvent) {
        self.root.set(Some(event.data()));
        self.check();
    }
    pub fn check(self) {
        self.measure(0.0);
    }
    pub fn scrolled(self) {
        self.measure(56.0);
    }
    fn measure(self, margin: f64) {
        if !self.state.peek().can_load(self.config.peek().2.is_some()) {
            return;
        }
        let Some(root) = self.root.peek().clone() else {
            return;
        };
        let generation = self.state.peek().generation.clone();
        spawn(async move {
            let Ok(view) = root.get_client_rect().await else {
                return;
            };
            if view.height() <= 0.0 && self.config.peek().2.is_none() {
                return;
            }
            let current = self.state.peek();
            if current.generation != generation || current.loading {
                return;
            }
            let started = current.started;
            let refreshing = current.refresh_len > 0;
            drop(current);
            let first_page_limit = self.config.peek().2;
            let end = self.end.peek().clone();
            let near_end = if !started || refreshing {
                true
            } else if first_page_limit.is_some() {
                false
            } else if let Some(end) = end {
                end.get_client_rect()
                    .await
                    .is_ok_and(|rect| rect.min_y() < view.max_y() + margin)
            } else {
                false
            };
            if near_end {
                let row_height = 28.0;
                self.load(
                    first_page_limit.unwrap_or_else(|| {
                        (view.height() / row_height).ceil().clamp(8.0, 100.0) as u16
                    }),
                    generation,
                );
            }
        });
    }
    fn load(mut self, limit: u16, generation: Edit) {
        let current = self.state.peek();
        if current.generation != generation || !current.can_load(self.config.peek().2.is_some()) {
            return;
        }
        let after = current.next.clone();
        drop(current);
        let (group, query, _) = self.config.peek().clone();
        let source = run_view::capture(self.app);
        if source.owner_endpoint().is_err() {
            return;
        }
        let epoch = self.app.peek().projects.chat_list_epoch.clone();
        self.state.write().loading = true;
        spawn(async move {
            if !query.is_empty() {
                futures_timer::Delay::new(std::time::Duration::from_millis(180)).await;
            }
            let current = || {
                source.root_current()
                    && source.authority_current()
                    && self
                        .app
                        .try_peek()
                        .is_ok_and(|app| app.projects.chat_list_epoch == epoch)
                    && self
                        .state
                        .try_peek()
                        .is_ok_and(|s| s.generation == generation)
            };
            let request = ChatPageRequest {
                group,
                query,
                after: after.clone(),
                limit,
            };
            let read = || async { source.owner_endpoint()?.chat_page(request.clone()).await };
            if !current() {
                self.release_loading(&generation);
                return;
            }
            let mut result = read().await;
            // Bounded retries belong to this captured read, never a reset or poll.
            // Keep its cursor, generation and loaded drag viewport intact.
            for delay in [250, 500, 1000] {
                if !matches!(
                    result,
                    Err(ClientError::Offline | ClientError::Rejected(408 | 429 | 500..=599))
                ) {
                    break;
                }
                futures_timer::Delay::new(std::time::Duration::from_millis(delay)).await;
                if !current() {
                    self.release_loading(&generation);
                    return;
                }
                result = read().await;
            }
            if !current() {
                self.release_loading(&generation);
                return;
            }
            if matches!(result, Err(ClientError::Conflict)) && after.is_some() {
                // Replace the stale prefix with page one before paging again.
                self.reset_prefix(Some(1));
                return;
            }
            let mut state = self.state.write();
            state.loading = false;
            match result {
                Ok(page) => {
                    state.started = true;
                    state.has_loaded = true;
                    state.revision = page.revision;
                    state.next = page.next;
                    state.project_count = page.project_count;
                    let chats = page.chats;
                    let rows = chats
                        .iter()
                        .cloned()
                        .map(|c| SidebarChat {
                            id: c.id as usize,
                            title: c.title,
                            project_id: c.project_id.map(|id| id as usize),
                        })
                        .collect::<Vec<_>>();
                    state.publish(&rows, after.is_none());
                    // A cache for existing chat actions, not the source of search results.
                    self.app.with_mut(|app| {
                        app.projects.chat_order_revision = page.revision;
                        for chat in &chats {
                            record_activity(app, chat);
                        }
                        for row in rows {
                            if let Some(old) =
                                app.projects.chats.iter_mut().find(|c| c.id == row.id)
                            {
                                *old = row;
                            } else {
                                app.projects.chats.push(row);
                            }
                        }
                    });
                }
                Err(_) => state.error = Some(()),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refresh_does_not_shrink_the_loaded_drag_viewport_to_page_one() {
        let rows: Vec<_> = (1..=8)
            .map(|id| SidebarChat {
                id,
                title: format!("Chat {id}"),
                project_id: None,
            })
            .collect();
        let mut state = PageState {
            rows: rows.clone(),
            refresh_len: 8,
            next: Some(ChatCursor {
                bucket: 0,
                position: 3,
                updated_at: String::new(),
                id: 4,
                revision: 2,
            }),
            ..Default::default()
        };
        state.publish(&rows[..4], true);
        assert!(state.rows == rows);
        assert_eq!(state.refresh_len, 8);
        state.next = None;
        state.publish(&rows[4..], false);
        assert!(state.rows == rows);
        assert_eq!(state.refresh_len, 0);
        // A real deletion may shorten the complete new snapshot, never a partial page.
        state.refresh_len = 8;
        state.publish(&rows[..3], true);
        assert!(state.rows == rows[..3]);
    }
    #[test]
    fn first_refresh_does_not_sort_the_page_by_the_startup_action_cache() {
        fn fixture(output: Rc<std::cell::RefCell<Option<Pager>>>) -> Element {
            let mut app = use_signal(AppState::default);
            use_context_provider(|| app);
            let mut pager = use_pages(ChatGroup::All, String::new(), None);
            use_hook(move || {
                let rows: Vec<_> = [2, 5, 6]
                    .into_iter()
                    .map(|id| SidebarChat {
                        id,
                        title: id.to_string(),
                        project_id: None,
                    })
                    .collect();
                pager.state.with_mut(|s| {
                    s.rows = rows.clone();
                    s.revision = 1;
                });
                app.with_mut(|a| {
                    a.projects.chats = rows.into_iter().rev().collect();
                    a.projects.chat_order_revision = 2;
                });
                *output.borrow_mut() = Some(pager);
            });
            rsx! {}
        }
        let output = Rc::new(std::cell::RefCell::new(None));
        let mut dom = VirtualDom::new_with_props(fixture, output.clone());
        dom.rebuild_in_place();
        let pager = output.borrow().expect("fixture mounted");
        pager.reset();
        assert_eq!(
            pager
                .state
                .peek()
                .rows
                .iter()
                .map(|r| r.id)
                .collect::<Vec<_>>(),
            vec![2, 5, 6]
        );
    }
    #[test]
    fn initial_effect_keeps_an_already_started_first_request() {
        fn fixture(output: Rc<std::cell::RefCell<Option<Pager>>>) -> Element {
            let app = use_signal(AppState::default);
            use_context_provider(|| app);
            let mut pager = use_pages(ChatGroup::All, String::new(), None);
            use_hook(move || {
                // Same ordering as an early mounted measurement before effects.
                pager.state.write().loading = true;
                *output.borrow_mut() = Some(pager);
            });
            rsx! {}
        }
        let output = Rc::new(std::cell::RefCell::new(None));
        let mut dom = VirtualDom::new_with_props(fixture, output.clone());
        dom.rebuild_in_place();
        let pager = output.borrow().unwrap();
        let generation = pager.state.peek().generation.clone();
        for _ in 0..3 {
            dom.render_immediate_to_vec();
        }
        assert_eq!(pager.state.peek().generation, generation);
        assert!(
            pager.state.peek().loading,
            "the first effect must not cancel page one and schedule another fetch"
        );
    }
    #[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn quiet_retry_preserves_generation_cursor_and_retained_rows() {
        use crate::features::session::{fixtures, verify_paired_owner, VerifiedPairedOwner};
        use kanto_client::{
            connection::ClientError,
            in_process::{InProcessBody, InProcessConnection},
        };
        use std::cell::RefCell;
        fn fixture((owner, output): (VerifiedPairedOwner, Rc<RefCell<Option<Pager>>>)) -> Element {
            use_context_provider(|| owner.clone());
            crate::features::authority_retirement::provide();
            let app = use_signal(move || {
                let mut app = AppState::default();
                app.auth.set_paired_owner(owner);
                app.chat.selected_chat = 7;
                app
            });
            use_context_provider(|| app);
            let mut pager = use_pages(ChatGroup::All, String::new(), None);
            use_hook(move || {
                pager.state.with_mut(|s| {
                    s.started = true;
                    s.rows.push(SidebarChat {
                        id: 7,
                        title: "Retained".into(),
                        project_id: None,
                    });
                    s.next = Some(ChatCursor {
                        bucket: 0,
                        position: 0,
                        updated_at: String::new(),
                        id: 7,
                        revision: 1,
                    });
                    s.seen.insert(7);
                });
                *output.borrow_mut() = Some(pager);
            });
            rsx! {}
        }
        let requests = Rc::new(RefCell::new(Vec::<ChatPageRequest>::new()));
        let (release, gate) = futures_channel::oneshot::channel::<()>();
        let gate = Rc::new(RefCell::new(Some(gate)));
        let (entered, mut retrying) = futures_channel::oneshot::channel::<()>();
        let entered = Rc::new(RefCell::new(Some(entered)));
        let runtime = "a".repeat(32);
        let status = fixtures::paired_status(&runtime, "alice");
        let endpoint = InProcessConnection::from_dispatch({
            let requests = requests.clone();
            move |path, body, _| {
                if path == "/api/auth/status" {
                    let bytes = serde_json::to_vec(&status).unwrap();
                    return Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) });
                }
                assert_eq!(path, "/api/conversations/page");
                requests
                    .borrow_mut()
                    .push(serde_json::from_value(body["request"].clone()).unwrap());
                match requests.borrow().len() {
                    1 => return Box::pin(async { Err(ClientError::Offline) }),
                    2 => return Box::pin(async { Err(ClientError::Rejected(503)) }),
                    _ => {}
                }
                entered.borrow_mut().take().unwrap().send(()).unwrap();
                let gate = gate.borrow_mut().take().expect("the successful read");
                Box::pin(async move {
                    gate.await.unwrap();
                    Ok(InProcessBody::from_bytes(
                        serde_json::to_vec(&ChatPage {
                            project_count: None,
                            solo_threads: Vec::new(),
                            chats: vec![StoredChatSummary {
                                started_by: None,
                                running_since: None,
                                queued: false,
                                unread: 0,
                                id: 8,
                                title: "Next".into(),
                                updated_at: String::new(),
                                order: Some(kanto_contracts::conversations::browse::ChatOrder {
                                    bucket: 1,
                                    position: 0,
                                }),
                                project_id: None,
                                bot_ids: vec![],
                                limited: false,
                                resets_at: None,
                                stop: None,
                                last_message_id: None,
                                seen_through: None,
                            }],
                            next: None,
                            revision: 1,
                        })
                        .unwrap(),
                    ))
                })
            }
        });
        let owner = verify_paired_owner(fixtures::session(endpoint, &runtime, "alice"))
            .await
            .unwrap();
        let output = Rc::new(RefCell::new(None));
        let mut dom = VirtualDom::new_with_props(fixture, (owner, output.clone()));
        dom.rebuild_in_place();
        let pager = output.borrow().unwrap();
        let before = pager.state.peek().clone();
        dom.in_scope(ScopeId::APP, || pager.load(10, before.generation.clone()));
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                tokio::select! {
                    result = &mut retrying => { result.unwrap(); break; }
                    _ = dom.wait_for_work() => { dom.render_immediate_to_vec(); }
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(requests.borrow().len(), 3);
        assert!(requests
            .borrow()
            .iter()
            .all(|request| request == &requests.borrow()[0]));
        assert_eq!(pager.state.peek().generation, before.generation);
        assert_eq!(pager.state.peek().next, before.next);
        assert!(pager.state.peek().rows == before.rows);
        release.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while pager.state.peek().loading {
                dom.wait_for_work().await;
                dom.render_immediate_to_vec();
            }
        })
        .await
        .unwrap();
        assert_eq!(pager.state.peek().generation, before.generation);
        assert_eq!(
            pager
                .state
                .peek()
                .rows
                .iter()
                .map(|r| r.id)
                .collect::<Vec<_>>(),
            vec![7, 8]
        );
        assert_eq!(pager.app.peek().chat.selected_chat, 7);
        assert!(pager.state.peek().error.is_none());
        assert!(pager.state.peek().next.is_none());
        assert!(!pager.state.peek().can_load(false));
    }
    #[test]
    fn completed_failed_and_inflight_pages_do_not_poll() {
        let mut state = PageState::default();
        assert!(state.can_load(false));
        state.loading = true;
        assert!(!state.can_load(false));
        state.loading = false;
        state.error = Some(());
        assert!(!state.can_load(false));
        state.error = None;
        state.started = true;
        assert!(!state.can_load(false));
        state.next = Some(ChatCursor {
            bucket: 0,
            position: 0,
            updated_at: String::new(),
            id: 7,
            revision: 0,
        });
        assert!(state.can_load(false));
        assert!(!state.can_load(true));
    }
    #[test]
    fn query_changes_hide_previous_rows_and_refresh_rejects_old_generations() {
        fn fixture() -> Element {
            let app = use_signal(AppState::default);
            use_context_provider(|| app);
            let mut pager = use_pages(ChatGroup::All, "first".into(), Some(10));
            use_hook(move || {
                pager.state.write().rows.push(SidebarChat {
                    id: 7,
                    title: "Old result".into(),
                    project_id: None,
                });
                assert_eq!(pager.snapshot(&ChatGroup::All, "first").rows.len(), 1);
                assert!(pager.snapshot(&ChatGroup::All, "second").rows.is_empty());
                assert!(pager
                    .snapshot(&ChatGroup::Unassigned, "first")
                    .rows
                    .is_empty());
                let generation = pager.state.peek().generation.clone();
                // Even with a server cursor, a ten-result picker never appends.
                pager.state.with_mut(|s| {
                    s.started = true;
                    s.next = Some(ChatCursor {
                        bucket: 0,
                        position: 0,
                        updated_at: String::new(),
                        id: 7,
                        revision: 0,
                    });
                });
                pager.load(10, generation.clone());
                assert!(!pager.state.peek().loading);
                assert_eq!(pager.state.peek().rows.len(), 1);
                pager.reset();
                assert!(pager.state.peek().generation != generation);
                assert_eq!(
                    pager.state.peek().rows.len(),
                    1,
                    "refresh retains the last complete page until replacement"
                );
            });
            rsx! {}
        }
        VirtualDom::new(fixture).rebuild_in_place();
    }
}
