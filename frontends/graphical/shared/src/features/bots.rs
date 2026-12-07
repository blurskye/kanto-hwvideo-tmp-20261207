//! Durable bots: create, edit, retire, and open the thread a bot owns.
//! A bot is not an agent: the agent is the power source, the bot is the identity
//! that keeps its own instructions, runtime and history.
pub(crate) mod state;
use crate::features::bots::state::BotDraft;
use crate::models::AppState;
use crate::models::ModalView;
use dioxus::{core::Task, prelude::*};
use kanto_client::{bots::BotConnection, connection::ClientError};
use kanto_contracts::bots::{Bot, NewBot};
pub(crate) mod latest;
pub(crate) mod setup;

/// The single endpoint every bot call goes through. A raw server-fn call would
/// skip the session-binding precondition and be rejected with HTTP 428.
fn endpoint(
    connection: Option<&crate::features::session::Connection>,
) -> Option<crate::features::session::Endpoint> {
    connection?.endpoint.clone().ok()
}

/// The wire name of a thinking variant, or empty when the agent leaves it default.
fn variant_key(variant: &kanto_contracts::providers::ThinkingVariant) -> String {
    if *variant == kanto_contracts::providers::ThinkingVariant::Default {
        String::new()
    } else {
        variant.label().to_owned()
    }
}

pub(crate) fn use_bots(
    mut app: Signal<AppState>,
    connection: Option<crate::features::session::Connection>,
    active: bool,
) -> EventHandler<()> {
    let key = use_memo(move || {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.chat_sessions.authority.clone(),
        )
    });
    let read_state = use_memo(move || app.read().bots.loading);
    let live = use_hook(try_consume_context::<crate::features::attention::Live>);
    let mut visible = use_signal(|| active);
    let retry = use_signal(crate::features::draft::Edit::default);
    let attempted = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None)));
    use_effect(use_reactive!(|active| {
        visible.set(active);
        if !active {
            attempted.borrow_mut().take();
            return;
        }
        let owner = key();
        let signed_in = owner.0.is_some();
        // A sidebar change (a bot given a project, say) reads the list again.
        let revision = live.map_or(0, |live| (live.sidebar)());
        let key = (owner, retry.read().clone(), revision);
        let _ = read_state();
        if app.peek().bots.loading
            || (app.peek().bots.loaded
                && !app.peek().bots.read_failed
                && app.peek().bots.read_revision >= revision)
            || attempted.borrow().as_ref() == Some(&key)
        {
            return;
        }
        if !signed_in || endpoint(connection.as_ref()).is_none() {
            return;
        }
        *attempted.borrow_mut() = Some(key);
        let source = crate::features::run_view::capture(app);
        app.with_mut(|state| {
            state.bots.loading = true;
            state.bots.read_failed = false;
            state.bots.read_revision = revision;
        });
        // Keep the lock until this read returns, even if its view closes.
        source.clone().spawn(async move {
            let current =
                || visible.try_peek().is_ok_and(|active| *active) && source.authority_current();
            let read = || async {
                source.revalidate_retained().await?;
                if !current() {
                    return Err(ClientError::StaleContext);
                }
                source.retained_endpoint()?.bots().await
            };
            let mut result = Err(ClientError::StaleContext);
            for delay in [0, 250, 500, 1000] {
                if delay != 0 {
                    futures_timer::Delay::new(std::time::Duration::from_millis(delay)).await;
                }
                if !current() {
                    break;
                }
                result = read().await;
                if !matches!(&result, Err(error) if !error.definitely_rejected()) {
                    break;
                }
            }
            let current = current();
            if app.try_peek().is_ok() {
                app.with_mut(|state| {
                    if current {
                        publish_list(state, result);
                    } else {
                        state.bots.loading = false;
                    }
                });
            }
        });
    }));
    let mut retry = retry;
    EventHandler::new(move |()| {
        if active && !app.peek().bots.loading {
            retry.set(crate::features::draft::Edit::default());
        }
    })
}

fn publish_list(state: &mut AppState, result: Result<Vec<Bot>, ClientError>) {
    state.bots.loading = false;
    state.bots.read_failed = result.is_err();
    if let Ok(items) = result {
        state.bots.items = items;
        state.bots.loaded = true;
    }
}

/// Keep the provider and model together when opening a bot; selecting an
/// account alone does not change the runtime provider.
fn select_runtime(state: &mut AppState, bot: &Bot) {
    use kanto_contracts::providers::pools::ModelSelection;
    if let Some(selection) = &bot.model_selection {
        let (provider_id, model_id) = match selection {
            ModelSelection::Direct {
                provider_id,
                model_id,
                ..
            } => (provider_id.clone(), model_id.clone()),
            ModelSelection::PoolAlias { .. } => (bot.provider.clone(), bot.model.clone()),
        };
        state.apply_runtime_selection(
            &kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
                model_selection: Some(selection.clone()),
                agent_id: bot.agent_id.clone(),
                provider_id,
                model_id,
                thinking_variant: bot_thinking(bot),
            },
        );
        if let ModelSelection::Direct { account_id, .. } = selection {
            state.auth.active_account_id = Some(account_id.clone());
        }
        return;
    }
    if let Some(agent) = state
        .published_agents()
        .iter()
        .find(|agent| agent.id == bot.agent_id)
        .cloned()
    {
        state.select_agent_runtime(crate::features::agents::state::agent_from_store(agent));
    }
    // A missing profile must not accidentally run the previously selected one.
    state.runtime.selected_agent_id = bot.agent_id.clone();
    // The bot's runtime replaces the whole choice, so an old pool alias or Fast tier must not survive it.
    state.runtime.model_selection = None;
    state.runtime.pool_label = None;
    state.runtime.speed_override = None;
    if !bot.provider.is_empty() {
        let changed = state.runtime.provider != bot.provider;
        state.runtime.provider = bot.provider.clone();
        state.auth.select_provider(&bot.provider, changed);
    }
    if !bot.model.is_empty() {
        state
            .runtime
            .set_model_override(&bot.provider, bot.model.clone());
    }
    state.runtime.set_thinking_override(bot_thinking(bot));
}

fn bot_thinking(bot: &Bot) -> kanto_contracts::providers::ThinkingVariant {
    kanto_contracts::providers::ThinkingVariant::from_label(&bot.thinking_variant)
}

/// A new bot's draft, seeded from the agent it should run on.
fn create_draft(seed: &AppState, agent_id: Option<String>) -> BotDraft {
    let agent = agent_id
        .or_else(|| Some(seed.effective_agent_id()))
        .and_then(|id| {
            seed.agents
                .items
                .iter()
                .find(|agent| agent.id == id)
                .cloned()
        });
    let mut draft = BotDraft {
        // Its face, rolled once and kept with the bot.
        avatar_seed: crate::features::secrets::new_id(),
        ..BotDraft::default()
    };
    if let Some(agent) = agent {
        draft.thinking_variant = variant_key(&agent.thinking_variant());
        draft.name = String::new();
        draft.agent_id = agent.id;
        draft.provider = agent.provider;
        draft.model = agent.model;
        if draft.provider.is_empty() && draft.model.is_empty() {
            let selection = seed.current_runtime_selection();
            draft.provider = selection.provider_id;
            draft.model = selection.model_id;
            draft.thinking_variant = variant_key(&selection.thinking_variant);
        }
    }
    draft
}

/// Hand an editor a fresh draft. The caller says which surface shows it.
fn begin(state: &mut AppState, draft: BotDraft, editing: Option<String>) {
    state.bots.draft = draft;
    state.bots.draft_epoch = state.bots.draft_epoch.wrapping_add(1);
    state.bots.editing = editing;
    state.bots.save_conflict = false;
}

/// The phone page or the wide Settings page holds the draft.
fn editor_open(state: &AppState) -> bool {
    state.ui.active_modal == Some(ModalView::CreateBot) || state.bots.page_open
}

/// Open the phone's create page, seeded from the agent the bot should run on.
pub(crate) fn open_create(mut app: Signal<AppState>, agent_id: Option<String>) {
    if app.peek().bots.saving || app.peek().bots.reloading {
        return;
    }
    let draft = create_draft(&app.peek(), agent_id);
    app.with_mut(|state| {
        begin(state, draft, None);
        state.ui.active_modal = Some(ModalView::CreateBot);
    });
}

pub(crate) fn open_edit(mut app: Signal<AppState>, bot: &Bot) {
    if app.peek().bots.saving || app.peek().bots.reloading {
        return;
    }
    let draft = BotDraft::from_bot(bot);
    let id = bot.id.clone();
    app.with_mut(|state| {
        begin(state, draft, Some(id));
        state.ui.active_modal = Some(ModalView::CreateBot);
    });
}

/// The item a wide Settings link uses for a bot that isn't saved yet.
pub(crate) const NEW_BOT: &str = "new";

/// Wide layout: open a bot's own Settings page, or New bot's.
pub(crate) fn open_settings(navigator: dioxus::router::Navigator, id: Option<&str>) {
    navigator.push(crate::routes::AppRoute::SettingsDetail {
        section: "bots".into(),
        item: id.unwrap_or(NEW_BOT).into(),
    });
}

/// The wide Settings page takes the draft: a saved bot by id, or a new one.
/// False while a save is in flight or the bot isn't in the roster.
pub(crate) fn open_page(mut app: Signal<AppState>, id: Option<&str>) -> bool {
    if app.peek().bots.saving || app.peek().bots.reloading {
        return false;
    }
    let (draft, editing) = match id {
        Some(id) => {
            let Some(bot) = app.peek().bots.by_id(id).cloned() else {
                return false;
            };
            (BotDraft::from_bot(&bot), Some(bot.id))
        }
        None => (create_draft(&app.peek(), None), None),
    };
    app.with_mut(|state| {
        begin(state, draft, editing);
        state.bots.page_open = true;
    });
    true
}

/// The wide page closed: its draft is no longer anyone's.
pub(crate) fn close_page(mut app: Signal<AppState>) {
    if !app.peek().bots.page_open {
        return;
    }
    app.with_mut(|state| {
        state.bots.page_open = false;
        state.bots.editing = None;
        state.bots.save_conflict = false;
    });
}

/// Persist the page. Creates when no bot is being edited, updates otherwise.
pub(crate) fn save(
    mut app: Signal<AppState>,
    connection: Option<&crate::features::session::Connection>,
) {
    if app.peek().bots.saving || app.peek().bots.reloading || app.peek().bots.save_conflict {
        return;
    }
    let validation_error = setup::validation(&app.peek());
    if let Some(error) = validation_error {
        crate::features::notice::show(app, error);
        return;
    }
    let Some(endpoint) = endpoint(connection) else {
        crate::features::notice::show(app, SAVE_FAILURE);
        return;
    };
    let effort = setup::effort(&app.peek(), &app.peek().bots.draft);
    app.write().bots.draft.thinking_variant = effort;
    let request: NewBot = app.peek().bots.draft.request();
    let editing = app.peek().bots.editing.clone();
    let draft = app.peek().bots.draft.clone();
    let epoch = app.peek().bots.draft_epoch;
    let source = crate::features::run_view::capture(app);
    app.write().bots.saving = true;
    source.clone().spawn(async move {
        let result = match editing.clone() {
            Some(id) => match draft.update_request(id) {
                Some(request) => endpoint.update_bot(request).await,
                None => Err(ClientError::InvalidRequest),
            },
            None => endpoint.create_bot(request).await,
        };
        if !source.authority_current() {
            return;
        }
        match result {
            Ok(bot) => app.with_mut(|state| publish_saved(state, bot, &editing, &draft)),
            Err(error) => {
                let failure =
                    app.with_mut(|state| publish_save_error(state, error, &editing, epoch));
                if let Some(message) = failure {
                    crate::features::notice::show(app, message);
                }
            }
        }
    });
}

/// An open bot saves as you go: the roster row and the draft's revision move,
/// and the page stays open. A blank or too-long name keeps the saved one while
/// the rest saves. One save is out at a time; a change made meanwhile saves
/// when it lands.
pub(crate) fn autosave(
    mut app: Signal<AppState>,
    connection: Option<&crate::features::session::Connection>,
) -> crate::features::settings::autosave::Commit {
    use crate::features::settings::autosave;
    let Some(endpoint) = endpoint(connection) else {
        crate::features::notice::show(app, SAVE_FAILURE);
        return autosave::done(false);
    };
    {
        let state = app.peek();
        if state.bots.editing.is_none() || state.bots.reloading || state.bots.save_conflict {
            return autosave::done(false);
        }
    }
    if app.peek().bots.autosaving {
        app.write().bots.resave = true;
        return autosave::done(false);
    }
    let source = crate::features::run_view::capture(app);
    app.write().bots.autosaving = true;
    autosave::later(async move {
        let mut saved = false;
        loop {
            let Some((request, epoch)) = app.try_peek().ok().and_then(|state| {
                autosave_request(&state).map(|request| (request, state.bots.draft_epoch))
            }) else {
                break;
            };
            let result = endpoint.update_bot(request).await;
            if !source.authority_current() || app.try_peek().is_err() {
                return false;
            }
            match result {
                Ok(bot) => {
                    saved = true;
                    app.with_mut(|state| {
                        if state.bots.editing.as_deref() == Some(bot.id.as_str())
                            && state.bots.draft_epoch == epoch
                        {
                            state.bots.draft.revision = Some(bot.revision);
                        }
                        match state.bots.items.iter_mut().find(|item| item.id == bot.id) {
                            Some(existing) => *existing = bot,
                            None => state.bots.items.insert(0, bot),
                        }
                    });
                }
                Err(error) => {
                    saved = false;
                    let conflict = error == ClientError::Conflict;
                    let editing = app.peek().bots.editing.clone();
                    app.with_mut(|state| {
                        state.bots.resave = false;
                        if conflict {
                            // The page shows the conflict and its Reload button.
                            publish_save_error(state, ClientError::Conflict, &editing, epoch);
                        }
                    });
                    if !conflict {
                        let message = match error {
                            ClientError::Refused {
                                status: 400,
                                message,
                            } => message,
                            _ => SAVE_FAILURE.into(),
                        };
                        crate::features::notice::show(app, &message);
                    }
                    break;
                }
            }
            let again = app.with_mut(|state| std::mem::take(&mut state.bots.resave));
            if !again {
                break;
            }
        }
        if app.try_peek().is_ok() {
            app.write().bots.autosaving = false;
        }
        saved
    })
}

/// The open bot's draft as an update, or `None` when nothing would change or
/// something other than its name stops it from saving.
fn autosave_request(state: &AppState) -> Option<kanto_contracts::bots::UpdateBot> {
    let id = state.bots.editing.clone()?;
    let saved = state.bots.by_id(&id)?;
    let mut draft = state.bots.draft.clone();
    let name = draft.name.trim();
    if name.is_empty() || name.chars().count() > 64 {
        draft.name = saved.name.clone();
    }
    let effort = setup::effort(state, &draft);
    draft.thinking_variant = effort;
    if setup::validate(state, &draft).is_some() || BotDraft::from_bot(saved) == draft {
        return None;
    }
    draft.update_request(id)
}

const SAVE_FAILURE: &str = "Couldn't save this bot.";
const RELOAD_FAILURE: &str = "Couldn't reload the bot.";
const DELETE_FAILURE: &str = "Couldn't delete the bot.";

/// A conflict marks the editor (the page offers Reload); any other failure is
/// returned for the notice. A stale editor gets neither.
fn publish_save_error(
    state: &mut AppState,
    error: ClientError,
    editing: &Option<String>,
    epoch: u64,
) -> Option<String> {
    state.bots.saving = false;
    if !editor_open(state) || &state.bots.editing != editing || state.bots.draft_epoch != epoch {
        return None;
    }
    state.bots.save_conflict = error == ClientError::Conflict;
    match error {
        ClientError::Conflict => None,
        ClientError::Refused {
            status: 400,
            message,
        } => Some(message),
        _ => Some(SAVE_FAILURE.into()),
    }
}

/// Only an explicit reload may replace a conflicted editor's unsaved fields.
pub(crate) fn reload(
    mut app: Signal<AppState>,
    connection: Option<&crate::features::session::Connection>,
) {
    if app.peek().bots.saving || app.peek().bots.reloading || !app.peek().bots.save_conflict {
        return;
    }
    let Some(id) = app.peek().bots.editing.clone() else {
        return;
    };
    let Some(endpoint) = endpoint(connection) else {
        crate::features::notice::show(app, RELOAD_FAILURE);
        return;
    };
    let epoch = app.peek().bots.draft_epoch;
    let draft = app.peek().bots.draft.clone();
    let source = crate::features::run_view::capture(app);
    app.write().bots.reloading = true;
    source.clone().spawn(async move {
        let result = endpoint.bots().await;
        if source.authority_current() {
            let failed = app.with_mut(|state| publish_reloaded(state, result, &id, epoch, &draft));
            if failed {
                crate::features::notice::show(app, RELOAD_FAILURE);
            }
        }
    });
}

/// True when the reload failed for the editor that asked, for the notice.
fn publish_reloaded(
    state: &mut AppState,
    result: Result<Vec<Bot>, ClientError>,
    id: &str,
    epoch: u64,
    draft: &BotDraft,
) -> bool {
    state.bots.reloading = false;
    if !editor_open(state)
        || state.bots.editing.as_deref() != Some(id)
        || state.bots.draft_epoch != epoch
        || &state.bots.draft != draft
    {
        return false;
    }
    let Ok(items) = result else {
        return true;
    };
    let found = items
        .iter()
        .find(|bot| bot.id == id)
        .map(BotDraft::from_bot);
    state.bots.items = items;
    let Some(fresh) = found else {
        return true;
    };
    state.bots.draft = fresh;
    state.bots.draft_epoch = state.bots.draft_epoch.wrapping_add(1);
    state.bots.save_conflict = false;
    false
}

/// A completed save updates the roster even after its editor closes, but cannot
/// dismiss another surface or consume a different draft. The wide page sees
/// `page_open` drop and goes back to the list.
fn publish_saved(state: &mut AppState, bot: Bot, editing: &Option<String>, draft: &BotDraft) {
    state.bots.saving = false;
    if let Some(existing) = state.bots.items.iter_mut().find(|item| item.id == bot.id) {
        *existing = bot;
    } else {
        state.bots.items.insert(0, bot);
    }
    if editor_open(state) && &state.bots.editing == editing && &state.bots.draft == draft {
        if state.ui.active_modal == Some(ModalView::CreateBot) {
            state.ui.active_modal = None;
        }
        state.bots.page_open = false;
        state.bots.editing = None;
    }
    state.bots.save_conflict = false;
}

/// Deletes a bot. `projects` says whether the projects it made stay yours or
/// leave your project list with it (their folders stay on disk).
pub(crate) fn remove(
    app: Signal<AppState>,
    connection: Option<&crate::features::session::Connection>,
    id: String,
    projects: kanto_contracts::bots::BotProjectDeletion,
) {
    let mut app = app;
    if app.peek().bots.deleting.contains(&id) {
        return;
    }
    let Some(endpoint) = endpoint(connection) else {
        publish_removed(app, &id, Err(ClientError::Offline));
        return;
    };
    let source = crate::features::run_view::capture(app);
    app.write().bots.deleting.push(id.clone());
    source.clone().spawn(async move {
        let result = endpoint
            .delete_bot_with_projects(id.clone(), projects)
            .await;
        if source.authority_current() {
            let forgot = result.is_ok()
                && projects == kanto_contracts::bots::BotProjectDeletion::DeleteProjects;
            publish_removed(app, &id, result);
            if forgot {
                crate::features::projects::refresh(app);
            }
        }
    });
}

fn publish_removed(mut app: Signal<AppState>, bot_key: &str, result: Result<(), ClientError>) {
    let failed = result.is_err();
    app.with_mut(|state| {
        state.bots.deleting.retain(|pending| pending != bot_key);
        if !failed {
            state.bots.items.retain(|bot| bot.id != bot_key);
            if state.bots.pending_chat_bot.as_deref() == Some(bot_key) {
                state.bots.pending_chat_bot = None;
            }
        }
    });
    if failed {
        crate::features::notice::show(app, DELETE_FAILURE);
    } else {
        crate::features::notice::withdraw(app, DELETE_FAILURE);
    }
}

fn cancel_thread_lookup(mut app: Signal<AppState>) {
    let previous = app.write().bots.open_thread_task.take();
    if let Some(previous) = previous {
        previous.cancel();
    }
}

/// Open the draft that will bind its first message to this bot.
pub(crate) async fn start_chat(
    mut app: Signal<AppState>,
    bot: &Bot,
    still_selected: impl Fn() -> bool,
) -> bool {
    use crate::features::{chat_sessions, conversations, run_view};

    if !still_selected() {
        return false;
    }
    let belongs_elsewhere = || {
        chat_sessions::state::new_chat_draft_bot(&app.peek())
            .is_some_and(|owner| owner != Some(bot.id.as_str()))
    };
    let mut draft_notice = move || {
        crate::features::notice::show(
            app,
            "Finish your New chat draft before starting a bot chat.",
        );
    };
    cancel_thread_lookup(app);
    chat_sessions::prepare(app);
    if belongs_elsewhere() {
        draft_notice();
        return false;
    }
    if !conversations::try_start_new_chat(app) {
        return false;
    }
    if app.peek().bots.pending_chat_bot.as_deref() != Some(bot.id.as_str()) {
        // The retained draft can only hydrate once its own editor is active.
        // Keep its existing destination until that read has settled.
        let source = run_view::capture(app);
        let reconciled = chat_sessions::shared_draft::reconcile_new_chat(app, &source).await;
        if !source.current() || !still_selected() {
            return false;
        }
        if !reconciled {
            conversations::show_open_failure(app);
            return false;
        }
        if belongs_elsewhere() {
            draft_notice();
            return false;
        }
        let bot = app.peek().bots.by_id(&bot.id).cloned();
        let Some(bot) = bot else {
            return false;
        };
        if !app.with_mut(|state| bind_new_chat(state, &bot)) {
            draft_notice();
            return false;
        }
    }
    app.write().ui.sidebar_open = false;
    true
}

fn bind_new_chat(state: &mut AppState, bot: &Bot) -> bool {
    if state.bots.pending_chat_bot.as_deref() != Some(bot.id.as_str()) {
        if crate::features::chat_sessions::state::new_chat_draft_bot(state)
            .is_some_and(|owner| owner != Some(bot.id.as_str()))
        {
            return false;
        }
        select_runtime(state, bot);
        state.bots.pending_chat_bot = Some(bot.id.clone());
    }
    true
}

/// Open the bot's newest chat, or start a new draft if none exists.
pub(crate) fn open_thread(mut app: Signal<AppState>, bot_id: String) {
    use crate::features::{conversations, run_view};

    cancel_thread_lookup(app);
    let source = run_view::capture(app);
    let task = spawn(async move {
        let result = async {
            source.revalidate().await?;
            source.endpoint()?.bot_thread(bot_id.clone()).await
        }
        .await;
        app.write().bots.open_thread_task = None;
        if !source.current() {
            return;
        }
        match result {
            Ok(Some(chat)) => match usize::try_from(chat) {
                Ok(chat) if chat > 0 => {
                    conversations::load_chat_by_id(app, chat);
                }
                _ => conversations::show_open_failure(app),
            },
            Ok(None) => {
                let bot = app.peek().bots.by_id(&bot_id).cloned();
                if let Some(bot) = bot {
                    start_chat(app, &bot, || true).await;
                }
            }
            Err(_) => conversations::show_open_failure(app),
        }
    });
    app.write().bots.open_thread_task = Some(task);
}

fn counted(count: u64, one: &str) -> Option<String> {
    match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {one}s")),
    }
}

/// The delete confirm's line: its chats stay, and what goes with it.
pub(crate) fn removal_text(goes: &kanto_contracts::bots::BotBelongings) -> String {
    let parts: Vec<String> = [
        counted(goes.schedules, "schedule"),
        counted(goes.channels, "channel link"),
        counted(goes.secrets, "secret"),
    ]
    .into_iter()
    .flatten()
    .collect();
    match parts.as_slice() {
        [] => "Its chats stay. It stops answering.".to_owned(),
        [one] => format!("Its chats stay. Deleted with it: {one}."),
        [rest @ .., last] => format!(
            "Its chats stay. Deleted with it: {} and {last}.",
            rest.join(", ")
        ),
    }
}

/// Changes which projects a bot may use from outside its page (a bot chat's
/// Projects tab). The saved bot is updated at its revision; when its page is
/// open on the same bot, the page's draft takes the saved projects and
/// revision, so it carries on without a conflict. One toast on failure.
pub(crate) fn change_projects(
    mut app: Signal<AppState>,
    connection: Option<&crate::features::session::Connection>,
    id: &str,
    mut saving: Signal<bool>,
    edit: Box<dyn FnOnce(&mut kanto_contracts::bots::BotProjects)>,
) {
    let Some(bot) = app.peek().bots.by_id(id).cloned() else {
        return;
    };
    let Some(endpoint) = endpoint(connection) else {
        crate::features::notice::show(app, SAVE_FAILURE);
        return;
    };
    let mut draft = BotDraft::from_bot(&bot);
    edit(&mut draft.projects);
    if draft.projects == bot.projects {
        return;
    }
    let Some(request) = draft.update_request(bot.id.clone()) else {
        return;
    };
    saving.set(true);
    let source = crate::features::run_view::capture(app);
    source.clone().spawn(async move {
        let result = endpoint.update_bot(request).await;
        if let Ok(mut saving) = saving.try_write() {
            *saving = false;
        }
        if !source.authority_current() {
            return;
        }
        match result {
            Ok(saved) => app.with_mut(|state| {
                if state.bots.editing.as_deref() == Some(saved.id.as_str()) {
                    state.bots.draft.projects = saved.projects.clone();
                    state.bots.draft.revision = Some(saved.revision);
                }
                match state.bots.items.iter_mut().find(|item| item.id == saved.id) {
                    Some(existing) => *existing = saved,
                    None => state.bots.items.insert(0, saved),
                }
            }),
            Err(ClientError::Refused {
                status: 400,
                message,
            }) => {
                crate::features::notice::show(app, &message);
            }
            Err(_) => crate::features::notice::show(app, SAVE_FAILURE),
        }
    });
}

/// One page of the chats a bot started, newest first.
pub(crate) async fn started_chats(
    connection: Option<crate::features::session::Connection>,
    id: String,
    before: Option<i64>,
) -> Result<kanto_contracts::bots::BotStartedChats, ClientError> {
    let endpoint = endpoint(connection.as_ref()).ok_or(ClientError::Offline)?;
    endpoint.bot_started_chats(id, before).await
}

/// What the bot did lately, newest first, one page of 30 before the cursor.
pub(crate) async fn events(
    connection: Option<crate::features::session::Connection>,
    id: String,
    before: Option<kanto_contracts::bots::BotEventCursor>,
) -> Result<kanto_contracts::bots::BotEvents, ClientError> {
    let endpoint = endpoint(connection.as_ref()).ok_or(ClientError::Offline)?;
    endpoint.bot_events(id, before).await
}

/// What the bot left in its copy of each project.
pub(crate) async fn copy_changes(
    connection: Option<crate::features::session::Connection>,
    id: String,
) -> Result<Vec<kanto_contracts::bots::BotChange>, ClientError> {
    let endpoint = endpoint(connection.as_ref()).ok_or(ClientError::Offline)?;
    endpoint.bot_copy_changes(id).await
}

/// How many hooks are scoped to this one bot.
pub(crate) async fn hook_count(
    connection: Option<crate::features::session::Connection>,
    id: String,
) -> Result<u64, ClientError> {
    let endpoint = endpoint(connection.as_ref()).ok_or(ClientError::Offline)?;
    endpoint.bot_hook_count(id).await
}

/// Projects this bot made, whose Live access can't be turned off.
pub(crate) async fn bot_made_projects(
    connection: Option<crate::features::session::Connection>,
    id: String,
) -> Result<Vec<String>, ClientError> {
    let endpoint = endpoint(connection.as_ref()).ok_or(ClientError::Offline)?;
    endpoint.bot_made_projects(id).await
}

/// What deleting a bot takes with it, for the confirm.
pub(crate) async fn belongings(
    connection: Option<crate::features::session::Connection>,
    id: String,
) -> Result<kanto_contracts::bots::BotBelongings, ClientError> {
    let endpoint = endpoint(connection.as_ref()).ok_or(ClientError::Offline)?;
    endpoint.bot_belongings(id).await
}
