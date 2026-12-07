//! The composer follows a selected worker without replacing any chat's draft.
use crate::{
    features::{attention::Live, run_view, session::OwnerIdentity},
    models::AppState,
    primitives::{
        controls::{Button, Div},
        focus,
    },
};
use dioxus::prelude::*;
use kanto_client::connection::{ClientError, RuntimeConnection};
use kanto_contracts::{
    conversations::sessions::StoredChatSummary, runs::workers::WorkerTree,
    tools::project::BackgroundJob,
};
use kanto_frontend_shared::presentation::subagent_bar::{next_agent, AgentMove, BarAgent};

#[derive(Clone, PartialEq)]
struct Key {
    machine: OwnerIdentity,
    authority: crate::features::draft::Edit,
    owner: usize,
}

#[derive(Clone, Copy)]
struct Bar {
    cache: Signal<Option<(Key, WorkerTree, Vec<StoredChatSummary>)>>,
    parent_wait: Signal<Option<(Key, bool)>>,
    live: Live,
}

fn waiting(state: &AppState) -> bool {
    state
        .chat
        .messages
        .iter()
        .filter_map(|row| row.tool.as_ref())
        .any(|tool| {
            tool.name == "subagent_start"
                && tool.status.is_running()
                && !kanto_frontend_shared::presentation::tool_views::spawned_agent(tool).background
        })
}

fn owner(state: &AppState) -> (usize, Option<usize>) {
    let current = state.chat.selected_chat;
    state
        .subagent_view
        .iter()
        .find(|(_, worker)| **worker == current)
        .map_or((current, None), |(parent, worker)| (*parent, Some(*worker)))
}

/// The chat whose agents and commands the bar lists: the parent while you follow a worker.
pub(crate) fn owner_chat(state: &AppState) -> usize {
    owner(state).0
}

fn key(state: &AppState) -> Option<Key> {
    let (owner, _) = owner(state);
    (owner > 0).then_some(())?;
    Some(Key {
        machine: state.auth.owner_identity()?,
        authority: state.chat_sessions.authority.clone(),
        owner,
    })
}

/// A read in progress may finish before the next read starts. All intervening
/// changes coalesce into one latest key; other chats do not wake this reader.
pub(crate) fn provide(app: Signal<AppState>, live: Live, enabled: bool) {
    let mut cache = use_signal(|| None);
    let mut parent_wait = use_signal(|| None);
    use_context_provider(|| Bar {
        cache,
        parent_wait,
        live,
    });
    let wait = use_memo(move || {
        let state = app.read();
        let (owner, child) = owner(&state);
        if child.is_some() {
            return None;
        }
        Some((
            key(&state)?,
            live.chat_running(owner as i64) && waiting(&state),
        ))
    });
    use_effect(move || {
        if let Some(wait) = wait() {
            parent_wait.set(Some(wait));
        }
    });
    let wanted = use_memo(move || {
        enabled.then_some(())?;
        let key = key(&app.read())?;
        let revision = (
            live.worker_revision(key.owner as i64),
            live.refresh_revision(),
        );
        Some((key, revision))
    });
    let mut busy = use_signal(|| false);
    let mut requested = use_signal(|| None);
    use_effect(move || {
        let desired = wanted();
        if busy() {
            return;
        }
        if desired == *requested.peek() {
            return;
        }
        requested.set(desired.clone());
        let Some((key, revision)) = desired else {
            cache.set(None);
            return;
        };
        busy.set(true);
        let source = run_view::capture(app);
        spawn(async move {
            let still_wanted = || {
                source.root_current()
                    && source.authority_current()
                    && self::key(&app.peek()).as_ref() == Some(&key)
                    && (
                        live.worker_revision(key.owner as i64),
                        live.refresh_revision(),
                    ) == revision
            };
            let mut delay = 250;
            while still_wanted() {
                let result = async {
                    source.revalidate_retained().await?;
                    let tree = source.owner_endpoint()?.workers(key.owner as i64).await?;
                    let ids: Vec<_> = std::iter::once(key.owner as i64)
                        .chain(tree.workers.iter().rev().map(|worker| worker.chat_id))
                        .filter(|id| *id > 0)
                        .take(100)
                        .collect();
                    let chats = if tree.workers.is_empty() {
                        Vec::new()
                    } else {
                        source.owner_endpoint()?.chat_summaries(&ids).await?
                    };
                    source.revalidate_retained().await?;
                    Ok::<_, ClientError>((tree, chats))
                }
                .await;
                if !still_wanted() {
                    break;
                }
                match result {
                    Ok((tree, chats)) => {
                        cache.set(Some((key.clone(), tree, chats)));
                        break;
                    }
                    Err(ClientError::Unauthorized | ClientError::Forbidden) => {
                        cache.set(None);
                        break;
                    }
                    Err(ClientError::Offline | ClientError::Rejected(408 | 429 | 500..=599)) => {
                        futures_timer::Delay::new(std::time::Duration::from_millis(delay)).await;
                        delay = (delay * 2).min(4000);
                    }
                    Err(_) => break,
                }
            }
            busy.set(false);
        });
    });
}

#[derive(Clone, PartialEq)]
struct Agent {
    entry: BarAgent,
    unread: bool,
    started: Option<i64>,
    ended: Option<i64>,
}

#[derive(Clone, PartialEq)]
struct View {
    owner: usize,
    current: Option<i64>,
    agents: Vec<Agent>,
    /// Background commands share the bar: the chat waits on them like on its agents.
    commands: Vec<BackgroundJob>,
    previous: usize,
    waiting: bool,
    parent_title: String,
    parent_running: bool,
}

impl View {
    fn entries(&self) -> Vec<BarAgent> {
        self.agents
            .iter()
            .map(|agent| agent.entry.clone())
            .collect()
    }
}

fn view(app: Signal<AppState>) -> Option<View> {
    let state = app.read();
    let key = key(&state)?;
    let (_, current) = owner(&state);
    let current = current.map(|chat| chat as i64);
    let bar = try_consume_context::<Bar>()?;
    let cache = bar.cache.read();
    let snapshot = cache.as_ref().filter(|(cached, _, _)| cached == &key);
    let owner_running = bar.live.chat_running(key.owner as i64);
    let waiting = owner_running
        && if current.is_some() {
            bar.parent_wait
                .read()
                .as_ref()
                .is_some_and(|(cached, waiting)| cached == &key && *waiting)
        } else {
            waiting(&state)
        };
    let summaries = snapshot.map_or(&[][..], |(_, _, summaries)| summaries.as_slice());
    let parent_title = summaries
        .iter()
        .find(|chat| chat.id == key.owner as i64)
        .map(|chat| chat.title.clone())
        .or_else(|| {
            state
                .projects
                .chats
                .iter()
                .find(|chat| chat.id == key.owner)
                .map(|chat| chat.title.clone())
        })
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Parent chat".into());
    let mut previous = 0;
    let mut seen = std::collections::HashSet::new();
    let mut agents: Vec<Agent> = Vec::new();
    if let Some((_, tree, _)) = snapshot {
        for worker in tree.workers.iter().rev().filter(|worker| worker.depth == 1) {
            if !seen.insert(worker.chat_id) {
                continue;
            }
            let unread =
                unread_in(&state, summaries, worker.chat_id) && current != Some(worker.chat_id);
            let live = worker.status.is_active();
            if !live && !unread && current != Some(worker.chat_id) {
                previous += 1;
                continue;
            }
            let task = worker
                .assignment
                .lines()
                .find(|line| !line.trim().is_empty())
                .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            agents.push(Agent {
                entry: BarAgent {
                    run_id: worker.run_id.clone(),
                    chat_id: worker.chat_id,
                    name: worker.name.clone(),
                    task,
                    live,
                },
                unread,
                started: worker.started_at.or(worker.created_at),
                ended: worker.ended_at,
            });
        }
    }
    agents.sort_by_key(|agent| !agent.entry.live);
    let commands = crate::features::work::jobs::running(key.owner as i64);
    if agents.is_empty() && commands.is_empty() && current.is_none() {
        return None;
    }
    let waiting = waiting || (!commands.is_empty() && !owner_running);
    Some(View {
        owner: key.owner,
        current,
        agents,
        commands,
        previous,
        waiting,
        parent_title,
        parent_running: owner_running,
    })
}

pub(crate) fn switch(mut app: Signal<AppState>, parent: usize, worker: Option<i64>) {
    let Some(view) = view(app).filter(|view| view.owner == parent) else {
        return;
    };
    let chat = match worker {
        Some(id) if view.agents.iter().any(|agent| agent.entry.chat_id == id) => {
            let Ok(chat) = usize::try_from(id) else {
                return;
            };
            chat
        }
        Some(id) if view.current == Some(id) => app.peek().chat.selected_chat,
        Some(_) => return,
        None => parent,
    };
    super::load_chat_by_id(app, chat);
    if app.peek().chat.selected_chat != chat {
        return;
    }
    if worker.is_some() {
        app.write().subagent_view.insert(parent, chat);
    } else {
        app.write().subagent_view.remove(&parent);
    }
    crate::features::projects::editor::show_chat(app);
    focus::request("Message Kanto Bot");
}

pub(crate) fn move_current(app: Signal<AppState>, step: AgentMove) {
    if let Some(view) = view(app) {
        if view.current.is_some() || !view.agents.is_empty() {
            switch(
                app,
                view.owner,
                next_agent(&view.entries(), view.current, step),
            );
        }
    } else if step == AgentMove::Main {
        crate::features::projects::editor::show_chat(app);
        focus::request("Message Kanto Bot");
    }
}

enum Pick {
    Move(AgentMove),
    Number(usize),
}
fn pick(key: KeyEvent) -> Option<Pick> {
    Some(match key {
        KeyEvent::ArrowDown | KeyEvent::ArrowRight => Pick::Move(AgentMove::Next),
        KeyEvent::ArrowLeft => Pick::Move(AgentMove::Previous),
        KeyEvent::ArrowUp => Pick::Move(AgentMove::Main),
        KeyEvent::Character(number) if number.len() == 1 => {
            let index = number.parse::<usize>().ok()?.checked_sub(1)?;
            Pick::Number(index)
        }
        _ => return None,
    })
}

type KeyEvent = dioxus::prelude::Key;

#[cfg(target_arch = "wasm32")]
fn has_caret() -> bool {
    use wasm_bindgen::JsCast;
    web_sys::window()
        .and_then(|window| window.document())
        .and_then(|doc| doc.active_element())
        .and_then(|el| el.dyn_into::<web_sys::HtmlTextAreaElement>().ok())
        .is_some_and(|editor| {
            let start = editor.selection_start().ok().flatten();
            start.is_some() && start == editor.selection_end().ok().flatten()
        })
}

#[cfg(not(target_arch = "wasm32"))]
fn has_caret() -> bool {
    false
}

pub(crate) fn composer_key(
    app: Signal<AppState>,
    mut armed: Signal<bool>,
    event: &KeyboardEvent,
) -> bool {
    if event.is_composing() || !event.default_action_enabled() {
        return false;
    }
    let key = event.key();
    if event.modifiers() == Modifiers::CONTROL
        && matches!(&key, KeyEvent::Character(s) if s.eq_ignore_ascii_case("x"))
    {
        if view(app).is_some() && has_caret() {
            armed.set(true);
            event.prevent_default();
            event.stop_propagation();
            return true;
        }
        armed.set(false);
        return false;
    }
    if !*armed.peek() {
        return false;
    }
    armed.set(false);
    if !event.modifiers().is_empty() || event.is_auto_repeating() {
        return false;
    }
    let Some(view) = view(app) else {
        return false;
    };
    match pick(key) {
        Some(Pick::Move(step)) => switch(
            app,
            view.owner,
            next_agent(&view.entries(), view.current, step),
        ),
        Some(Pick::Number(index)) => {
            if let Some(agent) = view.agents.get(index) {
                switch(app, view.owner, Some(agent.entry.chat_id));
            }
        }
        None => return false,
    }
    event.prevent_default();
    event.stop_propagation();
    true
}

/// Whether an agent's chat has output nobody has read yet: the server's
/// summaries, else this window's own record of the chat.
pub(crate) fn unread_in(state: &AppState, summaries: &[StoredChatSummary], chat_id: i64) -> bool {
    let chat = summaries.iter().find(|chat| chat.id == chat_id);
    let local = usize::try_from(chat_id)
        .ok()
        .and_then(|id| state.projects.chat_activity.get(&id))
        .and_then(|activity| activity.summary.as_ref());
    let last = chat
        .and_then(|chat| chat.last_message_id)
        .max(local.and_then(|chat| chat.last_message_id));
    let read = chat
        .and_then(|chat| chat.seen_through)
        .max(local.and_then(|chat| chat.seen_through));
    last.is_some_and(|last| read.is_none_or(|seen| last > seen))
}

/// The chat summaries the bar last read, for screens that list the same agents.
pub(crate) fn summaries() -> Vec<StoredChatSummary> {
    try_consume_context::<Bar>()
        .and_then(|bar| bar.cache.read().as_ref().map(|(_, _, chats)| chats.clone()))
        .unwrap_or_default()
}

/// The bar's line: "2 agents and 1 command running", "Waiting on 1 agent".
pub(crate) fn live_label(agents: usize, commands: usize, waiting: bool) -> Option<String> {
    let count = |n: usize, noun: &str| match n {
        0 => None,
        1 => Some(format!("1 {noun}")),
        n => Some(format!("{n} {noun}s")),
    };
    let what = [count(agents, "agent"), count(commands, "command")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" and ");
    if what.is_empty() {
        None
    } else if waiting {
        Some(format!("Waiting on {what}"))
    } else if commands > 0 {
        Some(format!("{what} running"))
    } else {
        Some(format!("{what} working"))
    }
}

/// A short time for a row: how long the agent has run, or ran.
pub(crate) fn short_time(started: Option<i64>, ended: Option<i64>, now: i64) -> String {
    let Some(started) = started else {
        return String::new();
    };
    let seconds = ended.unwrap_or(now).saturating_sub(started).max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else {
        format!("{}h", seconds / 3600)
    }
}

/// Styles for [`AgentRow`]; the picker and the Subagents screen both include it.
pub(crate) const ROW_STYLE: &str = include_str!("agent_rows.css");

/// One agent row, drawn alike by the composer's picker and the Subagents
/// screen: the lead slot, the role, the muted task and a short time, which a
/// stop square replaces on hover while the agent works.
#[component]
pub(crate) fn AgentRow(
    name: String,
    task: String,
    when: String,
    working: bool,
    #[props(default)] unread: bool,
    #[props(default)] here: bool,
    #[props(default)] id: Option<String>,
    #[props(default)] disabled: bool,
    #[props(default)] title: Option<String>,
    #[props(default)] stopping: bool,
    #[props(default)] spinning: bool,
    on_pick: EventHandler<()>,
    #[props(default)] on_stop: Option<EventHandler<()>>,
) -> Element {
    rsx! {
        Div { class: "agent-choice", "data-working": working.to_string(), "data-current": here.to_string(),
            Button { id, class: "agent-switch-row", r#type: "button", aria_current: here.then_some("true"),
                disabled, title,
                onclick: move |_| on_pick.call(()),
                AgentLead { working, unread }
                span { class: "agent-switch-role", "{name}" }
                span { class: "agent-task", title: "{task}", "{task}" }
                span { class: "agent-when", "{when}" }
            }
            if let Some(stop) = on_stop.filter(|_| working) {
                Button { class: "agent-stop", r#type: "button", title: "Stop", aria_label: "Stop {name}",
                    disabled: stopping,
                    onclick: move |_| stop.call(()),
                    if spinning { AgentLead { working: true } }
                    else { span { class: "agent-stop-square", aria_hidden: "true" } }
                }
            }
        }
    }
}

#[component]
pub(crate) fn AgentLead(working: bool, #[props(default)] unread: bool) -> Element {
    rsx! {
        span { class: "agent-lead", aria_hidden: "true",
            if working { span { class: "agent-lead-spin" } }
            else if unread { span { class: "agent-lead-dot" } }
        }
    }
}

#[component]
pub(crate) fn SubagentBar(app: Signal<AppState>, armed: Signal<bool>, phone: bool) -> Element {
    let Some(view) = view(app) else {
        return VNode::empty();
    };
    let chat = view.current.unwrap_or(view.owner as i64);
    rsx! { Switcher { key: "{chat}", app, armed, view, phone } }
}

#[component]
fn Switcher(app: Signal<AppState>, mut armed: Signal<bool>, view: View, phone: bool) -> Element {
    let mut open = use_signal(|| false);
    let stopping = use_signal(|| None::<StopTarget>);
    let now = crate::components::desktop::sidebar::use_clock();
    let View {
        owner,
        current,
        agents,
        commands,
        previous,
        waiting,
        parent_title,
        parent_running,
    } = view;
    let count = agents.iter().filter(|agent| agent.entry.live).count();
    let names = agents
        .iter()
        .filter(|agent| count == 0 || agent.entry.live)
        .map(|agent| agent.entry.name.as_str())
        .chain(commands.iter().map(|job| job.command.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let label = live_label(count, commands.len(), waiting).unwrap_or_else(|| {
        agents
            .iter()
            .find(|agent| current == Some(agent.entry.chat_id))
            .map_or_else(|| "Agents".to_owned(), |agent| agent.entry.name.clone())
    });
    let working = count > 0 || !commands.is_empty();
    let command_stopping = use_signal(|| None::<String>);
    let all_commands = commands.clone();
    let ids: Vec<_> = agents.iter().map(|agent| agent.entry.chat_id).collect();
    let expanded = open() || armed();
    let live_ids: Vec<_> = agents
        .iter()
        .filter(|agent| agent.entry.live)
        .map(|agent| agent.entry.run_id.clone())
        .collect();
    let id = if phone {
        "phone-agent-switch-toggle"
    } else {
        "agent-switch-toggle"
    };
    let mut close = move || {
        open.set(false);
        armed.set(false);
    };
    let mut dismiss = close;
    let mut pick_row = close;
    let mut parent_close = close;
    let mut history_close = close;
    let mut pick_command = close;
    crate::features::back::use_back_handler(move || {
        if !expanded {
            return false;
        }
        dismiss();
        focus::request(id);
        true
    });
    rsx! {
        style { dangerous_inner_html: include_str!("subagent_bar.css") }
        style { dangerous_inner_html: ROW_STYLE }
        Div { class: if phone { "agent-switch agent-switch-phone" } else { "agent-switch agent-switch-desktop" },
            "data-expanded": expanded.to_string(),
            onkeydown: move |event: KeyboardEvent| {
                if !expanded || event.is_composing() || !event.modifiers().is_empty() { return; }
                match event.key() {
                    KeyEvent::Escape => { close(); focus::request(id); }
                    KeyEvent::Character(value) => {
                        let Some(Pick::Number(index)) = pick(KeyEvent::Character(value)) else { return; };
                        if let Some(chat) = ids.get(index) { close(); switch(app, owner, Some(*chat)); }
                    }
                    _ => return,
                }
                event.stop_propagation();
                event.prevent_default();
            },
            div { class: "agent-switch-head",
                Button { id, class: "agent-switch-toggle", r#type: "button",
                    aria_expanded: expanded, aria_controls: "agent-switch-list",
                    onclick: move |_| { armed.set(false); open.set(!expanded); },
                    AgentLead { working, unread: agents.iter().any(|agent| agent.unread) }
                    span { class: "agent-switch-label", "{label}" }
                    if !names.is_empty() { span { class: "agent-switch-names", "{names}" } }
                    span { class: "agent-switch-chevron", aria_hidden: "true" }
                    if !phone {
                        span { class: if armed() { "agent-switch-keys armed" } else { "agent-switch-keys" },
                            kbd { "Ctrl X" }
                        }
                    }
                }
                if waiting && working && current.is_none() {
                    Button { class: "agent-switch-ghost", r#type: "button", title: "Stop all",
                        disabled: stopping().is_some() || command_stopping().is_some(),
                        onclick: move |_| {
                            stop_workers(app, owner, StopTarget::Waiting, live_ids.clone(), stopping);
                            crate::features::work::jobs::stop(app, all_commands.clone(), command_stopping);
                        },
                        if stopping() == Some(StopTarget::Waiting) || command_stopping().is_some_and(|id| id.is_empty()) { AgentLead { working: true } }
                        else { "Stop" }
                    }
                }
            }
            if expanded {
                Div { id: "agent-switch-list", class: "agent-switch-list agent-rows", role: "group", aria_label: "Switch chat",
                    "data-focus-region": "true", "data-focus-stack": "true",
                    if current.is_some() {
                        Button { class: "agent-switch-row agent-parent", r#type: "button",
                            onclick: move |_| { parent_close(); switch(app, owner, None); },
                            span { class: "agent-lead", aria_hidden: "true",
                                svg { width: "14", height: "14", view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                                    path { d: "M9 14 4 9l5-5M4 9h10a6 6 0 0 1 6 6v5" }
                                }
                            }
                            span { class: "agent-switch-role", "{parent_title}" }
                            span { class: "agent-when", if waiting { "Waiting" } else if parent_running { "Working" } else { "" } }
                        }
                    }
                    for agent in agents {
                        WorkerChoice { key: "{agent.entry.run_id}", app, owner, current, agent, now: now(),
                            stopping, on_pick: move |id: i64| { pick_row(); switch(app, owner, Some(id)); }
                        }
                    }
                    for job in commands {
                        CommandChoice { key: "{job.id}", app, job, now: now(), stopping: command_stopping,
                            on_pick: move |job: BackgroundJob| {
                                pick_command();
                                if current.is_some() { switch(app, owner, None); }
                                crate::features::workspace::open_command(app, owner, job);
                            }
                        }
                    }
                    if previous > 0 {
                        Button { class: "agent-switch-row agent-previous", r#type: "button",
                            onclick: move |_| {
                                history_close();
                                if current.is_some() { switch(app, owner, None); }
                                crate::features::workspace::open_subagents(app, owner);
                            },
                            span { class: "agent-previous-role", "Previous" }
                            span { class: "agent-previous-count", "{previous}"
                                svg { width: "13", height: "13", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "1.8", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true", path { d: "m9 18 6-6-6-6" } }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn WorkerChoice(
    app: Signal<AppState>,
    owner: usize,
    current: Option<i64>,
    agent: Agent,
    now: i64,
    stopping: Signal<Option<StopTarget>>,
    on_pick: EventHandler<i64>,
) -> Element {
    let Agent {
        entry,
        unread,
        started,
        ended,
    } = agent;
    let BarAgent {
        run_id,
        chat_id,
        name,
        task,
        live,
    } = entry;
    let target = StopTarget::Worker(run_id.clone());
    rsx! {
        AgentRow { name, task, when: short_time(started, ended.filter(|_| !live), now), working: live, unread,
            here: current == Some(chat_id),
            stopping: stopping().is_some(),
            spinning: stopping().as_ref() == Some(&target),
            on_pick: move |_| on_pick.call(chat_id),
            on_stop: move |_| stop_workers(app, owner, StopTarget::Worker(run_id.clone()), vec![run_id.clone()], stopping),
        }
    }
}

/// A background command's row beside the agent rows: the mark, the command in
/// mono, the time, and a stop on hover. It opens the command's output.
#[component]
fn CommandChoice(
    app: Signal<AppState>,
    job: BackgroundJob,
    now: i64,
    stopping: Signal<Option<String>>,
    on_pick: EventHandler<BackgroundJob>,
) -> Element {
    let when = short_time(Some(job.started_at), None, now);
    let busy = stopping().is_some();
    let spinning = stopping().as_deref() == Some(job.id.as_str());
    let picked = job.clone();
    let stopped = job.clone();
    rsx! {
        Div { class: "agent-choice agent-command", "data-working": "true", "data-current": "false",
            Button { class: "agent-switch-row", r#type: "button", title: "{job.command}",
                onclick: move |_| on_pick.call(picked.clone()),
                AgentLead { working: true }
                code { class: "agent-cmd", "{job.command}" }
                span { class: "agent-when", "{when}" }
            }
            Button { class: "agent-stop", r#type: "button", title: "Stop", aria_label: "Stop {job.command}",
                disabled: busy,
                onclick: move |_| crate::features::work::jobs::stop(app, vec![stopped.clone()], stopping),
                if spinning { AgentLead { working: true } }
                else { span { class: "agent-stop-square", aria_hidden: "true" } }
            }
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) enum StopTarget {
    Waiting,
    Worker(String),
}

pub(crate) fn stop_workers(
    app: Signal<AppState>,
    owner: usize,
    target: StopTarget,
    ids: Vec<String>,
    mut stopping: Signal<Option<StopTarget>>,
) {
    if ids.is_empty() || stopping.peek().is_some() || self::owner(&app.peek()).0 != owner {
        return;
    }
    let source = run_view::capture(app);
    stopping.set(Some(target.clone()));
    spawn(async move {
        let failed = if source.revalidate().await.is_ok() {
            let mut failed = false;
            for id in ids {
                if !source.current() || self::owner(&app.peek()).0 != owner {
                    break;
                }
                let Ok(endpoint) = source.owner_endpoint() else {
                    failed = true;
                    break;
                };
                failed |= endpoint.cancel_run(&id).await.is_err();
            }
            failed
        } else {
            true
        };
        if stopping
            .try_peek()
            .is_ok_and(|value| value.as_ref() == Some(&target))
        {
            stopping.set(None);
            if failed && source.current() {
                crate::features::notice::show(app, "Couldn't stop the agent.");
            }
        }
    });
}

#[cfg(test)]
#[test]
fn the_bar_counts_agents_and_commands_like_the_mock() {
    assert_eq!(live_label(0, 0, false), None);
    assert_eq!(live_label(1, 0, false).as_deref(), Some("1 agent working"));
    assert_eq!(
        live_label(2, 0, true).as_deref(),
        Some("Waiting on 2 agents")
    );
    assert_eq!(
        live_label(1, 2, false).as_deref(),
        Some("1 agent and 2 commands running")
    );
    assert_eq!(
        live_label(0, 1, true).as_deref(),
        Some("Waiting on 1 command")
    );
}

#[cfg(test)]
#[test]
fn composer_commands_distinguish_switches_from_typing() {
    assert!(matches!(
        pick(KeyEvent::ArrowDown),
        Some(Pick::Move(AgentMove::Next))
    ));
    assert!(matches!(
        pick(KeyEvent::ArrowUp),
        Some(Pick::Move(AgentMove::Main))
    ));
    assert!(matches!(
        pick(KeyEvent::Character("9".into())),
        Some(Pick::Number(8))
    ));
    assert!(pick(KeyEvent::Character("x".into())).is_none());
}
