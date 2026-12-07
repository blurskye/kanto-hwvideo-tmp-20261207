//! Turns "something that may need you changed" into what devices and hooks act on.
//! Writers touch a person when a question, run, connector, schedule, secret or quota
//! changes. The watcher reads that person's feed once per burst, tells their devices if
//! the list or its count changed, and runs the person's Needs you hooks once for each
//! row that is new. It waits for touches and known deadlines; it never polls.
//!
//! Rows already there when the machine starts are the baseline, not news.
use super::{project, wake_at, Outside};
use crate::{
    hooks,
    identity::Principal,
    resources::{OwnedWork, RuntimeResources},
    storage::db::{queries::attention as queries, Database},
};
use kanto_contracts::{
    attention::{AttentionFeed, AttentionKind, AttentionRow},
    events::AppEvent,
    hooks::NeedsYouPayload,
};
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::Arc,
    time::Duration,
};
use time::OffsetDateTime;

/// A burst of changes is read once, after it settles.
const BURST: Duration = Duration::from_millis(200);
const RETRY_SECONDS: i64 = 5;
const TITLE_CHARS: usize = 120;
const HOOK_QUEUE_LIMIT: usize = 256;

/// Reads the facts only the API layer can reach: the live connectors and secret custody.
pub type OutsideSource =
    Arc<dyn Fn(Principal, i64) -> Pin<Box<dyn Future<Output = Outside> + Send>> + Send + Sync>;

pub struct Watcher {
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Watcher {
    pub fn start(resources: &RuntimeResources, outside: OutsideSource) -> Self {
        let resources = resources.clone();
        let lifecycle = resources.handles.lifecycle.clone();
        let needs_you = if resources.hook_installation.is_some() {
            let (sender, mut receiver) =
                tokio::sync::mpsc::channel::<(Principal, NeedsYouPayload)>(HOOK_QUEUE_LIMIT);
            let hook_resources = resources.clone();
            let stop = lifecycle.clone();
            lifecycle
                .spawn(OwnedWork::Effect, None, async move {
                    loop {
                        let next = tokio::select! {
                            biased;
                            () = stop.wait_for_stop() => return,
                            next = receiver.recv() => next,
                        };
                        let Some((principal, payload)) = next else {
                            return;
                        };
                        if let Err(error) =
                            hooks::needs_you(&hook_resources, &principal, payload).await
                        {
                            tracing::warn!(%error, "A Needs you hook did not run");
                        }
                    }
                })
                .map(|_| sender)
        } else {
            None
        };
        let task = lifecycle.spawn(OwnedWork::Effect, None, async move {
            let mut watch = Watch {
                resources,
                outside,
                machine: machine_name(),
                people: HashMap::new(),
                needs_you,
                pending_needs_you: VecDeque::new(),
            };
            watch.run().await;
        });
        Self { task }
    }

    pub async fn stop(mut self, bound: Duration) -> bool {
        let Some(mut task) = self.task.take() else {
            return true;
        };
        match tokio::time::timeout(bound, &mut task).await {
            Ok(result) => result.is_ok(),
            Err(_) => {
                task.abort();
                let _ = task.await;
                false
            }
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[derive(Default)]
struct Person {
    feed: Option<AttentionFeed>,
    next: Option<i64>,
    sign_ins: BTreeSet<String>,
}

struct Watch {
    resources: RuntimeResources,
    outside: OutsideSource,
    machine: String,
    people: HashMap<String, Person>,
    needs_you: Option<tokio::sync::mpsc::Sender<(Principal, NeedsYouPayload)>>,
    // Only unsent rows that still need attention; never a history of events.
    pending_needs_you: VecDeque<(Principal, NeedsYouPayload)>,
}

impl Watch {
    async fn run(&mut self) {
        let database = self.resources.store.database.clone();
        let lifecycle = self.resources.handles.lifecycle.clone();
        // Take the baseline first: a row that exists now is not new later.
        match queries::administrators(&database).await {
            Ok(admins) => {
                for admin in admins {
                    self.observe(&database, &admin).await;
                }
            }
            Err(error) => tracing::warn!(%error, "The attention baseline could not be read"),
        }
        loop {
            let next = self.people.values().filter_map(|person| person.next).min();
            let mut touched = tokio::select! {
                touched = database.signals().touched() => {
                    tokio::select! {
                        () = tokio::time::sleep(BURST) => {},
                        () = lifecycle.wait_for_stop() => return,
                    }
                    touched
                },
                () = wait_until(next) => BTreeSet::new(),
                () = lifecycle.wait_for_stop() => return,
                () = self.send_next_hook(), if !self.pending_needs_you.is_empty() => continue,
            };
            touched.extend(database.signals().take_touched());
            let now = unix_now();
            touched.extend(
                self.people
                    .iter()
                    .filter(|(_, person)| person.next.is_some_and(|at| at <= now))
                    .map(|(id, _)| id.clone()),
            );
            for person in touched {
                if lifecycle.is_stopping() {
                    return;
                }
                self.observe(&database, &person).await;
            }
        }
    }

    async fn send_next_hook(&mut self) {
        let Some(sender) = &self.needs_you else {
            return;
        };
        match sender.reserve().await {
            Ok(permit) => {
                if let Some(next) = self.pending_needs_you.pop_front() {
                    permit.send(next);
                }
            }
            Err(_) => {
                tracing::warn!("Needs you hook worker stopped");
                self.pending_needs_you.clear();
            }
        }
    }

    async fn observe(&mut self, database: &Database, person: &str) {
        let role = match crate::storage::db::queries::identity::role(database, person).await {
            Ok(Some(role)) => role,
            Ok(None) => {
                self.people.remove(person);
                self.pending_needs_you
                    .retain(|(owner, _)| owner.user_id() != person);
                return;
            }
            Err(error) => {
                tracing::warn!(%error, "The attention principal could not be read");
                self.people.entry(person.to_owned()).or_default().next =
                    Some(unix_now() + RETRY_SECONDS);
                return;
            }
        };
        let principal = Principal::verified(person.to_owned(), role);
        let now = unix_now();
        let outside = (self.outside)(principal.clone(), now).await;
        let state = self.people.entry(person.to_owned()).or_default();
        let (current, next) = match project(database, &principal, &outside, now).await {
            Ok(current) => current,
            Err(error) => {
                tracing::warn!(%error, "The attention list could not be read");
                state.next = Some(unix_now() + RETRY_SECONDS);
                return;
            }
        };
        state.next = next;
        let before = state.feed.replace(current);
        // A person met for the first time is a baseline too.
        let Some(before) = before else { return };
        let current = state
            .feed
            .as_ref()
            .expect("the current feed was just stored");
        let old_ids: BTreeSet<_> = before
            .rows
            .iter()
            .map(|row| row.event_id.as_str())
            .collect();
        let sign_ins: BTreeSet<_> = current
            .rows
            .iter()
            .filter(|row| matches!(row.kind, AttentionKind::AccountSignIn { .. }))
            .map(|row| row.event_id.as_str())
            .collect();

        if before != *current {
            database.signals().publish(
                person,
                AppEvent::AttentionChanged {
                    count: current.count,
                },
            );
            if old_ids
                .iter()
                .any(|event| event.starts_with("account:") && !sign_ins.contains(event))
            {
                database.signals().publish(
                    person,
                    AppEvent::DataChanged {
                        domain: kanto_contracts::events::ChangeDomain::Notifications,
                    },
                );
            }
        }

        state
            .sign_ins
            .retain(|event| sign_ins.contains(event.as_str()));
        state.sign_ins.extend(
            sign_ins
                .into_iter()
                .filter(|event| !old_ids.contains(event))
                .map(str::to_owned),
        );
        match announce_sign_ins(database, person, &state.sign_ins).await {
            Ok(()) => state.sign_ins.clear(),
            Err(error) => {
                tracing::warn!(%error, "Sign-in notifications were not published");
                wake_at(&mut state.next, unix_now() + RETRY_SECONDS, now);
            }
        }
        if self
            .needs_you
            .as_ref()
            .is_some_and(|sender| !sender.is_closed())
        {
            // A full channel is not delivery. Keep at most one unsent entry per
            // unseen feed row and let the hook capture deduplicate reappearances.
            let unseen: BTreeSet<_> = current
                .rows
                .iter()
                .filter(|row| !row.seen)
                .map(|row| row.event_id.as_str())
                .collect();
            self.pending_needs_you.retain(|(owner, pending)| {
                owner.user_id() != person || unseen.contains(pending.event_id.as_str())
            });
            self.pending_needs_you.extend(
                current
                    .rows
                    .iter()
                    .filter(|row| !row.seen && !old_ids.contains(row.event_id.as_str()))
                    .map(|row| (principal.clone(), payload(row, &self.machine))),
            );
        }
    }
}

fn unix_now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

async fn wait_until(next: Option<i64>) {
    if let Some(at) = next {
        let now = OffsetDateTime::now_utc();
        let seconds = at.saturating_sub(now.unix_timestamp());
        if seconds > 0 {
            let delay = Duration::from_secs(seconds as u64)
                .saturating_sub(Duration::from_nanos(u64::from(now.nanosecond())));
            tokio::time::sleep(delay).await;
        }
    } else {
        std::future::pending::<()>().await;
    }
}

// Sign-in has no run writer. Never replay the baseline.
async fn announce_sign_ins(
    database: &Database,
    person: &str,
    pending: &BTreeSet<String>,
) -> anyhow::Result<()> {
    use crate::storage::db::queries::device_notifications;
    use kanto_contracts::device_preferences::NotificationKind;
    if pending.is_empty() {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    for event_id in pending {
        device_notifications::enqueue_for_run(
            &mut tx,
            person,
            event_id,
            NotificationKind::SignIn,
            None,
        )
        .await?;
    }
    tx.commit().await
}

/// What a Needs you hook is told. It names the thing; it never carries a
/// credential value, an answer or a message.
fn payload(row: &AttentionRow, machine: &str) -> NeedsYouPayload {
    NeedsYouPayload {
        kind: row.kind.name().to_owned(),
        title: title(&row.kind),
        bot: row.bot_id.clone(),
        project: row.project_id.clone(),
        machine: machine.to_owned(),
        chat_id: row.chat_id,
        event_id: row.event_id.clone(),
    }
}

fn title(kind: &AttentionKind) -> String {
    let text = match kind {
        AttentionKind::BotAsk {
            bot_name, action, ..
        } => format!("{bot_name} wants to {action}"),
        AttentionKind::Question { .. } => "Asks for your answer".to_owned(),
        AttentionKind::FailedRun { title, .. } => format!("Run failed: {title}"),
        AttentionKind::Changes { scan_fault, .. } => {
            scan_fault.clone().unwrap_or_else(|| "Changes".to_owned())
        }
        AttentionKind::ConnectorDown { .. } => "A connector is down".to_owned(),
        AttentionKind::ScheduleConfirm { title, .. } => format!("Approval needed: {title}"),
        AttentionKind::ScheduleBlocked { title, .. } => format!("Schedule can't run: {title}"),
        AttentionKind::BrowserTakeover { .. } => "Browser takeover requested".into(),
        AttentionKind::SecretExpiring { name, .. } => format!("Secret needs attention: {name}"),
        AttentionKind::AccountSignIn { label, .. } => format!("Sign in to {label}"),
        AttentionKind::QuotaLow { window, .. } => format!("Quota nearly used: {window}"),
        AttentionKind::ResetExpiring { .. } => "A reset is about to expire".to_owned(),
    };
    text.chars().take(TITLE_CHARS).collect()
}

fn machine_name() -> String {
    let named = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());
    named.unwrap_or_else(|| "this machine".to_owned())
}

#[cfg(test)]
mod tests;
