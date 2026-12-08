//! What needs the owner, from the runtime's one attention list: the count beside
//! Dashboard, the glyph on a chat row that waits for you or failed, and the rows
//! the dashboard lists. Fetched on load and whenever the chat list, the running
//! chat or the signed-in owner changes; the machine's event stream keeps it live.
use crate::models::AppState;
use dioxus::prelude::*;
use kanto_client::{attention::AttentionConnection, bots::BotConnection};
use kanto_contracts::attention::{AttentionFeed, AttentionKind};
use kanto_contracts::bots::BotChange;
use kanto_frontend_shared::presentation::row_status::{facts_from, row_status, RowStatus};
use std::collections::BTreeMap;

pub(crate) mod needs;
pub(crate) mod requests;
pub(crate) mod reset;

pub(crate) fn sidebar_status(
    app: &AppState,
    live: Option<Live>,
    feed: Option<&AttentionFeed>,
    id: usize,
    bot: Option<&str>,
) -> RowStatus {
    let failed_run = live.and_then(|live| {
        live.local_failure
            .read()
            .as_ref()
            .filter(|(chat, _)| *chat == id as i64)
            .map(|(_, run)| run.clone())
    });
    let running = id > 0
        && (app.chat.pending_run_chat_id == Some(id as i64)
            || live.is_some_and(|live| {
                live.running
                    .read()
                    .iter()
                    .any(|(run, chat)| *chat == id as i64 && Some(run) != failed_run.as_ref())
            }));
    let blank = AttentionFeed {
        rows: Vec::new(),
        count: 0,
    };
    let fallback = kanto_contracts::conversations::sessions::StoredChatSummary {
        started_by: None,
        running_since: None,
        queued: false,
        unread: 0,
        order: None,
        id: id as i64,
        title: String::new(),
        updated_at: String::new(),
        project_id: None,
        bot_ids: Vec::new(),
        limited: false,
        resets_at: None,
        stop: None,
        last_message_id: None,
        seen_through: None,
    };
    let summary = app
        .projects
        .chat_activity
        .get(&id)
        .and_then(|activity| activity.summary.as_ref())
        .unwrap_or(&fallback);
    let feed = feed.unwrap_or(&blank);
    let mut facts = facts_from(feed, summary, running);
    facts.failed_unseen |= failed_run.is_some_and(|failed| {
        !feed.rows.iter().any(|row| {
            row.chat_id == Some(id as i64)
                && matches!(&row.kind, AttentionKind::FailedRun { run_id, .. } if *run_id == failed)
        })
    });
    facts.bot_ask = facts.bot_ask
        || bot.is_some_and(|bot| {
            feed.rows.iter().any(|row| {
                !row.seen
                    && row.bot_id.as_deref() == Some(bot)
                    && matches!(&row.kind, AttentionKind::BotAsk { .. })
            })
        });
    row_status(&facts)
}

/// What needs the owner, kept for the whole window: the attention list, the bot
/// copies waiting to be merged, and a counter that moves whenever a run changes.
/// The machine's event stream drives all three; nothing polls.
#[derive(Clone, Copy)]
pub(crate) struct Live {
    app: Signal<AppState>,
    /// `None` until it loads or when it cannot be read: the count then stays
    /// hidden rather than showing zero.
    pub feed: Memo<Option<AttentionFeed>>,
    pub changes: Memo<Vec<BotChange>>,
    /// Moves on every run event, so run lists read again.
    pub runs: Signal<u64>,
    pub accounts: Signal<u64>,
    pub catalog: Signal<u64>,
    /// Moves when the machine says chats or bots changed (a bot given a
    /// project, say), so the bot list reads again.
    pub sidebar: Signal<u64>,
    running: Signal<BTreeMap<String, i64>>,
    local_failure: Signal<Option<(i64, String)>>,
    workers: Signal<BTreeMap<i64, u64>>,
    resync: Signal<u64>,
    pub resets: reset::Owner,
    refresh: Signal<u64>,
    goal_refresh: Option<Signal<u64>>,
    menu: Option<crate::features::conversations::menu::Menu>,
}

impl Live {
    pub(crate) fn chat_running(self, chat_id: i64) -> bool {
        self.running.read().values().any(|chat| *chat == chat_id)
    }

    /// Also moves after a stream resync, which may stand in for missed worker events.
    pub(crate) fn worker_revision(self, chat_id: i64) -> (u64, u64) {
        (
            self.workers.read().get(&chat_id).copied().unwrap_or(0),
            *self.resync.read(),
        )
    }

    /// Track the same invalidation as the attention list.
    pub(crate) fn refresh_revision(self) -> u64 {
        (self.refresh)()
    }

    /// Read the list again now, after acting on a row.
    pub(crate) fn reload(mut self) {
        self.refresh += 1;
    }
    /// A terminal frame may arrive before the owner's attention read catches up.
    pub(crate) fn run_failed(mut self, chat_id: i64, run_id: &str) {
        if self
            .running
            .peek()
            .iter()
            .any(|(run, chat)| *chat == chat_id && run != run_id)
        {
            return;
        }
        self.running.write().remove(run_id);
        self.local_failure.set(Some((chat_id, run_id.to_owned())));
        self.reload();
    }

    pub(crate) fn run_started(mut self, chat_id: i64, run_id: &str) {
        if self
            .local_failure
            .peek()
            .as_ref()
            .is_some_and(|(chat, run)| *chat == chat_id && run != run_id)
        {
            self.local_failure.set(None);
        }
    }

    pub(crate) fn dismissed(mut self, event_id: &str) {
        if self
            .local_failure
            .peek()
            .as_ref()
            .is_some_and(|(_, run)| event_id.strip_prefix("run-failed:") == Some(run.as_str()))
        {
            self.local_failure.set(None);
        }
    }

    /// Apply an invalidation from the window's existing push subscription.
    pub(crate) fn changed(mut self, event: kanto_contracts::events::AppEvent) {
        use kanto_contracts::events::{AppEvent, ChangeDomain};
        let chat_changed = matches!(
            event,
            AppEvent::DataChanged {
                domain: ChangeDomain::All | ChangeDomain::Sidebar
            }
        );
        if chat_changed || matches!(event, AppEvent::RunSettled { .. }) {
            if let Some(menu) = self.menu {
                menu.refresh_inspection();
            }
        }
        if chat_changed {
            self.sidebar += 1;
            if let Some(mut refresh) = self.goal_refresh {
                refresh += 1;
            }
        }
        match event {
            AppEvent::AttentionChanged { .. }
            | AppEvent::DataChanged {
                domain: ChangeDomain::All | ChangeDomain::Sidebar | ChangeDomain::Notifications,
            } => {
                self.refresh += 1;
                if matches!(
                    event,
                    AppEvent::DataChanged {
                        domain: ChangeDomain::All
                    }
                ) {
                    self.runs += 1;
                    self.resync += 1;
                    self.accounts += 1;
                    self.catalog += 1;
                    crate::features::attachments::saved_files_changed(self.app);
                }
            }
            AppEvent::DataChanged {
                domain: ChangeDomain::Accounts,
            } => self.accounts += 1,
            AppEvent::DataChanged {
                domain: ChangeDomain::Catalog,
            } => self.catalog += 1,
            AppEvent::DataChanged {
                domain: ChangeDomain::SavedFiles,
            } => crate::features::attachments::saved_files_changed(self.app),
            AppEvent::WorkersChanged { chat_id } => {
                let mut workers = self.workers.write();
                let revision = workers.entry(chat_id).or_default();
                *revision = revision.wrapping_add(1);
            }
            AppEvent::RunChanged {
                run_id,
                chat_id,
                status,
                ..
            } => {
                if status.is_active() {
                    self.run_started(chat_id, &run_id);
                    self.running.write().insert(run_id, chat_id);
                } else {
                    self.running.write().remove(&run_id);
                }
                self.runs += 1;
            }
            AppEvent::RunSettled { run_id, .. } => {
                self.running.write().remove(&run_id);
                self.runs += 1;
                self.refresh += 1;
            }
            _ => {}
        }
    }
    /// How many things need you, bot copies included; hidden at zero.
    pub(crate) fn count(&self) -> Option<u32> {
        badge(self.feed.read().as_ref())
    }
}

/// The server's Needs you count, hidden at zero or until the feed loads.
pub(crate) fn badge(feed: Option<&AttentionFeed>) -> Option<u32> {
    feed.map(|feed| feed.count).filter(|count| *count > 0)
}

/// Mounted once above both wide and narrow shells. Reads on load, when the owner,
/// chat list or running chat changes, and whenever the machine says so.
pub(crate) fn provide(app: Signal<AppState>) -> Live {
    let refresh = use_signal(|| 0_u64);
    let sidebar = use_signal(|| 0_u64);
    let runs = use_signal(|| 0_u64);
    let accounts = use_signal(|| 0_u64);
    let catalog = use_signal(|| 0_u64);
    let running = use_signal(BTreeMap::new);
    let mut local_failure = use_signal(|| None::<(i64, String)>);
    let workers = use_signal(BTreeMap::new);
    let resync = use_signal(|| 0_u64);
    let resets = reset::provide(app, accounts);
    let key = use_memo(move || {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.projects.chat_list_epoch.clone(),
            state.chat.pending_run_chat_id,
        )
    });
    let loaded = use_resource(move || {
        let _ = key();
        let _ = refresh();
        let source = crate::features::run_view::capture(app);
        let failed = local_failure.peek().clone();
        async move {
            let endpoint = source.owner_endpoint().ok()?;
            let (feed, changes) = futures_util::join!(endpoint.attention(), endpoint.bot_changes());
            let feed = feed.ok()?;
            source.owner_endpoint().ok()?;
            // A successful read started after this failure also knows if its
            // row is absent (for example, because another device dismissed it).
            if failed.is_some() && *local_failure.peek() == failed {
                local_failure.set(None);
            }
            Some((feed, changes.unwrap_or_default()))
        }
    });
    let feed = use_memo(move || loaded.read().clone().flatten().map(|(feed, _)| feed));
    let changes = use_memo(move || {
        loaded
            .read()
            .clone()
            .flatten()
            .map(|(_, changes)| changes)
            .unwrap_or_default()
    });
    let owner = use_memo(move || app.read().auth.owner_identity());
    let live = Live {
        app,
        feed,
        changes,
        runs,
        accounts,
        catalog,
        sidebar,
        running,
        local_failure,
        workers,
        resync,
        resets,
        refresh,
        goal_refresh: crate::features::goal::refresh_signal(),
        menu: try_consume_context(),
    };
    use_effect(move || {
        let _ = owner();
        let mut running = running;
        running.write().clear();
        local_failure.set(None);
        let mut workers = workers;
        workers.write().clear();
    });
    let _stream = use_resource(move || {
        let _ = owner();
        let source = crate::features::run_view::capture(app);
        listen(source, live)
    });
    use_context_provider(|| live)
}

/// The shared list; a surface mounted outside the shells reads its own.
/// Whether to inherit is decided on the first render: once this scope provides
/// its own list it would find it, and skipping `provide`'s hooks then breaks hook order.
pub(crate) fn use_live(app: Signal<AppState>) -> Live {
    match use_hook(try_consume_context::<Live>) {
        Some(live) => live,
        None => provide(app),
    }
}

/// The attention list for the signed-in owner, as the sidebar reads it.
pub(crate) fn use_feed(app: Signal<AppState>) -> Memo<Option<AttentionFeed>> {
    use_live(app).feed
}

/// Follows the machine's event stream: attention changes read the list again,
/// run changes move the run counter. Ends when the owner changes or the machine
/// refuses this device. Server rendering has no stream.
#[cfg(target_arch = "wasm32")]
async fn listen(source: crate::features::run_view::Source, mut live: Live) {
    use kanto_client::events::{subscribe, Sleeper, Update};
    use kanto_contracts::events::{AppEvent, ChangeDomain};
    let Ok(endpoint) = source.owner_endpoint().cloned() else {
        return;
    };
    let sleep: Sleeper = Box::new(|wait| Box::pin(futures_timer::Delay::new(wait)));
    let mut events = subscribe(move || Ok(endpoint.clone()), sleep);
    while let Some(update) = events.next().await {
        if source.owner_endpoint().is_err() {
            return;
        }
        match update {
            Update::Event(event) => {
                if let kanto_contracts::events::AppEvent::RunSettled { run_id, .. } = &event {
                    let mut app = source.app;
                    app.with_mut(|state| {
                        crate::features::chat_sessions::state::settle_run_questions(state, run_id);
                    });
                }
                let all = matches!(
                    event,
                    AppEvent::DataChanged {
                        domain: ChangeDomain::All
                    }
                );
                live.changed(event);
                if all {
                    if let Some(running) = read_running(&source).await {
                        for (run, chat) in &running {
                            live.run_started(*chat, run);
                        }
                        live.running.set(running);
                    }
                }
            }
            Update::Reconnecting { .. } => live.running.write().clear(),
            Update::Ended(_) => {
                live.running.write().clear();
                return;
            }
        }
    }
}
#[cfg(target_arch = "wasm32")]
async fn read_running(source: &crate::features::run_view::Source) -> Option<BTreeMap<String, i64>> {
    use kanto_client::runs::RunHistoryConnection;
    use kanto_contracts::runs::history::{RunListRequest, MAX_PAGE};

    // Active runs overlap this window regardless of when they began.
    let from = crate::platform::clock::now_seconds()
        .saturating_sub(86_400)
        .max(0);
    let mut request = RunListRequest {
        from,
        to: i64::MAX,
        before: None,
        limit: MAX_PAGE,
        active_only: true,
    };
    let mut running = BTreeMap::new();
    loop {
        let page = source
            .owner_endpoint()
            .ok()?
            .list_runs(request.clone())
            .await
            .ok()?;
        source.owner_endpoint().ok()?;
        running.extend(
            page.runs
                .into_iter()
                .filter(|run| run.parent_run_id.is_none() && run.status.is_active())
                .map(|run| (run.run_id, run.chat_id)),
        );
        let Some(before) = page.next_before else {
            return Some(running);
        };
        request.before = Some(before);
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn listen(_source: crate::features::run_view::Source, _live: Live) {}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::attention::AttentionRow;

    fn row(chat_id: i64, kind: AttentionKind, seen: bool) -> AttentionRow {
        AttentionRow {
            event_id: format!("e:{chat_id}:{seen}"),
            kind,
            bot_id: None,
            project_id: None,
            chat_id: Some(chat_id),
            since: 0,
            seen,
        }
    }
    fn failed() -> AttentionKind {
        AttentionKind::FailedRun {
            run_id: "r".into(),
            title: "t".into(),
            message: "m".into(),
            settled_at: 0,
        }
    }

    #[test]
    fn worker_events_only_invalidate_the_matching_chat() {
        use kanto_contracts::events::AppEvent;
        VirtualDom::new(|| {
            let live = provide(use_signal(AppState::default));
            live.changed(AppEvent::WorkersChanged { chat_id: 8 });
            assert_eq!(live.worker_revision(7), (0, 0));
            live.changed(AppEvent::WorkersChanged { chat_id: 7 });
            live.changed(AppEvent::WorkersChanged { chat_id: 7 });
            assert_eq!(live.worker_revision(7), (2, 0));
            assert_eq!(live.worker_revision(8), (1, 0));
            VNode::empty()
        })
        .rebuild_in_place();
    }

    #[test]
    fn sidebar_limits_take_priority_and_seen_answers_lose_the_new_dot() {
        let mut app = AppState::default();
        let mut chat = kanto_contracts::conversations::sessions::StoredChatSummary {
            started_by: None,
            running_since: None,
            queued: false,
            unread: 0,
            order: None,
            id: 7,
            title: "Chat".into(),
            updated_at: String::new(),
            project_id: None,
            bot_ids: vec![],
            limited: true,
            resets_at: None,
            stop: None,
            seen_through: Some(5),
            last_message_id: Some(6),
        };
        let status = |app: &AppState| sidebar_status(app, None, None, 7, None);
        crate::features::conversations::browse::record_activity(&mut app, &chat);
        assert_eq!(status(&app), RowStatus::Limited);
        chat.limited = false;
        crate::features::conversations::browse::record_activity(&mut app, &chat);
        assert_eq!(status(&app), RowStatus::Done);
        chat.seen_through = Some(6);
        crate::features::conversations::browse::record_activity(&mut app, &chat);
        assert_eq!(status(&app), RowStatus::Idle);
    }

    #[test]
    fn rows_show_a_glyph_only_while_something_is_happening() {
        use kanto_contracts::{
            events::{AppEvent, ChangeDomain},
            runs::RunLifecycleState,
        };

        VirtualDom::new(|| {
            let feed = AttentionFeed {
                rows: vec![
                    row(1, failed(), false),
                    row(2, failed(), true),
                    row(
                        3,
                        AttentionKind::AccountSignIn {
                            account_id: "a".into(),
                            provider_id: "openai".into(),
                            label: "A".into(),
                        },
                        false,
                    ),
                ],
                count: 3,
            };
            let live = provide(use_signal(AppState::default));
            let mut app = AppState::default();
            let status =
                |app: &AppState, id| sidebar_status(app, Some(live), Some(&feed), id, None);
            assert_eq!(status(&app, 1), RowStatus::Failed);
            assert_eq!(status(&app, 2), RowStatus::Idle, "seen");
            assert_eq!(status(&app, 3), RowStatus::Idle, "not a chat state");
            assert_eq!(status(&app, 4), RowStatus::Idle);

            live.run_failed(2, "r");
            assert_eq!(
                status(&app, 2),
                RowStatus::Idle,
                "canonical failure is seen"
            );
            assert_eq!(
                sidebar_status(&app, Some(live), None, 2, None),
                RowStatus::Failed
            );
            live.dismissed("run-failed:r");
            assert_eq!(
                sidebar_status(&app, Some(live), None, 2, None),
                RowStatus::Idle
            );

            live.run_failed(1, "r");
            app.chat.pending_run_chat_id = Some(1);
            assert_eq!(
                status(&app, 1),
                RowStatus::Working,
                "local run takes priority"
            );
            app.chat.pending_run_chat_id = None;
            live.changed(AppEvent::RunChanged {
                run_id: "new".into(),
                chat_id: 1,
                status: RunLifecycleState::Running,
                step: None,
            });
            live.changed(AppEvent::DataChanged {
                domain: ChangeDomain::All,
            });
            assert_eq!(
                status(&app, 1),
                RowStatus::Working,
                "invalidation is not a snapshot"
            );
            live.changed(AppEvent::RunSettled {
                run_id: "new".into(),
                schedule_outcome: None,
            });
            assert_eq!(
                sidebar_status(&app, Some(live), None, 1, None),
                RowStatus::Idle,
                "a newer run retires the local failure"
            );
            VNode::empty()
        })
        .rebuild_in_place();
    }

    #[test]
    fn attention_badge_uses_the_server_total_even_for_omitted_rows() {
        let mut waiting = row(1, failed(), false);
        waiting.bot_id = Some("kanto".into());
        let mut seen = row(2, failed(), true);
        seen.bot_id = Some("old".into());
        let feed = AttentionFeed {
            rows: vec![waiting, seen],
            count: 2,
            // A copy counted by the runtime but omitted from the response.
        };
        assert_eq!(badge(Some(&feed)), Some(2));
        assert_eq!(badge(None), None);
    }
}
