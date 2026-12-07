import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../phone_motion.dart';
import '../settings/phone_preferences.dart';

import '../color_tokens.dart';

/// The phone's navigation shell (`components/mobile/shell`). The layer behind the
/// chat page is the sidebar colour, solid throughout. Opening the drawer moves the
/// chat card right by the drawer's width, scales it to 95% and rounds its corners
/// to 32px, all in step with the drawer's progress. The drawer slides in from the
/// left, grows from 95% to full size and comes up to full brightness.
///
/// The progress follows the finger while the drawer is dragged, then settles to
/// open or closed over 150ms on the web's curve.
class DrawerShell extends StatefulWidget {
  const DrawerShell({
    super.key,
    required this.open,
    required this.onClose,
    required this.onSettled,
    required this.drawer,
    required this.card,
    this.fullWidth = false,
    this.onBack,
  });

  final bool open;
  final VoidCallback onClose;
  final bool fullWidth;

  /// Returns true if Back removed a drawer page instead of closing the drawer.
  final bool Function()? onBack;

  /// Reports the open state a drag settled on, so the owner can keep it.
  final ValueChanged<bool> onSettled;

  final Widget drawer;

  /// Builds the card for the drawer's progress: 0 closed, 1 open.
  final Widget Function(double progress) card;

  @override
  State<DrawerShell> createState() => _DrawerShellState();
}

class _DrawerShellState extends State<DrawerShell>
    with SingleTickerProviderStateMixin {
  static const _curve = Cubic(0.333333, 1, 0.666667, 1);
  static const _settle = Duration(milliseconds: 150);

  /// The linear drawer progress: 0 closed, 1 open. Drags set it directly; the
  /// settle animates it over the curve.
  late final AnimationController _controller = AnimationController(
    vsync: this,
    duration: _settle,
    value: widget.open ? 1 : 0,
  );

  bool _dragging = false;

  @override
  void didUpdateWidget(DrawerShell oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.open != oldWidget.open && !_dragging) {
      _animateTo(widget.open);
    }
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  void _animateTo(bool open) {
    _controller.animateTo(
      open ? 1 : 0,
      duration: _settleDuration,
      curve: _curve,
    );
  }

  /// Zero when the phone's reduced motion setting asks for it, or when it
  /// follows the system and the system does.
  Duration get _settleDuration {
    return phoneReducedMotion(context) ? Duration.zero : _settle;
  }

  /// Leave a narrow edge of the chat visible beside navigation.
  static double _drawerWidth(BuildContext context) {
    final scale =
        (PhonePreferencesScope.maybeOf(context)?.value?.scale ?? 100) / 100;
    return math.min(
      math.max(0.0, MediaQuery.sizeOf(context).width - 24 / scale),
      400 / scale,
    );
  }

  void _dragStart(DragStartDetails details) {
    _dragging = true;
    _controller.stop();
  }

  void _dragUpdate(DragUpdateDetails details, double width) {
    _controller.value = (_controller.value + details.delta.dx / width).clamp(
      0.0,
      1.0,
    );
  }

  void _dragEnd(DragEndDetails details) {
    _dragging = false;
    // A fast fling decides by its direction; a slow release decides by halfway.
    final velocity = details.primaryVelocity ?? 0;
    final open = velocity.abs() > 450 ? velocity > 0 : _controller.value >= 0.5;
    _animateTo(open);
    if (open != widget.open) widget.onSettled(open);
  }

  /// Multiplies the colours by [value], which dims or lifts the drawer.
  static ColorFilter _brightness(double value) => ColorFilter.matrix(<double>[
    value, 0, 0, 0, 0, //
    0, value, 0, 0, 0, //
    0, 0, value, 0, 0, //
    0, 0, 0, 1, 0, //
  ]);

  @override
  Widget build(BuildContext context) => PopScope(
    canPop: !widget.open,
    onPopInvokedWithResult: (didPop, _) {
      if (!didPop && widget.open && widget.onBack?.call() != true) {
        widget.onClose();
      }
    },
    child: TweenAnimationBuilder<double>(
      tween: Tween(end: widget.fullWidth ? 1.0 : 0.0),
      duration: phoneReducedMotion(context) ? Duration.zero : _settle,
      curve: _curve,
      builder: (context, full, _) {
        final partial = _drawerWidth(context);
        final width =
            partial + (MediaQuery.sizeOf(context).width - partial) * full;
        return _buildAtWidth(context, width);
      },
    ),
  );

  Widget _buildAtWidth(BuildContext context, double width) {
    final colors = KantoColors.of(context);
    return GestureDetector(
      behavior: HitTestBehavior.translucent,
      onHorizontalDragStart: _dragStart,
      onHorizontalDragUpdate: (details) => _dragUpdate(details, width),
      onHorizontalDragEnd: _dragEnd,
      child: ListenableBuilder(
        listenable: _controller,
        builder: (context, _) {
          final p = _controller.value;
          return Stack(
            children: [
              // The layer behind the page: the sidebar colour, never animated.
              Positioned.fill(
                child: ColoredBox(color: colors.navigationCanvas),
              ),
              Positioned(
                left: 0,
                top: 0,
                bottom: 0,
                width: width,
                child: Transform.translate(
                  offset: Offset((p - 1) * width, 0),
                  child: Transform.scale(
                    scale: 0.95 + 0.05 * p,
                    alignment: Alignment.centerRight,
                    child: ColorFiltered(
                      colorFilter: _brightness(0.75 + 0.25 * p),
                      child: Material(
                        color: colors.navigationCanvas,
                        // A closed drawer takes no focus, taps or semantics, so its
                        // search field cannot keep the keyboard open.
                        child: ExcludeFocus(
                          excluding: !widget.open,
                          child: ExcludeSemantics(
                            excluding: !widget.open,
                            child: IgnorePointer(
                              ignoring: !widget.open,
                              // A closed drawer's faces and spinners stop.
                              child: TickerMode(
                                enabled: p > 0,
                                child: SafeArea(
                                  bottom: false,
                                  child: widget.drawer,
                                ),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
              Transform.translate(
                offset: Offset(width * p, 0),
                child: Transform.scale(
                  scale: 1 - 0.05 * p,
                  alignment: Alignment.centerLeft,
                  child: ClipRRect(
                    borderRadius: BorderRadius.circular(32 * p),
                    // While the drawer is open the card is behind it: keyboard
                    // focus and semantics stay in the drawer.
                    child: ExcludeFocus(
                      excluding: widget.open,
                      child: ExcludeSemantics(
                        excluding: widget.open,
                        child: widget.card(p),
                      ),
                    ),
                  ),
                ),
              ),
              if (p > 0)
                Positioned.fill(
                  child: Transform.translate(
                    offset: Offset(width * p, 0),
                    child: GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onTap: widget.onClose,
                    ),
                  ),
                ),
            ],
          );
        },
      ),
    );
  }
}
