//! Usage dashboard backed by the daemon's reports and provider-native quota readings.
use super::layout::{card, empty, note, outline_button, search_box, segment, segments};
use crate::{
    composer::input::TextInput,
    session::Session,
    theme::{px, Theme},
};
use gpui::{
    canvas, div, point, prelude::*, relative, ClickEvent, Context, Div, Entity, PathBuilder,
    Render, Task, Window,
};
use kanto_client::providers::usage_reporting::UsageReportingConnection;
use kanto_contracts::providers::{quota::SubjectSnapshot, usage::reporting::*};
use kanto_frontend_shared::presentation::usage::money_amount;
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, PartialEq)]
enum View {
    Cost,
    Tokens,
    Limits,
}
#[derive(Clone, Copy, PartialEq)]
enum Split {
    Model,
    Account,
    Agent,
    Project,
    Day,
}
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
    fn label(self, granularity: Granularity) -> &'static str {
        match self {
            Self::Model => "Model",
            Self::Account => "Account",
            Self::Agent => "Agent",
            Self::Project => "Project",
            Self::Day if granularity == Granularity::Hour => "Hour",
            Self::Day => "Day",
        }
    }
}
pub struct QuotaUsagePage {
    session: Session,
    days: u32,
    query: UsageQuery,
    report: Option<UsageReport>,
    provider_reports: Vec<UsageReport>,
    accounts: Vec<AccountUsage>,
    loading: bool,
    report_task: Option<Task<()>>,
    error: Option<String>,
    view: View,
    split: Split,
    /// The same filters over the span just before this one, for "12% less than last month".
    previous: Option<UsageReport>,
    filters_open: bool,
    filter_menu: Option<Split>,
    search: Entity<TextInput>,
    account: Option<String>,
    cost: Option<(String, CostBasis)>,
}
impl QuotaUsagePage {
    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        Self {
            session,
            days: 30,
            query: query_for(30, now_seconds()),
            report: None,
            provider_reports: Vec::new(),
            accounts: Vec::new(),
            loading: false,
            report_task: None,
            error: None,
            view: View::Cost,
            split: Split::Model,
            previous: None,
            filters_open: false,
            filter_menu: None,
            search: cx.new(|cx| TextInput::new(cx, "Search requests", false, false).tab_stop()),
            account: None,
            cost: None,
        }
    }
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
    }
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        let range = query_for(self.days, now_seconds());
        self.query.from = range.from;
        self.query.until = range.until;
        self.query.granularity = range.granularity;
        let query = self.query.clone();
        let expected = query.clone();
        let connection = self.session.connection.clone();
        let pending = crate::net::spawn(cx, async move {
            let report = connection
                .usage_report(query.clone())
                .await
                .map_err(|e| e.to_string())?;
            let span = query.until - query.from;
            let mut earlier = query.clone();
            earlier.until = query.from;
            earlier.from = query.from.saturating_sub(span);
            // The comparison is a nicety: a failed read leaves the line without it.
            let previous = connection.usage_report(earlier).await.ok();
            let accounts = connection
                .usage_accounts()
                .await
                .map_err(|e| e.to_string())?;
            let mut provider_reports = Vec::new();
            if query.provider_id.is_none() {
                for provider in report
                    .breakdowns
                    .iter()
                    .filter(|b| b.kind == BreakdownKind::Provider)
                {
                    let mut query = query.clone();
                    query.provider_id = Some(provider.id.clone());
                    provider_reports.push(
                        connection
                            .usage_report(query)
                            .await
                            .map_err(|e| e.to_string())?,
                    );
                }
            }
            Ok::<_, String>((report, previous, accounts, provider_reports))
        });
        self.report_task = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                if page.query != expected {
                    return;
                }
                page.loading = false;
                match result {
                    Ok((report, previous, accounts, providers)) => {
                        page.report = Some(report);
                        page.previous = previous;
                        if page.account.as_ref().is_some_and(|id| {
                            !accounts.iter().any(|account| &account.account_id == id)
                        }) {
                            page.account = None;
                        }
                        page.accounts = accounts;
                        page.provider_reports = providers;
                    }
                    Err(error) => page.error = Some(format!("Couldn't load usage: {error}")),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
    fn choose(&mut self, days: u32, cx: &mut Context<Self>) {
        self.days = days;
        self.reload(cx);
    }
    fn close_filters(&mut self, cx: &mut Context<Self>) {
        self.filters_open = false;
        self.filter_menu = None;
        cx.notify();
    }
    fn close_account(&mut self, cx: &mut Context<Self>) {
        self.account = None;
        cx.notify();
    }
    fn filter(&mut self, split: Split, value: Option<String>, cx: &mut Context<Self>) {
        match split {
            Split::Account => self.query.account_id = value,
            Split::Model => self.query.model_id = value,
            Split::Agent => self.query.agent_id = value,
            Split::Project => self.query.project_id = value,
            Split::Day => return,
        }
        self.filter_menu = None;
        self.reload(cx);
    }
    fn filter_value(&self, split: Split) -> Option<&str> {
        match split {
            Split::Account => self.query.account_id.as_deref(),
            Split::Model => self.query.model_id.as_deref(),
            Split::Agent => self.query.agent_id.as_deref(),
            Split::Project => self.query.project_id.as_deref(),
            Split::Day => None,
        }
    }
    /// Current capacity, then each account, which opens its usage. The desktop mock has no
    /// Plan & billing section on the Cost and Tokens views.
    fn limits(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        if self.accounts.is_empty() {
            return card(theme).child(empty("No accounts connected", theme));
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child("Current capacity")
            .child(note("Each shared allowance appears once.", theme));
        let mut seen = std::collections::HashSet::new();
        let mut readings: Vec<_> = self
            .accounts
            .iter()
            .filter_map(|account| {
                let saved = account.quota.as_ref()?;
                let reading = account.passive_quota.as_ref().unwrap_or(saved);
                Some((reading, saved.verified_subject.as_deref()))
            })
            .collect();
        let now = now_seconds();
        readings.sort_by_key(|(reading, _)| {
            std::cmp::Reverse((
                quota_is_fresh(reading, now),
                reading.observed_at,
                reading.revision,
            ))
        });
        for &(reading, subject) in &readings {
            if let Some(subject) = subject {
                if !seen.insert((reading.provider_id.as_str(), subject)) {
                    continue;
                }
            }
            body = body.child(quota(reading, subject, theme));
        }
        if readings.is_empty() {
            body = body.child(note(
                "No current readings yet. Open an account to see its last reading.",
                theme,
            ));
        }
        let mut accounts = card(theme);
        for (index, account) in self.accounts.iter().enumerate() {
            let id = account.account_id.clone();
            accounts = accounts.child(
                super::layout::row(theme, index + 1 == self.accounts.len())
                    .id(("usage-account", index))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.account = Some(id.clone());
                        cx.notify();
                    }))
                    .child(super::layout::row_text(
                        account.label.clone(),
                        account.provider_id.clone(),
                        theme,
                    ))
                    .child(super::layout::chevron(theme)),
            );
        }
        body.child(accounts)
    }
    fn selected_cost<'a>(&self, report: &'a UsageReport) -> Option<&'a CostTotal> {
        let costs = &report.summary.costs;
        self.cost
            .as_ref()
            .and_then(|(currency, basis)| {
                costs
                    .iter()
                    .find(|c| &c.currency == currency && c.basis == *basis)
            })
            .or_else(|| costs.first())
    }
    /// "691 requests · 23% less than last month": the change against the span just before.
    fn requests_line(&self, report: &UsageReport) -> String {
        let requests = request_count(report.summary.logical_requests);
        let basis = self.selected_cost(report);
        let now = amount(&report.summary, self.view, basis);
        let before = self
            .previous
            .as_ref()
            .and_then(|previous| amount(&previous.summary, self.view, basis));
        match (now, before) {
            (Some(now), Some(before)) if before > 0 => {
                let change = (now as f64 - before as f64) * 100. / before as f64;
                let rounded = change.abs().round() as u64;
                let span = match self.days {
                    1 => "the day before",
                    7 => "last week",
                    30 => "last month",
                    _ => "the 90 days before",
                };
                if rounded == 0 {
                    format!("{requests} · same as {span}")
                } else {
                    let way = if change < 0. { "less" } else { "more" };
                    format!("{requests} · {rounded}% {way} than {span}")
                }
            }
            _ => requests,
        }
    }
    fn breakdown(&self, report: &UsageReport, theme: Theme) -> Div {
        let basis = self.selected_cost(report);
        let total = amount(&report.summary, self.view, basis).unwrap_or(0);
        let mut rows: Vec<_> = if let Some(kind) = self.split.kind() {
            report
                .breakdowns
                .iter()
                .filter(|b| b.kind == kind)
                .map(|b| {
                    (
                        b.id.clone(),
                        b.statistics.clone(),
                        (b.kind == BreakdownKind::Provider).then(|| b.id.clone()),
                    )
                })
                .collect()
        } else {
            report
                .buckets
                .iter()
                .map(|b| {
                    (
                        bucket_label(b.starts_at, report.query.granularity),
                        b.statistics.clone(),
                        None,
                    )
                })
                .collect()
        };
        rows.sort_by_key(|(_, stats, _)| {
            std::cmp::Reverse(amount(stats, self.view, basis).unwrap_or(0))
        });
        let max = rows
            .iter()
            .filter_map(|(_, s, _)| amount(s, self.view, basis))
            .max()
            .unwrap_or(1)
            .max(1);
        let mut table = div().flex().flex_col().child(
            table_row(
                "#",
                self.split.label(report.query.granularity),
                if self.view == View::Cost {
                    "Cost"
                } else {
                    "Tokens"
                },
                div().child("Share"),
                if self.view == View::Cost {
                    "Tokens"
                } else {
                    "Requests"
                },
                theme,
            )
            .text_size(px(11.))
            .text_color(theme.muted),
        );
        if rows.is_empty() {
            table = table.child(
                div()
                    .py(px(10.))
                    .border_b_1()
                    .border_color(theme.line)
                    .child(note("Nothing in this range", theme)),
            );
        }
        let colors = provider_colors(report, basis, theme);
        for (index, (label, stats, provider)) in rows.iter().take(12).enumerate() {
            let ratio = amount(stats, self.view, basis).unwrap_or(0) as f32 / max as f32;
            let color = provider
                .as_deref()
                .and_then(|id| colors.get(id).copied())
                .unwrap_or(theme.accent);
            table = table.child(table_row(
                &(index + 1).to_string(),
                label,
                &selected_value_text(stats, self.view, basis),
                share_cell(
                    &share(amount(stats, self.view, basis), total),
                    ratio,
                    color,
                    theme,
                ),
                &if self.view == View::Tokens {
                    stats.logical_requests.to_string()
                } else {
                    tokens(&stats.total_tokens)
                },
                theme,
            ));
        }
        table
    }
}
impl Render for QuotaUsagePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let mut ranges = segments(theme).h(px(29.));
        for (days, label) in [
            (1, "Past 24h"),
            (7, "7 days"),
            (30, "30 days"),
            (90, "90 days"),
        ] {
            ranges = ranges.child(
                segment(
                    ("usage-range", days as usize),
                    label,
                    self.days == days,
                    theme,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.choose(days, cx))),
            );
        }
        let mut views = segments(theme).h(px(29.));
        for (index, (view, label)) in [
            (View::Cost, "Cost"),
            (View::Tokens, "Tokens"),
            (View::Limits, "Limits"),
        ]
        .into_iter()
        .enumerate()
        {
            views = views.child(
                segment(("usage-view", index), label, self.view == view, theme).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.view = view;
                        cx.notify();
                    }),
                ),
            );
        }
        let mut page = div().flex().flex_col().mt(px(-2.)).gap(px(28.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(ranges)
                .child(div().flex_1())
                .child(views)
                .child(
                    super::layout::ghost_button("usage-filters", "Filters", theme).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.filters_open = true;
                            cx.notify();
                        }),
                    ),
                ),
        );
        if let Some(error) = &self.error {
            page = page.child(note(error.clone(), theme).text_color(theme.danger));
        }
        if let Some(report) = &self.report {
            if report.truncated {
                page = page.child(note(
                    "Partial results. Narrow the range or filters to see everything.",
                    theme,
                ));
            }
            if self.view == View::Limits {
                page = page.child(self.limits(theme, cx));
            } else {
                let stats = &report.summary;
                let mut hero = div()
                    .w(px(360.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(32.))
                            .line_height(px(35.2))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(value_text(stats, self.view)),
                    )
                    .child(
                        div()
                            .mt(px(-10.))
                            .text_size(px(13.))
                            .text_color(theme.text)
                            .child(self.requests_line(report)),
                    );
                let mut providers: Vec<_> = report
                    .breakdowns
                    .iter()
                    .filter(|b| b.kind == BreakdownKind::Provider)
                    .collect();
                let basis = self.selected_cost(report);
                let colors = provider_colors(report, basis, theme);
                providers.sort_by_key(|b| {
                    std::cmp::Reverse(amount(&b.statistics, self.view, basis).unwrap_or(0))
                });
                if providers.is_empty() {
                    hero = hero.child(note("No usage yet", theme).text_size(px(11.)));
                }
                for (index, provider) in providers.iter().enumerate() {
                    let id = provider.id.clone();
                    hero = hero.child(
                        div()
                            .id(("usage-provider", index))
                            .flex()
                            .flex_col()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.query.provider_id =
                                    if this.query.provider_id.as_ref() == Some(&id) {
                                        None
                                    } else {
                                        Some(id.clone())
                                    };
                                this.reload(cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .size(px(7.))
                                            .rounded_full()
                                            .bg(colors[provider.id.as_str()]),
                                    )
                                    .child(
                                        div().flex_1().child(
                                            kanto_contracts::providers::inventory::find_provider(
                                                &provider.id,
                                            )
                                            .map(|p| p.label)
                                            .unwrap_or(&provider.id)
                                            .to_owned(),
                                        ),
                                    )
                                    .child(selected_value_text(
                                        &provider.statistics,
                                        self.view,
                                        basis,
                                    )),
                            )
                            .child(
                                note(
                                    format!(
                                        "{} · {} · {} tokens",
                                        share(
                                            amount(&provider.statistics, self.view, basis),
                                            amount(stats, self.view, basis).unwrap_or(0)
                                        ),
                                        request_count(provider.statistics.logical_requests),
                                        tokens(&provider.statistics.total_tokens)
                                    ),
                                    theme,
                                )
                                .text_size(px(12.)),
                            ),
                    );
                }
                let chart = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(format!(
                                "{} {}",
                                if report.query.granularity == Granularity::Hour {
                                    "Hourly"
                                } else {
                                    "Daily"
                                },
                                if self.view == View::Tokens {
                                    "tokens"
                                } else {
                                    "cost"
                                }
                            )),
                    )
                    .when(
                        // One cost basis needs no picker; the chart's axis shows the currency.
                        self.view == View::Cost && stats.costs.len() > 1,
                        |chart| {
                            let mut choices = div().flex().flex_wrap().gap(px(6.));
                            for (index, cost) in stats.costs.iter().enumerate() {
                                let currency = cost.currency.clone();
                                let kind = cost.basis;
                                choices = choices.child(
                                    segment(
                                        ("usage-cost-basis", index),
                                        &cost_label(cost),
                                        basis == Some(cost),
                                        theme,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, _, cx| {
                                            this.cost = Some((currency.clone(), kind));
                                            cx.notify();
                                        },
                                    )),
                                );
                            }
                            chart.child(choices)
                        },
                    )
                    .when(
                        self.view == View::Tokens
                            && stats.total_tokens.reported < stats.total_tokens.attempts,
                        |chart| {
                            let m = &stats.total_tokens;
                            chart.child(note(
                                format!(
                                    "Tokens reported for {}/{} attempts",
                                    m.reported, m.attempts
                                ),
                                theme,
                            ))
                        },
                    )
                    .child(chart(
                        report,
                        &self.provider_reports,
                        &colors,
                        self.view,
                        basis,
                        theme,
                    ));
                page = page.child(div().flex().gap(px(32.)).child(hero).child(chart));
                let mut totals = div().flex().gap(px(14.));
                for (label, value) in [
                    ("Tokens", tokens(&stats.total_tokens)),
                    ("Cached", tokens(&stats.cached_input)),
                    ("Not cached", not_cached(stats)),
                    ("Output", tokens(&stats.output)),
                    ("Saved by cache", estimate(&stats.cost_parts.saved)),
                    ("Failed", stats.failed.to_string()),
                ] {
                    totals = totals.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(note(label, theme).text_size(px(11.)))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .line_height(px(25.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(value),
                            ),
                    );
                }
                page = page.child(
                    div()
                        .flex()
                        .flex_col()
                        .mt(px(4.))
                        .gap(px(12.))
                        .child(super::layout::section_title("Totals", theme))
                        .child(totals),
                );
                if self.view == View::Cost {
                    page = page.children(cost_by_type(&stats.cost_parts, theme));
                }
                let mut splits = segments(theme);
                for (index, split) in [
                    Split::Model,
                    Split::Account,
                    Split::Agent,
                    Split::Project,
                    Split::Day,
                ]
                .into_iter()
                .enumerate()
                {
                    splits = splits.child(
                        segment(
                            ("usage-split", index),
                            split.label(report.query.granularity),
                            self.split == split,
                            theme,
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.split = split;
                                cx.notify();
                            },
                        )),
                    );
                }
                page = page.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(super::layout::section_title("Breakdown", theme))
                                .child(splits),
                        )
                        .child(self.breakdown(report, theme)),
                );
            }
        }
        if self.filters_open {
            let mut body = div().flex().flex_col().gap(px(12.));
            for (index, split) in [Split::Account, Split::Model, Split::Project, Split::Agent]
                .into_iter()
                .enumerate()
            {
                let mut field = div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(note(split.label(self.query.granularity), theme))
                    .child(
                        outline_button(
                            ("usage-filter", index),
                            self.filter_value(split).unwrap_or("All"),
                            theme,
                        )
                        .focus_hover()
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.filter_menu = if this.filter_menu == Some(split) {
                                    None
                                } else {
                                    Some(split)
                                };
                                cx.notify();
                            },
                        )),
                    );
                if self.filter_menu == Some(split) {
                    field = field.child(
                        outline_button(("usage-filter-all", index), "All", theme)
                            .focus_hover()
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.filter(split, None, cx)
                            })),
                    );
                    if let Some(report) = &self.report {
                        for (position, item) in report
                            .breakdowns
                            .iter()
                            .filter(|b| Some(b.kind.clone()) == split.kind())
                            .enumerate()
                        {
                            let value = item.id.clone();
                            field = field.child(
                                outline_button(("usage-filter-option", position), &value, theme)
                                    .focus_hover()
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.filter(split, Some(value.clone()), cx)
                                    })),
                            );
                        }
                    }
                }
                body = body.child(field);
            }
            body = body
                .child(note("Search requests", theme))
                .child(search_box(self.search.clone(), theme))
                .child(
                    outline_button("usage-apply-search", "Apply search", theme)
                        .focus_hover()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.query.search = this.search.read(cx).text().to_owned();
                            this.reload(cx);
                        })),
                )
                .child(
                    outline_button("usage-clear-filters", "Clear all", theme)
                        .focus_hover()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.query = query_for(this.days, now_seconds());
                            this.search.update(cx, |input, cx| input.set_text("", cx));
                            this.reload(cx);
                        })),
                );
            let footer = outline_button("usage-filters-done", "Done", theme)
                .focus_hover()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_filters(cx)));
            page = page.child(super::modal::render(
                "Filters",
                body,
                footer,
                theme,
                window,
                cx,
                Self::close_filters,
            ));
        }
        if let Some(account) = self.account.as_ref().and_then(|id| {
            self.accounts
                .iter()
                .find(|account| &account.account_id == id)
        }) {
            let mut body = div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(account.label.clone())
                .child(note(
                    format!(
                        "{} · Plan {}",
                        account.provider_id,
                        account.plan.as_deref().unwrap_or("Unknown")
                    ),
                    theme,
                ));
            if let Some(snapshot) = &account.quota {
                body = body.child(quota(snapshot, snapshot.verified_subject.as_deref(), theme));
                if let Some(reading) = &account.passive_quota {
                    body = body.child(quota(reading, snapshot.verified_subject.as_deref(), theme));
                }
            } else {
                body = body.child(note("No current readings yet.", theme));
            }
            body = body.child(note(
                match &account.reset_support {
                    ResetSupport::Unavailable { reason, .. } => reason.clone(),
                    ResetSupport::Supported { .. } => "Resets available".into(),
                },
                theme,
            ));
            page = page.child(super::modal::render(
                "Account usage",
                body,
                div(),
                theme,
                window,
                cx,
                Self::close_account,
            ));
        }
        page
    }
}
fn compact(value: u64) -> String {
    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.)
    } else if value >= 1000 {
        format!("{:.1}K", value as f64 / 1000.)
    } else {
        value.to_string()
    }
}
fn tokens(m: &Measurement) -> String {
    m.value.map(compact).unwrap_or_else(|| "—".into())
}
/// A catalog estimate in millionths of USD, as dollars; unknown reads "—".
fn estimate(m: &Measurement) -> String {
    m.value
        .map(crate::dashboard::usage::money)
        .unwrap_or_else(|| "—".into())
}
/// The estimate's four parts, in the mock's order and words.
fn cost_parts(parts: &CostPartTotals) -> [(&'static str, u64); 4] {
    [
        ("Input", parts.input.value.unwrap_or(0)),
        ("Cache read", parts.cache_read.value.unwrap_or(0)),
        ("Cache write", parts.cache_write.value.unwrap_or(0)),
        ("Output", parts.output.value.unwrap_or(0)),
    ]
}
/// "691 requests", or "1 request".
fn request_count(count: u64) -> String {
    match count {
        1 => "1 request".to_owned(),
        count => format!("{count} requests"),
    }
}

/// "Cost by type": one bar split by the four parts, then each part's amount. Nothing while no
/// part is priced.
fn cost_by_type(parts: &CostPartTotals, theme: Theme) -> Option<Div> {
    let parts = cost_parts(parts);
    let total: u64 = parts.iter().map(|(_, value)| value).sum();
    if total == 0 {
        return None;
    }
    let mut bar = div().flex().gap(px(2.)).h(px(10.)).w_full();
    // 6px between lines and 16px between parts, as the mock's key.
    let mut key = div().flex().flex_wrap().gap(px(6.)).mt(px(10.));
    for (index, (label, value)) in parts.into_iter().enumerate() {
        let color = series_color(index, theme);
        bar = bar.child(
            div()
                .flex_shrink()
                .min_w(px(2.))
                .w(relative(value as f32 / total as f32))
                .h_full()
                .rounded(px(3.))
                .bg(color),
        );
        key = key.child(
            div()
                .flex()
                .items_center()
                .mr(px(10.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(div().size(px(8.)).mr(px(6.)).rounded(px(2.)).bg(color))
                .child(label)
                .child(
                    div()
                        .ml(px(4.))
                        .text_color(theme.text)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(crate::dashboard::usage::money(value)),
                ),
        );
    }
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(super::layout::section_title("Cost by type", theme))
            .child(div().child(bar).child(key)),
    )
}
/// Input that missed the cache: all input less the cached part.
fn not_cached(stats: &Statistics) -> String {
    match (stats.input.value, stats.cached_input.value) {
        (Some(input), Some(cached)) => compact(input.saturating_sub(cached)),
        (Some(input), None) => compact(input),
        _ => "—".into(),
    }
}
/// Each provider's series colour: the biggest spender takes the first, as the mock's slots give
/// its largest account blue, then purple and green. Cost and Tokens keep the same colours.
fn provider_colors<'a>(
    report: &'a UsageReport,
    basis: Option<&CostTotal>,
    theme: Theme,
) -> BTreeMap<&'a str, gpui::Hsla> {
    let mut providers: Vec<_> = report
        .breakdowns
        .iter()
        .filter(|b| b.kind == BreakdownKind::Provider)
        .collect();
    providers.sort_by_key(|b| {
        (
            std::cmp::Reverse(amount(&b.statistics, View::Cost, basis).unwrap_or(0)),
            std::cmp::Reverse(b.statistics.total_tokens.value.unwrap_or(0)),
        )
    });
    providers
        .into_iter()
        .enumerate()
        .map(|(index, provider)| (provider.id.as_str(), series_color(index, theme)))
        .collect()
}
/// A share in the breakdown: a short bar in the row's series colour, then the percentage.
fn share_cell(text: &str, ratio: f32, color: gpui::Hsla, theme: Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .w(px(60.))
                .h(px(4.))
                .rounded(px(2.))
                .bg(theme.line)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(ratio.clamp(0., 1.)))
                        .rounded(px(2.))
                        .bg(color),
                ),
        )
        .child(div().min_w(px(44.)).text_right().child(text.to_owned()))
}
fn amount(stats: &Statistics, view: View, selected: Option<&CostTotal>) -> Option<u64> {
    if view == View::Tokens {
        stats.total_tokens.value
    } else {
        cost_in_basis(stats, selected?).map(|c| c.millionths)
    }
}
fn cost_in_basis<'a>(stats: &'a Statistics, selected: &CostTotal) -> Option<&'a CostTotal> {
    stats
        .costs
        .iter()
        .find(|c| c.currency == selected.currency && c.basis == selected.basis)
}
fn value_text(stats: &Statistics, view: View) -> String {
    if view == View::Tokens {
        tokens(&stats.total_tokens)
    } else if stats.costs.is_empty() {
        "—".into()
    } else {
        stats
            .costs
            .iter()
            .map(cost_text)
            .collect::<Vec<_>>()
            .join(" · ")
    }
}
fn selected_value_text(stats: &Statistics, view: View, selected: Option<&CostTotal>) -> String {
    if view == View::Tokens {
        tokens(&stats.total_tokens)
    } else {
        selected
            .and_then(|selected| cost_in_basis(stats, selected))
            .map(cost_text)
            .unwrap_or_else(|| "—".into())
    }
}
/// A cost as the mock writes it: dollars to the cent ($194.70); another currency keeps its
/// code.
fn cost_text(cost: &CostTotal) -> String {
    if cost.currency.eq_ignore_ascii_case("USD") {
        crate::dashboard::usage::money(cost.millionths)
    } else {
        format!("{} {}", money_amount(cost.millionths), cost.currency)
    }
}
fn cost_label(cost: &CostTotal) -> String {
    let basis = match cost.basis {
        CostBasis::ProviderBilled => "Billed",
        CostBasis::EstimatedApi => "API estimate",
        CostBasis::SubscriptionApiEquivalent => "Subscription equivalent",
    };
    format!("{} · {basis}", cost.currency)
}
fn share(value: Option<u64>, total: u64) -> String {
    if total == 0 {
        "—".into()
    } else {
        value
            .map(|v| format!("{:.1}%", v as f64 * 100. / total as f64))
            .unwrap_or_else(|| "—".into())
    }
}
fn table_row(
    rank: &str,
    label: &str,
    value: &str,
    share: impl IntoElement,
    tokens: &str,
    theme: Theme,
) -> Div {
    div()
        .flex()
        .items_center()
        .py(px(7.))
        .border_b_1()
        .border_color(theme.line)
        .text_size(px(12.))
        .child(
            div()
                .w(px(22.))
                .text_color(theme.muted)
                .child(rank.to_owned()),
        )
        .child(div().w(relative(0.40)).truncate().child(label.to_owned()))
        .child(div().flex_1().text_right().child(value.to_owned()))
        .child(
            div()
                .flex_1()
                .flex()
                .justify_end()
                .text_color(theme.muted)
                .child(share),
        )
        .child(
            div()
                .flex_1()
                .text_right()
                .text_color(theme.muted)
                .child(tokens.to_owned()),
        )
}
fn quota_is_fresh(snapshot: &SubjectSnapshot, now: i64) -> bool {
    (snapshot.observed_at..snapshot.fresh_until).contains(&now)
}

fn quota(snapshot: &SubjectSnapshot, subject: Option<&str>, theme: Theme) -> Div {
    let fresh = quota_is_fresh(snapshot, now_seconds());
    let mut body = card(theme)
        .p(px(14.))
        .gap(px(8.))
        .child(format!(
            "{} / {}",
            snapshot.provider_id, snapshot.account_id
        ))
        .child(note(
            format!(
                "Usage: {} · {}",
                match snapshot.ordinary_usage_allowed {
                    Some(true) => "Confirmed allowed",
                    Some(false) => "Confirmed blocked",
                    None => "Unknown",
                },
                if fresh { "Fresh" } else { "Old reading" }
            ),
            theme,
        ))
        .child(note(
            format!(
                "Source {} · Shared allowance: {}",
                snapshot.source,
                subject.unwrap_or("not known")
            ),
            theme,
        ));
    for measured in &snapshot.windows {
        let window = &measured.window;
        let mut meter = div().flex().flex_col().gap(px(6.)).child(format!(
            "{} · {} · {}",
            window.label, measured.unit, measured.semantics
        ));
        if let Some(percent) = window
            .used_percent
            .filter(|p| p.is_finite() && (0.0..=100.0).contains(p))
        {
            meter = meter
                .child(
                    div().h(px(6.)).rounded_full().bg(theme.raised).child(
                        div()
                            .h_full()
                            .w(relative(percent as f32 / 100.))
                            .rounded_full()
                            .bg(theme.accent),
                    ),
                )
                .child(note(format!("{percent:.2}% used"), theme));
        }
        meter = meter.child(note(
            format!(
                "Remaining {} / limit {} · reset {}",
                window
                    .remaining
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "Unknown".into()),
                window
                    .limit
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "Unknown".into()),
                window.reset_at.as_deref().unwrap_or("Unknown")
            ),
            theme,
        ));
        body = body.child(meter);
    }
    body.child(note(
        format!(
            "Resets available: {}",
            snapshot
                .available_reset_count
                .map(|v| v.to_string())
                .unwrap_or_else(|| "Unknown".into())
        ),
        theme,
    ))
}
/// The mock's chart series, one set for each appearance.
fn series_color(index: usize, theme: Theme) -> gpui::Hsla {
    let colors = if !super::layout::light(theme) {
        [0x3987e5, 0x8e6bd8, 0x199e70, 0xd55181]
    } else {
        [0x2a78d6, 0x7a56c9, 0x1baf7a, 0xd8578c]
    };
    gpui::rgb(colors[index % 4]).into()
}
fn chart(
    report: &UsageReport,
    providers: &[UsageReport],
    colors: &BTreeMap<&str, gpui::Hsla>,
    view: View,
    basis: Option<&CostTotal>,
    theme: Theme,
) -> Div {
    let reports = if providers.is_empty() {
        std::slice::from_ref(report)
    } else {
        providers
    };
    // The axis tops out at a round number, as the mock's $10, $5, $0.
    let max = nice_ceiling(
        reports
            .iter()
            .flat_map(|r| &r.buckets)
            .filter_map(|b| amount(&b.statistics, view, basis))
            .max()
            .unwrap_or_default(),
    );
    let span = (report.query.until - report.query.from).max(1) as f32;
    let seconds = report.query.granularity.seconds();
    let lines: Vec<_> = reports
        .iter()
        .map(|r| {
            let color = r
                .query
                .provider_id
                .as_deref()
                .and_then(|id| colors.get(id).copied())
                .unwrap_or_else(|| series_color(0, theme));
            let points = r
                .buckets
                .iter()
                .filter_map(|b| {
                    let value = amount(&b.statistics, view, basis)?;
                    let x = (b.starts_at.max(report.query.from) - report.query.from) as f32;
                    Some((b.starts_at, x / span, value as f32 / max.max(1) as f32))
                })
                .collect::<Vec<_>>();
            (color, points)
        })
        .collect();
    let mut plot = div().relative().h(px(216.)).w_full();
    for (index, value) in [max, max / 2, 0].into_iter().enumerate() {
        let label = if view == View::Tokens {
            compact(value)
        } else if let Some(basis) = basis {
            axis_money(value, &basis.currency)
        } else {
            "—".into()
        };
        plot = plot.child(
            div()
                .absolute()
                .left(px(0.))
                .right(px(10.))
                .top(px(16. + index as f32 * 84.5))
                .line_height(px(12.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .w(px(50.))
                        .text_right()
                        .text_size(px(11.5))
                        .text_color(theme.muted)
                        .child(label),
                )
                .child(div().flex_1().h(px(1.)).bg(theme.line)),
        );
    }
    plot = plot.child(
        div()
            .absolute()
            .left(px(56.))
            .right(px(10.))
            .top(px(20.))
            .bottom(px(27.))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let at = |x: f32, y: f32| {
                            point(
                                bounds.left() + bounds.size.width * x,
                                bounds.bottom() - bounds.size.height * y,
                            )
                        };
                        for (color, line) in &lines {
                            // Runs of back-to-back buckets: a gap in the data breaks the line.
                            let mut runs: Vec<Vec<(f32, f32)>> = Vec::new();
                            let mut previous = None;
                            for &(starts_at, x, y) in line {
                                if previous != Some(starts_at - seconds) || runs.is_empty() {
                                    runs.push(Vec::new());
                                }
                                if let Some(run) = runs.last_mut() {
                                    run.push((x, y));
                                }
                                previous = Some(starts_at);
                            }
                            for run in &runs {
                                let (Some(&(first, _)), Some(&(last, _))) =
                                    (run.first(), run.last())
                                else {
                                    continue;
                                };
                                if run.len() == 1 {
                                    let p = at(run[0].0, run[0].1);
                                    let mark = gpui::Bounds::new(
                                        point(p.x - px(2.), p.y - px(2.)),
                                        gpui::size(px(4.), px(4.)),
                                    );
                                    window
                                        .paint_quad(gpui::fill(mark, *color).corner_radii(px(2.)));
                                    continue;
                                }
                                // The area under the line, faint, as the mock.
                                let mut area = PathBuilder::fill();
                                area.move_to(at(first, 0.));
                                for &(x, y) in run {
                                    area.line_to(at(x, y));
                                }
                                area.line_to(at(last, 0.));
                                area.close();
                                if let Ok(area) = area.build() {
                                    window.paint_path(area, color.opacity(0.05));
                                }
                                let mut stroke = PathBuilder::stroke(px(1.5));
                                stroke.move_to(at(run[0].0, run[0].1));
                                for &(x, y) in &run[1..] {
                                    stroke.line_to(at(x, y));
                                }
                                if let Ok(stroke) = stroke.build() {
                                    window.paint_path(stroke, *color);
                                }
                            }
                        }
                    },
                )
                .size_full(),
            ),
    );
    if report.buckets.is_empty() {
        plot = plot.child(
            div()
                .absolute()
                .top(relative(0.46))
                .left(relative(0.40))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child("No data in this range"),
        );
    }
    plot.child(
        div()
            .absolute()
            .left(px(56.))
            .right(px(10.))
            .bottom(px(0.))
            .flex()
            .justify_between()
            .text_size(px(11.5))
            .text_color(theme.muted)
            // The mock's three dates: the start, the middle and the end.
            .child(bucket_label(report.query.from, report.query.granularity))
            .child(bucket_label(
                report.query.from + (report.query.until - report.query.from) / 2,
                report.query.granularity,
            ))
            .child(bucket_label(report.query.until, report.query.granularity)),
    )
}
/// The smallest 1, 2 or 5 times a power of ten at or above `value`.
fn nice_ceiling(value: u64) -> u64 {
    if value == 0 {
        return 0;
    }
    let mut step = 1_u64;
    loop {
        for factor in [1, 2, 5] {
            let top = step.saturating_mul(factor);
            if top >= value || top == u64::MAX {
                return top;
            }
        }
        step = step.saturating_mul(10);
    }
}
/// An axis amount: whole dollars as $10, smaller ones to the cent; another currency keeps its
/// code.
fn axis_money(millionths: u64, currency: &str) -> String {
    if !currency.eq_ignore_ascii_case("USD") {
        return format!("{} {currency}", money_amount(millionths));
    }
    if millionths % 1_000_000 == 0 {
        format!("${}", millionths / 1_000_000)
    } else {
        crate::dashboard::usage::money(millionths)
    }
}
fn bucket_label(seconds: i64, granularity: Granularity) -> String {
    let date = date_label(seconds);
    match granularity {
        Granularity::Hour => {
            let hour = seconds.div_euclid(3600).rem_euclid(24);
            format!("{date} {hour:02}:00 UTC")
        }
        Granularity::Day => date,
    }
}
fn date_label(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .map_or_else(|| "—".into(), |time| time.format("%b %-d").to_string())
}
fn query_for(days: u32, now: i64) -> UsageQuery {
    UsageQuery {
        from: now.saturating_sub(i64::from(days) * 86400),
        until: now,
        granularity: if days == 1 {
            Granularity::Hour
        } else {
            Granularity::Day
        },
        utc_offset_minutes: 0,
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
        page_size: 50,
    }
}
fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |e| i64::try_from(e.as_secs()).unwrap_or(i64::MAX))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cost_parts_read_in_the_mock_order_and_saved_is_its_own_total() {
        let mut parts = CostPartTotals::default();
        assert_eq!(estimate(&parts.saved), "—");
        let priced = |value| Measurement {
            value: Some(value),
            reported: 1,
            attempts: 1,
        };
        parts.input = priced(71_510_000);
        parts.output = priced(49_530_000);
        parts.saved = priced(425_950_000);
        assert_eq!(estimate(&parts.saved), "$425.95");
        let labels: Vec<_> = cost_parts(&parts).iter().map(|(label, _)| *label).collect();
        assert_eq!(labels, ["Input", "Cache read", "Cache write", "Output"]);
        assert_eq!(cost_parts(&parts)[2].1, 0);
    }
    #[test]
    fn unknown_is_not_zero_and_cost_bases_are_not_combined() {
        let mut stats = Statistics::default();
        assert_eq!(tokens(&stats.total_tokens), "—");
        assert_eq!(amount(&stats, View::Cost, None), None);
        let billed = CostTotal {
            currency: "USD".into(),
            basis: CostBasis::ProviderBilled,
            millionths: 12,
            reported: 1,
            attempts: 1,
        };
        stats.costs = vec![
            billed.clone(),
            CostTotal {
                basis: CostBasis::EstimatedApi,
                millionths: 24,
                ..billed.clone()
            },
        ];
        assert_eq!(amount(&stats, View::Cost, Some(&billed)), Some(12));
        assert_eq!(date_label(0), "Jan 1");
        assert_eq!(query_for(90, 10000000).from, 2224000);
        assert_eq!(nice_ceiling(0), 0);
        assert_eq!(nice_ceiling(7), 10);
        assert_eq!(nice_ceiling(9_800_000), 10_000_000);
        assert_eq!(nice_ceiling(31_200), 50_000);
        assert_eq!(axis_money(10_000_000, "USD"), "$10");
        assert_eq!(axis_money(25_000, "USD"), "$0.03");
    }
    #[test]
    fn costs_read_as_money_not_as_fields() {
        let usd = CostTotal {
            currency: "USD".into(),
            basis: CostBasis::ProviderBilled,
            millionths: 194_700_000,
            reported: 24,
            attempts: 24,
        };
        assert_eq!(cost_text(&usd), "$194.70");
        let partial = CostTotal {
            reported: 3,
            attempts: 4,
            ..usd.clone()
        };
        assert_eq!(cost_text(&partial), "$194.70");
        let euro = CostTotal {
            currency: "EUR".into(),
            millionths: 2_500_000,
            ..usd
        };
        assert_eq!(cost_text(&euro), "2.5 EUR");
    }
    #[gpui::test]
    fn empty_dashboard_keeps_chart_totals_and_breakdown(cx: &mut gpui::TestAppContext) {
        let page = cx.add_window(|_, cx| {
            let mut page = QuotaUsagePage::new(crate::settings::tests::session(), cx);
            page.report = Some(UsageReport {
                query: page.query.clone(),
                summary: Statistics::default(),
                buckets: vec![],
                breakdowns: vec![],
                observed_at: 0,
                collection_started_at: None,
                truncated: false,
                scanned_attempts: 0,
                source: String::new(),
            });
            page
        });
        page.update(cx, |page, window, cx| {
            let _ = page.render(window, cx);
            page.view = View::Limits;
            let _ = page.render(window, cx);
        })
        .unwrap();
    }
}
