//! Usage on the dashboard, after the crisp mock: what each provider account
//! has left (a tile per account whose limits reset, pay-as-you-go accounts in
//! one strip), then what was used this week at API prices, split by provider,
//! with a usual day as a line. The accounts are the attention owner's read
//! (it reads them again on account events); the week is read when the
//! dashboard shows, when the day turns and when runs settle.
use super::{Board, Glyph, ReadOwner};
use crate::{
    features::{quota_usage, run_view},
    primitives::controls::{Button, Div, Section},
};
use dioxus::prelude::*;
use kanto_client::{
    connection::ClientError,
    providers::usage_reporting::{DailyProviderCostsConnection, UsageReportingConnection},
};
use kanto_contracts::providers::{
    payg, quota,
    usage::reporting::{
        AccountUsage, Bucket, CostBasis, CostTotal, DailyProviderCost, DailyProviderCostQuery,
        Granularity, UsageQuery,
    },
};
use kanto_frontend_shared::presentation::relative_time::parse_timestamp;

/// Days in the Used card, today last.
pub(crate) const WEEK: usize = 7;
/// A balance under this many units of its currency reads low.
const LOW_BALANCE: f64 = 5.0;
const MINUTE: i64 = 60;
const HOUR: i64 = 3_600;
const DAY: i64 = 86_400;

/// How a limit stands: fine, nearly used (90% used is the server's low mark),
/// or used up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Ok,
    Low,
    Out,
}

impl Level {
    fn of(left: u8) -> Self {
        match left {
            0 => Self::Out,
            1..=10 => Self::Low,
            _ => Self::Ok,
        }
    }
    pub(crate) fn attr(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Low => "low",
            Self::Out => "out",
        }
    }
}

/// One limit that resets: what is left of it, in whole percent.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Limit {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) left: u8,
    /// Unix seconds; unset while the window hasn't started.
    pub(crate) reset_at: Option<i64>,
}

impl Limit {
    pub(crate) fn level(&self) -> Level {
        Level::of(self.left)
    }
}

/// What a pay-as-you-go account has to spend.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Spend {
    /// A spending cap: what is left of it.
    Budget {
        left: f64,
        limit: f64,
        currency: String,
        period: payg::SpendPeriod,
    },
    Balance {
        left: f64,
        currency: String,
    },
}

/// One provider account on the dashboard.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Account {
    pub(crate) provider_id: String,
    pub(crate) account_id: String,
    /// The provider's name.
    pub(crate) name: String,
    /// The account and its plan.
    pub(crate) sub: String,
    /// Limits that reset, the one that runs out first first.
    pub(crate) limits: Vec<Limit>,
    pub(crate) spend: Option<Spend>,
    /// Saved resets the provider holds for this account.
    pub(crate) saved_resets: u64,
}

impl Account {
    pub(crate) fn tightest(&self) -> Option<&Limit> {
        self.limits.first()
    }
    pub(crate) fn level(&self) -> Level {
        if let Some(limit) = self.tightest() {
            return limit.level();
        }
        match &self.spend {
            Some(Spend::Budget { left, limit, .. }) => Level::of(percent_left(*left, *limit)),
            Some(Spend::Balance { left, .. }) if *left <= 0.0 => Level::Out,
            Some(Spend::Balance { left, .. }) if *left < LOW_BALANCE => Level::Low,
            _ => Level::Ok,
        }
    }
    /// The big number: what is left.
    pub(crate) fn figure(&self) -> String {
        if let Some(limit) = self.tightest() {
            return format!("{}%", limit.left);
        }
        match &self.spend {
            Some(Spend::Budget { left, currency, .. } | Spend::Balance { left, currency }) => {
                quota_usage::money_text(left.max(0.0), currency)
            }
            None => String::new(),
        }
    }
    /// The meter's fill in percent; none for a plain balance.
    pub(crate) fn fill(&self) -> Option<u8> {
        if let Some(limit) = self.tightest() {
            return Some(limit.left);
        }
        match &self.spend {
            Some(Spend::Budget { left, limit, .. }) => Some(percent_left(*left, *limit)),
            _ => None,
        }
    }
    /// The wide tile's line under the meter.
    pub(crate) fn note(&self, now: i64) -> String {
        if let Some(limit) = self.tightest() {
            let mut parts = vec![limit.label.clone()];
            if let Some(at) = limit.reset_at {
                parts.push(format!("resets {}", reset_text(at, now)));
            }
            if limit.level() != Level::Ok && self.saved_resets > 0 {
                parts.push(format!("{} saved resets", self.saved_resets));
            }
            return parts.join(" · ");
        }
        match &self.spend {
            Some(Spend::Budget {
                limit, currency, ..
            }) => format!("left of {}", quota_usage::money_text(*limit, currency)),
            _ => "left".into(),
        }
    }
    /// The phone row's line under the figure.
    pub(crate) fn phone_note(&self, now: i64) -> String {
        if let Some(limit) = self.tightest() {
            return match limit.reset_at {
                Some(at) => format!("{} · resets {}", limit.label, reset_text(at, now)),
                None => limit.label.clone(),
            };
        }
        match &self.spend {
            Some(Spend::Budget {
                limit,
                currency,
                period,
                ..
            }) => {
                let cap = quota_usage::money_text(*limit, currency);
                match period_text(period) {
                    Some(period) => format!("of {cap} {period}"),
                    None => format!("of {cap}"),
                }
            }
            _ => "Pay as you go".into(),
        }
    }
}

fn period_text(period: &payg::SpendPeriod) -> Option<&'static str> {
    match period {
        payg::SpendPeriod::Daily => Some("today"),
        payg::SpendPeriod::Weekly => Some("this week"),
        payg::SpendPeriod::Monthly => Some("this month"),
        payg::SpendPeriod::BillingCycle => Some("this cycle"),
        payg::SpendPeriod::Lifetime | payg::SpendPeriod::Unknown => None,
    }
}

fn percent_left(left: f64, limit: f64) -> u8 {
    if !(limit > 0.0) || !left.is_finite() {
        return 0;
    }
    (left / limit * 100.0).round().clamp(0.0, 100.0) as u8
}

/// What is left of one window, from what the provider reported; none when it
/// reported neither a percent nor amounts.
fn limit_of(window: &quota::Window) -> Option<Limit> {
    let used = window
        .used_percent
        .filter(|p| p.is_finite())
        .or_else(|| {
            window
                .used
                .zip(window.limit)
                .filter(|(_, limit)| *limit > 0.0)
                .map(|(used, limit)| used / limit * 100.0)
        })
        .or_else(|| {
            window
                .remaining
                .zip(window.limit)
                .filter(|(_, limit)| *limit > 0.0)
                .map(|(left, limit)| 100.0 - left / limit * 100.0)
        })?;
    if !used.is_finite() {
        return None;
    }
    Some(Limit {
        id: window.id.clone(),
        label: window.label.clone(),
        left: (100.0 - used).round().clamp(0.0, 100.0) as u8,
        reset_at: window.reset_at.as_deref().and_then(parse_timestamp),
    })
}

/// The accounts that report something left, in the server's order. Off
/// accounts and ones that report no limit and no balance are left out.
pub(crate) fn accounts(rows: &[AccountUsage]) -> Vec<Account> {
    rows.iter()
        .filter(|row| row.enabled)
        .filter_map(account)
        .collect()
}

fn account(row: &AccountUsage) -> Option<Account> {
    let snapshot = row.passive_quota.as_ref().or(row.quota.as_ref());
    let cached = row.cached_usage.as_ref().map(|view| &view.usage);
    let plan_quota = cached.and_then(|usage| match &usage.subscription_quota {
        quota::Status::Available(snapshot) => Some(snapshot),
        quota::Status::Unavailable => None,
    });
    let mut limits: Vec<Limit> = match snapshot.filter(|s| !s.windows.is_empty()) {
        Some(snapshot) => snapshot
            .windows
            .iter()
            .filter_map(|measured| limit_of(&measured.window))
            .collect(),
        None => plan_quota
            .map(|plan| plan.windows.iter().filter_map(limit_of).collect())
            .unwrap_or_default(),
    };
    // The one that runs out first: the least left, and of two alike the one
    // that resets later.
    limits.sort_by(|a, b| {
        a.left
            .cmp(&b.left)
            .then(b.reset_at.unwrap_or(0).cmp(&a.reset_at.unwrap_or(0)))
    });
    let spend = cached.and_then(|usage| match &usage.payg {
        payg::Status::Available(snapshot) => spend_of(snapshot),
        payg::Status::Unavailable => None,
    });
    if limits.is_empty() && spend.is_none() {
        return None;
    }
    let plan = row
        .plan
        .clone()
        .or_else(|| plan_quota.and_then(|plan| plan.plan.clone()));
    let sub = [Some(row.label.clone()), plan]
        .into_iter()
        .flatten()
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    Some(Account {
        provider_id: row.provider_id.clone(),
        account_id: row.account_id.clone(),
        name: quota_usage::provider_name(&row.provider_id),
        sub,
        limits,
        spend,
        saved_resets: snapshot
            .and_then(|snapshot| snapshot.available_reset_count)
            .unwrap_or(0),
    })
}

fn spend_of(snapshot: &payg::Snapshot) -> Option<Spend> {
    if let Some(budget) = snapshot
        .budgets
        .iter()
        .find(|budget| budget.limit.is_finite() && budget.limit > 0.0)
    {
        return Some(Spend::Budget {
            left: (budget.limit - budget.used).max(0.0),
            limit: budget.limit,
            currency: budget.currency.clone(),
            period: budget.period.clone(),
        });
    }
    snapshot
        .balances
        .iter()
        .find(|balance| balance.available.is_finite())
        .map(|balance| Spend::Balance {
            left: balance.available,
            currency: balance.currency.clone(),
        })
}

/// When a limit starts over: "now", "in 42m", "in 3h 20m", then the day and
/// time ("Thu 9:00"), then the date ("Nov 21").
pub(crate) fn reset_text(at: i64, now: i64) -> String {
    let gap = at - now;
    if gap <= MINUTE {
        return "now".into();
    }
    if gap < HOUR {
        return format!("in {}m", gap / MINUTE);
    }
    if gap < DAY {
        let minutes = gap % HOUR / MINUTE;
        return if minutes > 0 {
            format!("in {}h {minutes}m", gap / HOUR)
        } else {
            format!("in {}h", gap / HOUR)
        };
    }
    let offset = i64::from(crate::platform::clock::utc_offset_minutes(at)) * MINUTE;
    let local = at + offset;
    let days = local.div_euclid(DAY);
    let clock = local.rem_euclid(DAY);
    if gap < 7 * DAY {
        const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        let weekday = WEEKDAYS[(days + 3).rem_euclid(7) as usize];
        return format!("{weekday} {}:{:02}", clock / HOUR, clock % HOUR / MINUTE);
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (_, month, day) = kanto_frontend_shared::presentation::relative_time::civil_from_days(days);
    format!("{} {day}", MONTHS[(month as usize).saturating_sub(1) % 12])
}

/// One day in the Used card. Money is in millionths of a US dollar at API
/// prices (the API estimate, or the API price of a subscription request).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Day {
    /// Local midnight, unix seconds.
    pub(crate) start: i64,
    pub(crate) cost: u64,
    /// What the day had cost by the time of day it is now, so today is set
    /// against like for like.
    pub(crate) by_now: u64,
    /// Provider-reported tokens; none when no request reported any.
    pub(crate) tokens: Option<u64>,
    /// Cost per provider: the same providers in the same order every day,
    /// the biggest over the week first.
    pub(crate) parts: Vec<(String, u64)>,
}

/// What a cost list adds up to at API prices, in US dollars.
fn api_price(costs: &[CostTotal]) -> u64 {
    costs
        .iter()
        .filter(|cost| {
            cost.currency == "USD"
                && matches!(
                    cost.basis,
                    CostBasis::EstimatedApi | CostBasis::SubscriptionApiEquivalent
                )
        })
        .map(|cost| cost.millionths)
        .sum()
}

/// The local midnights of the week ending on `today`, oldest first.
pub(crate) fn week(today: i64) -> Vec<i64> {
    let mut starts = vec![today];
    for _ in 1..WEEK {
        let next = starts[0];
        starts.insert(0, crate::platform::clock::local_day_start(next - 1));
    }
    starts
}

/// Which of the week's days a time falls on.
fn day_index(starts: &[i64], at: i64) -> Option<usize> {
    let index = starts.iter().rposition(|start| *start <= at)?;
    let end = starts
        .get(index + 1)
        .copied()
        .unwrap_or_else(|| crate::platform::clock::local_day_end(starts[index]));
    (at < end).then_some(index)
}

/// The week from the server's daily cost per provider (cost and its split)
/// and an hourly report (tokens, and each day's cost by this time of day).
pub(crate) fn used_days(
    costs: &[DailyProviderCost],
    buckets: &[Bucket],
    starts: &[i64],
    now: i64,
) -> Vec<Day> {
    let mut days: Vec<Day> = starts
        .iter()
        .map(|start| Day {
            start: *start,
            ..Day::default()
        })
        .collect();
    let mut providers: Vec<(String, u64)> = Vec::new();
    let mut by_day: Vec<(usize, String, u64)> = Vec::new();
    for row in costs {
        // A daily row starts at midnight by the query's fixed offset; two
        // hours in lands on the right local day across a clock change.
        let Some(index) = day_index(starts, row.starts_at + 2 * HOUR) else {
            continue;
        };
        let cost = api_price(&row.costs);
        days[index].cost += cost;
        by_day.push((index, row.provider_id.clone(), cost));
        match providers.iter_mut().find(|(id, _)| *id == row.provider_id) {
            Some((_, total)) => *total += cost,
            None => providers.push((row.provider_id.clone(), cost)),
        }
    }
    providers.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for day in &mut days {
        day.parts = providers.iter().map(|(id, _)| (id.clone(), 0)).collect();
    }
    for (index, provider, cost) in by_day {
        if let Some(part) = days[index].parts.iter_mut().find(|(id, _)| *id == provider) {
            part.1 += cost;
        }
    }
    let clock = now - starts.last().copied().unwrap_or(now);
    for bucket in buckets {
        let Some(index) = day_index(starts, bucket.starts_at) else {
            continue;
        };
        let day = &mut days[index];
        if let Some(tokens) = bucket.statistics.total_tokens.value {
            day.tokens = Some(day.tokens.unwrap_or(0) + tokens);
        }
        if bucket.starts_at - day.start < clock {
            day.by_now += api_price(&bucket.statistics.costs);
        }
    }
    days
}

/// A usual day: the mean of the earlier days that had any use (`by_now`: up
/// to this time of day). None when there is nothing to compare with.
pub(crate) fn usual_day(days: &[Day], by_now: bool) -> Option<u64> {
    let earlier: Vec<&Day> = days
        .split_last()
        .map(|(_, rest)| rest.iter().filter(|day| day.cost > 0).collect())
        .unwrap_or_default();
    if earlier.is_empty() {
        return None;
    }
    let sum: u64 = earlier
        .iter()
        .map(|day| if by_now { day.by_now } else { day.cost })
        .sum();
    Some(sum / earlier.len() as u64)
}

/// Today so far against a usual day by this time, in plain words; none when
/// there is no usual day yet.
pub(crate) fn versus_usual(cost: u64, usual_by_now: Option<u64>) -> Option<String> {
    let usual = usual_by_now.filter(|usual| *usual > 0)? as f64;
    let change = ((cost as f64 - usual) / usual * 100.0).round() as i64;
    if change.abs() < 10 {
        return Some("About usual for this time".into());
    }
    let way = if change > 0 { "more" } else { "less" };
    Some(format!("{}% {way} than usual by now", change.abs()))
}

/// Dollars at API prices.
pub(crate) fn dollars(millionths: u64) -> String {
    quota_usage::money_text(millionths as f64 / 1_000_000.0, "USD")
}

/// "1.2M tokens".
pub(crate) fn tokens_text(tokens: Option<u64>) -> Option<String> {
    tokens.map(|tokens| format!("{} tokens", quota_usage::compact_count(tokens as f64)))
}

/// A provider's series colour, by its place in the week. The phone palette
/// has no series tokens, so each falls back to the dark hue.
pub(crate) fn series(index: usize) -> &'static str {
    match index {
        0 => "var(--series-1, #3987e5)",
        1 => "var(--series-2, #d95926)",
        2 => "var(--series-3, #199e70)",
        _ => "var(--series-4, #c98500)",
    }
}

/// The weekday's one letter under a bar.
pub(crate) fn narrow_weekday(start: i64) -> &'static str {
    const LETTERS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
    let offset = i64::from(crate::platform::clock::utc_offset_minutes(start)) * MINUTE;
    // Noon, so a clock change never moves the day.
    let days = (start + 12 * HOUR + offset).div_euclid(DAY);
    LETTERS[(days + 3).rem_euclid(7) as usize]
}

/// "Used today", "Used yesterday", "Used Mon".
pub(crate) fn used_title(start: i64, today: i64) -> String {
    if start == today {
        return "Used today".into();
    }
    if week(today).get(WEEK - 2) == Some(&start) {
        return "Used yesterday".into();
    }
    const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let offset = i64::from(crate::platform::clock::utc_offset_minutes(start)) * MINUTE;
    let days = (start + 12 * HOUR + offset).div_euclid(DAY);
    format!("Used {}", WEEKDAYS[(days + 3).rem_euclid(7) as usize])
}

pub(crate) fn logo(provider_id: &str) -> &'static str {
    kanto_contracts::providers::inventory::find_provider(provider_id)
        .map(|provider| provider.logo_svg)
        .unwrap_or(kanto_contracts::providers::metadata::UNKNOWN_PROVIDER_LOGO_SVG)
}

/// What the Usage section shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Usage {
    /// `None` until the accounts are read.
    pub(crate) accounts: Option<Vec<Account>>,
    /// Some provider account is connected, though none may report a limit.
    pub(crate) connected: bool,
    /// The week, today last; `None` until it is read.
    pub(crate) days: Option<Vec<Day>>,
    /// Local midnight today.
    pub(crate) today: i64,
}

impl Usage {
    /// Anything was spent this week.
    pub(crate) fn used(&self) -> bool {
        self.days
            .as_ref()
            .is_some_and(|days| days.iter().any(|day| day.cost > 0))
    }
}

async fn read_week(
    source: &run_view::Source,
    starts: &[i64],
    now: i64,
    offset: i32,
) -> Result<Vec<Day>, ClientError> {
    source.revalidate_retained().await?;
    let endpoint = source.retained_endpoint()?;
    let from = starts[0];
    let until = now.max(from + 1);
    let costs = DailyProviderCostQuery {
        from,
        until,
        utc_offset_minutes: offset,
    };
    let report = UsageQuery {
        from,
        until,
        granularity: Granularity::Hour,
        utc_offset_minutes: offset,
        provider_id: None,
        account_id: None,
        pool_id: None,
        alias_id: None,
        model_id: None,
        project_id: None,
        agent_id: None,
        operation: None,
        origin: None,
        outcome: None,
        search: String::new(),
        cursor: None,
        page_size: 1,
    };
    let (costs, report) = futures_util::try_join!(
        endpoint.daily_provider_costs(costs),
        endpoint.usage_report(report)
    )?;
    Ok(used_days(&costs.rows, &report.buckets, starts, now))
}

/// The Usage section's data. A failed read keeps what was shown and says
/// nothing; the next settle reads again.
pub(crate) fn use_usage(board: Board) -> Usage {
    let app = board.app;
    let mut week_read = use_signal(|| None::<(ReadOwner, i64, Vec<Day>)>);
    let mut turn = use_signal(|| 0_u64);
    use_effect(move || {
        let owner = (board.owner)();
        let today = (board.day)();
        let _ = (board.settled)();
        if !(board.visible)() || owner.0.is_none() {
            return;
        }
        let now = *board.now.peek();
        let offset = *board.offset.peek();
        let source = run_view::capture(app);
        let ask = turn.peek().wrapping_add(1);
        turn.set(ask);
        spawn(async move {
            let starts = week(today);
            let Ok(days) = read_week(&source, &starts, now, offset).await else {
                return;
            };
            if *turn.peek() != ask || !source.runtime_current() {
                return;
            }
            week_read.set(Some((owner, today, days)));
        });
    });
    let owner = (board.owner)();
    let today = (board.day)();
    let rows = board.live.resets.accounts();
    let accounts = rows.as_deref().map(accounts);
    let connected = rows.as_ref().is_some_and(|rows| !rows.is_empty());
    let days = week_read
        .read()
        .as_ref()
        .filter(|(read_for, read_day, _)| *read_for == owner && *read_day == today)
        .map(|(_, _, days)| days.clone());
    Usage {
        accounts,
        connected,
        days,
        today,
    }
}

fn open_usage() {
    dioxus::router::navigator().push(crate::routes::AppRoute::SettingsSection {
        section: "quota-usage".into(),
    });
}

fn open_providers() {
    dioxus::router::navigator().push(crate::routes::AppRoute::SettingsSection {
        section: "providers".into(),
    });
}

/// The wide dashboard's Usage section.
#[component]
pub(crate) fn DesktopUsage(usage: Usage, now: i64) -> Element {
    let pointed = use_signal(|| None::<usize>);
    let Some(accounts) = usage.accounts.clone() else {
        return rsx! {};
    };
    let used = usage.used();
    let (limited, prepaid): (Vec<Account>, Vec<Account>) = accounts
        .into_iter()
        .partition(|account| !account.limits.is_empty());
    let empty = limited.is_empty() && prepaid.is_empty();
    rsx! {
        Section { class: "dash-section", aria_label: "Usage",
            h2 { class: "dash-label", "Usage" }
            if empty {
                Button { r#type: "button", class: "dash-connect", onclick: move |_| open_providers(),
                    if usage.connected { "These accounts don’t report a limit" } else { "Connect an account" }
                    Glyph { name: "right", size: 14 }
                }
            } else {
                Div { class: if used { "dash-usage" } else { "dash-usage alone" },
                    Div { class: "dash-left",
                        if !limited.is_empty() {
                            Div { class: "dash-accounts",
                                for account in limited {
                                    LimitTile { key: "{account.provider_id}/{account.account_id}", account: account.clone(), now }
                                }
                            }
                        }
                        if !prepaid.is_empty() {
                            Div { class: "dash-card dash-prepaid",
                                for account in prepaid {
                                    PayTile { key: "{account.provider_id}/{account.account_id}", account: account.clone(), now }
                                }
                            }
                        }
                    }
                    if used {
                        if let Some(days) = usage.days.clone() {
                            UsedCard { days, today: usage.today, pointed }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn LimitTile(account: Account, now: i64) -> Element {
    let figure = account.figure();
    let note = account.note(now);
    let fill = account.fill().unwrap_or(0);
    let label = format!("{}, {}: {figure} left. {note}", account.name, account.sub);
    let rest: Vec<Limit> = account.limits.iter().skip(1).cloned().collect();
    rsx! {
        Button { r#type: "button", class: "dash-card dash-account", "data-level": account.level().attr(),
            aria_label: "{label}", onclick: move |_| open_usage(),
            span { class: "dash-account-head",
                crate::features::provider_settings::ProviderLogo { logo_svg: logo(&account.provider_id) }
                strong { "{account.name}" }
            }
            span { class: "dash-account-sub", "{account.sub}" }
            span { class: "dash-figure", b { "{figure}" } i { "left" } }
            span { class: "dash-meter", i { style: "width:{fill}%" } }
            span { class: "dash-account-note", "{note}" }
            for limit in rest {
                span { key: "{limit.id}", class: "dash-window", "data-level": limit.level().attr(),
                    span { "{limit.label}" }
                    span { class: "dash-meter thin", i { style: "width:{limit.left}%" } }
                    span { "{limit.left}% left" }
                }
            }
        }
    }
}

#[component]
fn PayTile(account: Account, now: i64) -> Element {
    let figure = account.figure();
    let note = account.note(now);
    let label = format!("{}, {}: {figure} {note}", account.name, account.sub);
    rsx! {
        Button { r#type: "button", class: "dash-pay", "data-level": account.level().attr(),
            aria_label: "{label}", onclick: move |_| open_usage(),
            span { class: "dash-account-head",
                crate::features::provider_settings::ProviderLogo { logo_svg: logo(&account.provider_id) }
                strong { "{account.name}" }
            }
            span { class: "dash-account-sub", "{account.sub}" }
            span { class: "dash-figure small", b { "{figure}" } i { "{note}" } }
            if let Some(fill) = account.fill() {
                span { class: "dash-meter thin", i { style: "width:{fill}%" } }
            }
        }
    }
}

/// Bar heights and the usual line, as a share of the tallest.
pub(crate) fn scale(days: &[Day]) -> (Option<u64>, u64) {
    let usual = usual_day(days, false);
    let peak = days
        .iter()
        .map(|day| day.cost)
        .chain(usual)
        .max()
        .filter(|peak| *peak > 0)
        .unwrap_or(1);
    (usual, peak)
}

#[component]
fn UsedCard(days: Vec<Day>, today: i64, mut pointed: Signal<Option<usize>>) -> Element {
    let Some(last) = days.len().checked_sub(1) else {
        return rsx! {};
    };
    let (usual, peak) = scale(&days);
    let at = pointed().filter(|index| *index <= last).unwrap_or(last);
    let shown = days[at].clone();
    let title = used_title(shown.start, today);
    let money = dollars(shown.cost);
    let versus = if pointed().is_none() {
        versus_usual(shown.cost, usual_day(&days, true))
    } else {
        None
    };
    let note = tokens_text(shown.tokens)
        .into_iter()
        .chain(versus)
        .collect::<Vec<_>>()
        .join(" · ");
    let label = match tokens_text(shown.tokens) {
        Some(tokens) => format!("{title}: {money} at API prices, {tokens}. Open Usage."),
        None => format!("{title}: {money} at API prices. Open Usage."),
    };
    let legend: Vec<(usize, String, u64)> = shown
        .parts
        .iter()
        .enumerate()
        .filter(|(_, (_, cost))| *cost >= 5_000)
        .map(|(index, (id, cost))| (index, quota_usage::provider_name(id), *cost))
        .collect();
    rsx! {
        Button { r#type: "button", class: "dash-card dash-used", aria_label: "{label}", onclick: move |_| open_usage(),
            span { class: "dash-used-title", "{title}" }
            span { class: "dash-figure", b { "{money}" } i { "at API prices" } }
            span { class: "dash-account-note", "{note}" }
            span { class: "dash-bars", role: "presentation", onpointerleave: move |_| pointed.set(None),
                if let Some(usual) = usual {
                    span { class: "dash-usual", style: "bottom:calc(18px + (100% - 18px) * {usual as f64 / peak as f64})", i { "usual" } }
                }
                for (index, day) in days.iter().cloned().enumerate() {
                    span { key: "{day.start}", role: "presentation",
                        class: if index == at { if index == last { "dash-bar on today" } else { "dash-bar on" } } else if index == last { "dash-bar today" } else { "dash-bar" },
                        onpointerenter: move |_| pointed.set(Some(index)),
                        span { class: "dash-stack", style: "height:calc((100% - 18px) * {day.cost as f64 / peak as f64})",
                            for (part, (id, cost)) in day.parts.iter().cloned().enumerate().filter(|(_, (_, cost))| *cost > 0) {
                                i { key: "{id}", style: "flex-grow:{cost};background:{series(part)}" }
                            }
                        }
                        small { "{narrow_weekday(day.start)}" }
                    }
                }
            }
            span { class: "dash-legend",
                for (index, name, cost) in legend {
                    span { key: "{name}", i { style: "background:{series(index)}" } span { "{name}" } b { "{dollars(cost)}" } }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::{
        quota::{MeasuredWindow, Period, SubjectSnapshot, Window, WindowKind},
        usage::{reporting::*, ProviderUsage, ProviderUsageView},
    };

    const MONDAY: i64 = 1_763_942_400; // 2025-11-24 00:00 UTC, a Monday

    fn usd(millionths: u64, basis: CostBasis) -> CostTotal {
        CostTotal {
            currency: "USD".into(),
            basis,
            millionths,
            reported: 1,
            attempts: 1,
        }
    }

    fn cost_row(starts_at: i64, provider: &str, millionths: u64) -> DailyProviderCost {
        DailyProviderCost {
            starts_at,
            provider_id: provider.into(),
            observed_attempts: 1,
            costs: vec![usd(millionths, CostBasis::EstimatedApi)],
        }
    }

    fn hour(starts_at: i64, millionths: u64, tokens: u64) -> Bucket {
        Bucket {
            starts_at,
            statistics: Statistics {
                total_tokens: Measurement {
                    value: Some(tokens),
                    reported: 1,
                    attempts: 1,
                },
                costs: vec![usd(millionths, CostBasis::SubscriptionApiEquivalent)],
                ..Statistics::default()
            },
        }
    }

    fn window(id: &str, label: &str, used: f64, reset_at: Option<&str>) -> MeasuredWindow {
        MeasuredWindow {
            window: Window {
                id: id.into(),
                label: label.into(),
                kind: WindowKind::Requests,
                period: Period::Weekly,
                used: None,
                limit: None,
                remaining: None,
                used_percent: Some(used),
                reset_at: reset_at.map(str::to_owned),
                breakdown: Vec::new(),
            },
            unit: "requests".into(),
            semantics: "used".into(),
            model_ids: Vec::new(),
            operation: None,
        }
    }

    fn row(provider: &str, label: &str) -> AccountUsage {
        AccountUsage {
            account_id: format!("{provider}-1"),
            provider_id: provider.into(),
            label: label.into(),
            enabled: true,
            plan: None,
            quota: None,
            passive_quota: None,
            cached_usage: None,
            unpriced_credit_quantity: None,
            reset_support: ResetSupport::Unavailable {
                reason: "none".into(),
                evidence: None,
            },
            latest_reset: None,
            reset_history: Vec::new(),
        }
    }

    fn with_windows(
        mut account: AccountUsage,
        windows: Vec<MeasuredWindow>,
        resets: u64,
    ) -> AccountUsage {
        account.quota = Some(SubjectSnapshot {
            provider_id: account.provider_id.clone(),
            account_id: account.account_id.clone(),
            verified_subject: None,
            revision: 1,
            observed_at: MONDAY,
            observed_at_millis: None,
            fresh_until: MONDAY + 600,
            source: "test".into(),
            ordinary_usage_allowed: Some(true),
            windows,
            benefits: None,
            available_reset_count: Some(resets),
        });
        account
    }

    fn with_payg(mut account: AccountUsage, snapshot: payg::Snapshot) -> AccountUsage {
        account.cached_usage = Some(ProviderUsageView {
            provider_id: account.provider_id.clone(),
            account_id: account.account_id.clone(),
            usage: ProviderUsage {
                subscription_quota: quota::Status::Unavailable,
                payg: payg::Status::Available(snapshot),
            },
            cached_at: MONDAY,
        });
        account
    }

    #[test]
    fn the_week_is_seven_local_midnights_ending_today() {
        let starts = week(MONDAY + 6 * DAY);
        assert_eq!(starts.len(), WEEK);
        assert_eq!(starts[0], MONDAY);
        assert!(starts.windows(2).all(|pair| pair[1] - pair[0] == DAY));
    }

    #[test]
    fn days_split_cost_by_provider_biggest_first_and_count_today_by_now() {
        let starts = week(MONDAY + 6 * DAY);
        let today = starts[6];
        let now = today + 10 * HOUR;
        let rows = [
            cost_row(starts[0], "opencode", 1_000_000),
            cost_row(starts[0], "codex", 3_000_000),
            cost_row(today, "codex", 2_000_000),
        ];
        // Monday: one request at 9:00 and one at 15:00; today one at 9:00.
        let buckets = [
            hour(starts[0] + 9 * HOUR, 1_500_000, 100),
            hour(starts[0] + 15 * HOUR, 2_500_000, 300),
            hour(today + 9 * HOUR, 2_000_000, 50),
        ];
        let days = used_days(&rows, &buckets, &starts, now);
        assert_eq!(days[0].cost, 4_000_000);
        assert_eq!(
            days[0].parts,
            vec![
                (String::from("codex"), 3_000_000),
                (String::from("opencode"), 1_000_000)
            ]
        );
        assert_eq!(days[0].tokens, Some(400));
        // Monday by 10:00 had only the 9:00 request.
        assert_eq!(days[0].by_now, 1_500_000);
        assert_eq!(
            days[6].parts,
            vec![
                (String::from("codex"), 2_000_000),
                (String::from("opencode"), 0)
            ]
        );
        assert_eq!(
            days[3].tokens, None,
            "a day with no requests has no token count"
        );
        assert_eq!(days[3].cost, 0);
        assert_eq!(usual_day(&days, false), Some(4_000_000));
        assert_eq!(usual_day(&days, true), Some(1_500_000));
        assert_eq!(
            versus_usual(days[6].cost, usual_day(&days, true)).as_deref(),
            Some("33% more than usual by now")
        );
        let (usual, peak) = scale(&days);
        assert_eq!((usual, peak), (Some(4_000_000), 4_000_000));
    }

    #[test]
    fn provider_bills_are_not_api_prices() {
        let starts = week(MONDAY + 6 * DAY);
        let mut billed = cost_row(starts[6], "openai", 9_000_000);
        billed.costs = vec![
            usd(9_000_000, CostBasis::ProviderBilled),
            CostTotal {
                currency: "EUR".into(),
                ..usd(5_000_000, CostBasis::EstimatedApi)
            },
        ];
        let days = used_days(&[billed], &[], &starts, starts[6] + HOUR);
        assert_eq!(days[6].cost, 0);
    }

    #[test]
    fn usual_words_need_an_earlier_day_and_ten_percent() {
        assert_eq!(versus_usual(5, None), None);
        assert_eq!(versus_usual(5, Some(0)), None);
        assert_eq!(
            versus_usual(1_050_000, Some(1_000_000)).as_deref(),
            Some("About usual for this time")
        );
        assert_eq!(
            versus_usual(500_000, Some(1_000_000)).as_deref(),
            Some("50% less than usual by now")
        );
        assert_eq!(usual_day(&[Day::default()], false), None);
    }

    #[test]
    fn an_account_shows_the_limit_that_runs_out_first() {
        let account = with_windows(
            row("codex", "work@example.com"),
            vec![
                window("week", "Weekly", 40.0, Some("2025-11-27T09:00:00Z")),
                window("5h", "5-hour", 95.4, Some("2025-11-24T02:30:00Z")),
            ],
            2,
        );
        let shown = accounts(&[account]);
        let tile = &shown[0];
        assert_eq!(tile.figure(), "5%");
        assert_eq!(tile.level(), Level::Low);
        assert_eq!(tile.fill(), Some(5));
        assert_eq!(
            tile.note(MONDAY),
            "5-hour · resets in 2h 30m · 2 saved resets"
        );
        assert_eq!(tile.phone_note(MONDAY), "5-hour · resets in 2h 30m");
        assert_eq!(tile.limits[1].left, 60);
        assert_eq!(tile.sub, "work@example.com");
    }

    #[test]
    fn pay_as_you_go_reads_its_budget_else_its_balance() {
        let budget = with_payg(
            row("openai", "api"),
            payg::Snapshot {
                budgets: vec![payg::Budget {
                    id: "b".into(),
                    label: "Monthly".into(),
                    currency: "USD".into(),
                    limit: 50.0,
                    used: 38.0,
                    remaining: 12.0,
                    period: payg::SpendPeriod::Monthly,
                }],
                ..payg::Snapshot::default()
            },
        );
        let balance = with_payg(
            row("deepseek", "key"),
            payg::Snapshot {
                balances: vec![payg::Balance {
                    id: "c".into(),
                    label: "Credit".into(),
                    currency: "USD".into(),
                    available: 3.5,
                    cash: None,
                    granted: None,
                    credit_limit: None,
                    outstanding: None,
                }],
                ..payg::Snapshot::default()
            },
        );
        let mut off = with_payg(row("mistral", "off"), payg::Snapshot::default());
        off.enabled = false;
        let shown = accounts(&[budget, balance, row("anthropic", "none"), off]);
        assert_eq!(
            shown.len(),
            2,
            "no limit, no balance and off accounts stay out"
        );
        assert_eq!(shown[0].figure(), "$12.00");
        assert_eq!(shown[0].note(MONDAY), "left of $50.00");
        assert_eq!(shown[0].phone_note(MONDAY), "of $50.00 this month");
        assert_eq!(shown[0].fill(), Some(24));
        assert_eq!(shown[1].figure(), "$3.50");
        assert_eq!(shown[1].level(), Level::Low);
        assert_eq!(shown[1].fill(), None);
        assert_eq!(shown[1].phone_note(MONDAY), "Pay as you go");
    }

    #[test]
    fn reset_times_read_short() {
        assert_eq!(reset_text(MONDAY + 30, MONDAY), "now");
        assert_eq!(reset_text(MONDAY + 42 * MINUTE, MONDAY), "in 42m");
        assert_eq!(reset_text(MONDAY + 3 * HOUR, MONDAY), "in 3h");
        assert_eq!(reset_text(MONDAY + 3 * DAY + 9 * HOUR, MONDAY), "Thu 9:00");
        assert_eq!(reset_text(MONDAY + 27 * DAY, MONDAY), "Dec 21");
    }

    #[test]
    fn bars_are_named_by_weekday_and_the_card_by_day() {
        assert_eq!(narrow_weekday(MONDAY), "M");
        assert_eq!(narrow_weekday(MONDAY + 5 * DAY), "S");
        let today = MONDAY + 6 * DAY;
        assert_eq!(used_title(today, today), "Used today");
        assert_eq!(used_title(today - DAY, today), "Used yesterday");
        assert_eq!(used_title(MONDAY, today), "Used Mon");
    }

    #[component]
    fn Host(usage: Usage) -> Element {
        rsx! { DesktopUsage { usage, now: MONDAY } }
    }

    fn render(usage: Usage) -> String {
        let mut dom = VirtualDom::new_with_props(Host, HostProps { usage });
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn the_section_shows_tiles_and_the_week() {
        let starts = week(MONDAY + 6 * DAY);
        let days = used_days(
            &[
                cost_row(starts[5], "codex", 2_000_000),
                cost_row(starts[6], "codex", 1_000_000),
            ],
            &[hour(starts[6] + HOUR, 1_000_000, 1_200_000)],
            &starts,
            starts[6] + 2 * HOUR,
        );
        let tile = with_windows(
            row("codex", "work"),
            vec![window("5h", "5-hour", 20.0, None)],
            0,
        );
        let html = render(Usage {
            accounts: Some(accounts(&[tile])),
            connected: true,
            days: Some(days),
            today: starts[6],
        });
        assert!(html.contains("aria-label=\"Usage\""));
        assert!(html.contains("dash-account"));
        assert!(html.contains("<b>80%</b>"));
        assert!(html.contains("Used today"));
        assert!(html.contains("$1.00"));
        assert!(html.contains("1.2M tokens"));
        assert_eq!(html.matches("dash-stack").count(), WEEK);
        assert!(!html.contains("dash-usage alone"));
    }

    #[test]
    fn no_account_with_a_limit_links_to_providers() {
        let html = render(Usage {
            accounts: Some(Vec::new()),
            connected: false,
            days: None,
            today: MONDAY,
        });
        assert!(html.contains("Connect an account"));
        let html = render(Usage {
            accounts: Some(Vec::new()),
            connected: true,
            days: None,
            today: MONDAY,
        });
        assert!(html.contains("These accounts don’t report a limit"));
        assert!(
            !render(Usage::default()).contains("Usage"),
            "nothing shows until the accounts are read"
        );
    }
}
