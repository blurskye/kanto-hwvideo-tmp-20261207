// The dashboard timeline's window onto time: where it starts, how much it
// spans, and whether it follows the clock. Panning, zooming, day steps and the
// Now snap all move it. Times are milliseconds since the epoch; a day is a
// local midnight. Rows, ghost labels and day extents are worked out here too,
// so the painter only places what this file decides. The same math as the
// web's `features/workspace/timeline.rs`, with the same tests.
import 'dart:math' as math;

import '../rust/api.dart' as api;

const double minute = 60000;
const double hour = 60 * minute;
const double day = 24 * hour;
const double spanMin = 2 * hour;
const double spanMax = 24 * hour;

/// How far back the timeline goes, today included.
const double historyDays = 7;

/// Where now sits while following: four fifths across, so the next hour of ghosts shows.
const double anchor = 0.78;

/// How long a glide to another day or back to now takes.
const glide = Duration(milliseconds: 360);

/// Eases out: fast at first, settling at the end.
double easeOut(double t) => 1 - math.pow(1 - t, 3).toDouble();

/// Where a glide takes the window: back on the clock (`at == null`, following
/// again on landing), or to a window start off the clock.
class Target {
  const Target.now() : at = null;
  const Target.at(double this.at);
  final double? at;
  bool get isNow => at == null;

  @override
  bool operator ==(Object other) => other is Target && other.at == at;
  @override
  int get hashCode => at.hashCode;
  @override
  String toString() => isNow ? 'Target.now' : 'Target.at($at)';
}

/// A device-local time, or a wall clock at an explicit offset.
DateTime localTime(int milliseconds, int? offsetMinutes) {
  final instant = DateTime.fromMillisecondsSinceEpoch(
    milliseconds,
    isUtc: offsetMinutes != null,
  );
  return offsetMinutes == null
      ? instant
      : instant.add(Duration(minutes: offsetMinutes));
}

/// Unix seconds of local midnight, shifted by calendar days rather than hours.
int localDay(int seconds, int days, int? offsetMinutes) {
  final date = localTime(seconds * 1000, offsetMinutes);
  final midnight = offsetMinutes == null
      ? DateTime(date.year, date.month, date.day + days)
      : DateTime.utc(date.year, date.month, date.day + days)
            .subtract(Duration(minutes: offsetMinutes));
  return midnight.millisecondsSinceEpoch ~/ 1000;
}

class TimelineView {
  TimelineView(this.now, this.offsetMinutes)
    : span = 6 * hour,
      start = now - 6 * hour * anchor;

  double span;
  double start;

  /// The window slides with the clock and now stays at the same place on screen.
  bool following = true;
  double now;

  /// Minutes the local clock is ahead of UTC; days start at local midnight.
  final int? offsetMinutes;

  /// A glide or fling is moving the window; the clock leaves it alone meanwhile.
  bool moving = false;

  /// Moves whenever an animation starts or is taken over, so an older one stops.
  int motion = 0;

  double get end => start + span;

  /// Local midnight before `time`.
  double dayStart(double time) => dayAt(time, 0);

  double dayAt(double time, int days) =>
      localDay((time / 1000).floor(), days, offsetMinutes) * 1000.0;

  double get earliest => dayAt(now, 1 - historyDays.toInt());
  double get latest => now + 12 * hour;
  double clamp(double start) =>
      math.min(math.max(start, earliest), latest - span);

  /// Position of a moment across the window, in percent.
  double at(double time) => (time - start) / span * 100;
  bool get showsNow => now >= start && now <= end;

  void tick(double now) {
    this.now = now;
    if (following && !moving) start = now - span * anchor;
  }

  /// A drag: the window moves by `ms` and stops following the clock.
  void pan(double ms) {
    stop();
    following = false;
    start = clamp(start + ms);
  }

  /// Scale the span by `factor`, keeping the moment under `fraction` of the width in place.
  void zoom(double factor, double fraction) {
    stop();
    final pinned = start + span * fraction;
    span = (span * factor).clamp(spanMin, spanMax);
    start = following ? now - span * anchor : clamp(pinned - span * fraction);
  }

  /// Two fingers from a window that began at `start` and spanned `span`: the
  /// span scales by `scale`, and the moment that was under the fingers'
  /// middle (`from`, a fraction of the width) moves to where it is now (`to`).
  /// Following the clock, now stays where it is instead.
  void pinch(double start, double span, double from, double scale, double to) {
    stop();
    this.span = (span * scale).clamp(spanMin, spanMax);
    this.start = following
        ? now - this.span * anchor
        : clamp(start + span * from - this.span * to);
  }

  /// The summary follows today's clock or the center of a panned window.
  double get shownDay => dayStart(following ? now : start + span / 2);
  bool get isToday => shownDay == dayStart(now);
  bool get canStepBack => shownDay > earliest;
  bool get canStepForward => shownDay < dayStart(now);

  /// The day `steps` days from the one in view.
  double stepTarget(int steps) => math.min(dayAt(shownDay, steps), dayStart(now));

  /// Open a calendar day around its runs, with half an hour either side.
  /// A day step does not resume following the clock.
  Target stepDay(double target, (double, double)? extent) {
    final today = dayStart(now);
    if (target == today || extent == null) {
      final center = target == today
          ? now + span * (0.5 - anchor)
          : start + span / 2 + (target - shownDay);
      final onDay = center.clamp(target, dayAt(target, 1) - 1);
      return _begin(Target.at(clamp(onDay - span / 2)));
    }
    final (first, last) = extent;
    final from = math.max(target, first - 30 * minute);
    final to = math.min(dayAt(target, 1), last + 30 * minute);
    span = (to - from).clamp(spanMin, spanMax);
    return _begin(Target.at(clamp((from + to - span) / 2)));
  }

  /// Snap back to the clock; the window glides there and then follows again.
  Target goNow() => _begin(const Target.now());

  Target _begin(Target target) {
    stop();
    following = false;
    moving = true;
    return target;
  }

  double _goal(Target target) => target.at ?? now - span * anchor;

  /// One glide frame: `eased` of the way from `from` to the target.
  void glideFrame(double from, Target target, double eased) {
    start = from + (_goal(target) - from) * eased;
  }

  /// The glide ends on its target; reduced motion lands at once.
  void land(Target target) {
    start = _goal(target);
    moving = false;
    following = target.isNow;
  }

  /// A fling after a touch drag starts from the window where it is.
  void fling() {
    stop();
    moving = true;
  }

  /// One fling frame of `dt` ms at `speed` (ms of time per ms). Returns the
  /// next frame's speed, or null once it has settled.
  double? flingFrame(double speed, double dt) {
    dt = math.min(dt, 48);
    final before = start;
    start = clamp(start + speed * dt);
    final next = speed * math.pow(0.94, dt / 16);
    if (next.abs() < 0.00002 || start == before) {
      moving = false;
      return null;
    }
    return next;
  }

  /// Stops a running glide or fling.
  void stop() {
    moving = false;
    motion += 1;
  }

  /// Hour ticks for the span: half hours when zoomed in, up to three hours for a whole day.
  List<double> ticks() {
    final step = span <= 3 * hour
        ? 30 * minute
        : span <= 8 * hour
        ? hour
        : span <= 14 * hour
        ? 2 * hour
        : 3 * hour;
    // Step in real time and test each instant's wall clock. At a clock
    // change a local hour can be repeated or absent.
    const interval = 15 * minute;
    var tick = (start / interval).ceilToDouble() * interval;
    final ticks = <double>{...midnights()};
    while (tick <= end) {
      final local = localTime(tick.floor(), offsetMinutes);
      if ((local.hour * hour + local.minute * minute) % step == 0) {
        ticks.add(tick);
      }
      tick += interval;
    }
    return ticks.toList()..sort();
  }

  /// Midnights inside the window: a day line with the date.
  List<double> midnights() {
    final marks = <double>[];
    var mark = dayAt(start, 1);
    while (mark < end) {
      marks.add(mark);
      mark = dayAt(mark, 1);
    }
    return marks;
  }

  /// Something running from `start` to `end` touches the window, with `margin` either side.
  bool touches(double from, double to, double margin) =>
      to >= start - margin && from <= end + margin;

  /// The days before today the window and a quarter span either side reach
  /// into, as unix seconds of their local midnights. Today is read on its own.
  List<int> earlierDays() {
    final margin = span / 4;
    final today = dayStart(now);
    var d = dayStart(math.max(start - margin, earliest));
    final last = math.min(dayStart(end + margin), dayAt(today, -1));
    final days = <int>[];
    while (d <= last) {
      days.add((d / 1000).truncate());
      d = dayAt(d, 1);
    }
    return days;
  }
}

/// Fingers on the phone's timeline: one drags, and flings when it lets go
/// while moving; two pinch around their midpoint. `x` is px across the track.
class Touches {
  /// Pointer id, x and y of each finger down.
  final List<(int, double, double)> _points = [];
  bool _dragging = false;

  /// A drag or pinch moved the window, so the tap that ends it opens nothing.
  bool _moved = false;
  double _lastX = 0;
  double _lastTime = 0;

  /// px per ms, smoothed.
  double _velocity = 0;

  /// The window and fingers when the pinch began: start, span, finger
  /// distance and their middle as a fraction of the width.
  (double, double, double, double)? _pinch;

  /// Something is held, so moves change the window.
  bool get active => _points.isNotEmpty;

  double _distance() {
    if (_points.length < 2) return 0;
    final (_, ax, ay) = _points[0];
    final (_, bx, by) = _points[1];
    return math.sqrt(math.pow(ax - bx, 2) + math.pow(ay - by, 2));
  }

  double _midpoint() =>
      _points.length < 2 ? 0 : (_points[0].$2 + _points[1].$2) / 2;

  /// A finger (or the mouse) went down at `time` ms.
  void down(
    int id,
    double x,
    double y,
    double time,
    double width,
    TimelineView view,
  ) {
    _points.removeWhere((point) => point.$1 == id);
    _points.add((id, x, y));
    switch (_points.length) {
      case 1:
        _dragging = true;
        _moved = false;
        _lastX = x;
        _lastTime = time;
        _velocity = 0;
      case 2:
        _pinch = (
          view.start,
          view.span,
          _distance(),
          _midpoint() / math.max(width, 1),
        );
        _dragging = false;
    }
  }

  /// A held finger moved: one pans the window, two zoom it around their middle.
  void movedTo(
    int id,
    double x,
    double y,
    double time,
    double width,
    TimelineView view,
  ) {
    final index = _points.indexWhere((point) => point.$1 == id);
    if (index < 0) return;
    _points[index] = (id, x, y);
    width = math.max(width, 1);
    if (_points.length == 2) {
      final pinch = _pinch;
      if (pinch != null) {
        final (start, span, distance, middle) = pinch;
        final scale = distance / math.max(_distance(), 1);
        view.pinch(start, span, middle, scale, _midpoint() / width);
        _moved = true;
      }
      return;
    }
    if (!_dragging) return;
    final dx = x - _lastX;
    if (dx.abs() < 1) return;
    final dt = math.max(time - _lastTime, 1.0);
    _moved = true;
    view.pan(-dx * view.span / width);
    _velocity = _velocity * 0.4 + dx / dt * 0.6;
    _lastX = x;
    _lastTime = time;
  }

  /// A finger lifted. A touch drag let go while still moving returns its
  /// fling speed, in ms of time per ms.
  double? up(int id, double time, bool touch, double width, TimelineView view) {
    final held = _points.length;
    _points.removeWhere((point) => point.$1 == id);
    if (_points.length == held) return null;
    _pinch = null;
    if (_points.isNotEmpty) {
      _dragging = false;
      return null;
    }
    final fling =
        _dragging && touch && _velocity.abs() > 0.05 && time - _lastTime < 80
        ? -_velocity * view.span / math.max(width, 1)
        : null;
    _dragging = false;
    return fling;
  }

  /// The page took the touch over, to scroll.
  void cancel() {
    _points.clear();
    _dragging = false;
    _pinch = null;
  }

  /// True once after a drag or pinch moved the window: the tap that ends it opens nothing.
  bool takeMoved() {
    final moved = _moved;
    _moved = false;
    return moved;
  }
}

/// A run still going: queued, running or stopping.
bool runActive(api.RunHistoryState state) => switch (state) {
  api.RunHistoryState.queued ||
  api.RunHistoryState.running ||
  api.RunHistoryState.cancelling => true,
  _ => false,
};

/// When a run started, in ms.
double runStart(api.RunHistoryRow run) => run.createdAt * 1000.0;

/// When a run ended, in ms; null while it still goes.
double? runEnd(api.RunHistoryRow run) {
  final settled = run.settledAt;
  if (runActive(run.state) || settled == null) return null;
  return settled * 1000.0;
}

/// Items packed into rows so overlapping ones never sit on top of each other
/// (first fit, by start). `range` is the room an item takes on its row, label
/// included, when that is wider than the bar.
List<List<T>> packRows<T>(
  List<T> items,
  (double, double) Function(T) range, {
  double gap = 2 * minute,
}) {
  final sorted = [...items]..sort((a, b) => range(a).$1.compareTo(range(b).$1));
  final rows = <(double, List<T>)>[];
  for (final item in sorted) {
    final (from, to) = range(item);
    final end = to + gap;
    final index = rows.indexWhere((row) => row.$1 <= from);
    if (index >= 0) {
      rows[index] = (end, rows[index].$2..add(item));
    } else {
      rows.add((end, [item]));
    }
  }
  return [for (final row in rows) row.$2];
}

/// A scheduled occurrence past now: a ghost on the timeline.
class Ghost {
  const Ghost({
    required this.id,
    required this.title,
    this.bot,
    this.confirm = false,
    required this.at,
  });
  final String id;
  final String title;
  final String? bot;

  /// The schedule asks before it runs.
  final bool confirm;
  final double at;
}

/// Which ghosts on one row keep their dashed label: the nearest first, then
/// each one whose label clears the labels already placed. The rest show only
/// their marker and are listed on the Later line. `x` is a ghost's position in
/// px, `room` its label's width in px, `flip` whether the label sits left of it.
Set<String> labelledGhosts(
  List<Ghost> ghosts,
  double Function(Ghost) x,
  double Function(Ghost) room,
  bool Function(Ghost) flip, {
  double width = double.infinity,
}) {
  const gap = 6.0;
  final sorted = [...ghosts]..sort((a, b) => a.at.compareTo(b.at));
  final placed = <(double, double)>[];
  final kept = <String>{};
  for (final ghost in sorted) {
    final from = flip(ghost) ? x(ghost) - room(ghost) : x(ghost);
    final to = from + room(ghost);
    if (from < 0 || to > width) continue;
    if (placed.any((p) => from < p.$2 + gap && to > p.$1 - gap)) continue;
    placed.add((from, to));
    kept.add(ghost.id);
  }
  return kept;
}

/// When a day's settled runs began first and ended last, inside the day and
/// the next morning, or null for a day with nothing.
(double, double)? dayExtent(
  TimelineView view,
  List<api.RunHistoryRow> runs,
  double day,
) {
  final next = view.dayAt(day, 1);
  double? first;
  double? last;
  for (final run in runs) {
    final end = runEnd(run);
    if (end == null) continue;
    final start = runStart(run);
    if (end < day || start >= next) continue;
    first = first == null ? start : math.min(first, start);
    last = last == null ? end : math.max(last, end);
  }
  if (first == null || last == null) return null;
  return (math.max(first, day), math.min(last, next));
}

const _weekdays = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
const _months = [
  'Jan',
  'Feb',
  'Mar',
  'Apr',
  'May',
  'Jun',
  'Jul',
  'Aug',
  'Sep',
  'Oct',
  'Nov',
  'Dec',
];

/// "Today", "Yesterday", then the date: "Sat 14 Nov".
String dayLabel(TimelineView view, double d) {
  final today = view.dayStart(view.now);
  if (d == today) return 'Today';
  if (d == view.dayAt(today, -1)) return 'Yesterday';
  final date = localTime(d.floor(), view.offsetMinutes);
  return '${_weekdays[date.weekday - 1]} ${date.day} ${_months[date.month - 1]}';
}

/// Every run the timeline knows: today's first (they are the freshest), then
/// each earlier day's, latest day first; a run that spans midnight is in two
/// days and drawn once.
List<api.RunHistoryRow> merged(
  List<api.RunHistoryRow> today,
  Map<int, List<api.RunHistoryRow>> days,
) {
  final rows = <String, api.RunHistoryRow>{};
  final keys = days.keys.toList()..sort((a, b) => b.compareTo(a));
  for (final runs in [today, for (final key in keys) days[key]!]) {
    for (final run in runs) {
      final previous = rows[run.runId];
      if (previous == null || (runEnd(previous) == null && runEnd(run) != null)) {
        rows[run.runId] = run;
      }
    }
  }
  return rows.values.toList();
}
