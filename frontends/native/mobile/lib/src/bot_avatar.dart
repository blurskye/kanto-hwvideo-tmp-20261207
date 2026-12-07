import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';

import 'bot_face.dart';
import 'color_tokens.dart';
import 'phone_motion.dart';
import 'rust/api.dart' as api;

/// The seed a bot's face is drawn from: its stored seed, else its id, else its name.
String faceSeed(api.BotInfo bot) => [
  bot.avatarSeed,
  bot.id,
  bot.name,
].firstWhere((value) => value.isNotEmpty, orElse: () => '');

/// A bounded raster picture (`data:image/png|jpeg;base64,…`, at most 16 KiB)
/// replaces the face; anything else does not.
Uint8List? _picture(String value) {
  if (value.length > 16 * 1024) return null;
  for (final prefix in ['data:image/png;base64,', 'data:image/jpeg;base64,']) {
    if (value.startsWith(prefix)) {
      try {
        return base64Decode(value.substring(prefix.length));
      } on FormatException {
        return null;
      }
    }
  }
  return null;
}

/// A row whose avatars notice a tap: their eyes look straight out and open a
/// touch wider, then drift back after 1.2 s (the mock's `data-avatar-host`).
class AvatarHost extends StatefulWidget {
  const AvatarHost({super.key, required this.child});

  final Widget child;

  static bool noticed(BuildContext context) =>
      context
          .dependOnInheritedWidgetOfExactType<_HostScope>()
          ?.notifier
          ?.value ??
      false;

  @override
  State<AvatarHost> createState() => _AvatarHostState();
}

class _AvatarHostState extends State<AvatarHost> {
  final _noticed = ValueNotifier(false);
  Timer? _settle;

  @override
  void dispose() {
    _settle?.cancel();
    _noticed.dispose();
    super.dispose();
  }

  void _down(PointerDownEvent event) {
    _noticed.value = true;
    _settle?.cancel();
    _settle = Timer(const Duration(milliseconds: 1200), () {
      _noticed.value = false;
    });
  }

  @override
  Widget build(BuildContext context) => Listener(
    onPointerDown: _down,
    child: _HostScope(notifier: _noticed, child: widget.child),
  );
}

class _HostScope extends InheritedNotifier<ValueNotifier<bool>> {
  const _HostScope({required super.notifier, required super.child});
}

/// A bot's avatar: its picture, else the plush face its seed draws (a lit body
/// with a felt grain and two eyes). Left alone it glances about every few
/// seconds and blinks; while it works it keeps one busy glance and shows typing
/// dots; when it needs you its eyes lift. Inside an [AvatarHost] a tap makes it
/// look at you. Reduced motion keeps it still.
class BotAvatar extends StatefulWidget {
  const BotAvatar({
    super.key,
    required this.seed,
    required this.size,
    this.picture = '',
    this.working = false,
    this.attention = false,
  });

  final String seed;
  final double size;

  /// The bot's stored icon; shown instead of the face when it is a bounded raster.
  final String picture;
  final bool working;
  final bool attention;

  @override
  State<BotAvatar> createState() => _BotAvatarState();
}

class _BotAvatarState extends State<BotAvatar> with TickerProviderStateMixin {
  // A blink: 130 ms closing, 234 ms opening, every 5.2 s (the mock's keyframes).
  late final AnimationController _blink = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 364),
  );
  Timer? _blinkTimer;
  Timer? _wanderTimer;
  int _wander = 0;
  int _step = 0;
  bool _still = true;

  bool get _alive => _picture(widget.picture) == null && !_still;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final still = phoneReducedMotion(context);
    if (still != _still) {
      _still = still;
      _restart();
    }
  }

  @override
  void didUpdateWidget(BotAvatar oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.seed != widget.seed ||
        oldWidget.working != widget.working ||
        oldWidget.picture != widget.picture) {
      _restart();
    }
  }

  @override
  void dispose() {
    _blinkTimer?.cancel();
    _wanderTimer?.cancel();
    _blink.dispose();
    super.dispose();
  }

  void _restart() {
    _blinkTimer?.cancel();
    _wanderTimer?.cancel();
    _blinkTimer = null;
    _wanderTimer = null;
    _blink.value = 0;
    _wander = 0;
    _step = 0;
    if (!_alive) return;
    final face = botFace(widget.seed);
    final first = Duration(
      milliseconds: ((face.blinkDelay + 4.836) * 1000).round(),
    );
    _blinkTimer = Timer(first, () {
      _blinkOnce();
      _blinkTimer = Timer.periodic(
        const Duration(milliseconds: 5200),
        (_) => _blinkOnce(),
      );
    });
    if (!widget.working) _scheduleGlance();
  }

  void _blinkOnce() {
    if (mounted) _blink.forward(from: 0);
  }

  void _scheduleGlance() {
    final look = widget.seed;
    _wanderTimer = Timer(glanceWait(look, _step), () {
      if (!mounted) return;
      final jump = glanceJump(look, _step);
      _step++;
      setState(() => _wander += jump);
      _scheduleGlance();
    });
  }

  Widget _generatedFace(double size, {required bool noticed}) {
    final face = botFace(widget.seed);
    final glance = idleGlance(widget.seed, _wander, widget.working);
    final gaze = noticed ? Offset.zero : Offset(glance.$1, glance.$2);
    final duration = _still
        ? Duration.zero
        : Duration(milliseconds: noticed ? 140 : 900);
    final curve = noticed
        ? const Cubic(.2, .7, .3, 1)
        : const Cubic(.45, 0, .3, 1);
    final generated = Stack(
      key: ValueKey(widget.seed),
      children: [
        RepaintBoundary(
          child: CustomPaint(
            size: Size.square(size),
            painter: _BodyPainter(face, felt: size >= 20),
          ),
        ),
        TweenAnimationBuilder<Offset>(
          tween: Tween(end: gaze),
          duration: duration,
          curve: curve,
          builder: (context, gaze, _) => TweenAnimationBuilder<double>(
            // Needing you, the eyes lift a little.
            tween: Tween(end: widget.attention ? -3.0 : 0.0),
            duration: _still
                ? Duration.zero
                : const Duration(milliseconds: 900),
            curve: const Cubic(.45, 0, .3, 1),
            builder: (context, lift, _) => TweenAnimationBuilder<double>(
              // Noticing you, they open a touch wider.
              tween: Tween(end: noticed ? 1.1 : 1.0),
              duration: _still
                  ? Duration.zero
                  : const Duration(milliseconds: 140),
              curve: Curves.easeOut,
              builder: (context, open, _) => AnimatedBuilder(
                animation: _blink,
                builder: (context, _) => CustomPaint(
                  size: Size.square(size),
                  painter: _EyesPainter(
                    face,
                    gaze: gaze,
                    lift: lift,
                    open: open,
                    blink: _blinkScale(_blink.value),
                  ),
                ),
              ),
            ),
          ),
        ),
      ],
    );
    return _still
        ? generated
        : AnimatedSwitcher(
            duration: const Duration(milliseconds: 220),
            reverseDuration: const Duration(milliseconds: 140),
            switchInCurve: const Cubic(.33, 1, .68, 1),
            transitionBuilder: (child, animation) => FadeTransition(
              opacity: animation,
              child: ScaleTransition(
                scale: Tween(begin: .82, end: 1.0).animate(animation),
                child: child,
              ),
            ),
            child: generated,
          );
  }

  @override
  Widget build(BuildContext context) {
    final size = widget.size;
    final picture = _picture(widget.picture);
    final noticed = _alive && AvatarHost.noticed(context);
    final Widget art;
    if (picture != null) {
      art = ClipRRect(
        borderRadius: BorderRadius.circular(size * .28),
        child: ColoredBox(
          color: KantoColors.of(context).raised,
          child: Image.memory(
            picture,
            width: size,
            height: size,
            fit: BoxFit.cover,
            gaplessPlayback: true,
            errorBuilder: (_, _, _) => _generatedFace(size, noticed: false),
          ),
        ),
      );
    } else {
      art = _generatedFace(size, noticed: noticed);
    }
    return ExcludeSemantics(
      child: SizedBox.square(
        dimension: size,
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            Positioned.fill(child: art),
            if (widget.working) _WorkingBadge(size: size, still: _still),
          ],
        ),
      ),
    );
  }
}

/// The eye's height through a blink: closing to 12 % over the first 130 ms,
/// opening over the rest.
double _blinkScale(double t) {
  if (t <= 0 || t >= 1) return 1;
  const close = 130 / 364;
  return t < close
      ? 1 - .88 * (t / close)
      : .12 + .88 * ((t - close) / (1 - close));
}

/// The typing badge: three dots that bob in turn, on the bottom-right corner.
class _WorkingBadge extends StatefulWidget {
  const _WorkingBadge({required this.size, required this.still});

  final double size;
  final bool still;

  @override
  State<_WorkingBadge> createState() => _WorkingBadgeState();
}

class _WorkingBadgeState extends State<_WorkingBadge>
    with SingleTickerProviderStateMixin {
  late final AnimationController _bob = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 1100),
  );

  @override
  void initState() {
    super.initState();
    if (!widget.still) _bob.repeat();
  }

  @override
  void didUpdateWidget(_WorkingBadge oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.still) {
      _bob.stop();
    } else if (!_bob.isAnimating) {
      _bob.repeat();
    }
  }

  @override
  void dispose() {
    _bob.dispose();
    super.dispose();
  }

  /// One dot's rise (0 to 1) at [t] seconds into the 1.1 s cycle.
  static double _rise(double t) {
    final phase = (t % 1.1) / 1.1;
    if (phase >= .6) return 0;
    final half = phase < .3 ? phase / .3 : (.6 - phase) / .3;
    return Curves.easeInOut.transform(half);
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final dot = math.max(2.0, widget.size * .07);
    return Positioned(
      right: -dot * 1.2,
      bottom: -dot * .6,
      child: Container(
        height: dot * 3.4,
        padding: EdgeInsets.symmetric(horizontal: dot * .9),
        decoration: BoxDecoration(
          color: colors.raised,
          borderRadius: BorderRadius.circular(999),
          boxShadow: [
            BoxShadow(color: colors.navigationCanvas, spreadRadius: 1.5),
            const BoxShadow(
              color: Color(0x4D000000),
              offset: Offset(0, 1),
              blurRadius: 3,
            ),
          ],
        ),
        child: AnimatedBuilder(
          animation: _bob,
          builder: (context, _) => Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              for (var i = 0; i < 3; i++) ...[
                if (i > 0) SizedBox(width: dot * .6),
                Builder(
                  builder: (context) {
                    final rise = widget.still
                        ? 0.0
                        : _rise(_bob.value * 1.1 - .15 * i + 1.1);
                    return Transform.translate(
                      offset: Offset(0, -dot * .7 * rise),
                      child: Container(
                        width: dot,
                        height: dot,
                        decoration: BoxDecoration(
                          shape: BoxShape.circle,
                          color: colors.textPrimary.withValues(
                            alpha: widget.still ? .8 : .55 + .45 * rise,
                          ),
                        ),
                      ),
                    );
                  },
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

/// A group chat's face: the bots in it, up to four. Two sit larger, corner to
/// corner and overlapping; three or four share a 2×2 grid, the third centred below.
class BotCluster extends StatelessWidget {
  const BotCluster({super.key, required this.seeds, required this.size});

  final List<String> seeds;
  final double size;

  @override
  Widget build(BuildContext context) {
    final shown = seeds.take(4).toList();
    final count = shown.length;
    final mini = (size * (count == 2 ? .62 : .5)).roundToDouble();
    Widget face(String seed) => BotAvatar(seed: seed, size: mini);
    return SizedBox.square(
      dimension: size,
      child: switch (count) {
        0 => null,
        1 => Center(child: face(shown[0])),
        2 => Stack(
          children: [
            Positioned(left: 0, top: 0, child: face(shown[0])),
            Positioned(right: 0, bottom: 0, child: face(shown[1])),
          ],
        ),
        _ => Stack(
          children: [
            Positioned(left: 0, top: 0, child: face(shown[0])),
            Positioned(right: 0, top: 0, child: face(shown[1])),
            if (count == 3)
              Positioned(
                left: (size - mini) / 2,
                bottom: 0,
                child: face(shown[2]),
              ),
            if (count == 4) ...[
              Positioned(left: 0, bottom: 0, child: face(shown[2])),
              Positioned(right: 0, bottom: 0, child: face(shown[3])),
            ],
          ],
        ),
      },
    );
  }
}

/// A silhouette in the 100-unit box, and where its eyes sit.
class _Body {
  const _Body(this.path, this.eyeY, this.apart, this.scale);

  final String path;
  final double eyeY;
  final double apart;
  final double scale;
}

const _bodies = {
  FaceShape.squircle: _Body(
    'M29 6H71C87 6 94 13 94 29V71C94 87 87 94 71 94H29C13 94 6 87 6 71V29C6 13 13 6 29 6Z',
    46,
    17,
    1.45,
  ),
  FaceShape.diamond: _Body(
    'M41.5 8.5Q50 0 58.5 8.5L91.5 41.5Q100 50 91.5 58.5L58.5 91.5Q50 100 41.5 91.5L8.5 58.5Q0 50 8.5 41.5Z',
    48,
    14.5,
    1.28,
  ),
  FaceShape.cloud: _Body(
    'M24 86C11 86 3 77 4 65 5 55 12 49 20 48 19 34 29 24 42 25 48 14 62 10 73 17 83 23 86 34 84 43 93 46 97 55 96 65 95 77 86 86 75 86Z',
    58,
    15.5,
    1.3,
  ),
  FaceShape.blob: _Body(
    'M50 5C77 5 95 23 95 51 95 77 76 95 50 95S5 78 5 51C5 23 23 5 50 5Z',
    47,
    17,
    1.45,
  ),
};

final _paths = <FaceShape, Path>{
  for (final entry in _bodies.entries) entry.key: _parse(entry.value.path),
};

/// Parses the absolute path commands the bodies use: M, L, H, V, C, S, Q, Z.
Path _parse(String data) {
  final path = Path();
  final tokens = RegExp(
    r'[MLHVCSQZ]|-?\d*\.?\d+',
  ).allMatches(data).map((match) => match.group(0)!).toList();
  var i = 0;
  var command = 'M';
  var x = 0.0, y = 0.0;
  Offset? control;
  double next() => double.parse(tokens[i++]);
  while (i < tokens.length) {
    if (RegExp(r'[A-Z]').hasMatch(tokens[i])) command = tokens[i++];
    switch (command) {
      case 'M':
        x = next();
        y = next();
        path.moveTo(x, y);
        command = 'L';
        control = null;
      case 'L':
        x = next();
        y = next();
        path.lineTo(x, y);
        control = null;
      case 'H':
        x = next();
        path.lineTo(x, y);
        control = null;
      case 'V':
        y = next();
        path.lineTo(x, y);
        control = null;
      case 'C':
        final c1 = Offset(next(), next());
        final c2 = Offset(next(), next());
        x = next();
        y = next();
        path.cubicTo(c1.dx, c1.dy, c2.dx, c2.dy, x, y);
        control = c2;
      case 'S':
        final c1 = control == null
            ? Offset(x, y)
            : Offset(2 * x - control.dx, 2 * y - control.dy);
        final c2 = Offset(next(), next());
        x = next();
        y = next();
        path.cubicTo(c1.dx, c1.dy, c2.dx, c2.dy, x, y);
        control = c2;
      case 'Q':
        final c = Offset(next(), next());
        x = next();
        y = next();
        path.quadraticBezierTo(c.dx, c.dy, x, y);
        control = null;
      case 'Z':
        path.close();
        control = null;
    }
  }
  return path;
}

/// Mix a colour toward white (255) or black (0) by [amount].
Color _mix(int rgb, double toward, double amount) {
  int channel(int shift) =>
      (((rgb >> shift) & 0xff) * (1 - amount) + toward * amount).round();
  return Color.fromARGB(255, channel(16), channel(8), channel(0));
}

/// The felt's nap: short soft streaks, taller than wide, light and dark, laid
/// over the body. Fixed, so every face of a shape wears the same grain.
final List<(Offset, double, double)> _nap = () {
  final random = math.Random(4);
  return [
    for (var i = 0; i < 320; i++)
      (
        Offset(3 + random.nextDouble() * 94, 3 + random.nextDouble() * 94),
        2 + random.nextDouble() * 5,
        (random.nextDouble() - .5) * .3,
      ),
  ];
}();

/// Draws in the face's 94-unit view box (3 3 94 94), scaled to [size].
void _view(Canvas canvas, Size size) {
  canvas.scale(size.width / 94);
  canvas.translate(-3, -3);
}

class _BodyPainter extends CustomPainter {
  _BodyPainter(this.face, {required this.felt});

  final Face face;
  final bool felt;

  @override
  void paint(Canvas canvas, Size size) {
    final path = _paths[face.shape]!;
    final box = path.getBounds();
    canvas.save();
    _view(canvas, size);
    // In object-bounding-box units, as the SVG gradients are.
    final unit = Float64List.fromList([
      box.width, 0, 0, 0, //
      0, box.height, 0, 0, //
      0, 0, 1, 0, //
      box.left, box.top, 0, 1, //
    ]);
    if (felt) {
      // A faint halo of the body's own colour: the frayed felt edge.
      canvas.drawPath(
        path,
        Paint()
          ..color = Color(0xff000000 | face.color).withValues(alpha: .55)
          ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 1.4),
      );
    }
    canvas.drawPath(
      path,
      Paint()
        ..shader = ui.Gradient.linear(
          Offset(0, box.top),
          Offset(0, box.bottom),
          [
            _mix(face.color, 255, .16),
            Color(0xff000000 | face.color),
            _mix(face.color, 0, .16),
          ],
          [0, .55, 1],
        ),
    );
    canvas.drawPath(
      path,
      Paint()
        ..shader = ui.Gradient.radial(
          const Offset(.5, .4),
          .62,
          const [Color(0x00000000), Color(0x33000000)],
          const [.55, 1],
          TileMode.clamp,
          unit,
        ),
    );
    canvas.drawPath(
      path,
      Paint()
        ..shader = ui.Gradient.radial(
          const Offset(.5, .12),
          .62,
          const [Color(0x33ffffff), Color(0x00ffffff)],
          const [0, 1],
          TileMode.clamp,
          unit,
        ),
    );
    if (felt) {
      canvas.save();
      canvas.clipPath(path);
      final stroke = Paint()
        ..strokeWidth = 1.3
        ..strokeCap = StrokeCap.round;
      for (var i = 0; i < _nap.length; i++) {
        final (at, length, tilt) = _nap[i];
        stroke.color =
            (i.isEven ? const Color(0xffffffff) : const Color(0xff000000))
                .withValues(alpha: .05 + (i % 5) * .02);
        canvas.drawLine(at, at + Offset(tilt * length, length), stroke);
      }
      canvas.restore();
    }
    canvas.restore();
  }

  @override
  bool shouldRepaint(_BodyPainter old) =>
      old.face.shape != face.shape ||
      old.face.color != face.color ||
      old.felt != felt;
}

class _EyesPainter extends CustomPainter {
  _EyesPainter(
    this.face, {
    required this.gaze,
    required this.lift,
    required this.open,
    required this.blink,
  });

  final Face face;
  final Offset gaze;
  final double lift;
  final double open;
  final double blink;

  @override
  void paint(Canvas canvas, Size size) {
    final body = _bodies[face.shape]!;
    final (left, right, lean) = _eyes(face.eyes);
    final ink = Paint()
      ..color = face.light ? const Color(0xff2a2238) : const Color(0xfffbefdc);
    canvas.save();
    _view(canvas, size);
    // The eyes travel about a sixth of the body toward where they look.
    canvas.translate(gaze.dx * 12, lift + gaze.dy * 15);
    for (final (side, eye) in [(-1.0, left), (1.0, right)]) {
      canvas.save();
      canvas.translate(50 + side * body.apart, body.eyeY);
      canvas.rotate(-side * lean * math.pi / 180);
      canvas.scale(body.scale * open, body.scale * open * blink);
      canvas.drawPath(eye, ink);
      canvas.restore();
    }
    canvas.restore();
  }

  @override
  bool shouldRepaint(_EyesPainter old) =>
      old.face.eyes != face.eyes ||
      old.face.shape != face.shape ||
      old.face.light != face.light ||
      old.gaze != gaze ||
      old.lift != lift ||
      old.open != open ||
      old.blink != blink;
}

/// Tall pills (curious) and soft rounded squares (calm).
final _pill = Path()
  ..addRRect(
    RRect.fromRectAndRadius(
      const Rect.fromLTWH(-4.6, -8.4, 9.2, 16.8),
      const Radius.circular(4.6),
    ),
  );
final _soft = Path()
  ..addRRect(
    RRect.fromRectAndRadius(
      const Rect.fromLTWH(-5.4, -6.2, 10.8, 12.4),
      const Radius.circular(4.2),
    ),
  );
Path _oval(double rx, double ry) => Path()
  ..addOval(
    Rect.fromCenter(center: Offset.zero, width: 2 * rx, height: 2 * ry),
  );

/// Each style's left and right eye and its lean in degrees.
(Path, Path, double) _eyes(EyeStyle style) => switch (style) {
  EyeStyle.curious => (_pill, _pill, 0),
  EyeStyle.friendly => (_oval(5.6, 5.6), _oval(5.6, 5.6), 0),
  EyeStyle.focused => (_oval(5, 7.4), _oval(5, 7.4), 18),
  EyeStyle.quirky => (_oval(6.2, 7.4), _oval(4.2, 5), 0),
  EyeStyle.calm => (_soft, _soft, 0),
  EyeStyle.chill => (_oval(5.4, 7), _oval(5.4, 7), -18),
};
