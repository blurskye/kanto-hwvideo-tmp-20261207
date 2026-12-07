import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';

import 'color_tokens.dart';
import 'phone_motion.dart';

/// How long a banner stays before it leaves by itself.
const phoneBannerDuration = Duration(seconds: 4);

/// The banner card, for tests and screen checks.
const phoneBannerKey = ValueKey<String>('phone-banner');

/// Shows [message] in the phone's one notice: a banner that slides down from
/// the top above every page, sheet and dialog, like a phone notification. It
/// leaves after [phoneBannerDuration] (paused while a finger is on it) or when
/// swiped up or sideways. A new message replaces the one showing.
///
/// Only for the result of something the user did. Background problems stay
/// quiet, and a field's own validation stays under the field.
void showPhoneBanner(BuildContext context, String message) {
  final overlay = Overlay.of(context, rootOverlay: true);
  final theme = Theme.of(context);
  final host = _hosts[overlay] ??= _PhoneBannerHost(overlay);
  host.show(
    _PhoneBannerNotice(
      message: message,
      colors: KantoColors.of(context),
      dark: theme.brightness == Brightness.dark,
      inDuration: phoneMotionDuration(context, 240),
      outDuration: phoneMotionDuration(context, 180),
    ),
  );
}

/// Takes the banner away, as when the user starts the action again, so an old
/// failure doesn't sit over a retry.
void hidePhoneBanner(BuildContext context) {
  final overlay = Overlay.maybeOf(context, rootOverlay: true);
  if (overlay != null) _hosts[overlay]?.hide();
}

final _hosts = Expando<_PhoneBannerHost>();

class _PhoneBannerNotice {
  const _PhoneBannerNotice({
    required this.message,
    required this.colors,
    required this.dark,
    required this.inDuration,
    required this.outDuration,
  });

  final String message;
  final KantoColors colors;
  final bool dark;
  final Duration inDuration;
  final Duration outDuration;
}

/// Owns the one banner entry of a root overlay.
class _PhoneBannerHost extends ChangeNotifier {
  _PhoneBannerHost(this._overlay);

  final OverlayState _overlay;
  OverlayEntry? _entry;
  late _PhoneBannerNotice notice;
  bool hiding = false;

  void show(_PhoneBannerNotice next) {
    notice = next;
    hiding = false;
    if (_entry != null) {
      notifyListeners();
      return;
    }
    final entry = OverlayEntry(
      builder: (_) => _PhoneBanner(host: this, onGone: _remove),
    );
    _entry = entry;
    _overlay.insert(entry);
  }

  void hide() {
    if (_entry == null) return;
    hiding = true;
    notifyListeners();
  }

  void _remove() {
    final entry = _entry;
    _entry = null;
    entry?.remove();
    entry?.dispose();
  }
}

class _PhoneBanner extends StatefulWidget {
  const _PhoneBanner({required this.host, required this.onGone});

  final _PhoneBannerHost host;
  final VoidCallback onGone;

  @override
  State<_PhoneBanner> createState() => _PhoneBannerState();
}

class _PhoneBannerState extends State<_PhoneBanner>
    with TickerProviderStateMixin {
  late _PhoneBannerNotice _notice = widget.host.notice;
  late final _appear = AnimationController(
    vsync: this,
    duration: _notice.inDuration,
    reverseDuration: _notice.outDuration,
  );
  late final _progress = CurvedAnimation(
    parent: _appear,
    curve: phoneEaseOut,
    reverseCurve: phoneEaseIn.flipped,
  );
  late final _settle = AnimationController(vsync: this);
  Animation<Offset>? _settleOffset;
  final _clock = Stopwatch();
  final _cardKey = GlobalKey();
  Timer? _timer;
  Offset _drag = Offset.zero;
  bool _held = false;
  bool _leaving = false;

  @override
  void initState() {
    super.initState();
    widget.host.addListener(_replaced);
    _settle.addListener(() {
      final offset = _settleOffset;
      if (offset != null) setState(() => _drag = offset.value);
    });
    _appear.forward();
    _startClock();
  }

  /// A new message reuses this card: new text, a fresh timer, back in place.
  void _replaced() {
    if (widget.host.hiding) {
      _leave();
      return;
    }
    setState(() => _notice = widget.host.notice);
    _appear
      ..duration = _notice.inDuration
      ..reverseDuration = _notice.outDuration;
    _leaving = false;
    _settle.stop();
    _settleOffset = null;
    _drag = Offset.zero;
    _appear.forward();
    _startClock();
  }

  void _startClock() {
    _clock
      ..reset()
      ..start();
    if (!_held) _schedule();
  }

  void _schedule() {
    _timer?.cancel();
    final left = phoneBannerDuration - _clock.elapsed;
    _timer = Timer(left.isNegative ? Duration.zero : left, _leave);
  }

  void _hold() {
    if (_leaving) return;
    _held = true;
    _timer?.cancel();
    _clock.stop();
  }

  void _release() {
    if (!_held) return;
    _held = false;
    if (_leaving) return;
    _clock.start();
    _schedule();
  }

  Future<void> _leave() async {
    if (_leaving) return;
    _leaving = true;
    _timer?.cancel();
    await _appear.reverse().orCancel.then((_) => true, onError: (_) => false);
    if (mounted && _leaving && _appear.isDismissed) widget.onGone();
  }

  void _dragUpdate(DragUpdateDetails details) {
    if (_leaving) return;
    _settle.stop();
    _settleOffset = null;
    final next = _drag + details.delta;
    // It follows the finger up and sideways; down it only gives a little.
    setState(
      () => _drag = Offset(next.dx, next.dy > 0 ? next.dy * .25 : next.dy),
    );
  }

  void _dragEnd(DragEndDetails details) {
    if (_leaving) {
      _release();
      return;
    }
    final size = _cardKey.currentContext?.size ?? Size.zero;
    final velocity = details.velocity.pixelsPerSecond;
    final sideways = _drag.dx.abs() > -_drag.dy;
    final flung = sideways
        ? _drag.dx.abs() > size.width * .35 ||
              (velocity.dx.abs() > 700 && velocity.dx.sign == _drag.dx.sign)
        : -_drag.dy > size.height * .5 || velocity.dy < -700;
    _held = false;
    if (!flung) {
      _settleTo(Offset.zero, _notice.inDuration, phoneEaseOut);
      _clock.start();
      _schedule();
      return;
    }
    _leaving = true;
    _timer?.cancel();
    final width = MediaQuery.sizeOf(context).width;
    final top = MediaQuery.paddingOf(context).top + 8;
    final away = sideways
        ? Offset(_drag.dx.sign * width, _drag.dy)
        : Offset(_drag.dx, -(size.height + top + 16));
    _settleTo(away, _notice.outDuration, phoneEaseIn).then((_) {
      if (mounted && _leaving) widget.onGone();
    });
  }

  Future<void> _settleTo(Offset target, Duration duration, Curve curve) {
    _settleOffset = Tween(
      begin: _drag,
      end: target,
    ).animate(CurvedAnimation(parent: _settle, curve: curve));
    _settle.duration = duration;
    return _settle
        .forward(from: 0)
        .orCancel
        .then((_) => true, onError: (_) => false);
  }

  @override
  void dispose() {
    widget.host.removeListener(_replaced);
    _timer?.cancel();
    _progress.dispose();
    _appear.dispose();
    _settle.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final colors = _notice.colors;
    final card = DecoratedBox(
      key: _cardKey,
      decoration: BoxDecoration(
        color: colors.raised,
        border: Border.all(color: colors.border),
        borderRadius: BorderRadius.circular(14),
        boxShadow: [
          BoxShadow(
            color: Colors.black.withValues(alpha: _notice.dark ? .18 : .08),
            offset: const Offset(0, 4),
            blurRadius: 16,
          ),
        ],
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
        child: Semantics(
          liveRegion: true,
          container: true,
          child: Text(
            _notice.message,
            maxLines: 3,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(
              color: colors.textPrimary,
              fontFamily: 'Phone Sans',
              fontSize: 13,
              height: 1.4,
              fontWeight: FontWeight.w400,
              letterSpacing: 0,
              decoration: TextDecoration.none,
            ),
          ),
        ),
      ),
    );
    return Positioned(
      top: MediaQuery.paddingOf(context).top + 8,
      left: 16,
      right: 16,
      child: Align(
        alignment: Alignment.topCenter,
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 420),
          child: AnimatedBuilder(
            animation: _progress,
            child: GestureDetector(
              key: phoneBannerKey,
              behavior: HitTestBehavior.opaque,
              onPanDown: (_) => _hold(),
              onPanCancel: _release,
              onPanUpdate: _dragUpdate,
              onPanEnd: _dragEnd,
              // Full width like a phone notification, not a pill.
              child: SizedBox(width: double.infinity, child: card),
            ),
            builder: (context, child) {
              final progress = _progress.value;
              final width = MediaQuery.sizeOf(context).width;
              final away = width == 0
                  ? 0.0
                  : math.min(1.0, _drag.dx.abs() / (width * .6));
              return IgnorePointer(
                ignoring: _leaving,
                child: Transform.translate(
                  offset: _drag,
                  child: FractionalTranslation(
                    translation: Offset(0, progress - 1),
                    child: Opacity(
                      opacity: (progress * (1 - away)).clamp(0.0, 1.0),
                      child: child,
                    ),
                  ),
                ),
              );
            },
          ),
        ),
      ),
    );
  }
}
