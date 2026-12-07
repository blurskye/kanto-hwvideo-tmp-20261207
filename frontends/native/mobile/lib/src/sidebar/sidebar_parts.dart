/// The pieces of the phone drawer, after the design mock's phone sidebar and
/// the web drawer (`components/mobile/sidebar/phone.css`). The mock draws the
/// phone at 90 %, so its plain sizes appear here at 0.9x; rows, the switcher,
/// the search bar and the gutter stay whole.
library;

import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../color_tokens.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'sidebar_icons.dart';

/// Row height and the smallest touch target.
const double drawerRow = 44;

/// The drawer's side gutter.
const double drawerGutter = 16;

/// Plain row text.
const double drawerText = 15.3;

/// Space inside a row and between its icon and text.
const double drawerPad = 10.8;

/// The drawer's text: Inter at the mock's tight tracking.
TextStyle drawerStyle(
  Color color, {
  double size = drawerText,
  FontWeight weight = FontWeight.w400,
  double? height,
}) => TextStyle(
  color: color,
  fontSize: size,
  fontWeight: weight,
  height: height,
  letterSpacing: -.005 * size,
);

/// A press target with the drawer's quiet press colour and no splash or tap
/// focus ring. A hardware keyboard still shows where focus is.
class DrawerTap extends StatelessWidget {
  const DrawerTap({
    super.key,
    required this.child,
    required this.onTap,
    this.onLongPress,
    this.radius = 7.2,
    this.pressed,
    this.label,
    this.semanticValue,
    this.selected = false,
  });

  final Widget child;
  final VoidCallback? onTap;
  final VoidCallback? onLongPress;
  final double radius;

  /// The colour while pressed; the hover token by default.
  final Color? pressed;
  final String? label;
  final String? semanticValue;
  final bool selected;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Semantics(
      container: true,
      button: true,
      selected: selected,
      label: label,
      value: semanticValue,
      enabled: onTap != null || onLongPress != null,
      onTap: onTap,
      onLongPress: onLongPress,
      child: InkWell(
        excludeFromSemantics: true,
        onTap: onTap,
        onLongPress: onLongPress,
        borderRadius: BorderRadius.circular(radius),
        splashFactory: NoSplash.splashFactory,
        mouseCursor: SystemMouseCursors.click,
        highlightColor: selected ? Colors.transparent : pressed ?? colors.hover,
        hoverColor: Colors.transparent,
        focusColor: colors.hover,
        child: label == null ? child : ExcludeSemantics(child: child),
      ),
    );
  }
}

/// A nav row: an icon and a label, 44 tall. New chat is brighter; the list
/// actions (New bot, New project) are muted.
class DrawerNavRow extends StatelessWidget {
  const DrawerNavRow({
    super.key,
    required this.glyph,
    required this.label,
    required this.onTap,
    this.strong = false,
    this.quiet = false,
    this.semanticLabel,
  });

  final SidebarGlyph glyph;
  final String label;
  final VoidCallback? onTap;
  final bool strong;
  final bool quiet;
  final String? semanticLabel;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final text = strong
        ? colors.textPrimary
        : quiet
        ? colors.textMuted
        : colors.textSecondary;
    final icon = strong ? colors.textSecondary : colors.textMuted;
    return DrawerTap(
      onTap: onTap,
      label: semanticLabel ?? label,
      child: SizedBox(
        height: drawerRow,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: drawerPad),
          child: Row(
            children: [
              SidebarIcon(glyph, color: icon),
              const SizedBox(width: drawerPad),
              Expanded(
                child: Text(
                  label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: drawerStyle(text),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// A chat row: its title, then its one mark or when it last moved. Hold it
/// for its sheet.
class DrawerChatRow extends StatelessWidget {
  const DrawerChatRow({
    super.key,
    required this.title,
    required this.selected,
    required this.status,
    required this.onTap,
    required this.onLongPress,
    this.time = '',
    this.nested = false,
    this.last = false,
  });

  final String title;
  final bool selected;
  final api.PhoneRowStatus status;

  /// When it last moved, as the row shows it.
  final String time;

  /// Under a project: indented, with the tree's rail and an elbow into it.
  final bool nested;

  /// The project's last chat row, where the rail ends in its elbow.
  final bool last;
  final VoidCallback onTap;
  final VoidCallback onLongPress;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final row = Padding(
      padding: EdgeInsets.only(bottom: .9, left: nested ? drawerTreeIndent : 0),
      child: Material(
        type: MaterialType.transparency,
        child: Ink(
          decoration: BoxDecoration(
            color: selected ? colors.selected : null,
            borderRadius: BorderRadius.circular(7.2),
          ),
          child: DrawerTap(
            onTap: onTap,
            onLongPress: onLongPress,
            selected: selected,
            label: title,
            semanticValue: _statusLabel(status) ?? time,
            child: SizedBox(
              height: drawerRow,
              child: Padding(
                padding: EdgeInsets.only(
                  left: nested ? 7.2 : drawerPad,
                  right: drawerPad,
                ),
                child: Row(
                  children: [
                    Expanded(
                      child: Text(
                        title,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: drawerStyle(
                          selected ? colors.textPrimary : colors.textSecondary,
                          height: 19.8 / drawerText,
                        ),
                      ),
                    ),
                    const SizedBox(width: 7.2),
                    DrawerRowMark(status, time: time),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
    if (!nested) return row;
    return CustomPaint(
      painter: _TreeLines(
        color: Color.lerp(colors.navigationCanvas, colors.textMuted, .38)!,
        last: last,
      ),
      child: row,
    );
  }
}

/// Where a project's chats start: past the rail (18) and its elbow.
const double drawerTreeIndent = 30.6;

/// The mock's project tree: a 1px rail under the folder icon, and a soft
/// elbow from it into each chat. The last chat's elbow ends the rail.
class _TreeLines extends CustomPainter {
  const _TreeLines({required this.color, required this.last});

  final Color color;
  final bool last;

  static const _rail = 18.5;
  static const _elbow = 10.8;
  static const _radius = 7.2;

  @override
  void paint(Canvas canvas, Size size) {
    const mid = drawerRow / 2;
    final paint = Paint()
      ..color = color
      ..strokeWidth = 1
      ..style = PaintingStyle.stroke;
    final path = Path()
      ..moveTo(_rail, 0)
      ..lineTo(_rail, mid - _radius)
      ..quadraticBezierTo(_rail, mid, _rail + _radius, mid)
      ..lineTo(_rail + _elbow, mid);
    if (!last) {
      path
        ..moveTo(_rail, mid - _radius)
        ..lineTo(_rail, size.height);
    }
    canvas.drawPath(path, paint);
  }

  @override
  bool shouldRepaint(_TreeLines old) => old.color != color || old.last != last;
}

String? _statusLabel(api.PhoneRowStatus status) => switch (status) {
  api.PhoneRowStatus.ask || api.PhoneRowStatus.question => 'Needs you',
  api.PhoneRowStatus.limited => 'Usage limit',
  api.PhoneRowStatus.working => 'Working',
  api.PhoneRowStatus.failed => 'Failed',
  api.PhoneRowStatus.done || api.PhoneRowStatus.idle => null,
};

bool _needsYou(api.PhoneRowStatus status) =>
    status == api.PhoneRowStatus.ask || status == api.PhoneRowStatus.question;

/// The size of a row's mark.
const double _mark = 14;

/// A chat row's one mark, as the mock's RowMark: needs you, working, failed or
/// usage limit, else when it last moved. A chat that is fine shows only its
/// time.
class DrawerRowMark extends StatelessWidget {
  const DrawerRowMark(this.status, {super.key, this.time = ''});

  final api.PhoneRowStatus status;
  final String time;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final when = Text(
      time,
      style: drawerStyle(colors.textMuted, size: 13).copyWith(
        fontFeatures: const [FontFeature.tabularFigures()],
      ),
    );
    final label = _statusLabel(status);
    Widget mark(Widget child) => Tooltip(
      message: label!,
      child: SizedBox.square(
        dimension: _mark,
        child: Center(child: child),
      ),
    );
    return switch (status) {
      api.PhoneRowStatus.ask ||
      api.PhoneRowStatus.question => mark(const NeedsDot(size: _mark / 2)),
      api.PhoneRowStatus.working => mark(const RunningSpinner()),
      api.PhoneRowStatus.limited => mark(
        CustomPaint(
          size: const Size.square(_mark),
          painter: _ClockPainter(colors.textMuted),
        ),
      ),
      api.PhoneRowStatus.failed => Tooltip(
        message: label!,
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            SidebarIcon(SidebarGlyph.error, size: 12, color: colors.danger),
            if (time.isNotEmpty) ...[const SizedBox(width: 4), when],
          ],
        ),
      ),
      _ => time.isEmpty ? const SizedBox.shrink() : when,
    };
  }
}

/// The usage-limit mark: a clock ring.
class _ClockPainter extends CustomPainter {
  _ClockPainter(this.color);

  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final unit = size.width / 14;
    final paint = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.4 * unit
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round
      ..color = color;
    canvas.drawCircle(Offset(7 * unit, 7 * unit), 5.5 * unit, paint);
    canvas.drawPath(
      Path()
        ..moveTo(7 * unit, 4 * unit)
        ..lineTo(7 * unit, 7.2 * unit)
        ..lineTo(9 * unit, 8.4 * unit),
      paint,
    );
  }

  @override
  bool shouldRepaint(_ClockPainter old) => old.color != color;
}

/// The needs-you dot: the blue accent with a soft glow. [pulse] rings it out
/// every 1.7 s, as on bot rows and the Dashboard button; reduced motion keeps
/// it still. [ring] cuts it out of what it sits on.
class NeedsDot extends StatefulWidget {
  const NeedsDot({super.key, this.size = 8, this.pulse = false, this.ring});

  final double size;
  final bool pulse;
  final Color? ring;

  @override
  State<NeedsDot> createState() => _NeedsDotState();
}

class _NeedsDotState extends State<NeedsDot>
    with SingleTickerProviderStateMixin {
  late final AnimationController _pulse = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 1700),
  );

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _follow();
  }

  @override
  void didUpdateWidget(NeedsDot oldWidget) {
    super.didUpdateWidget(oldWidget);
    _follow();
  }

  void _follow() {
    if (widget.pulse && !phoneReducedMotion(context)) {
      if (!_pulse.isAnimating) _pulse.repeat();
    } else {
      _pulse
        ..stop()
        ..value = 0;
    }
  }

  @override
  void dispose() {
    _pulse.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final accent = KantoColors.of(context).accent;
    final ring = widget.ring;
    return AnimatedBuilder(
      animation: _pulse,
      builder: (context, _) {
        final out = Curves.easeOut.transform(_pulse.value);
        return Container(
          width: widget.size,
          height: widget.size,
          decoration: BoxDecoration(
            color: accent,
            shape: BoxShape.circle,
            boxShadow: [
              if (ring != null) BoxShadow(color: ring, spreadRadius: 2),
              BoxShadow(
                color: accent.withValues(alpha: .55),
                blurRadius: 6,
              ),
              if (_pulse.isAnimating)
                BoxShadow(
                  color: accent.withValues(alpha: .45 * (1 - out)),
                  spreadRadius: 5 * out,
                ),
            ],
          ),
        );
      },
    );
  }
}

/// The ring that turns while a chat runs: a muted track with the accent
/// head. Reduced motion shows a still accent ring.
class RunningSpinner extends StatefulWidget {
  const RunningSpinner({super.key});

  @override
  State<RunningSpinner> createState() => _RunningSpinnerState();
}

class _RunningSpinnerState extends State<RunningSpinner>
    with SingleTickerProviderStateMixin {
  late final AnimationController _turn = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 900),
  );
  bool _still = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _still = phoneReducedMotion(context);
    if (_still) {
      _turn.stop();
    } else if (!_turn.isAnimating) {
      _turn.repeat();
    }
  }

  @override
  void dispose() {
    _turn.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final track = colors.textMuted.withValues(alpha: .4);
    return Semantics(
      label: 'Working',
      child: RotationTransition(
        turns: _turn,
        child: CustomPaint(
          size: const Size.square(_mark),
          painter: _RingPainter(_still ? colors.accent : track, colors.accent),
        ),
      ),
    );
  }
}

class _RingPainter extends CustomPainter {
  _RingPainter(this.track, this.head);

  final Color track;
  final Color head;

  @override
  void paint(Canvas canvas, Size size) {
    final stroke = size.width / 8;
    final rect = (Offset.zero & size).deflate(stroke / 2);
    final paint = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = stroke
      ..color = track;
    canvas.drawOval(rect, paint);
    canvas.drawArc(
      rect,
      -math.pi * 3 / 4,
      math.pi / 2,
      false,
      paint..color = head,
    );
  }

  @override
  bool shouldRepaint(_RingPainter old) =>
      old.track != track || old.head != head;
}

/// How a piece of work ended, for [WorkMark].
enum WorkEnd { done, failed, stopped }

/// How a subagent's run ended; null while it is still going.
WorkEnd? workerEnd(api.PhoneWorkerStatus status) => switch (status) {
  api.PhoneWorkerStatus.queued ||
  api.PhoneWorkerStatus.running ||
  api.PhoneWorkerStatus.stopping => null,
  api.PhoneWorkerStatus.done => WorkEnd.done,
  api.PhoneWorkerStatus.failed => WorkEnd.failed,
  api.PhoneWorkerStatus.stopped ||
  api.PhoneWorkerStatus.interrupted => WorkEnd.stopped,
};

/// The lead mark for an agent or command, as the mock's WorkMark: the
/// spinner while it runs, then the same ring closed around how it ended — a
/// check when done, a red cross when it failed, a slash when it was stopped.
class WorkMark extends StatelessWidget {
  const WorkMark({super.key, required this.end});

  /// Null while the work runs.
  final WorkEnd? end;

  @override
  Widget build(BuildContext context) {
    final end = this.end;
    if (end == null) return const RunningSpinner();
    final colors = KantoColors.of(context);
    return Semantics(
      label: switch (end) {
        WorkEnd.done => 'Done',
        WorkEnd.failed => 'Failed',
        WorkEnd.stopped => 'Stopped',
      },
      child: CustomPaint(
        size: const Size.square(_mark),
        painter: _EndPainter(
          end,
          end == WorkEnd.failed ? colors.danger : colors.textMuted,
        ),
      ),
    );
  }
}

class _EndPainter extends CustomPainter {
  _EndPainter(this.end, this.color);

  final WorkEnd end;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    // The mock draws it on a 12-unit box: a 5.25 ring, 1.5 wide.
    final unit = size.width / 12;
    final paint = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.5 * unit
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round
      ..color = color;
    Offset at(double x, double y) => Offset(x * unit, y * unit);
    canvas.drawCircle(at(6, 6), 5.25 * unit, paint);
    final path = switch (end) {
      WorkEnd.done => Path()
        ..moveTo(3.8 * unit, 6.2 * unit)
        ..lineTo(5.3 * unit, 7.6 * unit)
        ..lineTo(8.2 * unit, 4.6 * unit),
      WorkEnd.failed => Path()
        ..moveTo(4.4 * unit, 4.4 * unit)
        ..lineTo(7.6 * unit, 7.6 * unit)
        ..moveTo(7.6 * unit, 4.4 * unit)
        ..lineTo(4.4 * unit, 7.6 * unit),
      WorkEnd.stopped => Path()
        ..moveTo(3.2 * unit, 8.8 * unit)
        ..lineTo(8.8 * unit, 3.2 * unit),
    };
    canvas.drawPath(path, paint);
  }

  @override
  bool shouldRepaint(_EndPainter old) => old.end != end || old.color != color;
}

/// A muted row that opens a longer list: its label, then a chevron. Ends the
/// Chats tab ("Show all") and a project's preview ("Show all 12").
class DrawerEndRow extends StatelessWidget {
  const DrawerEndRow({
    super.key,
    required this.label,
    required this.onTap,
    this.nested = false,
  });

  final String label;
  final VoidCallback onTap;
  final bool nested;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return DrawerTap(
      onTap: onTap,
      label: label,
      child: SizedBox(
        height: drawerRow,
        child: Padding(
          padding: EdgeInsets.only(
            left: nested ? drawerTreeIndent + 7.2 : drawerPad,
            right: drawerPad,
          ),
          child: Row(
            children: [
              Expanded(
                child: Text(
                  label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: drawerStyle(colors.textMuted),
                ),
              ),
              SidebarIcon(
                SidebarGlyph.right,
                size: 15,
                color: colors.textMuted,
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// A bot or group row: a face (or faces), the name, then the last words. Hold it for its sheet; a tap on it makes the faces
/// look at you.
class DrawerBotRow extends StatelessWidget {
  const DrawerBotRow({
    super.key,
    required this.face,
    required this.name,
    required this.time,
    required this.detail,
    required this.status,
    required this.selected,
    required this.onTap,
    required this.onLongPress,
    this.unread = 0,
  });

  final Widget face;
  final String name;
  final String time;
  final String detail;

  /// Replies you haven't read, as a count at the end of the second line.
  final int unread;
  final api.PhoneRowStatus status;
  final bool selected;
  final VoidCallback onTap;
  final VoidCallback onLongPress;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: const EdgeInsets.only(bottom: 1.8),
      child: AvatarHost(
        child: Material(
          type: MaterialType.transparency,
          child: Ink(
            decoration: BoxDecoration(
              color: selected ? colors.selected : null,
              borderRadius: BorderRadius.circular(9),
            ),
            child: DrawerTap(
              onTap: onTap,
              onLongPress: onLongPress,
              radius: 9,
              selected: selected,
              label: unread > 0 ? 'Open $name, $unread unread' : 'Open $name',
              semanticValue: _statusLabel(status),
              child: ConstrainedBox(
                constraints: const BoxConstraints(minHeight: 64),
                child: Padding(
                  padding: const EdgeInsets.only(left: 7.2, right: drawerPad),
                  child: Row(
                    children: [
                      face,
                      const SizedBox(width: drawerPad),
                      Expanded(
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Row(
                              crossAxisAlignment: CrossAxisAlignment.baseline,
                              textBaseline: TextBaseline.alphabetic,
                              children: [
                                Expanded(
                                  child: Row(
                                    children: [
                                      Flexible(
                                        child: Text(
                                          name,
                                          maxLines: 1,
                                          overflow: TextOverflow.ellipsis,
                                          style: drawerStyle(
                                            colors.textPrimary,
                                            weight: FontWeight.w500,
                                            height: 19.8 / drawerText,
                                          ),
                                        ),
                                      ),
                                      if (_needsYou(status)) ...[
                                        const SizedBox(width: 6),
                                        const NeedsDot(pulse: true),
                                      ],
                                    ],
                                  ),
                                ),
                                if (time.isNotEmpty) ...[
                                  const SizedBox(width: 8),
                                  Text(
                                    time,
                                    style:
                                        drawerStyle(
                                          colors.textMuted,
                                          size: 13,
                                        ).copyWith(
                                          fontFeatures: const [
                                            FontFeature.tabularFigures(),
                                          ],
                                        ),
                                  ),
                                ],
                              ],
                            ),
                            const SizedBox(height: 2.7),
                            Row(
                              children: [
                                Expanded(
                                  child: Text(
                                    detail,
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: drawerStyle(
                                      colors.textSecondary,
                                      size: 13.5,
                                      height: 18 / 13.5,
                                    ),
                                  ),
                                ),
                                UnreadPill(count: unread),
                              ],
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Bots | Projects | Chats: a filled track with a raised tab that slides.
class DrawerSegments extends StatelessWidget {
  const DrawerSegments({
    super.key,
    required this.labels,
    required this.index,
    required this.onSelect,
  });

  final List<String> labels;
  final int index;
  final ValueChanged<int> onSelect;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    // The mock's `.sidebar-segments`: the sidebar's own colour inside a
    // hairline, and a raised pill on the picked view.
    final active = colors.raised;
    final slide = phoneReducedMotion(context)
        ? Duration.zero
        : const Duration(milliseconds: 340);
    return Container(
      height: 46,
      margin: const EdgeInsets.fromLTRB(drawerGutter, 3.6, drawerGutter, 10.8),
      padding: const EdgeInsets.all(2.7),
      decoration: BoxDecoration(
        color: colors.navigationCanvas,
        border: Border.all(color: colors.border),
        borderRadius: BorderRadius.circular(10.8),
      ),
      child: LayoutBuilder(
        builder: (context, constraints) {
          final width = constraints.maxWidth / labels.length;
          return Stack(
            children: [
              AnimatedPositioned(
                duration: slide,
                curve: phoneEaseOut,
                left: index * width,
                top: 0,
                bottom: 0,
                width: width,
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    color: active,
                    borderRadius: BorderRadius.circular(7.2),
                    boxShadow: const [
                      BoxShadow(
                        color: Color(0x33000000),
                        offset: Offset(0, .9),
                        blurRadius: 1.8,
                      ),
                    ],
                  ),
                ),
              ),
              Row(
                children: [
                  for (var i = 0; i < labels.length; i++)
                    Expanded(
                      child: DrawerTap(
                        selected: i == index,
                        label: labels[i],
                        onTap: () => onSelect(i),
                        child: Center(
                          child: AnimatedDefaultTextStyle(
                            duration: const Duration(milliseconds: 220),
                            style: DefaultTextStyle.of(context).style.merge(
                              drawerStyle(
                                i == index
                                    ? colors.textPrimary
                                    : colors.textSecondary,
                                size: 14.4,
                                weight: FontWeight.w500,
                              ),
                            ),
                            child: Text(labels[i], maxLines: 1),
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ],
          );
        },
      ),
    );
  }
}

/// The three lists side by side; the active one slides in with the tab. All
/// stay mounted so each keeps its scroll.
class DrawerTrack extends StatelessWidget {
  const DrawerTrack({super.key, required this.index, required this.children});

  final int index;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final slide = phoneReducedMotion(context)
        ? Duration.zero
        : const Duration(milliseconds: 340);
    return ClipRect(
      child: LayoutBuilder(
        builder: (context, constraints) {
          final width = constraints.maxWidth;
          return TweenAnimationBuilder<double>(
            tween: Tween(end: index.toDouble()),
            duration: slide,
            curve: phoneEaseOut,
            builder: (context, at, _) => Stack(
              children: [
                for (var i = 0; i < children.length; i++)
                  Positioned(
                    left: (i - at) * width,
                    width: width,
                    top: 0,
                    bottom: 0,
                    child: Offstage(
                      offstage: (i - at).abs() >= 1,
                      child: TickerMode(
                        enabled: (i - at).abs() < 1,
                        child: IgnorePointer(
                          ignoring: i != index,
                          child: ExcludeSemantics(
                            excluding: i != index,
                            child: ExcludeFocus(
                              excluding: i != index,
                              child: children[i],
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
              ],
            ),
          );
        },
      ),
    );
  }
}

/// The drawer's footer, one row: the machine, then Dashboard (with the
/// needs-you dot while anything needs you, no count), Usage and Settings.
class DrawerFooter extends StatelessWidget {
  const DrawerFooter({
    super.key,
    required this.machine,
    required this.needs,
    required this.onMachine,
    required this.onDashboard,
    required this.onUsage,
    required this.onSettings,
  });

  final String machine;

  /// How many things need the person; the dot shows above zero.
  final int needs;
  final VoidCallback onMachine;
  final VoidCallback onDashboard;
  final VoidCallback onUsage;
  final VoidCallback onSettings;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: EdgeInsets.fromLTRB(
        drawerGutter,
        7.2,
        drawerGutter,
        7.2 + MediaQuery.paddingOf(context).bottom,
      ),
      child: Row(
        children: [
          Expanded(
            child: DrawerTap(
              onTap: onMachine,
              label: 'Machine: $machine',
              child: SizedBox(
                height: drawerRow,
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: drawerPad),
                  child: Row(
                    children: [
                      SidebarIcon(
                        SidebarGlyph.machine,
                        color: colors.textMuted,
                      ),
                      const SizedBox(width: drawerPad),
                      Expanded(
                        child: Text(
                          machine,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: drawerStyle(colors.textSecondary),
                        ),
                      ),
                      const SizedBox(width: drawerPad),
                      SidebarIcon(
                        SidebarGlyph.updown,
                        size: 16.2,
                        color: colors.textMuted,
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
          const SizedBox(width: 1.8),
          _Tool(
            glyph: SidebarGlyph.dashboard,
            label: needs > 0 ? 'Dashboard, needs you' : 'Dashboard',
            onTap: onDashboard,
            badge: needs > 0
                ? NeedsDot(pulse: true, ring: colors.navigationCanvas)
                : null,
          ),
          const SizedBox(width: 1.8),
          _Tool(glyph: SidebarGlyph.usage, label: 'Usage', onTap: onUsage),
          const SizedBox(width: 1.8),
          _Tool(
            glyph: SidebarGlyph.settings,
            label: 'Settings',
            onTap: onSettings,
          ),
        ],
      ),
    );
  }
}

class _Tool extends StatelessWidget {
  const _Tool({
    required this.glyph,
    required this.label,
    required this.onTap,
    this.badge,
  });

  final SidebarGlyph glyph;
  final String label;
  final VoidCallback onTap;
  final Widget? badge;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return SizedBox.square(
      dimension: drawerRow,
      child: DrawerTap(
        onTap: onTap,
        label: label,
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            Center(child: SidebarIcon(glyph, color: colors.textMuted)),
            if (badge != null) Positioned(top: 9, right: 9, child: badge!),
          ],
        ),
      ),
    );
  }
}

/// The unread count at the end of a bot row's second line. It pops in, its
/// number rolls up when more arrive, and it shrinks away once read. Reduced
/// motion shows and hides it plainly.
class UnreadPill extends StatelessWidget {
  const UnreadPill({super.key, required this.count});

  final int count;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final label = count > 99 ? '99+' : '$count';
    final pill = Container(
      height: 18,
      constraints: const BoxConstraints(minWidth: 18),
      margin: const EdgeInsetsDirectional.only(start: 6),
      padding: const EdgeInsets.symmetric(horizontal: 5),
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: colors.accent,
        borderRadius: BorderRadius.circular(999),
      ),
      clipBehavior: Clip.hardEdge,
      child: AnimatedSwitcher(
        duration: phoneMotionDuration(context, 260),
        reverseDuration: phoneMotionDuration(context, 170),
        switchInCurve: Curves.easeOutCubic,
        switchOutCurve: Curves.easeInCubic,
        transitionBuilder: (child, animation) {
          final entering = child.key == ValueKey(label);
          return FadeTransition(
            opacity: animation,
            child: SlideTransition(
              position: Tween(
                begin: Offset(0, entering ? .7 : -.7),
                end: Offset.zero,
              ).animate(animation),
              child: child,
            ),
          );
        },
        child: Text(
          label,
          key: ValueKey(label),
          style: const TextStyle(
            color: Colors.white,
            fontSize: 11,
            height: 18 / 11,
            fontWeight: FontWeight.w600,
            fontFeatures: [FontFeature.tabularFigures()],
          ),
        ),
      ),
    );
    return AnimatedSwitcher(
      duration: phoneMotionDuration(context, 220),
      reverseDuration: phoneMotionDuration(context, 210),
      switchInCurve: Curves.easeOutBack,
      switchOutCurve: Curves.easeInCubic,
      transitionBuilder: (child, animation) => FadeTransition(
        opacity: animation,
        child: ScaleTransition(
          scale: Tween(begin: .5, end: 1.0).animate(animation),
          child: child,
        ),
      ),
      child: count > 0
          ? KeyedSubtree(key: const ValueKey('unread'), child: pill)
          : const SizedBox.shrink(key: ValueKey('read')),
    );
  }
}
