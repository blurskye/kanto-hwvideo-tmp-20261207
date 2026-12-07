// The phone's timeline: a strip per machine on a window you swipe through
// (with a fling) and pinch to zoom. Bars carry no side labels; tap one for its
// sheet. After the web's `components/mobile/sidebar/dashboard/timeline.rs`,
// drawn at the phone's 90 %.
import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../color_tokens.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'dashboard_board.dart';
import 'dashboard_style.dart';
import 'needs.dart' as needs;
import 'timeline.dart';

/// Row pitch and bar height.
const double pitch = 21.6;
const double barHeight = 16.2;

/// The lane label's line: 10.8 px text.
const double _labelLine = 13.5;

String _clock(double at, int? offset) =>
    needs.clock((at / 1000).floor(), offset);

const double _minBarWidth = 7.2;

double _barEnd(double start, double end, double span, double track) =>
    math.max(start + _minBarWidth / track * span, end);

(double, double) _barRange(
  TimelineView view,
  api.RunHistoryRow run,
  double end,
  double track,
) {
  final start = runStart(run);
  final left = view.at(start) / 100 * track;
  final right = view.at(_barEnd(start, end, view.span, track)) / 100 * track;
  return (math.max(0.0, left), math.min(track, right));
}

String _ghostText(TimelineView view, Ghost ghost) =>
    '${_clock(ghost.at, view.offsetMinutes)} ${ghost.title}';

bool _flipGhost(TimelineView view, Ghost ghost) => view.at(ghost.at) > 60;

/// A machine's lane as drawn.
class Lane {
  Lane({
    required this.rows,
    required this.near,
    required this.labelled,
    required this.counts,
    required this.height,
  });
  final List<List<api.RunHistoryRow>> rows;
  final List<Ghost> near;
  final Map<String, double> labelled;
  final String counts;
  final double height;
}

/// What the strip draws for `runs` and `ghosts` in a track `width` px wide:
/// the lane (none when nothing ran and nothing is due) and the ghosts for the
/// Later line.
(Lane?, List<Ghost>) _lane(
  TimelineView v,
  Strip strip,
  List<List<api.RunHistoryRow>> packed,
  List<Ghost> ghosts,
  double width,
  double Function(Ghost) room,
  String counts,
) {
  final machine = strip.machine;
  double endOf(api.RunHistoryRow run) => machine.runUntil(run, v.now);
  Lane? drawn;
  if (strip.runs.isNotEmpty || ghosts.isNotEmpty) {
    final rows = [
      for (final row in packed)
        [
          for (final run in row)
            if (runStart(run) < v.end &&
                _barEnd(runStart(run), endOf(run), v.span, width) > v.start)
              run,
        ],
    ];
    while (rows.isNotEmpty && rows.last.isEmpty) {
      rows.removeLast();
    }
    final near = [
      for (final ghost in ghosts)
        if (ghost.at >= v.start && ghost.at <= v.end) ghost,
    ];
    final rooms = {for (final ghost in near) ghost.id: room(ghost)};
    final labelled = labelledGhosts(
      near.where((ghost) => rooms[ghost.id]! <= width * .58).toList(),
      (ghost) => v.at(ghost.at) / 100 * width,
      (ghost) => rooms[ghost.id]!,
      (ghost) => _flipGhost(v, ghost),
      width: width,
    );
    drawn = Lane(
      rows: rows,
      near: near,
      labelled: {for (final id in labelled) id: rooms[id]!},
      counts: counts,
      height: math.max(rows.length + (near.isEmpty ? 0 : 1), 1) * pitch + 5.4,
    );
  }
  // Later: what's past the window, plus the ghosts in view that are only markers.
  final later = [
    if (drawn != null)
      for (final ghost in drawn.near)
        if (!drawn.labelled.containsKey(ghost.id)) ghost,
    if (v.isToday)
      for (final ghost in ghosts)
        if (ghost.at > v.end) ghost,
  ]..sort((a, b) => a.at.compareTo(b.at));
  return (drawn, later);
}

/// Half the ticks carry a label on a phone; the one under the now tag stays quiet.
List<(double, bool, String)> axis(TimelineView v, double width) {
  final midnights = v.midnights();
  final ticks = v.ticks();
  final few = ticks.length <= 6;
  return [
    for (final (index, tick) in ticks.indexed)
      if (_axisShown(v, width, tick, midnights.contains(tick), index, few))
        (
          tick,
          midnights.contains(tick),
          midnights.contains(tick)
              ? dayLabel(v, tick)
              : _clock(tick, v.offsetMinutes),
        ),
  ];
}

bool _axisShown(
  TimelineView v,
  double width,
  double tick,
  bool isDay,
  int index,
  bool few,
) {
  final nearNow =
      v.showsNow &&
      (v.at(tick) - v.at(v.now)).abs() / 100 * width < (isDay ? 57.6 : 30.6);
  return (isDay || index.isEven || few) && !nearNow;
}

/// How a run ended, or that it still runs: the sheet's word and the bar's look.
enum Outcome {
  live('Running'),
  stale('Last seen running'),
  failed('Failed'),
  stopped('Stopped'),
  done('Done');

  const Outcome(this.word);
  final String word;
}

Outcome outcome(MachineBoard machine, api.RunHistoryRow run) {
  if (runEnd(run) == null) {
    return machine.isLive(run) ? Outcome.live : Outcome.stale;
  }
  if (run.state == api.RunHistoryState.failed) return Outcome.failed;
  if (needs.stopped(run)) return Outcome.stopped;
  return Outcome.done;
}

String kindLabel(api.RunHistoryKind kind) => switch (kind) {
  api.RunHistoryKind.chat => 'Chat',
  api.RunHistoryKind.subagent => 'Subagent',
  api.RunHistoryKind.bot => 'Bot',
  api.RunHistoryKind.workflow => 'Workflow',
};

/// One machine's strip: its runs and ghosts.
typedef Strip = ({MachineBoard machine, List<api.RunHistoryRow> runs});

/// The timeline under the day row. The window is the parent's: it ticks it,
/// steps days and runs the glide and fling, and is told when a gesture moved it.
class PhoneTimeline extends StatefulWidget {
  const PhoneTimeline({
    super.key,
    required this.view,
    required this.strips,
    required this.onMoved,
    required this.onFling,
    required this.onRun,
    required this.onScheduled,
  });

  final TimelineView view;
  final List<Strip> strips;

  /// A gesture moved the window.
  final VoidCallback onMoved;

  /// A touch drag let go while moving, at this speed in ms of time per ms.
  final ValueChanged<double> onFling;
  final void Function(MachineBoard machine, api.RunHistoryRow run) onRun;
  final ValueChanged<MachineBoard> onScheduled;

  @override
  State<PhoneTimeline> createState() => _PhoneTimelineState();
}

/// Something tappable on the track, in the body's coordinates.
typedef _Target = ({Rect rect, VoidCallback open});

class _PhoneTimelineState extends State<PhoneTimeline>
    with SingleTickerProviderStateMixin {
  final _touches = Touches();
  late final AnimationController _sheen = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 2800),
  );
  List<_Target> _targets = const [];
  double _width = 351;
  List<Strip>? _countedStrips;
  double? _countedDay;
  final _counts = <MachineBoard, String>{};
  List<Strip>? _packedStrips;
  (double, double)? _packedScale;
  final _packed = <MachineBoard, List<List<api.RunHistoryRow>>>{};
  List<(MachineBoard, Ghost, bool)> _laterEntries = const [];
  Widget? _laterLine;

  List<List<api.RunHistoryRow>> _packedRows(Strip strip, double span) {
    final scale = (span, _width);
    if (!identical(_packedStrips, widget.strips) || _packedScale != scale) {
      _packedStrips = widget.strips;
      _packedScale = scale;
      _packed.clear();
    }
    return _packed.putIfAbsent(strip.machine, () {
      return packRows(strip.runs, (run) {
        final start = runStart(run);
        final end = strip.machine.isLive(run)
            ? double.infinity
            : strip.machine.runUntil(run, widget.view.now);
        return (start, _barEnd(start, end, span, _width));
      });
    });
  }

  String _laneCounts(Strip strip, TimelineView view) {
    final from = view.shownDay;
    if (!identical(_countedStrips, widget.strips) || _countedDay != from) {
      _countedStrips = widget.strips;
      _countedDay = from;
      _counts.clear();
    }
    return _counts.putIfAbsent(strip.machine, () {
      final to = view.dayAt(from, 1);
      var live = 0;
      var done = 0;
      for (final run in strip.runs) {
        if (run.parentRunId != null ||
            runStart(run) >= to ||
            strip.machine.runUntil(run, view.now) < from) {
          continue;
        }
        if (strip.machine.isLive(run)) live++;
        if (run.state == api.RunHistoryState.completed) done++;
      }
      return [
        if (live > 0) '$live running',
        if (done > 0) '$done done',
      ].join(' · ');
    });
  }

  double _ghostRoom(BuildContext context, String text, bool hasFace) {
    final painter = TextPainter(
      text: TextSpan(
        text: text,
        style: pdText(KantoColors.of(context).textSecondary, size: 9.9),
      ),
      textDirection: Directionality.of(context),
      textScaler: MediaQuery.textScalerOf(context),
      maxLines: 1,
    )..layout();
    final width = painter.width.ceilToDouble();
    painter.dispose();
    return 12.8 + (hasFace ? 14.6 : 0) + width;
  }

  @override
  void dispose() {
    _sheen.dispose();
    super.dispose();
  }

  double get _ms => DateTime.now().millisecondsSinceEpoch.toDouble();

  void _down(PointerDownEvent event) {
    final view = widget.view;
    _touches.down(
      event.pointer,
      event.localPosition.dx,
      event.localPosition.dy,
      _ms,
      _width,
      view,
    );
  }

  void _move(PointerMoveEvent event) {
    if (!_touches.active) return;
    final view = widget.view;
    final before = (view.start, view.span, view.following);
    _touches.movedTo(
      event.pointer,
      event.localPosition.dx,
      event.localPosition.dy,
      _ms,
      _width,
      view,
    );
    if ((view.start, view.span, view.following) != before) widget.onMoved();
  }

  void _up(PointerUpEvent event) {
    final speed = _touches.up(
      event.pointer,
      _ms,
      event.kind != PointerDeviceKind.mouse,
      _width,
      widget.view,
    );
    if (speed != null) widget.onFling(speed);
  }

  /// A tap opens the bar or ghost nearest to it, within half a touch target;
  /// the tap that ends a swipe opens nothing.
  void _tap(TapUpDetails details) {
    if (_touches.takeMoved()) return;
    final at = details.localPosition;
    _Target? best;
    var distance = double.infinity;
    for (final target in _targets) {
      final dx = math.max(
        0.0,
        math.max(target.rect.left - at.dx, at.dx - target.rect.right),
      );
      final dy = math.max(
        0.0,
        math.max(target.rect.top - at.dy, at.dy - target.rect.bottom),
      );
      final d = math.sqrt(dx * dx + dy * dy);
      if (d <= distance) {
        distance = d;
        best = target;
      }
    }
    if (best != null && distance <= (touch - barHeight) / 2) best.open();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final reduced = phoneReducedMotion(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        _width = math.max(constraints.maxWidth, 1);
        final v = widget.view;
        final track = _width;
        final now = v.now;
        final lanes = <(MachineBoard, Lane)>[];
        final later = <(MachineBoard, Ghost, bool)>[];
        for (final strip in widget.strips) {
          final (drawn, rest) = _lane(
            v,
            strip,
            _packedRows(strip, v.span),
            strip.machine.upcoming(now).toList(),
            track,
            (ghost) =>
                _ghostRoom(context, _ghostText(v, ghost), ghost.bot != null),
            _laneCounts(strip, v),
          );
          if (drawn != null) lanes.add((strip.machine, drawn));
          later.addAll([
            for (final ghost in rest)
              (strip.machine, ghost, strip.machine.schedulesCurrent),
          ]);
        }
        later.sort((a, b) => a.$2.at.compareTo(b.$2.at));
        if (!listEquals(_laterEntries, later)) {
          _laterEntries = later;
          _laterLine = later.isEmpty
              ? null
              : _LaterLine(
                  entries: later,
                  offset: v.offsetMinutes,
                  onScheduled: (machine) {
                    if (mounted) widget.onScheduled(machine);
                  },
                );
        }
        final live = lanes.any(
          (lane) => lane.$2.rows.any((row) => row.any(lane.$1.isLive)),
        );
        if (live && !reduced) {
          if (!_sheen.isAnimating) _sheen.repeat();
        } else if (_sheen.isAnimating) {
          _sheen.stop();
        }
        final ticks = [
          for (final tick in v.ticks()) (tick, v.midnights().contains(tick)),
        ];
        final targets = <_Target>[];
        final children = <Widget>[];
        var top = 0.0;
        final laneTops = <double>[];
        for (final (machine, drawn) in lanes) {
          laneTops.add(top);
          final trackTop = top + 1 + 5.4 + _labelLine + 1.8;
          children.add(
            Positioned(
              left: 0,
              right: 0,
              top: top + 1 + 5.4,
              height: _labelLine,
              child: _LaneLabel(name: machine.label, counts: drawn.counts),
            ),
          );
          children.add(
            Positioned(
              left: 0,
              width: track,
              top: trackTop,
              height: drawn.height,
              child: ClipRect(
                child: Stack(
                  clipBehavior: Clip.none,
                  children: _track(
                    context,
                    machine,
                    drawn,
                    track,
                    trackTop,
                    targets,
                    reduced,
                  ),
                ),
              ),
            ),
          );
          top = trackTop + drawn.height + 3.6;
        }
        final quiet = lanes.isEmpty;
        final height = quiet ? 18 + 13.5 * 1.5 + 10.8 : top;
        _targets = targets;
        final nowAt = v.at(now) / 100 * track;
        final body = SizedBox(
          height: height,
          child: Stack(
            clipBehavior: Clip.none,
            children: [
              Positioned.fill(
                child: CustomPaint(
                  painter: _BackPainter(
                    lanes: [
                      for (final (index, (_, drawn)) in lanes.indexed)
                        (laneTops[index], drawn.height),
                    ],
                    grid: [
                      for (final (tick, isDay) in ticks)
                        (v.at(tick) / 100 * track, isDay),
                    ],
                    future: v.showsNow
                        ? nowAt
                        : now < v.start
                        ? 0
                        : null,
                    border: colors.border,
                    strong: colors.strongBorder,
                  ),
                ),
              ),
              if (quiet)
                Positioned.fill(
                  child: Padding(
                    padding: const EdgeInsets.only(top: 18, bottom: 10.8),
                    child: Text(
                      'Nothing has run yet.',
                      textAlign: TextAlign.center,
                      style: pdText(colors.textMuted, size: 10.8, height: 1.5),
                    ),
                  ),
                ),
              ...children,
              if (v.showsNow)
                Positioned(
                  left: nowAt,
                  top: 0,
                  bottom: 0,
                  width: 1,
                  child: IgnorePointer(
                    child: ColoredBox(
                      color: colors.textPrimary.withValues(alpha: .85),
                    ),
                  ),
                ),
            ],
          ),
        );
        return Padding(
          padding: const EdgeInsets.only(top: 3.6),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _Axis(view: v, width: track),
              const SizedBox(height: 1.8),
              Semantics(
                label: 'Timeline. Swipe to pan, pinch to zoom.',
                child: Listener(
                  onPointerDown: _down,
                  onPointerUp: _up,
                  onPointerCancel: (_) => _touches.cancel(),
                  child: RawGestureDetector(
                    behavior: HitTestBehavior.opaque,
                    excludeFromSemantics: true,
                    gestures: {
                      TapGestureRecognizer:
                          GestureRecognizerFactoryWithHandlers<
                            TapGestureRecognizer
                          >(
                            () => TapGestureRecognizer(),
                            (recognizer) => recognizer.onTapUp = _tap,
                          ),
                      _TrackRecognizer:
                          GestureRecognizerFactoryWithHandlers<
                            _TrackRecognizer
                          >(
                            () => _TrackRecognizer(),
                            (recognizer) {
                              recognizer.onMove = _move;
                              recognizer.onLost = _touches.cancel;
                            },
                          ),
                    },
                    child: body,
                  ),
                ),
              ),
              ?_laterLine,
            ],
          ),
        );
      },
    );
  }

  List<Widget> _track(
    BuildContext context,
    MachineBoard machine,
    Lane drawn,
    double track,
    double trackTop,
    List<_Target> targets,
    bool reduced,
  ) {
    final v = widget.view;
    double endOf(api.RunHistoryRow run) => machine.runUntil(run, v.now);
    // A bar that began before the window is drawn from the edge, cut flat,
    // with its title in the part you can see.
    final children = <Widget>[];
    for (final (row, runs) in drawn.rows.indexed) {
      for (final run in runs) {
        final (left, right) = _barRange(v, run, endOf(run), track);
        final width = right - left;
        if (width <= 0) continue;
        final cut = runStart(run) < v.start;
        final titled = width >= math.min(18 + 5.85 * run.title.length, 64.8);
        void open() => widget.onRun(machine, run);
        final top = row * pitch + 2.7;
        targets.add((
          rect: Rect.fromLTWH(left, trackTop + top, width, barHeight),
          open: open,
        ));
        final result = outcome(machine, run);
        children.add(
          Positioned(
            key: ValueKey('bar:${run.runId}'),
            left: left,
            top: top,
            width: width,
            height: barHeight,
            child: Semantics(
              button: true,
              onTap: open,
              excludeSemantics: true,
              label:
                  '${run.title}, ${kindLabel(run.kind)}, ${result.word}, '
                  '${needs.duration((endOf(run) - runStart(run)) ~/ 1000)}',
              child: _Bar(
                kind: kindColor(context, run.kind),
                outcome: result,
                cut: cut,
                sheen: reduced ? null : _sheen,
                children: [
                  if (run.botId != null)
                    BotAvatar(
                      seed: machine.botSeed(run.botId!),
                      size: 11,
                      working: result == Outcome.live,
                    ),
                  if (result == Outcome.failed)
                    const Glyph(DashGlyph.error, size: 9, color: Colors.white),
                  if (titled)
                    Flexible(
                      child: Text(
                        run.title,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        softWrap: false,
                        style:
                            pdText(
                              result == Outcome.stopped
                                  ? KantoColors.of(context).textSecondary
                                  : Colors.white,
                              size: 9.9,
                              weight: FontWeight.w500,
                            ).copyWith(
                              shadows: result == Outcome.stopped
                                  ? null
                                  : const [
                                      Shadow(
                                        color: Color(0x40000000),
                                        offset: Offset(0, 1),
                                        blurRadius: 1,
                                      ),
                                    ],
                            ),
                      ),
                    ),
                ],
              ),
            ),
          ),
        );
      }
    }
    final ghostTop = drawn.height - 5.4 - pitch + 2.7;
    final openSchedule = machine.schedulesCurrent
        ? () => widget.onScheduled(machine)
        : null;
    for (final ghost in drawn.near) {
      final x = v.at(ghost.at) / 100 * track;
      final text = _ghostText(v, ghost);
      final room = drawn.labelled[ghost.id];
      if (room != null) {
        final flip = _flipGhost(v, ghost);
        final left = flip ? x - room : x;
        if (openSchedule != null) {
          targets.add((
            rect: Rect.fromLTWH(left, trackTop + ghostTop, room, barHeight),
            open: openSchedule,
          ));
        }
        children.add(
          Positioned(
            key: ValueKey('ghost:${ghost.id}'),
            left: left,
            top: ghostTop,
            height: barHeight,
            width: room,
            child: _GhostLabel(
              text: text,
              flip: flip,
              onTap: openSchedule,
              face: ghost.bot == null
                  ? null
                  : BotAvatar(seed: machine.botSeed(ghost.bot!), size: 11),
            ),
          ),
        );
      } else {
        if (openSchedule != null) {
          targets.add((
            rect: Rect.fromLTWH(x - 5.4, trackTop + ghostTop, 10.8, barHeight),
            open: openSchedule,
          ));
        }
        children.add(
          Positioned(
            key: ValueKey('mark:${ghost.id}'),
            left: x - 5.4,
            top: ghostTop - 2.7,
            width: 10.8,
            height: barHeight + 5.4,
            child: Semantics(
              button: openSchedule != null,
              label: text,
              onTap: openSchedule,
              child: Center(
                child: Container(
                  width: 1.8,
                  decoration: BoxDecoration(
                    color: openSchedule == null
                        ? KantoColors.of(context).textMuted
                        : KantoColors.of(context).textSecondary,
                    borderRadius: BorderRadius.circular(1),
                  ),
                ),
              ),
            ),
          ),
        );
      }
    }
    return children;
  }

}

class _LaterLine extends StatelessWidget {
  const _LaterLine({
    required this.entries,
    required this.offset,
    required this.onScheduled,
  });

  final List<(MachineBoard, Ghost, bool)> entries;
  final int? offset;
  final ValueChanged<MachineBoard> onScheduled;

  String _text(Ghost ghost) => '${_clock(ghost.at, offset)} ${ghost.title}';

  Future<void> _showAll(BuildContext context) async {
    final chosen = await showDashboardSheet<MachineBoard>(
      context,
      label: 'Later',
      builder: (context) => Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          const SheetHeading(title: 'Later'),
          Flexible(
            child: ListView.builder(
              itemCount: entries.length,
              itemBuilder: (context, index) {
                final (machine, ghost, current) = entries[index];
                return SheetOption(
                  label: '${_text(ghost)} · ${machine.label}',
                  onPressed: current
                      ? () => Navigator.pop(context, machine)
                      : null,
                );
              },
            ),
          ),
        ],
      ),
    );
    if (chosen != null) onScheduled(chosen);
  }

  @override
  Widget build(BuildContext context) {
    final (machine, ghost, current) = entries.first;
    final text = _text(ghost);
    final label = entries.any((entry) => entry.$1 != machine)
        ? '$text · ${machine.label}'
        : text;
    final onTap = current ? () => onScheduled(machine) : null;
    final colors = KantoColors.of(context);
    final style = pdText(colors.textMuted, size: 10.8);
    return Container(
      margin: const EdgeInsets.only(top: 5.4),
      decoration: BoxDecoration(
        border: Border(top: BorderSide(color: colors.border)),
      ),
      child: Row(
        children: [
          Text('Later · ', style: style),
          Expanded(
            child: Semantics(
              button: current,
              label: '${machine.label}, $text',
              onTap: onTap,
              excludeSemantics: true,
              child: InkWell(
                onTap: onTap,
                child: ConstrainedBox(
                  constraints: const BoxConstraints(minHeight: touch),
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: Text(
                      label,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: current
                          ? style.copyWith(color: colors.textSecondary)
                          : style,
                    ),
                  ),
                ),
              ),
            ),
          ),
          if (entries.length > 1)
            PdButton(
              '+${entries.length - 1}',
              semantics: 'Show all ${entries.length} later schedules',
              onPressed: () => unawaited(_showAll(context)),
            ),
        ],
      ),
    );
  }
}

/// Claims horizontal swipes and pinches from the page scroll, which keeps
/// vertical drags; when another gesture wins, the fingers are let go, as a
/// browser's pointercancel does.
class _TrackRecognizer extends OneSequenceGestureRecognizer {
  ValueChanged<PointerMoveEvent>? onMove;
  VoidCallback? onLost;
  final Map<int, Offset> _from = {};
  final Set<int> _accepted = {};

  @override
  void addAllowedPointer(PointerDownEvent event) {
    super.addAllowedPointer(event);
    _from[event.pointer] = event.position;
    // A second finger pinches.
    if (_from.length > 1) resolve(GestureDisposition.accepted);
  }

  @override
  void handleEvent(PointerEvent event) {
    if (event is PointerMoveEvent && !_accepted.contains(event.pointer)) {
      final from = _from[event.pointer];
      if (from != null) {
        final moved = event.position - from;
        if (moved.dx.abs() > kTouchSlop && moved.dx.abs() > moved.dy.abs()) {
          resolve(GestureDisposition.accepted);
        }
      }
    }
    if (event is PointerMoveEvent && _accepted.contains(event.pointer)) {
      onMove?.call(event);
    }
    if (event is PointerUpEvent || event is PointerCancelEvent) {
      _from.remove(event.pointer);
      stopTrackingPointer(event.pointer);
      _accepted.remove(event.pointer);
    }
  }

  @override
  void acceptGesture(int pointer) {
    if (_from.containsKey(pointer)) _accepted.add(pointer);
  }

  @override
  void rejectGesture(int pointer) {
    _from.remove(pointer);
    stopTrackingPointer(pointer);
    _accepted.remove(pointer);
    onLost?.call();
  }

  @override
  void didStopTrackingLastPointer(int pointer) {
    if (_accepted.isEmpty) resolve(GestureDisposition.rejected);
    _accepted.clear();
    _from.clear();
  }

  @override
  String get debugDescription => 'timeline';
}

class _LaneLabel extends StatelessWidget {
  const _LaneLabel({required this.name, required this.counts});
  final String name;
  final String counts;
  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Text.rich(
      TextSpan(
        children: [
          TextSpan(
            text: name,
            style: pdText(
              colors.textPrimary,
              size: 10.8,
              weight: FontWeight.w600,
            ),
          ),
          if (counts.isNotEmpty) ...[
            const WidgetSpan(child: SizedBox(width: 7.2)),
            TextSpan(text: counts, style: pdText(colors.textMuted, size: 9.9)),
          ],
        ],
      ),
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      strutStyle: const StrutStyle(
        fontSize: 10.8,
        height: _labelLine / 10.8,
        forceStrutHeight: true,
      ),
    );
  }
}

/// The axis: tick labels and, while now is in view, the now tag.
class _Axis extends StatelessWidget {
  const _Axis({required this.view, required this.width});
  final TimelineView view;
  final double width;
  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final v = view;
    return SizedBox(
      height: 19.8,
      child: ClipRect(
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            for (final (tick, isDay, label) in axis(v, width))
              Positioned(
                key: ValueKey(tick),
                left: v.at(tick) / 100 * width,
                top: 2.7,
                child: FractionalTranslation(
                  translation: Offset(v.at(tick) < 5 ? 0 : -.5, 0),
                  child: Text(
                    label,
                    softWrap: false,
                    style: pdText(
                      isDay ? colors.textSecondary : colors.textMuted,
                      size: 9,
                      weight: isDay ? FontWeight.w600 : FontWeight.w500,
                      mono: true,
                    ),
                  ),
                ),
              ),
            if (v.showsNow)
              Positioned(
                left: v.at(v.now) / 100 * width,
                top: 0,
                child: FractionalTranslation(
                  translation: const Offset(-.5, 0),
                  child: Container(
                    height: 16.2,
                    padding: const EdgeInsets.fromLTRB(4.5, 0, 5.4, 0),
                    decoration: BoxDecoration(
                      color: colors.textPrimary,
                      borderRadius: BorderRadius.circular(8.1),
                    ),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Container(
                          width: 4.5,
                          height: 4.5,
                          decoration: BoxDecoration(
                            color: colors.page,
                            shape: BoxShape.circle,
                          ),
                        ),
                        const SizedBox(width: 3.6),
                        Text(
                          _clock(v.now, v.offsetMinutes),
                          style: pdText(
                            colors.page,
                            size: 9,
                            weight: FontWeight.w600,
                            mono: true,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

/// Lane borders, grid lines and the hatched future.
class _BackPainter extends CustomPainter {
  _BackPainter({
    required this.lanes,
    required this.grid,
    required this.future,
    required this.border,
    required this.strong,
  });

  /// Each lane's top and track height.
  final List<(double, double)> lanes;
  final List<(double, bool)> grid;

  /// Where the future begins, in px; null when the window is all past.
  final double? future;
  final Color border;
  final Color strong;

  @override
  void paint(Canvas canvas, Size size) {
    final line = Paint()..color = border;
    for (final (top, height) in lanes) {
      canvas.drawRect(Rect.fromLTWH(0, top, size.width, 1), line);
      final trackTop = top + 1 + 5.4 + _labelLine + 1.8;
      for (final (x, isDay) in grid) {
        canvas.drawRect(
          isDay
              ? Rect.fromLTWH(x - 1, trackTop, 2, height)
              : Rect.fromLTWH(x, trackTop, 1, height),
          isDay ? (Paint()..color = strong) : line,
        );
      }
    }
    final from = future;
    if (from != null && from < size.width) {
      final rect = Rect.fromLTRB(math.max(from, 0), 0, size.width, size.height);
      hatch(canvas, rect, border.withValues(alpha: border.a * .8), 5.4, .9);
    }
  }

  @override
  bool shouldRepaint(_BackPainter old) => true;
}

/// Stripes at -55°, as `repeating-linear-gradient(-55deg, transparent 0 gap,
/// color gap gap+stripe)`.
void hatch(Canvas canvas, Rect rect, Color color, double gap, double stripe) {
  canvas.save();
  canvas.clipRect(rect);
  final period = gap + stripe;
  // The gradient runs up and to the left; stripes lie across it.
  const angle = -55 * math.pi / 180;
  final normal = Offset(math.sin(angle), -math.cos(angle));
  final along = Offset(-normal.dy, normal.dx);
  final paint = Paint()
    ..color = color
    ..strokeWidth = stripe;
  final corners = [
    rect.topLeft,
    rect.topRight,
    rect.bottomLeft,
    rect.bottomRight,
  ];
  double project(Offset point, Offset axis) =>
      point.dx * axis.dx + point.dy * axis.dy;
  final across = corners.map((p) => project(p, normal));
  final low = across.reduce(math.min);
  final high = across.reduce(math.max);
  final lengthwise = corners.map((p) => project(p, along));
  final start = along * lengthwise.reduce(math.min);
  final end = along * lengthwise.reduce(math.max);
  for (var d = (low / period).floor() * period; d <= high; d += period) {
    final center = normal * (d + gap + stripe / 2);
    canvas.drawLine(center + start, center + end, paint);
  }
  canvas.restore();
}

/// A run's bar: the kind's gradient, a glow while live, an outline once stopped.
class _Bar extends StatelessWidget {
  const _Bar({
    required this.kind,
    required this.outcome,
    required this.cut,
    required this.sheen,
    required this.children,
  });
  final Color kind;
  final Outcome outcome;
  final bool cut;
  final Animation<double>? sheen;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final radius = cut
        ? const BorderRadius.horizontal(right: Radius.circular(4.5))
        : BorderRadius.circular(4.5);
    final live = outcome == Outcome.live;
    final ink = outcome == Outcome.failed ? colors.danger : kind;
    final shadows = switch (outcome) {
      Outcome.stopped || Outcome.stale => const <BoxShadow>[],
      Outcome.live => [
        BoxShadow(color: ink.withValues(alpha: .35), spreadRadius: 1),
        BoxShadow(
          color: ink.withValues(alpha: .55),
          offset: const Offset(0, 1.8),
          blurRadius: 12.6,
        ),
      ],
      _ => const [
        BoxShadow(
          color: Color(0x33000000),
          offset: Offset(0, 1),
          blurRadius: 2,
        ),
      ],
    };
    return DecoratedBox(
      decoration: BoxDecoration(borderRadius: radius, boxShadow: shadows),
      child: ClipRRect(
        borderRadius: radius,
        child: CustomPaint(
          painter: _BarPainter(
            kind: ink,
            outcome: outcome,
            cut: cut,
            content: colors.content,
            canvas: colors.page,
            sheen: sheen,
          ),
          // A bar narrower than its face clips it, as the web's overflow: hidden.
          child: ConstraintsTransformBox(
            alignment: Alignment.centerLeft,
            clipBehavior: Clip.hardEdge,
            constraintsTransform: (constraints) => constraints.copyWith(
              minWidth: 0,
              maxWidth: math.max(constraints.maxWidth, 48),
            ),
            child: Padding(
              padding: const EdgeInsets.fromLTRB(4.5, 0, 5.4, 0),
              child: Row(
                children: [
                  for (final (index, child) in children.indexed) ...[
                    if (index > 0) const SizedBox(width: 3.6),
                    child,
                  ],
                  if (live) const SizedBox(width: 1.8),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _BarPainter extends CustomPainter {
  _BarPainter({
    required this.kind,
    required this.outcome,
    required this.cut,
    required this.content,
    required this.canvas,
    required this.sheen,
  }) : super(repaint: outcome == Outcome.live ? sheen : null);

  final Color kind;
  final Outcome outcome;
  final bool cut;
  final Color content;
  final Color canvas;
  final Animation<double>? sheen;

  @override
  void paint(Canvas canvas, Size size) {
    final rect = Offset.zero & size;
    if (outcome == Outcome.stale) {
      canvas.drawRect(rect, Paint()..color = kind.withValues(alpha: .45));
    } else if (outcome == Outcome.stopped) {
      hatch(canvas, rect, kind.withValues(alpha: .18), 4.5, .9);
      canvas.drawRect(
        rect.deflate(.5),
        Paint()
          ..style = PaintingStyle.stroke
          ..color = kind.withValues(alpha: .55),
      );
      canvas.drawRect(
        Rect.fromLTWH(0, 0, 2.7, size.height),
        Paint()..color = kind,
      );
    } else {
      final (top, bottom) = outcome == Outcome.failed
          ? (Color.lerp(content, kind, .70)!, Color.lerp(content, kind, .55)!)
          : (
              Color.lerp(Colors.white, kind, .88)!,
              Color.lerp(Colors.black, kind, .86)!,
            );
      canvas.drawRect(
        rect,
        Paint()
          ..shader = LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            colors: [top, bottom],
          ).createShader(rect),
      );
      final live = outcome == Outcome.live;
      // Inset highlights: a light top edge and, unless live, a dark bottom one.
      canvas.drawRect(
        Rect.fromLTWH(0, 0, size.width, 1),
        Paint()..color = Colors.white.withValues(alpha: live ? .32 : .28),
      );
      if (!live) {
        canvas.drawRect(
          Rect.fromLTWH(0, size.height - 1, size.width, 1),
          Paint()..color = Colors.black.withValues(alpha: .18),
        );
      }
      if (live) {
        final phase = sheen?.value ?? .55;
        // The sheen sweeps across in the first 55 % of each cycle.
        final t = math.min(phase / .55, 1.0);
        final band = size.width * 2.5;
        final x =
            size.width * 2.5 * (1 - t) - band * .5 + size.width * (t - .5);
        final sweep = Rect.fromLTWH(x - band / 2, 0, band, size.height);
        canvas.drawRect(
          rect,
          Paint()
            ..shader = LinearGradient(
              begin: const Alignment(-1, -.2),
              end: const Alignment(1, .2),
              colors: const [
                Color(0x00FFFFFF),
                Color(0x47FFFFFF),
                Color(0x00FFFFFF),
              ],
              stops: const [.25, .5, .75],
            ).createShader(sweep),
        );
        // The growing edge: a white line with a glow.
        final edge = Rect.fromLTWH(size.width - 1.8, 0, 1.8, size.height);
        canvas.drawRect(
          edge.inflate(1.8),
          Paint()
            ..color = Colors.white.withValues(alpha: .6)
            ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 3.6),
        );
        canvas.drawRect(
          edge,
          Paint()..color = Colors.white.withValues(alpha: .9),
        );
      }
    }
    if (cut) {
      final fade = Rect.fromLTWH(0, 0, 9, size.height);
      canvas.drawRect(
        fade,
        Paint()
          ..shader = LinearGradient(
            colors: [
              this.canvas.withValues(alpha: .5),
              this.canvas.withValues(alpha: 0),
            ],
          ).createShader(fade),
      );
    }
  }

  @override
  bool shouldRepaint(_BarPainter old) =>
      old.kind != kind ||
      old.outcome != outcome ||
      old.cut != cut ||
      old.content != content ||
      old.canvas != canvas;
}

/// A scheduled run's dashed label, its marker on the side it points from.
class _GhostLabel extends StatelessWidget {
  const _GhostLabel({
    required this.text,
    required this.flip,
    required this.onTap,
    this.face,
  });
  final String text;
  final bool flip;
  final VoidCallback? onTap;
  final Widget? face;
  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final ink = onTap == null ? colors.textMuted : colors.textSecondary;
    return Semantics(
      button: onTap != null,
      label: text,
      onTap: onTap,
      excludeSemantics: true,
      child: CustomPaint(
        foregroundPainter: _GhostPainter(
          dash: colors.strongBorder,
          marker: ink,
          flip: flip,
        ),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(4.5 + 1, 1, 6.3 + 1, 1),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              if (face != null) ...[face!, const SizedBox(width: 3.6)],
              Flexible(
                child: Text(
                  text,
                  maxLines: 1,
                  softWrap: false,
                  overflow: TextOverflow.ellipsis,
                  style: pdText(ink, size: 9.9),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _GhostPainter extends CustomPainter {
  _GhostPainter({required this.dash, required this.marker, required this.flip});
  final Color dash;
  final Color marker;
  final bool flip;

  @override
  void paint(Canvas canvas, Size size) {
    DashedOutline(color: dash, radius: 4.5).paint(canvas, size);
    // The marker reaches a little past the label, at the moment it is due.
    final x = flip ? size.width - 1.8 : 0.0;
    canvas.drawRRect(
      RRect.fromRectAndRadius(
        Rect.fromLTWH(x, -1.7, 1.8, size.height + 3.4),
        const Radius.circular(1),
      ),
      Paint()..color = marker,
    );
  }

  @override
  bool shouldRepaint(_GhostPainter old) =>
      old.dash != dash || old.marker != marker || old.flip != flip;
}
