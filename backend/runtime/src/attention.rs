//! What needs the owner right now, across runs, bots, schedules, secrets and
//! accounts. Every row is derived from facts other domains already keep; the only
//! state owned here is which events a person has seen. A client reads the feed when
//! the machine pushes `AttentionChanged`, and `watch` is what pushes it.
//!
//! Connector status and secret custody sit behind objects only the API layer holds,
//! so it passes those views in. Nothing here reads or returns a credential value.
use crate::{
    identity::Principal,
    providers::usage_reporting::UsageReporting,
    schedules,
    storage::db::{
        queries::{
            attention as queries,
            providers::usage_reporting as quota_queries,
            runs::{bot_asks, questions as question_queries},
        },
        Database,
    },
};
use kanto_contracts::{
    attention::*,
    connectors::{ConnectorStatus, ConnectorView},
    providers::{
        quota::{SubjectSnapshot, Window},
        usage::reporting::AccountUsage,
    },
    schedules::{ScheduleOutcome, ScheduleView},
    secrets::{SecretState, SecretView},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const DAY: i64 = 86_400;
/// How long a failed run or a blocked occurrence stays news.
const RECENT: i64 = 7 * DAY;
/// A credential this close to its end is worth a row.
const SECRET_WARNING: i64 = 7 * DAY;
/// A reset benefit this close to its end is worth a row.
pub(crate) const RESET_WARNING: i64 = 2 * DAY;
/// A quota window at or above this share used is nearly gone.
const QUOTA_LOW_PERCENT: f64 = 90.0;
const BOT_ASK_LIMIT: i64 = 100;
const FAILED_LIMIT: i64 = 50;
const ACCOUNT_LIMIT: i64 = 100;

/// Facts only the API layer can reach: the live connector daemon and secret custody.
#[derive(Default)]
pub struct Outside {
    pub connectors: Vec<ConnectorView>,
    pub secrets: Vec<SecretView>,
    pub browser_takeovers: Vec<AttentionRow>,
}

/// The event ID does not name a current dismissible row.
#[derive(Debug)]
pub struct NotAnEvent;
impl std::fmt::Display for NotAnEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("That is not something that needs you.")
    }
}
impl std::error::Error for NotAnEvent {}

pub async fn feed(
    database: &Database,
    principal: &Principal,
    outside: Outside,
    now: i64,
) -> anyhow::Result<AttentionFeed> {
    let (feed, _) = project(database, principal, &outside, now).await?;
    Ok(feed)
}

// Keep the full list for watcher comparisons and hooks; only the public feed is capped.
async fn project(
    database: &Database,
    principal: &Principal,
    outside: &Outside,
    now: i64,
) -> anyhow::Result<(AttentionFeed, Option<i64>)> {
    let user = principal.user_id();
    let mut rows = outside.browser_takeovers.clone();
    let mut next = match queries::prune_seen(database, user, now, RECENT).await {
        Ok(next) => next,
        Err(error) => {
            tracing::warn!(%error, "Expired attention marks could not be pruned");
            None
        }
    };
    for waiting in
        question_queries::pending_for_principal(database, user, PENDING_QUESTION_LIMIT as i64)
            .await?
    {
        rows.push(question_row(waiting));
    }
    for waiting in bot_asks::pending_for_principal(database, user, BOT_ASK_LIMIT).await? {
        let ask = waiting.ask;
        rows.push(AttentionRow {
            bot_id: Some(ask.bot_id),
            project_id: waiting.project_id,
            chat_id: Some(ask.chat_id),
            ..row(
                format!("bot-ask:{}", ask.id),
                AttentionKind::BotAsk {
                    ask_id: ask.id,
                    run_id: ask.run_id,
                    bot_name: waiting.bot_name,
                    action: ask.action,
                    command: ask.command,
                    command_truncated: ask.command_truncated,
                    scope: ask.scope,
                },
                ask.created_at,
            )
        });
    }
    for row in failed_rows(database, user, now).await? {
        wake_at(&mut next, row.since.saturating_add(RECENT + 1), now);
        rows.push(row);
    }
    match change_rows(database, principal).await {
        Ok(changes) => rows.extend(changes),
        Err(error) => tracing::warn!(%error, "Copy reviews were left out of the attention feed"),
    }
    rows.extend(outside.connectors.iter().filter_map(connector_row));
    for secret in &outside.secrets {
        if let Some(at) = secret.definition.expires_at.filter(|_| {
            matches!(
                secret.state,
                SecretState::Configured | SecretState::Unavailable
            )
        }) {
            if secret.state == SecretState::Configured {
                wake_at(&mut next, at.saturating_sub(SECRET_WARNING), now);
            }
            wake_at(&mut next, at, now);
        }
        rows.extend(secret_row(secret, now));
    }
    if principal.is_admin() {
        for row in schedule_rows(database, principal, now).await {
            if row.since > 0 {
                wake_at(&mut next, row.since.saturating_add(RECENT + 1), now);
            }
            rows.push(row);
        }
        for (id, provider, label, since) in
            queries::unclaimed_accounts(database, ACCOUNT_LIMIT).await?
        {
            rows.push(account_row(id, provider, label, since));
        }
        match UsageReporting::new(database.clone()).accounts(user).await {
            Ok(accounts) => {
                for account in &accounts {
                    rows.extend(quota_rows(account, now, &mut next));
                }
            }
            // A broken quota record must not hide an approval that waits.
            Err(error) => tracing::warn!(%error, "Quota rows were left out of the attention feed"),
        }
    }
    Ok((finish(database, user, rows).await?, next))
}

fn wake_at(next: &mut Option<i64>, at: i64, now: i64) {
    if at > now && next.is_none_or(|earlier| at < earlier) {
        *next = Some(at);
    }
}

/// Marks an event seen for every device of this principal.
pub async fn dismiss(
    caller: &crate::identity::caller::AuthenticatedCaller,
    event_id: &str,
    now: i64,
) -> anyhow::Result<()> {
    anyhow::ensure!(valid_event_id(event_id), NotAnEvent);
    let principal = caller.principal();
    let database = &caller.resources().store.database;
    let user = principal.user_id();
    if queries::seen_among(database, user, &[event_id.to_owned()])
        .await?
        .contains(event_id)
    {
        return caller.verify().await;
    }
    let (kind, id) = event_id.split_once(':').ok_or(NotAnEvent)?;
    let reset_account = if kind == "reset" && principal.is_admin() {
        UsageReporting::new(database.clone())
            .accounts(user)
            .await?
            .iter()
            .find_map(|account| {
                quota_rows(account, now, &mut None)
                    .into_iter()
                    .find_map(|row| match row.kind {
                        AttentionKind::ResetExpiring { account_id, .. }
                            if row.event_id == event_id =>
                        {
                            Some(account_id)
                        }
                        _ => None,
                    })
            })
    } else {
        None
    };
    let copy_review = kind == "changes"
        && change_rows(database, principal)
            .await?
            .iter()
            .any(|row| row.event_id == event_id);

    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    if queries::seen_in(&mut tx, user, event_id).await? {
        return tx.commit().await;
    }
    let still_current = match kind {
        "run-failed" => queries::failed_root_is_current(&mut tx, user, now - RECENT, id).await?,
        "reset" => {
            if let Some(account) = reset_account {
                match quota_queries::enabled_quota_in(&mut tx, user, &account).await? {
                    Some(snapshot) => {
                        crate::providers::usage_reporting::validate_quota(&snapshot)?;
                        snapshot_rows(&account, &snapshot, now, &mut None)
                            .iter()
                            .any(|row| row.event_id == event_id && row.kind.informational())
                    }
                    None => false,
                }
            } else {
                false
            }
        }
        "changes" => copy_review,
        _ => false,
    };
    anyhow::ensure!(still_current, NotAnEvent);
    anyhow::ensure!(
        queries::mark_seen(&mut tx, user, event_id, now).await?,
        NotAnEvent
    );
    tx.touch(user);
    tx.commit().await
}

async fn finish(
    database: &Database,
    user: &str,
    mut rows: Vec<AttentionRow>,
) -> anyhow::Result<AttentionFeed> {
    let mut known = BTreeSet::new();
    rows.retain(|row| known.insert(row.event_id.clone()));
    let events: Vec<String> = known.into_iter().collect();
    let seen = queries::seen_among(database, user, &events).await?;
    for row in &mut rows {
        row.seen = !row.kind.is_request() && seen.contains(&row.event_id);
    }
    rows.retain(|row| !(row.seen && row.kind.informational()));
    rows.sort_by(|a, b| a.order_key().cmp(&b.order_key()));
    let count = u32::try_from(rows.iter().filter(|row| row.kind.needs_you()).count())?;
    Ok(AttentionFeed { count, rows })
}

/// Page the prioritized feed by both row count and encoded size.
pub fn page(feed: AttentionFeed, after: Option<&AttentionCursor>) -> anyhow::Result<AttentionPage> {
    let mut rows = Vec::new();
    let mut next_after = None;
    let mut remaining = MAX_ATTENTION_PAGE_BYTES - 4096;
    for row in feed
        .rows
        .into_iter()
        .skip_while(|row| after.is_some_and(|after| row.order_key() <= after.order_key()))
    {
        let bytes = serde_json::to_vec(&row)?.len() + 1;
        if rows.len() == MAX_ROWS || bytes > remaining {
            anyhow::ensure!(!rows.is_empty(), "Attention row exceeds page size.");
            next_after = rows.last().map(AttentionRow::cursor);
            break;
        }
        remaining -= bytes;
        rows.push(row);
    }
    Ok(AttentionPage {
        feed: AttentionFeed {
            count: feed.count,
            rows,
        },
        next_after,
    })
}

#[cfg(test)]
fn bound_feed(feed: AttentionFeed) -> anyhow::Result<AttentionFeed> {
    Ok(page(feed, None)?.feed)
}

fn row(event_id: String, kind: AttentionKind, since: i64) -> AttentionRow {
    AttentionRow {
        event_id,
        kind,
        bot_id: None,
        project_id: None,
        chat_id: None,
        since,
        seen: false,
    }
}

fn question_row(waiting: question_queries::Waiting) -> AttentionRow {
    let question = waiting.question;
    let kind = AttentionKind::Question {
        question: question.clone(),
    };
    AttentionRow {
        bot_id: waiting.bot_id,
        project_id: waiting.project_id,
        chat_id: Some(question.chat_id),
        ..row(
            format!("question:{}", question.id),
            kind,
            question.created_at,
        )
    }
}

async fn failed_rows(
    database: &Database,
    user: &str,
    now: i64,
) -> anyhow::Result<Vec<AttentionRow>> {
    let runs = queries::failed_roots(database, user, now - RECENT, FAILED_LIMIT).await?;
    let scrubber = if runs.is_empty() {
        None
    } else {
        crate::runs::failure::scrubber(database).await
    };
    Ok(runs
        .into_iter()
        .map(|run| failed_row(run, scrubber.as_ref()))
        .collect())
}

fn failed_row(
    run: queries::FailedRun,
    scrubber: Option<&crate::credentials::scrub::Scrubber>,
) -> AttentionRow {
    let message = crate::runs::failure::reason(scrubber, run.message.as_deref());
    AttentionRow {
        bot_id: run.bot_id,
        project_id: run.project_id,
        chat_id: Some(run.chat_id),
        ..row(
            format!("run-failed:{}", run.run_id),
            AttentionKind::FailedRun {
                run_id: run.run_id,
                title: run.title,
                message,
                settled_at: run.settled_at,
            },
            run.settled_at,
        )
    }
}

async fn change_rows(
    database: &Database,
    principal: &Principal,
) -> anyhow::Result<Vec<AttentionRow>> {
    let mut rows = Vec::new();
    let changes = crate::bots::changes::list_with_revision(database, principal, None).await?;
    for (change, revision) in changes {
        let target = kanto_contracts::bots::BotChangeTarget {
            bot_id: change.bot_id.clone(),
            project_id: change.project_id.clone(),
        };
        rows.push(AttentionRow {
            bot_id: Some(change.bot_id),
            project_id: Some(change.project_id),
            chat_id: change.chat_id,
            ..row(
                format!("changes:{revision}"),
                AttentionKind::Changes {
                    target,
                    revision,
                    scan_fault: change.scan_fault,
                    files: change.files,
                    added: change.added,
                    removed: change.removed,

                    branch: change.branch,
                },
                change.updated_at,
            )
        });
    }
    Ok(rows)
}

fn connector_is_down(status: ConnectorStatus) -> bool {
    matches!(
        status,
        ConnectorStatus::ReconnectRequired | ConnectorStatus::Disconnected
    )
}

fn connector_row(view: &ConnectorView) -> Option<AttentionRow> {
    let id = &view.definition.id;
    if view.binding.connection_id.as_ref() != Some(id) || !connector_is_down(view.status) {
        return None;
    }
    Some(AttentionRow {
        bot_id: Some(view.definition.draft.bot_id.clone()),
        ..row(
            format!("connector:{id}"),
            AttentionKind::ConnectorDown {
                connection_id: id.clone(),
                status: view.status,
                explanation: view.explanation.clone(),
            },
            view.last_activity_at.unwrap_or(0),
        )
    })
}

async fn schedule_rows(database: &Database, principal: &Principal, now: i64) -> Vec<AttentionRow> {
    let mut rows = Vec::new();
    match crate::storage::db::queries::schedules::pending_attention(database, principal.user_id())
        .await
    {
        Ok(pending) => {
            rows.extend(pending.into_iter().map(
                |(
                    schedule_id,
                    revision,
                    occurrence_id,
                    since,
                    title,
                    bot_id,
                    project_id,
                    chat_id,
                )| {
                    AttentionRow {
                        bot_id,
                        project_id,
                        chat_id,
                        ..row(
                            format!("schedule-confirm:{occurrence_id}"),
                            AttentionKind::ScheduleConfirm {
                                schedule_id,
                                revision,
                                occurrence_id,
                                title,
                            },
                            since,
                        )
                    }
                },
            ));
        }
        Err(error) => tracing::warn!(%error, "Pending schedule decisions could not be read"),
    }
    let mut after = None;
    loop {
        let page = match schedules::attention_candidates(database, principal, after).await {
            Ok(page) => page,
            Err(error) => {
                tracing::warn!(%error, "The remaining schedules could not be read for attention");
                break;
            }
        };
        for view in &page.schedules {
            rows.extend(schedule_row(view, now));
        }
        after = page.next_after;
        if after.is_none() {
            break;
        }
    }
    rows
}

fn schedule_row(view: &ScheduleView, now: i64) -> Option<AttentionRow> {
    let definition = &view.definition;
    let title = definition.name.clone();
    let last = view.last.as_ref();
    let (event_id, kind, since) = match last {
        // A paused schedule is the owner's choice; its saved problems wait for resume.
        _ if !definition.paused
            && (view.support_reason.is_some()
                || last.is_some_and(|l| {
                    matches!(
                        l.outcome,
                        Some(ScheduleOutcome::Blocked | ScheduleOutcome::Failed)
                    ) && l.work.is_none()
                        && l.observed_at >= now - RECENT
                })) =>
        {
            let blocked = last.filter(|l| {
                l.work.is_none()
                    && matches!(
                        l.outcome,
                        Some(ScheduleOutcome::Blocked | ScheduleOutcome::Failed)
                    )
            });
            let reason = view
                .support_reason
                .clone()
                .or_else(|| blocked.and_then(|l| l.reason.clone()))
                .unwrap_or_else(|| "This schedule can't run.".into());
            (
                format!("schedule-blocked:{}", view.id),
                AttentionKind::ScheduleBlocked {
                    schedule_id: view.id.clone(),
                    revision: view.revision,
                    title,
                    reason,
                },
                blocked.map_or(0, |l| l.observed_at),
            )
        }
        _ => return None,
    };
    let chat_id = last.and_then(|l| l.work.as_ref()).map(|work| work.chat_id);
    Some(AttentionRow {
        bot_id: definition.bot_id.clone(),
        project_id: definition.project_directory_id.clone(),
        chat_id,
        ..row(event_id, kind, since)
    })
}

fn secret_row(secret: &SecretView, now: i64) -> Option<AttentionRow> {
    let definition = &secret.definition;
    let expires_at = definition.expires_at;
    let since = match secret.state {
        SecretState::Expired => expires_at.unwrap_or(secret.updated_at),
        SecretState::Revoked | SecretState::Unavailable => secret.updated_at,
        SecretState::Configured => {
            expires_at.filter(|at| (now..=now + SECRET_WARNING).contains(at))?;
            secret.updated_at
        }
    };
    Some(AttentionRow {
        project_id: definition.owner.project_id().map(str::to_owned),
        ..row(
            secret_event_id(secret),
            AttentionKind::SecretExpiring {
                name: definition.name.clone(),
                expires_at,
                state: secret.state,
            },
            since,
        )
    })
}

fn secret_event_id(secret: &SecretView) -> String {
    let state = match secret.state {
        SecretState::Configured => "warning",
        SecretState::Expired => "expired",
        SecretState::Revoked => "revoked",
        SecretState::Unavailable => "unavailable",
    };
    let expiry = secret
        .definition
        .expires_at
        .map_or_else(|| "none".to_owned(), |at| at.to_string());
    format!("secret:{}:{state}:{expiry}", secret.reference.id)
}

fn account_row(id: String, provider_id: String, label: String, since: i64) -> AttentionRow {
    row(
        format!("account:{id}"),
        AttentionKind::AccountSignIn {
            account_id: id,
            provider_id,
            label,
        },
        since,
    )
}

fn quota_rows(usage: &AccountUsage, now: i64, next: &mut Option<i64>) -> Vec<AttentionRow> {
    if !usage.enabled {
        return Vec::new();
    }
    let authoritative = usage.quota.as_ref();
    let passive = usage.passive_quota.as_ref();
    if let Some(passive) = passive.filter(|p| {
        p.observed_at <= now
            && now < p.fresh_until
            && authoritative.is_none_or(|q| p.observed_at > q.observed_at)
    }) {
        wake_at(next, passive.fresh_until, now);
        let mut rows = low_windows(&usage.account_id, passive, now, next);
        if let Some(quota) = authoritative.filter(|q| q.observed_at <= now && now < q.fresh_until) {
            wake_at(next, quota.fresh_until, now);
            if rows.is_empty() && quota.ordinary_usage_allowed == Some(false) {
                rows.extend(low_windows(&usage.account_id, quota, now, next));
            }
            rows.extend(expiring_resets(&usage.account_id, quota, now, next));
        }
        rows
    } else {
        authoritative.map_or_else(Vec::new, |quota| {
            snapshot_rows(&usage.account_id, quota, now, next)
        })
    }
}

fn snapshot_rows(
    account: &str,
    snapshot: &SubjectSnapshot,
    now: i64,
    next: &mut Option<i64>,
) -> Vec<AttentionRow> {
    if now < snapshot.observed_at {
        wake_at(next, snapshot.observed_at, now);
        return Vec::new();
    }
    if snapshot.fresh_until <= now {
        return Vec::new();
    }
    wake_at(next, snapshot.fresh_until, now);
    let mut rows = low_windows(account, snapshot, now, next);
    rows.extend(expiring_resets(account, snapshot, now, next));
    rows
}

fn low_windows(
    account: &str,
    snapshot: &SubjectSnapshot,
    now: i64,
    next: &mut Option<i64>,
) -> Vec<AttentionRow> {
    // A window that already reset says nothing about what is left.
    let open: Vec<_> = snapshot
        .windows
        .iter()
        .map(|measured| {
            let window = &measured.window;
            let reset = window
                .reset_at
                .as_deref()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .map(|at| at.timestamp());
            if let Some(at) = reset {
                wake_at(next, at, now);
            }
            (window, used_percent(window), reset)
        })
        .filter(|(_, _, reset)| reset.is_none_or(|at| at > now))
        .collect();
    let mut shown: Vec<(&Window, f64, Option<i64>)> = open
        .iter()
        .filter_map(|(window, percent, reset)| {
            let percent = (*percent)?;
            (percent >= QUOTA_LOW_PERCENT).then_some((*window, percent, *reset))
        })
        .collect();
    // The provider itself says ordinary use is off: show the fullest window it
    // reported at 100, or a plain "Usage" row when it reported none.
    if shown.is_empty() && snapshot.ordinary_usage_allowed == Some(false) {
        let fullest = open.iter().max_by(|a, b| {
            a.1.unwrap_or(0.0)
                .partial_cmp(&b.1.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        match fullest {
            Some((window, _, reset)) => shown.push((*window, 100.0, *reset)),
            None if snapshot.windows.is_empty() => {
                return vec![row(
                    quota_event_id("quota", account, None),
                    AttentionKind::QuotaLow {
                        account_id: account.to_owned(),
                        window: "Usage".into(),
                        used_percent: 100.0,
                        resets_at: None,
                    },
                    snapshot.observed_at,
                )];
            }
            None => {}
        }
    }
    shown
        .into_iter()
        .map(|(window, percent, resets_at)| {
            row(
                quota_event_id("quota", account, Some(&window.id)),
                AttentionKind::QuotaLow {
                    account_id: account.to_owned(),
                    window: window.label.clone(),
                    used_percent: percent,
                    resets_at,
                },
                snapshot.observed_at,
            )
        })
        .collect()
}

fn used_percent(window: &Window) -> Option<f64> {
    window.used_percent.or_else(|| {
        let (used, limit) = (window.used?, window.limit?);
        (limit > 0.0).then(|| used / limit * 100.0)
    })
}

// Provider IDs can fill their own length limit. Frame the account separately
// and distinguish a synthetic quota row from a real window.
fn quota_event_id(prefix: &str, account: &str, id: Option<&str>) -> String {
    let mut hash = Sha256::new();
    hash.update((account.len() as u64).to_le_bytes());
    hash.update(account.as_bytes());
    if let Some(id) = id {
        hash.update([1]);
        hash.update(id.as_bytes());
    }
    let key = data_encoding::HEXLOWER.encode(&hash.finalize());
    format!("{prefix}:{key}")
}

pub(crate) fn reset_event_id(account: &str, benefit: &str, expires_at: i64) -> String {
    quota_event_id(&format!("reset:{expires_at}"), account, Some(benefit))
}

fn expiring_resets(
    account: &str,
    snapshot: &SubjectSnapshot,
    now: i64,
    next: &mut Option<i64>,
) -> Vec<AttentionRow> {
    snapshot
        .benefits
        .iter()
        .flatten()
        .filter_map(|benefit| {
            let expires_at = benefit
                .expires_at
                .filter(|at| benefit.available && *at > now)?;
            wake_at(next, expires_at.saturating_sub(RESET_WARNING), now);
            wake_at(next, expires_at, now);
            if expires_at - now > RESET_WARNING {
                return None;
            }
            Some(row(
                reset_event_id(account, &benefit.id, expires_at),
                AttentionKind::ResetExpiring {
                    account_id: account.to_owned(),
                    benefit_id: benefit.id.clone(),
                    expires_at,
                },
                snapshot.observed_at,
            ))
        })
        .collect()
}

mod watch;
pub use watch::{OutsideSource, Watcher};

#[cfg(test)]
mod tests;
