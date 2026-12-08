//! The Usage page on both layouts, from the crisp mock: range and view, the total with one row per
//! provider, the chart, totals, a breakdown, a year of activity and recent requests; the phone
//! adds Plan & billing and takes its filters as an icon. Everything here reads usage; the only
//! actions are the reset controls the runtime already offers on the Limits view.
use super::{
    charts::{basis_label, cost_label, matching_cost, selected_cost, CostSelector},
    *,
};
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::settings::kit::{SkCard, SkIcon, SkRow, SkSection, SkSeg};
use crate::features::settings_controls::SettingsModal;
use crate::primitives::controls::Button;
use kanto_contracts::providers::quota::{MeasuredWindow, Status, Window};
use kanto_frontend_shared::presentation::relative_time::{civil_from_days, parse_timestamp};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum View {
    Cost,
    Tokens,
    Limits,
}

const RANGES: [(i64, &str); 4] = [
    (1, "Past 24h"),
    (7, "7 days"),
    (30, "30 days"),
    (90, "90 days"),
];
const VIEWS: [(View, &str); 3] = [
    (View::Cost, "Cost"),
    (View::Tokens, "Tokens"),
    (View::Limits, "Limits"),
];
const ORIGINS: [(Origin, &str, &str); 6] = [
    (Origin::Chat, "chat", "Chat"),
    (Origin::Worker, "worker", "Subagent"),
    (Origin::Schedule, "schedule", "Schedule"),
    (Origin::Tool, "tool", "Tool"),
    (Origin::Compaction, "compaction", "Compaction"),
    (Origin::Other, "other", "Other"),
];
const OUTCOMES: [(Outcome, &str, &str); 6] = [
    (Outcome::Succeeded, "succeeded", "Succeeded"),
    (Outcome::Rejected, "rejected", "Rejected"),
    (Outcome::Failed, "failed", "Failed"),
    (Outcome::Cancelled, "cancelled", "Cancelled"),
    (Outcome::Unknown, "unknown", "Unknown"),
    (Outcome::Pending, "pending", "Pending"),
];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DAY: i64 = 86_400;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Split {
    Model,
    Account,
    Agent,
    Project,
    Day,
}
const SPLITS: [(Split, &str); 5] = [
    (Split::Model, "Model"),
    (Split::Account, "Account"),
    (Split::Agent, "Agent"),
    (Split::Project, "Project"),
    (Split::Day, "Day"),
];
impl Split {
    fn kind(self) -> Option<BreakdownKind> {
        match self {
            Self::Model => Some(BreakdownKind::Model),
            Self::Account => Some(BreakdownKind::Account),
            Self::Agent => Some(BreakdownKind::Agent),
            Self::Project => Some(BreakdownKind::Project),
            Self::Day => None,
        }
    }
}

/// What one load returned, as plain values the page draws.
#[derive(Clone, PartialEq)]
pub(super) struct Shown {
    pub(super) report: UsageReport,
    pub(super) comparison: Option<UsageReport>,
    pub(super) provider_reports: Vec<UsageReport>,
    pub(super) requests: RequestPage,
    pub(super) accounts: Vec<AccountUsage>,
}

/// Daily totals for the activity calendar, keyed by each day's start.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Year {
    days: BTreeMap<i64, Statistics>,
    parts: Vec<(i64, i64, bool)>,
    collection_started_at: Option<i64>,
}

impl Year {
    fn partial(&self, start: i64) -> Option<bool> {
        self.parts
            .iter()
            .find(|(from, until, _)| (*from..*until).contains(&start))
            .map(|(_, _, truncated)| {
                *truncated || self.collection_started_at.is_none_or(|at| start < at)
            })
    }
}

/// Filter choices while the dialog is open; Apply copies them into the query.
#[derive(Clone, Default, PartialEq)]
struct Draft {
    clear_all: bool,
    provider: String,
    account: String,
    model: String,
    project: String,
    agent: String,
    origin: String,
    outcome: String,
}
impl Draft {
    fn from_query(q: &UsageQuery) -> Self {
        Self {
            clear_all: false,
            provider: q.provider_id.clone().unwrap_or_default(),
            account: q.account_id.clone().unwrap_or_default(),
            model: q.model_id.clone().unwrap_or_default(),
            project: q.project_id.clone().unwrap_or_default(),
            agent: q.agent_id.clone().unwrap_or_default(),
            origin: q
                .origin
                .and_then(|o| ORIGINS.iter().find(|e| e.0 == o))
                .map(|e| e.1.to_owned())
                .unwrap_or_default(),
            outcome: q
                .outcome
                .and_then(|o| OUTCOMES.iter().find(|e| e.0 == o))
                .map(|e| e.1.to_owned())
                .unwrap_or_default(),
        }
    }
    fn apply(&self, q: &mut UsageQuery) {
        if self.clear_all {
            clear_filters(q);
        }
        let some = |v: &String| (!v.is_empty()).then(|| v.clone());
        q.provider_id = some(&self.provider);
        q.account_id = some(&self.account);
        q.model_id = some(&self.model);
        q.project_id = some(&self.project);
        q.agent_id = some(&self.agent);
        q.origin = ORIGINS.iter().find(|e| e.1 == self.origin).map(|e| e.0);
        q.outcome = OUTCOMES.iter().find(|e| e.1 == self.outcome).map(|e| e.0);
    }
}

fn filter_count(q: &UsageQuery) -> usize {
    [
        q.provider_id.is_some(),
        q.account_id.is_some(),
        q.pool_id.is_some(),
        q.alias_id.is_some(),
        q.operation.is_some(),
        !q.search.is_empty(),
        q.model_id.is_some(),
        q.project_id.is_some(),
        q.agent_id.is_some(),
        q.origin.is_some(),
        q.outcome.is_some(),
    ]
    .into_iter()
    .filter(|on| *on)
    .count()
}

fn set_day(state: Signal<State>, start: i64) {
    select_fixed_range(state, |q| {
        q.from = start;
        q.until = start + DAY;
        q.granularity = Granularity::Hour;
    });
}

#[component]
pub(super) fn Usage(
    app: Signal<AppState>,
    mut state: Signal<State>,
    active: bool,
    #[props(default)] compact: bool,
) -> Element {
    let mut view = use_signal(|| View::Cost);
    // Phone: the account whose plan and billing are open.
    let mut billing = use_signal(|| None::<(String, String)>);
    let mut range = use_signal(|| 30_i64);
    let mut day = use_signal(|| Option::<i64>::None);
    let mut filtering = use_signal(|| false);
    let mut draft = use_signal(Draft::default);
    let mut listing = use_signal(|| false);
    let mut failed = use_signal(|| None::<(UsageQuery, run_view::Source)>);
    let mut opened = use_signal(|| None::<(LogicalRequest, i32, run_view::Source)>);
    let year = use_year(app, state, active);

    let (data, source, pending, error, query, matching, page_index) = {
        let s = state.read();
        let loaded = s.loaded.as_ref().filter(|d| d.source.runtime_current());
        let data = loaded.map(|d| Shown {
            report: d.report.clone(),
            comparison: d.comparison.clone(),
            provider_reports: d.provider_reports.clone(),
            requests: d.requests.clone(),
            accounts: d.accounts.clone(),
        });
        (
            data,
            loaded.map(|d| d.source.clone()),
            s.pending,
            s.error.clone(),
            s.query.clone(),
            s.current_results().is_some(),
            s.cursors.len(),
        )
    };
    let filters = query.as_ref().map_or(0, filter_count);
    let projects = project_names(app);
    let shown_query = data.as_ref().map(|d| &d.report.query);
    let offset = shown_query
        .or(query.as_ref())
        .map_or(0, |q| q.utc_offset_minutes);
    let year_value = year
        .read()
        .as_ref()
        .and_then(|(loaded_query, source, totals)| {
            let expected = year_query(shown_query?);
            (loaded_query == &expected
                && query
                    .as_ref()
                    .is_some_and(|current| year_query(current) == expected)
                && source.runtime_current())
            .then(|| totals.clone())
        });
    let empty = data.as_ref().is_some_and(|d| {
        d.report.buckets.is_empty()
            && !d.report.truncated
            && year_value.as_ref().is_none_or(|y| {
                y.days.is_empty() && !y.parts.iter().any(|(_, _, partial)| *partial)
            })
    });
    let stale = shown_query.is_some() && shown_query != query.as_ref();
    let range_index = if day().is_some() {
        None
    } else {
        RANGES.iter().position(|r| r.0 == range())
    };
    let mut pick_range = move |days: i64| {
        day.set(None);
        range.set(days);
        select_range(state, days);
    };
    let close_list = move |_: ()| {
        listing.set(false);
        update_query(state, |_| {});
    };
    let open_request = move |request: LogicalRequest| {
        if let Some(source) = source.as_ref().filter(|source| source.runtime_current()) {
            opened.set(Some((request, offset, source.clone())));
        }
    };
    let filter_options = data
        .as_ref()
        .map(|d| FilterOptions::new(d, &projects))
        .unwrap_or_default();

    let mut open_filters = move || {
        if let Some(q) = state.read().query.as_ref() {
            draft.set(Draft::from_query(q));
        }
        filtering.set(true);
    };
    // The phone's filters apply as they change; the wide page's wait for Apply.
    let mut pick = move |change: fn(&mut Draft, String), value: String| {
        change(&mut *draft.write(), value);
        if compact {
            let chosen = draft();
            update_query(state, |q| chosen.apply(q));
        }
    };
    let day_chip = day().map(|start| rsx! {
        span { class: "sk-chip sk-day-chip", "{day_label(start, offset)}"
            Button { r#type: "button", aria_label: "Back to the range", onclick: move |_| pick_range(range()),
                SkIcon { name: "x", size: 12 }
            }
        }
    });
    let range_seg = rsx! {
        SkSeg { label: "Time range", labels: RANGES.map(|r| r.1).to_vec(), selected: range_index,
            on_change: move |index: usize| pick_range(RANGES[index].0) }
    };
    let show_seg = rsx! {
        SkSeg { label: "Show", labels: VIEWS.map(|v| v.1).to_vec(), selected: VIEWS.iter().position(|v| v.0 == view()),
            on_change: move |index: usize| view.set(VIEWS[index].0) }
    };
    let opened_account = billing().and_then(|(provider, account)| {
        data.as_ref()?
            .accounts
            .iter()
            .find(|a| a.provider_id == provider && a.account_id == account)
            .cloned()
    });
    let now = crate::platform::clock::now_seconds();
    // Phone: one row per account under Plan & billing.
    let plan_rows: Vec<(String, String, String, (String, String))> = data
        .as_ref()
        .map(|d| {
            d.accounts
                .iter()
                .map(|a| {
                    (
                        format!("{}/{}", a.provider_id, a.account_id),
                        a.label.clone(),
                        provider_name(&a.provider_id),
                        (a.provider_id.clone(), a.account_id.clone()),
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    let filters_footer = if compact {
        rsx! {
            Button { r#type: "button", class: "sk-btn ghost", disabled: filters == 0,
                onclick: move |_| { update_query(state, clear_filters); draft.set(Draft::default()); }, "Clear all" }
            span { class: "grow" }
            Button { r#type: "button", class: "sk-btn primary", onclick: move |_| filtering.set(false), "Done" }
        }
    } else {
        rsx! {
            Button { r#type: "button", class: "sk-btn ghost", disabled: filters == 0 && draft() == Draft::default() || draft() == (Draft { clear_all: true, ..Draft::default() }),
                onclick: move |_| draft.set(Draft { clear_all: true, ..Draft::default() }), "Clear all" }
            span { class: "grow" }
            Button { r#type: "button", class: "sk-btn", onclick: move |_| filtering.set(false), "Cancel" }
            Button { r#type: "button", class: "sk-btn primary",
                onclick: move |_| { let chosen = draft(); update_query(state, |q| chosen.apply(q)); filtering.set(false); },
                "Apply"
            }
        }
    };

    rsx! {
        section { class: "sk-page sk-usage", aria_label: "Quota and usage", inert: if active { None } else { Some("") },
            if compact {
                // Phone: two full-width segments; Filters is the icon at the end of the second.
                div { class: "sk-usage-bar sk-usage-bar-phone",
                    {range_seg.clone()}
                    {day_chip.clone()}
                    div { class: "sk-usage-show",
                        {show_seg.clone()}
                        Button { r#type: "button", class: if filters > 0 { "sk-icon-btn sk-usage-filter on" } else { "sk-icon-btn sk-usage-filter" },
                            aria_label: if filters > 0 { format!("Filters, {filters} on") } else { "Filters".to_owned() },
                            title: "Filters", onclick: move |_| open_filters(),
                            SkIcon { name: "filter", size: 18 }
                        }
                    }
                }
            } else {
                div { class: "sk-usage-bar sk-usage-bar-desktop",
                    {range_seg}
                    {day_chip}
                    {show_seg}
                    span { class: "grow" }
                    Button { r#type: "button", class: "sk-btn", onclick: move |_| open_filters(),
                        if filters > 0 { "Filters · {filters}" } else { "Filters" }
                    }
                }
            }
            if error.is_some() { p { class: "sk-alert", role: "alert", "Couldn't load usage" } }
            if data.is_none() && pending { crate::features::settings::kit::SettingsSkeleton {} }
            if let Some(data) = data.clone() {
                if stale {
                    p { class: "sk-note", role: "status", "Showing previous results. {range_note(&data.report)}" }
                }
                if data.report.truncated { p { class: "sk-note", role: "status", "Partial results. Narrow the range or filters to see everything." } }
                if view() == View::Limits {
                    Limits { app, state, accounts: data.accounts.clone() }
                } else if empty {
                    div { class: "sk-card sk-empty", "No usage yet" }
                } else {
                    Dashboard { data: data.clone(), metric: view(), offset, year: year_value.clone(), day: day(), projects: projects.clone(), matching, compact,
                        on_provider: move |id: String| update_query(state, |q| q.provider_id = if q.provider_id.as_ref() == Some(&id) { None } else { Some(id) }),
                        on_day: move |start: Option<i64>| match start { Some(start) => { day.set(Some(start)); set_day(state, start); } None => pick_range(range()) },
                        on_open: { let mut open = open_request.clone(); move |request| open(request) },
                        on_failed: {
                            let shown = data.report.query.clone();
                            move |_| {
                                let s = state.peek();
                                if let Some(data) = s.current_results().filter(|d| d.report.query == shown) {
                                    let mut query = data.report.query.clone();
                                    query.cursor = None;
                                    failed.set(Some((query, data.source.clone())));
                                }
                            }
                        },
                        on_see_all: move |_| if state.peek().current_results().is_some() {
                            update_query(state, |_| {});
                            listing.set(true);
                        },
                    }
                }
            } else if !pending {
                div { class: "sk-card sk-empty", "Usage not loaded" }
            }
            if let (true, Some(data)) = (compact, data.as_ref()) {
                SkSection { title: "Plan & billing",
                    if data.accounts.is_empty() {
                        p { class: "sk-empty", "No accounts connected" }
                    } else {
                        SkCard {
                            for (key, label, provider, id) in plan_rows.clone() {
                                SkRow { key: "{key}", title: label, meta: provider,
                                    onclick: Some(EventHandler::new(move |_: ()| billing.set(Some(id.clone())))) }
                            }
                        }
                    }
                }
            }
        }
        if let (true, Some(account)) = (compact, opened_account) {
            SettingsModal { title: account.label.clone(), subtitle: provider_name(&account.provider_id), compact: true,
                open: active, on_close: move |_| billing.set(None),
                footer: rsx! {
                    span { class: "grow" }
                    Button { r#type: "button", class: "sk-btn primary", onclick: move |_| billing.set(None), "Done" }
                },
                div { class: "sk-form", PlanBilling { account, now } }
            }
        }
        SettingsModal { title: "Filters", compact, open: active && filtering(), on_close: move |_| filtering.set(false),
            footer: filters_footer,
            div { class: if compact { "sk-grid" } else { "sk-form" },
                div { class: "sk-field", span { "Provider" }
                    Dropdown { value: draft().provider, options: choices(&filter_options.providers, &draft().provider), aria_label: "Provider".to_owned(),
                        on_change: move |value: String| pick(|d, v| d.provider = v, value) }
                }
                div { class: "sk-field", span { "Account" }
                    Dropdown { value: draft().account, options: choices(&filter_options.accounts, &draft().account), aria_label: "Account".to_owned(),
                        on_change: move |value: String| pick(|d, v| d.account = v, value) }
                }
                div { class: "sk-field", span { "Model" }
                    Dropdown { value: draft().model, options: choices(&filter_options.models, &draft().model), aria_label: "Model".to_owned(), searchable: true,
                        on_change: move |value: String| pick(|d, v| d.model = v, value) }
                }
                div { class: "sk-field", span { "Project" }
                    Dropdown { value: draft().project, options: choices(&filter_options.projects, &draft().project), aria_label: "Project".to_owned(),
                        on_change: move |value: String| pick(|d, v| d.project = v, value) }
                }
                div { class: "sk-field", span { "Agent" }
                    Dropdown { value: draft().agent, options: choices(&filter_options.agents, &draft().agent), aria_label: "Agent".to_owned(),
                        on_change: move |value: String| pick(|d, v| d.agent = v, value) }
                }
                div { class: "sk-field", span { "Started by" }
                    Dropdown { value: draft().origin, options: fixed_choices(ORIGINS.iter().map(|e| (e.1, e.2))), aria_label: "Started by".to_owned(),
                        on_change: move |value: String| pick(|d, v| d.origin = v, value) }
                }
                div { class: "sk-field", span { "Result" }
                    Dropdown { value: draft().outcome, options: fixed_choices(OUTCOMES.iter().map(|e| (e.1, e.2))), aria_label: "Result".to_owned(),
                        on_change: move |value: String| pick(|d, v| d.outcome = v, value) }
                }
            }
        }
        if let Some(data) = data.clone() {
            SettingsModal { title: "Requests", large: true, compact,
                subtitle: range_note(&data.report),
                open: active && listing(), on_close: close_list,
                footer: rsx! {
                    if !stale { span { class: "sk-note", "{page_note(page_index, data.requests.requests.len())}" } }
                    span { class: "grow" }
                    Button { r#type: "button", class: "sk-btn", disabled: !matching || page_index == 0,
                        onclick: { let query = data.report.query.clone(); move |_| change_page(state, &query, false) },
                        "Previous"
                    }
                    Button { r#type: "button", class: "sk-btn", disabled: !matching || data.requests.next.is_none(),
                        onclick: { let query = data.report.query.clone(); move |_| change_page(state, &query, true) },
                        "Next"
                    }
                },
                if data.requests.partial {
                    p { class: "sk-note", role: "status", "Some requests could not be read." }
                }
                if stale { p { class: "sk-note", role: "status", "Showing previous results." } }
                if listing() {
                    if let Some(error) = &error { p { class: "sk-alert", role: "alert", "Couldn't load requests. {error}" } }
                }
                div { class: if compact { "sk-card" } else { "sk-plain-list" },
                    for request in data.requests.requests.iter().cloned() {
                        RequestRow { key: "{request.id}", request, offset,
                            on_open: { let mut open = open_request.clone(); move |request| open(request) }
                        }
                    }
                }
            }
        }
        if let Some((scope, _)) = failed().filter(|(scope, source)| {
            active && source.runtime_current() && query.as_ref().is_some_and(|current| {
                let mut current = current.clone();
                current.cursor = None;
                &current == scope
            })
        }) {
            FailedAttempts { app, query: scope, on_close: move |_| failed.set(None),
                on_open: { let mut open = open_request.clone(); move |request| open(request) },
            }
        }
        if let Some((request, offset, _)) = opened().filter(|(_, _, source)| source.runtime_current()) {
            SettingsModal { title: "{request_model(&request)}", subtitle: "{request_when(&request, offset)}", compact, open: active, on_close: move |_| opened.set(None),
                footer: compact.then(|| rsx! {
                    span { class: "grow" }
                    Button { r#type: "button", class: "sk-btn primary", onclick: move |_| opened.set(None), "Done" }
                }),
                RequestDetail { request, projects: projects.clone(), compact }
            }
        }
    }
}

/// Loads a year of daily totals for the calendar, with the page's filters but its own range.
/// The backend answers at most 90 days per report, so the year comes in five parts.
fn use_year(
    app: Signal<AppState>,
    state: Signal<State>,
    active: bool,
) -> Signal<Option<(UsageQuery, run_view::Source, Year)>> {
    let year = use_signal(|| None);
    let generation = use_signal(Edit::default);
    let key = use_memo(move || {
        let s = state.read();
        let a = app.read();
        (
            s.query.as_ref().map(year_query),
            s.refresh.clone(),
            a.auth.binding.clone(),
            a.auth.selection_epoch.clone(),
            a.runtime.selection_epoch.clone(),
        )
    });
    use_effect(use_reactive!(|active| {
        let (query, ..) = key();
        if let (true, Some(query)) = (active, query) {
            load_year(app, year, generation, query);
        }
    }));
    year
}

/// The page's filters with the range, paging and cursor left out, so picking a day or a page
/// does not reload the year.
fn year_query(q: &UsageQuery) -> UsageQuery {
    UsageQuery {
        from: 0,
        until: 0,
        granularity: Granularity::Day,
        cursor: None,
        ..q.clone()
    }
}

pub(super) fn year_parts(start: i64, end: i64) -> Vec<(i64, i64)> {
    let mut parts = Vec::new();
    let mut from = start;
    while from < end {
        let until = (from + 90 * DAY).min(end);
        parts.push((from, until));
        from = until;
    }
    parts
}

fn load_year(
    app: Signal<AppState>,
    mut year: Signal<Option<(UsageQuery, run_view::Source, Year)>>,
    mut generation: Signal<Edit>,
    base: UsageQuery,
) {
    let source = run_view::capture(app);
    let token = Edit::default();
    generation.set(token.clone());
    let now = crate::platform::clock::now_seconds();
    let days = calendar_days(now, base.utc_offset_minutes);
    let (Some(first), Some(last)) = (days.first(), days.last()) else {
        return;
    };
    let parts = year_parts(first.start, last.start + DAY);
    spawn(async move {
        let current =
            || source.runtime_current() && generation.try_peek().is_ok_and(|g| *g == token);
        let Ok(endpoint) = source.connection.endpoint.as_ref() else {
            return;
        };
        let mut loaded = Year::default();
        // Read today first. An unavailable historical part must not erase today's activity.
        for (from, until) in parts.into_iter().rev() {
            if !current() {
                return;
            }
            let mut query = base.clone();
            query.from = from;
            query.until = until;
            let result = endpoint.usage_report(query).await;
            if !current() || year.try_peek().is_err() {
                return;
            }
            if let Ok(report) = result {
                loaded.parts.push((from, until, report.truncated));
                loaded.collection_started_at = loaded
                    .collection_started_at
                    .or(report.collection_started_at);
                loaded.days.extend(
                    report
                        .buckets
                        .into_iter()
                        .map(|b| (b.starts_at, b.statistics)),
                );
                year.set(Some((base.clone(), source.clone(), loaded.clone())));
            }
        }
    });
}

fn project_names(app: Signal<AppState>) -> Vec<(String, String)> {
    app.read()
        .projects
        .registered
        .iter()
        .flat_map(|p| {
            let mut ids = vec![(p.id.clone(), p.label.clone())];
            if let Some(record) = p.record_id {
                ids.push((record.to_string(), p.label.clone()));
            }
            ids
        })
        .collect()
}

fn project_name(projects: &[(String, String)], id: &str) -> String {
    projects
        .iter()
        .find(|(known, _)| known == id)
        .map_or_else(|| id.to_owned(), |(_, label)| label.clone())
}

pub(crate) fn provider_name(id: &str) -> String {
    kanto_contracts::providers::inventory::find_provider(id)
        .map_or_else(|| id.to_owned(), |p| p.label.to_owned())
}

#[derive(Clone, Default)]
struct FilterOptions {
    providers: Vec<(String, String)>,
    accounts: Vec<(String, String)>,
    models: Vec<(String, String)>,
    projects: Vec<(String, String)>,
    agents: Vec<(String, String)>,
}
impl FilterOptions {
    fn new(data: &Shown, projects: &[(String, String)]) -> Self {
        let ids = move |kind: BreakdownKind| {
            data.report
                .breakdowns
                .iter()
                .filter(move |b| b.kind == kind && !b.id.is_empty())
                .map(|b| b.id.clone())
        };
        let mut accounts: Vec<_> = data
            .accounts
            .iter()
            .map(|a| (a.account_id.clone(), a.label.clone()))
            .collect();
        accounts.extend(ids(BreakdownKind::Account).map(|id| (id.clone(), id)));
        let mut project_rows: Vec<_> = projects.to_vec();
        project_rows.extend(ids(BreakdownKind::Project).map(|id| (id.clone(), id)));
        Self {
            providers: ids(BreakdownKind::Provider)
                .chain(data.accounts.iter().map(|a| a.provider_id.clone()))
                .map(|id| (id.clone(), provider_name(&id)))
                .collect(),
            accounts,
            models: ids(BreakdownKind::Model)
                .map(|id| (id.clone(), id))
                .collect(),
            projects: project_rows,
            agents: ids(BreakdownKind::Agent)
                .map(|id| (id.clone(), id))
                .collect(),
        }
    }
}

/// "All" first, then each value once, by label. The chosen value stays listed even when the
/// filtered report no longer mentions it.
fn choices(values: &[(String, String)], current: &str) -> Vec<DropdownOption> {
    let mut seen = BTreeMap::new();
    for (value, label) in values {
        seen.entry(value.clone()).or_insert_with(|| label.clone());
    }
    if !current.is_empty() {
        seen.entry(current.to_owned())
            .or_insert_with(|| current.to_owned());
    }
    let mut rows: Vec<_> = seen.into_iter().collect();
    rows.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    std::iter::once(DropdownOption {
        value: String::new(),
        label: "All".into(),
    })
    .chain(
        rows.into_iter()
            .map(|(value, label)| DropdownOption { value, label }),
    )
    .collect()
}

fn fixed_choices<'a>(values: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<DropdownOption> {
    std::iter::once(DropdownOption {
        value: String::new(),
        label: "All".into(),
    })
    .chain(values.map(|(value, label)| DropdownOption {
        value: value.into(),
        label: label.into(),
    }))
    .collect()
}

fn page_note(page: usize, count: usize) -> String {
    let first = page * 25 + 1;
    if count == 0 {
        "Nothing in this range".into()
    } else {
        format!(
            "{}–{}",
            grouped(first as u64),
            grouped((first + count - 1) as u64)
        )
    }
}

// ---- Figures -----------------------------------------------------------------------------------

/// The cost line in the page's own currency and basis. Unlike currencies, or estimates and bills,
/// are never added together.
fn cost_millionths(stats: &Statistics, basis: Option<&CostTotal>) -> Option<u64> {
    matching_cost(stats, basis).map(|cost| cost.millionths)
}

/// A recorded measurement can be zero. A missing measurement is unknown, even for SDK-only usage.
pub(super) fn figure(stats: &Statistics, metric: View, basis: Option<&CostTotal>) -> Option<f64> {
    match metric {
        View::Tokens => stats.total_tokens.value.map(|v| v as f64),
        _ => cost_millionths(stats, basis).map(|m| m as f64 / 1_000_000.0),
    }
}

pub(super) fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub(crate) fn money(value: f64, currency: &str) -> String {
    if currency != "USD" {
        return format!("{value:.2} {currency}");
    }
    if value > 0.0 && value < 0.01 {
        return "<$0.01".into();
    }
    let cents = (value * 100.0).round() as u64;
    format!("${}.{:02}", grouped(cents / 100), cents % 100)
}

pub(crate) fn compact(value: f64) -> String {
    if value >= 1e9 {
        format!("{:.1}B", value / 1e9)
    } else if value >= 1e6 {
        format!("{:.1}M", value / 1e6)
    } else if value >= 1e3 {
        format!("{:.1}K", value / 1e3)
    } else {
        grouped(value.max(0.0).round() as u64)
    }
}

fn figure_text(value: Option<f64>, metric: View, currency: &str) -> String {
    match value {
        None => "Not reported".into(),
        Some(v) if metric == View::Tokens => compact(v),
        Some(v) => money(v, currency),
    }
}

fn tokens_text(value: Option<u64>) -> String {
    value.map_or_else(|| "—".into(), |v| compact(v as f64))
}

pub(super) fn share_text(share: Option<f64>) -> String {
    match share {
        None => "—".into(),
        Some(s) if s > 0.0 && s < 0.001 => "<0.1%".into(),
        Some(s) => format!("{:.1}%", s * 100.0),
    }
}

fn share_of(value: Option<f64>, total: Option<f64>) -> Option<f64> {
    match (value, total) {
        (Some(v), Some(t)) if t > 0.0 => Some(v / t),
        (Some(_), Some(_)) => Some(0.0),
        _ => None,
    }
}

pub(super) fn axis_text(value: f64, metric: View, currency: &str) -> String {
    if metric == View::Tokens {
        compact(value)
    } else if currency != "USD" {
        format!("{} {currency}", num(value))
    } else if value >= 1000.0 {
        format!("${}", compact(value))
    } else if value.fract() != 0.0 {
        format!("${value:.2}")
    } else {
        format!("${value:.0}")
    }
}

fn outcome_label(outcome: Outcome) -> &'static str {
    OUTCOMES
        .iter()
        .find(|e| e.0 == outcome)
        .map_or("Unknown", |e| e.2)
}

fn origin_label(origin: Origin) -> &'static str {
    ORIGINS
        .iter()
        .find(|e| e.0 == origin)
        .map_or("Other", |e| e.2)
}

fn series_color(index: usize) -> String {
    format!("var(--series-{})", index.min(3) + 1)
}

/// Round the axis top up to 1, 2, 2.5, 5 or 10 times a power of ten.
pub(super) fn nice_top(value: f64) -> f64 {
    if value <= 0.0 || !value.is_finite() {
        return 1.0;
    }
    let power = 10f64.powf(value.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .find(|step| step * power >= value)
        .unwrap_or(10.0);
    step * power
}

/// A number for SVG: at most two decimals, no trailing zeros.
pub(super) fn num(value: f64) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// A smooth path through the points that never overshoots them (monotone cubic).
pub(super) fn smooth_path(points: &[(f64, f64)]) -> String {
    if points.is_empty() {
        return String::new();
    }
    if points.len() < 3 {
        return format!(
            "M{}",
            points
                .iter()
                .map(|(x, y)| format!("{} {}", num(*x), num(*y)))
                .collect::<Vec<_>>()
                .join("L")
        );
    }
    let slopes: Vec<f64> = points
        .windows(2)
        .map(|w| (w[1].1 - w[0].1) / (w[1].0 - w[0].0))
        .collect();
    let last = points.len() - 1;
    let tangents: Vec<f64> = (0..points.len())
        .map(|i| {
            if i == 0 {
                slopes[0]
            } else if i == last {
                slopes[i - 1]
            } else if slopes[i - 1] * slopes[i] <= 0.0 {
                0.0
            } else {
                2.0 / (1.0 / slopes[i - 1] + 1.0 / slopes[i])
            }
        })
        .collect();
    let mut path = format!("M{} {}", num(points[0].0), num(points[0].1));
    for i in 0..last {
        let ((x0, y0), (x1, y1)) = (points[i], points[i + 1]);
        let third = (x1 - x0) / 3.0;
        path.push_str(&format!(
            "C{} {} {} {} {} {}",
            num(x0 + third),
            num(y0 + tangents[i] * third),
            num(x1 - third),
            num(y1 - tangents[i + 1] * third),
            num(x1),
            num(y1)
        ));
    }
    path
}

// ---- Dates (in the report's UTC offset) --------------------------------------------------------

#[derive(Clone, Copy)]
struct Moment {
    year: i64,
    month: usize,
    day: i64,
    /// Monday is 0.
    weekday: usize,
    hour: i64,
    minute: i64,
}

fn moment(unix: i64, offset: i32) -> Moment {
    let local = unix + i64::from(offset) * 60;
    let days = local.div_euclid(DAY);
    let seconds = local.rem_euclid(DAY);
    let (year, month, day) = civil_from_days(days);
    Moment {
        year,
        month: month as usize,
        day,
        weekday: (days + 3).rem_euclid(7) as usize,
        hour: seconds / 3600,
        minute: seconds % 3600 / 60,
    }
}

pub(super) fn day_start(unix: i64, offset: i32) -> i64 {
    let shift = i64::from(offset) * 60;
    (unix + shift).div_euclid(DAY) * DAY - shift
}

/// "Wed, Nov 12".
pub(super) fn day_label(unix: i64, offset: i32) -> String {
    let m = moment(unix, offset);
    format!("{}, {} {}", WEEKDAYS[m.weekday], MONTHS[m.month - 1], m.day)
}

fn short_date(unix: i64, offset: i32) -> String {
    let m = moment(unix, offset);
    format!("{} {}", MONTHS[m.month - 1], m.day)
}

fn clock(unix: i64, offset: i32) -> String {
    let m = moment(unix, offset);
    format!("{:02}:{:02}", m.hour, m.minute)
}

/// Axis label: "NOV 12", or "19:00" by the hour.
fn axis_stamp(unix: i64, hourly: bool, offset: i32) -> String {
    if hourly {
        clock(unix, offset)
    } else {
        short_date(unix, offset).to_uppercase()
    }
}

fn full_stamp(unix: i64, hourly: bool, offset: i32) -> String {
    if hourly {
        format!("{}, {}", short_date(unix, offset), clock(unix, offset))
    } else {
        day_label(unix, offset)
    }
}

/// "19:51" today, "Nov 12 19:51" on other days.
fn when(unix: i64, offset: i32, now: i64) -> String {
    if day_start(unix, offset) == day_start(now, offset) {
        clock(unix, offset)
    } else {
        format!("{} {}", short_date(unix, offset), clock(unix, offset))
    }
}

fn seconds_text(ms: Option<u128>) -> String {
    ms.map_or_else(|| "—".into(), |ms| format!("{:.1}s", ms as f64 / 1000.0))
}

/// "in 3 hours".
pub(super) fn in_time(seconds: i64) -> String {
    let (count, unit) = if seconds < 3600 {
        ((seconds / 60).max(1), "minute")
    } else if seconds < DAY {
        (seconds / 3600, "hour")
    } else {
        (seconds / DAY, "day")
    };
    format!("in {count} {unit}{}", if count == 1 { "" } else { "s" })
}

// ---- Chart -------------------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
pub(super) struct Series {
    pub(super) name: String,
    pub(super) color: String,
    pub(super) values: Vec<Option<f64>>,
}

/// Every bucket start in the range, in the report's offset.
pub(super) fn timeline(query: &UsageQuery) -> Vec<i64> {
    let step = query.granularity.seconds();
    let shift = i64::from(query.utc_offset_minutes) * 60;
    let mut at = (query.from + shift).div_euclid(step) * step - shift;
    let mut times = Vec::new();
    while at < query.until && times.len() < 800 {
        times.push(at);
        at += step;
    }
    times
}

/// Only complete reports can distinguish an idle bucket from missing history.
pub(super) fn series_values(
    report: &UsageReport,
    times: &[i64],
    metric: View,
    basis: Option<&CostTotal>,
) -> Vec<Option<f64>> {
    let buckets: BTreeMap<i64, &Statistics> = report
        .buckets
        .iter()
        .map(|b| (b.starts_at, &b.statistics))
        .collect();
    let step = report.query.granularity.seconds();
    let idle_since = report.collection_started_at.filter(|_| {
        !report.truncated
            && (metric == View::Tokens || cost_millionths(&report.summary, basis).is_some())
    });
    times
        .iter()
        .map(|at| match buckets.get(at) {
            Some(stats) => figure(stats, metric, basis),
            None => idle_since.filter(|start| at + step > *start).map(|_| 0.0),
        })
        .collect()
}

/// Runs of known values; an unknown value breaks the line.
fn segments(values: &[Option<f64>]) -> Vec<Vec<(usize, f64)>> {
    let mut out = Vec::new();
    let mut run = Vec::new();
    for (index, value) in values.iter().enumerate() {
        match value {
            Some(v) => run.push((index, *v)),
            None if !run.is_empty() => out.push(std::mem::take(&mut run)),
            None => {}
        }
    }
    if !run.is_empty() {
        out.push(run);
    }
    out
}

const HEIGHT: f64 = 240.0;
const LEFT: f64 = 52.0;
const RIGHT: f64 = 8.0;
const TOP: f64 = 10.0;
const BASE: f64 = HEIGHT - 24.0;

#[component]
fn Chart(
    title: String,
    times: Vec<i64>,
    series: Vec<Series>,
    hourly: bool,
    metric: View,
    currency: String,
    offset: i32,
) -> Element {
    let mut width = use_signal(|| 640.0_f64);
    let mut hover = use_signal(|| Option::<usize>::None);
    let w = width().max(LEFT + RIGHT + 1.0);
    let n = times.len();
    let peak = nice_top(
        series
            .iter()
            .flat_map(|s| s.values.iter().flatten())
            .fold(0.0, |a: f64, b| a.max(*b)),
    );
    let x = move |i: usize| {
        LEFT + if n < 2 {
            0.0
        } else {
            i as f64 / (n - 1) as f64 * (w - LEFT - RIGHT)
        }
    };
    let y = move |v: f64| BASE - v / peak * (BASE - TOP);
    let step = if n < 2 {
        w - LEFT - RIGHT
    } else {
        (w - LEFT - RIGHT) / (n - 1) as f64
    };
    let ticks: Vec<usize> = if n > 2 {
        vec![0, (n - 1) / 2, n - 1]
    } else {
        (0..n).collect()
    };
    let tick_count = ticks.len();
    let mut lines = Vec::new();
    let mut dots = Vec::new();
    for s in &series {
        for run in segments(&s.values) {
            let points: Vec<(f64, f64)> = run.iter().map(|(i, v)| (x(*i), y(*v))).collect();
            match points.as_slice() {
                [] => {}
                [(x, y)] => dots.push((&s.color, *x, *y)),
                [first, .., last] => {
                    let path = smooth_path(&points);
                    let wash = format!(
                        "{path}L{} {}L{} {}Z",
                        num(last.0),
                        num(BASE),
                        num(first.0),
                        num(BASE)
                    );
                    lines.push((&s.color, path, wash));
                }
            }
        }
    }
    let hovered = hover().filter(|h| *h < n);
    let mut shown: Vec<(String, String, Option<f64>)> = hovered
        .map(|h| {
            series
                .iter()
                .map(|s| {
                    (
                        s.name.clone(),
                        s.color.clone(),
                        s.values.get(h).copied().flatten(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    shown.sort_by(|a, b| b.2.unwrap_or(-1.0).total_cmp(&a.2.unwrap_or(-1.0)));
    let tip = hovered.map(|h| {
        let at = x(h);
        if at > w / 2.0 {
            format!("top:36px;right:{}px", num((w - at + 12.0).max(0.0)))
        } else {
            format!("top:36px;left:{}px", num(at + 12.0))
        }
    });
    rsx! {
        div { class: "sk-plot",
            onresize: move |event: ResizeEvent| if let Ok(size) = event.data().get_border_box_size() { if size.width > 0.0 { width.set(size.width); } },
            h3 { "{title}" }
            svg { style: "width:100%;height:{HEIGHT}px", view_box: "0 0 {num(w)} {HEIGHT}", role: "img", "aria-label": "{title}", tabindex: "0",
                onmouseleave: move |_| hover.set(None),
                onblur: move |_| hover.set(None),
                onkeydown: move |event: KeyboardEvent| {
                    let delta: i64 = match event.key() { Key::ArrowLeft => -1, Key::ArrowRight => 1, _ => return };
                    event.prevent_default();
                    if n > 0 {
                        let at = hover().unwrap_or(n - 1) as i64 + delta;
                        hover.set(Some(at.clamp(0, n as i64 - 1) as usize));
                    }
                },
                for tick in [peak, peak / 2.0, 0.0] {
                    line { class: "grid", x1: "{LEFT}", x2: "{num(w - RIGHT)}", y1: "{num(y(tick))}", y2: "{num(y(tick))}" }
                    text { x: "{LEFT - 8.0}", y: "{num(y(tick) + 4.0)}", text_anchor: "end", "{axis_text(tick, metric, &currency)}" }
                }
                for (index, tick) in ticks.iter().copied().enumerate() {
                    text { x: "{num(x(tick))}", y: "{HEIGHT - 6.0}",
                        text_anchor: if index == 0 { "start" } else if index + 1 == tick_count { "end" } else { "middle" },
                        "{axis_stamp(times[tick], hourly, offset)}"
                    }
                }
                for (color, _, wash) in lines.iter() { path { class: "wash", style: "--series:{color}", d: "{wash}" } }
                for (color, path, _) in lines.iter() { path { class: "line", style: "--series:{color}", d: "{path}" } }
                for (color, x, y) in dots.iter() {
                    circle { style: "--series:{color}", cx: "{num(*x)}", cy: "{num(*y)}", r: "4" }
                }
                if let Some(h) = hovered {
                    line { class: "cross", x1: "{num(x(h))}", x2: "{num(x(h))}", y1: "{TOP}", y2: "{BASE}" }
                    for (name, color, value) in shown.iter() {
                        if let Some(value) = value {
                            circle { key: "{name}", style: "--series:{color}", cx: "{num(x(h))}", cy: "{num(y(*value))}", r: "4" }
                        }
                    }
                }
                for i in 0..n {
                    rect { key: "{i}", class: "hit", x: "{num(x(i) - step / 2.0)}", y: "{TOP}", width: "{num(step.max(1.0))}", height: "{BASE - TOP}",
                        onmouseenter: move |_| hover.set(Some(i)) }
                }
            }
            if let (Some(h), Some(tip)) = (hovered, tip) {
                div { class: "sk-plot-tip", style: "{tip}",
                    strong { "{full_stamp(times[h], hourly, offset)}" }
                    for (name, color, value) in shown.iter() {
                        div { key: "{name}",
                            span { class: "sk-dot", style: "--series:{color}" }
                            span { "{name}" }
                            span { "{figure_text(*value, metric, &currency)}" }
                        }
                    }
                }
            }
            details {
                summary { class: "sk-note", "See the numbers" }
                div { class: "sk-table-wrap", style: "margin-top:8px;max-height:260px;overflow:auto",
                    table { class: "sk-table",
                        thead { tr { th { scope: "col", "When" } for s in series.iter() { th { scope: "col", "{s.name}" } } } }
                        tbody {
                            for (index, time) in times.iter().enumerate() {
                                tr { key: "{time}",
                                    th { scope: "row", "{full_stamp(*time, hourly, offset)}" }
                                    for s in series.iter() { td { "{figure_text(s.values.get(index).copied().flatten(), metric, &currency)}" } }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---- Overview ----------------------------------------------------------------------------------

/// Providers with their totals, largest first. The order picks each provider's colour.
fn provider_rows(
    report: &UsageReport,
    metric: View,
    basis: Option<&CostTotal>,
) -> Vec<(String, Statistics)> {
    let mut rows: Vec<_> = report
        .breakdowns
        .iter()
        .filter(|b| b.kind == BreakdownKind::Provider)
        .map(|b| (b.id.clone(), b.statistics.clone()))
        .collect();
    rows.sort_by(|a, b| {
        let (x, y) = (figure(&a.1, metric, basis), figure(&b.1, metric, basis));
        y.unwrap_or(-1.0)
            .total_cmp(&x.unwrap_or(-1.0))
            .then(a.0.cmp(&b.0))
    });
    rows
}

fn chart_series(
    data: &Shown,
    providers: &[(String, Statistics)],
    times: &[i64],
    metric: View,
    basis: Option<&CostTotal>,
) -> Vec<Series> {
    let mut out: Vec<Series> = providers
        .iter()
        .enumerate()
        .filter_map(|(index, (id, _))| {
            let report = data
                .provider_reports
                .iter()
                .find(|r| r.query.provider_id.as_deref() == Some(id.as_str()))?;
            Some(Series {
                name: provider_name(id),
                color: series_color(index),
                values: series_values(report, times, metric, basis),
            })
        })
        .collect();
    if out.is_empty() {
        out.push(Series {
            name: data
                .report
                .query
                .provider_id
                .as_deref()
                .map_or_else(|| "All".to_owned(), provider_name),
            color: series_color(0),
            values: series_values(&data.report, times, metric, basis),
        });
    }
    out
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Rank {
    pub(super) label: String,
    pub(super) value: Option<f64>,
    pub(super) tokens: Option<u64>,
    pub(super) requests: u64,
    pub(super) color: Option<String>,
}

pub(super) fn rank_rows(
    data: &Shown,
    split: Split,
    metric: View,
    basis: Option<&CostTotal>,
    providers: &[(String, Statistics)],
    projects: &[(String, String)],
) -> Vec<Rank> {
    let report = &data.report;
    let Some(kind) = split.kind() else {
        let offset = report.query.utc_offset_minutes;
        let mut days: BTreeMap<i64, Vec<&Statistics>> = BTreeMap::new();
        for bucket in &report.buckets {
            days.entry(day_start(bucket.starts_at, offset))
                .or_default()
                .push(&bucket.statistics);
        }
        return days
            .into_iter()
            .rev()
            .map(|(start, buckets)| {
                let tokens = buckets
                    .iter()
                    .try_fold(0_u64, |sum, s| sum.checked_add(s.total_tokens.value?));
                Rank {
                    label: short_date(start, offset),
                    value: if metric == View::Tokens {
                        tokens.map(|value| value as f64)
                    } else {
                        buckets
                            .iter()
                            .try_fold(0_u128, |sum, s| {
                                Some(sum + u128::from(cost_millionths(s, basis)?))
                            })
                            .map(|sum| sum as f64 / 1_000_000.0)
                    },
                    tokens,
                    requests: buckets.iter().map(|s| s.logical_requests).sum(),
                    color: None,
                }
            })
            .collect();
    };
    let mut rows: Vec<Rank> = report
        .breakdowns
        .iter()
        .filter(|b| b.kind == kind)
        .map(|b| {
            let account = data
                .accounts
                .iter()
                .find(|a| split == Split::Account && a.account_id == b.id);
            let label = match split {
                _ if b.id.is_empty() => "None".to_owned(),
                Split::Account => account.map_or_else(|| b.id.clone(), |a| a.label.clone()),
                Split::Project => project_name(projects, &b.id),
                _ => b.id.clone(),
            };
            Rank {
                label,
                value: figure(&b.statistics, metric, basis),
                tokens: b.statistics.total_tokens.value,
                requests: b.statistics.logical_requests,
                color: account
                    .and_then(|a| providers.iter().position(|(id, _)| *id == a.provider_id))
                    .map(series_color),
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        b.value
            .unwrap_or(-1.0)
            .total_cmp(&a.value.unwrap_or(-1.0))
            .then(a.label.cmp(&b.label))
    });
    rows
}

#[component]
pub(super) fn Dashboard(
    data: Shown,
    metric: View,
    offset: i32,
    year: Option<Year>,
    day: Option<i64>,
    projects: Vec<(String, String)>,
    #[props(default = true)] matching: bool,
    #[props(default)] compact: bool,
    on_provider: EventHandler<String>,
    on_day: EventHandler<Option<i64>>,
    on_open: EventHandler<LogicalRequest>,
    on_see_all: EventHandler<()>,
    on_failed: EventHandler<()>,
) -> Element {
    let mut split = use_signal(|| Split::Model);
    let selected = use_signal(|| None);
    let report = &data.report;
    let stats = &report.summary;
    let selection = selected.read();
    let basis = selected_cost(&stats.costs, selection.as_ref());
    let currency = basis.map_or("USD", |b| b.currency.as_str()).to_owned();
    let hero = figure(stats, metric, basis);
    let before = data
        .comparison
        .as_ref()
        .and_then(|c| figure(&c.summary, metric, basis));
    let change = hero
        .zip(before)
        .filter(|(_, b)| *b > 0.0)
        .map(|(h, b)| ((h - b) / b * 100.0).round() as i64)
        .map(|change| {
            format!(
                " · {}{}%",
                if change >= 0 { '↑' } else { '↓' },
                change.unsigned_abs()
            )
        })
        .unwrap_or_default();
    // The phone has no hover title, so its line names the cost basis.
    let basis_note = basis
        .filter(|_| compact && metric == View::Cost)
        .map(|b| format!(" · {}", basis_label(b.basis)))
        .unwrap_or_default();
    let hero_title = if metric == View::Cost {
        basis.map(cost_label)
    } else {
        None
    };
    let providers = provider_rows(report, metric, basis);
    let filter = report.query.provider_id.clone();
    let hourly = report.query.granularity == Granularity::Hour;
    let times = timeline(&report.query);
    let series = chart_series(&data, &providers, &times, metric, basis);
    let mut title = format!(
        "{} {}",
        if hourly { "Hourly" } else { "Daily" },
        if metric == View::Tokens {
            "tokens"
        } else {
            "cost"
        }
    );
    let rows = rank_rows(&data, split(), metric, basis, &providers, &projects);
    let total = figure(stats, metric, basis);
    let shares: Vec<Option<f64>> = rows.iter().map(|r| share_of(r.value, total)).collect();
    let top_share = shares.iter().flatten().fold(0.0001_f64, |a, b| a.max(*b));
    let table: Vec<(Rank, String, String)> = rows
        .iter()
        .zip(shares)
        .take(12)
        .map(|(row, share)| {
            let mut bar = format!("width:{}%", num(share.unwrap_or(0.0) / top_share * 100.0));
            if let Some(color) = &row.color {
                bar.push_str(&format!(";--series:{color}"));
            }
            (row.clone(), share_text(share), bar)
        })
        .collect();
    let uncached = stats
        .input
        .value
        .zip(stats.cached_input.value)
        .map(|(input, cached)| input.saturating_sub(cached));
    let split_label = SPLITS
        .iter()
        .find(|s| s.0 == split())
        .map_or("Model", |s| s.1);
    let now = crate::platform::clock::now_seconds();
    rsx! {
        div { class: "sk-usage-top",
            div {
                if metric == View::Cost && stats.costs.len() > 1 {
                    CostSelector { costs: stats.costs.clone(), selected }
                }
                if hero.is_some() {
                    p { class: "sk-hero", title: hero_title, "{figure_text(hero, metric, &currency)}" }
                    p { class: "sk-hero-sub", "{grouped(stats.logical_requests)} requests{basis_note}{change}" }
                }
                for (index, (id, row)) in providers.iter().enumerate() {
                    Button { key: "{id}", r#type: "button",
                        class: if filter.as_ref().is_some_and(|f| f != id) { "sk-legend-row dim" } else { "sk-legend-row" },
                        aria_pressed: (filter.as_deref() == Some(id.as_str())).to_string(),
                        disabled: !matching,
                        onclick: { let id = id.clone(); move |_| on_provider.call(id.clone()) },
                        span { class: "sk-dot", style: "--series:{series_color(index)}" }
                        span { "{provider_name(id)}" }
                        if let Some(value) = figure(row, metric, basis) { b { "{figure_text(Some(value), metric, &currency)}" } }
                        small {
                            if let Some(share) = share_of(figure(row, metric, basis), total) { "{share_text(Some(share))} · " }
                            "{grouped(row.logical_requests)} requests"
                            if metric == View::Cost && row.total_tokens.value.is_some() { " · {tokens_text(row.total_tokens.value)} tokens" }
                        }
                    }
                }
            }
            if series.iter().any(|s| s.values.iter().any(Option::is_some)) {
                Chart { title, times, series, hourly, metric, currency: currency.clone(), offset }
            }
        }
        SkSection { title: "Totals",
            dl { class: "sk-totals",
                if hero.is_none() {
                    div { dt { "Requests" } dd { "{grouped(stats.logical_requests)}" } }
                }
                for (label, value) in [("Processed tokens", stats.total_tokens.value), ("Cached input", stats.cached_input.value), ("Uncached input", uncached), ("Output", stats.output.value)] {
                    if let Some(value) = value { div { key: "{label}", dt { "{label}" } dd { "{tokens_text(Some(value))}" } } }
                }
                if stats.failed > 0 {
                    div { dt { "Failed" } dd {
                        Button { r#type: "button", class: "sk-failed", aria_label: "Show failed attempts",
                            disabled: !matching, onclick: move |_| on_failed.call(()), "{grouped(stats.failed)}" }
                    } }
                }
                if stats.rejected > 0 { div { dt { "Rejected" } dd { "{grouped(stats.rejected)}" } } }
            }
        }
        SkSection { title: "Breakdown",
            actions: rsx! {
                SkSeg { label: "Break down by", labels: SPLITS.map(|s| s.1).to_vec(), selected: SPLITS.iter().position(|s| s.0 == split()),
                    on_change: move |index: usize| split.set(SPLITS[index].0) }
            },
            table { class: "sk-rank",
                thead {
                    tr {
                        th { scope: "col", "#" }
                        th { scope: "col", "{split_label}" }
                        th { scope: "col", if metric == View::Tokens { "Tokens" } else { "Cost" } }
                        th { scope: "col", "Share" }
                        th { scope: "col", class: "wide", if metric == View::Tokens { "Requests" } else { "Tokens" } }
                    }
                }
                tbody {
                    if rows.is_empty() {
                        tr { td { colspan: "5", class: "muted", style: "text-align:center", "Nothing in this range" } }
                    }
                    for (index, (row, share, bar)) in table.into_iter().enumerate() {
                        tr { key: "{index}-{row.label}",
                            td { "{index + 1}" }
                            td {
                                span { class: "sk-rank-name", "{row.label}" }
                                if share != "—" {
                                    span { class: "sk-rank-bar", aria_hidden: "true", style: "{bar}" }
                                }
                            }
                            td { "{figure_text(row.value, metric, &currency)}" }
                            td { class: "muted", "{share}" }
                            td { class: "muted wide",
                                if metric == View::Tokens { "{grouped(row.requests)}" } else { "{tokens_text(row.tokens)}" }
                            }
                        }
                    }
                }
            }
        }
        Activity { year, selected: day, offset, basis: basis.cloned(), on_select: on_day }
        SkSection { title: "Recent requests",
            actions: rsx! {
                if data.requests.requests.len() > 5 || data.requests.next.is_some() {
                    Button { r#type: "button", class: "sk-btn ghost sk-see-all", disabled: !matching, onclick: move |_| on_see_all.call(()), "See all" }
                }
            },
            div { class: "sk-card",
                if data.requests.requests.is_empty() { div { class: "sk-empty", "Nothing in this range" } }
                for request in data.requests.requests.iter().take(5).cloned() {
                    RequestRow { key: "{request.id}", request: request.clone(), offset, now, on_open }
                }
            }
        }
    }
}

// ---- Activity calendar -------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct CalendarDay {
    pub(super) start: i64,
    pub(super) week: usize,
    /// Monday is 0.
    pub(super) weekday: usize,
}

/// Weeks run Monday to Sunday; the first column starts 52 weeks before this week's Monday.
pub(super) fn calendar_days(now: i64, offset: i32) -> Vec<CalendarDay> {
    let today = day_start(now, offset);
    let start = today - (moment(today, offset).weekday as i64 + 52 * 7) * DAY;
    let count = ((today - start) / DAY + 1) as usize;
    (0..count)
        .map(|index| CalendarDay {
            start: start + index as i64 * DAY,
            week: index / 7,
            weekday: index % 7,
        })
        .collect()
}

/// Four steps by quartile of the active days, so one busy day doesn't wash out the rest.
pub(super) fn level_steps(tokens: &[u64]) -> [u64; 3] {
    let mut values: Vec<u64> = tokens.iter().copied().filter(|t| *t > 0).collect();
    values.sort_unstable();
    let last = values.len().saturating_sub(1) as f64;
    [0.25, 0.5, 0.75].map(|share| {
        values
            .get((share * last).floor() as usize)
            .copied()
            .unwrap_or(0)
    })
}

pub(super) fn level(value: u64, steps: [u64; 3]) -> u8 {
    match value {
        0 => 0,
        v if v <= steps[0] => 1,
        v if v <= steps[1] => 2,
        v if v <= steps[2] => 3,
        _ => 4,
    }
}

pub(super) fn activity_level(stats: &Statistics, steps: [u64; 3]) -> u8 {
    let tokens = stats.total_tokens.value.unwrap_or(0);
    level(tokens, steps).max(u8::from(stats.physical_attempts > 0))
}

fn day_note(
    start: i64,
    offset: i32,
    stats: Option<&Statistics>,
    basis: Option<&CostTotal>,
    partial: Option<bool>,
) -> String {
    let date = day_label(start, offset);
    let Some(stats) = stats else {
        return if partial == Some(false) {
            format!("{date} · Nothing")
        } else {
            format!("{date} · No reading")
        };
    };
    let mut text = if let Some(tokens) = stats.total_tokens.value {
        format!("{date} · {} tokens", tokens_text(Some(tokens)))
    } else {
        let requests = stats.logical_requests;
        let unit = if requests == 1 { "request" } else { "requests" };
        format!("{date} · {requests} {unit} · Tokens not reported")
    };
    if partial == Some(true) {
        text.push_str(" · Partial");
    }
    if let (Some(cost), Some(basis)) = (cost_millionths(stats, basis), basis) {
        text.push_str(&format!(
            " · {}",
            money(cost as f64 / 1_000_000.0, &basis.currency)
        ));
    }
    text
}

#[component]
fn Activity(
    year: Option<Year>,
    selected: Option<i64>,
    offset: i32,
    basis: Option<CostTotal>,
    on_select: EventHandler<Option<i64>>,
) -> Element {
    let mut hovered = use_signal(|| Option::<i64>::None);
    let mut focused = use_signal(|| Option::<i64>::None);
    let days = calendar_days(crate::platform::clock::now_seconds(), offset);
    let weeks = days.last().map_or(1, |d| d.week + 1);
    let totals = year.as_ref().map(|y| &y.days);
    let tokens: Vec<u64> = totals
        .into_iter()
        .flat_map(|t| t.values())
        .filter_map(|s| s.total_tokens.value)
        .collect();
    let steps = level_steps(&tokens);
    let cells: Vec<_> = days
        .iter()
        .map(|d| {
            let stats = totals.and_then(|t| t.get(&d.start));
            let partial = year.as_ref().and_then(|y| y.partial(d.start));
            let step = match (partial, stats) {
                (Some(false), None) => Some(0),
                (_, Some(s)) => Some(activity_level(s, steps)),
                _ => None,
            };
            (
                *d,
                step,
                day_note(d.start, offset, stats, basis.as_ref(), partial),
            )
        })
        .collect();
    let months: Vec<(usize, &str)> = days
        .iter()
        .filter(|d| d.weekday == 0 && d.week + 1 < weeks)
        .filter_map(|d| {
            let m = moment(d.start, offset);
            (m.day <= 7).then(|| (d.week, MONTHS[m.month - 1]))
        })
        .collect();
    let first = days.first().map_or(0, |d| d.start);
    let last = days.last().map_or(0, |d| d.start);
    let focusable = focused()
        .or(selected)
        .filter(|s| (first..=last).contains(s))
        .unwrap_or(last);
    let note = match (hovered(), &year) {
        (Some(start), _) => cells
            .iter()
            .find(|c| c.0.start == start)
            .map_or_else(String::new, |c| c.2.clone()),
        (None, Some(year)) => {
            let days = year.days.len();
            let unit = if days == 1 { "day" } else { "days" };
            let partial = if year.parts.iter().any(|(_, _, partial)| *partial) {
                " · Partial results"
            } else {
                ""
            };
            format!("Last 12 months · {days} active {unit}{partial}")
        }
        (None, None) => "Last 12 months".to_owned(),
    };
    rsx! {
        div { class: "sk-usage-activity",
            SkSection { title: "Activity", note: Some(note),
                div { class: "sk-calendar-scroll",
                    div { class: "sk-cal", style: "--weeks:{weeks}",
                        div { class: "sk-cal-months", "aria-hidden": "true",
                            for (week, label) in months { span { key: "{week}", style: "grid-column:{week + 1} / span {4.min(weeks - week)}", "{label}" } }
                        }
                        div { class: "sk-cal-days", "aria-hidden": "true",
                            span { style: "grid-row:1", "Mon" }
                            span { style: "grid-row:3", "Wed" }
                            span { style: "grid-row:5", "Fri" }
                        }
                        div { class: "sk-cal-grid", role: "group", aria_label: "Activity by day for the last year",
                            for (cell, step, label) in cells {
                                Button { key: "{cell.start}", id: "usage-day-{cell.start}", r#type: "button",
                                    class: if selected == Some(cell.start) { "on" } else { "" },
                                    style: "grid-column:{cell.week + 1};grid-row:{cell.weekday + 1}",
                                    "data-level": step.map_or_else(|| "unknown".to_owned(), |level| level.to_string()),
                                    tabindex: if focusable == cell.start { "0" } else { "-1" },
                                    aria_label: "{label}",
                                    aria_pressed: "{selected == Some(cell.start)}",
                                    onmouseenter: move |_| hovered.set(Some(cell.start)),
                                    onpointerleave: move |_| hovered.set(None),
                                    onfocus: move |_| { focused.set(Some(cell.start)); hovered.set(Some(cell.start)); },
                                    onblur: move |_| hovered.set(None),
                                    onkeydown: move |event: KeyboardEvent| {
                                        let delta = match event.key() {
                                            Key::ArrowUp => -DAY,
                                            Key::ArrowDown => DAY,
                                            Key::ArrowLeft => -7 * DAY,
                                            Key::ArrowRight => 7 * DAY,
                                            _ => return,
                                        };
                                        event.prevent_default();
                                        event.stop_propagation();
                                        let target = cell.start + delta;
                                        if (first..=last).contains(&target) {
                                            crate::primitives::focus::request(&format!("usage-day-{target}"));
                                        }
                                    },
                                    onclick: move |_| on_select.call(if selected == Some(cell.start) { None } else { Some(cell.start) }),
                                }
                            }
                        }
                    }
                }
                div { class: "sk-cal-key", "aria-hidden": "true",
                    "Less"
                    for step in 0..5 { i { key: "{step}", "data-level": "{step}" } }
                    "More"
                }
            }
        }
    }
}

// ---- Requests ----------------------------------------------------------------------------------

#[derive(Default)]
struct FailedPage {
    page: Option<RequestPage>,
    cursor: Option<Cursor>,
    previous: Vec<Option<Cursor>>,
    pending: bool,
    error: Option<String>,
}

fn load_failed_page(
    source: run_view::Source,
    mut query: UsageQuery,
    mut state: Signal<FailedPage>,
    direction: Option<bool>,
) {
    let cursor = {
        let shown = state.peek();
        if shown.pending || !source.runtime_current() {
            return;
        }
        match direction {
            Some(true) => {
                let Some(next) = shown.page.as_ref().and_then(|page| page.next.clone()) else {
                    return;
                };
                Some(next)
            }
            Some(false) => {
                let Some(previous) = shown.previous.last() else {
                    return;
                };
                previous.clone()
            }
            None => None,
        }
    };
    query.cursor = cursor.clone();
    state.with_mut(|shown| {
        shown.pending = true;
        shown.error = None;
    });
    spawn(async move {
        let result = match &source.connection.endpoint {
            Ok(endpoint) => endpoint.usage_requests(query).await,
            Err(error) => Err(error.clone()),
        };
        if !source.runtime_current() || state.try_peek().is_err() {
            return;
        }
        state.with_mut(|shown| {
            shown.pending = false;
            match result {
                Ok(page) => {
                    match direction {
                        Some(true) => shown.previous.push(shown.cursor.clone()),
                        Some(false) => {
                            shown.previous.pop();
                        }
                        None => {}
                    }
                    shown.cursor = cursor;
                    shown.page = Some(page);
                }
                Err(error) => shown.error = Some(error.to_string()),
            }
        });
    });
}

fn matches_failed_attempt(attempt: &AttemptView, query: &UsageQuery) -> bool {
    // History expands a matched request to include its failover chain. The count
    // is for failed, non-SDK attempts in scope, not all attempts in that chain.
    !attempt.is_sdk_session()
        && attempt.outcome == Outcome::Failed
        && query.origin.is_none_or(|origin| attempt.origin == origin)
        && [
            (
                query.provider_id.as_deref(),
                Some(attempt.route.provider_id.as_str()),
            ),
            (
                query.account_id.as_deref(),
                Some(attempt.route.account_id.as_str()),
            ),
            (query.pool_id.as_deref(), attempt.route.pool_id.as_deref()),
            (query.alias_id.as_deref(), attempt.route.alias_id.as_deref()),
            (
                query.model_id.as_deref(),
                Some(attempt.route.model_id.as_str()),
            ),
            (query.project_id.as_deref(), attempt.project_id.as_deref()),
            (query.agent_id.as_deref(), attempt.agent_id.as_deref()),
            (query.operation.as_deref(), Some(attempt.operation.as_str())),
        ]
        .into_iter()
        .all(|(filter, value)| filter.is_none() || filter == value)
        && (query.search.is_empty() || {
            // Match SQLite lower(), which folds ASCII only.
            let search = query.search.to_ascii_lowercase();
            attempt
                .route
                .account_label
                .to_ascii_lowercase()
                .contains(&search)
                || attempt
                    .route
                    .model_id
                    .to_ascii_lowercase()
                    .contains(&search)
        })
}

#[component]
fn FailedAttempts(
    app: Signal<AppState>,
    mut query: UsageQuery,
    on_close: EventHandler<()>,
    on_open: EventHandler<LogicalRequest>,
) -> Element {
    query.outcome = Some(Outcome::Failed);
    let offset = query.utc_offset_minutes;
    let source = run_view::capture(app);
    let state = use_signal(FailedPage::default);
    let load = {
        let query = query.clone();
        move |direction| load_failed_page(source.clone(), query.clone(), state, direction)
    };
    use_effect({
        let load = load.clone();
        move || load(None)
    });
    let shown = state.read();
    let next = shown.page.as_ref().is_some_and(|page| page.next.is_some());
    let previous = !shown.previous.is_empty();
    let pending = shown.pending;
    let loaded = shown.page.is_some();
    let error = shown.error.clone();
    let attempts: Vec<_> = shown
        .page
        .iter()
        .flat_map(|page| &page.requests)
        .flat_map(|request| &request.attempts)
        .filter(|attempt| matches_failed_attempt(attempt, &query))
        .cloned()
        .collect();
    rsx! {
        SettingsModal { title: "Failed attempts", large: true, open: true, on_close,
            subtitle: format!("{} to {}", local_datetime(query.from, offset), local_datetime(query.until, offset)),
            footer: rsx! {
                span { class: "grow" }
                Button { r#type: "button", class: "sk-btn", disabled: pending || !previous,
                    onclick: { let load = load.clone(); move |_| load(Some(false)) }, "Previous" }
                Button { r#type: "button", class: "sk-btn", disabled: pending || !next,
                    onclick: { let load = load.clone(); move |_| load(Some(true)) }, "Next" }
            },
            if pending { crate::components::shared::loading::Loading { label: "Loading attempts" } }
            if let Some(error) = error {
                p { class: "sk-alert", role: "alert", "Couldn't load attempts. {error}" }
                if !loaded {
                    Button { r#type: "button", class: "sk-btn", onclick: move |_| load(None), "Retry" }
                }
            }
            if loaded && attempts.is_empty() {
                p { class: "sk-note", "No failed attempts on this page." }
            }
            div { class: "sk-plain-list",
                for attempt in attempts {
                    RequestRow { key: "{attempt.attempt_id}", offset, on_open,
                        request: LogicalRequest { id: attempt.logical_id.clone(), attempts: vec![attempt] } }
                }
            }
        }
    }
}

fn request_model(request: &LogicalRequest) -> String {
    request
        .attempts
        .last()
        .map(|a| a.route.model_id.clone())
        .unwrap_or_default()
}

fn request_when(request: &LogicalRequest, offset: i32) -> String {
    request
        .attempts
        .first()
        .map(|a| when(a.started_at, offset, crate::platform::clock::now_seconds()))
        .unwrap_or_default()
}

/// Time, provider and duration. Costs stay in the detail, grouped by attempt and labeled by basis.
pub(super) fn request_meta(request: &LogicalRequest, offset: i32, now: i64) -> String {
    let (Some(first), Some(last)) = (request.attempts.first(), request.attempts.last()) else {
        return String::new();
    };
    let duration: Option<u128> = request
        .attempts
        .iter()
        .map(|a| a.duration_ms.map(u128::from))
        .sum();
    let mut parts = vec![
        when(first.started_at, offset, now),
        provider_name(&last.route.provider_id),
    ];
    if let Some(kind) = request_kind(request) {
        parts.push(kind.to_owned());
    }
    parts.push(seconds_text(duration));
    parts.join(" · ")
}

#[component]
pub(super) fn RequestRow(
    request: LogicalRequest,
    offset: i32,
    #[props(default = crate::platform::clock::now_seconds())] now: i64,
    on_open: EventHandler<LogicalRequest>,
) -> Element {
    let Some(outcome) = request.attempts.last().map(|a| a.outcome) else {
        return rsx! {};
    };
    let tries = request.attempts.len();
    let sdk_session = request_kind(&request).is_some();
    let meta = request_meta(&request, offset, now);
    let title = request_model(&request);
    rsx! {
        SkRow { title, meta,
            onclick: Some(EventHandler::new(move |_: ()| on_open.call(request.clone()))),
            end: rsx! {
                if tries > 1 && !sdk_session { span { class: "sk-chip", "{tries} tries" } }
                if outcome != Outcome::Succeeded {
                    span { class: if matches!(outcome, Outcome::Failed | Outcome::Rejected) { "sk-chip bad" } else { "sk-chip" }, "{outcome_label(outcome)}" }
                }
            }
        }
    }
}

pub(super) fn attempt_facts(
    attempt: &AttemptView,
    projects: &[(String, String)],
) -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();
    if attempt.outcome != Outcome::Succeeded {
        facts.push(("Result", outcome_label(attempt.outcome).to_owned()));
    }
    let provider = provider_name(&attempt.route.provider_id);
    facts.push((
        "Account",
        if attempt.route.account_label.is_empty() {
            provider
        } else {
            format!("{provider} · {}", attempt.route.account_label)
        },
    ));
    if let Some(agent) = &attempt.agent_id {
        facts.push(("Agent", agent.clone()));
    }
    if let Some(project) = &attempt.project_id {
        facts.push(("Project", project_name(projects, project)));
    }
    facts.push(("Started by", origin_label(attempt.origin).to_owned()));
    facts.push((
        "Time",
        format!(
            "{} · first token {}",
            seconds_text(attempt.duration_ms.map(u128::from)),
            seconds_text(attempt.first_token_ms.map(u128::from))
        ),
    ));
    facts.push((
        "Speed",
        attempt
            .generation_ms
            .filter(|ms| *ms > 0)
            .zip(attempt.tokens.output.filter(|t| *t > 0))
            .map_or_else(
                || "—".to_owned(),
                |(ms, out)| format!("{:.1} tokens/s", out as f64 * 1000.0 / ms as f64),
            ),
    ));
    facts.push((
        "Tokens",
        format!(
            "{} in · {} out · {} cached",
            tokens_text(attempt.tokens.input),
            tokens_text(attempt.tokens.output),
            tokens_text(attempt.tokens.cached_input)
        ),
    ));
    if let Some(value) = attempt.tokens.cache_write {
        facts.push(("Cache write", tokens_text(Some(value))));
    }
    for cost in &attempt.costs {
        facts.push((
            "Cost",
            format!(
                "{} · {}",
                money(cost.millionths as f64 / 1_000_000.0, &cost.currency),
                basis_label(cost.basis)
            ),
        ));
    }
    if let Some(reason) = &attempt.failover_reason {
        facts.push(("Moved because", reason.clone()));
    }
    facts
}

#[component]
pub(super) fn RequestDetail(
    request: LogicalRequest,
    projects: Vec<(String, String)>,
    #[props(default)] compact: bool,
) -> Element {
    let count = request.attempts.len();
    let kind = request_kind(&request);
    if compact {
        // Phone: each try is a card of rows.
        return rsx! {
            div { class: "sk-form",
                if let Some(kind) = kind { p { class: "sk-note", "{kind}" } }
                for (index, attempt) in request.attempts.iter().enumerate() {
                    section { key: "{index}",
                        if count > 1 && kind.is_none() { div { class: "sk-section-head", h2 { "Try {index + 1}" } } }
                        SkCard {
                            for (label, value) in attempt_facts(attempt, &projects) {
                                SkRow { title: label.to_owned(), end: rsx! { span { class: "sk-note", "{value}" } } }
                            }
                        }
                    }
                }
            }
        };
    }
    rsx! {
        div { class: "sk-form",
            if let Some(kind) = kind { p { class: "sk-note", "{kind}" } }
            for (index, attempt) in request.attempts.iter().enumerate() {
                if index > 0 { hr { class: "sk-divider" } }
                if count > 1 && kind.is_none() { div { class: "sk-section-head", h2 { "Try {index + 1}" } } }
                for (label, value) in attempt_facts(attempt, &projects) {
                    div { class: "sk-inline", span { "{label}" } span { class: "sk-note", "{value}" } }
                }
            }
        }
    }
}

// ---- Plan & billing (phone) --------------------------------------------------------------------

/// One plan window as the phone's row shows it: its label, when it resets and how much is used.
pub(super) fn plan_window(window: &Window, now: i64) -> (String, String, Option<f64>) {
    let (percent, _) = window_meter(window, "", now);
    let meta = window
        .reset_at
        .as_deref()
        .and_then(parse_timestamp)
        .filter(|at| *at > now)
        .map_or_else(
            || "Not started".to_owned(),
            |at| format!("Resets {}", in_time(at - now)),
        );
    (window.label.clone(), meta, percent)
}

/// The rows under "Billing": balances, budgets and spend, as (title, line, value).
pub(super) fn billing_rows(
    payg: &kanto_contracts::providers::payg::Snapshot,
) -> Vec<(String, &'static str, String, String)> {
    let mut rows = Vec::new();
    for balance in &payg.balances {
        let line = if balance.available <= 0.0 {
            "No balance left"
        } else {
            ""
        };
        rows.push((
            balance.label.clone(),
            "usage",
            line.to_owned(),
            money(balance.available, &balance.currency),
        ));
    }
    for budget in &payg.budgets {
        rows.push((
            budget.label.clone(),
            "calendar",
            format!(
                "{} of {} budget",
                money(budget.used, &budget.currency),
                money(budget.limit, &budget.currency)
            ),
            format!(
                "{} left",
                money(budget.remaining.max(0.0), &budget.currency)
            ),
        ));
    }
    for spend in &payg.spend {
        rows.push((
            spend.label.clone(),
            "usage",
            String::new(),
            money(spend.amount, &spend.currency),
        ));
    }
    rows
}

/// The phone's Plan & billing sheet for one account: its plan windows, then what it bills.
#[component]
fn PlanBilling(account: AccountUsage, now: i64) -> Element {
    use kanto_contracts::providers::payg;
    let usage = account.cached_usage.as_ref().map(|view| &view.usage);
    let snapshot = usage.and_then(|usage| match &usage.subscription_quota {
        Status::Available(snapshot) => Some(snapshot),
        Status::Unavailable => None,
    });
    let windows: Vec<_> = snapshot
        .map(|snapshot| {
            snapshot
                .windows
                .iter()
                .map(|w| plan_window(w, now))
                .collect()
        })
        .unwrap_or_default();
    let billing = usage
        .and_then(|usage| match &usage.payg {
            payg::Status::Available(snapshot) => Some(billing_rows(snapshot)),
            payg::Status::Unavailable => None,
        })
        .unwrap_or_default();
    let plan = snapshot
        .and_then(|s| s.plan.clone())
        .or(account.plan.clone());
    let title = plan.map_or_else(|| "Usage".to_owned(), |plan| format!("{plan} plan"));
    if windows.is_empty() && billing.is_empty() {
        return rsx! { p { class: "sk-note", "Usage isn't available for this account." } };
    }
    let billing_title = if windows.is_empty() {
        title.clone()
    } else {
        "Billing".to_owned()
    };
    rsx! {
        if !windows.is_empty() {
            SkSection { title: title.clone(),
                SkCard {
                    for (label, meta, percent) in windows {
                        SkRow { key: "{label}", title: label.clone(), icon: "gauge".to_owned(), meta,
                            end: rsx! {
                                if let Some(percent) = percent {
                                    span { class: "sk-meter", style: "width:120px;padding:0;border:0",
                                        progress { aria_label: "{label}", max: "100", value: "{percent:.0}" }
                                    }
                                    span { class: "sk-value", "{percent:.0}%" }
                                }
                            } }
                    }
                }
            }
        }
        if !billing.is_empty() {
            SkSection { title: billing_title,
                SkCard {
                    for (title, icon, meta, value) in billing {
                        SkRow { key: "{title}", title, icon: icon.to_owned(), meta, end: rsx! { strong { "{value}" } } }
                    }
                }
            }
        }
    }
}

// ---- Limits ------------------------------------------------------------------------------------

/// "34% used" and "68 of 100 requests left · Resets in 3 hours", from what the provider reported.
pub(super) fn meter(window: &MeasuredWindow, now: i64) -> (Option<f64>, String) {
    window_meter(&window.window, &window.unit, now)
}

fn window_meter(w: &Window, unit: &str, now: i64) -> (Option<f64>, String) {
    let percent = w
        .used_percent
        .filter(|p| p.is_finite())
        .or_else(|| {
            w.used
                .zip(w.limit)
                .filter(|(_, limit)| *limit > 0.0)
                .map(|(used, limit)| used / limit * 100.0)
        })
        .map(|p| p.clamp(0.0, 100.0));
    let amount = |v: f64| {
        if v.fract() == 0.0 && v >= 0.0 {
            grouped(v as u64)
        } else {
            format!("{v:.1}")
        }
    };
    let mut parts = Vec::new();
    if let (Some(left), Some(limit)) = (w.remaining, w.limit) {
        let unit = if unit.is_empty() {
            String::new()
        } else {
            format!(" {unit}")
        };
        parts.push(format!("{} of {}{unit} left", amount(left), amount(limit)));
    }
    if let Some(at) = w
        .reset_at
        .as_deref()
        .and_then(parse_timestamp)
        .filter(|at| *at > now)
    {
        parts.push(format!("Resets {}", in_time(at - now)));
    }
    (percent, parts.join(" · "))
}

#[component]
fn Limits(app: Signal<AppState>, state: Signal<State>, accounts: Vec<AccountUsage>) -> Element {
    let (busy, message) = {
        let s = state.read();
        (s.reset_busy, s.reset_message.clone())
    };
    let now = crate::platform::clock::now_seconds();
    rsx! {
        section { aria_label: "Current limits",
            if accounts.is_empty() {
                div { class: "sk-card sk-empty", "No providers" }
            } else {
                div { class: "sk-page", style: "gap:8px",
                    if let Some(message) = message { p { class: "sk-note", role: "status", "{message}" } }
                    for account in accounts {
                        LimitCard { key: "{account.provider_id}/{account.account_id}", app, state, account: account.clone(), now, busy }
                    }
                }
            }
        }
    }
}

#[component]
fn LimitCard(
    app: Signal<AppState>,
    state: Signal<State>,
    account: AccountUsage,
    now: i64,
    busy: bool,
) -> Element {
    let mut history = use_signal(|| false);
    let mut confirm = use_signal(|| false);
    let name = provider_name(&account.provider_id);
    let quota = account.quota.clone();
    let meta = account.label.clone();
    // Shown when the provider reports saved resets; the backend spends the one that expires first.
    let saved = quota
        .as_ref()
        .filter(|q| q.benefits.is_some() || q.available_reset_count.is_some())
        .map(|q| {
            let mut left = q
                .benefits
                .iter()
                .flatten()
                .filter(|b| b.available && b.expires_at.is_none_or(|at| at > now))
                .filter_map(|b| {
                    saved_reset_kind(&b.affected_windows)
                        .map(|kind| (b.id.clone(), kind, b.expires_at))
                })
                .collect::<Vec<_>>();
            left.sort_by_key(|(_, _, at)| at.unwrap_or(i64::MAX));
            left
        });
    let show_resets = saved.is_some() || !account.reset_history.is_empty();
    let saved = saved.unwrap_or_default();
    let offset = crate::platform::clock::utc_offset_minutes(now);
    let when =
        move |at: i64| crate::features::workspace::dashboard::today::day_and_time(at, now, offset);
    let first_kind = saved.first().map(|(_, kind, _)| *kind);
    let stale = quota
        .as_ref()
        .is_some_and(|q| now < q.observed_at || now >= q.fresh_until);
    let blocked = !stale
        && quota
            .as_ref()
            .is_some_and(|q| q.ordinary_usage_allowed == Some(false));
    let capacity = account.passive_quota.as_ref().or(quota.as_ref());
    let capacity_stale = capacity.is_some_and(|q| now < q.observed_at || now >= q.fresh_until);
    let supported = matches!(&account.reset_support, ResetSupport::Supported { .. });
    let check = reset_to_check(&state.read(), &app.read(), &account);
    let ready = reset_ready(&account, now)
        && !app
            .read()
            .auth
            .owner_identity()
            .is_some_and(|owner| pending_reset(&state.read(), &owner, &account).is_some());
    let cached = account.cached_usage.as_ref().and_then(|sample| {
        let Status::Available(quota) = &sample.usage.subscription_quota else {
            return None;
        };
        (!quota.windows.is_empty()).then_some((sample.cached_at, &quota.windows))
    });
    let cached =
        cached.filter(|(at, _)| capacity.is_none_or(|q| capacity_stale && *at >= q.observed_at));
    let meters: Vec<(String, Option<f64>, String)> = if let Some((_, windows)) = cached {
        windows
            .iter()
            .map(|w| {
                let (percent, note) = window_meter(w, "", now);
                (w.label.clone(), percent, note)
            })
            .collect()
    } else {
        capacity
            .into_iter()
            .flat_map(|q| &q.windows)
            .map(|m| {
                let (percent, note) = meter(m, now);
                (m.window.label.clone(), percent, note)
            })
            .collect()
    };
    let last_reading = cached
        .map(|(at, _)| at)
        .or_else(|| capacity.filter(|_| capacity_stale).map(|q| q.observed_at));
    rsx! {
        div { class: "sk-card", aria_label: "{name} {account.label} limits",
            SkRow { title: name.clone(), meta,
                end: rsx! {
                    if blocked { span { class: "sk-chip bad", "Blocked" } }
                    if stale || capacity_stale { span { class: "sk-chip warn", "Out of date" } }
                    if supported {
                        Button { r#type: "button", class: "sk-btn", disabled: busy || !account.enabled,
                            onclick: { let account = account.clone(); move |_| check_allowance(app, state, account.clone()) },
                            "Check allowance"
                        }
                    }
                    if let Some(operation) = check {
                        Button { r#type: "button", class: "sk-btn", disabled: busy,
                            onclick: move |_| check_outcome(app, state, operation.clone()), "Check outcome" }
                    }
                }
            }
            if let Some(at) = last_reading {
                p { class: "sk-note", "Last reading {local_datetime(at, 0)} UTC" }
            }
            for (label, percent, note) in meters {
                div { class: "sk-meter",
                    div { class: "sk-meter-head",
                        span { "{label}" }
                        if let Some(percent) = percent { span { "{percent:.0}% used" } }
                    }
                    if let Some(percent) = percent {
                        progress { max: "100", value: "{percent:.0}", aria_label: "{label}: {percent:.0} percent used" }
                    }
                    if !note.is_empty() { small { "{note}" } }
                }
            }
            if show_resets {
                div { class: "sk-row qc-resets",
                    div { class: "sk-row-text",
                        span { class: "sk-row-title", "Saved resets" }
                        span { class: "sk-row-meta", "Each restores the 5-hour limit, the weekly limit or both, once" }
                    }
                    div { class: "sk-row-end",
                        div { class: "sk-seg", role: "tablist", aria_label: "Saved resets",
                            Button { r#type: "button", role: "tab", class: if !history() { "on" } else { "" },
                                aria_selected: (!history()).to_string(), onclick: move |_| history.set(false), "Available {saved.len()}" }
                            Button { r#type: "button", role: "tab", class: if history() { "on" } else { "" },
                                aria_selected: history().to_string(), onclick: move |_| history.set(true), "History" }
                        }
                    }
                }
                if !history() {
                    for (index, (id, kind, expires)) in saved.iter().cloned().enumerate() {
                        SkRow { key: "{id}", title: saved_reset_name(Some(kind)),
                            meta: expires.map(|at| format!("Expires {}", when(at))).unwrap_or_default(),
                            end: rsx! {
                                if index == 0 && ready {
                                    Button { r#type: "button", class: "sk-btn", disabled: busy, onclick: move |_| confirm.set(true), "Use reset" }
                                }
                            } }
                    }
                    if saved.is_empty() { p { class: "sk-empty-line", "None left" } }
                } else {
                    for used in account.reset_history.iter().cloned() {
                        SkRow { key: "{used.operation_id}", title: saved_reset_name(used.kind), meta: format!("Used {}", when(used.used_at)) }
                    }
                    if account.reset_history.is_empty() { p { class: "sk-empty-line", "None used yet" } }
                }
            }
        }
        crate::primitives::motion::Presented { open: confirm() && ready,
            if let Some(kind) = first_kind.filter(|_| confirm() && ready) {
                crate::features::dialogs::ConfirmSettingsActionDialog {
                    title: format!("Use a {}?", saved_reset_name(Some(kind)).to_lowercase()),
                    description: format!(
                        "It restores {} of {name} · {} now. Each reset can be used once.",
                        if kind == SavedResetKind::Full { "the 5-hour and weekly limits" } else { "the 5-hour limit" },
                        account.label,
                    ),
                    action: "Use reset".to_owned(),
                    on_cancel: move |_| confirm.set(false),
                    on_confirm: {
                        let account = account.clone();
                        move |_| {
                            confirm.set(false);
                            use_reset(app, state, account.clone());
                        }
                    },
                }
            }
        }
    }
}

/// The same window mapping the backend records for a spent reset.
fn saved_reset_kind(windows: &[String]) -> Option<SavedResetKind> {
    match windows {
        [one] if one == "primary" => Some(SavedResetKind::Session),
        [one, two]
            if (one == "primary" && two == "secondary")
                || (one == "secondary" && two == "primary") =>
        {
            Some(SavedResetKind::Full)
        }
        _ => None,
    }
}

fn saved_reset_name(kind: Option<SavedResetKind>) -> String {
    match kind {
        Some(SavedResetKind::Full) => "Full reset",
        Some(SavedResetKind::Session) => "5-hour reset",
        None => "Saved reset",
    }
    .to_owned()
}
