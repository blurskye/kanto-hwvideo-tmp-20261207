//! The phone dashboard's states, rendered as the phone draws them.
use super::timeline::{axis, lane, PhoneTimeline, RunSheet};
use super::*;
use crate::features::{
    attention::requests::{Kind, Settle},
    workspace::timeline::{Ghost, TimelineView, HOUR, MINUTE},
};
use kanto_contracts::runs::history::{RunKind, RunOrigin};
use std::rc::Rc;

/// 2026-11-15 20:10 UTC.
const NOW: f64 = 1_794_773_400_000.0;

fn question(id: &str) -> Request {
    Request {
        id: id.into(),
        kind: Kind::Question,
        who: format!("Who {id}"),
        place: "Kanto".into(),
        text: "Which branch?".into(),
        command: None,
        cut: false,
        bot_id: None,
        logo: None,
        chat_id: Some(4),
        at: 0,
        urgency: 0,
        settle: Settle::Answer {
            question_id: format!("q-{id}"),
            options: vec!["main".into(), "dev".into()],
            other: true,
        },
    }
}

fn run(id: &str, title: &str, from: f64, to: Option<f64>, status: RunLifecycleState) -> RunRecord {
    RunRecord {
        run_id: id.into(),
        chat_id: 3,
        parent_run_id: None,
        kind: RunKind::Chat,
        title: title.into(),
        agent_id: None,
        agent_name: None,
        assignment: None,
        model: None,
        project_id: None,
        bot_id: None,
        origin: RunOrigin::Session,
        created_at: ((NOW + from) / 1000.0) as i64,
        settled_at: to.map(|to| ((NOW + to) / 1000.0) as i64),
        status,
        worker_count: 0,
        step: None,
        report: None,
    }
}

fn ghost(id: &str, at: f64) -> Ghost {
    Ghost {
        id: id.into(),
        title: format!("Digest {id}"),
        bot: None,
        at: NOW + at,
    }
}

#[derive(Clone)]
struct Case(Rc<dyn Fn() -> Element>);

/// Renders `case` inside the dashboard's context, as the phone mounts it.
fn render(case: impl Fn() -> Element + 'static) -> String {
    let mut dom = mount(case, None);
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

fn mount(
    case: impl Fn() -> Element + 'static,
    endpoint: Option<crate::features::session::Endpoint>,
) -> VirtualDom {
    VirtualDom::new_with_props(
        |(case, endpoint): (Case, Option<crate::features::session::Endpoint>)| {
            let mut app = use_context_provider(|| Signal::new(AppState::default()));
            let relay = crate::features::authority_retirement::provide();
            crate::features::authority_retirement::provide_root_authority(&relay.capture());
            use_hook(|| {
                if let Some(endpoint) = endpoint {
                    app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
                        runtime_id: "a".repeat(32),
                        principal_id: "owner".into(),
                        session_id: "b".repeat(64),
                    });
                    provide_context(crate::features::session::Connection {
                        endpoint: Ok(endpoint),
                        owner: dioxus::core::current_scope_id(),
                        run_observer: Default::default(),
                    });
                }
            });
            let board = use_board(app, true);
            let notice = use_signal(|| None::<String>);
            let scheduled = use_signal(|| false);
            let dashboard_open = use_signal(|| true);
            use_phone_rows(
                app,
                board.live,
                notice,
                EventHandler::new(|_| {}),
                wide::Phone {
                    on_close: EventHandler::new(|_| {}),
                    on_scheduled: EventHandler::new(|_| {}),
                },
            );
            use_context_provider(|| Ctx {
                app,
                board,
                on_load_chat: Callback::new(|_| false),
                on_close: EventHandler::new(|_| {}),
                dashboard_open,
                notice,
                scheduled,
            });
            (case.0)()
        },
        (Case(Rc::new(case)), endpoint),
    )
}

#[test]
fn phone_dashboard_header_has_back_title_and_no_count_until_read() {
    let mut dom = VirtualDom::new(|| {
        let mut app = use_context_provider(|| Signal::new(AppState::default()));
        let dashboard_open = use_signal(|| true);
        rsx! { Dashboard { app, dashboard_open, on_close: |_| {}, on_load_chat: |_| false } }
    });
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(
        html.contains("aria-label=\"Back from dashboard\""),
        "{html}"
    );
    assert!(html.contains("<h1>Dashboard</h1>"), "{html}");
    assert!(
        !html.contains("need you"),
        "no count while the list is unknown: {html}"
    );
    // The day row names the day the window is mostly on, between its arrows.
    assert!(html.contains("aria-label=\"Earlier day\""));
    assert!(html.contains("aria-label=\"Later day\""));
    assert!(html.contains("<h2 class=\"pd-title\">"), "{html}");
}

#[test]
fn phone_dashboard_timeline_lane_packs_rows_and_lists_later() {
    use RunLifecycleState::*;
    let view = TimelineView::new(NOW, Some(0));
    let runs = vec![
        run("a", "Long one", -2.0 * HOUR, None, Running),
        run(
            "b",
            "Overlap",
            -90.0 * MINUTE,
            Some(-30.0 * MINUTE),
            Completed,
        ),
    ];
    let ghosts = vec![ghost("near", HOUR), ghost("far", 3.0 * HOUR)];
    let (drawn, later) = lane(&view, &runs, &ghosts, 351.0);
    let drawn = drawn.expect("a machine with runs has a lane");
    assert_eq!(drawn.rows.iter().filter(|row| !row.is_empty()).count(), 2);
    // The mock joins the lane counts with a dot (Timeline.svelte).
    assert_eq!(drawn.counts, "1 running · 1 done");
    assert_eq!(drawn.near.len(), 1);
    assert!(drawn.labelled.contains("near"));
    assert!(
        (drawn.height - (3.0 * 21.6 + 5.4)).abs() < 1e-9,
        "two rows and the ghost row"
    );
    assert_eq!(
        later
            .iter()
            .map(|ghost| ghost.id.as_str())
            .collect::<Vec<_>>(),
        ["far"]
    );

    let (none, later) = lane(&view, &[], &[], 351.0);
    assert!(none.is_none(), "no runs and nothing due: no lane");
    assert!(later.is_empty());
}

#[test]
fn phone_dashboard_axis_labels_every_other_tick_and_clears_the_now_tag() {
    let mut view = TimelineView::new(NOW, Some(0));
    view.span = 8.0 * HOUR;
    view.start = NOW - view.span * 0.78;
    let width = 351.0;
    let ticks = view.ticks();
    assert!(ticks.len() > 6, "an 8 h window has eight hourly ticks");
    let labelled = axis(&view, width);
    let midnights = view.midnights();
    for (tick, day, _) in &labelled {
        let index = ticks.iter().position(|other| other == tick).unwrap();
        assert!(*day || index % 2 == 0, "odd ticks stay quiet on a phone");
        assert_eq!(*day, midnights.contains(tick));
        let gap = (view.at(*tick) - view.at(NOW)).abs() / 100.0 * width;
        assert!(
            gap >= if *day { 57.6 } else { 30.6 },
            "no label under the now tag"
        );
    }
    assert!(!labelled.is_empty());
}

#[test]
fn phone_dashboard_timeline_draws_the_machine_lane_bars_and_now_tag() {
    use RunLifecycleState::*;
    let timeline = |runs: Vec<RunRecord>| {
        render(move || {
            let view = use_signal(|| TimelineView::new(NOW, Some(0)));
            rsx! {
                PhoneTimeline { view, runs: runs.clone().into(), ghosts: Vec::new(), machine: "workshop".to_string(),
                    groups: Groups::default() }
            }
        })
    };
    let mut live = run("live", "Fix the build", -40.0 * MINUTE, None, Running);
    live.bot_id = Some("kanto".into());
    let html = timeline(vec![
        live,
        run(
            "done",
            "Write notes",
            -3.0 * HOUR,
            Some(-2.0 * HOUR),
            Completed,
        ),
        run("bad", "Deploy", -4.0 * HOUR, Some(-3.5 * HOUR), Failed),
    ]);
    assert!(html.contains("<strong>workshop</strong>"), "{html}");
    assert!(html.contains("class=\"pt-bar live\""), "{html}");
    assert!(html.contains("class=\"pt-bar failed\""), "{html}");
    assert!(
        html.contains("class=\"pt-bar\""),
        "a finished run is a plain bar"
    );
    assert!(
        html.contains("aria-label=\"Fix the build, Chat, Running, 40m 00s\""),
        "{html}"
    );
    assert!(html.contains("pt-now-tag"));
    assert!(html.contains("aria-label=\"Timeline. Swipe to pan, pinch to zoom.\""));
    assert!(!html.contains("pt-quiet"));

    let html = timeline(Vec::new());
    assert!(html.contains("Nothing has run yet."), "{html}");
    assert!(!html.contains("pt-lane"), "no machine lane without data");
}

#[test]
fn phone_dashboard_run_sheet_has_facts_open_chat_and_stop() {
    use RunLifecycleState::*;
    let sheet = |record: RunRecord| {
        render(move || {
            rsx! {
                RunSheet { run: record.clone(), groups: Groups::default(), now: NOW, view: TimelineView::new(NOW, Some(0)),
                    on_close: |_| {} }
            }
        })
    };
    let mut live = run("live", "Fix the build", -40.0 * MINUTE, None, Running);
    live.step = Some("Running tests".into());
    let html = sheet(live);
    assert!(
        html.contains("<h2 class=\"pd-sheet-title\">Fix the build</h2>"),
        "{html}"
    );
    assert!(html.contains("<dt>Chat</dt>"), "{html}");
    assert!(html.contains("<dt>Time</dt>"));
    assert!(html.contains("–now · 40m 00s"), "{html}");
    assert!(
        html.contains("<dt>Running</dt><dd>Running tests</dd>"),
        "{html}"
    );
    assert!(html.contains("Open chat"));
    assert!(html.contains("Stop"), "a live run can be stopped");

    let mut done = run(
        "done",
        "Write notes",
        -3.0 * HOUR,
        Some(-2.0 * HOUR),
        Completed,
    );
    done.report = Some("Notes saved".into());
    let html = sheet(done);
    assert!(html.contains("<dt>Done</dt><dd>Notes saved</dd>"), "{html}");
    assert!(!html.contains("Stop"), "a finished run has no Stop");
}

fn blank() -> Snapshot {
    Snapshot {
        now: (NOW / 1000.0) as i64,
        requests: None,
        upkeep: Vec::new(),
        agenda: Vec::new(),
        blank: true,
        count: None,
        groups: Groups::default(),
        ghosts: Vec::new(),
        all_runs: Rc::new(Vec::new()),
        running: Vec::new(),
        today_view: true,
        day_name: "Today".into(),
        finished: Vec::new(),
        stopped: 0,
        summary: String::new(),
        loaded: true,
        running_loaded: true,
        history_failed: false,
        partial: false,
        none: String::new(),
        machine: "workshop".into(),
    }
}

#[test]
fn phone_dashboard_page_shows_the_day_running_and_done() {
    use RunLifecycleState::*;
    let live = run("live", "Fix the build", -40.0 * MINUTE, None, Running);
    let mut done = run(
        "done",
        "Write notes",
        -3.0 * HOUR,
        Some(-2.0 * HOUR),
        Completed,
    );
    done.report = Some("Notes saved".into());
    let snapshot = Snapshot {
        now: (NOW / 1000.0) as i64,
        requests: Some(Vec::new()),
        upkeep: vec![Upkeep {
            id: "secret:k".into(),
            icon: "key",
            name: "Deploy key".into(),
            text: "Expires in 3d".into(),
            action: "Replace",
            section: "secrets",
        }],
        agenda: Vec::new(),
        blank: false,
        count: None,
        groups: Groups::default(),
        ghosts: Vec::new(),
        all_runs: vec![live.clone(), done.clone()].into(),
        running: vec![live],
        today_view: true,
        day_name: "Today".into(),
        finished: vec![done],
        stopped: 0,
        summary: "1 running, 1 done".into(),
        loaded: true,
        running_loaded: true,
        history_failed: false,
        partial: false,
        none: "Nothing finished yet today".into(),
        machine: "workshop".into(),
    };
    let page = move |needs: Option<Vec<Request>>| {
        let snapshot = snapshot.clone();
        render(
            move || rsx! { Page { snapshot: snapshot.clone(), needs: needs.clone(), usage: Default::default() } },
        )
    };
    let html = page(Some(Vec::new()));
    assert!(
        !html.contains("Needs you"),
        "nothing waiting, no section: {html}"
    );
    assert!(
        html.contains("<h2 class=\"pd-title\">Upkeep</h2>"),
        "{html}"
    );
    assert!(
        html.contains("<strong>Deploy key</strong><small>Expires in 3d</small>"),
        "{html}"
    );
    assert!(html.contains(">Replace</span>"), "{html}");
    assert!(
        html.contains("<p class=\"pd-summary\">1 running, 1 done</p>"),
        "{html}"
    );
    assert!(html.contains("aria-label=\"Running\""));
    assert!(html.contains("aria-label=\"Stop Fix the build\""), "{html}");
    assert!(html.contains("aria-label=\"Done\""));
    assert!(html.contains("<small>Notes saved</small>"), "{html}");
    assert!(
        html.contains("<h3 class=\"pd-band\">Other (1 done)</h3>"),
        "{html}"
    );
    assert!(!html.contains("pd-now"), "following the clock, no Now chip");
    assert!(!html.contains("Nothing finished yet today"));
}

#[test]
fn phone_dashboard_shows_the_wide_needs_rows_with_their_count() {
    let rows: Vec<_> = (0..4).map(|index| question(&index.to_string())).collect();
    let html = render(move || {
        rsx! {
            Page { snapshot: Snapshot { requests: None, ..blank() }, needs: Some(rows.clone()), usage: Default::default() }
        }
    });
    assert!(
        html.contains("<h2 class=\"pd-title\">Needs you<span>4</span></h2>"),
        "{html}"
    );
    assert_eq!(
        html.matches("class=\"need-row\"").count(),
        3,
        "three rows, then Show all: {html}"
    );
    assert!(html.contains("Show all 4"), "{html}");
}
