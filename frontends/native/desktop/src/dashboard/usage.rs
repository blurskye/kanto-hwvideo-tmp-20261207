//! The dashboard's Usage section: what each provider account has left, and what the last seven
//! days cost at API prices, as the mock's account tiles and Used card.
use super::{data::MachineUsage, Dashboard, DashboardEvent};
use crate::{
    session::Session,
    settings::catalog::Page,
    single_line::SingleLine,
    theme::{px, Theme},
};
use chrono::{Datelike, Days, Local, NaiveDate, TimeZone, Timelike};
use gpui::{div, prelude::*, relative, svg, AnyElement, ClickEvent, Context, FontWeight, Hsla};
use kanto_contracts::providers::{
    inventory::find_provider,
    payg,
    quota::Window,
    usage::reporting::{
        AccountUsage, CostBasis, CostTotal, DailyProviderCostQuery, DailyProviderCosts,
    },
};

/// How a limit stands: fine, nearly used (the server's low mark is 90% used) or used up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Level {
    Ok,
    Low,
    Out,
}

pub(super) fn level_of(left: u8) -> Level {
    if left == 0 {
        Level::Out
    } else if left <= 10 {
        Level::Low
    } else {
        Level::Ok
    }
}

/// What a window has left, 0 to 100, from whichever figures the provider reports.
pub(super) fn left_of(window: &Window) -> Option<u8> {
    let finite = |value: Option<f64>| value.filter(|value| value.is_finite());
    let used = match (
        finite(window.used_percent),
        finite(window.remaining),
        finite(window.used),
        finite(window.limit).filter(|limit| *limit > 0.),
    ) {
        (Some(percent), ..) => percent,
        (None, Some(remaining), _, Some(limit)) => 100. - remaining / limit * 100.,
        (None, None, Some(used), Some(limit)) => used / limit * 100.,
        _ => return None,
    };
    Some((100. - used).round().clamp(0., 100.) as u8)
}

/// When a limit starts over: now, in 40m, in 2h 5m, Tue 9:00, then the date.
pub(super) fn reset_text(at: i64, now: i64) -> String {
    let gap = at - now;
    if gap <= 60 {
        return "now".into();
    }
    if gap < 3600 {
        return format!("in {}m", gap / 60);
    }
    if gap < 86_400 {
        let minutes = gap % 3600 / 60;
        return match minutes {
            0 => format!("in {}h", gap / 3600),
            _ => format!("in {}h {minutes}m", gap / 3600),
        };
    }
    let Some(local) = Local.timestamp_opt(at, 0).single() else {
        return String::new();
    };
    if gap < 7 * 86_400 {
        format!(
            "{} {}:{:02}",
            local.format("%a"),
            local.hour(),
            local.minute()
        )
    } else {
        local.format("%b %-d").to_string()
    }
}

/// One account tile: its tightest window large, the others small under it.
#[derive(Debug, PartialEq)]
pub(super) struct Tile {
    pub machine: String,
    pub provider: String,
    pub name: String,
    pub sub: String,
    pub left: u8,
    pub level: Level,
    pub note: String,
    pub rest: Vec<(String, u8)>,
}

/// Accounts that report a limit, the least left first. The same account signed in on two
/// machines is one tile; a machine other than this computer is named after the provider.
pub(super) fn tiles(machines: &[(&str, &str, &[AccountUsage])], now: i64) -> Vec<Tile> {
    let mut seen = std::collections::HashSet::new();
    let mut tiles = Vec::new();
    for &(machine, machine_name, accounts) in machines {
        for account in accounts.iter().filter(|account| account.enabled) {
            let Some(reading) = account.passive_quota.as_ref().or(account.quota.as_ref()) else {
                continue;
            };
            let mut windows: Vec<_> = reading
                .windows
                .iter()
                .filter_map(|measured| Some((&measured.window, left_of(&measured.window)?)))
                .collect();
            if windows.is_empty()
                || !seen.insert((account.provider_id.clone(), account.label.clone()))
            {
                continue;
            }
            let reset = |window: &Window| {
                window
                    .reset_at
                    .as_deref()
                    .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                    .map(|at| at.timestamp())
            };
            // The window that runs out first; of two alike, the one that resets later.
            windows.sort_by_key(|(window, left)| (*left, std::cmp::Reverse(reset(window))));
            let (tightest, left) = windows[0];
            let level = level_of(left);
            let saved = reading.available_reset_count.filter(|count| *count > 0);
            let note = [
                Some(tightest.label.clone()),
                reset(tightest).map(|at| format!("resets {}", reset_text(at, now))),
                saved
                    .filter(|_| level != Level::Ok)
                    .map(|count| format!("{count} saved resets")),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
            let label = provider_label(&account.provider_id);
            tiles.push(Tile {
                machine: machine.to_owned(),
                provider: account.provider_id.clone(),
                name: match machine {
                    super::LOCAL => label.to_owned(),
                    _ => format!("{label} · {machine_name}"),
                },
                sub: [Some(account.label.as_str()), account.plan.as_deref()]
                    .into_iter()
                    .flatten()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
                left,
                level,
                note,
                rest: windows[1..]
                    .iter()
                    .map(|(window, left)| (window.label.clone(), *left))
                    .collect(),
            });
        }
    }
    tiles.sort_by_key(|tile| tile.left);
    tiles
}

/// Under this much left, a balance is low; at nothing it is out.
const LOW_BALANCE: f64 = 5.;

/// A pay-as-you-go account in the shared strip: its budget left, else its balance.
#[derive(Debug, PartialEq)]
pub(super) struct Prepaid {
    pub machine: String,
    pub provider: String,
    pub name: String,
    pub sub: String,
    pub figure: String,
    pub note: String,
    /// What is left of a budget; a plain balance has no meter.
    pub fill: Option<u8>,
    pub level: Level,
}

/// An amount as the mock writes dollars, $18.40; another currency keeps its code.
fn amount(value: f64, currency: &str) -> String {
    let value = value.max(0.);
    if currency.eq_ignore_ascii_case("USD") {
        money((value * 1_000_000.).round() as u64)
    } else {
        format!("{value:.2} {currency}")
    }
}

/// Accounts with no limit that report a budget or a balance, the least left first. An account
/// already shown as a limit tile, or seen on another machine, isn't repeated.
pub(super) fn prepaid(machines: &[(&str, &str, &[AccountUsage])]) -> Vec<Prepaid> {
    let mut seen: std::collections::HashSet<(String, String)> = machines
        .iter()
        .flat_map(|(_, _, accounts)| accounts.iter())
        .filter(|account| {
            account.enabled
                && account
                    .passive_quota
                    .as_ref()
                    .or(account.quota.as_ref())
                    .is_some_and(|reading| {
                        reading
                            .windows
                            .iter()
                            .any(|measured| left_of(&measured.window).is_some())
                    })
        })
        .map(|account| (account.provider_id.clone(), account.label.clone()))
        .collect();
    let mut rows = Vec::new();
    for &(machine, machine_name, accounts) in machines {
        for account in accounts.iter().filter(|account| account.enabled) {
            let Some(payg::Status::Available(snapshot)) =
                account.cached_usage.as_ref().map(|view| &view.usage.payg)
            else {
                continue;
            };
            let budget = snapshot.budgets.iter().find(|budget| budget.limit > 0.);
            let balance = snapshot
                .balances
                .iter()
                .find(|balance| balance.currency.eq_ignore_ascii_case("USD"))
                .or(snapshot.balances.first());
            let (figure, note, fill, level) = match (budget, balance) {
                (Some(budget), _) => {
                    let left = (budget.limit - budget.used).max(0.);
                    let percent = (left / budget.limit * 100.).round().clamp(0., 100.) as u8;
                    (
                        amount(left, &budget.currency),
                        format!("left of {}", amount(budget.limit, &budget.currency)),
                        Some(percent),
                        level_of(percent),
                    )
                }
                (None, Some(balance)) => (
                    amount(balance.available, &balance.currency),
                    "left".to_owned(),
                    None,
                    if balance.available <= 0. {
                        Level::Out
                    } else if balance.available < LOW_BALANCE {
                        Level::Low
                    } else {
                        Level::Ok
                    },
                ),
                (None, None) => continue,
            };
            if !seen.insert((account.provider_id.clone(), account.label.clone())) {
                continue;
            }
            let label = provider_label(&account.provider_id);
            rows.push(Prepaid {
                machine: machine.to_owned(),
                provider: account.provider_id.clone(),
                name: match machine {
                    super::LOCAL => label.to_owned(),
                    _ => format!("{label} · {machine_name}"),
                },
                sub: [Some(account.label.as_str()), account.plan.as_deref()]
                    .into_iter()
                    .flatten()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
                figure,
                note,
                fill,
                level,
            });
        }
    }
    let rank = |row: &Prepaid| match (row.fill, row.level) {
        (Some(fill), _) => fill,
        (None, Level::Out) => 0,
        (None, Level::Low) => 10,
        (None, Level::Ok) => 100,
    };
    rows.sort_by_key(rank);
    rows
}

pub(super) fn provider_label(id: &str) -> &str {
    find_provider(id).map_or(id, |provider| provider.label)
}

/// The last seven local days ending today, and the query that reads their costs.
pub(super) fn week(now: i64) -> (Vec<NaiveDate>, DailyProviderCostQuery) {
    let at = Local
        .timestamp_opt(now, 0)
        .single()
        .unwrap_or_else(Local::now);
    let today = at.date_naive();
    let days: Vec<_> = (0..7).rev().map(|back| today - Days::new(back)).collect();
    let start = |day: NaiveDate| {
        day.and_hms_opt(0, 0, 0)
            .and_then(|time| time.and_local_timezone(Local).earliest())
            .map_or(now, |time| time.timestamp())
    };
    let query = DailyProviderCostQuery {
        from: start(days[0]),
        until: start(today + Days::new(1)),
        utc_offset_minutes: at.offset().local_minus_utc() / 60,
    };
    (days, query)
}

/// One day of the Used card, costs in millionths of a dollar.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct UsedDay {
    pub day: Option<NaiveDate>,
    pub cost: u64,
    /// Requests ran that day without a reported cost: unknown, not free.
    pub unknown: bool,
    /// Before usage was collected: no bar at all.
    pub uncounted: bool,
    /// Cost per provider, the same providers in the same order every day.
    pub parts: Vec<(String, u64)>,
}

/// A request's cost at API prices: the API-price estimate when there is one, else what the
/// provider billed. Only dollars are added up.
pub(super) fn api_cost(costs: &[CostTotal]) -> Option<u64> {
    let usd = |basis| {
        costs
            .iter()
            .find(|cost| cost.currency == "USD" && cost.basis == basis)
            .map(|cost| cost.millionths)
    };
    usd(CostBasis::EstimatedApi)
        .or_else(|| usd(CostBasis::SubscriptionApiEquivalent))
        .or_else(|| usd(CostBasis::ProviderBilled))
}

/// The week's days, oldest first, added up across machines.
pub(super) fn used_days(
    days: &[NaiveDate],
    reports: &[&DailyProviderCosts],
) -> (Vec<UsedDay>, bool) {
    let truncated = reports.iter().any(|report| report.truncated);
    let date_of = |starts_at: i64, offset: i32| {
        chrono::DateTime::from_timestamp(starts_at + i64::from(offset) * 60, 0)
            .map(|time| time.date_naive())
    };
    let mut totals: Vec<(String, u64)> = Vec::new();
    for report in reports {
        for row in &report.rows {
            let cost = api_cost(&row.costs).unwrap_or(0);
            match totals.iter_mut().find(|(id, _)| *id == row.provider_id) {
                Some((_, total)) => *total += cost,
                None => totals.push((row.provider_id.clone(), cost)),
            }
        }
    }
    totals.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let days = days
        .iter()
        .map(|&day| {
            let mut used = UsedDay {
                day: Some(day),
                parts: totals.iter().map(|(id, _)| (id.clone(), 0)).collect(),
                uncounted: !reports.is_empty()
                    && reports.iter().all(|report| {
                        report.collection_started_at.is_some_and(|started| {
                            date_of(started, report.query.utc_offset_minutes)
                                .is_some_and(|started| started > day)
                        })
                    }),
                ..UsedDay::default()
            };
            for report in reports {
                let offset = report.query.utc_offset_minutes;
                for row in &report.rows {
                    if date_of(row.starts_at, offset) != Some(day) {
                        continue;
                    }
                    match api_cost(&row.costs) {
                        Some(cost) => {
                            used.cost += cost;
                            if let Some(part) =
                                used.parts.iter_mut().find(|(id, _)| *id == row.provider_id)
                            {
                                part.1 += cost;
                            }
                        }
                        None => used.unknown |= row.observed_attempts > 0,
                    }
                }
            }
            used
        })
        .collect();
    (days, truncated)
}

/// A usual day: the mean cost of the earlier days that had any use. None with nothing to compare.
pub(super) fn usual_day(days: &[UsedDay]) -> Option<u64> {
    let earlier: Vec<_> = days[..days.len().saturating_sub(1)]
        .iter()
        .filter(|day| day.cost > 0)
        .collect();
    (!earlier.is_empty())
        .then(|| earlier.iter().map(|day| day.cost).sum::<u64>() / earlier.len() as u64)
}

/// Dollars to the cent: $1,234.56, and <$0.01 for a cost too small to show.
pub(crate) fn money(millionths: u64) -> String {
    if millionths > 0 && millionths < 10_000 {
        return "<$0.01".into();
    }
    let cents = (millionths + 5_000) / 10_000;
    let whole = (cents / 100).to_string();
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("${grouped}.{:02}", cents % 100)
}

fn series(index: usize, light: bool) -> Hsla {
    let dark = [0x3987e5, 0x8e6bd8, 0x199e70, 0xd55181];
    let bright = [0x2a78d6, 0x7a56c9, 0x1baf7a, 0xd8578c];
    gpui::rgb(if light { bright } else { dark }[index % 4]).into()
}

const BARS: f32 = 120.;
const BAR_LABEL: f32 = 18.;

impl Dashboard {
    /// The machines' usage in the dashboard's machine order.
    fn usage_reads(&self) -> Vec<(&str, &str, &MachineUsage)> {
        let Some(listing) = &self.listing else {
            return Vec::new();
        };
        listing
            .machines
            .iter()
            .filter_map(|machine| {
                let usage = listing.usage.get(&machine.id)?;
                Some((machine.id.as_str(), machine.name.as_str(), usage))
            })
            .collect()
    }

    fn open_usage(&mut self, session: Session, cx: &mut Context<Self>) {
        self.navigate(DashboardEvent::Settings(session, Page::Usage, None), cx);
    }

    pub(super) fn usage_section(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let reads = self.usage_reads();
        let machines: Vec<_> = reads
            .iter()
            .map(|(id, name, usage)| (*id, *name, usage.accounts.as_slice()))
            .collect();
        let tiles = tiles(&machines, self.time.now);
        let prepaid = prepaid(&machines);
        let (days, _) = week(self.time.now);
        let reports: Vec<_> = reads
            .iter()
            .filter_map(|(_, _, usage)| usage.costs.as_ref())
            .collect();
        let (days, truncated) = used_days(&days, &reports);
        let used = days.iter().any(|day| day.cost > 0);
        let mut body = super::section("Usage", None, theme);
        if tiles.is_empty() && prepaid.is_empty() {
            let connected = machines
                .iter()
                .any(|(_, _, accounts)| accounts.iter().any(|account| account.enabled));
            let session = self.session.clone();
            return body
                .child(
                    div()
                        .id("dashboard-connect")
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(12.))
                        .text_color(theme.secondary)
                        .cursor_pointer()
                        .hover(move |style| style.text_color(theme.text))
                        .child(if connected {
                            "These accounts don\u{2019}t report a limit"
                        } else {
                            "Connect an account"
                        })
                        .child(crate::icons::icon(
                            crate::icons::KIT_RIGHT,
                            px(14.),
                            theme.secondary,
                        ))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.navigate(
                                DashboardEvent::Settings(session.clone(), Page::Providers, None),
                                cx,
                            )
                        })),
                )
                .into_any_element();
        }
        let session_of = |machine: &str| {
            self.listing
                .as_ref()
                .and_then(|listing| listing.sessions.get(machine))
                .cloned()
        };
        let mut left = div().flex_1().min_w_0().flex().flex_col().gap(px(12.));
        if !tiles.is_empty() {
            let mut accounts = div().flex().flex_wrap().gap(px(12.));
            for (index, tile) in tiles.into_iter().enumerate() {
                let session = session_of(&tile.machine);
                accounts = accounts.child(account_tile(index, tile, session, theme, cx));
            }
            left = left.child(accounts);
        }
        if !prepaid.is_empty() {
            let mut strip = div()
                .flex()
                .flex_wrap()
                .p(px(4.))
                .rounded(px(10.))
                .border_1()
                .border_color(theme.line)
                .bg(theme.content)
                .text_size(px(13.))
                .text_color(theme.text);
            for (index, row) in prepaid.into_iter().enumerate() {
                let session = session_of(&row.machine);
                strip = strip.child(prepaid_tile(index, row, session, theme, cx));
            }
            left = left.child(strip);
        }
        let mut row = div().flex().gap(px(12.)).child(left);
        if used {
            row = row.child(self.used_card(&days, truncated, theme, cx));
        }
        body = body.child(row);
        body.into_any_element()
    }

    fn used_card(
        &self,
        days: &[UsedDay],
        truncated: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let light = gpui::Rgba::from(theme.bg).r > 0.5;
        let index = self.pointed.filter(|index| *index < days.len());
        let shown = &days[index.unwrap_or(days.len() - 1)];
        let title = match (index, shown.day) {
            (None, _) => "Used today".to_owned(),
            (Some(at), _) if at + 1 == days.len() => "Used today".to_owned(),
            (Some(at), _) if at + 2 == days.len() => "Used yesterday".to_owned(),
            (_, Some(day)) => format!("Used {}", day.format("%a, %-d %b")),
            (_, None) => "Used".to_owned(),
        };
        let figure = if shown.cost == 0 && shown.unknown {
            "Unknown".to_owned()
        } else {
            money(shown.cost)
        };
        let usual = usual_day(days);
        let peak = days
            .iter()
            .map(|day| day.cost)
            .chain(usual)
            .max()
            .unwrap_or(0)
            .max(1) as f32;
        let mut bars = div()
            .id("dashboard-used-bars")
            .relative()
            .h(px(BARS))
            .mt(px(14.))
            .flex()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.pointed.take().is_some() {
                    cx.notify();
                }
            }));
        if let Some(usual) = usual {
            let height = (BARS - BAR_LABEL) * usual as f32 / peak;
            bars = bars.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(BAR_LABEL + height))
                    .h(px(1.))
                    .bg(theme.line_strong)
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .bottom(px(3.))
                            .text_size(px(11.5))
                            .line_height(px(13.))
                            .text_color(theme.muted)
                            .child("usual"),
                    ),
            );
        }
        let last = days.len() - 1;
        for (at, day) in days.iter().enumerate() {
            let on = at == index.unwrap_or(last);
            let mut stack = div()
                .w(px(22.))
                .max_w(relative(0.62))
                .h(px((BARS - BAR_LABEL) * day.cost as f32 / peak))
                .flex()
                .flex_col_reverse()
                .gap(px(2.))
                .rounded_t(px(4.))
                .overflow_hidden()
                .opacity(if on { 1. } else { 0.5 });
            for (slot, (_, cost)) in day.parts.iter().enumerate() {
                if *cost > 0 && !day.uncounted {
                    stack = stack.child(
                        div()
                            .flex_grow()
                            .flex_basis(px(0.))
                            .min_h(px(1.))
                            .h(px((BARS - BAR_LABEL) * *cost as f32 / peak))
                            .bg(series(slot, light)),
                    );
                }
            }
            let letter = day.day.map(|day| {
                day.weekday()
                    .to_string()
                    .chars()
                    .next()
                    .unwrap_or_default()
                    .to_string()
            });
            bars = bars.child(
                div()
                    .id(("dashboard-used-day", at))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_end()
                    .child(stack)
                    .child(
                        div()
                            .h(px(BAR_LABEL))
                            .pt(px(4.))
                            .text_size(px(11.5))
                            .line_height(px(14.))
                            .text_color(if on { theme.text } else { theme.muted })
                            .when(on, |label| label.font_weight(FontWeight::SEMIBOLD))
                            .children(letter),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.pointed != Some(at) {
                            this.pointed = Some(at);
                            cx.notify();
                        }
                    })),
            );
        }
        let mut legend = div()
            .mt(px(12.))
            .pt(px(11.))
            .border_t_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .gap(px(5.));
        for (slot, (provider, cost)) in shown.parts.iter().enumerate() {
            if *cost < 5_000 {
                continue;
            }
            legend = legend.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(theme.secondary)
                    .child(div().size(px(8.)).rounded(px(2.)).bg(series(slot, light)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .single_line()
                            .child(provider_label(provider).to_owned()),
                    )
                    .child(
                        div()
                            .text_color(theme.text)
                            .font_weight(FontWeight::MEDIUM)
                            .child(money(*cost)),
                    ),
            );
        }
        let session = self.session.clone();
        card(
            div()
                .id("dashboard-used")
                .w(px(316.))
                .flex_none()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_usage(session.clone(), cx)
                })),
            theme,
        )
        .child(
            div()
                .h(px(20.))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(figure_line(figure, "at API prices", 15., theme))
        .when(truncated, |card| {
            card.child(note_line("Some requests weren\u{2019}t counted", theme))
        })
        .child(bars)
        .child(legend)
        .into_any_element()
    }
}

/// A tile or the Used card: a hairline card that lifts on hover.
fn card(base: gpui::Stateful<gpui::Div>, theme: Theme) -> gpui::Stateful<gpui::Div> {
    base.flex()
        .flex_col()
        .px(px(16.))
        .py(px(14.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.content)
        .text_size(px(13.))
        .text_color(theme.text)
        .hover(move |style| style.border_color(theme.line_strong).bg(theme.hover))
}

fn figure_line(figure: String, unit: &'static str, top: f32, theme: Theme) -> gpui::Div {
    figure_colored(figure, unit, top, theme.text, theme)
}

fn figure_colored(
    figure: String,
    unit: &'static str,
    top: f32,
    color: Hsla,
    theme: Theme,
) -> gpui::Div {
    div()
        .mt(px(top))
        .flex()
        .items_baseline()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(28.))
                .line_height(px(30.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(figure),
        )
        .child(div().text_size(px(12.)).text_color(theme.muted).child(unit))
}

fn note_line(text: impl Into<gpui::SharedString>, theme: Theme) -> gpui::Div {
    div()
        .mt(px(8.))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(theme.secondary)
        .single_line()
        .child(text.into())
}

/// The meter drains: its fill is what is left. Colour only once a limit is close or used up.
fn meter(left: u8, level: Level, height: f32, theme: Theme) -> gpui::Div {
    let track = match level {
        Level::Out => theme.danger.opacity(0.3),
        _ => theme.text.opacity(0.1),
    };
    let fill = match level {
        Level::Low => theme.accent,
        _ => theme.text.opacity(0.7),
    };
    div()
        .h(px(height))
        .rounded(px(height / 2.))
        .bg(track)
        .overflow_hidden()
        .when(level != Level::Out, |meter| {
            meter.child(
                div()
                    .h_full()
                    .min_w(px(3.))
                    .w(relative(f32::from(left) / 100.))
                    .rounded(px(height / 2.))
                    .bg(fill),
            )
        })
}

fn level_color(level: Level, theme: Theme) -> Hsla {
    match level {
        Level::Ok => theme.text,
        Level::Low => theme.accent,
        Level::Out => theme.danger,
    }
}

fn account_tile(
    index: usize,
    tile: Tile,
    session: Option<Session>,
    theme: Theme,
    cx: &mut Context<Dashboard>,
) -> AnyElement {
    let mut body = card(
        div()
            .id(("dashboard-account", index))
            .flex_1()
            .min_w(px(208.))
            .when_some(session, |tile, session| {
                tile.cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.open_usage(session.clone(), cx)
                    }))
            }),
        theme,
    )
    .child(
        div()
            .h(px(20.))
            .flex()
            .items_center()
            .gap(px(7.))
            .min_w_0()
            .child(
                svg()
                    .path(format!("providers/{}.svg", tile.provider))
                    .size(px(16.))
                    .flex_none()
                    .text_color(theme.text),
            )
            .child(
                div()
                    .min_w_0()
                    .single_line()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tile.name),
            ),
    )
    .child(
        div()
            .mt(px(1.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme.muted)
            .single_line()
            .child(tile.sub),
    )
    .child(figure_colored(
        format!("{}%", tile.left),
        "left",
        14.,
        level_color(tile.level, theme),
        theme,
    ))
    .child(
        div()
            .mt(px(10.))
            .child(meter(tile.left, tile.level, 6., theme)),
    )
    .child(note_line(tile.note, theme));
    for (label, left) in tile.rest {
        let level = level_of(left);
        body = body.child(
            div()
                .mt(px(10.))
                .pt(px(10.))
                .border_t_1()
                .border_color(theme.line)
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme.muted)
                .child(div().flex_none().child(label))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(meter(left, level, 3., theme)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(match level {
                            Level::Ok => theme.secondary,
                            other => level_color(other, theme),
                        })
                        .child(format!("{left}% left")),
                ),
        );
    }
    body.into_any_element()
}

/// One pay-as-you-go account in the strip: name, account, what is left, and a budget's meter.
fn prepaid_tile(
    index: usize,
    row: Prepaid,
    session: Option<Session>,
    theme: Theme,
    cx: &mut Context<Dashboard>,
) -> AnyElement {
    div()
        .id(("dashboard-prepaid", index))
        .flex_1()
        .min_w(px(160.))
        .flex()
        .flex_col()
        .px(px(12.))
        .pt(px(10.))
        .pb(px(12.))
        .rounded(px(7.))
        .hover(move |style| style.bg(theme.hover))
        .when_some(session, |tile, session| {
            tile.cursor_pointer().on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_usage(session.clone(), cx)
                }),
            )
        })
        .child(
            div()
                .h(px(20.))
                .flex()
                .items_center()
                .gap(px(7.))
                .min_w_0()
                .child(
                    svg()
                        .path(format!("providers/{}.svg", row.provider))
                        .size(px(16.))
                        .flex_none()
                        .text_color(theme.text),
                )
                .child(
                    div()
                        .min_w_0()
                        .single_line()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(row.name),
                ),
        )
        .child(
            div()
                .mt(px(1.))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme.muted)
                .single_line()
                .child(row.sub),
        )
        .child(
            div()
                .mt(px(8.))
                .flex()
                .items_baseline()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(17.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(level_color(row.level, theme))
                        .child(row.figure),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(row.note),
                ),
        )
        .children(
            row.fill
                .map(|fill| div().mt(px(8.)).child(meter(fill, row.level, 3., theme))),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::{
        quota::{Period, WindowKind},
        usage::reporting::DailyProviderCost,
    };

    fn cost(basis: CostBasis, millionths: u64) -> CostTotal {
        CostTotal {
            currency: "USD".into(),
            basis,
            millionths,
            reported: 1,
            attempts: 1,
        }
    }

    #[test]
    fn pay_as_you_go_accounts_show_a_budget_left_or_their_balance() {
        let account = |label: &str, payg: serde_json::Value| -> AccountUsage {
            serde_json::from_value(serde_json::json!({
                "account_id": label, "provider_id": "openrouter", "label": label,
                "enabled": true, "plan": null, "quota": null,
                "cached_usage": {
                    "provider_id": "openrouter", "account_id": label, "cached_at": 0,
                    "subscription_quota": {"status": "unavailable"},
                    "payg": payg,
                },
                "unpriced_credit_quantity": null,
                "reset_support": {"status": "unavailable", "reason": "", "evidence": null},
                "latest_reset": null,
            }))
            .expect("an account from its fields")
        };
        let balance = |available: f64| {
            serde_json::json!({"status": "available", "data": {"balances": [
                {"id": "b", "label": "credits", "currency": "USD", "available": available}
            ]}})
        };
        let budget = serde_json::json!({"status": "available", "data": {"budgets": [
            {"id": "m", "label": "month", "currency": "USD", "limit": 50.0, "used": 40.0,
             "remaining": 10.0, "period": "monthly"}
        ]}});
        let accounts = [
            account("plenty", balance(18.4)),
            account("low", balance(3.0)),
            account("capped", budget),
            account("none", serde_json::json!({"status": "unavailable"})),
        ];
        let rows = prepaid(&[(super::super::LOCAL, "This computer", &accounts)]);
        let shown: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row.sub.as_str(),
                    row.figure.as_str(),
                    row.note.as_str(),
                    row.fill,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("low", "$3.00", "left", None),
                ("capped", "$10.00", "left of $50.00", Some(20)),
                ("plenty", "$18.40", "left", None),
            ]
        );
        assert_eq!(rows[0].level, Level::Low);
    }

    #[test]
    fn money_rounds_to_the_cent_and_groups_thousands() {
        assert_eq!(money(0), "$0.00");
        assert_eq!(money(4_000), "<$0.01");
        assert_eq!(money(1_234_560_000), "$1,234.56");
        assert_eq!(money(999_995_000), "$1,000.00");
    }

    #[test]
    fn api_cost_prefers_the_api_estimate_and_skips_other_currencies() {
        let billed = cost(CostBasis::ProviderBilled, 9);
        let estimate = cost(CostBasis::EstimatedApi, 7);
        assert_eq!(api_cost(&[billed.clone(), estimate]), Some(7));
        assert_eq!(api_cost(&[billed]), Some(9));
        let euro = CostTotal {
            currency: "EUR".into(),
            ..cost(CostBasis::EstimatedApi, 5)
        };
        assert_eq!(api_cost(&[euro]), None);
    }

    #[test]
    fn levels_follow_what_is_left() {
        assert_eq!(level_of(0), Level::Out);
        assert_eq!(level_of(10), Level::Low);
        assert_eq!(level_of(11), Level::Ok);
        let window = Window {
            id: "w".into(),
            label: "5 hours".into(),
            kind: WindowKind::Requests,
            period: Period::Rolling { seconds: 18_000 },
            used: None,
            limit: Some(100.),
            remaining: Some(25.),
            used_percent: None,
            reset_at: None,
            breakdown: Vec::new(),
        };
        assert_eq!(left_of(&window), Some(25));
    }

    #[test]
    fn reset_times_read_short() {
        assert_eq!(reset_text(1_000, 1_000), "now");
        assert_eq!(reset_text(1_000 + 40 * 60, 1_000), "in 40m");
        assert_eq!(reset_text(1_000 + 2 * 3600, 1_000), "in 2h");
        assert_eq!(reset_text(1_000 + 2 * 3600 + 300, 1_000), "in 2h 5m");
    }

    #[test]
    fn a_week_adds_machines_up_and_an_unreported_day_is_unknown() {
        let (days, query) = week(super::super::timeline::now());
        let today = days[6];
        let offset = query.utc_offset_minutes;
        let start = |day: NaiveDate| {
            day.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp() - i64::from(offset) * 60
        };
        let report = |rows: Vec<DailyProviderCost>| DailyProviderCosts {
            query,
            rows,
            observed_at: 0,
            collection_started_at: None,
            truncated: false,
        };
        let row = |day: NaiveDate, provider: &str, costs: Vec<CostTotal>| DailyProviderCost {
            starts_at: start(day),
            provider_id: provider.into(),
            observed_attempts: 1,
            costs,
        };
        let here = report(vec![
            row(
                days[5],
                "openai",
                vec![cost(CostBasis::EstimatedApi, 2_000_000)],
            ),
            row(
                today,
                "openai",
                vec![cost(CostBasis::EstimatedApi, 1_000_000)],
            ),
        ]);
        let there = report(vec![
            row(
                today,
                "anthropic",
                vec![cost(CostBasis::EstimatedApi, 3_000_000)],
            ),
            row(days[4], "anthropic", Vec::new()),
        ]);
        let (used, truncated) = used_days(&days, &[&here, &there]);
        assert!(!truncated);
        assert_eq!(used[6].cost, 4_000_000);
        assert_eq!(
            used[6].parts,
            [
                ("anthropic".to_owned(), 3_000_000),
                ("openai".into(), 1_000_000)
            ]
        );
        assert!(used[4].unknown);
        assert_eq!(used[4].cost, 0);
        assert_eq!(usual_day(&used), Some(2_000_000));
    }
}
