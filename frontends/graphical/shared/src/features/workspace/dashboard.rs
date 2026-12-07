//! The wide dashboard, the home screen: what needs you (answered in place),
//! upkeep when something is off, what runs now and what is scheduled, the day
//! as a timeline, and what got done. The list and its counts follow the
//! machine's event stream through the shared attention state; today's runs are
//! read again when a run changes, earlier days once each as the timeline
//! reaches them.
use crate::{
    features::attention::{
        needs::Names,
        requests::{self, Request, Upkeep},
        Live,
    },
    models::AppState,
    primitives::controls::{Button, Div, Section},
};
use dioxus::prelude::*;
use kanto_client::{
    connection::ClientError, connectors::ConnectorConnection, runs::RunHistoryConnection,
    schedules::SchedulesConnection,
};
use kanto_contracts::{
    attention::AttentionKind,
    runs::{
        history::{RunListRequest, RunOrigin, RunRecord, MAX_PAGE},
        RunLifecycleState,
    },
    schedules::ScheduleView,
};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use super::timeline::{day_extent, day_label, merged, Ghost, TimelineView};
use rows::{Fold, KitRow, MoreRow};

pub(crate) mod rows;
pub(crate) mod timeline;
pub(crate) mod today;
pub(crate) mod usage;

/// Both wide shells honor the device's saved launch view without replacing drafts.
pub(crate) fn use_startup(app: Signal<AppState>, active: bool, on_load_chat: EventHandler<usize>) {
    let startup =
        try_consume_context::<crate::features::settings::general_preferences::GeneralPreferences>();
    let mut started = use_signal(|| false);
    use_effect(use_reactive!(|active| {
        use crate::features::settings::general_preferences::OpenWith;
        if !active || started() {
            return;
        }
        let Some(startup) = startup else {
            return;
        };
        if !(startup.ready)() {
            return;
        }
        let state = app.read();
        if state.configuration.is_none() {
            return;
        }
        // Never replace a restored chat, unsent text, uploads or an open editor.
        let untouched = state.chat.selected_chat == 0
            && state.chat.input.is_empty()
            && state.chat.attachments.is_empty()
            && state.chat.attachment_uploads == 0
            && !state.chat.conversation_pending
            && !state.chat.loading_chat
            && state.projects.editor_tabs.selected.is_none();
        let recent = state.projects.chats.first().map(|chat| chat.id);
        drop(state);
        started.set(true);
        match startup.value.read().open_with {
            OpenWith::Dashboard => super::tabs::open_dashboard(app),
            OpenWith::LastChat if untouched => {
                if let Some(id) = recent {
                    on_load_chat.call(id);
                }
            }
            _ => {}
        };
    }));
}

/// The page tabs' views on desktop: Dashboard and Scheduled each show while
/// their tab is in front, over the chat, with no slide (as the mock's tabs).
#[component]
pub(crate) fn MainTrack(
    app: Signal<AppState>,
    dashboard_open: bool,
    /// The dashboard is the view on screen.
    showing: bool,
    scheduled: bool,
    /// Scheduled was opened once, so it stays mounted with its scroll position.
    schedules: bool,
    active: bool,
    /// The wide layout, where pages stack over the chat as tab views.
    panels: bool,
    reduced: bool,
    on_load_chat: EventHandler<usize>,
    children: Element,
) -> Element {
    let view = if scheduled { "scheduled" } else { "workspace" };
    rsx! {
        style { {STYLE} }
        Div { class: if panels { "kanto-main-track" } else { "kanto-main-views" },
            "data-view": view, "data-reduced": reduced.to_string(),
            if dashboard_open {
                Div { class: "kanto-main-panel kanto-main-dashboard", hidden: !showing,
                    inert: (!active || !showing).then_some(""),
                    Dashboard { app, active: active && showing, on_load_chat }
                }
            }
            if schedules {
                Div { class: if panels { "kanto-main-panel kanto-main-scheduled desktop-scheduled-view" } else { "desktop-scheduled-view" },
                    hidden: !scheduled, inert: (!active || !scheduled).then_some(""),
                    crate::features::schedules::SchedulesSettingsPanel { app, desktop: true, active: active && scheduled }
                }
            }
            {children}
        }
    }
}

/// What the dashboard's parts share.
#[derive(Clone, Copy)]
struct Ctx {
    app: Signal<AppState>,
    live: Live,
    on_load_chat: EventHandler<usize>,
    /// One line under the title, such as why a chat did not open.
    notice: Signal<Option<String>>,
    /// Needs you rows settled here, held a moment and then kept out of the list.
    hold: rows::Hold,
    /// The phone dashboard: its links close it, and Scheduled opens over it.
    phone: Option<Phone>,
}

/// What the phone dashboard gives the rows it borrows from the wide page.
#[derive(Clone, Copy)]
pub(crate) struct Phone {
    pub(crate) on_close: EventHandler<()>,
    pub(crate) on_scheduled: EventHandler<()>,
}

/// The wide page's stylesheet; the phone's Needs you rows use it too.
pub(crate) const STYLE: &str = include_str!("dashboard.css");

/// The phone dashboard shows the wide Needs you rows: this gives them what they share.
pub(crate) fn use_phone_rows(
    app: Signal<AppState>,
    live: Live,
    notice: Signal<Option<String>>,
    on_load_chat: EventHandler<usize>,
    phone: Phone,
) -> rows::Hold {
    let hold = rows::use_hold();
    use_context_provider(|| Ctx {
        app,
        live,
        on_load_chat,
        notice,
        hold,
        phone: Some(phone),
    });
    hold
}

/// Needs you as the list shows it: rows settled here stay out until the
/// machine drops them too.
pub(crate) fn use_listed(hold: rows::Hold, requests: Option<Vec<Request>>) -> Option<Vec<Request>> {
    let listed: Option<Vec<String>> = requests
        .as_ref()
        .map(|rows| rows.iter().map(|row| row.id.clone()).collect());
    use_effect(use_reactive!(|listed| if let Some(listed) = listed {
        hold.prune(&listed.iter().map(String::as_str).collect());
    }));
    let gone = hold.gone.read().clone();
    requests.map(|rows| {
        rows.into_iter()
            .filter(|row| !gone.contains(&row.id))
            .collect::<Vec<_>>()
    })
}

impl Ctx {
    fn open_chat(mut self, chat_id: Option<i64>) {
        let Some(chat) = chat_id
            .and_then(|id| usize::try_from(id).ok())
            .filter(|id| *id > 0)
        else {
            return;
        };
        if crate::features::work::workers::navigation_blocked(&self.app.peek()) {
            self.notice.set(Some(
                "Send or clear your draft before opening another chat.".into(),
            ));
            return;
        }
        self.on_load_chat.call(chat);
    }
    fn open_scheduled(self) {
        if let Some(phone) = self.phone {
            phone.on_scheduled.call(());
            return;
        }
        let mut app = self.app;
        app.with_mut(super::tabs::show_scheduled);
    }
    fn settings(self, section: &str) {
        dioxus::router::navigator().push(crate::routes::AppRoute::SettingsSection {
            section: section.into(),
        });
        if let Some(phone) = self.phone {
            phone.on_close.call(());
        }
    }
    /// A bot's page: its Settings page on the wide layout, its sheet on the phone.
    fn open_bot(self, id: &str) {
        let Some(phone) = self.phone else {
            crate::features::bots::open_settings(dioxus::router::navigator(), Some(id));
            return;
        };
        let bot = self.app.peek().bots.by_id(id).cloned();
        if let Some(bot) = bot {
            crate::features::bots::open_edit(self.app, &bot);
            phone.on_close.call(());
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct DayRuns {
    rows: Vec<RunRecord>,
    partial: bool,
}

/// Today's history and currently running roots are read independently.
#[derive(Clone, Debug, Default, PartialEq)]
struct Activity {
    runs: Option<DayRuns>,
    active: Option<DayRuns>,
    /// Group chats (more than one bot) to their bots, so their rows show the faces together.
    groups: Groups,
}

pub(crate) type Groups = std::collections::BTreeMap<i64, Vec<String>>;

/// The group's or bot's uploaded picture; else the spinner while it works and
/// the ring closed around how it ended. Agents have no picture.
pub(crate) fn face(run: &RunRecord, groups: &Groups, size: u32, working: bool) -> Element {
    use crate::components::shared::avatar::{bot_picture, BotCluster, Picture};
    let group = groups
        .get(&run.chat_id)
        .filter(|ids| ids.iter().any(|id| bot_picture(id).is_some()));
    if let Some(ids) = group {
        rsx! { BotCluster { ids: ids.clone(), size } }
    } else if let Some(src) = run.bot_id.as_deref().and_then(bot_picture) {
        rsx! { Picture { src, size, working } }
    } else {
        mark(run.status, working)
    }
}

/// Reads up to five pages, newest first, keeping track of any omitted history.
async fn read_day_once(
    source: &crate::features::run_view::Source,
    from: i64,
    active_roots: bool,
    current: impl Fn() -> bool,
) -> Result<DayRuns, ClientError> {
    if !current() {
        return Err(ClientError::StaleContext);
    }
    source.revalidate_retained().await?;
    let endpoint = source.retained_endpoint()?;
    let mut rows = Vec::new();
    let mut before = None;
    for _ in 0..5 {
        if !current() {
            return Err(ClientError::StaleContext);
        }
        let request = RunListRequest {
            from,
            to: crate::platform::clock::local_day_end(from),
            before,
            limit: MAX_PAGE,
            active_only: active_roots,
        };
        let page = if active_roots {
            endpoint.list_active_root_runs(request).await?
        } else {
            endpoint.list_runs(request).await?
        };
        rows.extend(page.runs);
        before = page.next_before;
        if before.is_none() {
            break;
        }
    }
    Ok(DayRuns {
        rows,
        partial: before.is_some(),
    })
}

fn retain_activity<T>(
    activity: &mut Option<(ReadOwner, i64, Activity)>,
    owner: &ReadOwner,
    day: i64,
    result: Result<T, ClientError>,
    update: impl FnOnce(&mut Activity, T),
) {
    let Ok(result) = result else { return };
    if activity
        .as_ref()
        .is_some_and(|(key, date, _)| key != owner || *date != day)
    {
        *activity = None;
    }
    let (_, _, activity) =
        activity.get_or_insert_with(|| (owner.clone(), day, Activity::default()));
    update(activity, result);
}

fn set_history(activity: &mut Activity, runs: DayRuns, active_loaded: bool) {
    activity.runs = Some(runs);
    // Fall back to fresh history unless this refresh already read active roots.
    if !active_loaded {
        activity.active = None;
    }
}

async fn read_day(
    source: &crate::features::run_view::Source,
    day: i64,
    active_roots: bool,
    current: impl Fn() -> bool,
) -> Result<DayRuns, ClientError> {
    let current = &current;
    retry_read(|| read_day_once(source, day, active_roots, current)).await
}

async fn retry_read<T, F>(mut read: impl FnMut() -> F) -> Result<T, ClientError>
where
    F: std::future::Future<Output = Result<T, ClientError>>,
{
    let mut result = Err(ClientError::StaleContext);
    for delay in [0, 250, 500, 1000] {
        if delay != 0 {
            futures_timer::Delay::new(std::time::Duration::from_millis(delay)).await;
        }
        result = read().await;
        if !matches!(&result, Err(error) if !error.definitely_rejected()) {
            break;
        }
    }
    result
}

/// The dashboard's data, shared by the wide page and the phone: the attention
/// list, today's runs and the schedules due, earlier days as the timeline
/// reaches them, and the timeline's window. Today's runs are read again once a
/// burst of run events settles. Schedules also follow attention invalidations.
#[derive(Clone, Copy)]
pub(crate) struct Board {
    app: Signal<AppState>,
    pub(crate) live: Live,
    /// The page's clock in seconds. Ages read in minutes, so it moves every 30 s.
    now: Signal<i64>,
    pub(crate) offset: Memo<i32>,
    /// Read today's runs again, after a run was stopped.
    pub(crate) reload: Signal<u64>,
    activity: Signal<Option<(ReadOwner, i64, Activity)>>,
    day: Memo<i64>,
    visible: Signal<bool>,
    /// Who reads: the signed-in owner and the chat authority.
    owner: Memo<ReadOwner>,
    /// Moves once a burst of run events settles.
    settled: Signal<u64>,
    /// The timeline's window; the day row, the summary and the Done feed follow its day.
    pub(crate) view: Signal<TimelineView>,
    view_day: Memo<i64>,
    is_today: Memo<bool>,
    pub(crate) following: Memo<bool>,
    pub(crate) can_back: Memo<bool>,
    day_name: Memo<String>,
    history: Signal<BTreeMap<i64, Result<DayRuns, ClientError>>>,
    upcoming: Memo<Vec<Ghost>>,
    plans: Memo<Option<Vec<ScheduleView>>>,
    asked: Signal<BTreeSet<i64>>,
    cached_for: Signal<Option<ReadOwner>>,
    services: Resource<BTreeMap<String, String>>,
    reduced: bool,
}

type ReadOwner = (
    Option<crate::features::session::OwnerIdentity>,
    crate::features::draft::Edit,
);

fn read_owner(state: &AppState) -> ReadOwner {
    (
        state.auth.owner_identity(),
        state.chat_sessions.authority.clone(),
    )
}

pub(crate) fn use_board(app: Signal<AppState>, active: bool) -> Board {
    let mut visible = use_signal(|| active);
    use_effect(use_reactive!(|active| visible.set(active)));
    let live = crate::features::attention::use_live(app);
    let mut now = use_signal(crate::platform::clock::now_seconds);
    use_future(move || async move {
        loop {
            futures_timer::Delay::new(std::time::Duration::from_secs(30)).await;
            now.set(crate::platform::clock::now_seconds());
        }
    });
    let offset = use_memo(move || crate::platform::clock::utc_offset_minutes(now()));
    let day = use_memo(move || crate::platform::clock::local_day_start(now()));
    let owner = use_memo(move || read_owner(&app.read()));
    // Run events come in bursts while a run works; read the runs once the burst settles.
    let mut settled = use_signal(|| *live.runs.peek());
    use_effect(move || {
        let moved = (live.runs)();
        spawn(async move {
            futures_timer::Delay::new(std::time::Duration::from_millis(700)).await;
            if *live.runs.peek() == moved {
                settled.set(moved);
            }
        });
    });
    let reload = use_signal(|| 0_u64);
    let activity = use_signal(|| None::<(ReadOwner, i64, Activity)>);
    use_resource(move || {
        let owner = owner();
        let (revision, requested) = (settled(), reload());
        let from = day();
        let active = visible();
        let source = crate::features::run_view::capture(app);
        async move {
            if !active || owner.0.is_none() {
                return;
            }
            let current = || {
                *visible.peek()
                    && *day.peek() == from
                    && *settled.peek() == revision
                    && *reload.peek() == requested
                    && source.authority_current()
            };
            let validated =
                || async { current() && source.revalidate_retained().await.is_ok() && current() };
            let active_loaded = Cell::new(false);
            let history = async {
                let mut activity = activity;
                let runs = read_day(&source, from, false, current).await;
                if runs.is_ok() && validated().await {
                    retain_activity(
                        &mut activity.write(),
                        &owner,
                        from,
                        runs,
                        |activity, runs| set_history(activity, runs, active_loaded.get()),
                    );
                }
            };
            let running = async {
                let mut activity = activity;
                let runs = read_day(&source, from, true, current).await;
                if runs.is_ok() && validated().await {
                    retain_activity(
                        &mut activity.write(),
                        &owner,
                        from,
                        runs,
                        |activity, runs| activity.active = Some(runs),
                    );
                    active_loaded.set(true);
                }
            };
            let details = async {
                let mut activity = activity;
                source.revalidate_retained().await?;
                if !current() {
                    return Err(ClientError::StaleContext);
                }
                let chats = source.retained_endpoint()?.all_chats().await?;
                if validated().await {
                    let groups = chats
                        .into_iter()
                        .filter(|chat| chat.bot_ids.len() > 1)
                        .map(|chat| (chat.id, chat.bot_ids))
                        .collect();
                    retain_activity(
                        &mut activity.write(),
                        &owner,
                        from,
                        Ok(groups),
                        |activity, groups| activity.groups = groups,
                    );
                }
                Ok(())
            };
            let _ = futures_util::join!(history, running, details);
        }
    });
    let mut schedules =
        use_signal(|| None::<(ReadOwner, u64, Vec<Ghost>, Option<Vec<ScheduleView>>)>);
    use_resource(move || {
        let owner = owner();
        let revision = live.refresh_revision();
        let _ = (settled(), day());
        let active = visible();
        let source = crate::features::run_view::capture(app);
        async move {
            if !active || owner.0.is_none() {
                return;
            }
            let current = || {
                *visible.peek() && source.authority_current() && live.refresh_revision() == revision
            };
            let result = retry_read(|| async {
                if !current() {
                    return Err(ClientError::StaleContext);
                }
                source.revalidate_retained().await?;
                if !current() {
                    return Err(ClientError::StaleContext);
                }
                source.retained_endpoint()?.upcoming_schedules().await
            })
            .await;
            // The saved schedules give the Scheduled card its lines; without them
            // the rows still show their names and times.
            let views = match (&result, source.retained_endpoint()) {
                (Ok(_), Ok(endpoint)) if current() => endpoint
                    .list_schedules(None)
                    .await
                    .ok()
                    .map(|page| page.schedules),
                _ => None,
            };
            if current() {
                schedules.set(result.ok().map(|rows| {
                    let ghosts = rows
                        .into_iter()
                        .map(|row| Ghost {
                            id: row.id,
                            title: row.name,
                            bot: row.bot_id,
                            at: row.next_at as f64 * 1000.0,
                        })
                        .collect();
                    (owner, revision, ghosts, views)
                }));
            }
        }
    });
    let reduced = crate::features::appearance::motion_reduced();
    let view = use_signal(|| TimelineView::new(crate::primitives::motion::clock_ms(), None));
    let upcoming = use_memo(move || {
        let owner = owner();
        let now = view.read().now;
        let revision = live.refresh_revision();
        schedules
            .read()
            .as_ref()
            .filter(|(key, read_revision, ..)| key == &owner && *read_revision == revision)
            .map(|(_, _, ghosts, _)| {
                ghosts
                    .iter()
                    .filter(|ghost| ghost.at > now)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    });
    // The saved schedules, once read for this owner; `None` until then.
    let plans = use_memo(move || {
        let owner = owner();
        let revision = live.refresh_revision();
        schedules
            .read()
            .as_ref()
            .filter(|(key, read_revision, ..)| key == &owner && *read_revision == revision)
            .map(|(_, _, _, views)| views.clone().unwrap_or_default())
    });
    let view_day = use_memo(move || (view.read().day() / 1000.0) as i64);
    let is_today = use_memo(move || view.read().is_today());
    let following = use_memo(move || view.read().following);
    let can_back = use_memo(move || view.read().can_step_back());
    let day_name = use_memo(move || {
        let view = view.read();
        day_label(&view, view.day())
    });
    // Earlier days, read once each as the window reaches them; a new owner reads them again.
    let mut history = use_signal(BTreeMap::<i64, Result<DayRuns, ClientError>>::new);
    let mut asked = use_signal(BTreeSet::<i64>::new);
    let mut cached_for = use_signal(|| None::<ReadOwner>);
    // A connection's service name, read only while one is down.
    let down = use_memo(move || {
        live.feed.read().as_ref().is_some_and(|feed| {
            feed.rows
                .iter()
                .any(|row| matches!(row.kind, AttentionKind::ConnectorDown { .. }))
        })
    });
    let services = use_resource(move || {
        let down = down();
        let _ = owner();
        let source = crate::features::run_view::capture(app);
        async move {
            if !down {
                return Default::default();
            }
            let Ok(endpoint) = source.retained_endpoint() else {
                return Default::default();
            };
            endpoint
                .connectors()
                .await
                .map(|views| {
                    views
                        .into_iter()
                        .map(|view| {
                            (
                                view.definition.id,
                                view.definition.draft.service.label().to_owned(),
                            )
                        })
                        .collect::<BTreeMap<_, _>>()
                })
                .unwrap_or_default()
        }
    });
    let board = Board {
        app,
        live,
        now,
        offset,
        reload,
        activity,
        day,
        visible,
        owner,
        settled,
        view,
        view_day,
        is_today,
        following,
        can_back,
        day_name,
        history,
        upcoming,
        plans,
        asked,
        cached_for,
        services,
        reduced,
    };
    let wanted = use_memo(move || view.read().earlier_days());
    use_effect(move || {
        let owner = owner();
        let days = wanted();
        let _ = (settled(), visible());
        if cached_for.peek().as_ref() != Some(&owner) {
            history.write().clear();
            asked.write().clear();
            cached_for.set(Some(owner.clone()));
        }
        if !*visible.peek() || owner.0.is_none() {
            return;
        }
        for day in days {
            if history.peek().contains_key(&day) || asked.peek().contains(&day) {
                continue;
            }
            asked.write().insert(day);
            let source = crate::features::run_view::capture(app);
            spawn(board.load(day, true, source, owner.clone()));
        }
    });
    board
}

impl Board {
    /// Reads one earlier day. An explicit step gets one attempt before moving;
    /// the visible window can then offer an explicit retry.
    async fn load(
        self,
        day: i64,
        in_window: bool,
        source: crate::features::run_view::Source,
        owner: ReadOwner,
    ) {
        let mut history = self.history;
        let mut asked = self.asked;
        let start = self.view.peek().day();
        let current = || {
            *self.visible.peek()
                && source.authority_current()
                && if in_window {
                    self.view.peek().earlier_days().contains(&day)
                } else {
                    self.view.peek().day() == start
                }
        };
        let result = if in_window {
            read_day(&source, day, false, current).await
        } else {
            read_day_once(&source, day, false, current).await
        };
        if self.cached_for.peek().as_ref() == Some(&owner) {
            asked.write().remove(&day);
            if current() {
                history.write().insert(day, result);
            }
        }
    }

    pub(crate) fn retry_history(self) {
        let day = *self.view_day.peek();
        let owner = read_owner(&self.app.peek());
        if owner.0.is_none()
            || !*self.visible.peek()
            || self.cached_for.peek().as_ref() != Some(&owner)
            || !self.history.peek().get(&day).is_some_and(Result::is_err)
            || self.asked.peek().contains(&day)
        {
            return;
        }
        let mut asked = self.asked;
        asked.write().insert(day);
        let source = crate::features::run_view::capture(self.app);
        spawn(self.load(day, true, source, owner));
    }

    /// A day step opens around that day's runs, so an unread day is read first.
    pub(crate) fn step(self, steps: i32) {
        if steps < 0 && !*self.can_back.peek() {
            return;
        }
        let (target, today) = {
            let view = self.view.peek();
            (
                (view.step_target(steps) / 1000.0) as i64,
                (view.day_start(view.now) / 1000.0) as i64,
            )
        };
        let (mut asked, history, mut view, reduced) =
            (self.asked, self.history, self.view, self.reduced);
        let owner = read_owner(&self.app.peek());
        let source = crate::features::run_view::capture(self.app);
        view.with_mut(TimelineView::stop);
        let (start, motion) = {
            let view = view.peek();
            (view.day(), view.motion)
        };
        spawn(async move {
            if *self.visible.peek()
                && self.cached_for.peek().as_ref() == Some(&owner)
                && target < today
                && !history.peek().contains_key(&target)
                && !asked.peek().contains(&target)
            {
                asked.write().insert(target);
                self.load(target, false, source, owner.clone()).await;
            }
            if !*self.visible.peek()
                || view.peek().day() != start
                || view.peek().motion != motion
                || read_owner(&self.app.peek()) != owner
            {
                return;
            }
            let extent = (self.cached_for.peek().as_ref() == Some(&owner))
                .then(|| {
                    history
                        .peek()
                        .get(&target)
                        .and_then(|result| result.as_ref().ok())
                        .and_then(|runs| {
                            day_extent(&view.peek(), &runs.rows, target as f64 * 1000.0)
                        })
                })
                .flatten();
            let goal = view.with_mut(|view| view.step_day(steps, extent));
            timeline::glide(view, goal, reduced);
        });
    }

    /// Back to the clock: the window glides there and follows it again.
    pub(crate) fn go_now(self) {
        let mut view = self.view;
        let goal = view.with_mut(TimelineView::go_now);
        timeline::glide(view, goal, self.reduced);
    }

    /// Everything the page draws this render, worked out once.
    pub(crate) fn snapshot(self) -> Snapshot {
        let (app, live, offset) = (self.app, self.live, (self.offset)());
        let now = (self.now)();
        let state = app.read();
        let owner = read_owner(&state);
        let activity = self.activity.read();
        let activity = activity
            .as_ref()
            .filter(|(key, day, _)| key == &owner && *day == (self.day)())
            .map(|(_, _, value)| value);
        let today_runs = activity.and_then(|activity| activity.runs.as_ref());
        let active = activity.and_then(|activity| activity.active.as_ref());
        let runs = today_runs.map_or(&[][..], |day| day.rows.as_slice());
        let groups = activity
            .map(|activity| activity.groups.clone())
            .unwrap_or_default();
        let history_cache = self.history.read();
        let empty_history = BTreeMap::new();
        let history = if self.cached_for.read().as_ref() == Some(&owner) {
            &*history_cache
        } else {
            &empty_history
        };
        let names = Names {
            bots: state
                .bots
                .items
                .iter()
                .map(|bot| (bot.id.clone(), bot.name.clone()))
                .collect(),
            projects: state
                .projects
                .registered
                .iter()
                .map(|directory| (directory.id.clone(), directory.label.clone()))
                .chain(
                    state
                        .projects
                        .items
                        .iter()
                        .map(|project| (project.id.to_string(), project.title.clone())),
                )
                .collect(),
            agents: runs
                .iter()
                .filter_map(|run| {
                    let id = run.agent_id.as_ref()?;
                    Some((run.run_id.clone(), (id.clone(), state.agent_name(id))))
                })
                .collect(),
            chats: state
                .projects
                .chats
                .iter()
                .map(|chat| (chat.id as i64, chat.title.clone()))
                .collect(),
            accounts: state
                .auth
                .accounts
                .iter()
                .map(|account| {
                    (
                        account.id.clone(),
                        (account.provider_id.clone(), account.label.clone()),
                    )
                })
                .collect(),
            services: self.services.read().clone().unwrap_or_default(),
            now,
            offset_minutes: offset,
        };
        let machine = if state.machine_name.trim().is_empty() {
            "This machine".to_owned()
        } else {
            state.machine_name.clone()
        };
        let no_chats = state.projects.chats.is_empty();
        drop(state);
        let feed = live.feed.read().clone();
        let requests = feed.as_ref().map(|feed| requests::requests(feed, &names));
        let upkeep = feed
            .as_ref()
            .map(|feed| requests::upkeep(feed, &names))
            .unwrap_or_default();
        let count = live.count();
        let ghosts = (self.upcoming)();
        let mut all_runs = merged(
            runs.iter()
                .chain(active.into_iter().flat_map(|day| &day.rows)),
            history
                .values()
                .rev()
                .filter_map(|day| day.as_ref().ok())
                .flat_map(|day| &day.rows),
        );
        let plans = (self.plans)();
        let agenda = agenda(&all_runs, &ghosts, plans.as_deref(), &names, now, offset);
        // A fresh install: no chat, nothing has run and nothing is scheduled.
        let blank = no_chats
            && today_runs.is_some()
            && all_runs.is_empty()
            && ghosts.is_empty()
            && plans.as_ref().is_some_and(Vec::is_empty);
        let running_day = active.or(today_runs);
        let running = running_day.map_or_else(Vec::new, |day| today::running(&day.rows));
        // The summary and the Done feed are the day in view; Running is only today's.
        let (today_view, shown_day, day_name) =
            ((self.is_today)(), (self.view_day)(), (self.day_name)());
        let earlier = history.get(&shown_day);
        let shown = if today_view {
            today_runs
        } else {
            earlier.and_then(|result| result.as_ref().ok())
        };
        let shown_runs = shown.map_or(&[][..], |day| day.rows.as_slice());
        let day_end = crate::platform::clock::local_day_end(shown_day);
        if !today_view {
            let from = shown_day as f64 * 1000.0;
            let until = day_end as f64 * 1000.0;
            all_runs.retain(|run| {
                super::timeline::run_start(run) < until
                    && super::timeline::run_end(run).unwrap_or(now as f64 * 1000.0) >= from
            });
        }
        let finished = today::finished(shown_runs, shown_day, day_end);
        let stopped = finished.iter().filter(|run| today::stopped(run)).count();
        let failed = today::failed(shown_runs, shown_day, day_end);
        let summary = today::summary(
            if today_view { running.len() } else { 0 },
            finished.len() - stopped,
            stopped,
            failed,
        );
        let loaded = shown.is_some();
        let history_failed = !today_view && earlier.is_some_and(Result::is_err);
        let partial = shown.is_some_and(|day| day.partial)
            || (today_view && running_day.is_some_and(|day| day.partial));
        let none = if today_view {
            "Nothing finished yet today".to_owned()
        } else if day_name == "Yesterday" {
            "Nothing finished yesterday".to_owned()
        } else {
            format!("Nothing finished on {day_name}")
        };
        Snapshot {
            now,
            requests,
            upkeep,
            agenda,
            blank,
            count,
            groups,
            ghosts: if today_view { ghosts } else { Vec::new() },
            all_runs: Rc::new(all_runs),
            running,
            today_view,
            day_name,
            finished,
            stopped,
            summary,
            loaded,
            running_loaded: running_day.is_some(),
            history_failed,
            partial,
            none,
            machine,
        }
    }
}

/// One row of the Scheduled card, as the mock's compact ScheduleRow.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Plan {
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) bot: Option<String>,
    /// "Every day 8:00 · Kanto"
    pub(crate) meta: String,
    /// The next run ("Today 8:00"), or when a failed run ended.
    pub(crate) time: String,
    pub(crate) failed: bool,
    /// A failed run that no saved schedule claims opens its chat; the rest open Scheduled.
    pub(crate) chat: Option<i64>,
}

/// Scheduled runs that failed in the last day, oldest first, then the next
/// five due. A schedule whose last run failed shows once, as its failed row.
fn agenda(
    runs: &[RunRecord],
    ghosts: &[Ghost],
    plans: Option<&[ScheduleView]>,
    names: &Names,
    now: i64,
    offset: i32,
) -> Vec<Plan> {
    let plans = plans.unwrap_or_default();
    let line = |view: &ScheduleView, next: Option<i64>| {
        [
            today::schedule_when(&view.definition.timing, next, offset),
            names.project(view.definition.project_directory_id.as_deref()),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
    };
    let title = |name: &str| {
        if name.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            name.to_owned()
        }
    };
    let mut missed: Vec<&RunRecord> = runs
        .iter()
        .filter(|run| {
            run.parent_run_id.is_none()
                && run.status == RunLifecycleState::Failed
                && matches!(run.origin, RunOrigin::Schedule { .. })
                && run.settled_at.is_some_and(|at| at > now - 86_400)
        })
        .collect();
    missed.sort_by_key(|run| run.settled_at);
    let mut failed_schedules = BTreeSet::new();
    let mut rows = Vec::new();
    for run in missed {
        let RunOrigin::Schedule { occurrence_id } = &run.origin else {
            continue;
        };
        let owner = plans.iter().find(|view| {
            view.last
                .as_ref()
                .is_some_and(|last| &last.id == occurrence_id)
        });
        match owner {
            Some(view) if failed_schedules.insert(view.id.clone()) => rows.push(Plan {
                key: format!("failed:{}", view.id),
                title: title(&view.definition.name),
                bot: view.definition.bot_id.clone(),
                meta: line(view, view.next_at),
                time: view
                    .next_at
                    .map(|at| today::day_and_time(at, now, offset))
                    .unwrap_or_default(),
                failed: true,
                chat: None,
            }),
            Some(_) => {}
            None => rows.push(Plan {
                key: format!("run:{}", run.run_id),
                title: run.title.clone(),
                bot: None,
                meta: run.report.clone().unwrap_or_default(),
                time: today::local_clock(run.settled_at.unwrap_or(run.created_at)),
                failed: true,
                chat: Some(run.chat_id),
            }),
        }
    }
    rows.extend(
        ghosts
            .iter()
            .filter(|ghost| !failed_schedules.contains(&ghost.id))
            .take(5)
            .map(|ghost| {
                let at = (ghost.at / 1000.0) as i64;
                let view = plans.iter().find(|view| view.id == ghost.id);
                Plan {
                    key: ghost.id.clone(),
                    title: title(view.map_or(&ghost.title, |view| &view.definition.name)),
                    bot: ghost.bot.clone(),
                    meta: view.map(|view| line(view, Some(at))).unwrap_or_default(),
                    time: today::day_and_time(at, now, offset),
                    failed: false,
                    chat: None,
                }
            }),
    );
    rows
}

/// One render's worth of the dashboard.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Snapshot {
    pub(crate) now: i64,
    /// The wide page's Needs you rows, most urgent first; `None` until read.
    pub(crate) requests: Option<Vec<Request>>,
    pub(crate) upkeep: Vec<Upkeep>,
    /// The Scheduled card: failed scheduled runs, then the next ones due.
    pub(crate) agenda: Vec<Plan>,
    /// Nothing has run and nothing is scheduled yet.
    pub(crate) blank: bool,
    /// The badge: hidden at zero and while the list is unknown.
    pub(crate) count: Option<u32>,
    pub(crate) groups: Groups,
    pub(crate) ghosts: Vec<Ghost>,
    /// Every run the timeline knows, today's and earlier days'.
    pub(crate) all_runs: Rc<Vec<RunRecord>>,
    /// Today's root runs still going.
    pub(crate) running: Vec<RunRecord>,
    pub(crate) today_view: bool,
    pub(crate) day_name: String,
    /// The day in view's settled runs, failures left to Needs you.
    pub(crate) finished: Vec<RunRecord>,
    pub(crate) stopped: usize,
    pub(crate) summary: String,
    /// The day in view has been read.
    pub(crate) loaded: bool,
    pub(crate) running_loaded: bool,
    pub(crate) history_failed: bool,
    pub(crate) partial: bool,
    /// What the Done feed says with nothing in it.
    pub(crate) none: String,
    /// The lane's name: the selected machine.
    pub(crate) machine: String,
}

#[component]
pub(crate) fn Dashboard(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    on_load_chat: EventHandler<usize>,
) -> Element {
    let board = use_board(app, active);
    let usage = usage::use_usage(board);
    let live = board.live;
    use_hook(move || live.reload());
    let notice = use_signal(|| None::<String>);
    let hold = rows::use_hold();
    let ctx = use_context_provider(|| Ctx {
        app,
        live,
        on_load_chat,
        notice,
        hold,
        phone: None,
    });
    let (mut view, following, can_back, reload) =
        (board.view, board.following, board.can_back, board.reload);
    let step = move |steps: i32| board.step(steps);
    let go_now = move || board.go_now();

    let Snapshot {
        now,
        requests,
        upkeep,
        agenda,
        blank,
        groups,
        ghosts,
        all_runs,
        running,
        today_view,
        day_name,
        finished,
        loaded,
        running_loaded,
        history_failed,
        partial,
        none,
        machine,
        ..
    } = board.snapshot();
    let needs = use_listed(hold, requests);
    let none = none.trim_end_matches('.').to_owned();
    rsx! {
        style { {crate::components::shared::avatar::STYLE} }
        Section { class: "dash sk-surface", aria_label: "Dashboard",
            Div { class: "dash-scroll",
                Div { class: "dash-page",
                    h1 { class: "sk-page-title dash-title", "Dashboard" }
                    if let Some(message) = (ctx.notice)() { p { class: "dash-notice", role: "status", "{message}" } }
                    if let Some(needs) = needs {
                        Fold { open: !needs.is_empty(),
                            section { class: "dash-section", aria_label: "Needs you",
                                h2 { class: "dash-label", "Needs you" span { "{needs.len()}" } }
                                rows::NeedsList { rows: needs, now, limit: 3 }
                            }
                        }
                        Fold { open: !upkeep.is_empty(),
                            UpkeepList { items: upkeep }
                        }
                    }
                    if !blank {
                        Div { class: "dash-pair",
                            Running { runs: running, loaded: running_loaded, reload, groups: groups.clone() }
                            Scheduled { rows: agenda }
                        }
                    }
                    usage::DesktopUsage { usage, now }
                    if blank {
                        section { class: "dash-start",
                            h2 { "Nothing has run yet" }
                            p { "Chats, bots and schedules show up here once they start." }
                            Div {
                                Button { r#type: "button", class: "sk-btn primary", onclick: move |_| crate::features::conversations::start_new_chat(app), "New chat" }
                                Button { r#type: "button", class: "sk-btn", onclick: move |_| crate::features::bots::open_settings(dioxus::router::navigator(), None), "New bot" }
                                Button { r#type: "button", class: "sk-btn", onclick: move |_| ctx.open_scheduled(), "Add a schedule" }
                            }
                        }
                    } else {
                        section { class: "dash-section dash-today", aria_label: "{day_name}",
                            Div { class: "dash-label dash-dayrow",
                                span { class: "dash-days", role: "group", aria_label: "Day",
                                    Button { r#type: "button", class: "dash-icon", aria_label: "Earlier day",
                                        disabled: !can_back(), onclick: move |_| step(-1), Glyph { name: "right" } }
                                    h2 { "{day_name}" }
                                    Button { r#type: "button", class: "dash-icon", aria_label: "Later day",
                                        disabled: today_view, onclick: move |_| step(1), Glyph { name: "right" } }
                                }
                                span { class: "dash-dayrow-end",
                                    Fold { open: !following(), class: "dash-now-fold",
                                        Button { r#type: "button", class: "dash-now", onclick: move |_| go_now(), i {} "Now" }
                                    }
                                    span { class: "dash-zoom", role: "group", aria_label: "Zoom",
                                        Button { r#type: "button", class: "dash-icon", aria_label: "Zoom out",
                                            onclick: move |_| view.with_mut(|view| view.zoom(1.5, 0.5)), Glyph { name: "minus", size: 13 } }
                                        Button { r#type: "button", class: "dash-icon", aria_label: "Zoom in",
                                            onclick: move |_| view.with_mut(|view| view.zoom(1.0 / 1.5, 0.5)), Glyph { name: "plus", size: 13 } }
                                    }
                                }
                            }
                            if history_failed {
                                Button { r#type: "button", class: "sk-btn dash-history",
                                    onclick: move |_| board.retry_history(), "Retry history" }
                            }
                            if partial {
                                p { class: "dash-none dash-partial", "Showing part of this day's history." }
                            }
                            Div { class: "dash-card dash-timeline",
                                timeline::Timeline { view, runs: all_runs, ghosts, machine, loaded, on_step: move |steps| step(steps) }
                            }
                        }
                        section { class: "dash-section", aria_labelledby: "dash-done",
                            h2 { class: "dash-label", id: "dash-done",
                                if today_view { "Done" } else { "Done · {day_name}" }
                                if !finished.is_empty() { span { "{finished.len()}" } }
                            }
                            if !finished.is_empty() {
                                Done { runs: finished, groups }
                            } else if loaded {
                                p { class: "dash-none", "{none}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Keeps a row that left a list drawn, at its place and shut, while its fold
/// slides closed: each item comes back with whether it is still listed.
fn use_leaving<T: Clone + PartialEq + 'static>(
    items: &[T],
    key: fn(&T) -> String,
) -> Vec<(T, bool)> {
    let mut drawn = use_signal(Vec::<T>::new);
    let mut expired = use_signal(BTreeSet::<String>::new);
    let listed: BTreeSet<String> = items.iter().map(key).collect();
    let gone = expired();
    let mut out: Vec<(T, bool)> = items.iter().cloned().map(|item| (item, true)).collect();
    for (index, old) in drawn.peek().iter().enumerate() {
        let id = key(old);
        if !listed.contains(&id) && !gone.contains(&id) {
            out.insert(index.min(out.len()), (old.clone(), false));
        }
    }
    let shown: Vec<T> = out.iter().map(|(item, _)| item.clone()).collect();
    let leaving: Vec<String> = out
        .iter()
        .filter(|(_, open)| !open)
        .map(|(item, _)| key(item))
        .collect();
    use_effect(use_reactive((&shown, &leaving), move |(shown, leaving)| {
        let ids: BTreeSet<String> = shown.iter().map(key).collect();
        drawn.set(shown);
        if expired
            .peek()
            .iter()
            .any(|id| !ids.contains(id) || !leaving.contains(id))
        {
            expired
                .write()
                .retain(|id| ids.contains(id) && leaving.contains(id));
        }
        let reduced = crate::features::appearance::motion_reduced();
        for id in leaving {
            spawn(async move {
                if !reduced {
                    futures_timer::Delay::new(rows::FOLD).await;
                }
                expired.write().insert(id);
            });
        }
    }));
    out
}

/// Keys and saved resets to look after. Each row opens the page that fixes it.
#[component]
fn UpkeepList(items: Vec<Upkeep>) -> Element {
    let items = use_leaving(&items, |item: &Upkeep| item.id.clone());
    if items.is_empty() {
        return VNode::empty();
    }
    rsx! {
        section { class: "dash-section", aria_label: "Upkeep",
            h2 { class: "dash-label", "Upkeep" }
            Div { class: "sk-card dash-rows",
                for (item, open) in items {
                    Fold { key: "{item.id}", open,
                        Div { class: "dash-row dash-upkeep",
                            KitRow { title: item.name.clone(), meta: item.text.clone(),
                                onclick: move |_| { dioxus::router::navigator().push(crate::routes::AppRoute::SettingsSection { section: item.section.into() }); },
                                leading: rsx! { span { class: "sk-row-icon", Glyph { name: item.icon, size: 16 } } },
                                end: rsx! { span { class: "sk-btn dash-act", aria_hidden: "true", "{item.action}" } } }
                        }
                    }
                }
            }
        }
    }
}

/// The Scheduled card: failed scheduled runs, then the next ones due today and
/// tomorrow, each the compact schedule row; empty, a quiet way to Scheduled.
#[component]
fn Scheduled(rows: Vec<Plan>) -> Element {
    let ctx = use_context::<Ctx>();
    rsx! {
        section { class: "dash-section", aria_labelledby: "dash-scheduled",
            h2 { class: "dash-label", id: "dash-scheduled", "Scheduled" }
            if rows.is_empty() {
                Button { r#type: "button", class: "dash-none dash-none-link", onclick: move |_| ctx.open_scheduled(), "Nothing in the next day" }
            } else {
                Div { class: "sk-card dash-agenda",
                    for plan in rows {
                        KitRow { key: "{plan.key}", title: plan.title.clone(), meta: plan.meta.clone(),
                            onclick: { let chat = plan.chat; move |_| match chat { Some(chat) => ctx.open_chat(Some(chat)), None => ctx.open_scheduled() } },
                            leading: rsx! {
                                span { class: "sk-row-icon schedule-mark",
                                    if let Some(bot) = plan.bot.clone().filter(|id| crate::components::shared::avatar::bot_picture(id).is_some()) {
                                        crate::components::shared::avatar::BotAvatar { id: bot, size: 20 }
                                    } else {
                                        Glyph { name: "calendar", size: 16 }
                                    }
                                }
                            },
                            end: rsx! {
                                if plan.failed { span { class: "sk-chip bad", "Failed" } }
                                if !plan.time.is_empty() { time { class: "dash-when", title: if plan.chat.is_none() && !plan.failed { "Next run" } else { "" }, "{plan.time}" } }
                            } }
                    }
                }
            }
        }
    }
}

/// The 20px lead of a run's row: an uploaded bot picture (or a group's), else
/// the spinner while it runs and the ring closed around how it ended.
fn lead(run: &RunRecord, groups: &Groups, live: bool) -> Element {
    use crate::components::shared::avatar::{bot_picture, BotCluster, Picture};
    let group = groups
        .get(&run.chat_id)
        .filter(|ids| ids.iter().any(|id| bot_picture(id).is_some()));
    let picture = run.bot_id.as_deref().and_then(bot_picture);
    let shown = if let Some(ids) = group {
        rsx! { BotCluster { ids: ids.clone(), size: 20 } }
    } else if let Some(src) = picture {
        rsx! { Picture { src, size: 20, working: live } }
    } else {
        mark(run.status, live)
    };
    rsx! { span { class: "sk-row-icon sk-row-face", {shown} } }
}

/// The spinner while it works, then the ring closed around how it ended: a
/// check when done, a red cross when it failed, a slash when stopped.
fn mark(status: RunLifecycleState, working: bool) -> Element {
    if working {
        return rsx! { i { class: "k-spinner", role: "img", aria_label: "Working" } };
    }
    let (state, label, path) = match status {
        RunLifecycleState::Failed => ("failed", "Failed", "M4.4 4.4l3.2 3.2M7.6 4.4 4.4 7.6"),
        RunLifecycleState::Cancelled | RunLifecycleState::Interrupted => {
            ("stopped", "Stopped", "M3.2 8.8 8.8 3.2")
        }
        _ => ("done", "Done", "M3.8 6.2 5.3 7.6 8.2 4.6"),
    };
    rsx! {
        svg { class: "k-mark", "data-state": state, view_box: "0 0 12 12", role: "img", "aria-label": label,
            circle { cx: "6", cy: "6", r: "5.25" }
            path { d: path }
        }
    }
}

/// Who ran a run, in plain words: the bot, else the agent.
pub(crate) fn runner(state: &AppState, run: &RunRecord) -> String {
    run.bot_id
        .as_deref()
        .map(|id| {
            state
                .bots
                .by_id(id)
                .map_or_else(|| id.to_owned(), |bot| bot.name.clone())
        })
        .or_else(|| run.agent_id.as_deref().map(|id| state.agent_name(id)))
        .unwrap_or_default()
}

/// What settled on the day in view, newest first: seven rows, then "Show all N".
#[component]
fn Done(runs: Vec<RunRecord>, groups: Groups) -> Element {
    let ctx = use_context::<Ctx>();
    let mut all = use_signal(|| false);
    let mut ready = use_signal(|| false);
    use_effect(move || ready.set(true));
    let total = runs.len();
    let shown = if all() { total } else { total.min(7) };
    let intro = *ready.peek();
    rsx! {
        Div { class: "sk-card dash-rows",
            for run in runs.into_iter().take(shown) {
                Fold { key: "{run.run_id}", open: true, intro,
                    Div { class: if today::stopped(&run) { "dash-row stopped" } else { "dash-row" },
                        KitRow { title: run.title.clone(), meta: today::outcome(&run),
                            onclick: { let chat = run.chat_id; move |_| ctx.open_chat(Some(chat)) },
                            leading: lead(&run, &groups, false),
                            end: rsx! { time { class: "dash-when", {today::local_clock(run.settled_at.unwrap_or(run.created_at))} } } }
                    }
                }
            }
            if shown < total { MoreRow { count: total, onclick: move |_| all.set(true) } }
        }
    }
}

pub(crate) async fn stop_run(
    source: crate::features::run_view::Source,
    reload: Signal<u64>,
    id: String,
) {
    let result = async {
        source.revalidate_retained().await?;
        kanto_client::connection::RuntimeConnection::cancel_run(source.retained_endpoint()?, &id)
            .await
    }
    .await;
    if source.authority_current() {
        publish_stop(source.app, reload, result);
    }
}

fn publish_stop(
    mut app: Signal<AppState>,
    mut reload: Signal<u64>,
    result: Result<(), ClientError>,
) {
    const MESSAGE: &str = "Couldn't stop the run.";
    if result.is_err() {
        crate::features::notice::show(app, MESSAGE);
    } else {
        if reload.try_peek().is_ok() {
            reload += 1;
        }
        crate::features::notice::withdraw(app, MESSAGE);
    }
}

/// What runs now, longest first: the time it has run on the right, and Stop in
/// its place on hover or focus. Rows slide in as runs start and out as they end.
#[component]
fn Running(runs: Vec<RunRecord>, loaded: bool, reload: Signal<u64>, groups: Groups) -> Element {
    let ctx = use_context::<Ctx>();
    let mut now = use_signal(crate::platform::clock::now_seconds);
    use_future(move || async move {
        loop {
            futures_timer::Delay::new(std::time::Duration::from_secs(1)).await;
            now.set(crate::platform::clock::now_seconds());
        }
    });
    let mut ready = use_signal(|| false);
    use_effect(move || ready.set(true));
    let mut stopping = use_signal(|| None::<String>);
    let count = runs.len();
    let rows = use_leaving(&runs, |run: &RunRecord| run.run_id.clone());
    let intro = *ready.peek();
    let now = now();
    rsx! {
        section { class: "dash-section", aria_labelledby: "dash-running",
            h2 { class: "dash-label", id: "dash-running", "Running" if count > 0 { span { "{count}" } } }
            if !rows.is_empty() {
                Div { class: "sk-card dash-rows",
                    for (run, open) in rows {
                        Fold { key: "{run.run_id}", open, intro,
                            Div { class: "dash-row",
                                KitRow { title: run.title.clone(), meta: today::doing(&run),
                                    onclick: { let chat = run.chat_id; move |_| ctx.open_chat(Some(chat)) },
                                    leading: lead(&run, &groups, true),
                                    end: rsx! {
                                        time { class: "dash-when", title: today::spent(now - run.created_at), {today::short_elapsed(now - run.created_at)} }
                                        Button { r#type: "button", class: "dash-stop", title: "Stop", aria_label: "Stop {run.title}",
                                            disabled: !open || stopping().is_some() || run.status == RunLifecycleState::Cancelling,
                                            onclick: {
                                                let id = run.run_id.clone();
                                                move |_| {
                                                    if stopping.peek().is_some() { return; }
                                                    let source = crate::features::run_view::capture(ctx.app);
                                                    let id = id.clone();
                                                    stopping.set(Some(id.clone()));
                                                    spawn(async move {
                                                        stop_run(source, reload, id).await;
                                                        stopping.set(None);
                                                    });
                                                }
                                            },
                                            i {} }
                                    } }
                            }
                        }
                    }
                }
            } else if loaded {
                p { class: "dash-none", "Nothing running" }
            }
        }
    }
}

/// The dashboard's outline icons (Lucide, as the mock draws them).
#[component]
pub(crate) fn Glyph(name: &'static str, #[props(default = 14)] size: u32) -> Element {
    let shape = match name {
        "chat" => rsx! {
            path { d: "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" }
        },
        "error" => rsx! {
            circle { cx: "12", cy: "12", r: "10" }
            line { x1: "12", x2: "12", y1: "8", y2: "12" }
            line { x1: "12", x2: "12.01", y1: "16", y2: "16" }
        },
        "chevron" => rsx! { path { d: "m6 9 6 6 6-6" } },
        "right" => rsx! { path { d: "m9 18 6-6-6-6" } },
        "back" => rsx! {
            path { d: "m12 19-7-7 7-7" }
            path { d: "M19 12H5" }
        },
        "square" => rsx! { rect { width: "18", height: "18", x: "3", y: "3", rx: "2" } },
        "minus" => rsx! { path { d: "M5 12h14" } },
        "plus" => rsx! {
            path { d: "M5 12h14" }
            path { d: "M12 5v14" }
        },
        "key" => rsx! {
            path { d: "M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z" }
            circle { cx: "16.5", cy: "7.5", r: ".5", fill: "currentColor" }
        },
        "check" => rsx! { path { d: "M20 6 9 17l-5-5" } },
        "shield" => rsx! {
            path { d: "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" }
        },
        "plug" => rsx! {
            path { d: "M12 22v-5" }
            path { d: "M9 8V2" }
            path { d: "M15 8V2" }
            path { d: "M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z" }
        },
        "calendar" => rsx! {
            path { d: "M8 2v4" }
            path { d: "M16 2v4" }
            rect { width: "18", height: "18", x: "3", y: "4", rx: "2" }
            path { d: "M3 10h18" }
        },
        "globe" => rsx! {
            circle { cx: "12", cy: "12", r: "10" }
            path { d: "M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20" }
            path { d: "M2 12h20" }
        },
        "branch" => rsx! {
            path { d: "M6 3v12" }
            circle { cx: "18", cy: "6", r: "3" }
            circle { cx: "6", cy: "18", r: "3" }
            path { d: "M18 9a9 9 0 0 1-9 9" }
        },
        "refresh" => rsx! {
            path { d: "M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8" }
            path { d: "M21 3v5h-5" }
            path { d: "M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16" }
            path { d: "M8 16H3v5" }
        },
        _ => rsx! {},
    };
    rsx! {
        svg { class: "dash-glyph", width: "{size}", height: "{size}", view_box: "0 0 24 24",
            style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true", {shape} }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::runs::{
        history::{RunKind, RunOrigin},
        RunLifecycleState,
    };

    fn refused() -> ClientError {
        ClientError::Refused {
            status: 503,
            message: "PRIVATE-SENTINEL".into(),
        }
    }

    #[test]
    fn failed_run_read_retains_rows_and_failed_run_count() {
        let run = RunRecord {
            run_id: "one".into(),
            title: "Check the build".into(),
            chat_id: 1,
            parent_run_id: None,
            kind: RunKind::Chat,
            agent_id: None,
            agent_name: None,
            assignment: None,
            model: None,
            project_id: None,
            bot_id: None,
            origin: RunOrigin::Session,
            created_at: 1,
            settled_at: Some(2),
            status: RunLifecycleState::Failed,
            worker_count: 0,
            step: None,
            report: None,
        };
        let mut activity = None;
        let owner = read_owner(&AppState::default());
        let history = |activity: &mut Activity, runs| set_history(activity, runs, false);
        let running = |activity: &mut Activity, runs| activity.active = Some(runs);
        retain_activity(&mut activity, &owner, 0, Err(refused()), history);
        retain_activity(&mut activity, &owner, 0, Err(refused()), running);
        assert!(activity.is_none());
        let mut active = run.clone();
        active.status = RunLifecycleState::Running;
        active.settled_at = None;
        retain_activity(
            &mut activity,
            &owner,
            0,
            Ok(DayRuns {
                rows: vec![active],
                partial: false,
            }),
            running,
        );
        assert!(activity.as_ref().unwrap().2.active.is_some());
        retain_activity(
            &mut activity,
            &owner,
            0,
            Ok(DayRuns {
                rows: vec![run.clone()],
                partial: false,
            }),
            history,
        );
        assert!(activity.as_ref().unwrap().2.active.is_none());
        retain_activity(&mut activity, &owner, 0, Err(refused()), history);
        retain_activity(&mut activity, &owner, 0, Err(refused()), running);
        let day = activity.unwrap().2.runs.unwrap();
        assert_eq!(day.rows, vec![run]);
        assert_eq!(today::failed(&day.rows, 0, 86_400), 1);
    }

    #[test]
    fn failed_stop_uses_one_safe_toast_without_refreshing() {
        let mut dom = VirtualDom::new(|| {
            let app = use_signal(AppState::default);
            let reload = use_signal(|| 0);
            use_hook(move || {
                publish_stop(app, reload, Err(refused()));
                assert_eq!(*reload.peek(), 0);
                assert_eq!(app.peek().ui.notice.text(), Some("Couldn't stop the run."));
                publish_stop(app, reload, Ok(()));
                assert_eq!(*reload.peek(), 1);
                assert!(app.peek().ui.notice.text().is_none());
            });
            rsx! {}
        });
        dom.rebuild_in_place();
    }
}
