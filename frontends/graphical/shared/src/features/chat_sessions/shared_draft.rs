//! Canonical composer text. The retained editor owns native input/Undo; this
//! root owner only exchanges bounded snapshots with the authenticated runtime.
use super::{EditorOwner, Key};
use crate::features::{run_view, session::OwnerIdentity};
use crate::{
    features::{draft::Edit, session},
    models::AppState,
};
use dioxus::{core::Task, prelude::*};
use futures_util::future::{select, Either};
use kanto_client::{
    connection::ClientError,
    conversations::drafts::{
        valid_snapshot, ComposerDraftConnection, ComposerDrafts, MAX_COMPOSER_DRAFT_BYTES,
    },
};
use kanto_contracts::conversations::drafts::{ComposerDraft, SaveComposerDraft};
use std::{cell::RefCell, future::Future, rc::Rc, time::Duration};

const DEBOUNCE_TICKS: u8 = 3; // 300ms, only actual text edits reset the deadline.
const TICK: Duration = Duration::from_millis(100);
const REQUEST_LIMIT: Duration = Duration::from_secs(15);
const STREAM_LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone, PartialEq)]
struct Local {
    text: String,
    edit: Edit,
    composing: bool,
    blocked: bool,
}
#[derive(Clone, PartialEq)]
struct Token {
    owner: EditorOwner,
    key: Key,
    binding: OwnerIdentity,
    generation: Edit,
}
#[derive(Clone, PartialEq)]
struct Write {
    id: Edit,
    edit: Edit,
    request: SaveComposerDraft,
}
/// Captured before pending submission and before any await. This is not run
/// admission. Parent send owner must await prepare_send, then call accepted_send
/// ONLY after a matching durable StartedAgentRun; failed/unknown is different.
#[derive(Clone, PartialEq)]
struct Submission {
    token: Token,
    edit: Edit,
    text: String,
    revision: Option<u64>,
}
#[derive(Clone)]
pub(crate) struct SendDraft {
    input: Submission,
    bank: Signal<Bank>,
}
impl SendDraft {
    /// Exact durable submitted text/revision for the parent admission seam.
    /// These expectations are not authority; backend must authorize and CAS.
    pub(crate) fn snapshot(&self) -> Option<ComposerDraft> {
        Some(ComposerDraft {
            chat_id: self.input.token.key.chat as i64,
            revision: self.input.revision?,
            text: self.input.text.clone(),
        })
    }
}
#[derive(Clone, PartialEq)]
struct Slot {
    token: Token,
    local: Local,
    ready: bool,
    canonical: Option<ComposerDraft>,
    dirty: bool,
    debounce: u8,
    hydration: Option<ComposerDraft>,
    writing: Option<Write>,
    error: Option<ClientError>,
    stopped: bool,
    submission: Option<Submission>,
    accepted: Option<Submission>,
}
impl Slot {
    fn new(token: Token, local: Local) -> Self {
        let initial_clean = local.text.is_empty() && !local.composing && !local.blocked;
        Self {
            token,
            dirty: !initial_clean,
            local,
            ready: false,
            canonical: None,
            debounce: DEBOUNCE_TICKS,
            hydration: None,
            writing: None,
            error: None,
            stopped: false,
            submission: None,
            accepted: None,
        }
    }
    fn observe(&mut self, local: Local) {
        let text_changed = self.local.text != local.text;
        let edit_changed = self.local.edit != local.edit;
        if text_changed || (!self.ready && edit_changed) {
            self.dirty = true;
            self.hydration = None;
            if text_changed {
                self.debounce = DEBOUNCE_TICKS;
            }
        } else if edit_changed {
            // A deferred load/stream snapshot is not entitled to replace even
            // an equal-text IME/input cycle which occurred after it arrived.
            self.hydration = None;
        }
        if local.text.len() > MAX_COMPOSER_DRAFT_BYTES {
            self.error = Some(ClientError::ResponseTooLarge);
        } else if self.error == Some(ClientError::ResponseTooLarge) {
            self.error = None;
        }
        self.local = local;
    }
    /// The accepted prompt stops blocking once the editor no longer holds those
    /// exact bytes. Until the send owner clears the editor, it blocks a repeat.
    fn settle_accepted(&mut self, local: &Local) {
        if self
            .accepted
            .as_ref()
            .is_some_and(|sent| sent.edit != local.edit || sent.text != local.text)
        {
            self.accepted = None;
        }
    }
    fn resume(&mut self, binding: OwnerIdentity) {
        self.token.binding = binding;
        self.token.generation = Edit::default();
        self.ready = false;
        self.writing = None;
        self.hydration = None;
        self.error = None;
        self.stopped = false;
        // Keep unsaved text across reconnect.
        self.submission = None;
    }
    fn receive(&mut self, draft: ComposerDraft) -> Result<(), ClientError> {
        if !valid_snapshot(&draft, self.token.key.chat as i64) {
            return Err(ClientError::InvalidResponse);
        }
        if let Some(base) = &self.canonical {
            // A stream/read captured before a successful save can arrive late.
            // Ignore its older snapshot, never roll back or rewrite the editor.
            if draft.revision < base.revision {
                return if self.ready {
                    Ok(())
                } else {
                    Err(ClientError::InvalidResponse)
                };
            }
            if draft.revision == base.revision && draft.text != base.text {
                return Err(ClientError::InvalidResponse);
            }
        }
        if !self.dirty && draft.text != self.local.text && self.accepted.is_none() {
            self.hydration = Some(draft.clone());
        }
        self.canonical = Some(draft);
        self.ready = true;
        Ok(())
    }
    fn tick(&mut self) {
        self.debounce = self.debounce.saturating_sub(1);
    }
    fn can_write(&self) -> bool {
        if !self.ready || self.stopped || self.writing.is_some() {
            return false;
        }
        let Some(canonical) = self.canonical.as_ref() else {
            return false;
        };
        // The acceptance writer already consumed the submitted draft. While the
        // native editor still holds those exact bytes, never save them again.
        if self
            .accepted
            .as_ref()
            .is_some_and(|sent| sent.edit == self.local.edit && sent.text == self.local.text)
        {
            return false;
        }
        let sending = self
            .submission
            .as_ref()
            .is_some_and(|s| s.edit == self.local.edit && s.text == self.local.text);
        if !self.dirty
            || self.local.composing
            || (self.local.blocked && !sending)
            || (!sending && self.debounce > 0)
            || self.local.text.len() > MAX_COMPOSER_DRAFT_BYTES
            || canonical.revision >= i64::MAX as u64
        {
            return false;
        }
        true
    }
    fn begin_write(&mut self) -> Option<Write> {
        if !self.can_write() {
            return None;
        }
        let canonical = self.canonical.as_ref()?;
        let write = Write {
            id: Edit::default(),
            edit: self.local.edit.clone(),
            request: SaveComposerDraft {
                chat_id: canonical.chat_id,
                expected_revision: canonical.revision,
                text: self.local.text.clone(),
            },
        };
        self.writing = Some(write.clone());
        Some(write)
    }
    fn acknowledge(&mut self, write: &Write, draft: ComposerDraft) -> Result<(), ClientError> {
        if self.writing.as_ref() != Some(write) {
            return Err(ClientError::StaleContext);
        }
        if !valid_snapshot(&draft, write.request.chat_id)
            || draft.text != write.request.text
            || draft.revision < write.request.expected_revision
        {
            return Err(ClientError::InvalidResponse);
        }
        // The stream may already have delivered a newer branch while this ack
        // was in transit. It is real success, not permission to roll back state.
        if self
            .canonical
            .as_ref()
            .is_some_and(|c| c.revision > draft.revision)
        {
            self.writing = None;
            if self.local.edit == write.edit && self.local.text == write.request.text {
                self.dirty = false;
                self.hydration = self.canonical.clone();
            }
            return Ok(());
        }
        self.receive(draft)?;
        self.writing = None;
        if self.local.edit == write.edit && self.local.text == write.request.text {
            self.dirty = false;
            self.hydration = None;
            self.error = None;
        }
        Ok(())
    }
    fn failed(&mut self, write: &Write, error: ClientError) {
        if self.writing.as_ref() != Some(write) {
            return;
        }
        self.writing = None;
        // Reload the revision before retrying the latest local text.
        self.ready = false;
        self.stopped = terminal(&error);
        self.error = Some(error);
    }
}
fn terminal(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Unauthorized
            | ClientError::Forbidden
            | ClientError::StaleContext
            | ClientError::InvalidRequest
            | ClientError::InvalidResponse
            | ClientError::ResponseTooLarge
            | ClientError::Incompatible
            | ClientError::Rejected(404)
    )
}

#[derive(Clone, Default, PartialEq)]
struct Bank {
    slots: Vec<Slot>,
    binding: Option<OwnerIdentity>,
    session: Option<Edit>,
}
impl Bank {
    fn slot(&self, token: &Token) -> Option<&Slot> {
        self.slots.iter().find(|s| s.token == *token)
    }
    fn slot_mut(&mut self, token: &Token) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|s| s.token == *token)
    }
    fn begin_write(&mut self, token: &Token) -> Option<Write> {
        // Materialization may leave the old chat0 write in flight beside this
        // editor's new saved-chat slot. Still one in-flight writer per owner.
        if self
            .slots
            .iter()
            .any(|s| s.token.owner == token.owner && s.token != *token && s.writing.is_some())
        {
            return None;
        }
        self.slot_mut(token)?.begin_write()
    }
    fn synchronize(&mut self, app: &AppState) {
        let authority_changed = self.binding != app.auth.owner_identity()
            || self.session.as_ref() != Some(&app.chat_sessions.authority);
        self.binding = app.auth.owner_identity();
        self.session = Some(app.chat_sessions.authority.clone());
        let Some(binding) = app.auth.owner_identity() else {
            return;
        };
        let edits = super::state::editor_edits(app);
        for entry in app
            .chat_sessions
            .entries
            .iter()
            .filter(|e| e.key.belongs_to(&binding))
        {
            let Some((text, selected)) = app.chat_sessions.editor(entry.owner, &app.chat) else {
                continue;
            };
            if selected && super::active_owner(app) != Some(entry.owner) {
                continue;
            }
            let Some((_, edit, _)) = edits.iter().find(|(id, _, _)| *id == entry.owner) else {
                continue;
            };
            let old = self
                .slots
                .iter()
                .position(|s| s.token.owner == entry.owner && s.token.key == entry.key);
            // The state owner does not expose inactive composition flags. A
            // queued edit seen while selected can continue after Close. A late
            // hidden IME edit is conservatively held until this owner returns.
            let flags = if selected {
                (
                    app.chat.draft_activity.composing,
                    app.chat.pending_submission.is_some(),
                )
            } else {
                old.map(|i| &self.slots[i])
                    .filter(|s| s.local.edit == *edit)
                    .map(|s| (s.local.composing, s.local.blocked))
                    .unwrap_or((true, true))
            };
            let local = Local {
                text,
                edit: edit.clone(),
                composing: flags.0,
                blocked: flags.1,
            };
            // A materialized chat leaves its accepted bytes under the old key.
            // The owner's current editor decides whether they are still shown.
            for other in self
                .slots
                .iter_mut()
                .filter(|s| s.token.owner == entry.owner)
            {
                other.settle_accepted(&local);
            }
            if let Some(i) = old {
                let slot = &mut self.slots[i];
                if authority_changed || slot.token.binding != binding {
                    slot.resume(binding.clone());
                }
                slot.observe(local);
            } else if self.slots.len() < super::state::MAX_SESSIONS * 2 {
                self.slots.push(Slot::new(
                    Token {
                        owner: entry.owner,
                        key: entry.key.clone(),
                        binding: binding.clone(),
                        generation: Edit::default(),
                    },
                    local,
                ));
            }
        }
        // Materialized owners change key without remounting. An old chat0 slot is
        // kept only while its own write or submission is in flight; it must not
        // hydrate the new chat.
        self.slots.retain(|slot| {
            slot.writing.is_some()
                || slot.submission.is_some()
                || app
                    .chat_sessions
                    .entries
                    .iter()
                    .any(|e| e.owner == slot.token.owner && e.key == slot.token.key)
        });
    }
}
#[derive(Clone)]
struct Controller {
    bank: Signal<Bank>,
}

#[derive(Default)]
struct Tasks(Vec<(Token, Task)>);
impl Drop for Tasks {
    fn drop(&mut self) {
        for (_, task) in self.0.drain(..) {
            task.cancel();
        }
    }
}

/// Called once at retained root, above routes/Settings; closing a tab does not
/// cancel its writer or subscription. Auth changes and root teardown do.
pub(super) fn provide(app: Signal<AppState>) {
    let mut bank = use_signal(Bank::default);
    use_context_provider(|| Controller { bank });
    let tasks = use_hook(|| Rc::new(RefCell::new(Tasks::default())));
    let owner = dioxus::core::current_scope_id();
    use_effect(move || {
        if cfg!(feature = "server") {
            return;
        }
        let snapshot = app.read();
        let binding = snapshot.auth.owner_identity();
        let mut next = bank.peek().clone();
        next.synchronize(&snapshot);
        drop(snapshot);
        if *bank.peek() != next {
            bank.set(next);
        }
        let tokens = bank
            .peek()
            .slots
            .iter()
            .filter(|s| Some(&s.token.binding) == binding.as_ref() && !s.stopped)
            .map(|s| s.token.clone())
            .collect::<Vec<_>>();
        let mut tasks = tasks.borrow_mut();
        tasks.0.retain(|(token, task)| {
            if tokens.contains(token) {
                true
            } else {
                task.cancel();
                false
            }
        });
        for token in tokens {
            if tasks.0.iter().any(|(t, _)| *t == token) {
                continue;
            }
            let source = run_view::capture(app);
            let task = dioxus::core::Runtime::current()
                .spawn(owner, synchronize(app, bank, token.clone(), source, owner));
            tasks.0.push((token, task));
        }
    });
}
fn current(app: Signal<AppState>, bank: Signal<Bank>, token: &Token) -> bool {
    app.try_peek()
        .is_ok_and(|a| a.auth.owner_identity().as_ref() == Some(&token.binding))
        && bank
            .try_peek()
            .is_ok_and(|b| b.binding.as_ref() == Some(&token.binding) && b.slot(token).is_some())
}
/// Synchronous auth-boundary registration used by chat_sessions::prepare.
/// Observing A→B→A invalidates A's old tokens even if its session label repeats.
pub(super) fn rebind(app: Signal<AppState>) {
    if let Some(controller) = try_consume_context::<Controller>() {
        refresh_local(app, controller.bank);
    }
}
fn refresh_local(app: Signal<AppState>, mut bank: Signal<Bank>) {
    let mut next = bank.peek().clone();
    next.synchronize(&app.peek());
    if *bank.peek() != next {
        bank.set(next);
    }
}
fn hydrate(mut app: Signal<AppState>, mut bank: Signal<Bank>, token: &Token) {
    if !current(app, bank, token) {
        return;
    }
    if bank
        .peek()
        .slot(token)
        .is_none_or(|slot| slot.hydration.is_none())
    {
        return;
    }
    let Some(slot) = bank.peek().slot(token).cloned() else {
        return;
    };
    let Some(draft) = slot.hydration else {
        return;
    };
    let applied = app.with_mut(|state| {
        if super::active_owner(state) != Some(token.owner)
            || state.chat_sessions.active_key() != Some(&token.key)
            || state.chat.input != slot.local.text
            || !state.chat.draft_activity.accepts(&slot.local.edit)
            || state.chat.draft_activity.composing
            || state.chat.pending_submission.is_some()
            || slot.dirty
        {
            return None;
        }
        // Same mounted Textarea, same native Value/Undo bridge. No selector,
        // attachment, settings or editor identity changes accompany hydration.
        super::state::edit(state, token.owner, draft.text.clone());
        Some(Local {
            text: state.chat.input.clone(),
            edit: state.chat.draft_activity.edit.clone(),
            composing: false,
            blocked: false,
        })
    });
    if let Some(local) = applied {
        bank.with_mut(|b| {
            if let Some(slot) = b.slot_mut(token) {
                slot.local = local;
                slot.dirty = false;
                slot.hydration = None;
            }
        });
    }
}
async fn bounded<T>(
    future: impl Future<Output = Result<T, ClientError>>,
    duration: Duration,
) -> Result<T, ClientError> {
    match select(
        Box::pin(future),
        Box::pin(futures_timer::Delay::new(duration)),
    )
    .await
    {
        Either::Left((result, _)) => result,
        Either::Right(_) => Err(ClientError::Offline),
    }
}
struct Observer(Option<Task>);
impl Drop for Observer {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.cancel();
        }
    }
}

async fn synchronize(
    app: Signal<AppState>,
    mut bank: Signal<Bank>,
    token: Token,
    source: run_view::Source,
    owner: ScopeId,
) {
    // Captured before spawn/await, never today's endpoint or epoch after a reply.
    let endpoint = match source.connection.endpoint.clone() {
        Ok(endpoint) => endpoint,
        Err(error) => {
            bank.with_mut(|b| {
                if let Some(s) = b.slot_mut(&token) {
                    s.error = Some(error);
                    s.stopped = true;
                }
            });
            return;
        }
    };
    let mut observer = Observer(None);
    let mut retry_ticks = 0u8;
    loop {
        if !current(app, bank, &token) || !source.authority_current() {
            return;
        }
        // The root effect observes local edits once for the whole bank. Timers
        // inspect only this slot's flags, never clone retained editor text.
        let Some((stopped, ready)) = bank.peek().slot(&token).map(|s| (s.stopped, s.ready)) else {
            return;
        };
        if stopped {
            return;
        }
        if !ready {
            let result = bounded(
                async {
                    source.revalidate_retained().await?;
                    if !source.authority_current() {
                        return Err(ClientError::StaleContext);
                    }
                    let draft = endpoint.load_composer_draft(token.key.chat as i64).await?;
                    source.revalidate_retained().await?;
                    Ok(draft)
                },
                REQUEST_LIMIT,
            )
            .await;
            if !current(app, bank, &token) || !source.authority_current() {
                return;
            }
            refresh_local(app, bank);
            let result = bank.with_mut(|b| {
                let slot = b.slot_mut(&token).ok_or(ClientError::StaleContext)?;
                match result {
                    Ok(draft) => slot.receive(draft),
                    Err(error) => Err(error),
                }
            });
            if let Err(error) = result {
                bank.with_mut(|b| {
                    if let Some(s) = b.slot_mut(&token) {
                        s.stopped = terminal(&error);
                        s.error = Some(error);
                    }
                });
                futures_timer::Delay::new(Duration::from_secs(1)).await;
                continue;
            }
        }
        if observer.0.is_none() {
            observer.0 = Some(dioxus::core::Runtime::current().spawn(
                owner,
                watch_snapshots(app, bank, token.clone(), endpoint.clone(), source.clone()),
            ));
        }
        hydrate(app, bank, &token);
        if retry_ticks == 0 && bank.peek().slot(&token).is_some_and(Slot::can_write) {
            let write = bank.with_mut(|b| b.begin_write(&token));
            if let Some(write) = write {
                let result = bounded(
                    async {
                        source.revalidate_retained().await?;
                        if !source.authority_current() {
                            return Err(ClientError::StaleContext);
                        }
                        endpoint.save_composer_draft(write.request.clone()).await
                    },
                    REQUEST_LIMIT,
                )
                .await;
                if !current(app, bank, &token) || !source.authority_current() {
                    return;
                }
                refresh_local(app, bank);
                let failed = result.is_err();
                bank.with_mut(|b| {
                    if let Some(s) = b.slot_mut(&token) {
                        match result {
                            Ok(draft) => {
                                if let Err(error) = s.acknowledge(&write, draft) {
                                    s.failed(&write, error);
                                }
                            }
                            Err(error) => s.failed(&write, error),
                        }
                    }
                });
                if failed {
                    retry_ticks = 10;
                }
            }
        }
        futures_timer::Delay::new(TICK).await;
        if !current(app, bank, &token) || !source.authority_current() {
            return;
        }
        if bank
            .peek()
            .slot(&token)
            .is_some_and(|s| s.dirty && s.debounce > 0)
        {
            bank.with_mut(|b| {
                if let Some(s) = b.slot_mut(&token) {
                    s.tick();
                }
            });
        }
        retry_ticks = retry_ticks.saturating_sub(1);
    }
}

async fn watch_snapshots(
    app: Signal<AppState>,
    mut bank: Signal<Bank>,
    token: Token,
    endpoint: session::Endpoint,
    source: run_view::Source,
) {
    loop {
        if !current(app, bank, &token) || !source.authority_current() {
            return;
        }
        let Some(slot) = bank.peek().slot(&token).cloned() else {
            return;
        };
        if slot.stopped {
            return;
        }
        let after = slot.canonical.as_ref().map(|c| c.revision).unwrap_or(0);
        let result = bounded(
            async {
                source.revalidate_retained().await?;
                if !source.authority_current() {
                    return Err(ClientError::StaleContext);
                }
                endpoint
                    .subscribe_composer_draft(token.key.chat as i64, after)
                    .await
            },
            REQUEST_LIMIT,
        )
        .await;
        if !current(app, bank, &token) || !source.authority_current() {
            return;
        }
        match result {
            Ok(mut reader) => {
                let mut lifetime = Box::pin(futures_timer::Delay::new(STREAM_LIMIT));
                loop {
                    // Keep each next() alive until a frame, EOF, error or whole
                    // subscription expiry. Repeatedly cancelling browser read()
                    // at debounce ticks would strand promises and lose chunks.
                    let incoming = match select(Box::pin(reader.next()), lifetime.as_mut()).await {
                        Either::Left((result, _)) => result,
                        Either::Right(_) => break,
                    };
                    if !current(app, bank, &token) || !source.authority_current() {
                        return;
                    }
                    if source.revalidate_retained().await.is_err() || !source.authority_current() {
                        return;
                    }
                    refresh_local(app, bank);
                    match incoming {
                        Ok(Some(draft)) => {
                            let result = bank.with_mut(|b| {
                                b.slot_mut(&token)
                                    .ok_or(ClientError::StaleContext)?
                                    .receive(draft)
                            });
                            if let Err(error) = result {
                                record_error(bank, &token, error);
                                return;
                            }
                            hydrate(app, bank, &token);
                        }
                        Ok(None) => break, // EOF is reconnect, not an empty draft.
                        Err(error) => {
                            record_error(bank, &token, error);
                            break;
                        }
                    }
                    if bank.peek().slot(&token).is_none_or(|s| s.stopped) {
                        return;
                    }
                }
                // Reader drops here, aborting HTTP Fetch / releasing Iroh or
                // in-process body, including any cancelled pending read promise.
            }
            Err(error) => record_error(bank, &token, error),
        }
        futures_timer::Delay::new(Duration::from_secs(1)).await;
    }
}
fn record_error(mut bank: Signal<Bank>, token: &Token, error: ClientError) {
    bank.with_mut(|b| {
        if let Some(s) = b.slot_mut(token) {
            s.stopped = terminal(&error);
            s.error = Some(error);
        }
    });
}

/// Wait for the active New chat to receive and apply its initial shared draft.
pub(crate) async fn reconcile_new_chat(app: Signal<AppState>, source: &run_view::Source) -> bool {
    if cfg!(feature = "server") {
        return true;
    }
    let Some(controller) = try_consume_context::<Controller>() else {
        return false;
    };
    let bank = controller.bank;
    let Some(owner) = super::active_owner(&app.peek()) else {
        return false;
    };
    let authority = app.peek().chat_sessions.authority.clone();
    for _ in 0..150 {
        if !source.current() || super::active_owner(&app.peek()) != Some(owner) {
            return false;
        }
        {
            let bank = bank.peek();
            if bank.session.as_ref() == Some(&authority) {
                if let Some(draft) = bank.slots.iter().find(|s| {
                    s.token.owner == owner
                        && s.token.key.chat == 0
                        && Some(&s.token.binding) == source.identity()
                }) {
                    if draft.ready && !draft.dirty && draft.hydration.is_none() {
                        return true;
                    }
                    if draft.stopped {
                        return false;
                    }
                }
            }
        }
        futures_timer::Delay::new(TICK).await;
    }
    false
}

pub(crate) fn capture_send(app: Signal<AppState>) -> Result<SendDraft, ClientError> {
    let controller = try_consume_context::<Controller>().ok_or(ClientError::Offline)?;
    refresh_local(app, controller.bank);
    let state = app.peek();
    let owner = super::active_owner(&state).ok_or(ClientError::StaleContext)?;
    let key = state
        .chat_sessions
        .active_key()
        .ok_or(ClientError::StaleContext)?;
    let binding = state
        .auth
        .owner_identity()
        .ok_or(ClientError::Unauthorized)?;
    let mut bank = controller.bank;
    bank.with_mut(|b| {
        let slot = b
            .slots
            .iter_mut()
            .find(|s| s.token.owner == owner && s.token.key == *key && s.token.binding == binding)
            .ok_or(ClientError::StaleContext)?;
        if slot.local.composing
            || slot.local.blocked
            || slot.submission.is_some()
            || slot.accepted.is_some()
        {
            return Err(ClientError::StaleContext);
        }
        if slot.local.text.len() > MAX_COMPOSER_DRAFT_BYTES {
            return Err(ClientError::ResponseTooLarge);
        }
        let input = Submission {
            token: slot.token.clone(),
            edit: slot.local.edit.clone(),
            text: slot.local.text.clone(),
            revision: slot
                .canonical
                .as_ref()
                .filter(|c| !slot.dirty && c.text == slot.local.text)
                .map(|c| c.revision),
        };
        slot.submission = Some(input.clone());
        Ok(SendDraft {
            input,
            bank: controller.bank,
        })
    })
}
pub(crate) async fn prepare_send(
    app: Signal<AppState>,
    mut ticket: SendDraft,
) -> Result<SendDraft, ClientError> {
    // run_view::Source spawns on the Connection ancestor, not this retained
    // feature scope. Carry its exact bank; never look up a descendant context
    // (or today's selected owner) after crossing that spawn boundary.
    for _ in 0..150 {
        refresh_local(app, ticket.bank);
        let slot = ticket
            .bank
            .peek()
            .slots
            .iter()
            .find(|s| {
                s.token.owner == ticket.input.token.owner && s.token.key == ticket.input.token.key
            })
            .cloned()
            .ok_or(ClientError::StaleContext)?;
        if !current(app, ticket.bank, &slot.token) {
            return Err(ClientError::StaleContext);
        }
        ticket.input.token = slot.token.clone();
        ticket.bank.with_mut(|b| {
            if let Some(s) = b.slot_mut(&ticket.input.token) {
                s.submission = Some(ticket.input.clone());
            }
        });
        if slot.local.text.len() > MAX_COMPOSER_DRAFT_BYTES {
            return Err(ClientError::ResponseTooLarge);
        }
        if slot.stopped {
            return Err(slot.error.unwrap_or(ClientError::Offline));
        }
        if slot.local.edit != ticket.input.edit
            || slot.local.text != ticket.input.text
            || slot.local.composing
        {
            return Err(ClientError::StaleContext);
        }
        if slot.ready && !slot.dirty && slot.writing.is_none() {
            if let Some(canonical) = slot.canonical.filter(|c| c.text == ticket.input.text) {
                ticket.input.revision = Some(canonical.revision);
                return Ok(ticket);
            }
        }
        futures_timer::Delay::new(TICK).await;
    }
    Err(ClientError::Offline)
}
pub(crate) fn accepted_send(
    app: Signal<AppState>,
    ticket: &SendDraft,
    disposition: &kanto_contracts::runs::submissions::ComposerDraftDisposition,
) {
    use kanto_contracts::runs::submissions::ComposerDraftDisposition;
    if !current(app, ticket.bank, &ticket.input.token) {
        return;
    }
    let Some(original) = ticket.snapshot() else {
        return;
    };
    let resulting = match disposition {
        ComposerDraftDisposition::Consumed {
            chat_id,
            submitted_revision,
            resulting_revision,
        } if *chat_id == original.chat_id
            && *submitted_revision == original.revision
            && original.revision.checked_add(1) == Some(*resulting_revision) =>
        {
            Some(*resulting_revision)
        }
        ComposerDraftDisposition::Retained {
            chat_id,
            submitted_revision,
        } if *chat_id == original.chat_id && *submitted_revision == original.revision => None,
        _ => return,
    };
    let mut bank = ticket.bank;
    bank.with_mut(|b| {
        if let Some(s) = b.slot_mut(&ticket.input.token) {
            if s.submission.as_ref().is_some_and(|pending| {
                pending.edit == ticket.input.edit && pending.text == ticket.input.text
            }) {
                s.submission = None;
                let mut accepted = ticket.input.clone();
                // Runtime already decided consumption in the acceptance writer.
                // Neither Consumed nor Retained authorizes another clear CAS here.
                accepted.revision = None;
                // Empty text needs no canonical consumption. The send owner
                // settles the exact attachment selection on acceptance.
                s.accepted = (!accepted.text.is_empty()).then_some(accepted);
                s.hydration = None;
                if let Some(revision) = resulting {
                    if s.canonical.as_ref().is_none_or(|c| c.revision <= revision) {
                        s.canonical = Some(ComposerDraft {
                            chat_id: original.chat_id,
                            revision,
                            text: String::new(),
                        });
                    }
                }
            }
        }
    });
}
/// Explicit rejection before run admission may release this draft. An unknown
/// run response must retain the ticket and never use this as permission to retry.
pub(crate) fn rejected_send(app: Signal<AppState>, ticket: &SendDraft) {
    let mut bank = ticket.bank;
    // Preparation may have rebound this submission to the same editor after
    // sign-in. Find that slot without consulting the selected chat.
    let token = bank
        .peek()
        .slots
        .iter()
        .find(|slot| {
            slot.token.owner == ticket.input.token.owner && slot.token.key == ticket.input.token.key
        })
        .map(|slot| slot.token.clone());
    let Some(token) = token.filter(|token| current(app, bank, token)) else {
        return;
    };
    bank.with_mut(|b| {
        if let Some(slot) = b.slot_mut(&token) {
            if slot.submission.as_ref().is_some_and(|pending| {
                pending.edit == ticket.input.edit && pending.text == ticket.input.text
            }) {
                slot.submission = None;
            }
        }
    });
}

#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests;
