//! The dashboard timeline's window onto time: where it starts, how much it
//! spans, and whether it follows the clock. Panning, zooming, day steps and the
//! Now snap all move it. Times are milliseconds since the epoch; a day is a
//! local midnight. Rows, ghost labels and day extents are worked out here too,
//! so the drawing only places what this module decides.
use kanto_contracts::runs::history::RunRecord;
use std::collections::BTreeSet;

pub(crate) const MINUTE: f64 = 60_000.0;
pub(crate) const HOUR: f64 = 60.0 * MINUTE;
pub(crate) const DAY: f64 = 24.0 * HOUR;
pub(crate) const SPAN_MIN: f64 = 2.0 * HOUR;
pub(crate) const SPAN_MAX: f64 = 24.0 * HOUR;
/// How far back the timeline goes, today included.
const HISTORY_DAYS: u8 = 7;
/// Where now sits while following: four fifths across, so the next hour of ghosts shows.
pub(crate) const ANCHOR: f64 = 0.78;
/// How long a glide to another day or back to now takes, in ms.
pub(crate) const GLIDE_MS: f64 = 360.0;

/// Where a glide takes the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Target {
    /// Back on the clock; the window follows it again on landing.
    Now,
    /// A window start, off the clock.
    At(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TimelineView {
    pub span: f64,
    pub start: f64,
    /// The window slides with the clock and now stays at the same place on screen.
    pub following: bool,
    pub now: f64,
    /// Explicit offset, or the platform time zone at each instant.
    offset_minutes: Option<i32>,
    /// A glide or fling is moving the window; the clock leaves it alone meanwhile.
    pub moving: bool,
    /// Moves whenever an animation starts or is taken over, so an older one stops.
    pub motion: u64,
}

impl TimelineView {
    pub(crate) fn new(now: f64, offset_minutes: Option<i32>) -> Self {
        let span = 6.0 * HOUR;
        Self {
            span,
            start: now - span * ANCHOR,
            following: true,
            now,
            offset_minutes,
            moving: false,
            motion: 0,
        }
    }
    pub(crate) fn end(&self) -> f64 {
        self.start + self.span
    }
    /// Local midnight before `time`.
    pub(crate) fn day_start(&self, time: f64) -> f64 {
        if let Some(offset) = self.offset_minutes {
            let shift = f64::from(offset) * MINUTE;
            ((time + shift) / DAY).floor() * DAY - shift
        } else {
            crate::platform::clock::local_day_start((time / 1000.0).floor() as i64) as f64 * 1000.0
        }
    }
    pub(crate) fn day_end(&self, day: f64) -> f64 {
        if self.offset_minutes.is_some() {
            day + DAY
        } else {
            crate::platform::clock::local_day_end((day / 1000.0).floor() as i64) as f64 * 1000.0
        }
    }
    pub(crate) fn offset_at(&self, time: f64) -> i32 {
        self.offset_minutes.unwrap_or_else(|| {
            crate::platform::clock::utc_offset_minutes((time / 1000.0).floor() as i64)
        })
    }
    pub(crate) fn earliest(&self) -> f64 {
        (1..HISTORY_DAYS).fold(self.day_start(self.now), |day, _| {
            self.day_start(day - 1000.0)
        })
    }
    pub(crate) fn latest(&self) -> f64 {
        self.now + 12.0 * HOUR
    }
    pub(crate) fn clamp(&self, start: f64) -> f64 {
        start.max(self.earliest()).min(self.latest() - self.span)
    }
    /// Position of a moment across the window, in percent.
    pub(crate) fn at(&self, time: f64) -> f64 {
        (time - self.start) / self.span * 100.0
    }
    pub(crate) fn shows_now(&self) -> bool {
        self.now >= self.start && self.now <= self.end()
    }

    pub(crate) fn tick(&mut self, now: f64) {
        self.now = now;
        if self.following && !self.moving {
            self.start = now - self.span * ANCHOR;
        }
    }
    /// Drag, wheel or arrows: the window moves by `ms` and stops following the clock.
    pub(crate) fn pan(&mut self, ms: f64) {
        self.stop();
        self.following = false;
        self.start = self.clamp(self.start + ms);
    }
    /// Scale the span by `factor`, keeping the moment under `fraction` of the width in place.
    pub(crate) fn zoom(&mut self, factor: f64, fraction: f64) {
        self.stop();
        let pinned = self.start + self.span * fraction;
        self.span = (self.span * factor).clamp(SPAN_MIN, SPAN_MAX);
        self.start = if self.following {
            self.now - self.span * ANCHOR
        } else {
            self.clamp(pinned - self.span * fraction)
        };
    }
    /// Two fingers from a window that began at `start` and spanned `span`: the
    /// span scales by `scale`, and the moment that was under the fingers'
    /// middle (`from`, a fraction of the width) moves to where it is now (`to`).
    /// Following the clock, now stays where it is instead.
    pub(crate) fn pinch(&mut self, start: f64, span: f64, from: f64, scale: f64, to: f64) {
        self.stop();
        self.span = (span * scale).clamp(SPAN_MIN, SPAN_MAX);
        self.start = if self.following {
            self.now - self.span * ANCHOR
        } else {
            self.clamp(start + span * from - self.span * to)
        };
    }
    /// While following the clock, show today's activity even when most of the
    /// timeline is still in yesterday. A manually positioned window follows its midpoint.
    pub(crate) fn day(&self) -> f64 {
        let reference = if self.following {
            self.now
        } else {
            self.start + self.span / 2.0
        };
        self.day_start(reference)
    }
    pub(crate) fn is_today(&self) -> bool {
        self.day() == self.day_start(self.now)
    }
    pub(crate) fn can_step_back(&self) -> bool {
        self.day() > self.earliest()
    }
    /// The day `steps` days from the one in view.
    pub(crate) fn step_target(&self, steps: i32) -> f64 {
        let mut day = self.day();
        if steps < 0 {
            for _ in steps..0 {
                day = self.day_start(day - 1000.0);
            }
        } else {
            for _ in 0..steps {
                day = self.day_end(day);
            }
        }
        day
    }
    /// Earlier days open around what ran that day, with half an hour either
    /// side; today is back on the clock. `extent` is when the target day's runs
    /// began first and ended last. Returns where to glide.
    pub(crate) fn step_day(&mut self, steps: i32, extent: Option<(f64, f64)>) -> Target {
        let target = self.step_target(steps);
        if target >= self.day_start(self.now) {
            return self.go_now();
        }
        let Some((first, last)) = extent else {
            let midpoint = self.start + self.span / 2.0;
            let into_day = midpoint - self.day_start(midpoint);
            let at = (target + into_day).min(self.day_end(target) - 1000.0);
            let start = self.clamp(at - self.span / 2.0);
            return self.begin(Target::At(start));
        };
        let from = target.max(first - 30.0 * MINUTE);
        let to = self.day_end(target).min(last + 30.0 * MINUTE);
        self.stop();
        self.span = (to - from).clamp(SPAN_MIN, SPAN_MAX);
        let start = self.clamp(from - (self.span - (to - from)) / 2.0);
        self.begin(Target::At(start))
    }
    /// Snap back to the clock; the window glides there and then follows again.
    pub(crate) fn go_now(&mut self) -> Target {
        self.begin(Target::Now)
    }
    fn begin(&mut self, target: Target) -> Target {
        self.stop();
        self.following = false;
        self.moving = true;
        target
    }
    fn goal(&self, target: Target) -> f64 {
        match target {
            Target::Now => self.now - self.span * ANCHOR,
            Target::At(start) => start,
        }
    }
    /// One glide frame: `eased` of the way from `from` to the target.
    pub(crate) fn glide_frame(&mut self, from: f64, target: Target, eased: f64) {
        self.start = from + (self.goal(target) - from) * eased;
    }
    /// The glide ends on its target; reduced motion lands at once.
    pub(crate) fn land(&mut self, target: Target) {
        self.start = self.goal(target);
        self.moving = false;
        self.following = target == Target::Now;
    }
    /// A fling after a touch drag starts from the window where it is.
    pub(crate) fn fling(&mut self) {
        self.stop();
        self.moving = true;
    }
    /// One fling frame of `dt` ms at `speed` (ms of time per ms). Returns the
    /// next frame's speed, or `None` once it has settled.
    pub(crate) fn fling_frame(&mut self, speed: f64, dt: f64) -> Option<f64> {
        let dt = dt.min(48.0);
        if dt <= 0.0 {
            return Some(speed);
        }
        let before = self.start;
        self.start = self.clamp(self.start + speed * dt);
        let next = speed * 0.94_f64.powf(dt / 16.0);
        if next.abs() < 0.000_02 || self.start == before {
            self.moving = false;
            return None;
        }
        Some(next)
    }
    /// Stops a running glide or fling.
    pub(crate) fn stop(&mut self) {
        self.moving = false;
        self.motion += 1;
    }

    /// Hour ticks for the span: half hours when zoomed in, up to three hours for a whole day.
    pub(crate) fn ticks(&self) -> Vec<f64> {
        let step = if self.span <= 3.0 * HOUR {
            30.0 * MINUTE
        } else if self.span <= 8.0 * HOUR {
            HOUR
        } else if self.span <= 14.0 * HOUR {
            2.0 * HOUR
        } else {
            3.0 * HOUR
        };
        let mut cursor = (self.start / 1000.0).ceil() as i64;
        let end = (self.end() / 1000.0).floor() as i64;
        let step = (step / 1000.0) as i64;
        let mut ticks = Vec::new();
        while cursor <= end {
            let offset = self.offset_at(cursor as f64 * 1000.0);
            let local = cursor + i64::from(offset) * 60;
            let tick = cursor + (-local).rem_euclid(step);
            let until = tick.min(end);
            if self.offset_at(until as f64 * 1000.0) != offset {
                // Re-align the grid at the clock change, including repeated hours.
                let (mut lo, mut hi) = (cursor, until);
                while hi - lo > 1 {
                    let mid = lo + (hi - lo) / 2;
                    if self.offset_at(mid as f64 * 1000.0) == offset {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                cursor = hi;
                continue;
            }
            if tick > end {
                break;
            }
            ticks.push(tick as f64 * 1000.0);
            cursor = tick + 1;
        }
        ticks
    }
    /// Midnights inside the window: a day line with the date.
    pub(crate) fn midnights(&self) -> Vec<f64> {
        let mut marks = Vec::new();
        let mut mark = self.day_start(self.start);
        if mark < self.start {
            mark = self.day_end(mark);
        }
        while mark <= self.end() {
            marks.push(mark);
            mark = self.day_end(mark);
        }
        marks
    }

    pub(crate) fn axis_ticks(&self) -> Vec<(f64, bool)> {
        let midnights = self.midnights();
        let mut ticks: Vec<_> = self
            .ticks()
            .into_iter()
            .filter(|tick| !midnights.contains(tick))
            .map(|tick| (tick, false))
            .chain(midnights.iter().copied().map(|tick| (tick, true)))
            .collect();
        ticks.sort_by(|a, b| a.0.total_cmp(&b.0));
        ticks
    }
    /// A tick's label gives way to the now tag: it shows only when it sits far
    /// enough from now in a track `width` px wide.
    pub(crate) fn tick_shown(&self, tick: f64, width: f64) -> bool {
        let room = if self.midnights().contains(&tick) {
            70.0
        } else {
            50.0
        };
        !self.shows_now() || (self.at(tick) - self.at(self.now)).abs() / 100.0 * width > room
    }
    /// Something running from `start` to `end` touches the window, with `margin` either side.
    pub(crate) fn touches(&self, start: f64, end: f64, margin: f64) -> bool {
        end >= self.start - margin && start <= self.end() + margin
    }
    /// The days before today the window and a quarter span either side reach
    /// into, as unix seconds of their local midnights. Today is read on its own.
    pub(crate) fn earlier_days(&self) -> Vec<i64> {
        let margin = self.span / 4.0;
        let today = self.day_start(self.now);
        let mut day = self.day_start((self.start - margin).max(self.earliest()));
        let last = self.day_start(self.end() + margin);
        let mut days = Vec::new();
        while day <= last && day < today {
            days.push((day / 1000.0) as i64);
            day = self.day_end(day);
        }
        days
    }
}

/// Fingers on the phone's timeline: one drags, and flings when it lets go
/// while moving; two pinch around their midpoint. `x` is px across the track.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Touches {
    /// Pointer id, x and y of each finger down.
    points: Vec<(i32, f64, f64)>,
    dragging: bool,
    /// A drag or pinch moved the window, so the tap that ends it opens nothing.
    moved: bool,
    last_x: f64,
    last_time: f64,
    /// px per ms, smoothed.
    velocity: f64,
    /// The window and fingers when the pinch began: start, span, finger
    /// distance and their middle as a fraction of the width.
    pinch: Option<(f64, f64, f64, f64)>,
}

impl Touches {
    /// Something is held, so moves change the window.
    pub(crate) fn active(&self) -> bool {
        !self.points.is_empty()
    }
    pub(crate) fn moved_pointer(&self, id: i32) -> bool {
        self.moved && self.points.iter().any(|point| point.0 == id)
    }
    fn distance(&self) -> f64 {
        match self.points.as_slice() {
            [a, b, ..] => (a.1 - b.1).hypot(a.2 - b.2),
            _ => 0.0,
        }
    }
    fn midpoint(&self) -> f64 {
        match self.points.as_slice() {
            [a, b, ..] => (a.1 + b.1) / 2.0,
            _ => 0.0,
        }
    }
    /// A finger (or the mouse) went down at `time` ms.
    pub(crate) fn down(
        &mut self,
        id: i32,
        x: f64,
        y: f64,
        time: f64,
        width: f64,
        view: &TimelineView,
    ) {
        // The first two pointers own the gesture until they lift.
        if self.points.len() >= 2 || self.points.iter().any(|point| point.0 == id) {
            return;
        }
        self.points.push((id, x, y));
        match self.points.len() {
            1 => {
                self.dragging = true;
                self.moved = false;
                self.last_x = x;
                self.last_time = time;
                self.velocity = 0.0;
            }
            2 => {
                self.pinch = Some((
                    view.start,
                    view.span,
                    self.distance(),
                    self.midpoint() / width.max(1.0),
                ));
                self.dragging = false;
            }
            _ => {}
        }
    }
    /// A held finger moved: one pans the window, two zoom it around their middle.
    pub(crate) fn moved_to(
        &mut self,
        id: i32,
        x: f64,
        y: f64,
        time: f64,
        width: f64,
        view: &mut TimelineView,
    ) {
        let Some(point) = self.points.iter_mut().find(|point| point.0 == id) else {
            return;
        };
        point.1 = x;
        point.2 = y;
        let width = width.max(1.0);
        if self.points.len() == 2 {
            if let Some((start, span, distance, middle)) = self.pinch {
                let scale = distance / self.distance().max(1.0);
                view.pinch(start, span, middle, scale, self.midpoint() / width);
                self.moved = true;
            }
            return;
        }
        if !self.dragging {
            return;
        }
        let dx = x - self.last_x;
        if dx.abs() < 1.0 {
            return;
        }
        let dt = (time - self.last_time).max(1.0);
        self.moved = true;
        view.pan(-dx * view.span / width);
        self.velocity = self.velocity * 0.4 + dx / dt * 0.6;
        self.last_x = x;
        self.last_time = time;
    }
    /// A finger lifted. A touch drag let go while still moving returns its
    /// fling speed, in ms of time per ms.
    pub(crate) fn up(
        &mut self,
        id: i32,
        time: f64,
        touch: bool,
        width: f64,
        view: &TimelineView,
    ) -> Option<f64> {
        let held = self.points.len();
        self.points.retain(|point| point.0 != id);
        if self.points.len() == held {
            return None;
        }
        self.pinch = None;
        if !self.points.is_empty() {
            self.dragging = false;
            return None;
        }
        let fling =
            (self.dragging && touch && self.velocity.abs() > 0.05 && time - self.last_time < 80.0)
                .then(|| -self.velocity * view.span / width.max(1.0));
        self.dragging = false;
        fling
    }
    /// The browser took the touch over, to scroll the page.
    pub(crate) fn cancel(&mut self) {
        self.points.clear();
        self.dragging = false;
        self.pinch = None;
    }
    /// True once after a drag or pinch moved the window: the tap that ends it opens nothing.
    pub(crate) fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.moved)
    }
}

/// When a run started, in ms.
pub(crate) fn run_start(run: &RunRecord) -> f64 {
    run.created_at as f64 * 1000.0
}
/// When a run ended, in ms; `None` while it still goes.
pub(crate) fn run_end(run: &RunRecord) -> Option<f64> {
    (!run.status.is_active())
        .then_some(run.settled_at)
        .flatten()
        .map(|at| at.max(run.created_at) as f64 * 1000.0)
}

/// Runs packed into rows so overlapping ones never sit on top of each other
/// (first fit, by start). `range` is the room a run takes on its row, label
/// included, when that is wider than the bar.
pub(crate) fn pack_rows<T: Clone>(items: &[T], range: impl Fn(&T) -> (f64, f64)) -> Vec<Vec<T>> {
    pack_intervals(items.iter().map(range))
        .into_iter()
        .map(|row| row.into_iter().map(|index| items[index].clone()).collect())
        .collect()
}

/// Pack each interval once, returning indices so callers can borrow visible records.
pub(crate) fn pack_intervals(intervals: impl IntoIterator<Item = (f64, f64)>) -> Vec<Vec<usize>> {
    use std::{cmp::Reverse, collections::BinaryHeap};

    let mut sorted: Vec<_> = intervals.into_iter().enumerate().collect();
    sorted.sort_by(|(_, (start, _)), (_, (other, _))| start.total_cmp(other));
    let mut occupied = BinaryHeap::<Reverse<(i64, usize)>>::new();
    let mut available = BinaryHeap::<Reverse<usize>>::new();
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for (item, (from, to)) in sorted {
        let from = from.floor() as i64;
        while occupied
            .peek()
            .is_some_and(|Reverse((end, _))| *end <= from)
        {
            let Some(Reverse((_, row))) = occupied.pop() else {
                break;
            };
            available.push(Reverse(row));
        }
        let row = available.pop().map_or_else(
            || {
                rows.push(Vec::new());
                rows.len() - 1
            },
            |Reverse(row)| row,
        );
        rows[row].push(item);
        let end = (to + 2.0 * MINUTE).ceil() as i64;
        occupied.push(Reverse((end, row)));
    }
    rows
}

/// A scheduled occurrence past now: a ghost on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ghost {
    pub id: String,
    pub title: String,
    pub bot: Option<String>,
    /// The schedule asks before it runs.
    pub at: f64,
}

/// Which ghosts on one row keep their dashed label: the nearest first, then
/// each one whose label clears the labels already placed. The rest show only
/// their marker and are listed on the Later line. `x` is a ghost's position in
/// px, `room` its label's width in px, `flip` whether the label sits left of it.
pub(crate) fn labelled_ghosts(
    ghosts: &[Ghost],
    x: impl Fn(&Ghost) -> f64,
    room: impl Fn(&Ghost) -> f64,
    flip: impl Fn(&Ghost) -> bool,
) -> BTreeSet<String> {
    const GAP: f64 = 6.0;
    let mut sorted: Vec<&Ghost> = ghosts.iter().collect();
    sorted.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut placed: Vec<(f64, f64)> = Vec::new();
    let mut kept = BTreeSet::new();
    for ghost in sorted {
        let from = if flip(ghost) {
            x(ghost) - room(ghost)
        } else {
            x(ghost)
        };
        let to = from + room(ghost);
        if placed
            .iter()
            .any(|(left, right)| from < right + GAP && to > left - GAP)
        {
            continue;
        }
        placed.push((from, to));
        kept.insert(ghost.id.clone());
    }
    kept
}

/// When a day's settled runs began first and ended last, inside the day and
/// the next morning, or `None` for a day with nothing.
pub(crate) fn day_extent(view: &TimelineView, runs: &[RunRecord], day: f64) -> Option<(f64, f64)> {
    let next = view.day_end(day);
    let spans: Vec<(f64, f64)> = runs
        .iter()
        .filter_map(|run| run_end(run).map(|end| (run_start(run), end)))
        .filter(|(start, end)| *end >= day && *start < next)
        .collect();
    let first = spans.iter().map(|(start, _)| *start).reduce(f64::min)?;
    let last = spans.iter().map(|(_, end)| *end).reduce(f64::max)?;
    Some((first.max(day), last.min(next)))
}

/// "Today", "Yesterday", then the date: "Sat 14 Nov".
pub(crate) fn day_label(view: &TimelineView, day: f64) -> String {
    let today = view.day_start(view.now);
    if day == today {
        return "Today".into();
    }
    if day == view.day_start(today - 1000.0) {
        return "Yesterday".into();
    }
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let local = ((day + f64::from(view.offset_at(day)) * MINUTE) / DAY).floor() as i64;
    let (_, month, date) =
        kanto_frontend_shared::presentation::relative_time::civil_from_days(local);
    format!(
        "{} {date} {}",
        WEEKDAYS[local.rem_euclid(7) as usize],
        MONTHS[(month - 1) as usize]
    )
}

/// Every run the timeline knows: today's first (they are the freshest), then
/// each earlier day's; a run that spans midnight is in two days and drawn once.
pub(crate) fn merged<'a>(
    today: impl IntoIterator<Item = &'a RunRecord>,
    earlier: impl IntoIterator<Item = &'a RunRecord>,
) -> Vec<RunRecord> {
    let mut seen = BTreeSet::new();
    today
        .into_iter()
        .chain(earlier)
        .filter(|run| seen.insert(run.run_id.clone()))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::motion::ease_out;
    use kanto_contracts::runs::{
        history::{RunKind, RunOrigin},
        RunLifecycleState,
    };
    use std::collections::BTreeMap;

    /// 2026-11-15 20:10 UTC.
    const NOW: f64 = 1_794_773_400_000.0;

    fn run(id: &str, start: f64, end: Option<f64>) -> RunRecord {
        RunRecord {
            run_id: id.into(),
            chat_id: 1,
            parent_run_id: None,
            kind: RunKind::Chat,
            title: id.into(),
            agent_id: None,
            agent_name: None,
            assignment: None,
            model: None,
            project_id: None,
            bot_id: None,
            origin: RunOrigin::Session,
            created_at: (start / 1000.0) as i64,
            settled_at: end.map(|end| (end / 1000.0) as i64),
            status: if end.is_some() {
                RunLifecycleState::Completed
            } else {
                RunLifecycleState::Running
            },
            worker_count: 0,
            step: None,
            report: None,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn timeline_follows_the_clock_pans_and_zooms_within_bounds_and_steps_days() {
        let now = NOW;
        let mut view = TimelineView::new(now, Some(0));
        assert!(view.following);
        assert!(close(view.at(now), ANCHOR * 100.0));
        assert!(view.is_today());
        view.tick(now + 10.0 * MINUTE);
        assert!(close(view.at(now + 10.0 * MINUTE), ANCHOR * 100.0));
        // A pan leaves the clock; the window never runs past the history or far into the future.
        view.pan(-3.0 * HOUR);
        assert!(!view.following);
        assert_eq!(
            view.start,
            now + 10.0 * MINUTE - view.span * ANCHOR - 3.0 * HOUR
        );
        view.pan(-30.0 * DAY);
        assert_eq!(view.start, view.earliest());
        view.pan(60.0 * DAY);
        assert_eq!(view.end(), view.latest());
        // Zoom keeps the span inside its limits.
        view.zoom(100.0, 0.5);
        assert_eq!(view.span, SPAN_MAX);
        view.zoom(0.0001, 0.5);
        assert_eq!(view.span, SPAN_MIN);
        // While following, a zoom keeps now where it is; off the clock it keeps the pinned moment.
        let target = view.go_now();
        view.land(target);
        view.zoom(2.0, 0.5);
        assert!(close(view.at(view.now), ANCHOR * 100.0));
        view.pan(-HOUR);
        let pinned = view.start + view.span / 4.0;
        view.zoom(0.5, 0.25);
        assert!((view.start + view.span / 4.0 - pinned).abs() < 1e-3);
        // Days: back lands on yesterday; forward from yesterday is back on the clock.
        let target = view.go_now();
        view.land(target);
        let target = view.step_day(-1, None);
        view.land(target);
        assert!(!view.is_today());
        assert_eq!(day_label(&view, view.day()), "Yesterday");
        let target = view.step_day(1, None);
        assert_eq!(target, Target::Now);
        view.land(target);
        assert!(view.is_today());
        assert!(view.following);
    }

    #[test]
    fn following_uses_the_current_local_day_even_when_the_midpoint_is_yesterday() {
        for offset in [-480, 330] {
            let midnight = 20_000.0 * DAY - f64::from(offset) * MINUTE;
            let mut view = TimelineView::new(midnight - MINUTE, Some(offset));
            assert_eq!(view.day(), midnight - DAY);
            view.tick(midnight + MINUTE);
            assert_eq!(view.day_start(view.start + view.span / 2.0), midnight - DAY);
            assert_eq!(view.day(), midnight);
            assert!(view.is_today());
            assert!(close(view.at(view.now), ANCHOR * 100.0));

            let yesterday = view.step_day(-1, None);
            view.land(yesterday);
            assert_eq!(view.day(), midnight - DAY);
            assert!(!view.is_today());
            assert_eq!(view.step_day(1, None), Target::Now);
            view.land(Target::Now);
            assert_eq!(view.day(), midnight);
        }
    }

    #[test]
    fn timeline_glides_leave_the_clock_until_they_land() {
        let mut view = TimelineView::new(NOW, Some(0));
        view.pan(-2.0 * HOUR);
        let from = view.start;
        let target = view.go_now();
        assert!(view.moving && !view.following);
        // The clock does not move a window that is gliding.
        view.tick(NOW + 1000.0);
        assert_eq!(view.start, from);
        view.glide_frame(from, target, ease_out(0.5));
        let goal = view.now - view.span * ANCHOR;
        assert!(view.start > from && view.start < goal);
        view.land(target);
        assert!(view.following && !view.moving);
        assert!(close(view.start, goal));
        // A pan takes over: the motion count moves, so a running glide stops.
        let motion = view.motion;
        view.go_now();
        view.pan(HOUR);
        assert!(view.motion > motion && !view.moving);
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
    }

    #[test]
    fn timeline_fling_slows_down_and_stops_at_the_edge() {
        let mut view = TimelineView::new(NOW, Some(0));
        view.pan(-HOUR);
        view.fling();
        let mut speed = Some(200_000.0);
        let mut frames = 0;
        while let Some(current) = speed {
            speed = view.fling_frame(current, 16.0);
            frames += 1;
            assert!(frames < 2000);
        }
        assert!(!view.moving);
        assert_eq!(view.end(), view.latest(), "it ran into the future's edge");
    }

    #[test]
    fn timeline_day_step_opens_around_that_days_runs_clamped_to_the_day() {
        let view_now = NOW;
        let mut view = TimelineView::new(view_now, Some(0));
        let yesterday = view.day_start(view_now) - DAY;
        let runs = vec![
            run("a", yesterday + 9.0 * HOUR, Some(yesterday + 10.0 * HOUR)),
            run("b", yesterday + 12.0 * HOUR, Some(yesterday + 13.5 * HOUR)),
            run("today", view_now - HOUR, None),
        ];
        let (first, last) = day_extent(&view, &runs, yesterday).unwrap();
        assert_eq!(
            (first, last),
            (yesterday + 9.0 * HOUR, yesterday + 13.5 * HOUR)
        );
        assert_eq!(view.step_target(-1), yesterday);
        let target = view.step_day(-1, Some((first, last)));
        view.land(target);
        assert_eq!(view.day(), yesterday);
        assert!(view.start <= first);
        assert!(view.end() >= last);
        assert!(view.start >= yesterday - view.span);
        assert!(view.span <= SPAN_MAX);
        assert_eq!(day_extent(&view, &runs, yesterday - 10.0 * DAY), None);
    }

    #[test]
    fn timeline_ticks_midnights_and_day_labels() {
        // 2026-11-15 01:00 UTC.
        let now = NOW - 19.0 * HOUR - 10.0 * MINUTE;
        let view = TimelineView::new(now, Some(0));
        let ticks = view.ticks();
        assert!(ticks
            .iter()
            .all(|tick| *tick >= view.start && *tick <= view.end()));
        assert!(ticks.iter().all(|tick| tick % HOUR == 0.0));
        let today = view.day_start(now);
        assert_eq!(view.midnights(), vec![today]);
        assert_eq!(day_label(&view, today), "Today");
        assert_eq!(day_label(&view, today - DAY), "Yesterday");
        assert_eq!(day_label(&view, today - 2.0 * DAY), "Fri 13 Nov");
        // Ticks and midnights follow the local clock, not UTC.
        let east = TimelineView::new(now, Some(90));
        assert!(east
            .ticks()
            .iter()
            .all(|tick| (tick + 90.0 * MINUTE) % HOUR == 0.0));
        assert_eq!(east.day_start(now), today - 90.0 * MINUTE);
    }

    #[test]
    fn timeline_now_tag_hides_the_ticks_it_would_cover() {
        let mut view = TimelineView::new(NOW, Some(0));
        let width = 600.0;
        // 6 h over 600 px: 100 px an hour, so a tick within 30 min of now hides.
        let near = view
            .ticks()
            .into_iter()
            .find(|tick| (tick - view.now).abs() < 30.0 * MINUTE)
            .unwrap();
        assert!(!view.tick_shown(near, width));
        let far = view
            .ticks()
            .into_iter()
            .find(|tick| (tick - view.now).abs() > HOUR)
            .unwrap();
        assert!(view.tick_shown(far, width));
        // Once now is out of view, every tick shows.
        view.pan(-12.0 * HOUR);
        assert!(view.tick_shown(near, width));
    }

    #[test]
    fn timeline_run_spanning_midnight_is_on_both_days_and_drawn_once() {
        let mut view = TimelineView::new(NOW, Some(0));
        let today = view.day_start(NOW);
        let late = run("late", today - 30.0 * MINUTE, Some(today + 30.0 * MINUTE));
        let yesterday_secs = ((today - DAY) / 1000.0) as i64;
        let mut days = BTreeMap::new();
        days.insert(yesterday_secs, vec![late.clone()]);
        let all = merged(std::slice::from_ref(&late), days.values().rev().flatten());
        assert_eq!(all.len(), 1);
        assert!(day_extent(&view, &all, today - DAY).is_some());
        assert!(day_extent(&view, &all, today).is_some());
        // A window that straddles midnight asks for yesterday and reads today on its own.
        view.pan(-(NOW - today) + view.span * (ANCHOR - 0.5));
        assert_eq!(view.earlier_days(), vec![yesterday_secs]);
        // Nothing earlier than the history is asked for.
        view.pan(-30.0 * DAY);
        assert!(view
            .earlier_days()
            .iter()
            .all(|day| *day as f64 * 1000.0 >= view.earliest()));
    }

    #[test]
    fn timeline_bars_pack_into_rows_by_their_room_label_included() {
        let now = 10.0 * HOUR;
        let a = run("a", 0.0, Some(30.0 * MINUTE));
        let b = run("b", 40.0 * MINUTE, Some(60.0 * MINUTE));
        let c = run("c", 50.0 * MINUTE, None);
        let d = run("d", 2.0 * HOUR, Some(3.0 * HOUR));
        let range = |run: &RunRecord| (run_start(run), run_end(run).unwrap_or(now));
        let ids = |rows: Vec<Vec<RunRecord>>| {
            rows.into_iter()
                .map(|row| row.into_iter().map(|run| run.run_id).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(pack_rows(&[a.clone(), b.clone(), c, d], range)),
            [vec!["a", "b", "d"], vec!["c"]]
        );
        // A label after `a` reaches past `b`'s start, so `b` moves down a row.
        let labelled = |run: &RunRecord| {
            let (from, to) = range(run);
            (
                from,
                to + if run.run_id == "a" {
                    15.0 * MINUTE
                } else {
                    0.0
                },
            )
        };
        assert_eq!(ids(pack_rows(&[a, b], labelled)), [vec!["a"], vec!["b"]]);
    }

    #[test]
    fn timeline_phone_swipe_pans_flings_and_swallows_the_tap() {
        let mut view = TimelineView::new(NOW, Some(0));
        let mut touches = Touches::default();
        let width = 360.0;
        let start = view.start;
        touches.down(1, 200.0, 10.0, 0.0, width, &view);
        // Half a pixel is not a move; a tap still opens the bar under it.
        touches.moved_to(1, 200.5, 10.0, 8.0, width, &mut view);
        assert_eq!(view.start, start);
        // Swiping right by 60 px shows earlier time: a sixth of a 360 px track.
        touches.moved_to(1, 230.0, 10.0, 16.0, width, &mut view);
        touches.moved_to(1, 260.0, 10.0, 32.0, width, &mut view);
        assert!((view.start - (start - view.span / 6.0)).abs() < 1.0);
        assert!(!view.following);
        let speed = touches
            .up(1, 40.0, true, width, &view)
            .expect("still moving: a fling");
        assert!(speed < 0.0, "the fling keeps going back in time");
        assert!(!touches.active());
        assert!(
            touches.take_moved(),
            "the tap that ends a swipe opens nothing"
        );
        assert!(!touches.take_moved());
        // A mouse, or a finger that stopped before lifting, does not fling.
        touches.down(1, 100.0, 10.0, 100.0, width, &view);
        touches.moved_to(1, 140.0, 10.0, 116.0, width, &mut view);
        assert_eq!(touches.up(1, 117.0, false, width, &view), None);
        touches.down(1, 100.0, 10.0, 200.0, width, &view);
        touches.moved_to(1, 140.0, 10.0, 216.0, width, &mut view);
        assert_eq!(touches.up(1, 400.0, true, width, &view), None);
    }

    #[test]
    fn timeline_phone_pinch_zooms_around_the_fingers() {
        let mut view = TimelineView::new(NOW, Some(0));
        view.pan(-HOUR);
        let mut touches = Touches::default();
        let width = 400.0;
        let span = view.span;
        touches.down(1, 150.0, 0.0, 0.0, width, &view);
        touches.down(2, 250.0, 0.0, 5.0, width, &view);
        touches.down(3, 380.0, 0.0, 10.0, width, &view);
        assert_eq!(touches.up(3, 12.0, true, width, &view), None);
        // The moment under the fingers' middle (200 px, half way) stays there.
        let pinned = view.start + view.span / 2.0;
        // Spreading the fingers to twice their distance halves the span.
        touches.moved_to(1, 100.0, 0.0, 20.0, width, &mut view);
        touches.moved_to(2, 300.0, 0.0, 20.0, width, &mut view);
        assert!((view.span - span / 2.0).abs() < 1.0);
        assert!((view.start + view.span / 2.0 - pinned).abs() < 1.0);
        // Pinching in again zooms out from the span the pinch began with.
        touches.moved_to(1, 175.0, 0.0, 30.0, width, &mut view);
        touches.moved_to(2, 225.0, 0.0, 30.0, width, &mut view);
        assert!((view.span - (span * 2.0).min(SPAN_MAX)).abs() < 1.0);
        // Lifting one finger ends the pinch without a fling or a drag.
        assert_eq!(touches.up(2, 40.0, true, width, &view), None);
        let start = view.start;
        touches.moved_to(1, 300.0, 0.0, 50.0, width, &mut view);
        assert_eq!(view.start, start, "the finger left behind does not drag");
        assert_eq!(touches.up(1, 60.0, true, width, &view), None);
        assert!(touches.take_moved());
        // A cancelled touch lets go of everything.
        touches.down(3, 10.0, 0.0, 70.0, width, &view);
        touches.cancel();
        assert!(!touches.active());
    }

    #[test]
    fn timeline_ghost_labels_that_would_collide_give_way() {
        let ghost = |id: &str, at: f64| Ghost {
            id: id.into(),
            title: id.into(),
            bot: None,
            at,
        };
        let ghosts = [
            ghost("c", 40.0 * MINUTE),
            ghost("a", 0.0),
            ghost("b", 20.0 * MINUTE),
            ghost("far", 600.0 * MINUTE),
        ];
        let x = |g: &Ghost| g.at / MINUTE;
        let kept = |set: BTreeSet<String>| set.into_iter().collect::<Vec<_>>();
        assert_eq!(
            kept(labelled_ghosts(&ghosts, x, |_| 100.0, |_| false)),
            ["a", "far"]
        );
        // Flipped labels sit left of their marker.
        assert_eq!(
            kept(labelled_ghosts(&ghosts, x, |_| 15.0, |g| g.id == "b")),
            ["a", "c", "far"]
        );
        assert_eq!(
            kept(labelled_ghosts(&ghosts, x, |_| 10.0, |_| false)),
            ["a", "b", "c", "far"]
        );
    }
}
