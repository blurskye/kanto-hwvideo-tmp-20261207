//! Root conversation navigation; chat sessions retain local buffers, not authority.
pub(crate) mod botchat;
pub(crate) mod browse;
pub(crate) mod composer;
pub(crate) mod history;
pub(crate) mod menu;
pub(crate) mod navigation;
pub(crate) mod organize;
pub(crate) mod plan;
pub(crate) mod queue;
pub(crate) mod run;
pub(crate) mod state;
pub(crate) mod subagent_bar;
pub(crate) mod todo_list;
pub(crate) mod transcript;
use super::{chat_sessions, run_view};
use crate::features::conversations::state::SidebarChat;
use crate::models::AppState;
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, conversations::ConversationConnection};

const FORK_FAILURE: &str = "Couldn't fork the chat.";
pub(crate) const OPEN_FAILURE: &str = "Couldn't open the chat.";

pub(crate) fn show_open_failure(app: Signal<AppState>) {
    crate::features::notice::show(app, OPEN_FAILURE);
}

pub(crate) fn fork(mut app: Signal<AppState>, through: i64) {
    chat_sessions::prepare(app);
    if chat_sessions::state::blocker(&app.peek()).is_some() {
        return;
    }
    let source = run_view::capture(app);
    crate::features::notice::withdraw(app, FORK_FAILURE);
    app.write().chat.conversation_pending = true;
    source.clone().spawn(async move {
        let result = async {
            let fork = source
                .endpoint()?
                .fork_chat(source.chat_id, through)
                .await?;
            if source.authority_current() {
                app.with_mut(|state| {
                    state.chat.conversation_pending = false;
                    crate::features::projects::state::invalidate_chat_list_epoch(state);
                    if !state
                        .projects
                        .chats
                        .iter()
                        .any(|chat| chat.id as i64 == fork.id)
                    {
                        state.projects.chats.insert(
                            0,
                            SidebarChat {
                                id: fork.id as usize,
                                title: fork.title,
                                project_id: fork.project_id.map(|id| id as usize),
                            },
                        );
                    }
                });
            }
            if source.current() {
                load_chat_by_id(app, fork.id as usize);
            }
            Ok::<_, ClientError>(())
        }
        .await;
        if result.is_err() && source.authority_current() {
            app.write().chat.conversation_pending = false;
            if source.current() {
                crate::features::notice::show(app, FORK_FAILURE);
            }
        }
    });
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    #[test]
    fn failed_fork_shows_one_toast() {
        fn root() -> Element {
            let relay = crate::features::authority_retirement::provide();
            crate::features::authority_retirement::provide_root_authority(&relay.capture());
            let app = use_signal(|| {
                let mut state = AppState::default();
                state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                    runtime_id: "a".repeat(32),
                    principal_id: "alice".into(),
                    session_id: "b".repeat(64),
                });
                state.chat.selected_chat = 7;
                chat_sessions::state::synchronize(&mut state);
                state
            });
            use_hook(move || fork(app, 17));
            rsx! { crate::features::notice::NoticeHost { app } }
        }
        let mut dom = VirtualDom::new(root);
        dom.rebuild_in_place();
        dom.render_immediate_to_vec();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("class=\"kanto-toast\"").count(), 1);
        assert!(html.contains("Couldn&#39;t fork the chat."), "{html}");
    }

    #[test]
    fn refused_new_chat_keeps_chat_runtime_bot_and_draft() {
        fn root() -> Element {
            let mut app = use_signal(AppState::default);
            for composing in [false, true] {
                app.with_mut(|state| {
                    state.chat.selected_chat = 42;
                    state.chat.input = "unsent draft".into();
                    state.chat.attachment_uploads = usize::from(!composing);
                    state.chat.draft_activity.composing = composing;
                    state.bots.pending_chat_bot = Some("original-bot".into());
                });
                let before = app.peek().clone();
                assert!(!try_start_new_chat(app));
                assert!(app.peek().chat == before.chat);
                assert!(app.peek().runtime == before.runtime);
                assert_eq!(
                    app.peek().bots.pending_chat_bot,
                    before.bots.pending_chat_bot
                );
            }
            rsx! {}
        }
        VirtualDom::new(root).rebuild_in_place();
    }
}

pub(crate) fn start_new_chat(app: Signal<AppState>) {
    try_start_new_chat(app);
}

/// True only when the new-chat destination is active and safe to change.
pub(crate) fn try_start_new_chat(mut app: Signal<AppState>) -> bool {
    if chat_sessions::state::blocker(&app.peek()).is_some() {
        return false;
    }
    if let Err(error) = navigate(app, 0, chat_sessions::state::activate) {
        crate::features::notice::show(app, error);
        return false;
    }
    app.peek().chat.selected_chat == 0
        && app.peek().chat_sessions.active_key()
            == chat_sessions::Key::capture(&app.peek(), 0).as_ref()
}

pub(crate) fn load_chat_by_id(mut app: Signal<AppState>, chat_id: usize) -> bool {
    if let Err(error) = try_load_chat_by_id(app, chat_id) {
        crate::features::notice::show(app, error);
        return false;
    }
    true
}

pub(crate) fn try_load_chat_by_id(
    app: Signal<AppState>,
    chat_id: usize,
) -> Result<(), &'static str> {
    load(app, chat_id, chat_sessions::state::activate, None)
}

/// Opens a chat picked from a list (sidebar, search, dashboard). An untouched
/// New chat tab gives its place to the chat instead of staying open beside it.
pub(crate) fn open_listed_chat(mut app: Signal<AppState>, chat_id: usize) -> bool {
    if let Err(error) = load(app, chat_id, chat_sessions::state::open_in_place, None) {
        crate::features::notice::show(app, error);
        return false;
    }
    true
}

/// Run a follow-up only after the authenticated transcript is installed and visible.
pub(crate) fn open_dashboard_chat(
    app: Signal<AppState>,
    chat_id: usize,
    phone_dashboard: Option<Signal<bool>>,
    opened: impl FnOnce() + 'static,
) -> Result<(), &'static str> {
    let activate: Activate = if phone_dashboard.is_some() {
        chat_sessions::state::activate
    } else {
        chat_sessions::state::open_in_place
    };
    let router = try_consume_context::<dioxus::router::RouterContext>();
    let viewport = try_consume_context::<crate::Viewport>();
    let frame_width = try_consume_context::<crate::features::workspace::FrameWidth>();
    let opened = move || {
        let layout = crate::routes::adaptive_layout(viewport);
        let phone = layout == crate::routes::AdaptiveLayout::Mobile;
        let visible = {
            let state = app.peek();
            let chat_route = router.is_none_or(|router| {
                matches!(
                    router.current::<crate::routes::AppRoute>(),
                    crate::routes::AppRoute::Chat {}
                )
            });
            chat_route
                && state.ui.active_modal.is_none()
                && crate::features::projects::editor::showing(&state).is_none()
                && !crate::features::workspace::replaces_conversation(&state, phone, frame_width)
                && phone_dashboard.map_or_else(
                    || {
                        !state.ui.desktop_scheduled
                            && !crate::features::workspace::tabs::showing(&state)
                    },
                    |dashboard| {
                        !state.ui.sidebar_open && dashboard.try_peek().is_ok_and(|open| !*open)
                    },
                )
        };
        if visible {
            opened();
        }
    };
    load(app, chat_id, activate, Some(Box::new(opened)))
}

type Activate = fn(&mut AppState, usize) -> Result<bool, &'static str>;

fn load(
    app: Signal<AppState>,
    chat_id: usize,
    activate: Activate,
    opened: Option<Box<dyn FnOnce()>>,
) -> Result<(), &'static str> {
    let changed = navigate(app, chat_id, activate)?;
    let retry_current = {
        let state = app.peek();
        state.chat.selected_chat == chat_id
            && !state.chat.loading_chat
            && chat_sessions::state::blocker(&state).is_none()
    };
    if chat_id > 0 && (changed || retry_current) {
        read_selected_chat(app, true, opened);
    }
    Ok(())
}

// Existing explicit Delete invalidates this legacy VIEW-cache address only.
// It is never loaded by navigation and contains no canonical application data.
// Parent should replace this remaining menu-only call with scoped invalidation.
fn transcript_scope(runtime_id: &str, chat_id: usize) -> String {
    format!("transcript::{runtime_id}::{chat_id}")
}

fn navigate(
    mut app: Signal<AppState>,
    chat_id: usize,
    activate: Activate,
) -> Result<bool, &'static str> {
    chat_sessions::prepare(app);
    // Repeated New/current-tab activation is a no-op even during IME/admission.
    let already_active = {
        let state = app.peek();
        state.chat.selected_chat == chat_id
            && chat_sessions::Key::capture(&state, chat_id).as_ref()
                == state.chat_sessions.active_key()
    };
    if already_active && !crate::features::workspace::tabs::showing(&app.peek()) {
        return Ok(false);
    }
    if let Some(error) = chat_sessions::state::blocker(&app.peek()) {
        return Err(error);
    }
    let changed = if already_active {
        false
    } else {
        chat_sessions::freeze_live(app);
        app.with_mut(|state| activate(state, chat_id))?
    };
    crate::features::projects::editor::show_chat(app);
    if app.peek().ui.desktop_scheduled {
        app.write().ui.desktop_scheduled = false;
    }
    if changed {
        crate::primitives::focus::current().invalidate();
    }
    Ok(changed)
}

fn denied(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Unauthorized | ClientError::Forbidden | ClientError::Rejected(401 | 403 | 404)
    )
}

fn transcript_rejected(error: &ClientError) -> bool {
    denied(error) || *error == ClientError::InvalidResponse
}

fn refresh_context_usage(source: &run_view::Source) {
    let mut app = source.app;
    let refresh = app.peek().chat.history.generation.clone();
    let source = source.clone();
    source.clone().spawn(async move {
        let current =
            || source.transcript_current() && app.peek().chat.history.generation == refresh;
        let result = history::quiet_read(current, || async {
            source
                .transcript_endpoint()?
                .load_chat_context_usage(source.chat_id)
                .await
        })
        .await;
        if current() {
            if let Ok(usage) = result {
                app.write().chat.context_usage = usage;
            }
        }
    });
}

/// Revalidate the selected resource without replacing its unsent editor owner.
/// Disk cache is never rendered before this authenticated request succeeds.
pub(crate) fn reload_selected_chat(app: Signal<AppState>) {
    read_selected_chat(app, false, None);
}

fn read_selected_chat(
    mut app: Signal<AppState>,
    user_started: bool,
    opened: Option<Box<dyn FnOnce()>>,
) {
    let chat_id = app.peek().chat.selected_chat;
    if chat_id == 0 {
        return;
    }
    let Some(key) = chat_sessions::Key::capture(&app.peek(), chat_id) else {
        return;
    };
    let load = app.with_mut(|state| {
        state.chat.loading_chat = true;
        state.chat.transcript_load = Default::default();
        state.chat.runtime_unread = true;
        state.chat.runtime_read_failed = false;
        state.chat.transcript_load.clone()
    });
    let source = run_view::capture(app);
    let binding = app.peek().auth.binding.clone();
    source.clone().spawn(async move {
        let result = async {
            source
                .transcript_endpoint()?
                .transcript_page(
                    kanto_contracts::conversations::transcript::TranscriptRequest {
                        chat_id: chat_id as i64,
                        before: None,
                        through: i64::MAX,
                        limit: kanto_contracts::conversations::transcript::PAGE_SIZE,
                    },
                )
                .await
        }
        .await;
        if source.owns_transcript() && app.peek().chat.transcript_load != load {
            return;
        }
        // A stale denial still revokes ONLY its affected retained private view.
        // It must not wipe B's current draft/history when A was rejected late.
        if result.as_ref().err().is_some_and(transcript_rejected) && source.authority_current() {
            app.with_mut(|state| chat_sessions::state::revoke(state, &key));
            if source.transcript_current() {
                chat_sessions::clear_live();
            }
        }
        if !source.transcript_current() {
            source.release_loading();
            return;
        }
        match result {
            Ok(rows) => {
                // Web acknowledges after its New divider captures the opening boundary.
                // Other platforms mark only the rows this authenticated read opened.
                #[cfg(not(target_arch = "wasm32"))]
                let seen = user_started
                    .then(|| rows.entries.iter().map(|entry| entry.message.id).max())
                    .flatten()
                    .and_then(|through| {
                        let needs_mark = app
                            .peek()
                            .projects
                            .chat_activity
                            .get(&chat_id)
                            .and_then(|activity| activity.summary.as_ref())
                            .and_then(|summary| summary.seen_through)
                            .is_none_or(|seen| seen < through);
                        needs_mark.then_some((source.transcript_endpoint().ok()?.clone(), through))
                    });
                #[cfg(not(target_arch = "wasm32"))]
                if let Some((endpoint, through)) = seen {
                    let owner = source.clone();
                    source.spawn(async move {
                        if endpoint.mark_read(chat_id as i64, through).await.is_ok()
                            && owner.authority_current()
                        {
                            app.with_mut(|state| {
                                if let Some(summary) = state
                                    .projects
                                    .chat_activity
                                    .get_mut(&chat_id)
                                    .and_then(|activity| activity.summary.as_mut())
                                {
                                    summary.seen_through =
                                        Some(summary.seen_through.unwrap_or(0).max(through));
                                }
                                crate::features::projects::state::invalidate_chat_list_epoch(state);
                            });
                        }
                    });
                }
                let cached_page = rows.clone();
                app.with_mut(|state| {
                    crate::features::conversations::history::replace(state, rows, i64::MAX);
                    state.chat.loading_chat = false;
                    state.chat.context_usage = None;
                });
                refresh_context_usage(&source);
                // Captured verified owner + actual returned project, never sidebar
                // label/prompt-derived scope. The bounded cache is a write-through
                // optimization; offline reads do not grant access to private text.
                if let Some(binding) = binding {
                    source.spawn(async move {
                        chat_sessions::save_authorized(binding, chat_id as i64, cached_page).await;
                    });
                }
                let current = app.peek();
                if chat_sessions::Key::capture(&current, current.chat.selected_chat).as_ref()
                    != Some(&key)
                {
                    return;
                }
                drop(current);
                if let Some(opened) = opened {
                    opened();
                }
            }
            Err(error) => {
                app.write().chat.loading_chat = false;
                if user_started {
                    crate::features::notice::show(
                        app,
                        crate::features::errors::client_message(&error, OPEN_FAILURE),
                    );
                }
            }
        }
    });
}

/// Adopt a canonical first-use chat while retaining this exact editor, draft,
/// upload owners and workspace pane. Never recapture newer authority epochs.
pub(crate) fn materialize_pending(
    source: &run_view::Source,
    chat_id: i64,
    title: &str,
) -> Option<run_view::Source> {
    if source.chat_id != 0 || chat_id <= 0 || !source.file_current() {
        return None;
    }
    let mut app = source.app;
    let bound = app.with_mut(|state| {
        if state.chat.loading_chat
            || state.chat.conversation_pending
            || state.projects.pending.is_some()
            || state.chat.pending_submission.is_some()
        {
            return false;
        }
        let Some(old) = crate::features::workspace::Scope::capture(state) else {
            return false;
        };
        let new = crate::features::workspace::Scope {
            chat_id,
            ..old.clone()
        };
        let retained_pane = state.workspace.get(&old).is_some();
        if retained_pane && state.workspace.get(&new).is_some() {
            return false;
        }
        if !chat_sessions::state::materialize(state, 0, chat_id, title) {
            return false;
        }
        crate::features::attachments::materialized(state, 0, chat_id);
        if retained_pane {
            state.workspace.accepted(&old, new);
        }
        crate::features::projects::state::invalidate_chat_list_epoch(state);
        if !state
            .projects
            .chats
            .iter()
            .any(|chat| chat.id as i64 == chat_id)
        {
            state.projects.chats.insert(
                0,
                SidebarChat {
                    id: chat_id as usize,
                    title: title.into(),
                    project_id: state.chat.pinned_project_id,
                },
            );
        }
        true
    });
    if !bound {
        return None;
    }
    let admitted = source.materialized_chat(chat_id);
    admitted.file_current().then_some(admitted)
}
