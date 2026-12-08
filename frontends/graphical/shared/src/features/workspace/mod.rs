//! Retained chat-local development workspace. The shell composes it once around
//! both transcript and composer; closing a view never stops backend execution.
mod authority;
mod chat_desktop;
pub(crate) mod dashboard;
mod desktop;
pub(crate) mod tabs;
pub(crate) use authority::use_verified_source;
pub(crate) use desktop::opens_new_tab;
mod geometry;
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
pub(crate) mod paired_fixtures;
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
mod phone;
pub(crate) use phone::{
    shown_url, Web as PhoneWeb, WebAction as PhoneWebAction, WebMenu as PhoneWebMenu,
};
pub(crate) mod panel_keys;
mod place;
mod preferences;
#[cfg(test)]
mod retention_tests;
mod state;
mod subagents;
#[cfg(test)]
mod tests;
pub(crate) mod timeline;
mod web_tabs;
#[cfg(test)]
use crate::features::projects::editor::EditorScope;
use crate::features::{
    projects::editor::EditorStore,
    terminal::{terminal_scope, TerminalScope, TerminalStore},
};
use crate::{
    models::AppState,
    primitives::controls::{Button, Div, Section as Region},
};
use dioxus::prelude::*;
use kanto_client::connection::RuntimeConnection;
use kanto_contracts::{runs::workers::Worker, tools::project::BackgroundJob};
use kanto_frontend_shared::presentation::tool_views::{self, SpawnedAgent};
use state::VisibleTab;
pub(crate) use state::{PageDraft, Scope, State, Tool};
pub(crate) use web_tabs::Binding as BrowserPage;

pub(crate) fn sync_browser(
    mut app: Signal<AppState>,
    scope: &Scope,
    view: &kanto_contracts::browser::BrowserSessionView,
    visible: bool,
) -> Option<kanto_contracts::browser::BrowserCommand> {
    let (next, command) = {
        let state = app.peek();
        let entry = state.workspace.get(scope)?;
        let mut next = entry.clone();
        next.sync_browser(view, visible);
        let command = next.browser_command(view);
        ((next != *entry).then_some(next), command)
    };
    if let Some(next) = next {
        let mut state = app.write();
        if let Some(entry) = state.workspace.get_mut(scope) {
            let layout_changed =
                preferences::Layout::capture(entry) != preferences::Layout::capture(&next);
            *entry = next;
            if layout_changed {
                state.workspace.changed(scope);
            }
        }
    }
    command
}

pub(crate) fn browser_missing(mut app: Signal<AppState>, scope: &Scope, profile: &str) {
    let next = {
        let state = app.peek();
        let Some(entry) = state.workspace.get(scope) else {
            return;
        };
        let mut next = entry.clone();
        next.browser_missing(profile);
        if next == *entry {
            return;
        }
        next
    };
    let mut state = app.write();
    if let Some(entry) = state.workspace.get_mut(scope) {
        let layout_changed =
            preferences::Layout::capture(entry) != preferences::Layout::capture(&next);
        *entry = next;
        if layout_changed {
            state.workspace.changed(scope);
        }
    }
}

pub(crate) fn browser_created(
    app: &mut AppState,
    scope: &Scope,
    page: u64,
    view: &kanto_contracts::browser::BrowserSessionView,
) {
    if let Some(entry) = app.workspace.get_mut(scope) {
        let before = preferences::Layout::capture(entry);
        entry.browser_created(page, view);
        if preferences::Layout::capture(entry) != before {
            app.workspace.changed(scope);
        }
    }
}

pub(crate) fn browser_closed(
    app: &mut AppState,
    scope: &Scope,
    profile: &str,
    session: u64,
    id: u32,
) {
    if let Some(entry) = app.workspace.get_mut(scope) {
        entry.browser_closed.retain(|binding| {
            binding.profile != profile || binding.session != session || binding.tab != id
        });
    }
}
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// Signal ownership is above routing, Settings and adaptive chrome. Never copy
/// terminal sessions into preferences.
#[derive(Clone)]
struct Stores {
    editor: Signal<EditorStore>,
    terminal: Signal<TerminalStore>,
    epoch: Memo<u64>,
    next_epoch: Rc<Cell<u64>>,
}
pub(crate) fn capture_terminals() -> Option<Signal<TerminalStore>> {
    try_consume_context::<Stores>().map(|stores| stores.terminal)
}

/// Capture once in the root UI before entering asynchronous/native callbacks.
/// Missing/unreadable stores fail closed; no render-context fallback grants a
/// destructive transition and no effect-maintained optimistic bool is used.
#[derive(Clone, Copy)]
pub(crate) struct Retirement {
    app: Signal<AppState>,
    editor: Signal<EditorStore>,
    terminal: Signal<TerminalStore>,
    access: crate::features::conversations::composer::access::Store,
    memory: crate::features::memory_settings::MemoryEditor,
    media: crate::features::media_interaction::ForegroundMedia,
}
impl Retirement {
    pub(crate) fn blocked(self) -> bool {
        self.blocker().is_some()
    }
    /// What still holds this session open, in a few words for the user.
    pub(crate) fn blocker(self) -> Option<&'static str> {
        let Ok(app) = self.app.try_read() else {
            return Some("The app is busy.");
        };
        if let Some(reason) = crate::features::machines::switch_blocker(&app) {
            return Some(reason);
        }
        if app
            .workspace
            .entries
            .iter()
            .any(state::Entry::has_page_text)
        {
            return Some("Send or discard your browser text first.");
        }
        drop(app);
        if !self.editor.try_read().is_ok_and(|s| !s.blocks_retirement()) {
            return Some("Save or close your open files first.");
        }
        if !self
            .terminal
            .try_read()
            .is_ok_and(|s| !s.blocks_retirement())
        {
            return Some("Stop the running terminals first.");
        }
        if self.access.blocks_retirement() {
            return Some("A chat access change is still pending.");
        }
        if self.memory.blocks_retirement() {
            return Some("Save or discard your memory edits first.");
        }
        if crate::features::media_interaction::blocks_retirement(self.media) {
            return Some("Stop recording or dictation first.");
        }
        None
    }
}
pub(crate) fn capture_retirement(app: Option<Signal<AppState>>) -> Option<Retirement> {
    let stores = try_consume_context::<Stores>()?;
    Some(Retirement {
        app: app?,
        editor: stores.editor,
        terminal: stores.terminal,
        access: try_consume_context::<crate::features::conversations::composer::access::Store>()?,
        memory: try_consume_context::<crate::features::memory_settings::MemoryEditor>()?,
        media: try_consume_context::<crate::features::media_interaction::ForegroundMedia>()?,
    })
}
pub(crate) fn retirement_blocked(guard: Option<Retirement>) -> bool {
    guard.is_none_or(Retirement::blocked)
}

/// The retained editor models, shared by Editor tabs.
pub(crate) fn editor_store() -> Option<Signal<EditorStore>> {
    try_consume_context::<Stores>().map(|stores| stores.editor)
}

/// A project is selected, registered and settled, so its tools can run.
pub(crate) fn project_ready(app: &AppState) -> bool {
    let registered = app
        .projects
        .selected_id
        .as_ref()
        .is_some_and(|id| app.projects.registered.iter().any(|p| &p.id == id));
    registered && !app.chat.loading_chat && app.projects.pending.is_none()
}

pub(crate) fn provide(app: Signal<AppState>) {
    // The existing ApplicationRoot calls this once before physical registration.
    // Settings consumes this SAME graph; retention is custody, not authority.
    use_context_provider(crate::features::memory_settings::MemoryEditor::new);
    // Inherits the application root's owner; isolated workspace compositions
    // install the same owner instead of omitting media from retirement checks.
    crate::features::media_interaction::provide();
    let editor = use_signal(EditorStore::default);
    let terminal = use_signal(TerminalStore::default);
    let identity = use_memo(move || state::Stamp::capture(&app.read()));
    let counter = use_hook(|| Rc::new(Cell::new(0_u64)));
    let next_epoch = counter.clone();
    let epoch = use_memo(move || {
        let _ = identity();
        counter.set(
            counter
                .get()
                .checked_add(1)
                .expect("workspace request epoch exhausted"),
        );
        counter.get()
    });
    use_context_provider(|| Stores {
        editor,
        terminal,
        epoch,
        next_epoch,
    });
    panel_keys::provide();
    preferences::provide(app);
}

/// Exactly one root-layer host for the editor's discard confirmation, outside
/// the Frame and mobile transform so the dialog stays out of the transcript.
#[component]
pub(crate) fn OperationHost(app: Signal<AppState>, suspended: bool, phone: bool) -> Element {
    let stores = use_context::<Stores>();
    rsx! { Div { class: "kanto-workspace-operation-root", "data-workspace-operation-host": "true",
        crate::features::projects::editor::DiscardHost { app, store: stores.editor, suspended, phone }
    } }
}

#[derive(Clone, Copy)]
struct Composition(Signal<bool>);

#[derive(Clone, Copy)]
struct PhoneLayout(Memo<bool>);

#[derive(Clone)]
struct Resize {
    pointer: i32,
    pane: u64,
    x: f64,
    width: f64,
    original: Option<f64>,
    scale: f64,
    scope: Scope,
    stamp: state::Stamp,
}

/// The measured workbench width, shared with chat navigation outside the frame.
#[derive(Clone, Copy)]
pub(crate) struct FrameWidth(Signal<f64>);

impl FrameWidth {
    pub(crate) fn provide() {
        use_context_provider(|| Self(Signal::new(0.0)));
    }
}

fn narrow_layout(phone: bool, width: f64) -> bool {
    phone || (width > 0.0 && width < geometry::SPLIT_MIN)
}

pub(crate) fn replaces_conversation(
    app: &AppState,
    phone: bool,
    width: Option<FrameWidth>,
) -> bool {
    is_open(app) && narrow_layout(phone, width.map_or(0.0, |width| *width.0.peek()))
}

pub(crate) fn is_open(app: &AppState) -> bool {
    Scope::capture(app)
        .and_then(|scope| app.workspace.get(&scope))
        .is_some_and(|entry| entry.open)
}
/// Reconcile only the captured origin. An actual backend assignment plus exact
/// recorded admission is required; Auto and today's selected project are not evidence.
pub(crate) fn accepted_origin(
    app: &mut AppState,
    old: &Scope,
    binding: &crate::features::session::OwnerIdentity,
    ticket: &crate::features::draft::Edit,
    started: &kanto_contracts::runs::StartedAgentRun,
    project: &kanto_contracts::projects::ProjectSelection,
) -> bool {
    let Some(owner) = old.owner else {
        return false;
    };
    if !binding.is_valid() {
        return false;
    }
    if (crate::features::chat_sessions::active_owner(app) == Some(owner)
        && app.auth.owner_identity().as_ref() != Some(binding))
        || old.runtime_id != binding.runtime_id
        || old.principal_id != binding.principal_id
        || !crate::features::chat_sessions::state::matches_admission(
            app,
            owner,
            ticket,
            binding,
            old.chat_id,
            started,
        )
    {
        return false;
    }
    let directory = project.directory.as_ref().map(|d| d.id.clone());
    // A chat can be saved without a project. Preserve its pane in that case too,
    // but never move an explicitly pinned project to a different scope.
    if old
        .project_directory_id
        .as_ref()
        .is_some_and(|old| Some(old) != directory.as_ref())
    {
        return false;
    }
    let new = Scope {
        chat_id: started.chat_id,
        project_directory_id: directory,
        ..old.clone()
    };
    // The send acknowledgement may already have saved the chat before this
    // project snapshot arrived. Retarget that same pane, not a new one.
    let saved = Scope {
        chat_id: started.chat_id,
        ..old.clone()
    };
    let origin = if app.workspace.get(old).is_some() {
        old
    } else {
        &saved
    };
    app.workspace.accepted(origin, new)
}

pub(crate) fn toggle(mut app: Signal<AppState>) {
    let snapshot = app.peek();
    if state::blocked(&snapshot) {
        return;
    }
    let Some(scope) = Scope::capture(&snapshot) else {
        return;
    };
    drop(snapshot);
    app.write().workspace.toggle(scope);
}
pub(crate) fn next_subagent(mut app: Signal<AppState>) {
    let source = crate::features::run_view::capture(app);
    let snapshot = app.peek();
    if state::blocked(&snapshot) {
        return;
    }
    let Some(scope) = Scope::capture(&snapshot).filter(|scope| scope.chat_id > 0) else {
        return;
    };
    drop(snapshot);
    spawn(async move {
        let result = async {
            source.revalidate().await?;
            let tree = source.endpoint()?.workers(scope.chat_id).await?;
            source.revalidate().await?;
            Ok::<_, kanto_client::connection::ClientError>(tree)
        }
        .await;
        if !source.current() || !scope.current(&app.peek()) || state::blocked(&app.peek()) {
            return;
        }
        match result {
            Ok(tree) => {
                let workers: Vec<_> = tree
                    .workers
                    .into_iter()
                    .filter(|worker| worker.parent_run_id.is_some())
                    .collect();
                if workers.is_empty() {
                    return;
                }
                let current = app
                    .peek()
                    .workspace
                    .get(&scope)
                    .and_then(|entry| entry.desktop_worker())
                    .map(|worker| worker.run_id.clone());
                let next = current
                    .and_then(|run| workers.iter().position(|worker| worker.run_id == run))
                    .map_or(0, |index| (index + 1) % workers.len());
                open_worker(app, &scope, workers[next].clone(), false);
            }
            Err(error) => {
                crate::features::notice::show(app, format!("Subagents unavailable: {error}"))
            }
        }
    });
}

pub(crate) fn spawned_worker<'a>(
    spawn: &SpawnedAgent,
    workers: &'a [Worker],
) -> Option<&'a Worker> {
    let mut matches = workers
        .iter()
        .filter(|worker| worker.parent_run_id.is_some())
        .filter(|worker| {
            tool_views::agent_matches(
                spawn,
                &tool_views::Worker {
                    run_id: &worker.run_id,
                    agent_id: worker.agent_id.as_deref(),
                    assignment: &worker.assignment,
                    assignment_truncated: worker.assignment_truncated,
                },
            )
        });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

/// Opens a background command's output in the panel, beside the chat that started it.
pub(crate) fn open_command(mut app: Signal<AppState>, owner: usize, job: BackgroundJob) {
    let source = app.peek();
    if state::blocked(&source) || job.chat_id != owner as i64 {
        return;
    }
    let Some(scope) =
        Scope::capture(&source).filter(|scope| scope.chat_id == owner as i64 && owner > 0)
    else {
        return;
    };
    drop(source);
    let tab = VisibleTab::Command(job.id.clone());
    let pane = {
        let mut state = app.write();
        state.workspace.reveal(&scope);
        let Some(entry) = state.workspace.get_mut(&scope) else {
            return;
        };
        entry.open_command(job);
        entry.id
    };
    crate::primitives::focus::request(&visible_tab_id(pane, &tab));
}

pub(crate) fn open_subagents(mut app: Signal<AppState>, owner: usize) {
    let source = app.peek();
    if state::blocked(&source) {
        return;
    }
    let Some(scope) =
        Scope::capture(&source).filter(|scope| scope.chat_id == owner as i64 && owner > 0)
    else {
        return;
    };
    drop(source);
    let mut state = app.write();
    state.workspace.reveal(&scope);
    state.workspace.add(&scope, Tool::Subagents);
}

/// Opens the Subagents panel, selecting the worker if it can be identified.
pub(crate) fn open_subagent(mut app: Signal<AppState>, started: SpawnedAgent) {
    let source = crate::features::run_view::capture(app);
    let snapshot = app.peek();
    if state::blocked(&snapshot) {
        return;
    }
    let Some(scope) = Scope::capture(&snapshot).filter(|scope| scope.chat_id > 0) else {
        return;
    };
    drop(snapshot);
    let layout = try_consume_context::<PhoneLayout>();
    let started_on_phone = layout.is_some_and(|layout| *layout.0.peek());
    if started_on_phone {
        let mut state = app.write();
        let workspace = &mut state.workspace;
        workspace.reveal(&scope);
        if workspace.add(&scope, Tool::Subagents).is_none()
            && workspace
                .get(&scope)
                .is_none_or(|entry| entry.worker_tabs.is_empty())
        {
            return;
        }
    }
    spawn(async move {
        let result = async {
            source.revalidate().await?;
            let tree = source.endpoint()?.workers(scope.chat_id).await?;
            source.revalidate().await?;
            Ok::<_, kanto_client::connection::ClientError>(tree)
        }
        .await;
        if !source.current() || !scope.current(&app.peek()) || state::blocked(&app.peek()) {
            return;
        }
        let worker = result
            .ok()
            .and_then(|tree| spawned_worker(&started, &tree.workers).cloned());
        if !started_on_phone {
            let mut state = app.write();
            state.workspace.reveal(&scope);
            if worker.is_none() {
                state.workspace.add(&scope, Tool::Subagents);
            }
        }
        if let Some(worker) = worker {
            let phone = layout.is_some_and(|layout| *layout.0.peek());
            open_worker(app, &scope, worker, phone);
        }
    });
}

pub(crate) fn main_chat(mut app: Signal<AppState>) {
    let scope = Scope::capture(&app.peek());
    if let Some(scope) = scope {
        if let Some(entry) = app.write().workspace.get_mut(&scope) {
            entry.worker = None;
        }
    }
    crate::features::projects::editor::show_chat(app);
    crate::primitives::focus::request("Message Kanto Bot");
}

fn open_worker(mut app: Signal<AppState>, scope: &Scope, worker: Worker, phone: bool) {
    if !scope.current(&app.peek()) || state::blocked(&app.peek()) {
        return;
    }
    let pane = {
        let mut app = app.write();
        let workspace = &mut app.workspace;
        let Some(entry) = workspace.get_mut(scope).filter(|entry| entry.open) else {
            return;
        };
        let before = entry.active;
        if !entry.open_worker(worker, phone) {
            return;
        }
        let pane = entry.id;
        if entry.active != before {
            workspace.changed(scope);
        }
        pane
    };
    if phone {
        crate::primitives::focus::request(&subagents::back_id(pane));
    } else {
        focus_active_tab(app, scope);
    }
}

pub(crate) fn focus_address(mut app: Signal<AppState>) {
    let state = app.peek();
    if state::blocked(&state) {
        return;
    }
    let Some(scope) = Scope::capture(&state) else {
        return;
    };
    let browser = state.workspace.get(&scope).and_then(|entry| {
        entry
            .tab(entry.active)
            .filter(|tab| tab.tool == Tool::Browser)
            .or_else(|| entry.tabs.iter().find(|tab| tab.tool == Tool::Browser))
            .map(|tab| tab.id)
    });
    drop(state);
    let opened = {
        let mut state = app.write();
        state.workspace.reveal(&scope);
        if let Some(tab) = browser {
            state.workspace.select(&scope, tab);
            true
        } else {
            state.workspace.add(&scope, Tool::Browser).is_some()
        }
    };
    if opened {
        crate::features::projects::editor::show_chat(app);
        crate::primitives::focus::request("Search or enter address");
    }
}

/// The tool of the tab the open panel shows, for the leader's Website and Editor groups.
pub(crate) fn shown_tool(state: &AppState) -> Option<Tool> {
    let scope = Scope::capture(state)?;
    let entry = state.workspace.get(&scope).filter(|entry| entry.open)?;
    entry.tab(entry.active).map(|tab| tab.tool)
}

/// Leader then J on an Editor tab: the terminal under the code, or hides it
/// (the same rules as the Editor's Terminal button).
pub(crate) fn toggle_terminal_below(mut app: Signal<AppState>) {
    let state = app.peek();
    if state::blocked(&state) || shown_tool(&state) != Some(Tool::Editor) {
        return;
    }
    let Some(scope) = Scope::capture(&state) else {
        return;
    };
    let unavailable = context_note(&state, Tool::Terminal);
    drop(state);
    if let Some(reason) = unavailable {
        crate::features::notice::show(app, format!("{reason}."));
        return;
    }
    let mut state = app.write();
    if let Some(entry) = state.workspace.get_mut(&scope) {
        if entry.terminal_below {
            entry.terminal_below = false;
        } else {
            entry.show_terminal_below();
        }
    }
    state.workspace.changed(&scope);
}

/// Shell shortcuts act on the focused panel using the same guards as its strip.
pub(crate) fn new_tab(mut app: Signal<AppState>) {
    let state = app.peek();
    if state::blocked(&state) {
        return;
    }
    let Some(scope) = Scope::capture(&state) else {
        return;
    };
    drop(state);
    let mut state = app.write();
    state.workspace.reveal(&scope);
    let Some(entry) = state.workspace.get_mut(&scope) else {
        return;
    };
    let (pane, empty) = (entry.id, entry.tabs.is_empty());
    // An empty panel lists the choices itself, so the menu would repeat them.
    entry.new_menu = !empty;
    drop(state);
    if empty {
        focus_first_surface(app, &scope, pane);
    }
}

/// Focuses the empty panel's first tool that can open here.
fn focus_first_surface(app: Signal<AppState>, scope: &Scope, pane: u64) {
    let state = app.peek();
    if let Some(tool) = offered(&state)
        .into_iter()
        .find(|tool| launch_blocker(&state, scope, *tool, false).is_none())
    {
        crate::primitives::focus::current().request(&desktop::surface_id(pane, tool));
    }
}

/// Ctrl+` shows the chat's terminal (the last one used, or a new one) and
/// Ctrl+Shift+` opens another, from anywhere in the window. True when used.
pub(crate) fn terminal_shortcut(
    mut app: Signal<AppState>,
    event: &KeyboardEvent,
    phone: bool,
) -> bool {
    let modifiers = event.modifiers();
    if event.is_composing()
        || !modifiers.contains(Modifiers::CONTROL)
        || modifiers.intersects(Modifiers::META | Modifiers::ALT)
        || event.code() != Code::Backquote
    {
        return false;
    }
    let state = app.peek();
    let Some(scope) = Scope::capture(&state) else {
        return false;
    };
    if state::blocked(&state) || crate::primitives::focus::modal_open() {
        return false;
    }
    let blocker = launch_blocker(&state, &scope, Tool::Terminal, phone);
    drop(state);
    event.prevent_default();
    event.stop_propagation();
    if let Some(reason) = blocker {
        crate::features::notice::show(app, format!("{reason}."));
        return true;
    }
    let focus = crate::primitives::focus::current();
    let inside = focus.within("Chat workspace");
    {
        let mut state = app.write();
        let workspace = &mut state.workspace;
        workspace.reveal(&scope);
        let last = workspace
            .get(&scope)
            .and_then(state::Entry::terminal_tab)
            .filter(|_| !modifiers.contains(Modifiers::SHIFT));
        match last {
            Some(tab) => workspace.select(&scope, tab),
            None => {
                workspace.add(&scope, Tool::Terminal);
            }
        }
    }
    if inside {
        focus_active_tab(app, &scope);
    }
    true
}
pub(crate) fn move_tab(app: Signal<AppState>, previous: bool) {
    let state = app.peek();
    if state::blocked(&state) {
        return;
    }
    let Some(scope) = Scope::capture(&state) else {
        return;
    };
    let Some(entry) = state.workspace.get(&scope).filter(|entry| entry.open) else {
        return;
    };
    let tabs = entry.visible_tabs();
    let Some(index) = tabs.iter().position(|tab| *tab == entry.selected_tab()) else {
        return;
    };
    let next = if previous {
        (index + tabs.len() - 1) % tabs.len()
    } else {
        (index + 1) % tabs.len()
    };
    drop(state);
    select_visible_tab(app, &scope, &tabs[next]);
}

pub(crate) fn close_active_tab(app: Signal<AppState>) {
    let state = app.peek();
    if state::blocked(&state) {
        return;
    }
    let Some(scope) = Scope::capture(&state) else {
        return;
    };
    let Some(entry) = state.workspace.get(&scope).filter(|entry| entry.open) else {
        return;
    };
    let tab = entry.selected_tab();
    drop(state);
    close_visible_tab(app, &scope, &tab);
}

fn select_visible_tab(mut app: Signal<AppState>, scope: &Scope, tab: &VisibleTab) {
    match tab {
        VisibleTab::Tool(id) => app.write().workspace.select(scope, *id),
        VisibleTab::Worker(_) | VisibleTab::Command(_) => {
            if let Some(entry) = app.write().workspace.get_mut(scope) {
                entry.select_visible(tab);
            }
        }
    }
    focus_active_tab(app, scope);
}

fn visible_tab_id(pane: u64, tab: &VisibleTab) -> String {
    match tab {
        VisibleTab::Tool(id) => tab_id(pane, *id),
        VisibleTab::Worker(run) => format!("workspace-{pane}-worker-{run}"),
        VisibleTab::Command(id) => format!("workspace-{pane}-command-{id}"),
    }
}

fn focus_active_tab(app: Signal<AppState>, scope: &Scope) {
    if let Some(entry) = app.peek().workspace.get(scope) {
        crate::primitives::focus::request(&visible_tab_id(entry.id, &entry.selected_tab()));
    }
}

fn strip_keys(app: Signal<AppState>, scope: &Scope, tab: &VisibleTab, event: KeyboardEvent) {
    if !scope.current(&app.peek()) || state::blocked(&app.peek()) {
        return;
    }
    let key = event.key();
    if key == Key::Delete {
        if close_visible_tab(app, scope, tab) {
            event.prevent_default();
            event.stop_propagation();
        }
        return;
    }
    let Some(tabs) = app
        .peek()
        .workspace
        .get(scope)
        .map(state::Entry::visible_tabs)
    else {
        return;
    };
    let Some(index) = tabs.iter().position(|item| item == tab) else {
        return;
    };
    let next = match key {
        Key::ArrowRight => (index + 1).min(tabs.len() - 1),
        Key::ArrowLeft => index.saturating_sub(1),
        Key::Home => 0,
        Key::End => tabs.len() - 1,
        _ => return,
    };
    event.prevent_default();
    event.stop_propagation();
    select_visible_tab(app, scope, &tabs[next]);
}

fn trigger_id(id: u64) -> String {
    format!("kanto-workspace-trigger-{id}")
}
fn pane_id(id: u64) -> String {
    format!("kanto-workspace-pane-{id}")
}
fn divider_id(id: u64) -> String {
    format!("kanto-workspace-divider-{id}")
}
fn close(mut app: Signal<AppState>, scope: &Scope) -> bool {
    let snapshot = app.peek();
    if !scope.current(&snapshot) || state::blocked(&snapshot) {
        return false;
    }
    let Some(id) = snapshot.workspace.get(scope).map(|entry| entry.id) else {
        return false;
    };
    drop(snapshot);
    app.write().workspace.close(scope);
    // The existing focus owner checks retained-branch inertness and invalidates
    // pending callbacks on composition/navigation; no DOM query or app script.
    crate::primitives::focus::current().request(&trigger_id(id));
    true
}

#[component]
pub(crate) fn Toggle(
    app: Signal<AppState>,
    #[props(default)] side_panel: bool,
    #[props(default)] phone: bool,
    #[props(default)] on_toggle: Option<EventHandler<()>>,
) -> Element {
    let snapshot = app.read();
    let scope = Scope::capture(&snapshot);
    let open = is_open(&snapshot);
    let id = scope
        .as_ref()
        .map(|scope| snapshot.workspace.id(scope))
        .unwrap_or(0);
    let disabled = scope.is_none() || state::blocked(&snapshot);
    rsx! {
        Button {
            id: trigger_id(id), r#type: "button", class: "kanto-workspace-toggle",
            aria_label: if phone { if open { "Close tools" } else { "Open tools" } } else if open { "Hide side panel" } else { "Show side panel" },
            title: if phone { "Tools" } else if open { "Hide side panel" } else { "Show side panel" },
            aria_expanded: open.to_string(), aria_controls: pane_id(id), disabled,
            onclick: move |_| {
                if let Some(action) = on_toggle { action.call(()); } else { toggle(app); }
            },
            if side_panel {
                // Lucide `panel-right`, drawn by the wide layout's icon rules.
                svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, width: "14", height: "14", view_box: "0 0 24 24",
                    rect { x: "3", y: "3", width: "18", height: "18", rx: "2" }
                    path { d: "M15 3v18" }
                }
            } else {
                svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                    width: "18", height: "18", fill: "none", stroke: "currentColor", stroke_width: "1.8", view_box: "0 0 24 24",
                    rect { x: "3", y: "4", width: "18", height: "16", rx: "2" }
                    path { d: "M15 4v16" }
                }
            }
        }
    }
}

/// Mount below global app tabs, never in their strip. `children` includes the
/// chat header, transcript AND composer. No open/close branch replaces it.
#[component]
pub(crate) fn Frame(
    mut app: Signal<AppState>,
    on_load_chat: EventHandler<usize>,
    #[props(default)] phone: bool,
    #[props(default)] suspended: bool,
    /// The wide layout's side panel button: the panel's top-right corner while
    /// closed, the end of the pane header while open.
    #[props(default)]
    corner: bool,
    children: Element,
) -> Element {
    let phone_layout = use_memo(use_reactive!(|phone| phone));
    use_context_provider(|| PhoneLayout(phone_layout));
    let local_width = use_signal(|| 0.0_f64);
    let mut total = try_use_context::<FrameWidth>().map_or(local_width, |width| width.0);
    let mut drag = use_signal(|| None::<Resize>);
    let mut composing = use_signal(|| false);
    let identity = use_memo(move || state::Stamp::capture(&app.read()));
    let appearance = try_consume_context::<crate::features::appearance::Appearance>();
    let reduced = appearance.is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
    let snapshot = app.read();
    let scope = Scope::capture(&snapshot);
    let entry = scope
        .as_ref()
        .and_then(|scope| snapshot.workspace.get(scope));
    let open = entry.is_some_and(|entry| entry.open);
    let narrow = narrow_layout(phone, total());
    let width = geometry::preferred(entry.and_then(|entry| entry.width), total());
    let id = entry.map(|entry| entry.id).unwrap_or(0);
    let entries: Vec<_> = snapshot
        .workspace
        .entries
        .iter()
        .filter(|entry| !entry.cosmetic())
        .cloned()
        .collect();
    let blocked = state::blocked(&snapshot) || suspended;
    let has_tabs = entry.is_some_and(|entry| !entry.tabs.is_empty());
    drop(snapshot);
    // Each time a desktop chat with tabs is shown, its panel settles (see `State::settle`).
    let viewport = try_consume_context::<crate::platform::viewport::MeasuredViewport>();
    let measured = use_memo(move || viewport.is_some_and(|viewport| viewport.0.read().is_some()));
    let settle_scope = scope.clone();
    use_effect(use_reactive!(|settle_scope, has_tabs, phone| {
        let width = viewport.and_then(|viewport| *viewport.0.peek());
        if !measured() || phone || !has_tabs {
            return;
        }
        if let (Some(scope), Some((width, _))) = (settle_scope, width) {
            app.write().workspace.settle(&scope, width);
        }
    }));
    use_effect(use_reactive!(|open, narrow, blocked, scale, suspended| {
        let _ = identity();
        if suspended {
            composing.set(false);
        }
        if !open
            || narrow
            || blocked
            || composing()
            || drag
                .peek()
                .as_ref()
                .is_some_and(|resize| !resize.stamp.current(&app.peek()) || resize.scale != scale)
        {
            cancel_resize(app, drag);
        }
    }));
    // A root dialog can open without mutating AppState (model forms). Watch
    // only while a divider owns a pointer; don't leave its hit layer above a new
    // focus/IME/Settings owner until the next pointer movement.
    let _interruptions = use_resource(use_reactive!(|open, narrow, blocked, scale| {
        let resizing = drag().is_some();
        async move {
            if !resizing {
                return;
            }
            loop {
                futures_timer::Delay::new(std::time::Duration::from_millis(32)).await;
                let Some(resize) = drag.try_peek().ok().and_then(|r| r.clone()) else {
                    return;
                };
                if !open
                    || narrow
                    || blocked
                    || composing()
                    || crate::primitives::focus::modal_open()
                    || !resize.stamp.current(&app.peek())
                    || resize.scale != scale
                {
                    cancel_resize(app, drag);
                    return;
                }
            }
        }
    }));
    crate::features::back::use_back_handler(move || {
        let snapshot = app.peek();
        let scope = Scope::capture(&snapshot);
        let open = is_open(&snapshot);
        drop(snapshot);
        !suspended && !composing() && open && scope.as_ref().is_some_and(|scope| close(app, scope))
    });
    let start_scope = scope.clone();
    let root_style = format!("--workspace-pane-width:{width}px;");
    rsx! {
        // Static component-owned stylesheet is present in SSR and hydration.
        style { dangerous_inner_html: concat!(include_str!("workspace.css"), include_str!("desktop.css")) }
        Div {
            class: "kanto-chat-workbench", style: root_style,
            "data-open": open.to_string(), "data-narrow": narrow.to_string(),
            "data-phone": phone.to_string(), "data-reduced": reduced.to_string(),
            "data-resizing": drag().is_some().to_string(),
            oncompositionstart: move |_| { composing.set(true); cancel_resize(app, drag); },
            oncompositionend: move |_| composing.set(false),
            onresize: move |event: ResizeEvent| {
                if let Ok(size) = event.data().get_border_box_size() {
                    if size.width.is_finite() && (size.width - *total.peek()).abs() > 0.5 { total.set(size.width); }
                }
            },
            onpointermove: move |event: PointerEvent| {
                let Some(resize) = drag.peek().clone() else { return; };
                if resize.pointer != event.pointer_id() { return; }
                if !open || narrow || blocked || composing() || crate::primitives::focus::modal_open() || !resize.stamp.current(&app.peek()) || resize.scale != scale { cancel_resize(app, drag); return; }
                event.prevent_default(); event.stop_propagation();
                let next = geometry::clamp(resize.width + (resize.x - event.client_coordinates().x) / scale, total());
                if let Some(entry) = app.write().workspace.get_mut(&resize.scope) { entry.width = Some(next); }
            },
            onpointerup: move |event: PointerEvent| {
                if drag.peek().as_ref().is_some_and(|resize| resize.pointer == event.pointer_id()) {
                    if let Some(resize) = drag.take() {
                        if resize.stamp.current(&app.peek()) && !blocked && !composing() && !crate::primitives::focus::modal_open() {
                            let width = app.peek().workspace.get(&resize.scope).and_then(|entry| entry.width);
                            app.write().workspace.commit_width(&resize.scope, width);
                        } else { restore_resize(app, &resize); }
                    }
                }
            },
            onpointercancel: move |_| cancel_resize(app, drag),
            Div { class: "kanto-workbench-conversation",
                inert: if open && narrow { Some("") } else { None },
                aria_hidden: (open && narrow).to_string(),
                {children}
                if corner && !open { Div { class: "kanto-workbench-corner", Toggle { app, side_panel: true } } }
            }
            Div {
                id: divider_id(id), class: "kanto-workbench-separator", role: "separator",
                aria_hidden: (!open || narrow).to_string(),
                aria_label: "Resize chat workspace", aria_orientation: "vertical", aria_controls: pane_id(id),
                aria_valuemin: geometry::bounds(total()).0.to_string(),
                aria_valuemax: geometry::bounds(total()).1.to_string(), aria_valuenow: width.round().to_string(),
                aria_valuetext: format!("{} pixels for workspace", width.round()),
                tabindex: if open && !narrow { "0" } else { "-1" },
                inert: if !open || narrow { Some("") } else { None },
                onpointerdown: move |event: PointerEvent| {
                    if !open || narrow || blocked || composing() || crate::primitives::focus::modal_open() || !event.is_primary()
                        || event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) { return; }
                    let Some(scope) = start_scope.clone() else { return; };
                    if !scope.current(&app.peek()) { return; }
                    event.prevent_default(); event.stop_propagation();
                    crate::primitives::focus::current().request(&divider_id(id));
                    let original = app.peek().workspace.get(&scope).and_then(|entry| entry.width);
                    drag.set(Some(Resize { pointer: event.pointer_id(), pane: id, x: event.client_coordinates().x,
                        width, original, scale, scope, stamp: state::Stamp::capture(&app.peek()) }));
                },
                onkeydown: move |event: KeyboardEvent| {
                    if event.is_composing() || composing() || blocked || !open || narrow
                        || event.modifiers().intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::ALT) { return; }
                    let Some(scope) = Scope::capture(&app.peek()) else { return; };
                    if event.key() == Key::Escape {
                        event.prevent_default(); event.stop_propagation();
                        if drag.peek().is_some() { cancel_resize(app, drag); }
                        else { close(app, &scope); }
                    } else if let Some(next) = geometry::key(&event.key(), width, total(), event.modifiers().contains(Modifiers::SHIFT)) {
                        event.prevent_default(); event.stop_propagation();
                        app.write().workspace.commit_width(&scope, Some(next));
                    }
                },
            }
            Div { class: "kanto-workbench-panes", inert: if open { None } else { Some("") }, aria_hidden: (!open).to_string(),
                for entry in entries {
                    Pane { key: "{entry.id}", app, entry: entry.clone(),
                        active: open && scope.as_ref() == Some(&entry.scope) && !blocked,
                        visible: scope.as_ref() == Some(&entry.scope), narrow, phone, on_load_chat,
                        toggle: corner && open && scope.as_ref() == Some(&entry.scope) }
                }
            }
            if drag().is_some() {
                // A window-sized owned hit layer keeps the drag across the
                // divider without application JS/pointer-capture shims.
                Div { class: "kanto-workbench-resize-capture", aria_hidden: "true",
                    onpointerleave: move |_| cancel_resize(app, drag),
                }
            }
        }
    }
}

fn restore_resize(mut app: Signal<AppState>, resize: &Resize) {
    // Restore the original entry only; cancellation after A→B must never set B's
    // width. Numeric pane identity survives admission; request stamps do not.
    if let Some(entry) = app
        .write()
        .workspace
        .entries
        .iter_mut()
        .find(|entry| entry.id == resize.pane)
    {
        entry.width = resize.original;
    }
}
fn cancel_resize(app: Signal<AppState>, mut drag: Signal<Option<Resize>>) {
    if drag.peek().is_none() {
        return;
    }
    if let Some(resize) = drag.take() {
        restore_resize(app, &resize);
    }
}

#[derive(Clone, Default, PartialEq)]
struct Contexts {
    /// A project is selected and settled; the launcher's Editor button needs it.
    project: bool,
    terminal: Option<TerminalScope>,
    /// The chat exists; its desktop belongs to it.
    chat: bool,
}
impl Contexts {
    fn capture(app: &AppState, epoch: u64) -> Self {
        Self {
            project: project_ready(app),
            chat: app.chat.selected_chat > 0,
            terminal: terminal_scope(app, 0).map(|scope| TerminalScope { epoch, ..scope }),
        }
    }
    /// The one plain reason the launcher's project tools are off, if any.
    fn launch_note(&self, tool: Tool) -> Option<&'static str> {
        match tool {
            Tool::Terminal | Tool::Editor if !self.project => Some("Pick a project first"),
            // A terminal belongs to the chat, which exists once its first message is sent.
            Tool::Terminal if self.terminal.is_none() => Some("Starts after your first message"),
            Tool::Desktop if !self.chat => Some("Starts after your first message"),
            _ => None,
        }
    }
    /// Each Terminal tab has its own shell.
    fn terminal(&self, tab: u64) -> Option<TerminalScope> {
        let scope = self.terminal.clone()?;
        Some(TerminalScope { tab, ..scope })
    }
}

/// What a new tab can show here: the tools, then a bot chat's lists of its place.
fn offered(app: &AppState) -> Vec<Tool> {
    let mut tools = Tool::ALL.to_vec();
    if !place::place_bots(app).is_empty() {
        tools.extend(Tool::PLACES);
    }
    tools
}

fn launch_blocker(app: &AppState, scope: &Scope, tool: Tool, phone: bool) -> Option<&'static str> {
    if tool.place() && place::place_bots(app).is_empty() {
        return Some("Only in a bot chat");
    }
    Contexts::capture(app, 0).launch_note(tool).or_else(|| {
        if phone && tool == Tool::Editor {
            return scope.owner.is_none().then_some("Open a chat");
        }
        app.workspace
            .get(scope)
            .and_then(|entry| entry.add_blocker(tool))
    })
}

/// Why a project tool can't open in the current chat, if it can't.
fn context_note(app: &AppState, tool: Tool) -> Option<&'static str> {
    Contexts::capture(app, 0).launch_note(tool)
}

/// The phone Editor is its own screen; it keeps the tools panel's bottom bar.
#[component]
pub(crate) fn PhoneEditorBar(app: Signal<AppState>) -> Element {
    let state = app.read();
    let entry = Scope::capture(&state)
        .and_then(|scope| state.workspace.get(&scope))
        .cloned();
    drop(state);
    rsx! {
        if let Some(entry) = entry {
            phone::Bar { app, entry, active: true, composing: false, editor: true }
        } else {
            phone::EditorBackBar { app }
        }
    }
}

/// Each Editor tab is its own editor view with its own open files. Never 0 and
/// below the chat strip's views (`editor::tabs::FIRST_VIEW`).
pub(crate) fn editor_view(pane: u64, tab: u64) -> u64 {
    ((pane + 1) << 20) | (tab & 0xF_FFFF)
}

fn tab_id(pane: u64, tab: u64) -> String {
    format!("workspace-{pane}-{tab}-tab")
}
fn panel_id(pane: u64, tab: u64) -> String {
    format!("workspace-{pane}-{tab}-panel")
}

fn close_visible_tab(mut app: Signal<AppState>, scope: &Scope, tab: &VisibleTab) -> bool {
    let snapshot = app.peek();
    if !scope.current(&snapshot) || state::blocked(&snapshot) {
        return false;
    }
    let Some(entry) = snapshot.workspace.get(scope) else {
        return false;
    };
    let selected = entry.selected_tab() == *tab;
    match tab {
        VisibleTab::Tool(id) => {
            let Some(tool) = entry.tab(*id) else {
                return false;
            };
            let Some(stores) = try_consume_context::<Stores>() else {
                return false;
            };
            let mut terminal = stores.terminal;
            if tool.tool == Tool::Terminal && terminal.peek().workspace_tab_busy(scope, *id) {
                return false;
            }
            let shell = terminal_scope(&snapshot, *id);
            let pane = entry.id;
            drop(snapshot);
            let Some(removed) = app.write().workspace.close_tab(scope, *id) else {
                return false;
            };
            match (removed.tool, shell) {
                (Tool::Terminal, Some(shell)) => terminal.write().forget(&shell),
                // Its open-file list goes; the files' buffers stay for other Editor tabs.
                (Tool::Editor, _) => {
                    let mut editor = stores.editor;
                    editor.write().forget_tab(editor_view(pane, *id));
                }
                _ => {}
            }
            let closed = app
                .peek()
                .workspace
                .get(scope)
                .is_none_or(|entry| !entry.open);
            if closed {
                // Closing the last tab closes the panel; its button takes focus back.
                crate::primitives::focus::current().request(&trigger_id(pane));
                return true;
            }
        }
        VisibleTab::Worker(run) => {
            drop(snapshot);
            if !app
                .write()
                .workspace
                .get_mut(scope)
                .is_some_and(|entry| entry.close_worker(run))
            {
                return false;
            }
        }
        VisibleTab::Command(id) => {
            drop(snapshot);
            if !app
                .write()
                .workspace
                .get_mut(scope)
                .is_some_and(|entry| entry.close_command(id))
            {
                return false;
            }
        }
    }
    if selected {
        focus_active_tab(app, scope);
    }
    true
}

fn use_busy_tabs(entry: &state::Entry) -> Memo<Vec<u64>> {
    let terminals = use_context::<Stores>().terminal;
    let scope = entry.scope.clone();
    let tabs: Vec<_> = entry
        .tabs
        .iter()
        .filter(|tab| tab.tool == Tool::Terminal)
        .map(|tab| tab.id)
        .collect();
    use_memo(use_reactive!(|scope, tabs| {
        let store = terminals.read();
        tabs.into_iter()
            .filter(|tab| store.workspace_tab_busy(&scope, *tab))
            .collect()
    }))
}

#[component]
fn Pane(
    app: Signal<AppState>,
    entry: state::Entry,
    active: bool,
    visible: bool,
    narrow: bool,
    phone: bool,
    on_load_chat: EventHandler<usize>,
    /// Ends the header with the side panel button (see `Frame::corner`).
    #[props(default)]
    toggle: bool,
) -> Element {
    let stores = use_context::<Stores>();
    let preference_status = try_consume_context::<preferences::Status>();
    let pane = entry.id;
    // The Terminal tab on screen: the selected one, or the one below the Editor.
    let shown = entry.shown_terminal();
    let source_epoch = stores.epoch;
    let counter = stores.next_epoch.clone();
    // A Settings or slot A→B→A interruption, or another terminal tab, changes
    // the terminal request epoch even if all target labels return. Old drivers
    // cannot publish new input ACKs.
    let terminal_epoch = use_memo(use_reactive!(|active, visible, shown| {
        let _ = source_epoch();
        let _ = (active, visible, shown);
        counter.set(
            counter
                .get()
                .checked_add(1)
                .expect("workspace request epoch exhausted"),
        );
        counter.get()
    }));
    let retained = use_hook(|| Rc::new(RefCell::new(Contexts::default())));
    let current = visible && entry.scope.current(&app.read());
    let fresh = if current {
        Contexts::capture(&app.read(), terminal_epoch())
    } else {
        Contexts::default()
    };
    if current {
        let mut retained = retained.borrow_mut();
        if fresh.terminal.is_some() {
            retained.terminal = fresh.terminal.clone();
        }
    }
    // A temporary reload/pending selection must not replace native input nodes
    // with an unavailable branch. Keep the previous context mounted, but only
    // fresh captured availability may activate its operations/readers.
    let context = retained.borrow().clone();
    // The terminal store changes on every poll; re-render only when a tab's
    // shell starts or stops.
    let busy = use_busy_tabs(&entry);
    let mut composing = use_signal(|| false);
    let mut terminal_controls = use_signal(|| false);
    let mut new_menu = use_signal(|| false);
    let selected_worker = entry.desktop_worker().map(|worker| worker.run_id.clone());
    let selected_command = entry.shown_command().map(|job| job.id.clone());
    // A worker or command tab covers the tool tabs' panels.
    let item_shown = selected_command.is_some() || (!phone && selected_worker.is_some());
    use_context_provider(|| Composition(composing));
    // The browser on screen lends the phone's bottom bar Back and Forward.
    phone::use_web();
    use_effect(use_reactive!(|active| {
        if !active {
            composing.set(false);
        }
    }));
    crate::features::back::use_back_handler(move || active && *composing.peek());
    let scope = entry.scope.clone();
    let back_scope = scope.clone();
    let escape_scope = scope.clone();
    let empty = entry.tabs.is_empty();
    let can_add = active;
    // An empty desktop panel lists the tools; their letters work wherever the pane has focus.
    let new_page = !phone && !item_shown && empty;
    let shortcut_scope = scope.clone();
    let reduced = try_consume_context::<crate::features::appearance::Appearance>()
        .is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    // The shell's New tab shortcut asks for the + menu.
    let menu_request = entry.new_menu;
    let request_scope = scope.clone();
    use_effect(use_reactive!(|menu_request| {
        if menu_request {
            new_menu.set(true);
            if let Some(entry) = app.write().workspace.get_mut(&request_scope) {
                entry.new_menu = false;
            }
        }
    }));
    // A tab change fades the shown panel in; the first show does not.
    let showing = (!empty).then_some(entry.active);
    let first_shown = use_hook(|| showing);
    let mut switched = use_signal(|| false);
    use_effect(use_reactive!(|showing| {
        if showing != first_shown && !*switched.peek() {
            switched.set(true);
        }
    }));
    let editor_shown = entry.tool() == Some(Tool::Editor) && !item_shown;
    let below = editor_shown.then_some(shown).flatten();
    // A bot chat's place: whose lists show, and the faces that pick it.
    let live = use_hook(try_consume_context::<crate::features::attention::Live>);
    let (place_bots, who, own, stale) = {
        let state = app.read();
        if current {
            let bots = place::place_bots(&state);
            let feed = live.and_then(|live| live.feed.read().clone());
            let who = place::who(&state, &bots, entry.who.as_deref(), feed.as_ref());
            let own = crate::features::conversations::botchat::of(&state).is_some();
            let stale = place::stale(&state, &entry, &bots);
            (bots, who, own, stale)
        } else {
            (Vec::new(), None, false, false)
        }
    };
    // A list tab restored for a chat that has no bot place (its bot was removed) would be blank: drop it.
    let stale_scope = scope.clone();
    use_effect(use_reactive!(|stale| {
        if !stale {
            return;
        }
        let ids: Vec<u64> = app
            .peek()
            .workspace
            .get(&stale_scope)
            .map(|entry| {
                entry
                    .tabs
                    .iter()
                    .filter(|tab| tab.tool.place())
                    .map(|tab| tab.id)
                    .collect()
            })
            .unwrap_or_default();
        for id in ids {
            app.write().workspace.close_tab(&stale_scope, id);
        }
    }));
    rsx! {
        Region { id: pane_id(pane), class: "kanto-workbench-pane",
            "data-reader-active": active.to_string(), "data-switched": switched().to_string(),
            hidden: !visible, inert: if active { None } else { Some("") }, aria_label: "Chat workspace",
            // A click on empty space focuses the pane, so its keys work there too.
            tabindex: "-1",
            oncompositionstart: move |_| composing.set(true), oncompositionend: move |_| composing.set(false),
            onkeydown: move |event: KeyboardEvent| {
                if !active || composing() || event.is_composing() || !event.default_action_enabled() { return; }
                if event.key() == Key::Escape && !event.is_auto_repeating() {
                    // Editors/terminal/inspection own their inner Escape first.
                    event.prevent_default(); event.stop_propagation(); close(app, &escape_scope);
                } else if !phone && desktop::opens_new_tab(&event) {
                    event.prevent_default(); event.stop_propagation();
                    if !can_add {
                    } else if empty {
                        focus_first_surface(app, &shortcut_scope, pane);
                    } else {
                        new_menu.set(true);
                    }
                } else if new_page {
                    desktop::open_shortcut(app, &shortcut_scope, pane, &event);
                }
            },
            if phone { phone::Top { entry: entry.clone(), face: who.clone().filter(|_| place_bots.len() > 1 || !own), on_terminal_controls: move |_| terminal_controls.toggle() } }
            Div { class: "kanto-workbench-header", hidden: phone, "data-focus-region": "true", "data-focus-entry": "selected",
                if narrow { Button { class: "kanto-workbench-back", r#type: "button",
                    disabled: composing(), onclick: move |_| { close(app, &back_scope); },
                    crate::components::shared::icons::LineIcon { size: 14,
                        path { d: "m12 19-7-7 7-7" }
                        path { d: "M19 12H5" }
                    }
                    "Back to chat"
                } }
                if let Some(who) = who.clone() {
                    place::Faces { app, scope: scope.clone(), pane, bots: place_bots.clone(), who, own, disabled: composing(), phone: false }
                }
                Div { class: "kanto-workbench-strip",
                    Div { class: "kanto-workbench-tabs", role: "tablist", aria_label: "Workspace tabs",
                        for tab in entry.tabs.iter().cloned() {
                            {
                                let id = tab.id;
                                let selected = entry.active == id && !item_shown;
                                let label = tab.label();
                                let running = busy.read().contains(&id);
                                let (select_scope, keys_scope, close_scope) = (scope.clone(), scope.clone(), scope.clone());
                                let (mute_scope, middle_scope) = (scope.clone(), scope.clone());
                                rsx! {
                                    Div { key: "{id}", class: "kanto-workbench-tab", role: "presentation", "data-selected": selected.to_string(),
                                        Button { id: tab_id(pane, id), role: "tab", r#type: "button",
                                            aria_selected: selected.to_string(), aria_controls: if !phone && tab.tool == Tool::Browser { format!("workspace-{pane}-browser-panel") } else { panel_id(pane, id) }, title: "{label}",
                                            tabindex: if selected { "0" } else { "-1" }, disabled: composing(),
                                            onkeydown: move |event: KeyboardEvent| {
                                                if active && !composing() && !event.is_composing() {
                                                    strip_keys(app, &keys_scope, &VisibleTab::Tool(id), event);
                                                }
                                            },
                                            // A middle click closes the tab, as in a browser.
                                            onmousedown: move |event: MouseEvent| {
                                                if event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Auxiliary) { return; }
                                                event.prevent_default();
                                                if active && !composing() && !running && middle_scope.current(&app.peek()) {
                                                    close_visible_tab(app, &middle_scope, &VisibleTab::Tool(id));
                                                }
                                            },
                                            onclick: move |_| {
                                                if !active || composing() || !select_scope.current(&app.peek()) { return; }
                                                let mut app = app;
                                                app.write().workspace.select(&select_scope, id);
                                            },
                                            if !phone {
                                                desktop::TabIcon { tool: tab.tool, icon: tab.browser.icon.clone(), loading: tab.browser.loading }
                                            }
                                            span { "{label}" }
                                        }
                                        if tab.browser.audible || tab.browser.muted {
                                            Button { class: "kanto-workbench-tab-close", r#type: "button",
                                                aria_label: if tab.browser.muted { "Unmute page" } else { "Mute page" },
                                                title: if tab.browser.muted { "Unmute page" } else { "Mute page" },
                                                aria_pressed: tab.browser.muted.to_string(), disabled: composing(),
                                                onclick: move |event: MouseEvent| {
                                                    event.stop_propagation();
                                                    if !active || composing() || !mute_scope.current(&app.peek()) { return; }
                                                    let mut app = app;
                                                    if let Some(page) = app.write().workspace.get_mut(&mute_scope).and_then(|entry| entry.tabs.iter_mut().find(|tab| tab.id == id)) {
                                                        page.browser.mute_requested = Some(!page.browser.muted);
                                                    };
                                                },
                                                crate::components::shared::icons::IconSpeaker { muted: tab.browser.muted }
                                            }
                                        }
                                        Button { class: "kanto-workbench-tab-close", r#type: "button", tabindex: "-1",
                                            aria_label: format!("Close {label} tab"),
                                            title: if running { "Stop the shell to close this tab".to_string() } else if tab.page_text.is_some() { "Send or discard the page text first".to_string() } else { format!("Close {label}") },
                                            disabled: running || composing() || tab.page_text.is_some(),
                                            onclick: move |_| {
                                                if !active || composing() || !close_scope.current(&app.peek()) { return; }
                                                close_visible_tab(app, &close_scope, &VisibleTab::Tool(id));
                                            },
                                            crate::components::shared::icons::LineIcon { size: 12, stroke: 1.8,
                                                path { d: "M18 6 6 18" }
                                                path { d: "m6 6 12 12" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        for worker in entry.worker_tabs.iter().cloned() {
                            {
                                let run = worker.run_id.clone();
                                let tab = VisibleTab::Worker(run.clone());
                                let selected = selected_worker.as_deref() == Some(run.as_str());
                                let select_scope = scope.clone();
                                let key_scope = scope.clone();
                                let close_scope = scope.clone();
                                let key_tab = tab.clone();
                                let select_tab = tab.clone();
                                rsx! {
                                    Div { key: "worker-{run}", class: "kanto-workbench-tab", role: "presentation", "data-selected": selected.to_string(),
                                        Button { id: visible_tab_id(pane, &tab), role: "tab", r#type: "button",
                                            aria_selected: selected.to_string(), aria_controls: "workspace-{pane}-worker-panel-{run}",
                                            tabindex: if selected { "0" } else { "-1" }, disabled: composing(),
                                            onkeydown: move |event: KeyboardEvent| {
                                                if active && !composing() && !event.is_composing() {
                                                    strip_keys(app, &key_scope, &key_tab, event);
                                                }
                                            },
                                            onclick: move |_| {
                                                if !phone && active && !composing() && select_scope.current(&app.peek()) {
                                                    select_visible_tab(app, &select_scope, &select_tab);
                                                }
                                            },
                                            desktop::ToolIcon { tool: Tool::Subagents, size: 14 }
                                            span { "{worker.name}" }
                                        }
                                        Button { class: "kanto-workbench-tab-close", r#type: "button", tabindex: "-1", aria_label: "Close {worker.name} tab", title: "Close {worker.name}", disabled: composing(),
                                            onclick: move |_| {
                                                if active && !composing() {
                                                    close_visible_tab(app, &close_scope, &tab);
                                                }
                                            },
                                            crate::components::shared::icons::LineIcon { size: 12, stroke: 1.8,
                                                path { d: "M18 6 6 18" }
                                                path { d: "m6 6 12 12" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        for job in entry.command_tabs.iter().cloned() {
                            {
                                let tab = VisibleTab::Command(job.id.clone());
                                let selected = selected_command.as_deref() == Some(job.id.as_str());
                                let select_scope = scope.clone();
                                let key_scope = scope.clone();
                                let close_scope = scope.clone();
                                let key_tab = tab.clone();
                                let select_tab = tab.clone();
                                rsx! {
                                    Div { key: "command-{job.id}", class: "kanto-workbench-tab", role: "presentation", "data-selected": selected.to_string(),
                                        Button { id: visible_tab_id(pane, &tab), role: "tab", r#type: "button", title: "{job.command}",
                                            aria_selected: selected.to_string(), aria_controls: "workspace-{pane}-command-panel-{job.id}",
                                            tabindex: if selected { "0" } else { "-1" }, disabled: composing(),
                                            onkeydown: move |event: KeyboardEvent| {
                                                if active && !composing() && !event.is_composing() {
                                                    strip_keys(app, &key_scope, &key_tab, event);
                                                }
                                            },
                                            onclick: move |_| {
                                                if active && !composing() && select_scope.current(&app.peek()) {
                                                    select_visible_tab(app, &select_scope, &select_tab);
                                                }
                                            },
                                            desktop::ToolIcon { tool: Tool::Terminal, size: 14 }
                                            span { class: "kanto-workbench-tab-command", "{job.command}" }
                                        }
                                        Button { class: "kanto-workbench-tab-close", r#type: "button", tabindex: "-1", aria_label: "Close {job.command} tab", title: "Close", disabled: composing(),
                                            onclick: move |_| {
                                                if active && !composing() {
                                                    close_visible_tab(app, &close_scope, &tab);
                                                }
                                            },
                                            crate::components::shared::icons::LineIcon { size: 12, stroke: 1.8,
                                                path { d: "M18 6 6 18" }
                                                path { d: "m6 6 12 12" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if !phone {
                        desktop::NewTab { app, scope: scope.clone(), pane, enabled: can_add, composing: composing(),
                            empty: empty && entry.worker_tabs.is_empty() && entry.command_tabs.is_empty(), reduced, expanded: new_menu }
                    }
                }
                if toggle { Div { class: "kanto-workbench-header-end", Toggle { app, side_panel: true } } }
            }
            if let Some(status) = preference_status.filter(|_| visible) {
                if let Some(error) = (status.error)() {
                    p { class: "kanto-workspace-error", role: "status", "{error}" }
                }
            }
            for tab in entry.tabs.iter().filter(|tab| tab.tool != Tool::Terminal && (phone || tab.tool != Tool::Browser)).cloned() {
                {
                    let reading = active && entry.active == tab.id && !item_shown;
                    rsx! {
                        Div { key: "{tab.id}", class: "kanto-workbench-section", role: "tabpanel",
                            id: panel_id(pane, tab.id), aria_labelledby: tab_id(pane, tab.id),
                            // Subagents and a desktop are one pane each; an Editor or browser has its own.
                            "data-focus-region": (matches!(tab.tool, Tool::Subagents | Tool::Desktop) || tab.tool.place()).then_some("true"),
                            "data-focus-main": (matches!(tab.tool, Tool::Subagents | Tool::Desktop) || tab.tool.place()).then_some("true"),
                            hidden: entry.active != tab.id || item_shown, "data-reader-active": reading.to_string(),
                            inert: if reading { None } else { Some("") },
                            if tab.visited {
                                match tab.tool {
                                    Tool::Subagents => rsx! {
                                        subagents::Subagents { app, scope: scope.clone(), view: pane, active: reading, phone, on_load_chat,
                                            on_open_worker: { let scope = scope.clone(); move |worker: Worker| {
                                                if active && !composing() {
                                                    open_worker(app, &scope, worker, phone);
                                                }
                                            } }
                                        }
                                    },
                                    Tool::Browser => rsx! {
                                        crate::features::browser::BrowserPane { app, scope: scope.clone(), pane, tab: tab.id, active: reading, phone, desktop: !phone }
                                    },
                                    Tool::Desktop => rsx! {
                                        chat_desktop::ChatDesktop { app, chat: scope.chat_id, active: reading, phone }
                                    },
                                    Tool::Chats | Tool::Projects | Tool::Activity => rsx! {
                                        if let Some(who) = who.clone() {
                                            place::PlaceList { key: "{who}", app, tool: tab.tool, who, disabled: composing(), phone, on_load_chat }
                                        }
                                    },
                                    Tool::Editor => {
                                        // Each Editor tab is its own view, with its own open files.
                                        let editor = crate::features::projects::editor::EditorScope::capture(&app.read())
                                            .map(|editor| crate::features::projects::editor::EditorScope { view: editor_view(pane, tab.id), ..editor });
                                        let unavailable = (!phone).then(|| context_note(&app.read(), Tool::Terminal)).flatten();
                                        let below_open = entry.terminal_below;
                                        let toggle_scope = scope.clone();
                                        let back_scope = scope.clone();
                                        rsx! {
                                            crate::features::projects::editor::EditorPane { app, scope: editor, store: stores.editor, active: reading, phone,
                                                on_back: move |_| { close(app, &back_scope); } }
                                            if !phone {
                                                // Far bottom right of the Editor, under the explorer.
                                                Div { class: "kanto-workbench-terminal-toggle",
                                                    Button { class: "kanto-workbench-terminal-toggle-button", r#type: "button",
                                                        aria_expanded: below_open.to_string(),
                                                        title: if below_open { "Hide terminal" } else { "Show terminal" },
                                                        disabled: !reading || composing() || unavailable.is_some(),
                                                        onclick: move |_| {
                                                            if !active || composing() || !toggle_scope.current(&app.peek()) { return; }
                                                            let mut app = app;
                                                            let mut state = app.write();
                                                            if let Some(entry) = state.workspace.get_mut(&toggle_scope) {
                                                                if entry.terminal_below { entry.terminal_below = false; } else { entry.show_terminal_below(); }
                                                            }
                                                            state.workspace.changed(&toggle_scope);
                                                        },
                                                        crate::components::shared::icons::LineIcon { size: 14,
                                                            path { d: "M12 19h8" }
                                                            path { d: "m4 17 6-6-6-6" }
                                                        }
                                                        "Terminal"
                                                    }
                                                }
                                            }
                                        }
                                    },
                                    Tool::Terminal => rsx! {},
                                }
                            }
                        }
                    }
                }
            }
            if empty && entry.worker_tabs.is_empty() && entry.command_tabs.is_empty() {
                if phone {
                    Div { class: "kanto-workbench-section",
                        phone::Surfaces { app, scope: scope.clone(), active, composing: composing() }
                    }
                } else {
                    desktop::Surfaces { app, scope: scope.clone(), pane, enabled: active, composing: composing(), menu: false, on_pick: |_| {} }
                }
            }
            if !phone {
                for worker in entry.worker_tabs.iter().cloned() {
                    {
                        let run = worker.run_id.clone();
                        let selected = selected_worker.as_deref() == Some(run.as_str());
                        rsx! {
                            Div { key: "worker-{run}", class: "kanto-workbench-section kanto-workspace-worker", role: "tabpanel",
                                id: "workspace-{pane}-worker-panel-{run}", aria_labelledby: "workspace-{pane}-worker-{run}",
                                hidden: !selected, inert: if active && selected { None } else { Some("") },
                                subagents::Detail { app, worker, scope: scope.clone(), view: pane, denied: false,
                                    active: active && selected, phone: false, on_load_chat,
                                    on_back: { let scope = scope.clone(); move |_| {
                                        if active && scope.current(&app.peek()) {
                                            select_visible_tab(app, &scope, &VisibleTab::Tool(entry.active));
                                        }
                                    } }
                                }
                            }
                        }
                    }
                }
            }
            // A command's output keeps reading while its tab is hidden, so switching back shows it all.
            for job in entry.command_tabs.iter().cloned() {
                {
                    let selected = selected_command.as_deref() == Some(job.id.as_str());
                    rsx! {
                        Div { key: "command-{job.id}", class: "kanto-workbench-section kanto-workspace-command", role: "tabpanel",
                            "data-focus-region": "true", "data-focus-main": "true",
                            id: "workspace-{pane}-command-panel-{job.id}", aria_labelledby: "workspace-{pane}-command-{job.id}",
                            hidden: !selected, inert: if active && selected { None } else { Some("") },
                            crate::features::work::jobs::CommandOutput { app, job, active: active && selected }
                        }
                    }
                }
            }
            // One desktop viewer shares the runtime session across workspace pages.
            if !phone && entry.keeps_browser() {
                Div { class: "kanto-workbench-section", role: "tabpanel",
                    id: "workspace-{pane}-browser-panel", aria_labelledby: tab_id(pane, entry.active),
                    hidden: entry.tool() != Some(Tool::Browser) || item_shown,
                    inert: if active && entry.tool() == Some(Tool::Browser) && !item_shown { None } else { Some("") },
                    crate::features::browser::BrowserPane { app, scope: scope.clone(), pane, tab: entry.active, active: active && entry.tool() == Some(Tool::Browser) && !item_shown, desktop: true }
                }
            }
            // One mounted terminal per Terminal tab: shown full by its tab, or below
            // the Editor when it is the one used last. Hiding or moving a view never
            // starts or stops a shell.
            for tab in entry.tabs.iter().filter(|tab| tab.tool == Tool::Terminal).cloned() {
                {
                    let on_screen = shown == Some(tab.id) && !item_shown;
                    let bottom = below == Some(tab.id);
                    let reading = active && on_screen && fresh.terminal.is_some();
                    rsx! {
                        Div { key: "{tab.id}", class: "kanto-workspace-terminal-slot", role: "tabpanel",
                            id: panel_id(pane, tab.id), aria_labelledby: tab_id(pane, if bottom { entry.active } else { tab.id }),
                            "data-placement": if bottom { "bottom" } else { "full" },
                            "data-reader-active": reading.to_string(),
                            "data-focus-region": "true", "data-focus-entry": ".kanto-terminal-grid",
                            "data-focus-main": (!bottom).then_some("true"),
                            hidden: !on_screen, inert: if active && on_screen { None } else { Some("") },
                            if tab.visited {
                                if let Some(scope) = context.terminal(tab.id) {
                                    crate::features::terminal::TerminalPane { app, scope, store: stores.terminal, active: reading, phone, phone_controls: terminal_controls(), desktop: !phone }
                                } else {
                                    p { class: "kanto-workspace-notice", {context_note(&app.read(), Tool::Terminal).unwrap_or("Starts after your first message")} }
                                }
                            }
                        }
                    }
                }
            }
            if phone {
                phone::Bar { app, entry: entry.clone(), active, composing: composing() }
            }
        }
    }
}
