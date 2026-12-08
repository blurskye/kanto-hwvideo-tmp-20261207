//! The timeline card: runs as bars on one lane per machine, on a window you can
//! drag, wheel and zoom through the last week. Live bars grow with the clock;
//! scheduled runs past now are ghosts. The window itself is `TimelineView`.
use super::{runner, today, Ctx, Glyph};
use crate::{
    features::{
        attention::needs,
        workspace::timeline::{
            day_label, labelled_ghosts, pack_intervals, run_end, run_start, Ghost, Target,
            TimelineView, GLIDE_MS,
        },
    },
    platform::frame,
    primitives::{
        controls::{Button, Div},
        motion::{clock_ms, ease_out, FRAME},
    },
};
use dioxus::prelude::*;
use kanto_contracts::runs::{
    history::{RunKind, RunRecord},
    RunLifecycleState,
};
use std::rc::Rc;

/// Row pitch and bar height, in px.
const PITCH: f64 = 30.0;
const BAR: f64 = 24.0;

/// Glides the window to `target`; with reduced motion it jumps there.
pub(crate) fn glide(mut view: Signal<TimelineView>, target: Target, reduced: bool) {
    if reduced {
        view.with_mut(|view| view.land(target));
        return;
    }
    let (motion, from) = {
        let view = view.peek();
        (view.motion, view.start)
    };
    let began = frame::now();
    spawn(async move {
        loop {
            futures_timer::Delay::new(FRAME).await;
            let progress = ((frame::now() - began) / GLIDE_MS).min(1.0);
            let mut view = view.write();
            if view.motion != motion {
                return;
            }
            view.glide_frame(from, target, ease_out(progress));
            if progress >= 1.0 {
                view.land(target);
                return;
            }
        }
    });
}

/// A touch drag let go while moving keeps the window sliding and slowing.
/// `speed` is ms of time per ms.
pub(crate) fn fling(mut view: Signal<TimelineView>, speed: f64, reduced: bool) {
    if reduced {
        view.with_mut(TimelineView::stop);
        return;
    }
    view.with_mut(TimelineView::fling);
    let motion = view.peek().motion;
    spawn(async move {
        let mut last = frame::now();
        let mut speed = speed;
        loop {
            futures_timer::Delay::new(FRAME).await;
            let time = frame::now();
            let dt = time - last;
            last = time;
            let mut view = view.write();
            if view.motion != motion {
                return;
            }
            match view.fling_frame(speed, dt) {
                Some(next) => speed = next,
                None => return,
            }
        }
    });
}

fn clock(at: f64, view: &TimelineView) -> String {
    needs::clock((at / 1000.0).floor() as i64, view.offset_at(at))
}

pub(crate) const fn kind_label(kind: RunKind) -> &'static str {
    match kind {
        RunKind::Chat => "Chat",
        RunKind::Subagent => "Subagent",
        RunKind::Bot => "Bot",
        RunKind::Workflow => "Workflow",
    }
}

/// How a run ended, or that it still runs, as the tooltip and its colour say it.
pub(crate) fn result(run: &RunRecord) -> (&'static str, &'static str) {
    if run_end(run).is_none() {
        ("Running", "live")
    } else if run.status == RunLifecycleState::Failed {
        ("Failed", "failed")
    } else if today::stopped(run) {
        ("Stopped", "stopped")
    } else {
        ("Done", "done")
    }
}

fn ghost_text(ghost: &Ghost, view: &TimelineView) -> String {
    format!("{} {}", clock(ghost.at, view), ghost.title)
}

/// A pointer held on the track, and how fast it last moved (px per ms).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    id: i32,
    last_x: f64,
    last_time: f64,
    velocity: f64,
    moved: bool,
    touch: bool,
}

/// One machine's lane as drawn: its rows of bars, the ghosts in view and which
/// of them keep a label.
struct Lane<'a> {
    rows: Vec<Vec<&'a RunRecord>>,
    near: Vec<Ghost>,
    labelled: std::collections::BTreeSet<String>,
    height: f64,
}

/// One bar as drawn.
struct BarView {
    id: String,
    row: usize,
    chat: i64,
    kind: &'static str,
    class: String,
    label: String,
    left: f64,
    top: f64,
    fill: f64,
    title: String,
    bot: Option<String>,
    live: bool,
    failed: bool,
    inside: bool,
    after: bool,
}

/// One ghost as drawn: a dashed label, or only its marker.
struct GhostView {
    id: String,
    text: String,
    bot: Option<String>,
    left: f64,
    flip: bool,
    labelled: bool,
}

/// The hovered bar's tooltip.
struct Tip {
    title: String,
    meta: String,
    when: String,
    outcome: String,
    result: &'static str,
    flip: bool,
    left: f64,
    top: f64,
}

#[component]
pub(super) fn Timeline(
    view: Signal<TimelineView>,
    /// Every run read so far, today's and earlier days'.
    runs: Rc<Vec<RunRecord>>,
    /// Scheduled runs within a day, past now.
    ghosts: Vec<Ghost>,
    machine: String,
    on_step: EventHandler<i32>,
    #[props(default = true)] loaded: bool,
) -> Element {
    let ctx = use_context::<Ctx>();
    let reduced = crate::features::appearance::motion_reduced();
    let mut width = use_signal(|| 800.0_f64);
    let mut left = use_signal(|| 0.0_f64);
    let mut axis = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let mut hovered = use_signal(|| None::<(String, usize)>);
    let mut drag = use_signal(|| None::<Drag>);
    // Live bars grow and the now line moves each second.
    use_future(move || async move {
        loop {
            futures_timer::Delay::new(std::time::Duration::from_secs(1)).await;
            view.with_mut(|view| view.tick(clock_ms()));
        }
    });

    let runs = use_memo(use_reactive!(|runs| runs));
    let span = use_memo(move || view.read().span);
    // Open bars stay on their row until a refreshed record gives them an end.
    let placed = use_memo(move || {
        let per_ms = width() / span();
        let intervals: Vec<_> = runs
            .read()
            .iter()
            .map(|run| {
                let start = run_start(run);
                let end = run_end(run).unwrap_or(f64::INFINITY);
                let letters = run.title.chars().count() as f64;
                let label = if (end - start) * per_ms < (24.0 + 7.0 * letters).min(96.0) {
                    (7.0 * letters + 16.0) / per_ms
                } else {
                    0.0
                };
                (start, end, label)
            })
            .collect();
        let rows = pack_intervals(
            intervals
                .iter()
                .map(|&(start, end, label)| (start, end + label)),
        );
        (rows, intervals)
    });
    let day = use_memo(move || {
        let view = view.read();
        let day = view.day();
        (day, view.day_end(day))
    });
    let counts = use_memo(move || {
        let (day, end) = day();
        let (mut live, mut done) = (0, 0);
        for run in runs.read().iter().filter(|run| run.parent_run_id.is_none()) {
            if run_start(run) >= end {
                continue;
            }
            match run_end(run) {
                None => live += 1,
                Some(settled) if settled >= day && run.status == RunLifecycleState::Completed => {
                    done += 1;
                }
                _ => {}
            }
        }
        [(live, "running"), (done, "done")]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, label)| format!("{count} {label}"))
            .collect::<Vec<_>>()
            .join(" · ")
    });
    let counts = counts();
    let runs = runs.read();
    let placed = placed.read();
    let v = view.read().clone();
    let track = width();
    let now = v.now;
    let per_ms = track / v.span;
    let end_of = |run: &RunRecord| run_end(run).unwrap_or(now);
    // A bar that began before the window is drawn from the edge, cut flat, with its title in the part you can see.
    let cut = |run: &RunRecord| run_start(run) < v.start && end_of(run) > v.start;
    let shown_from = |run: &RunRecord| {
        if cut(run) {
            v.start
        } else {
            run_start(run)
        }
    };
    let shown_px = |run: &RunRecord| (end_of(run) - shown_from(run)) * per_ms;
    let letters = |run: &RunRecord| run.title.chars().count() as f64;
    // A title fits inside once the bar is wide enough for it (or at least 96px, cut with an ellipsis); otherwise it sits after.
    let inside = |run: &RunRecord| shown_px(run) >= (24.0 + 7.0 * letters(run)).min(96.0);
    // A bar cut at the edge keeps its title inside or not at all, so it never runs into the next bar on its row.
    let outside = |run: &RunRecord| !inside(run) && !cut(run) && end_of(run) >= v.start;
    let ghost_room = |ghost: &Ghost| {
        14.0 + if ghost.bot.is_some() { 19.0 } else { 0.0 }
            + 6.6 * ghost_text(ghost, &v).chars().count() as f64
    };
    let flip = |ghost: &Ghost| v.at(ghost.at) > 70.0;

    // A machine that never ran anything and has nothing scheduled has no lane.
    let lane = (!runs.is_empty() || !ghosts.is_empty()).then(|| {
        let margin = v.span / 4.0;
        let (rows, intervals) = &*placed;
        let rows: Vec<Vec<&RunRecord>> = rows
            .iter()
            .map(|row| {
                let first = row.partition_point(|&index| intervals[index].1 < v.start - margin);
                row[first..]
                    .iter()
                    .take_while(|&&index| intervals[index].0 <= v.end() + margin)
                    .map(|&index| &runs[index])
                    .collect()
            })
            .collect();
        let near: Vec<Ghost> = ghosts
            .iter()
            .filter(|ghost| ghost.at >= v.start && ghost.at <= v.end())
            .cloned()
            .collect();
        // Rows keep their place while you pan; the lane is only as tall as the rows in view.
        let used = rows
            .iter()
            .rposition(|row| !row.is_empty())
            .map_or(0, |index| index + 1);
        // Labels that would run into each other give way: the nearest keeps its label, the rest are markers.
        let labelled = labelled_ghosts(
            &near,
            |ghost| v.at(ghost.at) / 100.0 * track,
            |ghost| ghost_room(ghost).min(track * 0.46),
            flip,
        );
        let height = (used + usize::from(!near.is_empty())).max(1) as f64 * PITCH + 8.0;
        Lane {
            rows,
            near,
            labelled,
            height,
        }
    });
    // Later: what's past the window, plus the ghosts in view that are only markers.
    let mut later: Vec<Ghost> = lane
        .as_ref()
        .map(|lane| {
            lane.near
                .iter()
                .filter(|ghost| !lane.labelled.contains(&ghost.id))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if v.is_today() {
        later.extend(ghosts.iter().filter(|ghost| ghost.at > v.end()).cloned());
    }
    later.sort_by(|a, b| a.at.total_cmp(&b.at));

    let ticks = v.axis_ticks();
    let axis_ticks: Vec<(f64, bool, String)> = ticks
        .iter()
        .filter(|(tick, _)| v.tick_shown(*tick, track))
        .map(|(tick, day)| {
            let label = if *day {
                day_label(&v, *tick)
            } else {
                clock(*tick, &v)
            };
            (*tick, *day, label)
        })
        .collect();
    let now_at = v.at(now) / 100.0;
    let shows_now = v.is_today() && v.shows_now();
    let dragging = drag().is_some_and(|drag| drag.moved);

    // What the drawing needs per bar and per ghost, worked out once.
    let (bars, ghost_views, ghost_top) = match &lane {
        Some(lane) => {
            let bars: Vec<BarView> = lane
                .rows
                .iter()
                .enumerate()
                .flat_map(|(row, runs)| runs.iter().map(move |&run| (row, run)))
                .map(|(row, run)| {
                    let live = run_end(run).is_none();
                    let failed = !live && run.status == RunLifecycleState::Failed;
                    let stopped = !live && today::stopped(run);
                    let mut class = String::from("tl-bar");
                    for (on, name) in [
                        (live, " live"),
                        (failed, " failed"),
                        (stopped, " stopped"),
                        (outside(run), " after"),
                        (cut(run), " cut"),
                    ] {
                        if on {
                            class.push_str(name);
                        }
                    }
                    let elapsed = ((end_of(run) - run_start(run)) / 1000.0) as i64;
                    BarView {
                        id: run.run_id.clone(),
                        row,
                        chat: run.chat_id,
                        kind: today::kind(run.kind),
                        class,
                        label: format!(
                            "{}, {}, {}, {}",
                            run.title,
                            kind_label(run.kind),
                            result(run).0,
                            needs::duration(elapsed)
                        ),
                        left: v.at(shown_from(run)),
                        top: row as f64 * PITCH + 3.0,
                        fill: shown_px(run),
                        title: run.title.clone(),
                        bot: run.bot_id.clone(),
                        live,
                        failed,
                        inside: inside(run),
                        after: outside(run),
                    }
                })
                .collect();
            let ghosts: Vec<GhostView> = lane
                .near
                .iter()
                .map(|ghost| GhostView {
                    id: ghost.id.clone(),
                    text: ghost_text(ghost, &v),
                    bot: ghost.bot.clone(),
                    left: v.at(ghost.at),
                    flip: flip(ghost),
                    labelled: lane.labelled.contains(&ghost.id),
                })
                .collect();
            (bars, ghosts, lane.height - 8.0 - PITCH + 4.0)
        }
        None => Default::default(),
    };
    let hover = hovered();
    let state = ctx.app.read();
    let tip = hover.as_ref().and_then(|(id, row)| {
        let run = lane
            .as_ref()?
            .rows
            .iter()
            .flatten()
            .find(|run| &run.run_id == id)?;
        let agent = (run.kind != RunKind::Workflow)
            .then(|| runner(&state, run))
            .unwrap_or_default();
        let meta = [
            kind_label(run.kind).to_owned(),
            agent,
            run.model.clone().unwrap_or_default(),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        let start = run_start(run);
        let end = run_end(run);
        let when = format!(
            "{} · {}–{} · {}",
            day_label(&v, v.day_start(start)),
            clock(start, &v),
            end.map_or_else(|| "now".to_owned(), |end| clock(end, &v)),
            needs::duration(((end.unwrap_or(now) - start) / 1000.0) as i64)
        );
        let (word, result) = result(run);
        let more = match (end, &run.report, today::run_step(run)) {
            (Some(_), Some(report), _) if !report.is_empty() => format!(" · {report}"),
            (None, _, Some(step)) => format!(" · {step}"),
            _ => String::new(),
        };
        let flip = v.at(start) > 62.0;
        Some(Tip {
            title: run.title.clone(),
            meta,
            when,
            outcome: format!("{word}{more}"),
            result,
            flip,
            left: v.at(if flip { end.unwrap_or(now) } else { start }),
            top: *row as f64 * PITCH + BAR + 8.0,
        })
    });
    drop(state);

    let mut pan_by = move |px: f64| {
        let ms = px * view.peek().span / width.peek().max(1.0);
        view.with_mut(|view| view.pan(ms));
    };
    let mut press = move |event: PointerEvent| {
        let touch = event.pointer_type() != "mouse";
        if !touch && event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary)
        {
            return;
        }
        drag.set(Some(Drag {
            id: event.pointer_id(),
            last_x: event.client_coordinates().x,
            last_time: frame::now(),
            velocity: 0.0,
            moved: false,
            touch,
        }));
    };
    let mut moving = move |event: PointerEvent| {
        let Some(mut held) = *drag.peek() else {
            return;
        };
        if held.id != event.pointer_id() {
            return;
        }
        if !held.touch
            && !event
                .held_buttons()
                .contains(dioxus::html::input_data::MouseButton::Primary)
        {
            drag.set(None);
            return;
        }
        let x = event.client_coordinates().x;
        let dx = x - held.last_x;
        if dx.abs() < 1.0 {
            return;
        }
        let time = frame::now();
        let dt = (time - held.last_time).max(1.0);
        pan_by(-dx);
        held.moved = true;
        held.velocity = held.velocity * 0.4 + dx / dt * 0.6;
        held.last_x = x;
        held.last_time = time;
        drag.set(Some(held));
    };
    let mut release = move |event: PointerEvent| {
        let Some(held) = *drag.peek() else {
            return;
        };
        if held.id != event.pointer_id() {
            return;
        }
        drag.set(None);
        if held.moved
            && held.touch
            && held.velocity.abs() > 0.05
            && frame::now() - held.last_time < 80.0
        {
            let ms_per_px = view.peek().span / width.peek().max(1.0);
            fling(view, -held.velocity * ms_per_px, reduced);
        }
    };

    rsx! {
        Div { class: if v.following { "tl" } else { "tl off" }, style: "--now:{now_at}",
            Div { class: "tl-axis", aria_hidden: "true",
                span {}
                Div {
                    onmounted: move |event: MountedEvent| axis.set(Some(event.data())),
                    onresize: move |event: ResizeEvent| {
                        if let Ok(size) = event.data().get_border_box_size() {
                            width.set(size.width.max(1.0));
                        }
                        if let Some(node) = axis.peek().clone() {
                            spawn(async move {
                                if let Ok(rect) = node.get_client_rect().await {
                                    left.set(rect.origin.x);
                                }
                            });
                        }
                    },
                    for (tick, day, label) in axis_ticks {
                        small { key: "{tick}", class: match (day, v.at(tick) < 3.0) { (true, true) => "day edge", (true, false) => "day", (false, true) => "edge", _ => "" },
                            style: "left:{v.at(tick)}%", "{label}" }
                    }
                    if shows_now { b { class: "tl-now-tag", i {} {clock(now, &v)} } }
                }
            }
            Div { class: if dragging { "tl-body dragging" } else { "tl-body" }, role: "group",
                aria_label: "Timeline. Arrow keys pan, plus and minus zoom, Home is now.", tabindex: "0",
                onpointerdown: move |event| press(event),
                onpointermove: move |event| moving(event),
                onpointerup: move |event| release(event),
                onpointercancel: move |_| drag.set(None),
                onpointerleave: move |event: PointerEvent| {
                    let left_before_drag = drag.peek().is_some_and(|held| {
                        held.id == event.pointer_id() && !held.touch && !held.moved
                    });
                    if left_before_drag {
                        drag.set(None);
                    }
                },
                onwheel: move |event: WheelEvent| {
                    let raw = event.delta().strip_units();
                    let scale = match event.delta() {
                        dioxus::html::geometry::WheelDelta::Lines(_) => 16.0,
                        dioxus::html::geometry::WheelDelta::Pages(_) => 800.0,
                        dioxus::html::geometry::WheelDelta::Pixels(_) => 1.0,
                    };
                    let (dx, dy) = (raw.x * scale, raw.y * scale);
                    let modifiers = event.modifiers();
                    if modifiers.ctrl() || modifiers.meta() {
                        event.prevent_default();
                        let fraction = (event.client_coordinates().x - *left.peek()) / width.peek().max(1.0);
                        view.with_mut(|view| view.zoom((dy * 0.0025).exp(), fraction));
                    } else if modifiers.shift() || dx.abs() > dy.abs() {
                        event.prevent_default();
                        pan_by(if dx != 0.0 { dx } else { dy });
                    }
                },
                onkeydown: move |event: KeyboardEvent| {
                    if event.is_composing() { return; }
                    let nudge = view.peek().span / 8.0;
                    match event.key() {
                        Key::ArrowLeft => view.with_mut(|view| view.pan(-nudge)),
                        Key::ArrowRight => view.with_mut(|view| view.pan(nudge)),
                        Key::Home => { let target = view.with_mut(TimelineView::go_now); glide(view, target, reduced); }
                        Key::PageUp => on_step.call(-1),
                        Key::PageDown => on_step.call(1),
                        Key::Character(text) => match text.as_str() {
                            "+" | "=" => view.with_mut(|view| view.zoom(0.8, 0.5)),
                            "-" | "_" => view.with_mut(|view| view.zoom(1.25, 0.5)),
                            "0" => { let target = view.with_mut(TimelineView::go_now); glide(view, target, reduced); }
                            _ => return,
                        },
                        _ => return,
                    }
                    event.prevent_default();
                },
                if let Some(lane) = lane {
                    Div { class: "tl-lane",
                        Div { class: "tl-lane-label",
                            strong { "{machine}" }
                            small { "{counts}" }
                        }
                        Div { class: "tl-track", style: "height:{lane.height}px",
                            Div { class: "tl-clip",
                                for (tick, day) in ticks.iter().copied() {
                                    span { key: "{tick}", class: if day { "tl-grid day" } else { "tl-grid" }, style: "left:{v.at(tick)}%" }
                                }
                                for bar in bars {
                                    Button { key: "{bar.id}", r#type: "button", class: "{bar.class}", "data-kind": bar.kind,
                                        style: "left:{bar.left}%;right:0;top:{bar.top}px;height:{BAR}px;width:fit-content;max-width:calc(100% - {bar.left}%);",
                                        aria_label: "{bar.label}",
                                        onmouseenter: { let id = bar.id.clone(); let row = bar.row; move |_| hovered.set(Some((id.clone(), row))) },
                                        onpointerleave: move |_| hovered.set(None),
                                        onfocus: { let id = bar.id.clone(); let row = bar.row; move |_| hovered.set(Some((id.clone(), row))) },
                                        onblur: move |_| hovered.set(None),
                                        onclick: { let chat = bar.chat; move |_| ctx.open_chat(Some(chat)) },
                                        i { class: "tl-fill", style: "width:max(8px, {bar.fill}px)",
                                            if let Some(bot) = bar.bot.clone() {
                                                crate::components::shared::avatar::BotAvatar { id: bot, size: 14, working: bar.live }
                                            }
                                            if bar.failed { Glyph { name: "error", size: 11 } }
                                            if bar.inside { span { "{bar.title}" } }
                                        }
                                        if bar.after { span { class: "tl-after", "{bar.title}" } }
                                    }
                                }
                                for ghost in ghost_views {
                                    if ghost.labelled {
                                        Button { key: "{ghost.id}", r#type: "button", class: if ghost.flip { "tl-ghost flip" } else { "tl-ghost" },
                                            style: "left:{ghost.left}%;top:{ghost_top}px;height:{BAR}px", title: "Open Scheduled",
                                            onclick: move |_| ctx.open_scheduled(),
                                            if let Some(bot) = ghost.bot.clone() {
                                                crate::components::shared::avatar::BotAvatar { id: bot, size: 14 }
                                            }
                                            span { "{ghost.text}" }
                                        }
                                    } else {
                                        Button { key: "{ghost.id}", r#type: "button", class: "tl-ghost-mark",
                                            style: "left:{ghost.left}%;top:{ghost_top}px;height:{BAR}px", aria_label: "{ghost.text}", title: "{ghost.text}",
                                            onclick: move |_| ctx.open_scheduled() }
                                    }
                                }
                            }
                            if let Some(tip) = tip {
                                Div { class: if tip.flip { "tl-tip flip" } else { "tl-tip" }, role: "tooltip",
                                    style: "left:{tip.left}%;top:{tip.top}px",
                                    strong { "{tip.title}" }
                                    span { "{tip.meta}" }
                                    span { "{tip.when}" }
                                    span { class: "tl-tip-result", "data-result": tip.result, "{tip.outcome}" }
                                }
                            }
                        }
                    }
                } else if loaded {
                    p { class: "tl-quiet", "Nothing has run yet." }
                }
                if shows_now {
                    span { class: "tl-future", aria_hidden: "true" }
                    span { class: "tl-now", aria_hidden: "true" }
                } else if now < v.start {
                    span { class: "tl-future all", aria_hidden: "true" }
                }
            }
            if !later.is_empty() {
                p { class: "tl-later",
                    span { "Later" }
                    for ghost in later.iter().take(2) {
                        span { "·" }
                        Button { r#type: "button", onclick: move |_| ctx.open_scheduled(),
                            {format!("{} {}", clock(ghost.at, &v), ghost.title)} }
                    }
                    if later.len() > 2 {
                        span { "·" }
                        span { "+{later.len() - 2}" }
                    }
                }
            }
            // While a drag moves, a sheet over the page keeps the pointer's
            // events here, and the click that ends it never reaches a bar.
            if dragging {
                Div { class: "tl-capture",
                    onpointermove: move |event| moving(event),
                    onpointerup: move |event| release(event),
                    onpointercancel: move |_| drag.set(None),
                    onpointerleave: move |_| drag.set(None) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::workspace::timeline::{HOUR, MINUTE};
    use crate::models::AppState;
    use kanto_contracts::runs::history::RunOrigin;

    /// 2026-11-15 20:10 UTC.
    const NOW: f64 = 1_794_773_400_000.0;

    fn run(
        id: &str,
        title: &str,
        from: f64,
        to: Option<f64>,
        status: RunLifecycleState,
    ) -> RunRecord {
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

    fn render(runs: Vec<RunRecord>, ghosts: Vec<Ghost>) -> String {
        let mut dom = VirtualDom::new_with_props(
            |(runs, ghosts): (Vec<RunRecord>, Vec<Ghost>)| {
                let app = use_context_provider(|| Signal::new(AppState::default()));
                let live = crate::features::attention::provide(app);
                let notice = use_signal(|| None::<String>);
                let hold = super::super::rows::use_hold();
                use_context_provider(|| Ctx {
                    app,
                    live,
                    on_load_chat: EventHandler::new(|_| {}),
                    notice,
                    hold,
                    phone: None,
                });
                let view = use_signal(|| TimelineView::new(NOW, Some(0)));
                rsx! { Timeline { view, runs: runs.into(), ghosts, machine: "workshop".to_string(), on_step: |_| {} } }
            },
            (runs, ghosts),
        );
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn dashboard_timeline_draws_bars_by_state_the_now_tag_and_ghosts() {
        use RunLifecycleState::*;
        let mut bot = run(
            "bot",
            "Telegram: morning briefing",
            -3.0 * HOUR,
            Some(-2.9 * HOUR),
            Completed,
        );
        bot.kind = RunKind::Bot;
        bot.bot_id = Some("kanto".into());
        let mut worker = run(
            "w",
            "Check the research assumptions",
            -3.5 * HOUR,
            Some(-3.2 * HOUR),
            Completed,
        );
        worker.kind = RunKind::Subagent;
        worker.parent_run_id = Some("long".into());
        let html = render(
            vec![
                run(
                    "live",
                    "Port settings rows to Rust",
                    -10.0 * MINUTE,
                    None,
                    Running,
                ),
                run(
                    "long",
                    "Review the research pipeline",
                    -4.0 * HOUR,
                    Some(-3.0 * HOUR),
                    Completed,
                ),
                run(
                    "fail",
                    "Docs link check",
                    -2.0 * HOUR,
                    Some(-1.8 * HOUR),
                    Failed,
                ),
                run(
                    "stop",
                    "Refine the reading experience",
                    -2.5 * HOUR,
                    Some(-2.2 * HOUR),
                    Cancelled,
                ),
                run(
                    "early",
                    "Nightly eval sweep",
                    -6.0 * HOUR,
                    Some(-4.5 * HOUR),
                    Completed,
                ),
                bot,
                worker,
            ],
            vec![
                Ghost {
                    id: "g1".into(),
                    title: "Evening paper digest".into(),
                    bot: None,
                    at: NOW + 30.0 * MINUTE,
                },
                Ghost {
                    id: "g2".into(),
                    title: "Weekly reading pass".into(),
                    bot: None,
                    at: NOW + 3.0 * HOUR - 10.0 * MINUTE,
                },
            ],
        );
        assert!(html.contains(">workshop<"), "{html}");
        assert!(
            html.contains("1 running · 3 done"),
            "workers fold under their run: {html}"
        );
        assert!(html.contains("tl-bar live"));
        assert!(html.contains("tl-bar failed"));
        assert!(html.contains("tl-bar stopped"));
        assert!(
            html.contains(" cut"),
            "a run that began before the window is cut at its edge"
        );
        assert!(html.contains("data-kind=\"subagent\""));
        assert!(
            html.contains("bot-avatar"),
            "a bot's run shows its face on the bar, like the mock"
        );
        assert!(html.contains("tl-now-tag"));
        assert!(html.contains("20:10"));
        // The now tag hides the hour tick it would cover; the others show.
        assert!(!html.contains(">20:00<"));
        assert!(html.contains(">18:00<"));
        assert!(
            html.contains("20:40 Evening paper digest"),
            "a ghost in view keeps its label"
        );
        assert!(
            html.contains("tl-later") && html.contains("23:00 Weekly reading pass"),
            "a later one goes on the Later line"
        );
        assert!(html.contains("tl-future") && html.contains("tl-now"));
    }

    #[test]
    fn dashboard_timeline_without_runs_or_schedules_says_so() {
        let html = render(Vec::new(), Vec::new());
        assert!(html.contains("Nothing has run yet."), "{html}");
        assert!(!html.contains("tl-lane"));
        assert!(!html.contains("tl-later"));
    }
}
