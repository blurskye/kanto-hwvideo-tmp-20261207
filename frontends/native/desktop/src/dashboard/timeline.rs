//! The dashboard's clock-owned window and real run lanes.
use super::{
    action_button, data::Scheduled, elapsed_duration, upcoming, Dashboard, DashboardEvent,
};
use crate::{
    icons, motion,
    settings::prefs,
    single_line::SingleLine,
    theme::{px, Theme, MONO},
};
use chrono::{Days, Local, NaiveDate, TimeZone, Timelike};
use gpui::{
    canvas, div, point, prelude::*, relative, svg, Animation, AnimationExt, AnyElement, BoxShadow,
    ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PathBuilder, SharedString, TextRun, Window,
};
use kanto_contracts::runs::{
    history::{RunKind, RunRecord},
    RunLifecycleState,
};
use std::{cell::Cell, collections::HashMap, rc::Rc, time::Duration};

pub(super) struct TimeWindow {
    pub now: i64,
    pub start: i64,
    pub span: i64,
    pub earliest: i64,
    pub latest: i64,
    pub width: Rc<Cell<f32>>,
    day: Option<NaiveDate>,
    zoom_span: i64,
    center: Option<i64>,
    day_bounds: (i64, i64),
    drag: Option<Drag>,
}
/// A press on the timeline: where it started and the window's start then.
struct Drag {
    x: f32,
    start: i64,
    moved: bool,
}
impl TimeWindow {
    pub fn new(now: i64) -> Self {
        let mut view = Self {
            now,
            start: 0,
            span: 6 * 3600,
            earliest: 0,
            latest: 0,
            width: Rc::new(Cell::new(800.)),
            day: None,
            zoom_span: 6 * 3600,
            center: None,
            day_bounds: (0, 0),
            drag: None,
        };
        view.tick(now);
        view
    }
    pub fn tick(&mut self, now: i64) -> bool {
        let today = local(now).date_naive();
        let changed = today != local(self.now).date_naive();
        self.latest = (now + 12 * 3600).max(day_start(today + Days::new(1)));
        if self.day.is_some() && !changed {
            self.now = now;
            return false;
        }
        self.update_window(now);
        true
    }

    fn update_window(&mut self, now: i64) {
        let today = local(now).date_naive();
        if today != local(self.now).date_naive() && self.day.is_none() {
            self.center = None;
        }
        self.now = now;
        self.earliest = day_start(today - Days::new(6));
        let tomorrow = day_start(today + Days::new(1));
        self.latest = (now + 12 * 3600).max(tomorrow);
        self.day = self
            .day
            .filter(|day| *day < today && *day >= local(self.earliest).date_naive());
        if self.is_today() {
            self.span = self.zoom_span;
            let rolling_start = now - (self.span as f64 * 0.78) as i64;
            let (start, end) = (
                day_start(today).min(rolling_start),
                tomorrow.max(rolling_start + self.span),
            );
            self.day_bounds = (start, end);
            self.start = self
                .center
                .map_or(rolling_start, |center| center - self.span / 2)
                .clamp(start, end - self.span);
            return;
        }
        let day = self.selected_day();
        let start = day_start(day);
        let end = day_start(day + Days::new(1));
        self.day_bounds = (start, end);
        self.span = if self.zoom_span == 24 * 3600 {
            end - start
        } else {
            self.zoom_span.min(end - start)
        };
        let center = self.center.unwrap_or(start + (end - start) / 2);
        self.start = (center - self.span / 2).clamp(start, end - self.span);
    }

    pub fn selected_day(&self) -> NaiveDate {
        self.day.unwrap_or_else(|| local(self.now).date_naive())
    }

    pub fn is_today(&self) -> bool {
        self.day.is_none()
    }

    pub fn label(&self) -> String {
        if self.is_today() {
            "Today".into()
        } else if self.selected_day() + Days::new(1) == local(self.now).date_naive() {
            "Yesterday".into()
        } else {
            self.selected_day().format("%a, %-d %b").to_string()
        }
    }

    fn step_day(&mut self, earlier: bool) {
        let today = local(self.now).date_naive();
        let oldest = local(self.earliest).date_naive();
        let mut day = self.selected_day();
        loop {
            day = if earlier {
                day - Days::new(1)
            } else {
                day + Days::new(1)
            };
            if day < oldest || day > today {
                return;
            }
            if local(day_start(day)).date_naive() == day {
                break;
            }
        }
        self.day = (day != today).then_some(day);
        self.center = None;
        self.update_window(self.now);
    }

    fn zoom(&mut self, factor: f64) {
        self.zoom_span =
            ((self.zoom_span as f64 * factor).round() as i64).clamp(2 * 3600, 24 * 3600);
        self.update_window(self.now);
    }

    /// Back on the clock: today, with now four fifths across.
    fn go_now(&mut self) {
        self.day = None;
        self.center = None;
        self.update_window(self.now);
    }

    /// Whether the window follows the clock; a moved window or an earlier day shows "Now".
    pub fn following(&self) -> bool {
        self.day.is_none() && self.center.is_none()
    }

    fn begin_drag(&mut self, x: f32) {
        self.drag = Some(Drag {
            x,
            start: self.start,
            moved: false,
        });
    }

    /// The pressed pointer at `x`: the window follows it within the day. True when it moved.
    fn drag_to(&mut self, x: f32) -> bool {
        let Some(drag) = self.drag.as_mut() else {
            return false;
        };
        if !drag.moved && (x - drag.x).abs() < 3. {
            return false;
        }
        drag.moved = true;
        let shift = ((drag.x - x) / self.width.get().max(1.) * self.span as f32) as i64;
        let (start, end) = self.day_bounds;
        let to = (drag.start + shift).clamp(start, (end - self.span).max(start));
        self.center = Some(to + self.span / 2);
        self.update_window(self.now);
        true
    }

    fn end_drag(&mut self) {
        self.drag = None;
    }

    /// A press that moved is a drag, not a click on the bar under it.
    fn dragged(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.moved)
    }

    pub fn end(&self) -> i64 {
        self.start + self.span
    }
    fn at(&self, time: i64) -> f32 {
        time.saturating_sub(self.start) as f32 / self.span as f32
    }
    fn ticks(&self) -> Vec<i64> {
        let step = if self.span <= 3 * 3600 {
            1800
        } else if self.span <= 8 * 3600 {
            3600
        } else if self.span <= 14 * 3600 {
            7200
        } else {
            10800
        };
        let mut ticks = Vec::new();
        let mut day = local(self.start).date_naive();
        let last = local(self.end()).date_naive();
        while day <= last {
            for second in (0..86_400).step_by(step) {
                let naive = day.and_hms_opt(0, 0, 0).expect("valid midnight")
                    + chrono::Duration::seconds(second);
                let instant = Local.from_local_datetime(&naive);
                ticks.extend(
                    [instant.earliest(), instant.latest()]
                        .into_iter()
                        .flatten()
                        .map(|time| time.timestamp())
                        .filter(|time| (self.start..=self.end()).contains(time)),
                );
            }
            day = day
                .checked_add_days(Days::new(1))
                .expect("next calendar day");
        }
        ticks.sort_unstable();
        ticks.dedup();
        ticks
    }
}
pub(super) fn now() -> i64 {
    Local::now().timestamp()
}
// A skipped date has no interval; use the start of the next date instead.
fn day_start(mut day: NaiveDate) -> i64 {
    loop {
        let midnight = day.and_hms_opt(0, 0, 0).expect("valid midnight");
        if let Some(at) = Local.from_local_datetime(&midnight).earliest() {
            return at.timestamp();
        }
        for minute in 1..1440 {
            let time = midnight + chrono::Duration::minutes(minute);
            if let Some(at) = Local.from_local_datetime(&time).earliest() {
                return (1..60)
                    .rev()
                    .find_map(|second| {
                        Local
                            .from_local_datetime(&(time - chrono::Duration::seconds(second)))
                            .earliest()
                    })
                    .unwrap_or(at)
                    .timestamp();
            }
        }
        day = day
            .checked_add_days(Days::new(1))
            .expect("next calendar day");
    }
}

fn local(time: i64) -> chrono::DateTime<Local> {
    Local.timestamp_opt(time, 0).single().unwrap()
}
pub(super) fn clock(time: i64) -> String {
    Local
        .timestamp_opt(time, 0)
        .single()
        .map(|at| at.format("%H:%M").to_string())
        .unwrap_or_default()
}
pub(super) fn occurrence_time(time: i64, now: i64) -> String {
    if local(time).date_naive() == local(now).date_naive() {
        clock(time)
    } else {
        format!("{} {}", day_label(time, now), clock(time))
    }
}
fn midnight(time: i64) -> bool {
    let at = local(time);
    at.hour() == 0 && at.minute() == 0
}
fn day_label(time: i64, now: i64) -> String {
    let day = local(time).date_naive();
    let today = local(now).date_naive();
    if day == today {
        "Today".into()
    } else if day == today - chrono::Duration::days(1) {
        "Yesterday".into()
    } else {
        local(time).format("%a, %-d %b").to_string()
    }
}
pub(super) fn inside(width: f32, title: &str) -> bool {
    width >= (24. + 7. * title.chars().count() as f32).min(96.)
}
/// First fit by start time, including the mock's two-minute row clearance.
pub(super) fn pack_rows(ranges: &[(i64, i64)]) -> Vec<Vec<usize>> {
    let mut sorted: Vec<_> = (0..ranges.len()).collect();
    sorted.sort_by_key(|&i| ranges[i].0);
    let mut rows: Vec<(i64, Vec<usize>)> = Vec::new();
    for i in sorted {
        let (from, to) = ranges[i];
        if let Some((end, row)) = rows.iter_mut().find(|(end, _)| *end <= from) {
            row.push(i);
            *end = to + 120;
        } else {
            rows.push((to + 120, vec![i]));
        }
    }
    rows.into_iter().map(|(_, row)| row).collect()
}
pub(super) struct GhostLayout {
    pub labelled: HashMap<usize, bool>,
    pub later: Vec<usize>,
}

/// Nearest labels claim their interval first; each machine has its own ghost row.
pub(super) fn ghost_layout(
    ghosts: &[(&str, i64, f32)],
    start: i64,
    end: i64,
    width: f32,
) -> GhostLayout {
    let mut order: Vec<_> = (0..ghosts.len()).collect();
    order.sort_by_key(|&i| ghosts[i].1);
    let mut placed = Vec::new();
    let mut labelled = HashMap::new();
    let mut later = Vec::new();
    for i in order {
        let (machine, at, room) = ghosts[i];
        if at < start {
            continue;
        }
        if at > end {
            later.push(i);
            continue;
        }
        let x = (at - start) as f32 / (end - start) as f32 * width;
        let room = room.min(width * 0.46);
        let flip = width - x < room;
        let from = if flip { x - room } else { x };
        let to = from + room;
        if placed
            .iter()
            .any(|&(lane, left, right)| lane == machine && from < right + 6. && to > left - 6.)
        {
            later.push(i);
        } else {
            placed.push((machine, from, to));
            labelled.insert(i, flip);
        }
    }
    GhostLayout { labelled, later }
}

impl Dashboard {
    /// The day row: earlier and later day around the day's name, then Now and zoom on the right.
    pub(super) fn timeline_controls(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let button = |id: &'static str,
                      icon: &'static str,
                      label: &'static str,
                      enabled: bool,
                      change: fn(&mut TimeWindow),
                      cx: &mut Context<Self>| {
            let glyph = svg()
                .path(icon)
                .size(px(if icon == icons::KIT_RIGHT { 14. } else { 13. }));
            let glyph = if id == "timeline-prev-day" {
                glyph.with_transformation(gpui::Transformation::rotate(gpui::percentage(0.5)))
            } else {
                glyph
            };
            let control = div()
                .id(id)
                .size(px(24.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .when(!enabled, |button| button.opacity(0.3))
                .child(glyph.text_color(theme.muted))
                .when(enabled, |button| {
                    button.tooltip(move |_, cx| cx.new(|_| GhostTooltip(label.into())).into())
                });
            action_button(control, enabled, theme, cx, move |this, cx| {
                change(&mut this.time);
                cx.notify();
            })
        };
        let now = motion::feedback(
            div()
                .id("timeline-now")
                .h(px(24.))
                .pl(px(8.))
                .pr(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(12.))
                .border_1()
                .border_color(theme.accent.opacity(0.45))
                .text_color(theme.accent)
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .cursor_pointer()
                .child(div().size(px(6.)).rounded_full().bg(theme.accent))
                .child("Now")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.time.go_now();
                    cx.notify();
                })),
            theme.accent.opacity(0.12),
            theme.accent.opacity(0.2),
            theme.accent.opacity(0.2),
            true,
        );
        div()
            .flex()
            .items_center()
            .mb(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .ml(px(-6.))
                    .child(button(
                        "timeline-prev-day",
                        icons::KIT_RIGHT,
                        "Earlier day",
                        self.time.selected_day() > local(self.time.earliest).date_naive(),
                        |time| time.step_day(true),
                        cx,
                    ))
                    .child(
                        div()
                            .min_w(px(64.))
                            .text_center()
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(self.time.label()),
                    )
                    .child(button(
                        "timeline-next-day",
                        icons::KIT_RIGHT,
                        "Later day",
                        !self.time.is_today(),
                        |time| time.step_day(false),
                        cx,
                    )),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(!self.time.following(), |row| row.child(now))
                    .child(
                        div()
                            .flex()
                            .gap(px(2.))
                            .child(button(
                                "timeline-zoom-out",
                                icons::KIT_MINUS,
                                "Zoom out",
                                true,
                                |time| time.zoom(1.5),
                                cx,
                            ))
                            .child(button(
                                "timeline-zoom-in",
                                icons::KIT_PLUS,
                                "Zoom in",
                                true,
                                |time| time.zoom(1. / 1.5),
                                cx,
                            )),
                    ),
            )
    }

    pub(super) fn timeline(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = &self.time;
        let width = view.width.get().max(1.);
        let per_second = width / view.span as f32;
        let ticks = view.ticks();
        let ghosts: Vec<_> = self
            .listing
            .iter()
            .flat_map(|listing| &listing.schedules)
            .filter(|item| view.is_today() && upcoming(&item.schedule, view.now))
            .map(|item| {
                // upcoming excludes schedules without a next occurrence.
                let at = item.schedule.next_at.unwrap();
                let text: SharedString = format!(
                    "{} {}",
                    occurrence_time(at, view.now),
                    item.schedule.definition.name
                )
                .into();
                let run = TextRun {
                    len: text.len(),
                    font: gpui::font(theme.sans),
                    color: theme.secondary,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window
                    .text_system()
                    .shape_line(text.clone(), px(11.5), &[run], None);
                let room = (f32::from(line.width) + f32::from(px(16.))).min(width * 0.46);
                (item, at, text, room)
            })
            .collect();
        let layout = ghost_layout(
            &ghosts
                .iter()
                .map(|(item, at, _, room)| (item.machine.as_str(), *at, *room))
                .collect::<Vec<_>>(),
            view.start,
            view.end(),
            width,
        );
        let mut axis = div().relative().h(px(22.)).ml(px(146.));
        for &tick in &ticks {
            let day = midnight(tick);
            if (view.at(tick) - view.at(view.now)).abs() * width < if day { 70. } else { 50. } {
                continue;
            }
            axis = axis.child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(relative(view.at(tick)))
                    .ml(px(if view.at(tick) < 0.03 {
                        0.
                    } else if day {
                        -35.
                    } else {
                        -17.
                    }))
                    .font_family(MONO)
                    .text_size(px(10.5))
                    .font_weight(if day {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if day { theme.secondary } else { theme.muted })
                    .child(if day {
                        day_label(tick, view.now)
                    } else {
                        clock(tick)
                    }),
            );
        }
        axis = axis.when((0. ..=1.).contains(&view.at(view.now)), |axis| {
            axis.child(
                div()
                    .absolute()
                    .top(px(-1.))
                    .left(relative(view.at(view.now)))
                    .ml(px(-29.))
                    .h(px(18.))
                    .px(px(7.))
                    .rounded(px(9.))
                    .bg(theme.text)
                    .text_color(theme.bg)
                    .font_family(MONO)
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(div().size(px(6.)).rounded_full().bg(theme.bg))
                    .child(clock(view.now)),
            )
        });
        let mut lanes = div().relative().flex().flex_col();
        let mut count = 0;
        for machine in self.listing.iter().flat_map(|listing| &listing.machines) {
            let runs: Vec<_> = self
                .listing
                .iter()
                .flat_map(|listing| &listing.history)
                .filter_map(|run| {
                    if run.machine != machine.id {
                        return None;
                    }
                    let record = &run.record;
                    let from = record.created_at.max(view.start);
                    let to = record.settled_at.unwrap_or(view.now).min(view.end());
                    (from < view.end() && to >= from).then_some((run, from, to))
                })
                .collect();
            let near: Vec<_> = ghosts
                .iter()
                .enumerate()
                .filter(|(_, (item, at, _, _))| {
                    item.machine == machine.id && *at >= view.start && *at <= view.end()
                })
                .collect();
            if runs.is_empty() && near.is_empty() {
                continue;
            }
            count += 1;
            let ranges: Vec<_> = runs
                .iter()
                .map(|(run, from, to)| {
                    let shown = (*to - *from) as f32 * per_second;
                    let outside =
                        !inside(shown, &run.record.title) && run.record.created_at >= view.start;
                    let label = if outside {
                        ((7. * run.record.title.chars().count() as f32 + 16.) / per_second).ceil()
                            as i64
                    } else {
                        0
                    };
                    (*from, (*to + label).min(view.end()))
                })
                .collect();
            let rows = pack_rows(&ranges);
            let height = (rows.len() + usize::from(!near.is_empty())).max(1) as f32 * 30. + 8.;
            let live = runs
                .iter()
                .filter(|(run, ..)| run.record.status.is_active())
                .count();
            let done = runs
                .iter()
                .filter(|(run, ..)| run.record.status == RunLifecycleState::Completed)
                .count();
            let mut track = div()
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(height))
                .overflow_hidden();
            let measured = view.width.clone();
            let owner = cx.entity().downgrade();
            track = track.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, _, cx| {
                        let width = f32::from(bounds.size.width);
                        if measured.replace(width) != width {
                            let _ = owner.update(cx, |_, cx| cx.notify());
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
            for &tick in &ticks {
                track = track.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(view.at(tick)))
                        .w(px(if midnight(tick) { 2. } else { 1. }))
                        .bg(if midnight(tick) {
                            theme.line_strong
                        } else {
                            theme.line
                        }),
                );
            }
            for (row, indices) in rows.iter().enumerate() {
                for &index in indices {
                    let (history, from, to) = runs[index];
                    let record = &history.record;
                    let cut = record.created_at < view.start;
                    let shown = (to - from) as f32 * per_second;
                    let available = (view.end() - from) as f32 * per_second;
                    let title_inside = inside(shown, &record.title);
                    let session = history.session.clone();
                    let chat = record.chat_id;
                    let title = record.title.clone();
                    let opened = (session.clone(), title.clone());
                    let id = SharedString::from(format!(
                        "timeline-{}-{}",
                        history.machine, record.run_id
                    ));
                    let bar = run_bar(
                        id,
                        record,
                        shown.max(8.).min(available),
                        title_inside,
                        cut,
                        view.at(record.created_at) > 0.62,
                        view.now,
                        theme,
                        window,
                        cx,
                    )
                    .absolute()
                    .left(relative(view.at(from)))
                    .top(px(row as f32 * 30. + 3.))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !this.time.dragged() {
                            cx.emit(DashboardEvent::Open(session.clone(), chat, title.clone()))
                        }
                    }))
                    .on_key_down(cx.listener(
                        move |_, event: &gpui::KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                cx.emit(DashboardEvent::Open(
                                    opened.0.clone(),
                                    chat,
                                    opened.1.clone(),
                                ));
                                cx.stop_propagation();
                            }
                        },
                    ));
                    track = track.child(bar);
                }
            }
            for (index, (item, at, text, room)) in near {
                let anchor = layout.labelled.get(&index);
                let labelled = anchor.is_some();
                let flip = anchor.copied().unwrap_or(false);
                let marker_width = if labelled { *room } else { 10. };
                let offset = if !labelled {
                    -5.
                } else if flip {
                    -*room
                } else {
                    0.
                };
                let button = schedule_link(
                    SharedString::from(format!(
                        "timeline-ghost-{}-{}",
                        item.machine, item.schedule.id
                    )),
                    item,
                    theme,
                    cx,
                )
                .w(gpui::px(marker_width))
                .h(px(24.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .text_size(px(11.5))
                .timing(Duration::from_millis(150), motion::ease)
                .focus_outline_style(2., 3., 5.);
                let tooltip = text.clone();
                let mut button =
                    button.tooltip(move |_, cx| cx.new(|_| GhostTooltip(tooltip.clone())).into());
                if labelled {
                    button = button
                        .pl(px(7.))
                        .pr(px(9.))
                        .colored_child(
                            theme.line_strong,
                            theme.secondary,
                            theme.secondary,
                            |color| {
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_dashed()
                                    .border_color(color)
                                    .into_any_element()
                            },
                        )
                        .child(div().min_w_0().single_line().child(text.clone()));
                }
                let tick = move |color| {
                    div()
                        .absolute()
                        .top(px(-3.))
                        .w(px(2.))
                        .h(px(30.))
                        .rounded(px(1.))
                        .left(gpui::px(if labelled {
                            if flip {
                                marker_width - 1.
                            } else {
                                -1.
                            }
                        } else {
                            4.
                        }))
                        .bg(color)
                        .into_any_element()
                };
                button = button.colored_child(
                    theme.secondary,
                    if labelled {
                        theme.secondary
                    } else {
                        theme.text
                    },
                    if labelled {
                        theme.secondary
                    } else {
                        theme.text
                    },
                    tick,
                );
                track = track.child(
                    div()
                        .absolute()
                        .left(relative(view.at(*at)))
                        .ml(gpui::px(offset))
                        .top(px(height - 34.))
                        .child(button),
                );
            }
            lanes = lanes.child(
                div()
                    .flex()
                    .gap(px(14.))
                    .py(px(6.))
                    .border_t_1()
                    .border_color(theme.line)
                    .child(
                        div()
                            .w(px(132.))
                            .flex_none()
                            .pt(px(6.))
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .single_line()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(machine.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.muted)
                                    .child(format!("{live} running · {done} done")),
                            ),
                    )
                    .child(track),
            );
        }
        if count == 0
            && self
                .listing
                .as_ref()
                .is_some_and(|listing| listing.history_ready)
        {
            lanes = lanes.child(
                div()
                    .pt(px(26.))
                    .pb(px(18.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child("No runs in this time window."),
            );
        }
        let mut later = div()
            .mt(px(8.))
            .pt(px(8.))
            .border_t_1()
            .border_color(theme.line)
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .text_size(px(11.5))
            .text_color(theme.muted)
            .child("Later");
        for &index in layout.later.iter().take(2) {
            let (item, _, text, _) = &ghosts[index];
            later = later.child("·").child(
                schedule_link(
                    SharedString::from(format!(
                        "timeline-later-{}-{}",
                        item.machine, item.schedule.id
                    )),
                    item,
                    theme,
                    cx,
                )
                .hover(|style| style.underline())
                .active(|style| style.underline())
                .child(text.clone()),
            );
        }
        if layout.later.len() > 2 {
            later = later
                .child("·")
                .child(format!("+{}", layout.later.len() - 2));
        }
        // The clock overlay never receives pointer events.
        let future = view.at(view.now);
        let overlay = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let left = bounds.left() + px(146.) + (bounds.size.width - px(146.)) * future;
                let right = bounds.right();
                let height = f32::from(bounds.size.height);
                let shade = gpui::Bounds::new(
                    point(left, bounds.top()),
                    gpui::size(right - left, bounds.size.height),
                );
                window.with_content_mask(Some(gpui::ContentMask { bounds: shade }), |window| {
                    let mut x = f32::from(left) - height;
                    let angle = 55_f32.to_radians();
                    let slope = angle.cos() / angle.sin();
                    let stripe = 1. / angle.sin();
                    let opacity = if gpui::Rgba::from(theme.bg).r > 0.5 {
                        0.9
                    } else {
                        0.7
                    };
                    while x < f32::from(right) {
                        let mut path = PathBuilder::fill();
                        let bottom = x + height * slope;
                        path.move_to(point(px(x), bounds.top()));
                        path.line_to(point(px(x + stripe), bounds.top()));
                        path.line_to(point(px(bottom + stripe), bounds.bottom()));
                        path.line_to(point(px(bottom), bounds.bottom()));
                        path.close();
                        if let Ok(path) = path.build() {
                            window.paint_path(path, theme.line.opacity(opacity));
                        }
                        x += 8. / angle.sin();
                    }
                });
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(
                        point(left, bounds.top()),
                        gpui::size(px(1.), bounds.size.height),
                    ),
                    theme.text.opacity(0.85),
                ));
            },
        )
        .absolute()
        .inset_0();
        // A press and move pans the window, as in the mock; a press that moved opens nothing.
        div()
            .id("timeline")
            .px(px(16.))
            .pt(px(12.))
            .pb(px(10.))
            .bg(theme.content)
            .cursor(if self.time.dragged() {
                gpui::CursorStyle::ClosedHand
            } else {
                gpui::CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.time.begin_drag(f32::from(event.position.x));
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.time.drag_to(f32::from(event.position.x)) {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.time.end_drag();
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.time.end_drag();
                    cx.notify();
                }),
            )
            .child(axis)
            .rounded(px(10.))
            .border_1()
            .border_color(theme.line)
            .child(lanes.children(((0. ..=1.).contains(&future)).then_some(overlay)))
            .when(!layout.later.is_empty(), |timeline| timeline.child(later))
            .into_any_element()
    }
}

#[cfg(test)]
#[test]
fn moving_between_days_and_zooming_keeps_the_selected_day() {
    let now = Local
        .with_ymd_and_hms(2026, 11, 20, 12, 0, 0)
        .unwrap()
        .timestamp();
    let mut time = TimeWindow::new(now);
    let today = time.selected_day();
    time.step_day(true);
    assert_eq!(time.label(), "Yesterday");
    time.zoom(1.5);
    assert_eq!(time.span, 9 * 3600);
    assert!(!time.tick(now + 1));
    assert_eq!(time.selected_day(), today - Days::new(1));
    time.zoom(10.);
    assert_eq!(time.start, day_start(today - Days::new(1)));
    assert_eq!(time.end(), day_start(today));
    for _ in 0..10 {
        time.step_day(true);
    }
    assert_eq!(time.selected_day(), today - Days::new(6));
    for _ in 0..10 {
        time.step_day(false);
    }
    assert!(time.is_today());
    let late = day_start(today + Days::new(1)) - 30 * 60;
    let today = TimeWindow::new(late);
    assert!(today.end() > day_start(today.selected_day() + Days::new(1)));
    assert!(today.end() <= today.latest);
}

fn schedule_link(
    id: SharedString,
    item: &Scheduled,
    theme: Theme,
    cx: &mut Context<Dashboard>,
) -> motion::Feedback {
    let session = item.session.clone();
    let schedule = item.schedule.id.clone();
    let keyboard = (session.clone(), schedule.clone());
    let clear = gpui::transparent_black();
    motion::feedback(
        div()
            .id(id)
            .relative()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !this.time.dragged() {
                    this.navigate(
                        DashboardEvent::Schedules(session.clone(), Some(schedule.clone())),
                        cx,
                    );
                }
            }))
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.navigate(
                        DashboardEvent::Schedules(keyboard.0.clone(), Some(keyboard.1.clone())),
                        cx,
                    );
                    cx.stop_propagation();
                }
            })),
        clear,
        clear,
        clear,
        true,
    )
    .foreground(theme.secondary, theme.text, theme.text)
    .focus_outline(theme.primary)
    .focus_outline_style(2., 3., 0.)
}

pub(super) struct GhostTooltip(pub(super) SharedString);
impl gpui::Render for GhostTooltip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::tooltip::body(self.0.clone(), window)
    }
}

struct BarMotion {
    hovered: bool,
    pointer_focus: bool,
    focus: gpui::FocusHandle,
    feedback: motion::Transition,
    label: motion::ColorTransition,
    width: motion::Transition,
}
fn run_bar(
    id: SharedString,
    record: &RunRecord,
    width: f32,
    inside: bool,
    cut: bool,
    flip: bool,
    now: i64,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Dashboard>,
) -> gpui::Stateful<Div> {
    let state = window.use_keyed_state(id.clone(), cx, |_, cx| BarMotion {
        hovered: false,
        pointer_focus: false,
        focus: cx.focus_handle().tab_index(0).tab_stop(true),
        feedback: motion::Transition::new(0., Duration::from_millis(180)).with_easing(motion::ease),
        label: motion::ColorTransition::new(Duration::from_millis(150), motion::ease),
        width: motion::Transition::new(width, Duration::from_millis(400))
            .with_easing(|t| t.clamp(0., 1.)),
    });
    let motion = !prefs::reduces_motion();
    let (focus, glow, ink, width) = state.update(cx, |state, _| {
        if !state.focus.is_focused(window) {
            state.pointer_focus = false;
        }
        let hovered = state.hovered || (state.focus.is_focused(window) && !state.pointer_focus);
        (
            state.focus.clone(),
            state
                .feedback
                .draw(if hovered { 1. } else { 0. }, motion, window),
            state.label.draw(
                if hovered { theme.text } else { theme.secondary },
                motion,
                window,
            ),
            state.width.draw(width, motion, window),
        )
    });
    let kind = match record.kind {
        RunKind::Chat => 0x3987e5,
        RunKind::Subagent => 0x008300,
        RunKind::Bot => 0xc98500,
        RunKind::Workflow => 0xd55181,
    };
    let color = if record.status == RunLifecycleState::Failed {
        theme.danger
    } else {
        gpui::Hsla::from(gpui::rgb(kind))
    };
    let stopped = matches!(
        record.status,
        RunLifecycleState::Cancelled | RunLifecycleState::Interrupted
    );
    let live = record.status.is_active();
    let mut fill = div()
        .relative()
        .flex_none()
        .w(gpui::px(width))
        .h(px(24.))
        .rounded(px(7.))
        .when(cut, |fill| fill.rounded_tl(px(0.)).rounded_bl(px(0.)))
        .overflow_hidden()
        .flex()
        .items_center()
        .pl(px(7.))
        .pr(px(8.))
        .text_color(if stopped {
            theme.secondary
        } else {
            gpui::white()
        });
    if stopped {
        fill = fill.border_1().border_color(color).border_l(px(3.));
    } else {
        // CSS brightness(1.1) saturate(1.05), interpolated over .18s ease.
        let brighten = |color: gpui::Hsla| {
            let mut rgb = gpui::Rgba::from(color);
            let luma = 0.213 * rgb.r + 0.715 * rgb.g + 0.072 * rgb.b;
            let channel = |value: f32| {
                ((luma + (value - luma) * (1. + 0.05 * glow)) * (1. + 0.1 * glow)).clamp(0., 1.)
            };
            rgb.r = channel(rgb.r);
            rgb.g = channel(rgb.g);
            rgb.b = channel(rgb.b);
            gpui::Hsla::from(rgb)
        };
        let lit = brighten(motion::mix(color, gpui::white(), 0.12));
        let dark = brighten(motion::mix(color, gpui::black(), 0.14));
        fill = fill.bg(gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(lit, 0.),
            gpui::linear_color_stop(dark, 1.),
        ));
    }
    fill = fill.shadow(vec![BoxShadow {
        color: color.opacity(if live { 0.55 } else { 0.45 * glow }),
        offset: point(px(0.), px(if live { 2. } else { 4. })),
        blur_radius: px(if live { 18. } else { 16. * glow }),
        spread_radius: px(0.),
    }]);
    if inside {
        fill = fill.child(div().single_line().child(record.title.clone()));
    }
    if live {
        if motion {
            let sheen = div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(gpui::px(width * 0.4))
                .bg(gpui::linear_gradient(
                    100.,
                    gpui::linear_color_stop(gpui::white().opacity(0.), 0.),
                    gpui::linear_color_stop(gpui::white().opacity(0.28), 1.),
                ))
                .with_animation(
                    SharedString::from(format!("{id}-sheen")),
                    Animation::new(Duration::from_millis(2800)).repeat(),
                    move |sheen, progress| {
                        sheen.left(px(
                            width * (2.5 - 5. * motion::ease_in_out((progress / 0.55).min(1.)))
                        ))
                    },
                );
            fill = fill.child(sheen);
        }
        fill = fill.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(3.))
                .bg(gpui::white().opacity(0.9)),
        );
    }
    let show_tip = state.read(cx).hovered || focus.is_focused(window);
    let tip = show_tip.then(|| {
        let kind = match record.kind {
            RunKind::Chat => "Chat",
            RunKind::Subagent => "Subagent",
            RunKind::Bot => "Bot",
            RunKind::Workflow => "Workflow",
        };
        let result = if live {
            "Running"
        } else if record.status == RunLifecycleState::Failed {
            "Failed"
        } else if stopped {
            "Stopped"
        } else {
            "Done"
        };
        let duration = elapsed_duration(record.created_at, record.settled_at.unwrap_or(now));
        let detail = if live {
            record.step.as_deref()
        } else {
            record.report.as_deref()
        };
        let tip = div()
            .px(px(11.))
            .py(px(9.))
            .max_w(px(320.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.raised)
            .text_size(px(11.5))
            .line_height(px(16.675))
            .text_color(theme.secondary)
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(record.title.clone()),
            )
            .child(
                [Some(kind), record.model.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · "),
            )
            .child(format!(
                "{} · {}–{} · {}",
                day_label(record.created_at, now),
                clock(record.created_at),
                record.settled_at.map(clock).unwrap_or_else(|| "now".into()),
                duration
            ))
            .child(
                div()
                    .text_color(if live {
                        theme.success
                    } else if record.status == RunLifecycleState::Failed {
                        theme.danger
                    } else if stopped {
                        theme.muted
                    } else {
                        theme.text
                    })
                    .child(match detail {
                        Some(detail) => format!("{result} · {detail}"),
                        None => result.into(),
                    }),
            );
        let tip = if motion {
            tip.with_animation(
                SharedString::from(format!("{id}-tip")),
                Animation::new(Duration::from_millis(140))
                    .with_easing(|t| motion::bezier(t, 0., 0.58, 0., 1.)),
                |tip, t| tip.opacity(t).relative().top(px(-3. * (1. - t))),
            )
            .into_any_element()
        } else {
            tip.into_any_element()
        };
        gpui::deferred(
            div()
                .absolute()
                .top(px(29.))
                .left(gpui::px(if flip { width } else { 0. }))
                .w_0()
                .h_0()
                .child(
                    gpui::anchored()
                        .anchor(if flip {
                            gpui::Corner::TopRight
                        } else {
                            gpui::Corner::TopLeft
                        })
                        .child(tip),
                ),
        )
        .priority(4)
    });
    let hover = state.clone();
    let down = state.clone();
    let keyboard = state.clone();
    div()
        .id(id)
        .track_focus(&focus)
        .h(px(24.))
        .flex()
        .items_center()
        .gap(px(7.))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        // CSS keeps the hover face when pressed; there is no separate :active rule.
        .hover(move |style| style.text_color(theme.text))
        .active(move |style| style.text_color(theme.text))
        .child(fill)
        .when(!inside && !cut, |bar| {
            bar.child(div().text_color(ink).child(record.title.clone()))
        })
        .when_some(tip, |bar, tip| bar.child(tip))
        .on_hover(move |hovered, _, cx| {
            hover.update(cx, |state, cx| {
                state.hovered = *hovered;
                cx.notify();
            })
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&focus);
            down.update(cx, |state, cx| {
                state.pointer_focus = true;
                cx.notify();
            });
        })
        .on_key_down(move |_, _, cx| {
            keyboard.update(cx, |state, cx| {
                state.pointer_focus = false;
                cx.notify();
            })
        })
}
