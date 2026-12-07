//! The phone's dashboard, after the crisp mock's PhoneDashboard: the wide
//! page's Needs you rows, upkeep, the day on a timeline you swipe and pinch,
//! what runs now and what got done. It reads the wide dashboard's data
//! (`use_board`), so the list and its count follow the machine's event stream
//! and nothing polls.
use crate::{
    features::{
        attention::requests::{Request, Upkeep},
        workspace::dashboard::{
            self as wide, face, rows, stop_run, today, use_board, use_listed, use_phone_rows,
            Board, Glyph, Groups, Snapshot,
        },
    },
    models::AppState,
    primitives::controls::{Button, Div},
};
use dioxus::prelude::*;
use kanto_contracts::runs::{history::RunRecord, RunLifecycleState};

mod timeline;
mod usage;

/// Needs you rows shown before the rest fold behind "Show all".
const FOLD: usize = 3;
/// What the dashboard's parts share.
#[derive(Clone, Copy)]
struct Ctx {
    app: Signal<AppState>,
    board: Board,
    on_load_chat: Callback<usize, bool>,
    on_close: EventHandler<()>,
    dashboard_open: Signal<bool>,
    /// One line under the title row, such as why a chat did not open.
    notice: Signal<Option<String>>,
    scheduled: Signal<bool>,
}

impl Ctx {
    fn open_chat(mut self, chat_id: Option<i64>) -> bool {
        let Some(chat) = chat_id
            .and_then(|id| usize::try_from(id).ok())
            .filter(|id| *id > 0)
        else {
            return false;
        };
        if crate::features::work::workers::navigation_blocked(&self.app.peek()) {
            self.notice.set(Some(
                "Send or clear your draft before opening another chat.".into(),
            ));
            return false;
        }
        if !self.on_load_chat.call(chat) {
            self.notice.set(Some(
                self.app
                    .peek()
                    .chat
                    .submission_notice
                    .clone()
                    .unwrap_or_else(|| crate::features::conversations::OPEN_FAILURE.into()),
            ));
            return false;
        }
        self.on_close.call(());
        true
    }
    fn open_scheduled(mut self) {
        self.scheduled.set(true);
    }
    fn settings(self, section: &'static str) {
        dioxus::router::navigator().push(crate::routes::AppRoute::SettingsSection {
            section: section.into(),
        });
        self.on_close.call(());
    }
}

#[component]
pub(super) fn Dashboard(
    app: Signal<AppState>,
    on_close: EventHandler<()>,
    on_load_chat: Callback<usize, bool>,
    dashboard_open: Signal<bool>,
) -> Element {
    let board = use_board(app, true);
    let mut notice = use_signal(|| None::<String>);
    let mut scheduled = use_signal(|| false);
    // The wide rows open chats, settings and bots through this, then close the dashboard.
    let load = use_callback(move |chat: usize| {
        if on_load_chat.call(chat) {
            on_close.call(());
        } else {
            let message = app
                .peek()
                .chat
                .submission_notice
                .clone()
                .unwrap_or_else(|| crate::features::conversations::OPEN_FAILURE.into());
            notice.set(Some(message));
        }
    });
    let on_scheduled = use_callback(move |_: ()| scheduled.set(true));
    let hold = use_phone_rows(
        app,
        board.live,
        notice,
        load,
        wide::Phone {
            on_close,
            on_scheduled,
        },
    );
    use_context_provider(|| Ctx {
        app,
        board,
        on_load_chat,
        on_close,
        dashboard_open,
        notice,
        scheduled,
    });
    crate::features::back::use_back_handler(move || {
        if scheduled() {
            return false;
        }
        on_close.call(());
        true
    });
    let usage = crate::features::workspace::dashboard::usage::use_usage(board);
    let snapshot = board.snapshot();
    let count = snapshot.count;
    let needs = use_listed(hold, snapshot.requests.clone());
    rsx! {
        style { {wide::STYLE} }
        style { dangerous_inner_html: include_str!("dashboard.css") }
        style { dangerous_inner_html: crate::components::shared::avatar::STYLE }
        Div { class: "pd", role: "dialog", aria_modal: "true", aria_label: "Dashboard", tabindex: "-1", autofocus: true,
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape && !event.is_composing() && event.default_action_enabled() {
                event.prevent_default(); event.stop_propagation(); on_close.call(());
            },
            header { class: "pd-bar",
                Button { r#type: "button", class: "pd-icon", aria_label: "Back from dashboard", onclick: move |_| on_close.call(()),
                    Glyph { name: "back", size: 18 } }
                h1 { "Dashboard" }
                if let Some(count) = count { span { class: "pd-count", if count == 1 { "1 needs you" } else { "{count} need you" } } }
            }
            Page { snapshot, needs, usage }
        }
        // Fix on a blocked schedule opens Scheduled over the dashboard.
        if scheduled() { Scheduled { app, on_close: move |_| scheduled.set(false) } }
    }
}

/// The scrolling page under the title row.
#[component]
fn Page(
    snapshot: Snapshot,
    needs: Option<Vec<Request>>,
    usage: crate::features::workspace::dashboard::usage::Usage,
) -> Element {
    let ctx = use_context::<Ctx>();
    let board = ctx.board;
    let Snapshot {
        now,
        upkeep,
        groups,
        ghosts,
        all_runs,
        running,
        today_view,
        day_name,
        finished,
        stopped,
        summary,
        loaded,
        running_loaded: _,
        history_failed,
        partial,
        none,
        machine,
        ..
    } = snapshot;
    rsx! {
        Div { class: "pd-scroll",
            if let Some(message) = (ctx.notice)() { p { class: "pd-notice", role: "status", "{message}" } }
            if let Some(list) = needs.filter(|list| !list.is_empty()) {
                section { class: "pd-needs", aria_label: "Needs you",
                    h2 { class: "pd-title", "Needs you" span { "{list.len()}" } }
                    rows::NeedsList { rows: list, now, limit: FOLD }
                }
            }
            if !upkeep.is_empty() { UpkeepCard { items: upkeep } }
            usage::PhoneUsage { usage, now }
            section { class: "pd-today", aria_label: "{day_name}",
                Div { class: "pd-dayrow",
                    span { class: "pd-days", role: "group", aria_label: "Day",
                        Button { r#type: "button", class: "pd-icon", aria_label: "Earlier day",
                            disabled: !(board.can_back)(), onclick: move |_| board.step(-1), Glyph { name: "right", size: 16 } }
                        h2 { class: "pd-title", "{day_name}" }
                        Button { r#type: "button", class: "pd-icon", aria_label: "Later day",
                            disabled: today_view, onclick: move |_| board.step(1), Glyph { name: "right", size: 16 } }
                    }
                    if !(board.following)() {
                        Button { r#type: "button", class: "pd-now", onclick: move |_| board.go_now(), i {} "Now" }
                    }
                }
                if !summary.is_empty() { p { class: "pd-summary", "{summary}" } }
                if history_failed {
                    Button { r#type: "button", class: "pd-btn",
                        onclick: move |_| board.retry_history(), "Retry history" }
                }
                if partial {
                    p { class: "pd-none", "Showing part of this day's history." }
                }
                timeline::PhoneTimeline { view: board.view, runs: all_runs, ghosts, machine, groups: groups.clone(), loaded }
            }
            if today_view && !running.is_empty() {
                Running { runs: running, groups: groups.clone() }
            }
            if !finished.is_empty() {
                section { class: "pd-done", aria_label: "Done",
                    h2 { class: "pd-title", "Done" if !today_view { " · {day_name}" } span { "{finished.len() - stopped}" } }
                    Done { runs: finished, groups }
                }
            } else if loaded && !today_view {
                p { class: "pd-none", "{none}" }
            }
        }
    }
}

/// Keys and saved resets to look after; each row opens the page that fixes it.
#[component]
fn UpkeepCard(items: Vec<Upkeep>) -> Element {
    let ctx = use_context::<Ctx>();
    rsx! {
        section { class: "pd-upkeep-list", aria_label: "Upkeep",
            h2 { class: "pd-title", "Upkeep" }
            Div { class: "pd-card",
                for item in items {
                    Button { key: "{item.id}", r#type: "button", class: "pd-row pd-upkeep",
                        onclick: move |_| ctx.settings(item.section),
                        span { class: "pd-lead", aria_hidden: "true", Glyph { name: item.icon, size: 18 } }
                        span { class: "pd-main", strong { "{item.name}" } small { "{item.text}" } }
                        span { class: "pd-end", span { class: "sk-btn pd-act", aria_hidden: "true", "{item.action}" } }
                    }
                }
            }
        }
    }
}

/// What runs now, today only: the elapsed time ticks each second; Stop asks it to end.
#[component]
fn Running(runs: Vec<RunRecord>, groups: Groups) -> Element {
    let ctx = use_context::<Ctx>();
    let mut now = use_signal(crate::platform::clock::now_seconds);
    use_future(move || async move {
        loop {
            futures_timer::Delay::new(std::time::Duration::from_secs(1)).await;
            now.set(crate::platform::clock::now_seconds());
        }
    });
    let mut stopping = use_signal(|| None::<String>);
    let state = ctx.app.read();
    let rows: Vec<_> = runs
        .iter()
        .map(|run| {
            let agent = run
                .agent_id
                .as_deref()
                .map(|id| state.agent_name(id))
                .unwrap_or_default();
            (run.clone(), today::run_meta(run, &agent, now()))
        })
        .collect();
    drop(state);
    let count = rows.len();
    rsx! {
        section { class: "pd-running", aria_label: "Running",
            h2 { class: "pd-title", "Running" span { "{count}" } }
            for (run, meta) in rows {
                Div { key: "{run.run_id}", class: "pd-run",
                    {face(&run, &groups, 20, true)}
                    Button { r#type: "button", class: "pd-run-main", "data-kind": today::kind(run.kind),
                        onclick: { let chat = run.chat_id; move |_| { ctx.open_chat(Some(chat)); } },
                        strong { "{run.title}" }
                        if let Some(step) = today::run_step(&run) { span { "{step}" } }
                        small { "{meta}" }
                    }
                    Button { r#type: "button", class: "pd-btn", aria_label: "Stop {run.title}",
                        disabled: stopping().is_some() || run.status == RunLifecycleState::Cancelling,
                        onclick: {
                            let id = run.run_id.clone();
                            move |_| {
                                if stopping.peek().is_some() { return; }
                                stopping.set(Some(id.clone()));
                                let source = crate::features::run_view::capture(ctx.app);
                                let id = id.clone();
                                spawn(async move {
                                    stop_run(source, ctx.board.reload, id).await;
                                    stopping.set(None);
                                });
                            }
                        },
                        "Stop" }
                }
            }
        }
    }
}

/// What settled on the day in view, grouped by project, latest first.
#[component]
fn Done(runs: Vec<RunRecord>, groups: Groups) -> Element {
    let ctx = use_context::<Ctx>();
    let state = ctx.app.read();
    let cards = today::groups(
        &runs,
        |id| {
            let id: usize = id.parse().ok()?;
            state
                .projects
                .items
                .iter()
                .find(|project| project.id == id)
                .map(|project| project.title.clone())
        },
        |id| state.bots.by_id(id).map(|bot| bot.name.clone()),
    );
    drop(state);
    rsx! {
        for group in cards {
            h3 { key: "{group.key()}", class: "pd-band", "{group.name} ({today::group_counts(&group)})" }
            for run in group.rows.clone() {
                Div { key: "{run.run_id}", class: "pd-done-host",
                    Button { r#type: "button", class: if today::stopped(&run) { "pd-done-row stopped" } else { "pd-done-row" },
                        "data-kind": today::kind(run.kind),
                        onclick: { let chat = run.chat_id; move |_| { ctx.open_chat(Some(chat)); } },
                        time { {today::local_clock(run.settled_at.unwrap_or(run.created_at))} }
                        {face(&run, &groups, 18, false)}
                        span { strong { "{run.title}" } small { {today::report(&run)} } }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn Scheduled(app: Signal<AppState>, on_close: EventHandler<()>) -> Element {
    crate::features::back::use_back_handler(move || {
        on_close.call(());
        true
    });
    rsx! {
        style { dangerous_inner_html: include_str!("dashboard.css") }
        Div { class: "pd pd-scheduled", role: "dialog", aria_modal: "true", aria_label: "Scheduled", tabindex: "-1", autofocus: true,
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape && !event.is_composing() && event.default_action_enabled() {
                event.prevent_default(); event.stop_propagation(); on_close.call(());
            },
            crate::features::schedules::SchedulesSettingsPanel { app, phone_back: on_close }
        }
    }
}

#[cfg(test)]
mod tests;
