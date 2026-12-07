//! Goal authoring and inspection for both graphical layouts.

use crate::features::conversations::state::SidebarChat;
use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::{
    core::{current_scope_id, Runtime},
    prelude::*,
};
use kanto_client::connection::{ClientError, GoalConnection, Reply, ResourceContext};
use kanto_contracts::conversations::ChatGoal;
use kanto_frontend_shared::commands::goal::GoalCommand;
use std::{cell::RefCell, rc::Rc};
mod session;
use session::{GoalSession, Operation, View};

const SAVE_FAILURE: &str = "Couldn't save the goal.";

const NO_GOAL: &str = "No goal is set for this chat.";
const WAIT_UPLOADS: &str = "Wait for uploads to finish before setting a goal.";
const CHANGE_PENDING: &str = "A goal change is still in progress. Try again in a moment.";

#[cfg(target_arch = "wasm32")]
pub(crate) type Endpoint = kanto_client::browser::BrowserConnection;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type Endpoint = kanto_client::in_process::InProcessConnection;
#[derive(Clone)]
struct Services<C = Endpoint> {
    session: Rc<RefCell<Result<GoalSession<C>, ClientError>>>,
    owner: ScopeId,
    refresh: Signal<u64>,
}
// These mocked-executor tests use the Linux-only Tokio dev dependency.
#[cfg(all(test, target_os = "linux"))]
mod tests;

/// Authenticated application-root injection; no global selected connection.
// Injected by the wasm and non-native fallback platform branches.
#[allow(dead_code)]
pub(crate) fn provide(endpoint: Result<Endpoint, ClientError>, runtime: String) {
    let services = use_services(
        endpoint,
        ResourceContext {
            runtime_id: runtime,
            principal_id: String::new(),
            project_directory_id: None,
        },
    );
    use_context_provider(|| services);
}
fn use_services<C: Clone + 'static>(
    endpoint: Result<C, ClientError>,
    context: ResourceContext,
) -> Services<C> {
    let refresh = use_signal(|| 0);
    use_hook(|| Services {
        session: Rc::new(RefCell::new(endpoint.map(|c| GoalSession::new(c, context)))),
        owner: current_scope_id(),
        refresh,
    })
}
pub(crate) fn refresh_signal() -> Option<Signal<u64>> {
    try_consume_context::<Services>().map(|services| services.refresh)
}

fn view(app: &AppState) -> View {
    View {
        chat: app.chat.selected_chat,
        epoch: app.chat.attachment_epoch,
        project: app.chat.pinned_project_id,
        directory: app.projects.selected_id.clone(),
        // The verified owner also covers paired devices, which have no cookie binding.
        binding: app.auth.owner_identity(),
        owner: crate::features::chat_sessions::active_owner(app),
        selection: app.ui.project_selection_view.clone(),
    }
}
fn begin<C: Clone>(
    services: &Services<C>,
    current: View,
    command: bool,
) -> Result<Option<Operation<C>>, ClientError> {
    services
        .session
        .borrow_mut()
        .as_mut()
        .map(|owner| owner.begin(current, command))
        .map_err(|e| e.clone())
}
fn publish<C: Clone>(
    mut app: Signal<AppState>,
    services: &Services<C>,
    operation: &Operation<C>,
    reply: Reply<ChatGoal>,
    source: usize,
    submitted_input: Option<(&str, &crate::features::draft::Edit)>,
) -> (bool, bool) {
    let mut published = false;
    let mut retry_read = false;
    let mut command_failed = false;
    app.with_mut(|s| {
        let result = match services.session.borrow_mut().as_mut() {
            Ok(owner) => owner.accept(operation, reply, view(s)),
            Err(error) => Err(error.clone()),
        };
        if operation.command && s.chat.goal_pending == Some((source, operation.view.epoch)) {
            s.chat.goal_pending = None;
        }
        if result == Err(ClientError::StaleContext) {
            if operation.command {
                // Returning to the source while its write was pending suppressed
                // reads. Re-observe now, using the current view's fresh session.
                let mut refresh = services.refresh;
                refresh += 1;
            }
            return;
        }
        match result {
            Ok(goal) => {
                let Ok(chat_id) = usize::try_from(goal.chat_id) else {
                    command_failed = operation.command;
                    retry_read = !operation.command;
                    return;
                };
                if source != operation.view.chat
                    || (source > 0 && chat_id != source)
                    || (operation.creates_chat && chat_id == 0)
                    || (source == 0
                        && chat_id > 0
                        && (!operation.creates_chat
                            || !materialize_goal(s, &operation.view, &goal)))
                {
                    command_failed = operation.command;
                    retry_read = !operation.command;
                    return;
                }
                if submitted_input.is_some_and(|(input, edit)| {
                    s.chat.input == input && s.chat.draft_activity.accepts(edit)
                }) {
                    s.chat.input.clear();
                }
                if chat_id > 0 && source == 0 {
                    crate::features::projects::state::invalidate_chat_list_epoch(s);
                    // Goal creation returns no project assignment. Retain the
                    // directory as next-run intent, not fabricated membership.
                    s.chat.pinned_project_id = None;
                    if !s.projects.chats.iter().any(|chat| chat.id == chat_id) {
                        s.projects.chats.insert(
                            0,
                            SidebarChat {
                                id: chat_id,
                                title: "New chat".into(),
                                project_id: None,
                            },
                        );
                    }
                }
                s.chat.goal = Some(goal);
                published = true;
            }
            Err(error) => {
                if operation.command && error == ClientError::Conflict {
                    let mut refresh = services.refresh;
                    refresh += 1;
                }
                command_failed = operation.command;
                retry_read = !operation.command
                    && matches!(
                        error,
                        ClientError::Offline | ClientError::Rejected(408 | 429 | 500..=599)
                    );
            }
        }
    });
    if command_failed {
        crate::features::notice::show(app, SAVE_FAILURE);
    }
    (published, retry_read)
}

/// Called only after the actual goal session accepted its reply. A goal write
/// materializes its captured private editor owner, never a fabricated run receipt.
fn materialize_goal(state: &mut AppState, origin: &View, goal: &ChatGoal) -> bool {
    if origin.chat != 0
        || goal.chat_id <= 0
        || origin.owner.is_none()
        || origin.binding.is_none()
        || view(state) != *origin
    {
        return false;
    }
    let Some(old) = crate::features::workspace::Scope::capture(state) else {
        return false;
    };
    let new = crate::features::workspace::Scope {
        chat_id: goal.chat_id,
        ..old.clone()
    };
    let retained_pane = state.workspace.get(&old).is_some();
    if retained_pane && state.workspace.get(&new).is_some() {
        return false;
    }
    if !crate::features::chat_sessions::state::materialize(state, 0, goal.chat_id, "New chat") {
        return false;
    }
    // This maps the original local pane/intent only. No run authority, project
    // assignment or operation ticket is synthesized from the goal response.
    if retained_pane {
        state.workspace.accepted(&old, new);
    }
    true
}

pub(crate) fn pending(app: &AppState) -> bool {
    // A return to the same chat has a new view epoch, not a different write.
    app.chat
        .goal_pending
        .is_some_and(|(chat, _)| chat == app.chat.selected_chat)
}

/// Goal strip actions. A click never consumes the composer's text.
pub(crate) fn apply(app: Signal<AppState>, command: GoalCommand) {
    apply_with(app, command, consume_context::<Services>(), false);
}
/// A `/goal` typed into the composer. Success clears exactly that text.
pub(crate) fn apply_typed(app: Signal<AppState>, command: GoalCommand) {
    apply_with(app, command, consume_context::<Services>(), true);
}
fn apply_with<C: GoalConnection + Clone + 'static>(
    mut app: Signal<AppState>,
    command: GoalCommand,
    services: Services<C>,
    typed: bool,
) {
    let current = view(&app.read());
    let source = current.chat;
    let epoch = current.epoch;
    let creates_chat = source == 0 && matches!(&command, GoalCommand::Set(_));
    if creates_chat && (current.owner.is_none() || current.binding.is_none()) {
        crate::features::notice::show(app, SAVE_FAILURE);
        return;
    }
    if creates_chat
        && (app.peek().chat.attachment_uploads > 0
            || crate::features::attachments::blocks_send(&app.peek()))
    {
        crate::features::notice::show(app, WAIT_UPLOADS);
        return;
    }
    let mut operation = match begin(&services, current, true) {
        Ok(Some(operation)) => operation,
        Ok(None) => {
            crate::features::notice::show(app, CHANGE_PENDING);
            return;
        }
        Err(_) => {
            crate::features::notice::show(app, SAVE_FAILURE);
            return;
        }
    };
    operation.creates_chat = creates_chat;
    let revision = app
        .read()
        .chat
        .goal
        .as_ref()
        .filter(|g| g.chat_id == source as i64)
        .map(|g| g.revision);
    let submitted = typed.then(|| {
        (
            app.read().chat.input.clone(),
            app.read().chat.draft_activity.edit.clone(),
        )
    });
    app.with_mut(|s| {
        s.chat.goal_pending = Some((source, epoch));
        if matches!(
            s.ui.notice.text(),
            Some(SAVE_FAILURE | NO_GOAL | WAIT_UPLOADS | CHANGE_PENDING)
        ) {
            s.ui.notice.dismiss();
        }
        if !matches!(command, GoalCommand::Show) {
            s.chat.last_run_ending = None;
        }
    });
    let plan_after = match &command {
        GoalCommand::Set(value) => Some(value.clone()),
        _ => None,
    };
    let show = matches!(&command, GoalCommand::Show);
    Runtime::current().spawn(services.owner, async move {
        let reply = operation
            .session
            .apply_goal(source as i64, command, revision)
            .await;
        let (published, _) = publish(
            app,
            &services,
            &operation,
            reply,
            source,
            submitted
                .as_ref()
                .map(|(input, edit)| (input.as_str(), edit)),
        );
        if published {
            if show && current_goal(&app.peek()).is_none() {
                crate::features::notice::show(app, NO_GOAL);
            }
            if let Some(request) = plan_after {
                crate::features::conversations::run::submit_command(
                    app,
                    format!("/plan {request}"),
                );
            }
        }
    });
}

fn use_observation<C: GoalConnection + Clone + 'static>(
    app: Signal<AppState>,
    services: Services<C>,
) -> Memo<usize> {
    let current = use_memo(move || view(&app.read()));
    let selected = use_memo(move || current().chat);
    // A goal loop ends by clearing the goal on the server, so look again when a run finishes.
    let running = use_memo(move || app.read().chat.pending_run_chat_id.is_some());
    let command_pending = use_memo(move || pending(&app.read()));
    use_effect(move || {
        let _ = (services.refresh)();
        let _ = running();
        // Sidebar pushes can arrive before a command reply. Read again after it settles.
        if command_pending() {
            return;
        }
        let view = current();
        let chat_id = view.chat;
        if chat_id == 0 {
            return;
        }
        let Ok(Some(operation)) = begin(&services, view, false) else {
            return;
        };
        let services = services.clone();
        spawn(async move {
            for attempt in 0..3 {
                if attempt > 0 {
                    futures_timer::Delay::new(std::time::Duration::from_millis(250 * attempt))
                        .await;
                }
                if !app
                    .try_peek()
                    .is_ok_and(|state| self::view(&state) == operation.view)
                    || !services
                        .session
                        .borrow()
                        .as_ref()
                        .is_ok_and(|session| session.is_latest(&operation))
                {
                    break;
                }
                let reply = operation.session.goal(chat_id as i64).await;
                let (_, retry) = publish(app, &services, &operation, reply, chat_id, None);
                if !retry {
                    break;
                }
            }
        });
    });
    selected
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GoalPhase {
    Idle,
    Pursuing,
}

fn current_goal(app: &AppState) -> Option<&ChatGoal> {
    app.chat.goal.as_ref().filter(|goal| {
        goal.chat_id == app.chat.selected_chat as i64
            && goal
                .value
                .as_ref()
                .is_some_and(|value| !value.trim().is_empty())
    })
}

fn pursuit(app: &AppState) -> Option<(i64, u64)> {
    let goal = current_goal(app)?;
    (app.chat.pending_run_chat_id == Some(goal.chat_id) && !app.chat.active_run_plan)
        .then_some((goal.chat_id, goal.revision))
}

#[component]
pub(crate) fn GoalContext(app: Signal<AppState>, #[props(default)] class: String) -> Element {
    let Some(services) = try_use_context::<Services>() else {
        return rsx! {};
    };
    let selected = use_observation(app, services);
    let _selected_chat = selected() as i64;
    let state = app.read();
    let goal = current_goal(&state).and_then(|g| g.value.clone());
    let pursuing = pursuit(&state).is_some();
    drop(state);
    // Completion of a model run is not evidence that a goal was achieved.
    // Track only an explicit, nonempty goal; even an empty goal has a record.
    let mut elapsed = use_signal(|| 0_u64);
    let mut tracked = use_signal(|| None::<(i64, u64)>);
    // Never write state during render: the pursuit transition runs as an effect.
    use_effect(move || {
        let next = pursuit(&app.read());
        let previous = *tracked.peek();
        if previous == next {
            return;
        }
        tracked.set(next);
        elapsed.set(0);
    });
    // The one-second timer exists only while a goal is actively pursued; an idle
    // goal costs no polling. `tracked` is the dependency, so the resource
    // restarts per pursuit and is cancelled on unmount.
    let _elapsed_timer = use_resource(move || {
        let pursuit = tracked();
        async move {
            if pursuit.is_none() {
                return;
            }
            loop {
                futures_timer::Delay::new(std::time::Duration::from_secs(1)).await;
                if tracked.peek().is_none() {
                    break;
                }
                let next = *elapsed.peek() + 1;
                elapsed.set(next);
            }
        }
    });
    // The composer strip carries an active goal only. A stale "no goal" status
    // must not pin an empty strip above the composer.
    if goal.is_none() {
        return rsx! {};
    }
    // Keep the explicit goal visible after every terminal outcome. Only an
    // explicit goal change can remove it; elapsed time cannot establish success.
    let phase = if pursuing {
        GoalPhase::Pursuing
    } else {
        GoalPhase::Idle
    };
    rsx! {
        GoalStrip {
            phase,
            value: goal,
            elapsed: elapsed(),
            on_clear: move |_| apply(app, GoalCommand::Clear),
            class,
        }
    }
}

#[component]
fn GoalStrip(
    phase: GoalPhase,
    value: Option<String>,
    elapsed: u64,
    on_clear: EventHandler<()>,
    #[props(default)] class: String,
) -> Element {
    let mut expanded = use_signal(|| false);
    let pursuing = phase == GoalPhase::Pursuing;
    let expanded_value = expanded();
    let label = if pursuing {
        "Pursuing goal".to_owned()
    } else {
        "Goal".to_owned()
    };
    let label_class = if pursuing {
        "shrink-0 font-medium text-kanto-primary"
    } else {
        "shrink-0 font-medium text-kanto-secondary"
    };
    let icon_class = if pursuing {
        "shrink-0 text-kanto-primary motion-safe:animate-spin"
    } else {
        "shrink-0 text-kanto-muted"
    };
    rsx! {
        Div {
            class: "goal-strip {class} border-b border-kanto-border text-xs text-kanto-secondary",
            aria_label: "Chat goal",
            Div { class: "flex min-h-9 w-full items-center gap-2",
                Button {
                    class: "flex min-h-9 min-w-0 flex-1 items-center gap-2 rounded-t-[25px] border-0 bg-transparent text-left focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-kanto-accent",
                    aria_expanded: expanded_value,
                    onclick: move |_| expanded.toggle(),
                    span { class: icon_class, aria_hidden: "true",
                        svg {
                            style: "fill:none;stroke:currentColor;stroke-width:1.7;stroke-linecap:round;stroke-linejoin:round",
                            class: "size-3.5",
                            view_box: "0 0 24 24",
                            path { d: "M20 12a8 8 0 1 1-2.35-5.65" }
                            path { d: "M20 4v4h-4" }
                        }
                    }
                    span { class: label_class, "{label}" }
                    if let Some(text) = value.clone() {
                        span { class: "min-w-0 flex-1 truncate text-kanto-primary", "{text}" }
                    } else {
                        span { class: "min-w-0 flex-1" }
                    }
                    if pursuing {
                        span { class: "shrink-0 tabular-nums text-kanto-muted", "• {elapsed}s" }
                    }
                }
                Button {
                    class: "grid size-6 shrink-0 place-items-center rounded-md border-0 bg-transparent text-kanto-muted hover:bg-kanto-hover hover:text-kanto-primary focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-kanto-accent",
                    r#type: "button",
                    aria_label: "Clear goal",
                    title: "Clear goal",
                    onclick: move |_| on_clear.call(()),
                    svg {
                        style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                        class: "size-3.5",
                        view_box: "0 0 24 24",
                        path { d: "M4 7h16" }
                        path { d: "M10 7V5h4v2" }
                        path { d: "m6 7 1 12h10l1-12" }
                    }
                }
                Button {
                    class: "grid size-6 shrink-0 place-items-center rounded-md border-0 bg-transparent text-kanto-muted hover:bg-kanto-hover hover:text-kanto-primary focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-kanto-accent",
                    r#type: "button",
                    aria_label: if expanded_value { "Collapse goal" } else { "Expand goal" },
                    onclick: move |_| expanded.toggle(),
                    svg {
                        class: if expanded_value { "size-3.5 rotate-180" } else { "size-3.5" },
                        style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                        view_box: "0 0 24 24",
                        path { d: "m7 10 5 5 5-5" }
                    }
                }
            }
            if expanded_value {
                Div { class: "border-t border-kanto-border pt-2 pb-1",
                    if let Some(text) = value {
                        p { class: "m-0 whitespace-pre-wrap text-[13px] leading-[1.5] text-kanto-primary [overflow-wrap:anywhere]", "{text}" }
                    } else {
                        p { class: "m-0 text-[13px] text-kanto-muted", "No goal is set for this chat." }
                    }
                }
            }
        }
    }
}
