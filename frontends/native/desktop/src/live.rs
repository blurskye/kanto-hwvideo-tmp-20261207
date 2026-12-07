//! What needs you and what is running, on this computer and on every paired machine.
//! The event stream invalidates scoped reads; pending invalidations are coalesced.

pub(crate) mod notifications;

use crate::{net, session::Session};
use futures_util::future::BoxFuture;
use gpui::{Context, EventEmitter, Task};
use kanto_client::{
    attention::AttentionConnection,
    bots::BotConnection,
    configuration::ConfigurationConnection,
    connection::ClientError,
    events::{subscribe, tokio_sleeper, Update},
    identity::IdentityConnection,
    machines_client,
    native::NativeConnection,
};
use kanto_contracts::attention::{AttentionFeed, AttentionKind};
use kanto_contracts::bots::BotChange;
use kanto_contracts::conversations::sessions::StoredChatSummary;
use kanto_contracts::events::{AppEvent, ChangeDomain};
use kanto_frontend_shared::presentation::row_status::{
    due_at, row_status, settle, RowStatus, Shown, StatusFacts,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};

pub use crate::session::MachineKey;
use kanto_contracts::runs::RunLifecycleState;

fn attention_by_chat(feed: &AttentionFeed) -> HashMap<i64, StatusFacts> {
    let mut facts = HashMap::<_, StatusFacts>::new();
    for row in &feed.rows {
        if let Some(chat) = row.chat_id.filter(|_| !row.seen) {
            facts.entry(chat).or_default().add_attention(&row.kind);
        }
    }
    facts
}

struct ChatMark {
    chat: StoredChatSummary,
    shown: Option<Shown>,
    wake: Option<Task<()>>,
}

/// A bot needs you when its newest chat waits on you or failed unseen, or, while it is not
/// working, when the dashboard has a row about it or a copy of it waits (the web's sidebar
/// `needs_you` and `bot_needs_you`). Its eyes lift.
pub fn bot_attention(
    feed: Option<&AttentionFeed>,
    changes: &[BotChange],
    bot_id: &str,
    status: RowStatus,
) -> bool {
    matches!(
        status,
        RowStatus::Ask | RowStatus::Question | RowStatus::Failed
    ) || (status != RowStatus::Working
        && (feed.is_some_and(|feed| {
            feed.rows
                .iter()
                .any(|row| row.bot_id.as_deref() == Some(bot_id) && !row.seen)
        }) || changes.iter().any(|change| change.bot_id == bot_id)))
}

/// The server's Needs you count, hidden at zero or until the feed loads.
pub fn badge(feed: Option<&AttentionFeed>) -> Option<u32> {
    feed.map(|feed| feed.count).filter(|count| *count > 0)
}

/// The machine's saved name, or a plain fallback before it loads.
pub fn machine_label(name: &str) -> String {
    if name.trim().is_empty() {
        "This machine".into()
    } else {
        name.to_owned()
    }
}

/// One machine's live state.
pub struct Machine {
    pub key: MachineKey,
    pub label: String,
    /// `None` until it loads or when it cannot be read.
    feed: Option<AttentionFeed>,
    attention: HashMap<i64, StatusFacts>,
    changes: Option<Vec<BotChange>>,
    /// `None` until the stream first answers or fails.
    pub online: Option<bool>,
    pub(crate) feed_current: bool,
    /// Last successful snapshot on this connection; `None` until one arrives.
    running: Option<HashSet<i64>>,
    endpoint: Option<String>,
    watch_runtime_id: Option<String>,
    marks: HashMap<i64, ChatMark>,
    ended: bool,
    _stop_watch: oneshot::Sender<()>,
    _watch: Task<()>,
}

impl Machine {
    fn badge(&self) -> Option<u32> {
        badge(self.feed.as_ref())
    }

    fn is_running(&self, chat_id: i64) -> Option<bool> {
        self.running.as_ref().map(|chats| chats.contains(&chat_id))
    }

    fn refresh_mark(&mut self, key: &MachineKey, id: i64, now: u64, cx: &mut Context<Live>) {
        let running = self.is_running(id);
        let Some(mark) = self.marks.get_mut(&id) else {
            return;
        };
        let facts = self
            .attention
            .get(&id)
            .copied()
            .unwrap_or_default()
            .with_chat(&mark.chat, running.unwrap_or(false));
        let raw = row_status(&facts);
        let next = if running.is_some()
            || matches!(
                raw,
                RowStatus::Ask | RowStatus::Question | RowStatus::Limited
            ) {
            Some(settle(mark.shown, raw, now))
        } else {
            // Unknown is not a settlement. Cancel any final-status countdown until
            // a snapshot confirms the chat is no longer working.
            mark.shown
                .filter(|shown| shown.status == RowStatus::Working)
                .map(|shown| settle(None, shown.status, now))
        };
        let due = next.as_ref().and_then(due_at);
        if mark.shown.as_ref().and_then(due_at) != due {
            mark.wake = due.map(|due| {
                let key = key.clone();
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(due.saturating_sub(now)))
                        .await;
                    this.update(cx, |live, cx| {
                        let now = live.started.elapsed().as_millis() as u64;
                        if let Some(machine) = live.machines.iter_mut().find(|m| m.key == key) {
                            machine.refresh_mark(&key, id, now, cx);
                            cx.notify();
                        }
                    })
                    .ok();
                })
            });
        }
        mark.shown = next;
    }

    fn refresh_marks(&mut self, key: &MachineKey, now: u64, cx: &mut Context<Live>) {
        let ids = self.marks.keys().copied().collect::<Vec<_>>();
        for id in ids {
            self.refresh_mark(key, id, now, cx);
        }
    }
}

/// A scoped read or event ready to be applied on the UI thread.
enum Push {
    Work,
    FeedUnavailable,
    Feed(AttentionFeed),
    Changes(Vec<BotChange>),
    Online(bool),
    Running(HashSet<i64>),
    Runtime(String),
    Workers(Option<i64>),
    Lists,
    InactiveRun { chat_id: i64, run_id: String },
    Ended,
    SavedFiles,
}

pub enum LiveEvent {
    /// Attention or running work changed on this machine, so its lists may have changed.
    Lists(MachineKey),
    Work(MachineKey),
    Reconnected(MachineKey),
}

pub(crate) struct WorkersEvent(pub MachineKey, pub String, pub Option<i64>);

/// Check open transcripts on this runtime even if the changed run is no longer active.
pub(crate) struct ChatLifecycleEvent(pub MachineKey, pub String);

pub(crate) struct InactiveRunEvent {
    pub machine: MachineKey,
    pub runtime: String,
    pub chat_id: i64,
    pub run_id: String,
}
pub(crate) struct SavedFilesChanged(pub String);

pub struct Live {
    local: Session,
    pub(crate) paired_machines: PairedMachines,
    machines: Vec<Machine>,
    started: Instant,
    _name: Option<Task<()>>,
    _pairings: Task<()>,
    pub machines_unavailable: bool,
}

impl EventEmitter<LiveEvent> for Live {}
impl EventEmitter<WorkersEvent> for Live {}
impl EventEmitter<ChatLifecycleEvent> for Live {}
impl EventEmitter<InactiveRunEvent> for Live {}
impl EventEmitter<SavedFilesChanged> for Live {}

type Connect = Arc<dyn Fn() -> Result<NativeConnection, ClientError> + Send + Sync>;

pub(crate) type PairedMachines = fn() -> Option<Vec<kanto_contracts::machines::SavedMachine>>;

pub(crate) fn saved_machines() -> Option<Vec<kanto_contracts::machines::SavedMachine>> {
    machines_client::list_machines().ok()
}

impl Live {
    pub fn new(local: Session, paired_machines: PairedMachines, cx: &mut Context<Self>) -> Self {
        let pairings = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            if this
                .update(cx, |live, cx| live.check_saved_machines(cx))
                .is_err()
            {
                break;
            }
        });
        let mut live = Self {
            _pairings: pairings,
            local,
            paired_machines,
            machines: Vec::new(),
            started: Instant::now(),
            _name: None,
            machines_unavailable: false,
        };
        live.refresh_machines(cx);
        live
    }

    fn check_saved_machines(&mut self, cx: &mut Context<Self>) {
        let saved = (self.paired_machines)();
        let changed = match saved {
            Some(saved) => {
                self.machines_unavailable
                    || saved.len() + 1 != self.machines.len()
                    || saved.iter().any(|machine| {
                        !self.machines.iter().any(|old| {
                            old.key.as_ref() == Some(&machine.profile.id)
                                && old.endpoint.as_ref() == Some(&machine.profile.endpoint_id)
                                && old.label == machine.profile.label
                        })
                    })
            }
            None => !self.machines_unavailable,
        };
        if changed {
            self.refresh_machines(cx);
            cx.emit(LiveEvent::Work(None));
        }
    }

    /// Read the paired machines and this machine's name again, keeping the watches of machines
    /// that are still saved. Called when the machine menu opens.
    pub fn refresh_machines(&mut self, cx: &mut Context<Self>) {
        let mut wanted = vec![(None, String::new(), None)];
        match (self.paired_machines)() {
            Some(saved) => {
                self.machines_unavailable = false;
                wanted.extend(saved.into_iter().map(|machine| {
                    let profile = machine.profile;
                    (Some(profile.id), profile.label, Some(profile.endpoint_id))
                }));
            }
            None => {
                self.machines_unavailable = true;
                wanted.extend(self.machines.iter().filter_map(|machine| {
                    let id = machine.key.clone()?;
                    Some((Some(id), machine.label.clone(), machine.endpoint.clone()))
                }));
            }
        }
        let mut kept = std::mem::take(&mut self.machines);
        for (key, label, endpoint) in wanted {
            let previous = kept
                .iter()
                .position(|machine| machine.key == key && machine.endpoint == endpoint)
                .map(|index| kept.swap_remove(index));
            if let Some(mut machine) = previous {
                if key.is_some() {
                    machine.label = label;
                }
                if machine.ended && (key.is_none() || !self.machines_unavailable) {
                    let (stop, watch) = self.watch(key, machine.endpoint.clone(), cx);
                    machine._stop_watch = stop;
                    machine._watch = watch;
                    machine.ended = false;
                }
                self.machines.push(machine);
            } else {
                let (stop, watch) = self.watch(key.clone(), endpoint.clone(), cx);
                self.machines.push(Machine {
                    label: if key.is_some() {
                        label
                    } else {
                        machine_label("")
                    },
                    endpoint,
                    watch_runtime_id: None,
                    key,
                    feed: None,
                    feed_current: false,
                    attention: HashMap::new(),
                    changes: None,
                    online: None,
                    running: None,
                    marks: HashMap::new(),
                    ended: false,
                    _stop_watch: stop,
                    _watch: watch,
                });
            }
        }
        let connection = self.local.connection.clone();
        let name = net::spawn(cx, async move {
            connection
                .load_configuration()
                .await
                .map(|configuration| configuration.machine_name)
        });
        self._name = Some(cx.spawn(async move |this, cx| {
            if let Ok(name) = name.await {
                this.update(cx, |live, cx| {
                    if let Some(local) = live.machines.iter_mut().find(|m| m.key.is_none()) {
                        local.label = machine_label(name.as_deref().unwrap_or_default());
                        cx.notify();
                    }
                })
                .ok();
            }
        }));
        cx.notify();
    }

    /// Follow one machine. Removing it drops the stop signal, including during an I/O wait.
    fn watch(
        &self,
        key: MachineKey,
        endpoint: Option<String>,
        cx: &mut Context<Self>,
    ) -> (oneshot::Sender<()>, Task<()>) {
        let connect: Connect = match key.clone() {
            None => {
                let connection = self.local.connection.clone();
                Arc::new(move || Ok(connection.clone()))
            }
            Some(id) => Arc::new(move || {
                machines_client::saved_connection(&id)
                    .map(NativeConnection::from)
                    .map_err(|_| ClientError::Offline)
                    .and_then(|connection| {
                        if connection.paired_endpoint_id() == endpoint {
                            Ok(connection)
                        } else {
                            Err(ClientError::StaleContext)
                        }
                    })
            }),
        };
        let (stop, stopped) = oneshot::channel();
        let (sender, mut pushes) = mpsc::channel(32);
        // A pending transcript check covers every open chat on this runtime.
        let (chats, mut chat_wake) = mpsc::channel(1);
        let local_runtime = self.local.runtime_id.clone();
        net::spawn(
            cx,
            follow(connect, key.clone(), local_runtime, sender, chats, stopped),
        )
        .detach();
        let watch = cx.spawn(async move |this, cx| loop {
            let result = tokio::select! {
                push = pushes.recv() => {
                    let Some(push) = push else { break };
                    this.update(cx, |live, cx| live.apply(&key, push, cx))
                }
                Some(()) = chat_wake.recv() => {
                    this.update(cx, |live, cx| {
                        let runtime = live.machine(&key).and_then(|m| m.watch_runtime_id.as_ref());
                        if let Some(runtime) = runtime {
                            cx.emit(ChatLifecycleEvent(key.clone(), runtime.clone()));
                        }
                    })
                }
            };
            if result.is_err() {
                break;
            }
        });
        (stop, watch)
    }

    fn apply(&mut self, key: &MachineKey, push: Push, cx: &mut Context<Self>) {
        let now = self.started.elapsed().as_millis() as u64;
        let Some(machine) = self.machines.iter_mut().find(|m| &m.key == key) else {
            return;
        };
        match push {
            Push::Changes(changes) => {
                machine.changes = Some(changes);
                cx.notify();
                return;
            }
            Push::FeedUnavailable => {
                if machine.feed_current {
                    machine.feed_current = false;
                    cx.notify();
                }
                return;
            }
            Push::Feed(feed) => {
                machine.feed_current = machine.online == Some(true);
                machine.attention = attention_by_chat(&feed);
                machine.feed = Some(feed);
                machine.refresh_marks(key, now, cx);
            }
            Push::Online(online) => {
                if online && machine.online == Some(false) {
                    cx.emit(LiveEvent::Reconnected(key.clone()));
                }
                machine.online = Some(online);
                if !online {
                    machine.feed_current = false;
                    machine.watch_runtime_id = None;
                    if machine.running.take().is_some() {
                        machine.refresh_marks(key, now, cx);
                        cx.emit(LiveEvent::Lists(key.clone()));
                    }
                }
                cx.notify();
                return;
            }
            Push::Running(running) => {
                if machine.online != Some(true) || machine.running.as_ref() == Some(&running) {
                    return;
                }
                let changed = machine.running.as_ref().map(|previous| {
                    running
                        .symmetric_difference(previous)
                        .copied()
                        .collect::<Vec<_>>()
                });
                machine.running = Some(running);
                if let Some(changed) = changed {
                    for id in changed {
                        machine.refresh_mark(key, id, now, cx);
                    }
                } else {
                    machine.refresh_marks(key, now, cx);
                }
            }
            Push::Runtime(runtime) => {
                cx.emit(WorkersEvent(key.clone(), runtime.clone(), None));
                // The initial stream wake may have arrived before runtime verification.
                cx.emit(ChatLifecycleEvent(key.clone(), runtime.clone()));
                machine.watch_runtime_id = Some(runtime);
                return;
            }
            Push::SavedFiles => {
                if let Some(runtime) = &machine.watch_runtime_id {
                    cx.emit(SavedFilesChanged(runtime.clone()));
                }
                return;
            }
            Push::Workers(chat) => {
                if let Some(runtime) = &machine.watch_runtime_id {
                    cx.emit(WorkersEvent(key.clone(), runtime.clone(), chat));
                    cx.emit(LiveEvent::Work(key.clone()));
                }
                return;
            }
            Push::Work => {
                cx.emit(LiveEvent::Work(key.clone()));
                return;
            }
            Push::Lists => {
                cx.emit(LiveEvent::Lists(key.clone()));
                return;
            }
            Push::InactiveRun { chat_id, run_id } => {
                if let Some(runtime) = &machine.watch_runtime_id {
                    cx.emit(InactiveRunEvent {
                        machine: key.clone(),
                        runtime: runtime.clone(),
                        chat_id,
                        run_id,
                    });
                }
                return;
            }
            Push::Ended => {
                machine.ended = true;
                machine.online = Some(false);
                machine.running = None;
                machine.watch_runtime_id = None;
                machine.feed = None;
                machine.feed_current = false;
                machine.changes = None;
                machine.attention.clear();
                for mark in machine.marks.values_mut() {
                    mark.shown = None;
                    mark.wake = None;
                }
                machine.refresh_marks(key, now, cx);
            }
        }
        cx.emit(LiveEvent::Lists(key.clone()));
        cx.notify();
    }

    pub fn update_chats(
        &mut self,
        key: &MachineKey,
        chats: &[StoredChatSummary],
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = self.machines.iter_mut().find(|machine| &machine.key == key) else {
            return;
        };
        let mut previous = std::mem::take(&mut machine.marks);
        machine.marks = chats
            .iter()
            .map(|chat| {
                let old = previous.remove(&chat.id);
                let (shown, wake) = old.map_or((None, None), |mark| (mark.shown, mark.wake));
                (
                    chat.id,
                    ChatMark {
                        chat: chat.clone(),
                        shown,
                        wake,
                    },
                )
            })
            .collect();
        machine.refresh_marks(key, self.started.elapsed().as_millis() as u64, cx);
        cx.notify();
    }

    fn machine(&self, key: &MachineKey) -> Option<&Machine> {
        self.machines.iter().find(|machine| &machine.key == key)
    }

    pub fn machines(&self) -> &[Machine] {
        &self.machines
    }

    /// This computer's session, for changes made to it from another machine's settings.
    pub(crate) fn local(&self) -> &Session {
        &self.local
    }

    /// Follows a machine again at once instead of waiting for the next retry.
    pub(crate) fn reconnect(&mut self, key: &MachineKey, cx: &mut Context<Self>) {
        let Some(index) = self.machines.iter().position(|machine| &machine.key == key) else {
            return;
        };
        let endpoint = self.machines[index].endpoint.clone();
        let (stop, watch) = self.watch(key.clone(), endpoint, cx);
        let machine = &mut self.machines[index];
        machine._stop_watch = stop;
        machine._watch = watch;
        machine.ended = false;
        cx.notify();
    }

    /// Everything that needs you, on every machine; hidden at zero and while unknown.
    pub fn count(&self) -> Option<u32> {
        self.machines
            .iter()
            .filter_map(Machine::badge)
            .reduce(u32::saturating_add)
    }

    /// The last attention feed received from this machine's push watch.
    pub fn feed(&self, key: &MachineKey) -> Option<&AttentionFeed> {
        self.machine(key)?.feed.as_ref()
    }

    pub fn running(&self, key: &MachineKey, chat_id: i64) -> bool {
        self.machine(key)
            .and_then(|machine| machine.is_running(chat_id))
            .unwrap_or(false)
    }

    /// What a bot is running, as its rows say it: the newest chat it works in, one of its own or
    /// a project chat it started, as "Running · <title>", or "Queued · <title>" while that run
    /// waits to start. `None` while nothing of it runs or the machine hasn't said yet.
    pub fn bot_running_line(&self, key: &MachineKey, bot_id: &str) -> Option<String> {
        let machine = self.machine(key)?;
        let running = machine.running.as_ref()?;
        machine
            .marks
            .values()
            .map(|mark| &mark.chat)
            .filter(|chat| {
                running.contains(&chat.id)
                    && (chat.bot_ids.iter().any(|id| id == bot_id)
                        || chat.started_by.as_deref() == Some(bot_id))
            })
            .max_by(|a, b| (&a.updated_at, a.id).cmp(&(&b.updated_at, b.id)))
            .map(|chat| run_line(&crate::sidebar::display_title(&chat.title), chat.queued))
    }

    /// Whether the chat's run is admitted but hasn't started yet, from the machine's chat list.
    pub fn queued(&self, key: &MachineKey, chat_id: i64) -> Option<bool> {
        self.machine(key)
            .and_then(|machine| machine.marks.get(&chat_id))
            .map(|mark| mark.chat.queued)
    }

    /// The bots in this chat, in order; empty when it has none or isn't listed yet.
    pub fn chat_bots(&self, key: &MachineKey, chat_id: i64) -> Vec<String> {
        self.machine(key)
            .and_then(|machine| machine.marks.get(&chat_id))
            .map(|mark| mark.chat.bot_ids.clone())
            .unwrap_or_default()
    }

    /// When the chat's current run started (Unix seconds), from the machine's chat list.
    pub fn running_since(&self, key: &MachineKey, chat_id: i64) -> Option<i64> {
        self.machine(key)
            .and_then(|machine| machine.marks.get(&chat_id))
            .and_then(|mark| mark.chat.running_since)
    }

    pub fn key_for(&self, session: &Session) -> Option<&MachineKey> {
        let endpoint = session.connection.paired_endpoint_id();
        self.machines
            .iter()
            .find(|machine| {
                machine.key == session.machine
                    && if session.machine.is_none() {
                        self.local.same_machine(session)
                    } else {
                        machine.endpoint == endpoint
                    }
            })
            .map(|machine| &machine.key)
    }

    pub fn status(&self, key: &MachineKey, chat_id: i64) -> Option<RowStatus> {
        let machine = self.machine(key)?;
        if let Some(shown) = machine.marks.get(&chat_id).and_then(|mark| mark.shown) {
            return Some(shown.status);
        }
        machine.is_running(chat_id).map(|running| {
            if running {
                RowStatus::Working
            } else {
                RowStatus::Idle
            }
        })
    }

    pub fn bot_status(
        &self,
        key: &MachineKey,
        bot_id: &str,
        chat_id: Option<i64>,
    ) -> (Option<RowStatus>, bool) {
        let Some(machine) = self.machine(key) else {
            return (None, false);
        };
        let chat_status = chat_id.and_then(|chat| self.status(key, chat));
        let mut facts = StatusFacts::default();
        if let Some(feed) = &machine.feed {
            for row in feed.rows.iter().filter(|row| {
                !row.seen
                    && (row.bot_id.as_deref() == Some(bot_id)
                        || chat_id.is_some() && row.chat_id == chat_id)
            }) {
                facts.bot_ask |= matches!(row.kind, AttentionKind::BotAsk { .. });
                facts.question |= matches!(row.kind, AttentionKind::Question { .. });
            }
        }
        let waiting = row_status(&facts);
        let status = if waiting == RowStatus::Idle {
            chat_status
        } else {
            Some(waiting)
        };
        (
            status,
            bot_attention(
                machine.feed.as_ref(),
                machine.changes.as_deref().unwrap_or_default(),
                bot_id,
                status.unwrap_or(RowStatus::Idle),
            ),
        )
    }

    pub fn offline(&self, key: &MachineKey) -> bool {
        self.machine(key)
            .is_some_and(|machine| machine.online == Some(false))
    }
}

/// Run the stream and its independent reads together. Cancellation drops their I/O,
/// but the inbox still owns its displayed notifications until cleanup finishes.
async fn follow(
    connect: Connect,
    key: MachineKey,
    local_runtime: String,
    sender: mpsc::Sender<Push>,
    chats: mpsc::Sender<()>,
    mut stopped: oneshot::Receiver<()>,
) {
    let (notifications, notification_wake) = watch::channel(());
    let (attention, attention_wake) = watch::channel(());
    let (runs, run_wake) = watch::channel(());
    let (online, reachability) = watch::channel(false);
    let mut inbox = notifications::Inbox::default();
    let ended = tokio::select! {
        _ = &mut stopped => false,
        _ = follow_events(&connect, &sender, online, notifications, attention, runs, chats) => true,
        _ = async {
            tokio::join!(
                read_on_change(attention_wake.clone(), (&connect, &sender), read_feed),
                read_on_change(attention_wake, (&connect, &sender), read_changes),
                read_on_change(notification_wake, (&connect, &mut inbox), read_notifications),
                read_running(&connect, &sender, run_wake, reachability.clone()),
                verify_worker_runtime(&connect, key, local_runtime, &sender, reachability),
            );
        } => true,
    };
    if ended {
        let _ = sender.send(Push::Ended).await;
    }
    inbox.close_all().await;
}

async fn follow_events(
    connect: &Connect,
    sender: &mpsc::Sender<Push>,
    online: watch::Sender<bool>,
    notifications: watch::Sender<()>,
    attention: watch::Sender<()>,
    runs: watch::Sender<()>,
    chats: mpsc::Sender<()>,
) -> Result<(), mpsc::error::SendError<Push>> {
    let mut events = subscribe(|| connect(), tokio_sleeper());
    let mut was_online = None;
    while let Some(update) = events.next().await {
        match update {
            Update::Event(event) => {
                if was_online != Some(true) {
                    sender.send(Push::Online(true)).await?;
                    let _ = online.send(true);
                    was_online = Some(true);
                }
                match event {
                    AppEvent::DataChanged {
                        domain: ChangeDomain::All,
                    } => {
                        let _ = notifications.send(());
                        let _ = attention.send(());
                        let _ = runs.send(());
                        let _ = chats.try_send(());
                        sender.send(Push::Workers(None)).await?;
                        sender.send(Push::SavedFiles).await?;
                    }
                    AppEvent::DataChanged {
                        domain: ChangeDomain::SavedFiles,
                    } => {
                        sender.send(Push::SavedFiles).await?;
                    }
                    AppEvent::DataChanged {
                        domain: ChangeDomain::Notifications,
                    } => {
                        let _ = notifications.send(());
                        let _ = attention.send(());
                    }
                    AppEvent::DataChanged {
                        domain: ChangeDomain::Accounts,
                    } => {
                        let _ = notifications.send(());
                    }
                    AppEvent::DataChanged {
                        domain: ChangeDomain::Sidebar,
                    } => {
                        let _ = attention.send(());
                        sender.send(Push::Lists).await?;
                    }
                    AppEvent::AttentionChanged { .. } => {
                        let _ = attention.send(());
                    }
                    AppEvent::WorkersChanged { chat_id } => {
                        sender.send(Push::Workers(Some(chat_id))).await?;
                    }
                    AppEvent::RunChanged {
                        chat_id,
                        run_id,
                        status,
                        ..
                    } => {
                        if !matches!(
                            status,
                            RunLifecycleState::Queued
                                | RunLifecycleState::Running
                                | RunLifecycleState::Cancelling
                        ) {
                            sender.send(Push::InactiveRun { chat_id, run_id }).await?;
                        }
                        let _ = runs.send(());
                        sender.send(Push::Work).await?;
                        // The active snapshot may miss short-lived runs entirely.
                        let _ = chats.try_send(());
                    }
                    AppEvent::RunSettled { .. } => {
                        sender.send(Push::Work).await?;
                        let _ = runs.send(());
                        let _ = chats.try_send(());
                        let _ = attention.send(());
                    }
                    AppEvent::DataChanged { .. } | AppEvent::Heartbeat => {}
                }
            }
            Update::Reconnecting { .. } => {
                if was_online != Some(false) {
                    let _ = online.send(false);
                    sender.send(Push::Online(false)).await?;
                    was_online = Some(false);
                }
            }
            Update::Ended(_) => break,
        }
    }
    Ok(())
}

type LiveRead<'a> = BoxFuture<'a, Result<(), ClientError>>;
type PushReader<'a> = (&'a Connect, &'a mpsc::Sender<Push>);

fn read_feed<'a>(state: &'a mut PushReader<'_>) -> LiveRead<'a> {
    Box::pin(async move {
        let (connect, sender) = *state;
        let feed = match connect() {
            Ok(connection) => connection.attention().await,
            Err(error) => Err(error),
        };
        match feed {
            Ok(feed) => {
                let _ = sender.send(Push::Feed(feed)).await;
                Ok(())
            }
            Err(error) => {
                let _ = sender.send(Push::FeedUnavailable).await;
                Err(error)
            }
        }
    })
}

fn read_changes<'a>(state: &'a mut PushReader<'_>) -> LiveRead<'a> {
    Box::pin(async move {
        let (connect, sender) = *state;
        let changes = connect()?.bot_changes().await?;
        let _ = sender.send(Push::Changes(changes)).await;
        Ok(())
    })
}

fn read_notifications<'a>(state: &'a mut (&Connect, &mut notifications::Inbox)) -> LiveRead<'a> {
    Box::pin(async move {
        let connection = (state.0)()?;
        state.1.changed(&connection).await
    })
}

/// Retry pending work only; a healthy, quiet stream does not poll.
async fn read_on_change<S>(
    mut wake: watch::Receiver<()>,
    mut state: S,
    mut read: impl for<'a> FnMut(&'a mut S) -> LiveRead<'a>,
) {
    while wake.changed().await.is_ok() {
        let mut delay = Duration::from_secs(1);
        loop {
            match read(&mut state).await {
                Ok(()) => break,
                Err(error) if error.definitely_rejected() => break,
                Err(_) => {
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(30));
                }
            }
        }
    }
}

async fn read_running(
    connect: &Connect,
    sender: &mpsc::Sender<Push>,
    wake: watch::Receiver<()>,
    online: watch::Receiver<bool>,
) {
    read_on_change(wake, (connect, sender, online), read_running_once).await;
}

type RunningReader<'a> = (&'a Connect, &'a mpsc::Sender<Push>, watch::Receiver<bool>);

fn read_running_once<'a>(state: &'a mut RunningReader<'_>) -> LiveRead<'a> {
    Box::pin(async move {
        let (connect, sender, online) = state;
        if !*online.borrow_and_update() {
            return Ok(());
        }
        tokio::select! {
            biased;
            _ = online.changed() => Ok(()),
            result = async {
                // A failed read says nothing about the last working snapshot.
                let chats = connect()?.active_run_chats().await?;
                let _ = sender.send(Push::Running(chats)).await;
                Ok(())
            } => result,
        }
    })
}

/// The profile key selects a watch; only authenticated status names the runtime.
async fn verify_worker_runtime(
    connect: &Connect,
    key: MachineKey,
    local_runtime: String,
    sender: &mpsc::Sender<Push>,
    mut online: watch::Receiver<bool>,
) {
    loop {
        let connected = *online.borrow_and_update();
        if connected {
            tokio::select! {
                biased;
                changed = online.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    continue;
                }
                _ = async {
                    loop {
                        let runtime = match &key {
                            Some(_) => match connect() {
                                Ok(connection) => connection.auth_status().await.ok()
                                    .filter(|status| status.authenticated)
                                    .map(|status| status.runtime_id),
                                Err(_) => None,
                            },
                            None => Some(local_runtime.clone()),
                        };
                        if let Some(runtime) = runtime {
                            let _ = sender.send(Push::Runtime(runtime)).await;
                            return;
                        }
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                } => {}
            }
        }
        if online.changed().await.is_err() {
            return;
        }
    }
}

/// A working chat as a bot's line names it: "Running · <title>", "Queued · <title>" while its run
/// waits to start.
pub fn run_line(title: &str, queued: bool) -> String {
    let state = if queued { "Queued" } else { "Running" };
    format!("{state} · {title}")
}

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
    fn sidebar_status_prefers_working_and_clears_when_seen() {
        let chat = StoredChatSummary {
            started_by: None,
            running_since: None,
            queued: false,
            unread: 0,
            order: None,
            id: 1,
            title: String::new(),
            updated_at: String::new(),
            seen_through: Some(1),
            last_message_id: Some(2),
            project_id: None,
            bot_ids: Vec::new(),
            limited: false,
            resets_at: None,
            stop: None,
        };
        let mut feed = AttentionFeed {
            rows: vec![row(1, failed(), false)],
            count: 1,
        };
        let raw = |chat: &StoredChatSummary, feed: &AttentionFeed, running| {
            row_status(
                &attention_by_chat(feed)
                    .get(&chat.id)
                    .copied()
                    .unwrap_or_default()
                    .with_chat(chat, running),
            )
        };
        let working = settle(None, raw(&chat, &feed, true), 0);
        assert_eq!(working.status, RowStatus::Working);
        let failed = raw(&chat, &feed, false);
        let pending = settle(Some(working), failed, 1);
        assert_eq!(
            settle(Some(pending), failed, 5000).status,
            RowStatus::Working
        );
        assert_eq!(
            settle(Some(pending), failed, 5001).status,
            RowStatus::Failed
        );
        feed.rows[0].seen = true;
        assert_eq!(raw(&chat, &feed, false), RowStatus::Done);
        let chat = StoredChatSummary {
            started_by: None,
            running_since: None,
            queued: false,
            seen_through: chat.last_message_id,
            ..chat
        };
        assert_eq!(raw(&chat, &feed, false), RowStatus::Idle);
    }

    #[test]
    fn a_bot_needs_you_for_its_chat_or_its_dashboard_rows_unless_it_is_working() {
        let mut waiting = row(1, failed(), false);
        waiting.chat_id = Some(9);
        waiting.bot_id = Some("juno".into());
        let feed = AttentionFeed {
            rows: vec![row(1, failed(), false), waiting],
            count: 2,
        };
        // Its newest chat failed unseen.
        assert!(bot_attention(Some(&feed), &[], "kanto", RowStatus::Failed));
        // A dashboard row about it, while it is idle; not while it works.
        assert!(bot_attention(Some(&feed), &[], "juno", RowStatus::Idle));
        assert!(!bot_attention(Some(&feed), &[], "juno", RowStatus::Working));
        assert!(!bot_attention(Some(&feed), &[], "quill", RowStatus::Idle));
        assert!(!bot_attention(None, &[], "juno", RowStatus::Idle));
    }

    #[test]
    fn sidebar_count_adds_only_unlisted_bot_copies_and_hides_at_zero() {
        let feed = AttentionFeed {
            rows: Vec::new(),
            count: 2,
        };
        assert_eq!(badge(Some(&feed)), Some(2));
        assert_eq!(badge(None), None);
        let empty = AttentionFeed {
            rows: Vec::new(),
            count: 0,
        };
        assert_eq!(badge(Some(&empty)), None);
    }

    #[test]
    fn sidebar_machine_row_names_an_unnamed_machine() {
        assert_eq!(machine_label("  "), "This machine");
        assert_eq!(machine_label("workshop"), "workshop");
    }
}
