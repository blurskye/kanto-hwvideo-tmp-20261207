//! Chat-local access preferences; the backend checks permissions.
use crate::{
    features::{draft::Edit, run_view},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::{conversations::ConversationConnection, projects::ProjectConnection};
#[cfg(test)]
use kanto_contracts::identity::SessionBinding;
use kanto_contracts::{
    conversations::sessions::ChatRuntimeSelection,
    runs::{access::AccessScope, AgentChatIntent},
};

#[derive(Clone, PartialEq, Eq)]
struct Key {
    runtime: String,
    principal: String,
    owner: Option<u64>,
    chat_id: i64,
}
#[derive(Clone)]
struct Preference {
    key: Key,
    scope: Option<AccessScope>,
    revision: Edit,
    pending: Option<Edit>,
    error: Option<String>,
}
#[derive(Clone, Copy)]
pub(crate) struct Store(Signal<Vec<Preference>>);

pub(crate) fn provide() -> Store {
    let store = Store(use_signal(Vec::new));
    use_context_provider(|| store);
    store
}

fn key(state: &AppState) -> Option<Key> {
    let binding = state.auth.owner_identity()?;
    let owner = crate::features::chat_sessions::active_owner(state);
    Some(Key {
        runtime: binding.runtime_id.clone(),
        principal: binding.principal_id.clone(),
        owner,
        chat_id: if owner.is_some() {
            0
        } else {
            state.chat.selected_chat as i64
        },
    })
}

impl Store {
    pub(crate) fn blocks_retirement(self) -> bool {
        !self.0.try_read().is_ok_and(|entries| {
            entries
                .iter()
                .all(|p| p.pending.is_none() && p.error.is_none())
        })
    }
    pub fn trigger_label(self, state: &AppState) -> Option<&'static str> {
        if state.chat.runtime_unread {
            return None;
        }
        let (scope, pending, _) = self.view(state);
        // An explicit choice does not need to wait for the device default.
        scope.map(label).or_else(|| (!pending).then_some("Access"))
    }
    pub fn view(self, state: &AppState) -> (Option<AccessScope>, bool, Option<String>) {
        use crate::features::settings::general_preferences::default_access;
        let Some(key) = key(state) else {
            return (None, true, None);
        };
        let entries = self.0.read();
        if let Some(p) = entries.iter().find(|p| p.key == key) {
            // A new chat picked by hand keeps its pick; one only restored
            // follows its project's remembered access, even when that arrives late.
            let fallback = || {
                if state.chat.selected_chat == 0 {
                    remembered_or_default(state)
                } else {
                    default_access()
                }
            };
            (
                p.scope.or_else(fallback),
                p.pending.is_some(),
                p.error.clone(),
            )
        } else if state.chat.selected_chat == 0 {
            // Reauth/root-store replacement can lose the ephemeral store,
            // not the same private owner's deliberate next-send intent.
            let scope = crate::features::chat_sessions::retained_access_intent(state);
            (scope.or_else(|| remembered_or_default(state)), false, None)
        } else {
            (None, true, None)
        }
    }
    /// Drops a chat's settled entry; one still saving stays.
    fn forget(mut self, key: &Key) {
        self.0
            .write()
            .retain(|p| &p.key != key || p.pending.is_some());
    }
    fn update(
        mut self,
        key: Key,
        scope: Option<AccessScope>,
        pending: Option<Edit>,
        error: Option<String>,
    ) {
        let mut entries = self.0.write();
        if let Some(entry) = entries.iter_mut().find(|p| p.key == key) {
            *entry = Preference {
                key,
                scope,
                revision: Edit::default(),
                pending,
                error,
            };
        } else {
            entries.push(Preference {
                key,
                scope,
                revision: Edit::default(),
                pending,
                error,
            });
        }
    }
}

#[derive(Clone)]
pub(crate) struct RestoreToken {
    key: Key,
    revision: Option<Edit>,
}

/// Capture BEFORE loading chat runtime preferences. A late pre-edit response must
/// not overwrite a newer manual scope, even after that scope's save settled.
pub(crate) fn capture_restore(app: Signal<AppState>) -> Option<RestoreToken> {
    let store = try_consume_context::<Store>()?;
    let key = key(&app.peek())?;
    let revision = store
        .0
        .peek()
        .iter()
        .find(|p| p.key == key)
        .map(|p| p.revision.clone());
    Some(RestoreToken { key, revision })
}

/// Caller supplies the source and pre-await token, not today's selected chat.
pub(crate) fn restore(
    source: &run_view::Source,
    token: Option<RestoreToken>,
    saved: Option<&ChatRuntimeSelection>,
) {
    if !source.current() || saved.is_some_and(|view| view.chat_id != source.chat_id) {
        return;
    }
    let (Some(store), Some(token)) = (try_consume_context::<Store>(), token) else {
        return;
    };
    if key(&source.app.peek()).as_ref() != Some(&token.key) {
        return;
    }
    {
        let entries = store.0.peek();
        let current = entries.iter().find(|p| p.key == token.key);
        if current.is_some_and(|p| p.pending.is_some())
            || current.map(|p| &p.revision) != token.revision.as_ref()
        {
            return;
        }
    }
    // Missing preference defaults only NEW intent; never reinterpret a past run.
    let scope = saved
        .and_then(|view| view.access_scope)
        .or_else(|| crate::features::chat_sessions::retained_access_intent(&source.app.peek()));
    if let Some(scope) = scope {
        let mut app = source.app;
        app.with_mut(|state| crate::features::chat_sessions::remember_access_intent(state, scope));
    }
    // A confirmed absence follows the device default at send time, including
    // when the device preference finishes loading after this read.
    store.update(token.key, scope, None, None);
}

pub(crate) fn capture(app: Signal<AppState>) -> Result<AccessScope, String> {
    let store = try_consume_context::<Store>().ok_or("Access can't be changed per chat yet.")?;
    let state = app.peek();
    if state.auth.owner_identity().is_none() {
        return Err("Connect to the machine before sending.".into());
    }
    if state.chat.runtime_unread {
        return Err("Wait for this chat's access settings.".into());
    }
    let (scope, pending, error) = store.view(&state);
    if let Some(error) = error {
        return Err(error);
    }
    if pending {
        return Err("Wait for access selection to be saved.".into());
    }
    scope.ok_or_else(|| "Wait for your default access setting.".into())
}

pub(crate) fn bind_intent(
    app: Signal<AppState>,
    intent: &mut AgentChatIntent,
) -> Result<(), String> {
    intent.access_scope = capture(app)?;
    let store = consume_context::<Store>();
    let key = key(&app.peek()).ok_or("Connect before sending.")?;
    let exists = store.0.peek().iter().any(|p| p.key == key);
    if !exists {
        store.update(key, Some(intent.access_scope), None, None);
    }
    Ok(())
}

pub(crate) fn blocked(app: Signal<AppState>) -> bool {
    // An absent provider leaves the legacy composer explicitly unavailable; it
    // must not imply that its Project-only default is bound to legacy requests.
    try_consume_context::<Store>().is_some() && capture(app).is_err()
}

pub(crate) fn select(app: Signal<AppState>, scope: AccessScope) {
    let Some(store) = try_consume_context::<Store>() else {
        return;
    };
    let state = app.peek();
    if state.chat.loading_chat
        || state.chat.runtime_unread
        || state.chat.conversation_pending
        || state.chat.draft_activity.composing
        || state.chat.pending_submission.is_some()
        || state.chat.pending_run_chat_id.is_some()
        || state.projects.pending.is_some()
    {
        return;
    }
    let Some(key) = key(&state) else { return };
    let (_, pending, _) = store.view(&state);
    if pending {
        return;
    }
    let chat_id = state.chat.selected_chat as i64;
    drop(state);
    remember(app, scope);
    if chat_id <= 0 {
        let mut app = app;
        app.with_mut(|state| crate::features::chat_sessions::remember_access_intent(state, scope));
        store.update(key, Some(scope), None, None);
        return;
    }
    let ticket = Edit::default();
    store.update(key.clone(), Some(scope), Some(ticket.clone()), None);
    let source = run_view::capture(app);
    source.clone().spawn(async move {
        let result = async {
            source.revalidate().await?;
            source.endpoint()?.save_chat_access(chat_id, scope).await
        }
        .await;
        finish_selection(&source, store, key, &ticket, scope, result);
        // A failure stays on the store to hold sends; no draft/attachment mutation or retry.
    });
}

/// What a new chat in the current project (none = Chat) starts with: the
/// access last picked there, else the "New chats start with" default.
/// Read live, so a new chat not picked by hand follows the list when it loads.
/// None until the owner's list is read or its read failed: `capture` then
/// holds the send ("Wait for your default access setting."), never wider.
pub(crate) fn remembered_or_default(state: &AppState) -> Option<AccessScope> {
    use crate::features::settings::general_preferences::default_access;
    let owner = crate::features::projects::state::access_owner(state);
    let remembered = &state.projects.remembered;
    if !remembered.ready(owner.as_ref()) {
        return None;
    }
    remembered
        .get(owner.as_ref(), state.projects.selected_id.as_deref())
        .or_else(default_access)
}

/// Remembers a pick for the chat's project (none = Chat): new chats there
/// start with it. The local copy changes at once; a failed save stays quiet.
fn remember(mut app: Signal<AppState>, scope: AccessScope) {
    let (project, owner) = {
        let state = app.peek();
        let owner = crate::features::projects::state::access_owner(&state);
        (state.projects.selected_id.clone(), owner)
    };
    let Some(owner) = owner else { return };
    app.with_mut(|state| {
        state
            .projects
            .remembered
            .set(owner, project.as_deref(), scope)
    });
    let source = run_view::capture(app);
    source.clone().spawn(async move {
        if let Ok(endpoint) = source.owner_endpoint() {
            let _ = endpoint.remember_access(project.as_deref(), scope).await;
        }
    });
}

/// An empty new chat moved into another project drops its pick and follows
/// that project's remembered access (or the default), as a new chat there would.
pub(crate) fn follow_project(app: Signal<AppState>, store: Option<Store>) {
    let Some(store) = store else { return };
    let key = {
        let state = app.peek();
        if state.chat.selected_chat != 0 {
            return;
        }
        key(&state)
    };
    let Some(key) = key else { return };
    let mut app = app;
    app.with_mut(crate::features::chat_sessions::forget_access_intent);
    store.forget(&key);
}

fn finish_selection(
    source: &run_view::Source,
    store: Store,
    key: Key,
    ticket: &Edit,
    scope: AccessScope,
    result: Result<(), kanto_client::connection::ClientError>,
) {
    let current = store.0.try_peek().is_ok_and(|entries| {
        entries
            .iter()
            .any(|p| p.key == key && p.pending.as_ref() == Some(ticket))
    });
    if !current {
        return;
    }
    let error = selection_error(source.current(), result);
    if error.is_none() {
        let mut app = source.app;
        app.with_mut(|state| crate::features::chat_sessions::remember_access_intent(state, scope));
    }
    if let Some(message) = &error {
        crate::features::notice::show(source.app, message.clone());
    }
    store.update(key, Some(scope), None, error);
}

fn selection_error(
    current: bool,
    result: Result<(), kanto_client::connection::ClientError>,
) -> Option<String> {
    (!current || result.is_err()).then(|| "Couldn't change access".into())
}

#[cfg(test)]
mod action_tests {
    #[test]
    fn failed_change_has_safe_feedback_until_recovery() {
        use kanto_client::connection::ClientError;
        assert_eq!(
            super::selection_error(true, Err(ClientError::Offline)).as_deref(),
            Some("Couldn't change access")
        );
        assert!(super::selection_error(true, Ok(())).is_none());
        assert!(super::selection_error(false, Ok(())).is_some());
    }
}

pub(crate) fn label(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::ReadOnly => "Read only",
        AccessScope::WorkspaceWrite => "Workspace write",
        AccessScope::AutoReview => "Auto-review",
        AccessScope::FullAccess => "Full access",
    }
}

#[cfg(test)]
mod tests;
