//! Retained chat-local UI, never another machine/auth/catalog world.
use crate::features::session::OwnerIdentity;
use crate::{
    features::{
        conversations::state::ChatState, draft::Edit, provider_catalog::state::RuntimeState,
    },
    models::AppState,
};
#[cfg(test)]
use kanto_contracts::identity::SessionBinding;

pub(crate) const MAX_SESSIONS: usize = 32;
pub(crate) type EditorOwner = u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub runtime: String,
    pub principal: String,
    /// Zero is the one unsent draft for this verified owner, not a saved chat.
    pub chat: usize,
}
impl Key {
    pub(crate) fn capture(state: &AppState, chat: usize) -> Option<Self> {
        let binding = state.auth.owner_identity()?;
        Some(Self {
            runtime: binding.runtime_id.clone(),
            principal: binding.principal_id.clone(),
            chat,
        })
    }
    pub(crate) fn belongs_to(&self, binding: &OwnerIdentity) -> bool {
        self.runtime == binding.runtime_id && self.principal == binding.principal_id
    }
}

#[derive(Clone, PartialEq)]
struct Snapshot {
    chat: ChatState,
    runtime: RuntimeState,
    account: Option<String>,
    directory: Option<String>,
    bot: Option<String>,
    binding: Option<OwnerIdentity>,
}

#[derive(Clone, PartialEq)]
struct Admission {
    ticket: Edit,
    binding: OwnerIdentity,
    requested_chat: i64,
    run_id: String,
    chat_id: i64,
    run_unavailable: bool,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Entry {
    pub owner: EditorOwner,
    pub key: Key,
    pub open: bool,
    pub title: String,
    /// Requested next-send scope, not an admitted grant. Updated by root capture.
    access_intent: Option<kanto_contracts::runs::access::AccessScope>,
    snapshot: Option<Snapshot>,
    admission: Option<Admission>,
    /// An empty editor may still have native Undo after the user deleted text.
    initial_edit: Edit,
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct State {
    pub entries: Vec<Entry>,
    pub active: Option<EditorOwner>,
    pub(crate) pending_sends: super::pending_send::State,
    /// Changes even when A → B → A returns to equal session labels.
    pub(crate) authority: Edit,
    next: EditorOwner,
    /// Never restore an earlier request generation when restoring a buffer.
    generation: u64,
    binding: Option<OwnerIdentity>,
    last_active: Vec<(String, String, EditorOwner)>,
}

/// Clear received private facts, not the original owner's unsent editor/input.
pub(crate) fn clear_rendered(chat: &mut ChatState) {
    chat.messages.clear();
    chat.unsent_retry = None;
    chat.opened_tool_runs.clear();
    chat.tool_overrides.clear();
    chat.history = Default::default();
    chat.goal = None;
    chat.goal_pending = None;
    chat.context_usage = None;
    chat.pending_run_chat_id = None;
    chat.run_activity = None;
    chat.last_run_ending = None;
    chat.live_failed_run = None;
    chat.queue.pause_waiting();
    chat.loading_chat = false;
    chat.runtime_unread = false;
    chat.runtime_read_failed = false;
}

pub(crate) fn private_buffer(chat: &ChatState) -> bool {
    !chat.input.is_empty()
        || !chat.queue.is_empty()
        || !chat.question_drafts.is_empty()
        || !chat.attachments.is_empty()
        || chat.attachment_uploads > 0
        || chat.draft_activity.composing
        || chat.pending_submission.is_some()
        || chat.conversation_pending
        || chat.goal_pending.is_some()
}

pub(crate) fn chat_deletion_blocker(state: &AppState, id: usize) -> Option<&'static str> {
    let key = Key::capture(state, id)?;
    let entry = state.chat_sessions.entries.iter().find(|e| e.key == key);
    let chat = if state.chat.selected_chat == id {
        Some(&state.chat)
    } else {
        entry.and_then(|e| e.snapshot.as_ref().map(|snapshot| &snapshot.chat))
    };
    if chat.is_some_and(|chat| chat.attachment_uploads > 0) {
        return Some("Couldn't delete the chat while a file is uploading.");
    }
    if chat.is_some_and(private_buffer)
        || super::pending_send::unresolved_for_chat(state, id as i64)
    {
        return Some("Couldn't delete the chat while it has an unsent draft.");
    }
    None
}

/// The bot (if any) that owns the unsent New chat buffer.
pub(crate) fn new_chat_draft_bot(state: &AppState) -> Option<Option<&str>> {
    let key = Key::capture(state, 0)?;
    let entry = state
        .chat_sessions
        .entries
        .iter()
        .find(|entry| entry.key == key)?;
    let (chat, bot) = if state.chat_sessions.active == Some(entry.owner) {
        (&state.chat, state.bots.pending_chat_bot.as_deref())
    } else {
        let snapshot = entry.snapshot.as_ref()?;
        (&snapshot.chat, snapshot.bot.as_deref())
    };
    (!untouched_new_chat_buffer(state, entry, chat)).then_some(bot)
}

/// Native machine/logout owners MUST call this before destroying the retained
/// ApplicationRoot. Their old active-draft-only guard misses closed dirty tabs.
/// Refusal is not cross-machine DOM retention; keep the root mounted until the
/// platform composition can retain/reparent the same native editor owner.
pub(crate) fn blocks_owner_retirement(state: &AppState) -> bool {
    private_buffer(&state.chat)
        || state.chat_sessions.has_retained_private_buffers()
        || super::pending_send::has_pending(state)
}

/// Switching an in-flight native composition cannot be made safe by a string copy.
pub(crate) fn blocker(state: &AppState) -> Option<&'static str> {
    if state.chat.draft_activity.composing {
        Some("Finish composing before changing chat tabs.")
    } else if state.chat.pending_submission.is_some() && !super::pending_send::owns_pending(state) {
        Some("Wait for the message to finish sending before changing chat tabs.")
    } else if state.chat.attachment_uploads > 0 || crate::features::attachments::blocks_send(state)
    {
        Some("Finish choosing files before changing tabs.")
    } else if state.chat.conversation_pending
        || state.projects.pending.is_some()
        || state.chat.goal_pending.is_some()
    {
        Some("Wait for this chat's pending change before switching tabs.")
    } else {
        None
    }
}

impl State {
    pub(crate) fn needs_synchronization(&self, state: &AppState) -> bool {
        self.binding != state.auth.owner_identity()
            || (self.active.is_none()
                && self.entries.len() < MAX_SESSIONS
                && Key::capture(state, state.chat.selected_chat).is_some())
    }
    pub(crate) fn has_retained_private_buffers(&self) -> bool {
        self.entries
            .iter()
            .filter_map(|entry| entry.snapshot.as_ref())
            .any(|snapshot| private_buffer(&snapshot.chat))
    }
    pub(crate) fn active_key(&self) -> Option<&Key> {
        let id = self.active?;
        self.entries.iter().find(|e| e.owner == id).map(|e| &e.key)
    }
    pub(crate) fn editor(&self, owner: EditorOwner, active: &ChatState) -> Option<(String, bool)> {
        let entry = self.entries.iter().find(|e| e.owner == owner)?;
        if self.active == Some(owner) {
            Some((active.input.clone(), true))
        } else {
            Some((entry.snapshot.as_ref()?.chat.input.clone(), false))
        }
    }
}

fn advance(state: &mut AppState) {
    state.chat_sessions.generation = state
        .chat_sessions
        .generation
        .max(state.chat.attachment_epoch)
        .checked_add(1)
        .expect("chat view generation exhausted");
    state.chat.attachment_epoch = state.chat_sessions.generation;
    state.auth.selection_epoch = Edit::default();
    state.runtime.selection_epoch = Edit::default();
    state.runtime.picker = None;
    state.ui.project_selection_view = Edit::default();
}

fn remember_active(state: &mut AppState) {
    let Some(owner) = state.chat_sessions.active else {
        return;
    };
    let Some(key) = state.chat_sessions.active_key().cloned() else {
        return;
    };
    state
        .chat_sessions
        .last_active
        .retain(|(runtime, principal, _)| *runtime != key.runtime || *principal != key.principal);
    state
        .chat_sessions
        .last_active
        .push((key.runtime, key.principal, owner));
}

pub(crate) fn retire_from_drafts(
    state: &mut AppState,
    directory: &str,
    scratch_chat: Option<usize>,
    id: &str,
) {
    let owner = state.auth.owner_identity();
    for entry in &mut state.chat_sessions.entries {
        if let Some(snapshot) = &mut entry.snapshot {
            let matches_directory = match snapshot.directory.as_deref() {
                Some(selected) => selected == directory,
                None => scratch_chat == Some(entry.key.chat),
            };
            if matches_directory && snapshot.binding == owner {
                // A background chat's draft drops the file quietly.
                crate::features::attachments::retire_from_draft(&mut snapshot.chat, id);
            }
        }
    }
}

fn retain_active(state: &mut AppState) {
    let Some(owner) = state.chat_sessions.active else {
        return;
    };
    let Some(entry) = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == owner)
    else {
        return;
    };
    // The transcript reader follows the active view, not the retained editor.
    state.chat.loading_chat = false;
    // Binding belongs to the outgoing entry, not the possibly newly selected principal.
    entry.snapshot = Some(Snapshot {
        chat: std::mem::take(&mut state.chat),
        runtime: state.runtime.clone(),
        account: state.auth.active_account_id.clone(),
        directory: state.projects.selected_id.clone(),
        bot: state.bots.pending_chat_bot.clone(),
        binding: state.chat_sessions.binding.clone(),
    });
}

/// Only this verified owner's untouched, closed views can be forgotten. A
/// mounted tool or a pending browser close still needs its chat owner.
fn reclaim_closed(state: &mut AppState) {
    let Some(binding) = state.auth.owner_identity() else {
        return;
    };
    let owners = state
        .chat_sessions
        .entries
        .iter()
        .filter(|entry| {
            !entry.open
                && state.chat_sessions.active != Some(entry.owner)
                && entry.key.belongs_to(&binding)
                && entry.snapshot.as_ref().is_some_and(|snapshot| {
                    snapshot.binding.as_ref() == Some(&binding)
                        && !private_buffer(&snapshot.chat)
                        && snapshot.chat.draft_activity.accepts(&entry.initial_edit)
                        && !snapshot.chat.loading_chat
                        && snapshot.chat.pending_run_chat_id.is_none()
                        && snapshot.chat.run_activity.is_none()
                        && entry.admission.as_ref().is_none_or(|admission| {
                            admission.run_unavailable
                                || snapshot.chat.last_run_ending.is_some_and(|(chat, ending)| {
                                    chat == admission.chat_id && ending.is_durable()
                                })
                        })
                })
                && !super::pending_send::pending_for_owner(state, entry.owner)
                && !state.workspace.retains_tools(entry.owner)
        })
        .map(|entry| entry.owner)
        .collect::<Vec<_>>();
    state
        .chat_sessions
        .entries
        .retain(|entry| !owners.contains(&entry.owner));
    state
        .chat_sessions
        .last_active
        .retain(|(_, _, owner)| !owners.contains(owner));
    state.workspace.forget_owners(&owners);
}

fn allocate(state: &mut AppState, key: Key) -> Result<EditorOwner, &'static str> {
    if state.chat_sessions.entries.len() >= MAX_SESSIONS {
        return Err("Too many open chats. Close one first.");
    }
    let owner = state.chat_sessions.next;
    state.chat_sessions.next = owner
        .checked_add(1)
        .expect("editor owner identity exhausted");
    let title = state
        .projects
        .chats
        .iter()
        .find(|c| c.id == key.chat)
        .map(|c| c.title.clone())
        .unwrap_or_else(|| "New chat".into());
    state.chat_sessions.entries.push(Entry {
        owner,
        key,
        open: true,
        title,
        access_intent: None,
        snapshot: None,
        admission: None,
        initial_edit: state.chat.draft_activity.edit.clone(),
    });
    Ok(owner)
}

/// Called at the retained application root and before every navigation/send.
/// Reauthentication preserves buffers by runtime/principal, but is NOT a read grant.
pub(crate) fn synchronize(state: &mut AppState) {
    if state.chat_sessions.active.is_none() && state.chat_sessions.entries.is_empty() {
        let Some(key) = Key::capture(state, state.chat.selected_chat) else {
            return;
        };
        match allocate(state, key) {
            Ok(owner) => {
                state.chat_sessions.active = Some(owner);
                state.chat_sessions.binding = state.auth.owner_identity();
                remember_active(state);
                advance(state);
            }
            Err(error) => {
                state.chat_sessions.binding = state.auth.owner_identity();
                state.ui.notice.show(error.into());
            }
        }
        return;
    }
    if state.chat_sessions.binding == state.auth.owner_identity()
        && state.chat_sessions.active.is_some()
    {
        return;
    }
    state.chat_sessions.authority = Edit::default();
    state.subagent_view.clear();
    retain_active(state);
    for entry in &mut state.chat_sessions.entries {
        if let Some(snapshot) = &mut entry.snapshot {
            clear_rendered(&mut snapshot.chat);
            // Keep the original admission ticket. Its late reply may settle only
            // this private buffer, never the new principal's selected chat.
            if snapshot.chat.pending_submission.is_some() {
                snapshot.chat.submission_notice = Some(
                    "The session changed while sending. Check the chat before sending again."
                        .into(),
                );
            }
        }
    }
    state.chat_sessions.active = None;
    state.chat_sessions.binding = state.auth.owner_identity();
    state.projects.selected_id = None;
    state.bots.pending_chat_bot = None;
    state.restore_empty_runtime();
    // Never publish the outgoing editor/history under a new principal, even offline.
    clear_rendered(&mut state.chat);
    if let Some(key) = Key::capture(state, 0) {
        let remembered = state
            .chat_sessions
            .last_active
            .iter()
            .find(|(runtime, principal, _)| *runtime == key.runtime && *principal == key.principal)
            .and_then(|(_, _, owner)| {
                state
                    .chat_sessions
                    .entries
                    .iter()
                    .find(|entry| entry.owner == *owner)
            })
            .map(|entry| entry.key.chat)
            .unwrap_or(0);
        let _ = activate(state, remembered);
    } else {
        advance(state);
    }
}

/// Returns false for a reused active tab; no new request/DOM identity on New×N.
pub(crate) fn activate(state: &mut AppState, chat: usize) -> Result<bool, &'static str> {
    let key = Key::capture(state, chat).ok_or("Connect to a machine before opening a chat.")?;
    if state.chat_sessions.active_key() != Some(&key) {
        if let Some(reason) = blocker(state) {
            return Err(reason);
        }
    }
    if state.chat_sessions.active_key() == Some(&key) {
        if let Some(entry) = state
            .chat_sessions
            .entries
            .iter_mut()
            .find(|e| e.key == key)
        {
            entry.open = true;
        }
        if state.chat.selected_chat != chat {
            // External acknowledged flows must use materialize/activate hooks.
            // Until integrated, restore the original owner rather than lending
            // its editor to a merely numerically relabelled conversation.
            state.chat.selected_chat = chat;
            clear_rendered(&mut state.chat);
            advance(state);
            return Ok(true);
        }
        return Ok(false);
    }
    let existing = state
        .chat_sessions
        .entries
        .iter()
        .position(|e| e.key == key);
    // Reclaim only idle closed views, before taking the active buffer. Existing
    // destinations keep their exact owner and native editor, including Undo.
    if existing.is_none() {
        reclaim_closed(state);
        if state.chat_sessions.entries.len() >= MAX_SESSIONS {
            return Err("Too many open chats. Close one first.");
        }
    }
    let motion = state.chat.composer_motion;
    let stick = state.chat.composer_stick_to_bottom;
    // Views are device choices: every chat shows them the same way.
    let views = (
        state.chat.tool_calls,
        state.chat.thinking,
        state.chat.codemode_calls,
    );
    retain_active(state);
    let owner = match existing {
        Some(index) => state.chat_sessions.entries[index].owner,
        None => allocate(state, key.clone())?,
    };
    let entry = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == owner)
        .unwrap();
    entry.open = true;
    if let Some(mut snapshot) = entry.snapshot.take() {
        if snapshot.binding != state.auth.owner_identity() {
            clear_rendered(&mut snapshot.chat);
        }
        state.chat = snapshot.chat;
        state.runtime = snapshot.runtime;
        state.auth.active_account_id = snapshot.account;
        state.projects.selected_id = snapshot.directory;
        state.bots.pending_chat_bot = snapshot.bot;
    } else {
        state.chat = ChatState::default();
        entry.initial_edit = state.chat.draft_activity.edit.clone();
        state.chat.composer_motion = motion;
        state.chat.composer_stick_to_bottom = stick;
        state.chat.pinned_project_id = state
            .projects
            .chats
            .iter()
            .find(|c| c.id == chat)
            .and_then(|c| c.project_id);
        crate::features::projects::restore_chat_directory(state);
        state.bots.pending_chat_bot = None;
        state.restore_empty_runtime();
    }
    let (tool_calls, thinking, codemode_calls) = views;
    if state.chat.tool_calls != tool_calls {
        crate::features::device_preferences::reset_tool_disclosure(&mut state.chat);
    }
    state.chat.tool_calls = tool_calls;
    state.chat.thinking = thinking;
    state.chat.codemode_calls = codemode_calls;
    state.chat.selected_chat = chat;
    state.chat_sessions.active = Some(owner);
    state.chat_sessions.binding = state.auth.owner_identity();
    remember_active(state);
    advance(state);
    Ok(true)
}

/// Opening a listed chat from an untouched New chat takes that tab's place
/// instead of leaving an empty "New chat" tab beside it.
pub(crate) fn open_in_place(state: &mut AppState, chat: usize) -> Result<bool, &'static str> {
    let outgoing = state
        .chat_sessions
        .active
        .filter(|_| chat != 0 && untouched_new_chat(state));
    let changed = activate(state, chat)?;
    if let Some(owner) = outgoing.filter(|owner| state.chat_sessions.active != Some(*owner)) {
        if let Some(entry) = state
            .chat_sessions
            .entries
            .iter_mut()
            .find(|entry| entry.owner == owner)
        {
            entry.open = false;
        }
    }
    Ok(changed)
}

/// The active tab is a New chat nobody has typed, attached or sent in.
fn untouched_new_chat(state: &AppState) -> bool {
    let Some(owner) = state.chat_sessions.active else {
        return false;
    };
    state
        .chat_sessions
        .entries
        .iter()
        .find(|entry| entry.owner == owner)
        .is_some_and(|entry| untouched_new_chat_buffer(state, entry, &state.chat))
}

fn untouched_new_chat_buffer(state: &AppState, entry: &Entry, chat: &ChatState) -> bool {
    entry.key.chat == 0
        && entry.admission.is_none()
        && chat.selected_chat == 0
        && chat.messages.is_empty()
        && !private_buffer(chat)
        && chat.draft_activity.accepts(&entry.initial_edit)
        && !super::pending_send::pending_for_owner(state, entry.owner)
}

/// Matching durable admission moves the same stable editor owner exactly once.
/// This function does not clear input or manufacture a canonical conversation.
pub(crate) fn materialize(state: &mut AppState, old_chat: i64, new_chat: i64, title: &str) -> bool {
    if old_chat != 0 || new_chat <= 0 || state.chat.selected_chat as i64 != old_chat {
        return false;
    }
    let Some(key) = Key::capture(state, 0) else {
        return false;
    };
    let Some(owner) = state.chat_sessions.active else {
        return false;
    };
    if state.chat_sessions.entries.iter().any(|e| {
        e.owner != owner
            && e.key.runtime == key.runtime
            && e.key.principal == key.principal
            && e.key.chat as i64 == new_chat
    }) {
        return false;
    }
    let Some(entry) = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == owner && e.key == key)
    else {
        return false;
    };
    entry.key.chat = new_chat as usize;
    entry.title = title.into();
    state.chat.selected_chat = new_chat as usize;
    true
}

/// Register proof BEFORE clearing this exact pending ticket. This does not
/// admit backend authority and is not reconstructed from selected chat integers.
pub(crate) fn record_admission(
    state: &mut AppState,
    owner: EditorOwner,
    ticket: &Edit,
    retained: &crate::features::run_view::RetainedSubmission,
    started: &kanto_contracts::runs::StartedAgentRun,
) -> bool {
    if !matching_start(retained.chat_id, started) {
        return false;
    }
    let Some(binding) = retained.binding.as_ref().filter(|b| b.is_valid()) else {
        return false;
    };
    let active = state.chat_sessions.active == Some(owner);
    let Some(entry) = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == owner && e.key.belongs_to(binding))
    else {
        return false;
    };
    let pending_matches = if active {
        state.chat.pending_submission.as_ref() == Some(ticket)
    } else {
        entry.snapshot.as_ref().is_some_and(|s| {
            s.binding.as_ref() == Some(binding)
                && s.chat.pending_submission.as_ref() == Some(ticket)
        })
    };
    if !pending_matches || entry.key.chat as i64 != retained.chat_id {
        return false;
    }
    entry.admission = Some(Admission {
        ticket: ticket.clone(),
        binding: binding.clone(),
        requested_chat: retained.chat_id,
        run_id: started.run_id.clone(),
        chat_id: started.chat_id,
        run_unavailable: false,
    });
    true
}

/// Releases the reclamation hold without discarding the original admission proof.
pub(crate) fn mark_run_unavailable(state: &mut AppState, chat_id: i64, run_id: &str) {
    let Some(owner) = state.chat_sessions.active else {
        return;
    };
    let Some(key) = Key::capture(state, chat_id as usize) else {
        return;
    };
    if let Some(admission) = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|entry| entry.owner == owner && entry.key == key)
        .and_then(|entry| entry.admission.as_mut())
        .filter(|admission| admission.chat_id == chat_id && admission.run_id == run_id)
    {
        admission.run_unavailable = true;
    }
}

pub(crate) fn matches_admission<B: Clone + Into<OwnerIdentity>>(
    state: &AppState,
    owner: EditorOwner,
    ticket: &Edit,
    binding: &B,
    requested_chat: i64,
    started: &kanto_contracts::runs::StartedAgentRun,
) -> bool {
    let binding: OwnerIdentity = binding.clone().into();
    state
        .chat_sessions
        .entries
        .iter()
        .find(|e| {
            e.owner == owner && e.key.belongs_to(&binding) && e.key.chat as i64 == started.chat_id
        })
        .and_then(|e| e.admission.as_ref())
        .is_some_and(|a| {
            a.ticket == *ticket
                && a.binding == binding
                && a.requested_chat == requested_chat
                && a.chat_id == started.chat_id
                && a.run_id == started.run_id
        })
}

pub(crate) fn matching_start(
    requested_chat: i64,
    started: &kanto_contracts::runs::StartedAgentRun,
) -> bool {
    started.chat_id > 0
        && !started.run_id.is_empty()
        && (requested_chat == 0 || requested_chat == started.chat_id)
}

fn original_chat<'a>(
    state: &'a AppState,
    owner: EditorOwner,
    ticket: &Edit,
) -> Option<&'a ChatState> {
    let entry = state
        .chat_sessions
        .entries
        .iter()
        .find(|e| e.owner == owner)?;
    let chat = if state.chat_sessions.active == Some(owner) {
        &state.chat
    } else {
        &entry.snapshot.as_ref()?.chat
    };
    (chat.pending_submission.as_ref() == Some(ticket)).then_some(chat)
}
fn original_chat_mut<'a>(
    state: &'a mut AppState,
    owner: EditorOwner,
    ticket: &Edit,
) -> Option<&'a mut ChatState> {
    let chat = if state.chat_sessions.active == Some(owner) {
        &mut state.chat
    } else {
        &mut state
            .chat_sessions
            .entries
            .iter_mut()
            .find(|e| e.owner == owner)?
            .snapshot
            .as_mut()?
            .chat
    };
    (chat.pending_submission.as_ref() == Some(ticket)).then_some(chat)
}
pub(super) fn send_unchanged(state: &AppState, send: &super::pending_send::Send) -> bool {
    original_chat(state, send.owner, &send.ticket).is_some_and(|chat| {
        chat.draft_activity.accepts(&send.edit)
            && chat.attachment_epoch == send.epoch
            && (!send.clears || chat.input == send.retained.prompt)
            && (!send.clears || chat.attachments == send.retained.attachments)
    })
}
pub(super) fn refuse_send(
    state: &mut AppState,
    owner: EditorOwner,
    ticket: &Edit,
    model_unavailable: Option<(String, String)>,
) {
    if let Some(chat) = original_chat_mut(state, owner, ticket) {
        chat.pending_submission = None;
        chat.pending_run_chat_id = None;
        chat.run_activity = None;
        // The refusal speaks through the one toast, never a line in the
        // layout; a gone model opens the picker instead.
        chat.submission_notice = None;
        if model_unavailable.is_some() {
            chat.model_unavailable = model_unavailable;
        }
    }
}
/// The runtime refused a send because its account is signed out; Retry waits
/// until that account is signed in again. `saved`: the runtime kept the
/// message in its chat, with "<Provider> is signed out" under it, so it leaves
/// the composer if it is still what was sent, and a new chat opens on it.
/// `None` (a message with files): the composer keeps it. Nothing is restored,
/// so the composer never empties and fills again.
pub(super) fn refuse_signed_out(
    state: &mut AppState,
    send: &super::pending_send::Send,
    account_id: &str,
    saved: Option<kanto_contracts::runs::submissions::UnsentMessage>,
) {
    let unchanged = send.clears && send_unchanged(state, send);
    refuse_send(state, send.owner, &send.ticket, None);
    mark_signed_out(state, account_id);
    let Some(saved) = saved else {
        return;
    };
    let active = state.chat_sessions.active == Some(send.owner);
    let Some(entry) = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == send.owner)
    else {
        return;
    };
    let new_chat = send.retained.chat_id == 0 && entry.key.chat == 0 && saved.chat_id > 0;
    if new_chat {
        entry.key.chat = saved.chat_id as usize;
    }
    let chat = if active {
        Some(&mut state.chat)
    } else {
        entry.snapshot.as_mut().map(|snapshot| &mut snapshot.chat)
    };
    if let Some(chat) = chat {
        if new_chat && chat.selected_chat == 0 {
            chat.selected_chat = saved.chat_id as usize;
        }
        if unchanged {
            chat.clear_attachments();
        }
    }
    if new_chat {
        crate::features::projects::state::invalidate_chat_list_epoch(state);
        if !state
            .projects
            .chats
            .iter()
            .any(|chat| chat.id == saved.chat_id as usize)
        {
            let title = send
                .retained
                .prompt
                .lines()
                .next()
                .unwrap_or_default()
                .trim();
            state.projects.chats.insert(
                0,
                crate::features::conversations::state::SidebarChat {
                    id: saved.chat_id as usize,
                    title: title.chars().take(80).collect(),
                    project_id: send.pinned_project,
                },
            );
        }
    }
    if unchanged {
        edit(state, send.owner, String::new());
    }
}

/// The runtime just said this account can't run.
pub(crate) fn mark_signed_out(state: &mut AppState, account_id: &str) {
    if let Some(account) = state
        .auth
        .accounts
        .iter_mut()
        .find(|a| !account_id.is_empty() && a.id == account_id)
    {
        account.credential_present = false;
    }
}

/// A Retry on a kept message settled, wherever its chat now is.
pub(crate) fn end_unsent_retry(state: &mut AppState, message_id: i64) {
    let snapshots = state
        .chat_sessions
        .entries
        .iter_mut()
        .filter_map(|e| e.snapshot.as_mut())
        .map(|snapshot| &mut snapshot.chat);
    for chat in std::iter::once(&mut state.chat).chain(snapshots) {
        if chat.unsent_retry == Some(message_id) {
            chat.unsent_retry = None;
        }
    }
}
/// An accepted original can settle only its retained owner and native ticket,
/// even after reauthentication/Close. It never publishes into another editor.
pub(crate) fn finish_send(
    state: &mut AppState,
    send: &super::pending_send::Send,
    admission: &kanto_contracts::runs::submissions::ComposerAdmission,
) -> bool {
    use kanto_contracts::runs::submissions::{ComposerDraftDisposition, ComposerStartup};
    let Some(binding) = send.retained.binding.as_ref() else {
        return false;
    };
    let started = &admission.receipt.run;
    if admission.receipt.reference.runtime_id != binding.runtime_id
        || !admission.receipt.reference.is_valid()
        || admission.receipt.user_message_id <= 0
        || admission.receipt.accepted_at <= 0
        || !matching_start(send.retained.chat_id, started)
    {
        return false;
    }
    let Some(entry) = state
        .chat_sessions
        .entries
        .iter()
        .find(|e| e.owner == send.owner && e.key.belongs_to(binding))
    else {
        return false;
    };
    if entry.key.chat as i64 != send.retained.chat_id
        || original_chat(state, send.owner, &send.ticket).is_none()
    {
        return false;
    }
    let collision = state.chat_sessions.entries.iter().any(|e| {
        e.owner != send.owner && e.key.belongs_to(binding) && e.key.chat as i64 == started.chat_id
    });
    let unchanged = !collision && send.clears && send_unchanged(state, send);
    let clear_text = unchanged
        && matches!(
            admission.receipt.draft,
            ComposerDraftDisposition::Consumed { .. }
        );
    let active = state.chat_sessions.active == Some(send.owner);
    let entry = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == send.owner)
        .unwrap();
    entry.admission = Some(Admission {
        ticket: send.ticket.clone(),
        binding: binding.clone(),
        requested_chat: send.retained.chat_id,
        chat_id: started.chat_id,
        run_id: started.run_id.clone(),
        run_unavailable: false,
    });
    if entry.key.chat == 0 && !collision {
        entry.key.chat = started.chat_id as usize;
        entry.title = started.title.clone();
    }
    let chat = if active {
        &mut state.chat
    } else {
        &mut entry.snapshot.as_mut().unwrap().chat
    };
    chat.queue.admitted(
        &admission.receipt.reference,
        &started.run_id,
        admission.startup,
    );
    chat.pending_submission = None;
    chat.pending_run_chat_id = None;
    chat.live_failed_run = None;
    chat.run_activity = None;
    if send.retained.chat_id == 0 && !collision {
        chat.selected_chat = started.chat_id as usize;
    }
    // Keep the accepted message and its run on screen until the transcript
    // reloads, so the chat never flashes back to empty in between.
    if !collision
        && chat.selected_chat as i64 == started.chat_id
        && admission.startup != ComposerStartup::BoundaryFailed
    {
        chat.messages
            .push(crate::features::conversations::state::ChatMessage {
                plan_request: false,
                id: usize::MAX,
                role: crate::features::conversations::state::MessageRole::User,
                content: send.retained.prompt.clone(),
                attachments: send.retained.attachments.clone(),
                tool: None,
                persisted: false,
                reminder_names: Vec::new(),
            });
        chat.pending_run_chat_id = Some(started.chat_id);
        chat.run_activity = Some("Thinking".into());
    }
    if clear_text {
        chat.input.clear();
    }
    if unchanged {
        chat.clear_attachments();
    }
    // A normal accepted send shows nothing.
    chat.submission_notice = if collision {
        Some("Your message was sent in another tab.".into())
    } else if admission.startup == ComposerStartup::BoundaryFailed {
        Some("Message sent. The run is waiting to start.".into())
    } else {
        None
    };
    if !collision {
        if let Some(old) = send.old_workspace.as_ref().filter(|old| {
            old.owner == Some(send.owner)
                && old.runtime_id == binding.runtime_id
                && old.principal_id == binding.principal_id
        }) {
            // Saving the draft changes its chat id, not its mounted workspace.
            // Do this before rendering or waiting for the project snapshot.
            state.workspace.accepted(
                old,
                crate::features::workspace::Scope {
                    chat_id: started.chat_id,
                    ..old.clone()
                },
            );
        }
    }
    !collision
}

pub(super) fn queue_rejected(
    state: &mut AppState,
    owner: EditorOwner,
    reference: &kanto_contracts::runs::submissions::ComposerSubmissionReference,
) {
    let chat = if state.chat_sessions.active == Some(owner) {
        Some(&mut state.chat)
    } else {
        state
            .chat_sessions
            .entries
            .iter_mut()
            .find(|entry| entry.owner == owner)
            .and_then(|entry| entry.snapshot.as_mut())
            .map(|snapshot| &mut snapshot.chat)
    };
    if let Some(chat) = chat {
        chat.queue.rejected(reference);
    }
}

/// Native input events have a stable owner even when delivered after tab switch.
/// Updating the original private buffer is not a backend effect or a read grant.
pub(crate) fn edit(state: &mut AppState, owner: EditorOwner, value: String) {
    synchronize(state);
    if state.chat_sessions.active == Some(owner) {
        state.chat.input = value;
        state.chat.draft_activity.edited();
    } else if let Some(snapshot) = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == owner)
        .and_then(|e| e.snapshot.as_mut())
    {
        snapshot.chat.input = value;
        snapshot.chat.draft_activity.edited();
    }
}
pub(crate) fn composition(state: &mut AppState, owner: EditorOwner, active: bool) {
    synchronize(state);
    if state.chat_sessions.active == Some(owner) {
        state.chat.draft_activity.composition(active);
    } else if let Some(snapshot) = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == owner)
        .and_then(|e| e.snapshot.as_mut())
    {
        snapshot.chat.draft_activity.composition(active);
    }
}

/// A settled run cannot accept answers, even in a closed chat.
#[cfg(target_arch = "wasm32")]
pub(crate) fn settle_run_questions(state: &mut AppState, run_id: &str) {
    let Some(owner) = state.auth.owner_identity() else {
        return;
    };
    if state
        .chat_sessions
        .active_key()
        .is_some_and(|key| key.belongs_to(&owner))
    {
        state
            .chat
            .question_drafts
            .retain(|_, (question, _)| question.run_id != run_id);
    }
    for entry in &mut state.chat_sessions.entries {
        if entry.key.belongs_to(&owner) {
            if let Some(snapshot) = &mut entry.snapshot {
                snapshot
                    .chat
                    .question_drafts
                    .retain(|_, (question, _)| question.run_id != run_id);
            }
        }
    }
}

/// A denied transcript read retires only that resource's received private facts.
pub(crate) fn revoke(state: &mut AppState, key: &Key) {
    if state.chat_sessions.active_key() == Some(key) {
        state.chat.question_drafts.clear();
        clear_rendered(&mut state.chat);
    }
    for entry in state
        .chat_sessions
        .entries
        .iter_mut()
        .filter(|e| e.key == *key)
    {
        if let Some(snapshot) = &mut entry.snapshot {
            snapshot.chat.question_drafts.clear();
            clear_rendered(&mut snapshot.chat);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Close {
    Unchanged,
    Closed,
    Switched(usize),
}

pub(crate) fn close(state: &mut AppState, owner: EditorOwner) -> Result<Close, &'static str> {
    if let Some(reason) = blocker(state) {
        return Err(reason);
    }
    let binding = state
        .auth
        .owner_identity()
        .ok_or("Reconnect before changing chat tabs.")?;
    let entry = state
        .chat_sessions
        .entries
        .iter()
        .find(|e| e.owner == owner && e.key.belongs_to(&binding))
        .ok_or("This tab is for another machine or account.")?;
    if !entry.open {
        return Ok(Close::Unchanged);
    }
    let next = if state.chat_sessions.active == Some(owner) {
        state
            .chat_sessions
            .entries
            .iter()
            .rev()
            .find(|e| e.open && e.owner != owner && e.key.belongs_to(&binding))
            .map(|e| e.key.chat)
            .or(Some(0))
    } else {
        None
    };
    // Closing the sole unsent draft leaves it selected: never synthesize another.
    if next == Some(entry.key.chat) {
        return Ok(Close::Unchanged);
    }
    if let Some(chat) = next {
        activate(state, chat)?;
    }
    state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == owner)
        .unwrap()
        .open = false;
    reclaim_closed(state);
    Ok(next.map_or(Close::Closed, Close::Switched))
}

/// Edit tickets and attachment epochs of every open editor for this owner. The
/// server draft sync compares them, so equal text after a native edit is not a
/// matching acknowledgement ticket.
pub(super) fn editor_edits(state: &AppState) -> Vec<(EditorOwner, Edit, u64)> {
    let Some(binding) = state.auth.owner_identity() else {
        return Vec::new();
    };
    state
        .chat_sessions
        .entries
        .iter()
        .filter(|e| e.key.belongs_to(&binding))
        .filter_map(|entry| {
            let chat = if state.chat_sessions.active == Some(entry.owner) {
                &state.chat
            } else {
                &entry.snapshot.as_ref()?.chat
            };
            Some((
                entry.owner,
                chat.draft_activity.edit.clone(),
                chat.attachment_epoch,
            ))
        })
        .collect()
}

/// Access owner calls after a deliberate selection or matched authoritative
/// restore, before applying source edit identities. This is intent only.
pub(crate) fn remember_access_intent(
    state: &mut AppState,
    scope: kanto_contracts::runs::access::AccessScope,
) {
    let Some(owner) = super::active_owner(state) else {
        return;
    };
    if let Some(entry) = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == owner)
    {
        entry.access_intent = Some(scope);
    }
}
/// Drops the active editor's access intent, so the chat follows its
/// project's remembered access again (an empty chat moved to a new project).
pub(crate) fn forget_access_intent(state: &mut AppState) {
    let Some(owner) = super::active_owner(state) else {
        return;
    };
    if let Some(entry) = state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|e| e.owner == owner)
    {
        entry.access_intent = None;
    }
}
pub(crate) fn retained_access_intent(
    state: &AppState,
) -> Option<kanto_contracts::runs::access::AccessScope> {
    let owner = super::active_owner(state)?;
    state
        .chat_sessions
        .entries
        .iter()
        .find(|e| e.owner == owner)?
        .access_intent
}

#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod tests;
