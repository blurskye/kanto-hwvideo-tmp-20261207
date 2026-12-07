// The same cases as the web's `features/workspace/timeline.rs` tests, so the
// phone's timeline moves exactly as the web one does.
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/dashboard/phone_timeline.dart' show axis;
import 'package:kanto/src/dashboard/timeline.dart';
import 'package:kanto/src/rust/api.dart' as api;

/// 2026-11-15 20:10 UTC.
const double _now = 1794773400000;

api.RunHistoryRow _run(String id, double start, double? end) =>
    api.RunHistoryRow(
      runId: id,
      chatId: 1,
      kind: api.RunHistoryKind.chat,
      title: id,
      origin: const api.RunHistoryOrigin.session(),
      createdAt: start ~/ 1000,
      settledAt: end == null ? null : end ~/ 1000,
      state: end != null
          ? api.RunHistoryState.completed
          : api.RunHistoryState.running,
      workerCount: 0,
    );

bool _close(double a, double b) => (a - b).abs() < 1e-6;

void main() {
  test('follows the clock, pans and zooms within bounds, steps days', () {
    const now = _now;
    final view = TimelineView(now, 0);
    expect(view.following, isTrue);
    expect(_close(view.at(now), anchor * 100), isTrue);
    expect(view.isToday, isTrue);
    view.tick(now + 10 * minute);
    expect(_close(view.at(now + 10 * minute), anchor * 100), isTrue);
    // A pan leaves the clock; the window never runs past the history or far into the future.
    view.pan(-3 * hour);
    expect(view.following, isFalse);
    expect(view.start, now + 10 * minute - view.span * anchor - 3 * hour);
    view.pan(-30 * day);
    expect(view.start, view.earliest);
    view.pan(60 * day);
    expect(view.end, view.latest);
    expect(view.shownDay, view.dayStart(view.now) + day);
    expect(view.canStepBack, isTrue);
    expect(view.canStepForward, isFalse);
    // Zoom keeps the span inside its limits.
    view.zoom(100, 0.5);
    expect(view.span, spanMax);
    view.zoom(0.0001, 0.5);
    expect(view.span, spanMin);
    // While following, a zoom keeps now where it is; off the clock it keeps the pinned moment.
    view.land(view.goNow());
    view.zoom(2, 0.5);
    expect(_close(view.at(view.now), anchor * 100), isTrue);
    view.pan(-hour);
    final pinned = view.start + view.span / 4;
    view.zoom(0.5, 0.25);
    expect((view.start + view.span / 4 - pinned).abs(), lessThan(1e-3));
    // Near midnight the bars cross days, but the summary follows today's clock.
    view.tick(view.dayStart(now) + 30 * minute);
    view.land(view.goNow());
    expect(view.isToday, isTrue);
    expect(view.start, lessThan(view.shownDay));
    expect(view.canStepForward, isFalse);
    view.land(view.stepDay(view.stepTarget(-1), null));
    expect(view.isToday, isFalse);
    expect(dayLabel(view, view.shownDay), 'Yesterday');
    expect(view.canStepForward, isTrue);
    view.land(view.stepDay(view.stepTarget(1), null));
    expect(view.isToday, isTrue);
    expect(view.following, isFalse);
    view.land(view.goNow());
    expect(view.following && view.isToday, isTrue);
  });

  test('glides leave the clock until they land', () {
    final view = TimelineView(_now, 0);
    view.pan(-2 * hour);
    final from = view.start;
    final target = view.goNow();
    expect(view.moving && !view.following, isTrue);
    // The clock does not move a window that is gliding.
    view.tick(_now + 1000);
    expect(view.start, from);
    view.glideFrame(from, target, easeOut(0.5));
    final goal = view.now - view.span * anchor;
    expect(view.start > from && view.start < goal, isTrue);
    view.land(target);
    expect(view.following && !view.moving, isTrue);
    expect(_close(view.start, goal), isTrue);
    // A pan takes over: the motion count moves, so a running glide stops.
    final motion = view.motion;
    view.goNow();
    view.pan(hour);
    expect(view.motion > motion && !view.moving, isTrue);
    expect(easeOut(0), 0);
    expect(easeOut(1), 1);
  });

  test('a fling slows down and stops at the edge', () {
    final view = TimelineView(_now, 0);
    view.pan(-hour);
    view.fling();
    double? speed = 200000;
    var frames = 0;
    while (speed != null) {
      speed = view.flingFrame(speed, 16);
      frames += 1;
      expect(frames, lessThan(2000));
    }
    expect(view.moving, isFalse);
    expect(view.end, view.latest, reason: "it ran into the future's edge");
  });

  test("a day step opens around that day's runs, clamped to the day", () {
    final view = TimelineView(_now, 0);
    final yesterday = view.dayStart(_now) - day;
    final runs = [
      _run('a', yesterday + 9 * hour, yesterday + 10 * hour),
      _run('b', yesterday + 12 * hour, yesterday + 13.5 * hour),
      _run('today', _now - hour, null),
    ];
    final extent = dayExtent(view, runs, yesterday)!;
    expect(extent, (yesterday + 9 * hour, yesterday + 13.5 * hour));
    expect(view.stepTarget(-1), yesterday);
    view.land(view.stepDay(view.stepTarget(-1), extent));
    expect(view.shownDay, yesterday);
    expect(view.start, lessThanOrEqualTo(extent.$1));
    expect(view.end, greaterThanOrEqualTo(extent.$2));
    expect(view.start, greaterThanOrEqualTo(yesterday - view.span));
    expect(view.span, lessThanOrEqualTo(spanMax));
    expect(dayExtent(view, runs, yesterday - 10 * day), isNull);
  });

  test('ticks, midnights and day labels', () {
    // 2026-11-15 01:00 UTC.
    const now = _now - 19 * hour - 10 * minute;
    final view = TimelineView(now, 0);
    final ticks = view.ticks();
    expect(ticks.every((t) => t >= view.start && t <= view.end), isTrue);
    expect(ticks.every((t) => t % hour == 0), isTrue);
    final today = view.dayStart(now);
    expect(view.midnights(), [today]);
    expect(dayLabel(view, today), 'Today');
    expect(dayLabel(view, today - day), 'Yesterday');
    expect(dayLabel(view, today - 2 * day), 'Fri 13 Nov');
    // Ticks and midnights follow the local clock, not UTC.
    final east = TimelineView(now, 90);
    expect(east.ticks().every((t) => (t + 90 * minute) % hour == 0), isTrue);
    expect(east.dayStart(now), today - 90 * minute);
  });

  test('the now tag hides the ticks it would cover', () {
    final view = TimelineView(_now, 0);
    final near = view.now - 10 * minute;
    final far = near - 2 * hour;
    for (final width in [320.0, 390.0]) {
      expect(view.ticks(), contains(near));
      final labels = axis(view, width).map((label) => label.$1);
      expect(labels, isNot(contains(near)));
      expect(labels, contains(far));
    }
    // Check the same tick with the clock out of an otherwise identical window.
    view.following = false;
    view.tick(_now + 3 * hour);
    expect(axis(view, 390).map((label) => label.$1), contains(near));
  });

  test('a run spanning midnight is on both days and drawn once', () {
    final view = TimelineView(_now, 0);
    final today = view.dayStart(_now);
    final late = _run('late', today - 30 * minute, today + 30 * minute);
    final yesterdaySecs = (today - day) ~/ 1000;
    final all = merged(
      [late],
      {
        yesterdaySecs: [late],
      },
    );
    expect(all, hasLength(1));
    expect(dayExtent(view, all, today - day), isNotNull);
    expect(dayExtent(view, all, today), isNotNull);
    // A window that straddles midnight asks for yesterday and reads today on its own.
    view.pan(-(_now - today) + view.span * (anchor - 0.5));
    expect(view.earlierDays(), [yesterdaySecs]);
    // Nothing earlier than the history is asked for.
    view.pan(-30 * day);
    expect(
      view.earlierDays().every((d) => d * 1000.0 >= view.earliest),
      isTrue,
    );
  });

  test('bars pack into rows by their room, label included', () {
    const now = 10 * hour;
    final a = _run('a', 0, 30 * minute);
    final b = _run('b', 40 * minute, 60 * minute);
    final c = _run('c', 50 * minute, null);
    final d = _run('d', 2 * hour, 3 * hour);
    (double, double) range(api.RunHistoryRow run) =>
        (runStart(run), runEnd(run) ?? now);
    List<List<String>> ids(List<List<api.RunHistoryRow>> rows) => [
      for (final row in rows) [for (final run in row) run.runId],
    ];
    expect(ids(packRows([a, b, c, d], range)), [
      ['a', 'b', 'd'],
      ['c'],
    ]);
    // A label after `a` reaches past `b`'s start, so `b` moves down a row.
    (double, double) labelled(api.RunHistoryRow run) {
      final (from, to) = range(run);
      return (from, to + (run.runId == 'a' ? 15 * minute : 0));
    }

    expect(ids(packRows([a, b], labelled)), [
      ['a'],
      ['b'],
    ]);
  });

  test('a phone swipe pans, flings and swallows the tap', () {
    final view = TimelineView(_now, 0);
    final touches = Touches();
    const width = 360.0;
    final start = view.start;
    touches.down(1, 200, 10, 0, width, view);
    // Half a pixel is not a move; a tap still opens the bar under it.
    touches.movedTo(1, 200.5, 10, 8, width, view);
    expect(view.start, start);
    // Swiping right by 60 px shows earlier time: a sixth of a 360 px track.
    touches.movedTo(1, 230, 10, 16, width, view);
    touches.movedTo(1, 260, 10, 32, width, view);
    expect((view.start - (start - view.span / 6)).abs(), lessThan(1));
    expect(view.following, isFalse);
    final speed = touches.up(1, 40, true, width, view);
    expect(speed, isNotNull, reason: 'still moving: a fling');
    expect(speed!, lessThan(0), reason: 'the fling keeps going back in time');
    expect(touches.active, isFalse);
    expect(touches.takeMoved(), isTrue);
    expect(touches.takeMoved(), isFalse);
    // A mouse, or a finger that stopped before lifting, does not fling.
    touches.down(1, 100, 10, 100, width, view);
    touches.movedTo(1, 140, 10, 116, width, view);
    expect(touches.up(1, 117, false, width, view), isNull);
    touches.down(1, 100, 10, 200, width, view);
    touches.movedTo(1, 140, 10, 216, width, view);
    expect(touches.up(1, 400, true, width, view), isNull);
  });

  test('a phone pinch zooms around the fingers', () {
    final view = TimelineView(_now, 0);
    view.pan(-hour);
    final touches = Touches();
    const width = 400.0;
    final span = view.span;
    touches.down(1, 150, 0, 0, width, view);
    touches.down(2, 250, 0, 5, width, view);
    // The moment under the fingers' middle (200 px, half way) stays there.
    final pinned = view.start + view.span / 2;
    // Spreading the fingers to twice their distance halves the span.
    touches.movedTo(1, 100, 0, 20, width, view);
    touches.movedTo(2, 300, 0, 20, width, view);
    expect((view.span - span / 2).abs(), lessThan(1));
    expect((view.start + view.span / 2 - pinned).abs(), lessThan(1));
    // Pinching in again zooms out from the span the pinch began with.
    touches.movedTo(1, 175, 0, 30, width, view);
    touches.movedTo(2, 225, 0, 30, width, view);
    expect((view.span - (span * 2).clamp(0, spanMax)).abs(), lessThan(1));
    // Lifting one finger ends the pinch without a fling or a drag.
    expect(touches.up(2, 40, true, width, view), isNull);
    final start = view.start;
    touches.movedTo(1, 300, 0, 50, width, view);
    expect(view.start, start, reason: 'the finger left behind does not drag');
    expect(touches.up(1, 60, true, width, view), isNull);
    expect(touches.takeMoved(), isTrue);
    // A cancelled touch lets go of everything.
    touches.down(3, 10, 0, 70, width, view);
    touches.cancel();
    expect(touches.active, isFalse);
  });

  test('ghost labels that would collide give way', () {
    Ghost ghost(String id, double at) => Ghost(id: id, title: id, at: at);
    final ghosts = [
      ghost('c', 40 * minute),
      ghost('a', 0),
      ghost('b', 20 * minute),
      ghost('far', 600 * minute),
    ];
    double x(Ghost g) => g.at / minute;
    List<String> kept(Set<String> set) => set.toList()..sort();
    expect(kept(labelledGhosts(ghosts, x, (_) => 100, (_) => false)), [
      'a',
      'far',
    ]);
    // Flipped labels sit left of their marker.
    expect(kept(labelledGhosts(ghosts, x, (_) => 15, (g) => g.id == 'b')), [
      'a',
      'c',
      'far',
    ]);
    expect(kept(labelledGhosts(ghosts, x, (_) => 10, (_) => false)), [
      'a',
      'b',
      'c',
      'far',
    ]);
  });
}
