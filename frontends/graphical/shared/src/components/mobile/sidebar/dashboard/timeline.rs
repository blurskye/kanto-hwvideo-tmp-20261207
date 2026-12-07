//! The phone's timeline: a strip for the machine on a window you swipe through
//! (with a fling) and pinch to zoom. Bars carry no side labels; tap one for its
//! sheet. The window and its gestures are the wide timeline's `TimelineView`.
use super::Ctx;
use crate::{
    components::{
        mobile::sheet::{use_sheet_gate, Sheet},
        shared::avatar::BotAvatar,
    },
    features::{
        attention::needs,
        workspace::{
            dashboard::{
                face, runner,
                timeline::{fling, glide, kind_label, result},
                today, Glyph, Groups,
            },
            timeline::{
                day_label, labelled_ghosts, pack_rows, run_end, run_start, Ghost, TimelineView,
                Touches,
            },
        },
    },
    platform::frame,
    primitives::{
        controls::{Button, Div},
        motion::clock_ms,
    },
};
use dioxus::prelude::*;
use kanto_contracts::runs::{
    history::{RunKind, RunRecord},
    RunLifecycleState,
};
use std::{collections::BTreeSet, rc::Rc};

/// Row pitch and bar height, in px.
const PITCH: f64 = 21.6;
const BAR: f64 = 16.2;

fn clock(at: f64, view: &TimelineView) -> String {
    needs::clock((at / 1000.0).floor() as i64, view.offset_at(at))
}

/// The machine's lane as drawn.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lane {
    pub rows: Vec<Vec<RunRecord>>,
    pub near: Vec<Ghost>,
    pub labelled: BTreeSet<String>,
    pub counts: String,
    pub height: f64,
}

/// What the strip draws for `runs` and `ghosts` in a track `width` px wide:
/// the lane (none when nothing ran and nothing is due) and the Later line.
pub(super) fn lane(
    v: &TimelineView,
    runs: &[RunRecord],
    ghosts: &[Ghost],
    width: f64,
) -> (Option<Lane>, Vec<Ghost>) {
    let now = v.now;
    let end_of = |run: &RunRecord| run_end(run).unwrap_or(now);
    // A ghost label's width: padding, avatar, then the clock and title.
    let room = |ghost: &Ghost| {
        10.8 + if ghost.bot.is_some() { 14.4 } else { 0.0 }
            + 5.76 * (clock(ghost.at, v).chars().count() + 1 + ghost.title.chars().count()) as f64
    };
    let flip = |ghost: &Ghost| v.at(ghost.at) > 60.0;
    let lane = (!runs.is_empty() || !ghosts.is_empty()).then(|| {
        let rows: Vec<Vec<RunRecord>> = pack_rows(runs, |run| (run_start(run), end_of(run)))
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .filter(|run| v.touches(run_start(run), end_of(run), 0.0))
                    .collect()
            })
            .collect();
        let near: Vec<Ghost> = ghosts
            .iter()
            .filter(|ghost| ghost.at >= v.start && ghost.at <= v.end())
            .cloned()
            .collect();
        let day = v.day();
        let day_end = v.day_end(day);
        let on_day: Vec<&RunRecord> = runs
            .iter()
            .filter(|run| {
                run.parent_run_id.is_none() && end_of(run) >= day && run_start(run) < day_end
            })
            .collect();
        let live = on_day.iter().filter(|run| run_end(run).is_none()).count();
        let done = on_day
            .iter()
            .filter(|run| run_end(run).is_some() && run.status == RunLifecycleState::Completed)
            .count();
        let counts = [(live, "running"), (done, "done")]
            .iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, label)| format!("{count} {label}"))
            .collect::<Vec<_>>()
            .join(" · ");
        let used = rows
            .iter()
            .rposition(|row| !row.is_empty())
            .map_or(0, |index| index + 1);
        // Labels that would run into each other give way: the nearest keeps its label, the rest are markers.
        let labelled = labelled_ghosts(
            &near,
            |ghost| v.at(ghost.at) / 100.0 * width,
            |ghost| room(ghost).min(width * 0.58),
            flip,
        );
        let height = (used + usize::from(!near.is_empty())).max(1) as f64 * PITCH + 5.4;
        Lane {
            rows,
            near,
            labelled,
            counts,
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
    (lane, later)
}

/// Half the ticks carry a label on a phone; the one under the now tag stays quiet.
pub(super) fn axis(v: &TimelineView, width: f64) -> Vec<(f64, bool, String)> {
    let ticks = v.axis_ticks();
    let few = ticks.len() <= 6;
    ticks
        .iter()
        .enumerate()
        .filter_map(|(index, &(tick, day))| {
            let near_now = v.shows_now()
                && (v.at(tick) - v.at(v.now)).abs() / 100.0 * width < if day { 64.0 } else { 42.0 };
            ((day || index % 2 == 0 || few) && !near_now).then(|| {
                let label = if day {
                    day_label(v, tick)
                } else {
                    clock(tick, v)
                };
                (tick, day, label)
            })
        })
        .collect()
}

#[component]
pub(super) fn PhoneTimeline(
    view: Signal<TimelineView>,
    /// Every run read so far, today's and earlier days'.
    runs: Rc<Vec<RunRecord>>,
    /// Scheduled runs within a day, past now.
    ghosts: Vec<Ghost>,
    machine: String,
    groups: Groups,
    #[props(default = true)] loaded: bool,
) -> Element {
    let ctx = use_context::<Ctx>();
    let reduced = crate::features::appearance::motion_reduced();
    let mut width = use_signal(|| 351.0_f64);
    let mut left = use_signal(|| 0.0_f64);
    let mut axis_node = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let mut touches = use_signal(Touches::default);
    let mut dragged_release = use_signal(|| None::<(f64, f64)>);
    // The bar whose sheet is open, by id; the sheet keeps the last copy if the run drops out.
    let mut peek = use_signal(|| None::<RunRecord>);
    // Live bars grow and the now line moves each second.
    use_future(move || async move {
        loop {
            futures_timer::Delay::new(std::time::Duration::from_secs(1)).await;
            view.with_mut(|view| view.tick(clock_ms()));
        }
    });

    let v = view.read().clone();
    let now = v.now;
    let track = width();
    let (lane, later) = lane(&v, &runs, &ghosts, track);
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
    let shown_px = |run: &RunRecord| (end_of(run) - shown_from(run)) / v.span * track;
    let titled = |run: &RunRecord| {
        shown_px(run) >= (18.0 + 5.85 * run.title.chars().count() as f64).min(64.8)
    };
    let ticks = v.axis_ticks();
    let axis_ticks = axis(&v, track);
    let shows_now = v.is_today() && v.shows_now();
    let now_at = v.at(now) / 100.0;

    let x_of = move |event: &PointerEvent| event.client_coordinates().x - *left.peek();
    let mut press = move |event: PointerEvent| {
        let touch = event.pointer_type() != "mouse";
        if !touch && event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary)
        {
            return;
        }
        dragged_release.set(None);
        let first = !touches.peek().active();
        if first && view.peek().moving {
            view.with_mut(TimelineView::stop);
        }
        let y = event.client_coordinates().y;
        touches.with_mut(|held| {
            held.down(
                event.pointer_id(),
                x_of(&event),
                y,
                frame::now(),
                *width.peek(),
                &view.peek(),
            )
        });
    };
    let mut moving = move |event: PointerEvent| {
        if !touches.peek().active() {
            return;
        }
        if event.pointer_type() == "mouse"
            && !event
                .held_buttons()
                .contains(dioxus::html::input_data::MouseButton::Primary)
        {
            touches.with_mut(|held| {
                held.up(
                    event.pointer_id(),
                    clock_ms(),
                    false,
                    *width.peek(),
                    &view.peek(),
                );
            });
            return;
        }
        let (x, y) = (x_of(&event), event.client_coordinates().y);
        let id = event.pointer_id();
        let track = *width.peek();
        let mut held = touches.peek().clone();
        let mut next = view.peek().clone();
        held.moved_to(id, x, y, frame::now(), track, &mut next);
        if next != *view.peek() {
            view.set(next);
        }
        touches.set(held);
    };
    let mut release = move |event: PointerEvent, on_button: bool| {
        let (speed, dragged) = touches.with_mut(|held| {
            let dragged = on_button && held.moved_pointer(event.pointer_id());
            let speed = held.up(
                event.pointer_id(),
                frame::now(),
                event.pointer_type() == "touch",
                *width.peek(),
                &view.peek(),
            );
            if !held.active() {
                held.take_moved();
            }
            (speed, dragged)
        });
        if dragged {
            let at = event.client_coordinates();
            dragged_release.set(Some((at.x.floor(), at.y.floor())));
        }
        if let Some(speed) = speed {
            fling(view, speed, reduced);
        }
    };

    let mut click_allowed = move |event: MouseEvent| {
        let release = dragged_release.take();
        // Browser clicks have a click count. The native bridge serializes
        // coordinates but not that count; programmatic clicks have no position.
        #[cfg(target_arch = "wasm32")]
        if event
            .downcast::<web_sys::MouseEvent>()
            .is_some_and(|e| e.detail() == 0)
        {
            return true;
        }
        let at = event.client_coordinates();
        let at = (at.x.floor(), at.y.floor());
        at == (0.0, 0.0) || release != Some(at)
    };

    // The open sheet shows the run as last read, so a live bar's sheet keeps up.
    let peeked = peek().map(|kept| {
        runs.iter()
            .find(|run| run.run_id == kept.run_id)
            .cloned()
            .unwrap_or(kept)
    });

    rsx! {
        Div { class: if v.following { "pt" } else { "pt off" }, style: "--now:{now_at}",
            Div { class: "pt-axis", aria_hidden: "true",
                onmounted: move |event: MountedEvent| axis_node.set(Some(event.data())),
                onresize: move |event: ResizeEvent| {
                    if let Ok(size) = event.data().get_border_box_size() {
                        width.set(size.width.max(1.0));
                    }
                    if let Some(node) = axis_node.peek().clone() {
                        spawn(async move {
                            if let Ok(rect) = node.get_client_rect().await {
                                left.set(rect.origin.x);
                            }
                        });
                    }
                },
                for (tick, day, label) in axis_ticks {
                    small { key: "{tick}", class: if day { "day" } else { "" },
                        style: "--tick:{v.at(tick)}%;--half-label:{label.chars().count() as f64 / 2.0}ch", "{label}" }
                }
                if shows_now { b { class: "pt-now-tag", i {} {clock(now, &v)} } }
            }
            Div { class: "pt-body", role: "group", aria_label: "Timeline. Swipe to pan, pinch to zoom.", tabindex: "0",
                onpointerdown: move |event| press(event),
                onpointermove: move |event| moving(event),
                onpointerup: move |event| release(event, false),
                onpointerleave: move |event: PointerEvent| {
                    if event.pointer_type() == "mouse" {
                        touches.with_mut(|held| {
                            held.up(event.pointer_id(), clock_ms(), false, *width.peek(), &view.peek());
                        });
                        dragged_release.set(None);
                    }
                },
                onpointercancel: move |_| {
                    touches.with_mut(Touches::cancel);
                    dragged_release.set(None);
                },
                onclick: move |_| { dragged_release.take(); },
                onkeydown: move |event: KeyboardEvent| {
                    if event.is_composing() { return; }
                    let nudge = view.peek().span / 8.0;
                    match event.key() {
                        Key::Enter => { dragged_release.set(None); return; }
                        Key::ArrowLeft => view.with_mut(|view| view.pan(-nudge)),
                        Key::ArrowRight => view.with_mut(|view| view.pan(nudge)),
                        Key::Home => { let target = view.with_mut(TimelineView::go_now); glide(view, target, reduced); }
                        Key::PageUp => ctx.board.step(-1),
                        Key::PageDown => ctx.board.step(1),
                        Key::Character(text) => match text.as_str() {
                            "+" | "=" => view.with_mut(|view| view.zoom(0.8, 0.5)),
                            "-" | "_" => view.with_mut(|view| view.zoom(1.25, 0.5)),
                            "0" => { let target = view.with_mut(TimelineView::go_now); glide(view, target, reduced); }
                            " " => { dragged_release.set(None); return; }
                            _ => return,
                        },
                        _ => return,
                    }
                    event.prevent_default();
                },
                if let Some(lane) = lane {
                    Div { class: "pt-lane",
                        Div { class: "pt-lane-label",
                            strong { "{machine}" }
                            small { "{lane.counts}" }
                        }
                        Div { class: "pt-track", style: "height:{lane.height}px",
                            for (tick, day) in ticks.iter().copied() {
                                span { key: "{tick}", class: if day { "pt-grid day" } else { "pt-grid" }, style: "left:{v.at(tick)}%" }
                            }
                            for (row, rows) in lane.rows.iter().enumerate() {
                                for run in rows.iter().cloned() {
                                    {
                                        let live = run_end(&run).is_none();
                                        let (word, class) = result(&run);
                                        let mut classes = String::from("pt-bar");
                                        if class != "done" { classes.push(' '); classes.push_str(class); }
                                        if cut(&run) { classes.push_str(" cut"); }
                                        let label = format!("{}, {}, {word}, {}", run.title, kind_label(run.kind),
                                            needs::duration(((end_of(&run) - run_start(&run)) / 1000.0) as i64));
                                        let style = format!("left:{}%;width:max(7.2px, {}px);top:{}px;height:{BAR}px",
                                            v.at(shown_from(&run)), shown_px(&run), row as f64 * PITCH + 2.7);
                                        let titled = titled(&run);
                                        let failed = class == "failed";
                                        rsx! {
                                            Button { key: "{run.run_id}", r#type: "button", class: "{classes}", "data-kind": today::kind(run.kind), style,
                                                    aria_label: "{label}", aria_haspopup: "dialog",
                                                    onpointerup: move |event| release(event, true),
                                                    onclick: {
                                                        let run = run.clone();
                                                        move |event| if click_allowed(event) { peek.set(Some(run.clone())); }
                                                    },
                                                    if let Some(bot) = run.bot_id.clone() { BotAvatar { id: bot, size: 11, working: live } }
                                                    if failed { Glyph { name: "error", size: 9 } }
                                                    if titled { span { "{run.title}" } }
                                            }
                                        }
                                    }
                                }
                            }
                            for ghost in lane.near.iter().cloned() {
                                {
                                    let top = lane.height - 5.4 - PITCH + 2.7;
                                    let text = format!("{} {}", clock(ghost.at, &v), ghost.title);
                                    if lane.labelled.contains(&ghost.id) {
                                        rsx! {
                                            Button { key: "{ghost.id}", r#type: "button", class: if v.at(ghost.at) > 60.0 { "pt-ghost flip" } else { "pt-ghost" },
                                                    style: "left:{v.at(ghost.at)}%;top:{top}px;height:{BAR}px",
                                                    onpointerup: move |event| release(event, true),
                                                    onclick: move |event| if click_allowed(event) { ctx.open_scheduled(); },
                                                    if let Some(bot) = ghost.bot.clone() { BotAvatar { id: bot, size: 11 } }
                                                    span { "{text}" }
                                            }
                                        }
                                    } else {
                                        rsx! {
                                            Button { key: "{ghost.id}", r#type: "button", class: "pt-ghost-mark",
                                                style: "left:{v.at(ghost.at)}%;top:{top}px;height:{BAR}px", aria_label: "{text}",
                                                onpointerup: move |event| release(event, true),
                                                onclick: move |event| if click_allowed(event) { ctx.open_scheduled(); } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if loaded {
                    p { class: "pt-quiet", "Nothing has run yet." }
                }
                if shows_now {
                    span { class: "pt-future", aria_hidden: "true" }
                    span { class: "pt-now", aria_hidden: "true" }
                } else if now < v.start {
                    span { class: "pt-future all", aria_hidden: "true" }
                }
            }
            if let Some(first) = later.first() {
                p { class: "pt-later",
                    "Later · "
                    Button { r#type: "button", onclick: move |_| ctx.open_scheduled(),
                        {format!("{} {}", clock(first.at, &v), first.title)} }
                    if later.len() > 1 { " · +{later.len() - 1}" }
                }
            }
        }
        if let Some(run) = peeked {
            RunSheet { run, groups, now, view: v.clone(), on_close: move |_| peek.set(None) }
        }
    }
}

/// A tapped bar's sheet: what ran, when and how it went, then Open chat and,
/// while it runs, Stop.
#[component]
pub(super) fn RunSheet(
    run: RunRecord,
    groups: Groups,
    now: f64,
    view: TimelineView,
    on_close: EventHandler<()>,
) -> Element {
    let ctx = use_context::<Ctx>();
    let gate = use_sheet_gate();
    let agent = (run.kind != RunKind::Workflow)
        .then(|| runner(&ctx.app.read(), &run))
        .unwrap_or_default();
    let who = [agent, run.model.clone().unwrap_or_default()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let start = run_start(&run);
    let end = run_end(&run);
    let when = format!(
        "{}–{} · {}",
        clock(start, &view),
        end.map_or_else(|| "now".to_owned(), |end| clock(end, &view)),
        needs::duration(((end.unwrap_or(now) - start) / 1000.0) as i64)
    );
    let outcome = match end {
        Some(_) => run.report.clone(),
        None => today::run_step(&run).map(str::to_owned),
    }
    .filter(|text| !text.is_empty())
    .unwrap_or_else(|| "—".into());
    let (word, class) = result(&run);
    let live = end.is_none();
    rsx! {
        Sheet { label: "{run.title}", gate, variant: "dashboard", on_close,
            header { class: "pd-sheet-heading pd-peek", "data-kind": today::kind(run.kind),
                Div { class: "pd-peek-face", {face(&run, &groups, 25, live)} }
                h2 { class: "pd-sheet-title", "{run.title}" }
            }
            dl { class: "pd-peek-facts",
                dt { {kind_label(run.kind)} } dd { if who.is_empty() { "—" } else { "{who}" } }
                dt { "Time" } dd { "{when}" }
                dt { "{word}" } dd { class: if class == "failed" { "failed" }, "{outcome}" }
            }
            Div { class: "pd-sheet-options",
                Button { r#type: "button", class: "pd-sheet-option",
                    onclick: { let chat = run.chat_id; move |_| { if gate.swallowed() { return; } on_close.call(()); ctx.open_chat(Some(chat)); } },
                    "Open chat" Glyph { name: "chat", size: 14 } }
                if live {
                    Button { r#type: "button", class: "pd-sheet-option",
                        disabled: run.status == RunLifecycleState::Cancelling,
                        onclick: {
                            let id = run.run_id.clone();
                            move |_| {
                                if gate.swallowed() { return; }
                                let source = crate::features::run_view::capture(ctx.app);
                                let id = id.clone();
                                on_close.call(());
                                source.clone().spawn(super::stop_run(source, ctx.board.reload, id));
                            }
                        },
                        "Stop" Glyph { name: "square", size: 13 } }
                }
            }
        }
    }
}
