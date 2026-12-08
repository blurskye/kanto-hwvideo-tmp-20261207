//! Retained editor identities and desktop chat tabs; mobile shows one conversation.
mod cache;
mod editors;
pub(crate) mod pending_send;
pub(crate) mod shared_draft;
pub(crate) mod state;
mod tabs;
use crate::models::AppState;
pub(crate) use cache::save_authorized;
use dioxus::prelude::*;
pub(crate) use editors::MessageEditors;
pub(crate) use state::{
    forget_access_intent, remember_access_intent, retained_access_intent, EditorOwner, Key, State,
};
pub(crate) use tabs::{close_current_tab, move_current_tab, strip_len, ChatTabs};

/// Above shell/layout/Settings so editors are not disposed by route changes.
pub(crate) fn provide(app: Signal<AppState>) {
    use_hook(move || prepare(app));
    use_effect(move || {
        let _ = app.read().auth.owner_identity();
        prepare(app);
    });
    shared_draft::provide(app);
    pending_send::provide(app);
}

/// Also called synchronously before a ChatSurface render/navigation/send: an
/// authority effect alone must not permit one frame of another owner's content.
pub(crate) fn prepare(mut app: Signal<AppState>) {
    let needed = {
        let state = app.peek();
        state.chat_sessions.needs_synchronization(&state)
    };
    if needed {
        clear_live();
        crate::primitives::focus::current().invalidate();
        app.with_mut(state::synchronize);
        shared_draft::rebind(app);
    }
}

pub(crate) fn active_owner(app: &AppState) -> Option<EditorOwner> {
    let key = Key::capture(app, app.chat.selected_chat)?;
    (app.chat_sessions.active_key() == Some(&key))
        .then_some(app.chat_sessions.active?)
        .filter(|_| {
            app.chat_sessions
                .entries
                .iter()
                .any(|e| Some(e.owner) == app.chat_sessions.active && e.open)
        })
}

pub(crate) fn select(mut app: Signal<AppState>, owner: EditorOwner) {
    prepare(app);
    let target = {
        let state = app.peek();
        let Some(binding) = state.auth.owner_identity() else {
            return;
        };
        state
            .chat_sessions
            .entries
            .iter()
            .find(|e| e.owner == owner && e.key.belongs_to(&binding))
            .map(|e| e.key.chat)
    };
    if let Some(chat) = target {
        if chat == 0 {
            crate::features::conversations::start_new_chat(app);
        } else {
            crate::features::conversations::load_chat_by_id(app, chat);
        }
        if active_owner(&app.peek()) == Some(owner) {
            app.write().ui.sidebar_open = false;
        }
    }
}

pub(crate) fn close(mut app: Signal<AppState>, owner: EditorOwner) -> bool {
    prepare(app);
    let blocker = state::blocker(&app.peek());
    if let Some(error) = blocker {
        crate::features::notice::show(app, error);
        return false;
    }
    if active_owner(&app.peek()) == Some(owner) {
        freeze_live(app);
    }
    let result = app.with_mut(|state| state::close(state, owner));
    match result {
        Ok(state::Close::Switched(chat)) => {
            crate::primitives::focus::current().invalidate();
            if chat > 0 {
                crate::features::conversations::reload_selected_chat(app);
            }
            true
        }
        Ok(state::Close::Closed) => true,
        Ok(state::Close::Unchanged) => false,
        Err(error) => {
            crate::features::notice::show(app, error);
            false
        }
    }
}

/// Preserve the received tail in its original view, without claiming durability.
pub(crate) fn freeze_live(mut app: Signal<AppState>) {
    let Some(mut live) = try_consume_context::<Signal<crate::features::live_run::LiveRun>>() else {
        return;
    };
    let tail = std::mem::take(&mut *live.write());
    if !tail.content.is_empty() && tail.chat_id == app.peek().chat.selected_chat as i64 {
        app.with_mut(|state| {
            if let Some(message) = state
                .chat
                .messages
                .iter_mut()
                .find(|m| m.id == tail.message_id)
            {
                message.content.push_str(&tail.content);
            }
        });
    }
}
pub(crate) fn clear_live() {
    if let Some(mut live) = try_consume_context::<Signal<crate::features::live_run::LiveRun>>() {
        *live.write() = Default::default();
    }
}

/// Transcript/reading/workspace owners may key retained view state with this ID.
/// It is stable across unsent→durable and reconnect, not an async reply permit.
pub(crate) fn owner_key(state: &AppState) -> Option<String> {
    active_owner(state).map(|owner| format!("chat-editor-{owner}"))
}
