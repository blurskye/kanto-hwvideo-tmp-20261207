//! Canonical private composer text. No settings, uploads or editor/process
//! effects. A save that loses to a newer draft keeps its text as a recovered
//! draft. Closing a stream has no effect on accepted work.
use crate::{
    identity::{caller::AuthenticatedCaller, Principal},
    storage::db::{queries::conversations::drafts as queries, Database},
};
use anyhow::Result;
use kanto_contracts::conversations::drafts::{
    ComposerDraft, RecoveredDraft, RecoveredDraftPage, SaveComposerDraft, MAX_COMPOSER_DRAFT_BYTES,
    RECOVERED_DRAFT_PAGE,
};
use std::{fmt, future::Future, time::Duration};
use tokio::time::Instant;

const MAX_DRAFT_SLOTS: i64 = 1024;
const MAX_DRAFT_BYTES: i64 = 8 * 1024 * 1024;
/// Recovered drafts kept per principal; at most 8 MiB of text.
pub const MAX_RECOVERED_DRAFTS: i64 = 32;
pub const STREAM_LIFETIME: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftFailure {
    Invalid,
    Unauthorized,
    Unavailable,
    Conflict,
    Capacity,
}
impl fmt::Display for DraftFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "Invalid composer scope, revision or text size.",
            Self::Unauthorized => "Composer session or paired device is no longer authorized.",
            Self::Unavailable => "This chat isn't available.",
            Self::Conflict => "Composer text changed; keep local text and reload before resolving.",
            Self::Capacity => {
                "Composer storage limit reached; keep local text. No save was acknowledged."
            }
        })
    }
}
impl std::error::Error for DraftFailure {}

fn validate(chat: i64, revision: u64, text: &str) -> Result<()> {
    if chat < 0 || revision > i64::MAX as u64 || text.len() > MAX_COMPOSER_DRAFT_BYTES {
        return Err(DraftFailure::Invalid.into());
    }
    Ok(())
}

// Ingress supplies a captured exact session/device revalidation operation,
// never a bool, principal label or permanent role check. The domain invokes it
// at every read/write/stream admission. Trusted backend callers use the same
// identity/device service; public DTOs cannot supply this authority.
async fn verify<G, F>(guard: &G) -> Result<()>
where
    G: Fn() -> F,
    F: Future<Output = Result<()>>,
{
    guard().await.map_err(|_| DraftFailure::Unauthorized.into())
}

pub async fn load<G, F>(
    db: &Database,
    principal: &Principal,
    chat: i64,
    guard: &G,
) -> Result<ComposerDraft>
where
    G: Fn() -> F,
    F: Future<Output = Result<()>>,
{
    validate(chat, 0, "")?;
    verify(guard).await?;
    let mut tx = db.transaction().await?;
    let snapshot = queries::authorized_snapshot(&mut tx, principal.user_id(), chat)
        .await?
        .ok_or(DraftFailure::Unavailable)?;
    tx.commit().await?;
    // Revoke during a read must not disclose another frame. No transaction or
    // resource lock is retained while waiting for the transport consumer.
    verify(guard).await?;
    Ok(snapshot)
}

pub async fn save(
    caller: &AuthenticatedCaller,
    request: SaveComposerDraft,
) -> Result<ComposerDraft> {
    let db = &caller.resources().store.database;
    let principal = caller.principal();
    validate(request.chat_id, request.expected_revision, &request.text)?;
    // Reserve SQLite's writer before authority/comparison reads. Revocation,
    // deletion and other writers that committed while waiting are seen here;
    // no deferred read-to-write upgrade or destructive blind overwrite.
    let mut tx = db.write_transaction().await?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| DraftFailure::Unauthorized)?;
    let current = queries::authorized_snapshot(&mut tx, principal.user_id(), request.chat_id)
        .await?
        .ok_or(DraftFailure::Unavailable)?;
    if current.text == request.text && request.expected_revision <= current.revision {
        tx.commit().await?;
        return Ok(current);
    }
    if request.expected_revision != current.revision {
        // The client keeps its unsaved text and resolves against a fresh
        // snapshot. The losing text is also kept as a recovered draft, unless it
        // is a clear or the same text the draft already holds.
        if !request.text.is_empty() && request.text != current.text {
            queries::keep_losing_text(
                &mut tx,
                principal.user_id(),
                &current,
                request.expected_revision,
                &request.text,
                crate::storage::unix_timestamp()?.try_into()?,
                MAX_RECOVERED_DRAFTS,
            )
            .await?;
        }
        tx.commit().await?;
        return Err(DraftFailure::Conflict.into());
    }
    if current.revision == i64::MAX as u64 {
        return Err(DraftFailure::Capacity.into());
    }
    let (slots, bytes) =
        queries::other_draft_usage(&mut tx, principal.user_id(), request.chat_id).await?;
    if (!request.text.is_empty() && slots >= MAX_DRAFT_SLOTS)
        || bytes + request.text.len() as i64 > MAX_DRAFT_BYTES
    {
        return Err(DraftFailure::Capacity.into());
    }
    queries::replace(&mut tx, principal.user_id(), &current, &request.text).await?;
    tx.commit().await?;
    // Commit is the only publication boundary. Empty text retains a revision
    // tombstone; a delayed pre-clear CAS cannot resurrect an accepted prompt.
    Ok(ComposerDraft {
        chat_id: current.chat_id,
        revision: current.revision + 1,
        text: request.text,
    })
}

/// The caller's recovered drafts, newest first, starting below `before`.
pub async fn recovered(
    caller: &AuthenticatedCaller,
    before: Option<i64>,
) -> Result<RecoveredDraftPage> {
    if before.is_some_and(|id| id <= 0) {
        return Err(DraftFailure::Invalid.into());
    }
    let mut tx = caller.resources().store.database.transaction().await?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| DraftFailure::Unauthorized)?;
    let limit = RECOVERED_DRAFT_PAGE as i64;
    let (mut rows, total) =
        queries::recovered_page(&mut tx, caller.principal().user_id(), before, limit + 1).await?;
    tx.commit().await?;
    let more = rows.len() > RECOVERED_DRAFT_PAGE;
    rows.truncate(RECOVERED_DRAFT_PAGE);
    let drafts: Vec<RecoveredDraft> = rows
        .into_iter()
        .map(|row| RecoveredDraft {
            unconfirmed_text: row.sent_text.filter(|sent| *sent != row.text),
            id: row.id,
            chat_id: row.chat_id,
            chat_title: row.chat_title,
            project_id: row.project_id,
            text: row.text,
            saved_at: row.saved_at,
            provider_id: row.provider_id,
            model_id: row.model_id,
            interrupted: row.interrupted,
        })
        .collect();
    Ok(RecoveredDraftPage {
        next: drafts.last().filter(|_| more).map(|draft| draft.id),
        drafts,
        total: total.try_into()?,
    })
}

/// Drop one recovered draft. Restoring is the client putting its text into an
/// empty New chat and then discarding it here.
pub async fn discard_recovered(caller: &AuthenticatedCaller, id: i64) -> Result<()> {
    if id <= 0 {
        return Err(DraftFailure::Invalid.into());
    }
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| DraftFailure::Unauthorized)?;
    if !queries::discard_recovered(&mut tx, caller.principal().user_id(), id).await? {
        return Err(DraftFailure::Unavailable.into());
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
fn auth_now() -> Result<i64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs()
        .try_into()?)
}

/// Lazy latest-state subscription: no task, channel, unbounded queue or global
/// owner. A slow consumer may coalesce revisions, never splice/truncate bytes.
/// EOF requires reconnect; it is not an empty snapshot or a clear operation.
pub struct DraftSubscription<G> {
    db: Database,
    principal: Principal,
    chat: i64,
    guard: G,
    cursor: u64,
    initial: bool,
    ended: bool,
    deadline: Instant,
}
impl<G> DraftSubscription<G> {
    pub async fn open<F>(
        db: Database,
        principal: Principal,
        chat: i64,
        after_revision: u64,
        guard: G,
    ) -> Result<Self>
    where
        G: Fn() -> F,
        F: Future<Output = Result<()>>,
    {
        validate(chat, after_revision, "")?;
        // Fail as an HTTP error before a stream response is admitted. The first
        // actual frame is re-read/re-authorized, not stale prefetched text.
        load(&db, &principal, chat, &guard).await?;
        Ok(Self {
            db,
            principal,
            chat,
            guard,
            cursor: after_revision,
            initial: true,
            ended: false,
            deadline: Instant::now() + STREAM_LIFETIME,
        })
    }

    pub async fn next<F>(&mut self) -> Option<ComposerDraft>
    where
        G: Fn() -> F,
        F: Future<Output = Result<()>>,
    {
        // Bounds even a stalled DB read. Dropping/EOF never mutates storage.
        if self.ended || Instant::now() >= self.deadline {
            return None;
        }
        let snapshot = tokio::time::timeout_at(self.deadline, self.next_snapshot())
            .await
            .ok()
            .flatten();
        if snapshot.is_none() {
            self.ended = true;
        }
        snapshot
    }

    async fn next_snapshot<F>(&mut self) -> Option<ComposerDraft>
    where
        G: Fn() -> F,
        F: Future<Output = Result<()>>,
    {
        loop {
            if !self.initial {
                tokio::time::sleep(POLL_INTERVAL).await;
            }
            if let Some(snapshot) = self.poll_snapshot().await.ok()? {
                return Some(snapshot);
            }
        }
    }

    async fn poll_snapshot<F>(&mut self) -> Result<Option<ComposerDraft>>
    where
        G: Fn() -> F,
        F: Future<Output = Result<()>>,
    {
        verify(&self.guard).await?;
        let mut tx = self.db.transaction().await?;
        let revision = queries::authorized_revision(&mut tx, self.principal.user_id(), self.chat)
            .await?
            .ok_or(DraftFailure::Unavailable)?;
        if !self.initial && revision <= self.cursor {
            tx.commit().await?;
            // A regressed revision means storage was replaced; reconnect.
            if revision < self.cursor {
                return Err(DraftFailure::Unavailable.into());
            }
            return Ok(None);
        }
        let snapshot = queries::authorized_snapshot(&mut tx, self.principal.user_id(), self.chat)
            .await?
            .ok_or(DraftFailure::Unavailable)?;
        tx.commit().await?;
        verify(&self.guard).await?;
        self.initial = false;
        self.cursor = snapshot.revision;
        Ok(Some(snapshot))
    }
}

#[cfg(test)]
mod tests;
