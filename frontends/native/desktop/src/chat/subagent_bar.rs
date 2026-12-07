//! Switch between the main conversation and its workers without opening a new tab.

use super::ChatView;
use crate::{
    icons, net,
    session::Session,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, AnyElement, Bounds, ClickEvent, Context, FocusHandle, KeyDownEvent,
    MouseButton, Pixels, Task, Window,
};
use kanto_client::connection::{ClientError, RuntimeConnection};
use kanto_contracts::{
    conversations::sessions::StoredChatSummary,
    runs::{
        workers::{Worker, WorkerTree},
        RunLifecycleState,
    },
    tools::project::BackgroundJob,
};
use kanto_frontend_shared::presentation::subagent_bar::{next_agent, AgentMove, BarAgent};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

pub(super) struct SubagentBar {
    pub(super) owner: Option<i64>,
    pub(super) workers: WorkerTree,
    agents: Vec<BarAgent>,
    summaries: HashMap<i64, StoredChatSummary>,
    hovered: Option<i64>,
    stopping: HashSet<String>,
    parent_waiting: Cell<bool>,
    viewing: Option<BarAgent>,
    read: Option<Task<()>>,
    /// The owner chat's running background commands, newest first. The chat waits on them like
    /// on its agents.
    commands: Vec<BackgroundJob>,
    commands_read: Option<Task<()>>,
    hovered_command: Option<String>,
    /// The command being stopped, or empty while all of them stop.
    command_stopping: Option<String>,
    loaded: bool,
    pending: bool,
    open: bool,
    armed: bool,
    focus_when_armed: Cell<bool>,
    toggle: FocusHandle,
    toggle_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl SubagentBar {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            owner: None,
            workers: WorkerTree::default(),
            agents: Vec::new(),
            summaries: HashMap::new(),
            hovered: None,
            stopping: HashSet::new(),
            parent_waiting: Cell::new(false),
            viewing: None,
            read: None,
            commands: Vec::new(),
            commands_read: None,
            hovered_command: None,
            command_stopping: None,
            loaded: false,
            pending: false,
            open: false,
            armed: false,
            focus_when_armed: Cell::new(false),
            toggle: cx.focus_handle(),
            toggle_bounds: Rc::default(),
        }
    }

    fn set_owner(&mut self, owner: i64, session: &Session, cx: &mut Context<Self>) {
        if self.owner != Some(owner) {
            self.read = None;
            self.pending = false;
            self.loaded = false;
            self.owner = Some(owner);
            self.workers = WorkerTree::default();
            self.agents.clear();
            self.summaries.clear();
            self.hovered = None;
            self.stopping.clear();
            self.parent_waiting.set(false);
            self.viewing = None;
            self.open = false;
            self.armed = false;
            self.commands.clear();
            self.hovered_command = None;
            self.command_stopping = None;
            self.refresh(owner, session, cx);
            self.poll_commands(owner, session, cx);
        }
    }

    /// Reads the owner chat's background commands every two seconds while it is open.
    fn poll_commands(&mut self, owner: i64, session: &Session, cx: &mut Context<Self>) {
        let connection = session.connection.clone();
        self.commands_read = Some(cx.spawn(async move |this, cx| loop {
            let connection = connection.clone();
            let Ok(read) = this.update(cx, |_, cx| {
                net::spawn(
                    cx,
                    async move { connection.background_jobs(owner, None).await },
                )
            }) else {
                return;
            };
            let result = read.await;
            let Ok(more) = this.update(cx, |bar, cx| {
                if bar.owner != Some(owner) {
                    return false;
                }
                match result {
                    Ok(jobs) => bar.set_commands(jobs, cx),
                    Err(ClientError::Unauthorized | ClientError::Forbidden) => {
                        bar.set_commands(Vec::new(), cx)
                    }
                    // A runtime without background commands has none to show.
                    Err(ClientError::Incompatible) => {
                        bar.set_commands(Vec::new(), cx);
                        return false;
                    }
                    // A dropped read keeps the last list; the next read replaces it.
                    Err(_) => {}
                }
                true
            }) else {
                return;
            };
            if !more {
                return;
            }
            cx.background_executor().timer(Duration::from_secs(2)).await;
        }));
    }

    fn set_commands(&mut self, jobs: Vec<BackgroundJob>, cx: &mut Context<Self>) {
        let mut running: Vec<_> = jobs
            .into_iter()
            .filter(|job| job.status == "running")
            .collect();
        running.sort_by_key(|job| std::cmp::Reverse(job.started_at));
        if running == self.commands {
            return;
        }
        self.commands = running;
        if !self.visible() {
            self.open = false;
            self.armed = false;
        }
        cx.notify();
    }

    fn refresh(&mut self, owner: i64, session: &Session, cx: &mut Context<Self>) {
        if self.owner != Some(owner) {
            return;
        }
        if self.read.is_some() {
            self.pending = true;
            return;
        }
        let connection = session.connection.clone();
        self.read = Some(cx.spawn(async move |this, cx| {
            let mut delay = Duration::from_secs(1);
            loop {
                let connection = connection.clone();
                let Ok(read) = this.update(cx, |_, cx| {
                    net::spawn(cx, async move {
                        let tree = connection.workers(owner).await?;
                        let ids: HashSet<_> = tree
                            .workers
                            .iter()
                            .filter(|worker| worker.depth == 1)
                            .map(|worker| worker.chat_id)
                            .chain([owner])
                            .collect();
                        let ids: Vec<_> = ids.into_iter().collect();
                        let mut summaries = Vec::new();
                        for ids in ids.chunks(100) {
                            if let Ok(rows) = connection.chat_summaries(ids).await {
                                summaries.extend(rows);
                            }
                        }
                        Ok::<_, kanto_client::connection::ClientError>((tree, summaries))
                    })
                }) else {
                    return;
                };
                let result = read.await;
                let Ok(retry) = this.update(cx, |bar, cx| {
                    if bar.owner != Some(owner) {
                        return None;
                    }
                    match result {
                        Ok((tree, summaries)) => {
                            bar.loaded = true;
                            bar.summaries
                                .extend(summaries.into_iter().map(|chat| (chat.id, chat)));
                            bar.update_workers(tree, cx);
                        }
                        Err(error) if !bar.loaded && !error.definitely_rejected() => {
                            return Some(delay);
                        }
                        Err(_) => {}
                    }
                    if std::mem::take(&mut bar.pending) {
                        Some(Duration::ZERO)
                    } else {
                        bar.read = None;
                        None
                    }
                }) else {
                    return;
                };
                let Some(wait) = retry else { return };
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                    delay = (delay * 2).min(Duration::from_secs(30));
                } else {
                    delay = Duration::from_secs(1);
                }
            }
        }));
    }

    fn update_workers(&mut self, tree: WorkerTree, cx: &mut Context<Self>) {
        let mut seen = HashSet::new();
        self.agents = tree
            .workers
            .iter()
            .rev()
            .filter(|worker| worker.depth == 1)
            .filter(|worker| seen.insert(worker.chat_id))
            .filter(|worker| worker.status.is_active() || self.unread(worker.chat_id))
            .map(bar_agent)
            .collect();
        self.stopping.retain(|id| {
            tree.workers
                .iter()
                .any(|worker| worker.run_id == *id && worker.status.is_active())
        });
        self.workers = tree;
        if let Some(viewing) = &mut self.viewing {
            if let Some(worker) = self
                .workers
                .workers
                .iter()
                .find(|worker| worker.chat_id == viewing.chat_id)
            {
                viewing.live = worker.status.is_active();
            }
        }
        if !self.visible() {
            self.open = false;
            self.armed = false;
        }
        cx.notify();
    }

    fn unread(&self, id: i64) -> bool {
        self.summaries.get(&id).is_some_and(|chat| {
            chat.seen_through
                .zip(chat.last_message_id)
                .is_some_and(|(seen, last)| last > seen)
        })
    }

    fn visible(&self) -> bool {
        self.viewing.is_some() || !self.agents.is_empty() || !self.commands.is_empty()
    }

    fn target(&self, key: &str) -> Option<Option<i64>> {
        let step = match key {
            "down" | "right" => AgentMove::Next,
            "left" => AgentMove::Previous,
            "up" => AgentMove::Main,
            key => {
                let index = key.parse::<usize>().ok()?.checked_sub(1)?;
                return (index < 9)
                    .then(|| self.agents.get(index).map(|agent| Some(agent.chat_id)))
                    .flatten();
            }
        };
        Some(next_agent(
            &self.agents,
            self.viewing.as_ref().map(|a| a.chat_id),
            step,
        ))
    }
}

/// The bar's line: "2 agents and 1 command running", "Waiting on 1 agent".
fn live_label(agents: usize, commands: usize, waiting: bool) -> Option<String> {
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

fn bar_agent(worker: &Worker) -> BarAgent {
    BarAgent {
        run_id: worker.run_id.clone(),
        chat_id: worker.chat_id,
        name: worker.name.clone(),
        task: worker
            .assignment
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        live: worker.status.is_active(),
    }
}

impl ChatView {
    pub(crate) fn enable_subagent_bar(&mut self, cx: &mut Context<Self>) {
        let bar = cx.new(SubagentBar::new);
        cx.observe(&bar, |chat, _, cx| {
            chat.composer.update(cx, |_, cx| cx.notify());
            cx.notify();
        })
        .detach();
        let chat = cx.entity().downgrade();
        self.composer.update(cx, |composer, _| {
            composer.set_subagent_renderer(Box::new(move |theme, join_border, window, cx| {
                chat.update(cx, |chat, cx| {
                    chat.render_subagent_bar(theme, join_border, window, cx)
                })
                .ok()
                .flatten()
            }));
        });
        self.subagent_bar = Some(bar);
    }

    pub(crate) fn workers_changed(&mut self, owner: i64, cx: &mut Context<Self>) {
        if let Some(bar) = &self.subagent_bar {
            bar.update(cx, |bar, cx| bar.refresh(owner, &self.session, cx));
        }
    }

    pub(crate) fn refresh_subagent_bar(&mut self, cx: &mut Context<Self>) {
        if let Some(bar) = &self.subagent_bar {
            bar.update(cx, |bar, cx| {
                if let Some(owner) = bar.owner {
                    bar.read = None;
                    bar.pending = false;
                    bar.refresh(owner, &self.session, cx);
                }
            });
        }
    }

    pub(super) fn open_subagent_owner(&self, chat: i64, cx: &mut Context<Self>) {
        let Some(bar) = &self.subagent_bar else {
            return;
        };
        let owner = bar.read(cx).owner;
        if owner.and_then(|owner| self.viewing.get(&owner)).copied() != Some(chat) {
            bar.update(cx, |bar, cx| bar.set_owner(chat, &self.session, cx));
        }
    }

    pub(super) fn bar_workers<'a>(&self, cx: &'a gpui::App) -> &'a [Worker] {
        self.subagent_bar
            .as_ref()
            .map_or(&[], |bar| bar.read(cx).workers.workers.as_slice())
    }

    pub(super) fn move_subagent(
        &mut self,
        step: AgentMove,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.subagent_bar.as_ref().and_then(|bar| {
            let bar = bar.read(cx);
            next_agent(&bar.agents, bar.viewing.as_ref().map(|a| a.chat_id), step)
        });
        self.switch_subagent(target, window, cx);
    }

    fn switch_subagent(
        &mut self,
        target: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bar) = self.subagent_bar.clone() else {
            return;
        };
        let Some(owner) = bar.read(cx).owner else {
            return;
        };
        let next = bar.update(cx, |bar, cx| {
            let selected =
                target.and_then(|id| bar.agents.iter().find(|a| a.chat_id == id).cloned());
            bar.open = false;
            bar.armed = false;
            bar.hovered = None;
            bar.viewing = selected;
            cx.notify();
            bar.viewing.as_ref().map(|agent| agent.chat_id)
        });
        if let Some(id) = next {
            self.viewing.insert(owner, id);
        } else {
            self.viewing.remove(&owner);
        }
        self.open(next.unwrap_or(owner), cx);
        if next.is_none() {
            bar.update(cx, |bar, cx| bar.refresh(owner, &self.session, cx));
        }
        self.focus_composer(window, cx);
    }

    pub(super) fn arm_subagents(&self, cx: &mut Context<Self>) {
        if let Some(bar) = &self.subagent_bar {
            bar.update(cx, |bar, cx| {
                if bar.visible() && !bar.armed {
                    bar.armed = true;
                    bar.focus_when_armed.set(true);
                    cx.notify();
                }
            });
        }
    }

    pub(super) fn subagent_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(bar) = self.subagent_bar.clone() else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if key == "escape" && bar.read(cx).open {
            bar.update(cx, |bar, cx| {
                bar.open = false;
                window.focus(&bar.toggle);
                cx.notify();
            });
            return true;
        }
        let picker_focused = bar.read(cx).open && bar.read(cx).toggle.is_focused(window);
        if bar.read(cx).armed || picker_focused {
            let target = (!mods.control && !mods.alt && !mods.platform && !mods.shift)
                .then(|| bar.read(cx).target(key))
                .flatten();
            if let Some(target) = target {
                if !event.is_held {
                    self.switch_subagent(target, window, cx);
                }
                return true;
            }
            if bar.read(cx).armed {
                bar.update(cx, |bar, cx| {
                    bar.armed = false;
                    cx.notify();
                });
                if bar.read(cx).toggle.is_focused(window) {
                    self.focus_composer(window, cx);
                }
                return key == "escape";
            }
        }
        false
    }

    fn stop_worker(&mut self, run_id: String, cx: &mut Context<Self>) {
        let Some(bar) = self.subagent_bar.clone() else {
            return;
        };
        if !bar.update(cx, |bar, cx| {
            let pending = bar.stopping.insert(run_id.clone());
            cx.notify();
            pending
        }) {
            return;
        }
        let connection = self.session.connection.clone();
        let cancel = run_id.clone();
        let request = net::spawn(cx, async move { connection.cancel_run(&cancel).await });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                bar.update(cx, |bar, cx| {
                    if result.is_err() {
                        bar.stopping.remove(&run_id);
                    }
                    if let Some(owner) = bar.owner {
                        bar.refresh(owner, &this.session, cx);
                    }
                    cx.notify();
                });
                if result.is_err() {
                    crate::toast::show("Couldn't stop the agent.", cx);
                }
            });
        })
        .detach();
    }

    /// Stops commands one after another. A failure is one quiet notice.
    fn stop_commands(&mut self, jobs: Vec<BackgroundJob>, cx: &mut Context<Self>) {
        let Some(bar) = self.subagent_bar.clone() else {
            return;
        };
        if jobs.is_empty() || bar.read(cx).command_stopping.is_some() {
            return;
        }
        let target = match jobs.as_slice() {
            [job] => job.id.clone(),
            _ => String::new(),
        };
        bar.update(cx, |bar, cx| {
            bar.command_stopping = Some(target);
            cx.notify();
        });
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            let mut failed = false;
            for job in jobs {
                failed |= connection
                    .stop_background_job(job.chat_id, &job.id)
                    .await
                    .is_err();
            }
            failed
        });
        cx.spawn(async move |this, cx| {
            let failed = request.await;
            let _ = this.update(cx, |_, cx| {
                bar.update(cx, |bar, cx| {
                    bar.command_stopping = None;
                    cx.notify();
                });
                if failed {
                    crate::toast::show(super::command_output::STOP_FAILED, cx);
                }
            });
        })
        .detach();
    }

    /// A command row opens its output as a Terminal tab in the panel, beside the main chat.
    fn open_command(&mut self, job: BackgroundJob, window: &mut Window, cx: &mut Context<Self>) {
        let viewing = self.subagent_bar.as_ref().is_some_and(|bar| {
            bar.update(cx, |bar, cx| {
                bar.open = false;
                cx.notify();
                bar.viewing.is_some()
            })
        });
        if viewing {
            self.switch_subagent(None, window, cx);
        }
        if !self.sidebar_open {
            self.toggle_sidebar(cx);
        }
        if let Some(side) = &self.sidebar {
            side.update(cx, |side, cx| side.open_command(job, cx));
        }
    }

    fn open_previous_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_subagent(None, window, cx);
        if !self.sidebar_open {
            self.toggle_sidebar(cx);
        }
        if let Some(side) = &self.sidebar {
            side.update(cx, |side, cx| side.open_subagents(cx));
        }
    }

    fn render_subagent_bar(
        &self,
        theme: Theme,
        join_border: Option<gpui::Hsla>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, bool)> {
        let state = self.subagent_bar.as_ref()?.read(cx);
        if !state.visible() {
            return None;
        }
        if state.focus_when_armed.replace(false) && state.armed {
            window.focus(&state.toggle);
        }
        let viewing = state.viewing.clone();
        let open = state.open;
        let live = state.agents.iter().filter(|agent| agent.live).count();
        let parent = state
            .workers
            .workers
            .iter()
            .rev()
            .find(|worker| worker.depth == 0);
        let waiting = if viewing.is_none() {
            let waiting = self.running() && self.rows.iter().rev().take_while(|row| !matches!(row, super::rows::Row::User { .. }))
                .any(|row| matches!(row, super::rows::Row::Tool(tool)
                    if tool.name == "subagent_start" && tool.status.is_running()
                       && !kanto_frontend_shared::presentation::tool_views::spawned_agent(tool).background));
            state.parent_waiting.set(waiting);
            waiting
        } else {
            state.parent_waiting.get() && parent.is_some_and(|worker| worker.status.is_active())
        };
        let commands = state.commands.clone();
        let working = live > 0 || !commands.is_empty();
        // The chat waits on its commands while it is not running itself.
        let waiting = waiting || viewing.is_none() && !commands.is_empty() && !self.running();
        let label = if let Some(worker) = &viewing {
            format!("Talking to {}", worker.name)
        } else {
            live_label(live, commands.len(), waiting).unwrap_or_else(|| "Agent updates".into())
        };
        let names = state
            .agents
            .iter()
            .map(|agent| agent.name.as_str())
            .chain(commands.iter().map(|job| job.command.as_str()))
            .take(3)
            .collect::<Vec<_>>()
            .join(", ");
        let bounds = state.toggle_bounds.clone();
        let toggle = div()
            .id("subagent-switch")
            .track_focus(&state.toggle)
            .debug_selector(|| "subagent-switch".into())
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(30.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(7.))
            .hover(move |style| style.bg(theme.hover))
            .cursor_pointer()
            .child(
                gpui::canvas(move |rect, _, _| bounds.set(Some(rect)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(super::transcript::agent_slot(
                working,
                "agents-working",
                theme,
            ))
            .child(div().flex_none().text_color(theme.text).child(label))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.muted)
                    .child(names),
            )
            .child(icons::icon(icons::CHEVRON_DOWN, px(12.), theme.muted))
            .child(keycap(
                if state.armed {
                    "↓ next · ↑ parent"
                } else {
                    "Ctrl X"
                },
                theme,
            ))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                if let Some(bar) = &this.subagent_bar {
                    bar.update(cx, |bar, cx| {
                        bar.open = !bar.open;
                        bar.armed = false;
                        bar.hovered = None;
                        window.focus(&bar.toggle);
                        cx.notify();
                    });
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "space" | "enter") && !event.is_held {
                    cx.stop_propagation();
                    if let Some(bar) = &this.subagent_bar {
                        bar.update(cx, |bar, cx| {
                            bar.open = !bar.open;
                            bar.hovered = None;
                            cx.notify();
                        });
                    }
                }
            }));
        let stop_all = commands.clone();
        let header = div().flex().items_center().child(toggle).children(
            (waiting && viewing.is_none() && working).then(|| {
                div()
                    .id("subagent-wait-stop")
                    .h(px(24.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(5.))
                    .hover(move |style| style.bg(theme.hover))
                    .cursor_pointer()
                    .child("Stop")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if live > 0 {
                            this.stop(cx);
                        }
                        this.stop_commands(stop_all.clone(), cx);
                    }))
            }),
        );
        let attached = open && join_border.is_some();
        let panel = div()
            .when(!attached, |panel| panel.mb(px(6.)))
            .flex()
            .flex_col()
            .text_size(px(12.))
            .text_color(theme.secondary)
            .child(header);
        if !open {
            return Some((panel.into_any_element(), false));
        }
        let mut menu = div()
            .id("subagent-menu")
            .debug_selector(|| "subagent-menu".into())
            .flex()
            .flex_col()
            .px(px(4.))
            .pt(px(2.))
            .pb(px(8.))
            .border_t_1()
            .border_color(theme.line)
            .max_h(px(280.))
            .overflow_y_scroll();
        let current = viewing.as_ref().map(|worker| worker.chat_id);
        let make_row = |id: i64| {
            div()
                .id(("subagent-menu-row", id as usize))
                .h(px(32.))
                .flex_none()
                .px(px(7.))
                .gap(px(7.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .hover(move |style| style.bg(theme.hover))
                .cursor_pointer()
        };
        if viewing.is_some() {
            let title = state
                .owner
                .and_then(|id| state.summaries.get(&id))
                .map_or_else(
                    || "Parent chat".into(),
                    |chat| crate::sidebar::display_title(&chat.title),
                );
            menu = menu.child(
                make_row(0)
                    .child(div().w(px(16.)).flex_none())
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(div().text_color(theme.muted).child(if waiting {
                        "Waiting"
                    } else if parent.is_some_and(|worker| worker.status.is_active()) {
                        "Working"
                    } else {
                        ""
                    }))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.switch_subagent(None, window, cx)
                    })),
            );
        }
        let mut agents = state.agents.clone();
        if let Some(worker) =
            viewing.filter(|worker| !agents.iter().any(|agent| agent.chat_id == worker.chat_id))
        {
            agents.insert(0, worker);
        }
        for worker in &agents {
            let id = worker.chat_id;
            let run = state
                .workers
                .workers
                .iter()
                .find(|row| row.run_id == worker.run_id);
            let can_stop = worker.live
                && state.hovered == Some(id)
                && !state.stopping.contains(&worker.run_id)
                && run.is_some_and(|row| row.status != RunLifecycleState::Cancelling);
            let elapsed = run.and_then(|run| {
                super::sidebar::worker_elapsed(
                    run.started_at.or(run.created_at)?,
                    run.ended_at
                        .or_else(|| worker.live.then(super::sidebar::unix_seconds)),
                )
            });
            let unread = state.unread(id) && current != Some(id);
            let slot = if !worker.live && unread {
                div()
                    .w(px(16.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(div().size(px(6.)).rounded_full().bg(theme.accent))
            } else {
                super::transcript::agent_slot(worker.live, ("picker-worker", id as usize), theme)
            };
            let run_id = worker.run_id.clone();
            let stop = can_stop.then(|| {
                div()
                    .id(("subagent-stop", id as usize))
                    .size(px(22.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .hover(move |style| style.bg(theme.selected))
                    .child(div().size(px(9.)).rounded(px(1.)).bg(theme.secondary))
                    .tooltip(|_, cx| cx.new(|_| super::transcript::CopyTooltip("Stop")).into())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.stop_worker(run_id.clone(), cx);
                    }))
            });
            menu = menu.child(
                make_row(id)
                    .when(current == Some(id), |row| row.bg(theme.selected))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if let Some(bar) = &this.subagent_bar {
                            bar.update(cx, |bar, cx| {
                                if *hovered {
                                    bar.hovered = Some(id);
                                } else if bar.hovered == Some(id) {
                                    bar.hovered = None;
                                }
                                cx.notify();
                            });
                        }
                    }))
                    .child(slot)
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text)
                            .child(worker.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted)
                            .child(worker.task.clone()),
                    )
                    .children(stop)
                    .children(
                        elapsed
                            .filter(|_| !can_stop)
                            .map(|time| div().flex_none().text_color(theme.muted).child(time)),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.switch_subagent(Some(id), window, cx)
                    })),
            );
        }
        let now = super::sidebar::unix_seconds();
        for (index, job) in commands.into_iter().enumerate() {
            let hovered = state.hovered_command.as_deref() == Some(job.id.as_str());
            let stopping = state.command_stopping.as_deref();
            let spinning = stopping.is_some_and(|id| id.is_empty() || id == job.id);
            let can_stop = hovered && stopping.is_none();
            let elapsed = super::sidebar::worker_elapsed(job.started_at, Some(now));
            let hover_id = job.id.clone();
            let stopped = job.clone();
            let stop = can_stop.then(|| {
                div()
                    .id(("subagent-command-stop", index))
                    .size(px(22.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .hover(move |style| style.bg(theme.selected))
                    .child(div().size(px(9.)).rounded(px(1.)).bg(theme.secondary))
                    .tooltip(|_, cx| cx.new(|_| super::transcript::CopyTooltip("Stop")).into())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.stop_commands(vec![stopped.clone()], cx);
                    }))
            });
            menu = menu.child(
                div()
                    .id(("subagent-command-row", index))
                    .h(px(32.))
                    .flex_none()
                    .px(px(7.))
                    .gap(px(7.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .hover(move |style| style.bg(theme.hover))
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if let Some(bar) = &this.subagent_bar {
                            bar.update(cx, |bar, cx| {
                                if *hovered {
                                    bar.hovered_command = Some(hover_id.clone());
                                } else if bar.hovered_command.as_ref() == Some(&hover_id) {
                                    bar.hovered_command = None;
                                }
                                cx.notify();
                            });
                        }
                    }))
                    .child(super::transcript::agent_slot(
                        true,
                        ("picker-command", index),
                        theme,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(theme.mono)
                            .text_size(px(11.))
                            .text_color(theme.text)
                            .child(job.command.clone()),
                    )
                    .children(stop)
                    .children(
                        elapsed
                            .filter(|_| !can_stop && !spinning)
                            .map(|time| div().flex_none().text_color(theme.muted).child(time)),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.open_command(job.clone(), window, cx)
                    })),
            );
        }
        let previous = state
            .workers
            .workers
            .iter()
            .filter(|worker| {
                worker.depth == 1 && !worker.status.is_active() && !state.unread(worker.chat_id)
            })
            .map(|worker| worker.chat_id)
            .collect::<HashSet<_>>()
            .len();
        if previous > 0 {
            menu = menu.child(
                make_row(-1)
                    .text_color(theme.muted)
                    .child(div().w(px(16.)).flex_none())
                    .child(div().flex_1().child("Previous agents"))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(previous.to_string())
                            .child(icons::icon(icons::CHEVRON_RIGHT, px(12.), theme.muted)),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_previous_agents(window, cx)
                    })),
            );
        }
        let panel = panel
            .id("subagent-panel")
            .occlude()
            .rounded(px(12.))
            .border_1()
            .border_color(join_border.unwrap_or(theme.line_strong))
            .when(attached, |panel| {
                panel.border_b(px(0.)).rounded_bl(px(0.)).rounded_br(px(0.))
            })
            .bg(theme.content)
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                if let Some(bar) = &this.subagent_bar {
                    bar.update(cx, |bar, cx| {
                        if !bar
                            .toggle_bounds
                            .get()
                            .is_some_and(|bounds| bounds.contains(&event.position))
                        {
                            bar.open = false;
                            bar.hovered = None;
                            cx.notify();
                        }
                    });
                }
            }))
            .child(menu);
        Some((panel.into_any_element(), attached))
    }
}

fn keycap(label: impl Into<gpui::SharedString>, theme: Theme) -> gpui::Div {
    div()
        .flex_none()
        .rounded(px(4.))
        .px(px(4.))
        .h(px(17.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.hover)
        .text_size(px(10.))
        .line_height(px(15.))
        .text_color(theme.muted)
        .child(label.into())
}

#[gpui::test]
fn armed_keys_choose_the_same_chats_as_the_switcher(cx: &mut gpui::TestAppContext) {
    let bar = cx.new(SubagentBar::new);
    bar.update(cx, |bar, _| {
        bar.agents = vec![BarAgent {
            run_id: "run".into(),
            chat_id: 17,
            name: "Vega".into(),
            task: "Check".into(),
            live: true,
        }];
        assert_eq!(bar.target("down"), Some(Some(17)));
        assert_eq!(bar.target("1"), Some(Some(17)));
        assert_eq!(bar.target("up"), Some(None));
        assert_eq!(bar.target("x"), None);
        assert_eq!(bar.target("9"), None);
    });
}

#[gpui::test]
fn a_workers_change_for_another_chat_leaves_the_bar_alone(cx: &mut gpui::TestAppContext) {
    let bar = cx.new(SubagentBar::new);
    bar.update(cx, |bar, cx| {
        bar.owner = Some(7);
        let session = Session {
            machine: None,
            runtime_id: "test".into(),
            connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test-token")
                .unwrap()
                .into(),
        };
        bar.refresh(8, &session, cx);
        assert_eq!(bar.owner, Some(7));
        assert!(bar.read.is_none() && !bar.pending);
    });
}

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

#[gpui::test]
fn only_running_commands_show_newest_first(cx: &mut gpui::TestAppContext) {
    let job = |id: &str, status: &str, started_at: i64| BackgroundJob {
        id: id.into(),
        chat_id: 7,
        started_by_run_id: "run".into(),
        command: format!("pytest {id}"),
        cwd: "/work/lab".into(),
        notify: Default::default(),
        status: status.into(),
        exit_code: None,
        started_at,
        ended_at: None,
    };
    let bar = cx.new(SubagentBar::new);
    bar.update(cx, |bar, cx| {
        bar.owner = Some(7);
        assert!(!bar.visible());
        bar.set_commands(
            vec![
                job("old", "running", 1),
                job("done", "exited", 2),
                job("new", "running", 3),
            ],
            cx,
        );
        let ids: Vec<_> = bar.commands.iter().map(|job| job.id.as_str()).collect();
        assert_eq!(ids, ["new", "old"]);
        assert!(bar.visible(), "a running command shows the bar on its own");
        bar.set_commands(Vec::new(), cx);
        assert!(!bar.visible());
    });
}
