//! The Usage page: its figures, the chart and calendar maths, and the rendered page on both layouts.
use super::desktop::View;
use super::desktop::{
    activity_level, attempt_facts, axis_text, billing_rows, calendar_days, compact, day_label,
    day_start, figure, grouped, in_time, level, level_steps, meter, money, nice_top, plan_window,
    rank_rows, request_meta, series_values, share_text, smooth_path, timeline, year_parts,
    Dashboard, Shown, Split, Usage,
};
use super::*;
use kanto_contracts::providers::quota::{MeasuredWindow, Period, Window, WindowKind};

/// Friday 2024-10-04 00:00 UTC.
const DAY0: i64 = 20_000 * 86_400;

fn stats(requests: u64, tokens: Option<u64>, cost: Option<u64>) -> Statistics {
    Statistics {
        logical_requests: requests,
        physical_attempts: requests,
        total_tokens: Measurement {
            value: tokens,
            reported: requests,
            attempts: requests,
        },
        costs: cost
            .map(|millionths| {
                vec![CostTotal {
                    currency: "USD".into(),
                    basis: CostBasis::EstimatedApi,
                    millionths,
                    reported: requests,
                    attempts: requests,
                }]
            })
            .unwrap_or_default(),
        ..Default::default()
    }
}

fn query(days: i64) -> UsageQuery {
    UsageQuery {
        from: DAY0,
        until: DAY0 + days * 86_400,
        granularity: Granularity::Day,
        ..initial_query()
    }
}

fn report(
    query: UsageQuery,
    summary: Statistics,
    buckets: Vec<Bucket>,
    breakdowns: Vec<Breakdown>,
) -> UsageReport {
    UsageReport {
        query,
        summary,
        buckets,
        breakdowns,
        observed_at: DAY0,
        collection_started_at: Some(DAY0),
        truncated: false,
        scanned_attempts: 0,
        source: String::new(),
    }
}

fn attempt(id: &str, outcome: &str, origin: &str, cost: Option<u64>) -> AttemptView {
    serde_json::from_value(serde_json::json!({
        "logical_id": "request-1", "attempt_id": id, "revision": 0,
        "logical_started_at": DAY0 + 3600, "started_at": DAY0 + 3600, "observed_at": DAY0 + 3600,
        "run_id": null, "project_id": "p1", "agent_id": null,
        "operation": "chat", "origin": origin, "outcome": outcome,
        "duration_ms": 2000, "first_token_ms": 500, "generation_ms": 1000,
        "failover_reason": if outcome == "failed" { serde_json::json!("Rate limited") } else { serde_json::Value::Null },
        "route": {"provider_id": "acme", "account_id": "a1", "account_label": "Work",
            "model_id": "acme-large", "protocol": "responses", "pool_id": null,
            "alias_id": null, "pool_revision": null, "requested_tier": null, "observed_tier": null},
        "tokens": {"input": 1200, "output": 40, "cached_input": 800, "cache_write": null,
            "reasoning": null, "total": 1240, "cached_input_semantics": "included",
            "cache_write_semantics": "unknown", "reasoning_semantics": "unknown", "source": "provider"},
        "costs": cost.map(|millionths| vec![serde_json::json!({
            "millionths": millionths, "currency": "USD", "basis": "estimated_api",
            "source": "price table", "price_version": null, "priced_at": null
        })]).unwrap_or_default()
    }))
    .unwrap()
}

fn fixture() -> Shown {
    let mut summary = stats(7, Some(1_500_000), Some(2_500_000));
    summary.failed = 1;
    summary.rejected = 1;
    summary.input = Measurement {
        value: Some(1_000_000),
        reported: 7,
        attempts: 7,
    };
    summary.cached_input = Measurement {
        value: Some(400_000),
        reported: 7,
        attempts: 7,
    };
    let breakdown = |kind, id: &str, s| Breakdown {
        kind,
        id: id.into(),
        statistics: s,
    };
    Shown {
        report: report(
            query(2),
            summary,
            vec![
                Bucket {
                    starts_at: DAY0,
                    statistics: stats(3, Some(500_000), Some(1_000_000)),
                },
                Bucket {
                    starts_at: DAY0 + 86_400,
                    statistics: stats(4, Some(1_000_000), Some(1_500_000)),
                },
            ],
            vec![
                breakdown(
                    BreakdownKind::Provider,
                    "acme",
                    stats(5, Some(1_000_000), Some(2_000_000)),
                ),
                breakdown(
                    BreakdownKind::Provider,
                    "other",
                    stats(2, Some(500_000), Some(500_000)),
                ),
                breakdown(
                    BreakdownKind::Model,
                    "acme-large",
                    stats(7, Some(1_500_000), Some(2_500_000)),
                ),
            ],
        ),
        comparison: None,
        provider_reports: vec![],
        requests: RequestPage {
            requests: vec![LogicalRequest {
                id: "request-1".into(),
                attempts: vec![
                    attempt("try-1", "failed", "chat", None),
                    attempt("try-2", "succeeded", "worker", Some(480_000)),
                ],
            }],
            next: None,
            partial: false,
            observed_at: DAY0,
        },
        accounts: vec![],
    }
}

fn render(data: fn() -> Shown) -> String {
    thread_local! { static DATA: std::cell::RefCell<Option<Shown>> = const { std::cell::RefCell::new(None) }; }
    DATA.with(|d| *d.borrow_mut() = Some(data()));
    fn scene() -> Element {
        let data = DATA.with(|d| d.borrow().clone()).unwrap();
        rsx! {
            Dashboard { data, metric: View::Cost, offset: 0, year: None, day: None, projects: vec![("p1".to_owned(), "Kanto".to_owned())],
                on_provider: |_| {}, on_day: |_| {}, on_open: |_| {}, on_see_all: |_| {}, on_failed: |_| {} }
        }
    }
    let mut dom = VirtualDom::new(scene);
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn figures_read_like_the_mock() {
    assert_eq!(money(0.004, "USD"), "<$0.01");
    assert_eq!(money(0.0, "USD"), "$0.00");
    assert_eq!(money(1234.5, "USD"), "$1,234.50");
    assert_eq!(money(2.0, "EUR"), "2.00 EUR");
    assert_eq!(compact(2_500_000_000.0), "2.5B");
    assert_eq!(compact(1_234_567.0), "1.2M");
    assert_eq!(compact(12_345.0), "12.3K");
    assert_eq!(compact(950.0), "950");
    assert_eq!(grouped(1_234_567), "1,234,567");
    assert_eq!(grouped(12), "12");
    assert_eq!(share_text(Some(0.0005)), "<0.1%");
    assert_eq!(share_text(Some(0.25)), "25.0%");
    assert_eq!(share_text(None), "—");
    assert_eq!(axis_text(2.5, View::Cost, "USD"), "$2.50");
    assert_eq!(axis_text(5.0, View::Cost, "USD"), "$5");
    assert_eq!(axis_text(1500.0, View::Cost, "USD"), "$1.5K");
    assert_eq!(axis_text(1_000_000.0, View::Tokens, "USD"), "1.0M");
    assert_eq!(in_time(3 * 3600 + 20), "in 3 hours");
    assert_eq!(in_time(30), "in 1 minute");
    assert_eq!(in_time(2 * 86_400), "in 2 days");
}

#[test]
fn unknown_figures_stay_unknown_and_measured_zero_is_preserved() {
    let basis = stats(1, None, Some(1)).costs[0].clone();
    assert_eq!(
        figure(&Statistics::default(), View::Cost, Some(&basis)),
        None
    );
    assert_eq!(
        figure(&stats(2, None, None), View::Tokens, Some(&basis)),
        None
    );
    assert_eq!(
        figure(&stats(2, Some(5), None), View::Cost, Some(&basis)),
        None
    );
    assert_eq!(
        figure(
            &stats(2, Some(5), Some(1_500_000)),
            View::Cost,
            Some(&basis)
        ),
        Some(1.5)
    );
    let mut sdk = stats(1, Some(5), Some(0));
    sdk.logical_requests = 0;
    sdk.physical_attempts = 0;
    assert_eq!(figure(&sdk, View::Cost, Some(&basis)), Some(0.0));
    assert_eq!(figure(&sdk, View::Tokens, Some(&basis)), Some(5.0));
    let mut euro = basis.clone();
    euro.currency = "EUR".into();
    assert_eq!(
        figure(&stats(2, Some(5), Some(1_500_000)), View::Cost, Some(&euro)),
        None
    );
}

#[test]
fn axis_tops_round_up_to_clean_steps() {
    for (value, top) in [
        (0.0, 1.0),
        (7.0, 10.0),
        (230.0, 250.0),
        (0.3, 0.5),
        (1000.0, 1000.0),
        (1.2, 2.0),
        (4.0, 5.0),
    ] {
        assert!(
            (nice_top(value) - top).abs() < 1e-9,
            "{value} → {}",
            nice_top(value)
        );
    }
}

#[test]
fn lines_are_smooth_and_never_overshoot() {
    assert_eq!(smooth_path(&[]), "");
    assert_eq!(smooth_path(&[(0.0, 0.0), (10.0, 5.0)]), "M0 0L10 5");
    assert_eq!(
        smooth_path(&[(0.0, 10.0), (10.0, 0.0), (20.0, 10.0)]),
        "M0 10C3.33 6.67 6.67 0 10 0C13.33 0 16.67 6.67 20 10"
    );
}

#[test]
fn the_chart_keeps_gaps_before_collection_and_zeros_after() {
    let mut r = report(
        query(3),
        stats(2, Some(100), None),
        vec![Bucket {
            starts_at: DAY0 + 86_400,
            statistics: stats(2, Some(100), None),
        }],
        vec![],
    );
    r.collection_started_at = Some(DAY0 + 86_400 + 10);
    let times = timeline(&r.query);
    assert_eq!(times, vec![DAY0, DAY0 + 86_400, DAY0 + 2 * 86_400]);
    assert_eq!(
        series_values(&r, &times, View::Tokens, None),
        vec![None, Some(100.0), Some(0.0)]
    );
    assert_eq!(
        series_values(&r, &times, View::Cost, None),
        vec![None, None, None]
    );
    r.truncated = true;
    assert_eq!(
        series_values(&r, &times, View::Tokens, None),
        vec![None, Some(100.0), None]
    );
    let mut hourly = query(1);
    hourly.granularity = Granularity::Hour;
    assert_eq!(timeline(&hourly).len(), 24);
}

#[test]
fn activity_includes_requests_without_tokens() {
    assert_eq!(activity_level(&stats(3, None, None), [100; 3]), 1);
    assert_eq!(activity_level(&stats(0, None, None), [100; 3]), 0);
    assert_eq!(activity_level(&stats(3, Some(120), None), [100; 3]), 4);
}

#[test]
fn the_calendar_is_a_year_of_monday_weeks() {
    let days = calendar_days(DAY0 + 12 * 3600, 0);
    let (first, last) = (days[0], *days.last().unwrap());
    assert_eq!(last.start, DAY0);
    assert_eq!(last.weekday, 4);
    assert_eq!(last.week, 52);
    assert_eq!(first.weekday, 0);
    assert!(day_label(first.start, 0).starts_with("Mon, "));
    assert_eq!(days.len(), 52 * 7 + 5);
    let parts = year_parts(first.start, last.start + 86_400);
    assert_eq!(parts.len(), 5);
    assert_eq!(parts[0].0, first.start);
    assert_eq!(parts.last().unwrap().1, last.start + 86_400);
    assert!(parts.windows(2).all(|w| w[0].1 == w[1].0));
    assert!(parts
        .iter()
        .all(|(from, until)| until - from <= 90 * 86_400));
}

#[test]
fn days_follow_the_report_offset() {
    assert_eq!(day_label(DAY0, 0), "Fri, Oct 4");
    assert_eq!(day_label(DAY0, -60), "Thu, Oct 3");
    assert_eq!(day_start(DAY0 + 3600, 0), DAY0);
    assert_eq!(day_start(DAY0 + 3600, 120), DAY0 - 7200);
}

#[test]
fn activity_levels_follow_quartiles_of_active_days() {
    let steps = level_steps(&[0, 10, 20, 30, 40, 100]);
    assert_eq!(steps, [20, 30, 40]);
    assert_eq!(
        [0, 10, 20, 25, 40, 100].map(|v| level(v, steps)),
        [0, 1, 1, 2, 3, 4]
    );
    assert_eq!(level_steps(&[]), [0, 0, 0]);
}

#[test]
fn breakdown_names_projects_and_orders_days_latest_first() {
    let data = fixture();
    let basis = data.report.summary.costs.first().cloned();
    let rows = rank_rows(&data, Split::Day, View::Cost, basis.as_ref(), &[], &[]);
    assert_eq!(
        rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
        ["Oct 5", "Oct 4"]
    );
    assert_eq!(rows[0].value, Some(1.5));
    assert_eq!(rows[0].requests, 4);
    let mut data = data;
    data.report.query.granularity = Granularity::Hour;
    data.report.buckets.push(Bucket {
        starts_at: DAY0 + 86_400 + 3600,
        statistics: stats(1, None, None),
    });
    let rows = rank_rows(&data, Split::Day, View::Cost, basis.as_ref(), &[], &[]);
    assert_eq!(rows[0].value, None);
    assert_eq!(rows[0].tokens, None);
    assert_eq!(rows[0].requests, 5);

    data.report.breakdowns.push(Breakdown {
        kind: BreakdownKind::Project,
        id: "p1".into(),
        statistics: stats(1, Some(1), Some(1)),
    });
    let projects = [("p1".to_owned(), "Kanto".to_owned())];
    let rows = rank_rows(
        &data,
        Split::Project,
        View::Cost,
        basis.as_ref(),
        &[],
        &projects,
    );
    assert_eq!(rows[0].label, "Kanto");
}

#[test]
fn requests_read_as_one_line_and_open_to_each_try() {
    let data = fixture();
    let request = &data.requests.requests[0];
    assert_eq!(request_meta(request, 0, DAY0 + 7200), "01:00 · acme · 4.0s");
    assert_eq!(
        request_meta(request, 0, DAY0 + 3 * 86_400),
        "Oct 4 01:00 · acme · 4.0s"
    );
    let failed = attempt_facts(&request.attempts[0], &[]);
    assert!(failed.contains(&("Result", "Failed".to_owned())));
    assert!(failed.contains(&("Moved because", "Rate limited".to_owned())));
    assert!(failed.contains(&("Project", "p1".to_owned())));
    let worked = attempt_facts(&request.attempts[1], &[("p1".into(), "Kanto".into())]);
    assert!(!worked.iter().any(|(label, _)| *label == "Result"));
    assert!(worked.contains(&("Started by", "Subagent".to_owned())));
    assert!(worked.contains(&("Project", "Kanto".to_owned())));
    assert!(worked.contains(&("Account", "acme · Work".to_owned())));
    assert!(worked.contains(&("Time", "2.0s · first token 0.5s".to_owned())));
    assert!(worked.contains(&("Speed", "40.0 tokens/s".to_owned())));
    assert!(worked.contains(&("Tokens", "1.2K in · 40 out · 800 cached".to_owned())));
    assert!(worked.contains(&("Cost", "$0.48 · API estimate".to_owned())));

    let mut long = request.clone();
    long.attempts[0].duration_ms = Some(u64::MAX);
    long.attempts[1].duration_ms = Some(u64::MAX);
    let duration = (2 * u128::from(u64::MAX)) as f64 / 1000.0;
    assert_eq!(
        request_meta(&long, 0, DAY0 + 7200),
        format!("01:00 · acme · {duration:.1}s")
    );
}

#[test]
fn limits_show_what_the_provider_reported() {
    let window = MeasuredWindow {
        window: Window {
            id: "five-hours".into(),
            label: "5 hours".into(),
            kind: WindowKind::Requests,
            period: Period::Unknown,
            used: Some(32.0),
            limit: Some(100.0),
            remaining: Some(68.0),
            used_percent: Some(32.0),
            reset_at: Some("2024-10-04T15:00:00Z".into()),
            breakdown: vec![],
        },
        unit: "requests".into(),
        semantics: String::new(),
        model_ids: vec![],
        operation: None,
    };
    assert_eq!(
        meter(&window, DAY0 + 12 * 3600),
        (
            Some(32.0),
            "68 of 100 requests left · Resets in 3 hours".to_owned()
        )
    );
    let mut unknown = window.clone();
    unknown.window.used_percent = None;
    unknown.window.used = None;
    unknown.window.remaining = None;
    unknown.window.reset_at = None;
    assert_eq!(meter(&unknown, DAY0), (None, String::new()));
}

#[test]
fn the_wide_page_draws_every_mock_section() {
    let html = render(|| {
        let mut data = fixture();
        data.report.query.page_size = 1;
        data.requests.next = Some(Cursor {
            started_at: DAY0 + 3600,
            logical_id: "request-1".into(),
        });
        data
    });
    for label in [
        "$2.50",
        "API estimate",
        "7 requests",
        "var(--series-1)",
        "var(--series-2)",
        "Daily cost",
        "See the numbers",
        "Totals",
        "Uncached input",
        "600.0K",
        "<dt>Failed</dt>",
        "Show failed attempts",
        "<dt>Rejected</dt>",
        "Breakdown",
        "Break down by",
        "acme-large",
        "sk-rank-bar",
        "Activity",
        "Last 12 months",
        "Activity by day for the last year",
        "Recent requests",
        "2 tries",
        "See all",
    ] {
        assert!(html.contains(label), "{label}: {html}");
    }
    for missing in [
        "See all 7",
        "Saved by cache",
        "Cost by type",
        "<select",
        "Plan &amp; billing",
    ] {
        assert!(!html.contains(missing), "{missing}");
    }
}

#[test]
fn unpriced_usage_is_not_reported_rather_than_zero_cost() {
    fn unpriced() -> Shown {
        let mut data = fixture();
        data.report.summary.costs.clear();
        for breakdown in &mut data.report.breakdowns {
            breakdown.statistics.costs.clear();
        }
        data
    }
    let html = render(unpriced);
    assert!(html.contains("<dt>Requests</dt>"), "{html}");
    assert!(!html.contains("No cost reported"), "{html}");
    assert!(html.contains("Not reported"), "{html}");
    assert!(!html.contains("$0.00"), "{html}");

    let zero = render(|| {
        let mut data = fixture();
        data.report.summary.costs[0].millionths = 0;
        data
    });
    assert!(zero.contains("$0.00"), "{zero}");
    assert!(!zero.contains("No cost reported"), "{zero}");
}

#[test]
fn a_plan_window_says_when_it_resets_and_how_much_is_used() {
    let mut window = Window {
        id: "five-hours".into(),
        label: "5 hours".into(),
        kind: WindowKind::Requests,
        period: Period::Unknown,
        used: None,
        limit: None,
        remaining: None,
        used_percent: Some(32.4),
        reset_at: Some("2024-10-04T15:00:00Z".into()),
        breakdown: vec![],
    };
    assert_eq!(
        plan_window(&window, DAY0 + 12 * 3600),
        (
            "5 hours".to_owned(),
            "Resets in 3 hours".to_owned(),
            Some(32.4)
        )
    );
    window.reset_at = None;
    assert_eq!(plan_window(&window, DAY0).1, "Not started");
}

#[test]
fn billing_reads_balance_budget_and_spend_like_the_mock() {
    let payg: kanto_contracts::providers::payg::Snapshot = serde_json::from_value(serde_json::json!({
        "balances": [{"id": "b", "label": "Balance", "currency": "USD", "available": 0.0}],
        "budgets": [{"id": "m", "label": "This month", "currency": "USD", "limit": 50.0, "used": 12.5, "remaining": 37.5, "period": "monthly"}],
        "spend": [{"id": "s", "label": "Today", "currency": "USD", "amount": 1.25, "period": "daily"}]
    }))
    .unwrap();
    let rows = billing_rows(&payg);
    assert_eq!(
        rows[0],
        (
            "Balance".to_owned(),
            "usage",
            "No balance left".to_owned(),
            "$0.00".to_owned()
        )
    );
    assert_eq!(
        rows[1],
        (
            "This month".to_owned(),
            "calendar",
            "$12.50 of $50.00 budget".to_owned(),
            "$37.50 left".to_owned()
        )
    );
    assert_eq!(
        rows[2],
        (
            "Today".to_owned(),
            "usage",
            String::new(),
            "$1.25".to_owned()
        )
    );
}

#[test]
fn the_phone_page_runs_both_segments_full_width_with_filters_as_an_icon() {
    fn scene() -> Element {
        let app = use_signal(AppState::default);
        let state = use_signal(State::default);
        rsx! { Usage { app, state, active: true, compact: true } }
    }
    let mut dom = VirtualDom::new(scene);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    for label in [
        "sk-usage-bar-phone",
        "sk-usage-show",
        "Past 24h",
        "90 days",
        "Limits",
        "sk-usage-filter",
        "aria-label=\"Filters\"",
    ] {
        assert!(html.contains(label), "{label}: {html}");
    }
    assert!(!html.contains("sk-usage-bar-desktop"), "{html}");
}

#[test]
fn the_phone_total_names_its_cost_basis() {
    thread_local! { static DATA: std::cell::RefCell<Option<Shown>> = const { std::cell::RefCell::new(None) }; }
    DATA.with(|d| *d.borrow_mut() = Some(fixture()));
    fn scene() -> Element {
        let data = DATA.with(|d| d.borrow().clone()).unwrap();
        rsx! {
            Dashboard { data, metric: View::Cost, offset: 0, year: None, day: None, projects: vec![], compact: true,
                on_provider: |_| {}, on_day: |_| {}, on_open: |_| {}, on_see_all: |_| {}, on_failed: |_| {} }
        }
    }
    let mut dom = VirtualDom::new(scene);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("7 requests · API estimate"), "{html}");
}
