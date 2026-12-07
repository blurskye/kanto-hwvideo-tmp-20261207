import 'package:flutter/material.dart';

import 'color_tokens.dart';

import 'rust/api.dart' as api;
import 'settings/phone_preferences.dart';

/// The same effective motion preference used by the web's AppearanceStyle.
bool phoneReducedMotion(BuildContext context) =>
    switch (PhonePreferencesScope.maybeOf(context)?.value?.motion) {
      api.PhoneMotion.reduced => true,
      api.PhoneMotion.full => false,
      _ => MediaQuery.disableAnimationsOf(context),
    };

Duration phoneMotionDuration(BuildContext context, int milliseconds) =>
    phoneReducedMotion(context)
    ? Duration.zero
    : Duration(milliseconds: milliseconds);

const phoneEaseOut = Cubic(.22, 1, .36, 1);

/// The mock's phone sheet slide (`phone-sheet-in`, 280 ms in, 200 ms out).
const phoneSheetEase = Cubic(.333333, 1, .666667, 1);
const phoneEaseIn = Cubic(.4, 0, 1, 1);
const phoneDrawerEase = Cubic(.333333, 1, .666667, 1);

/// Web dialogs fade over 180ms and rise/scale over 220ms; exit takes 150ms.
Future<T?> showPhoneDialog<T>({
  required BuildContext context,
  required WidgetBuilder builder,
}) {
  final navigator = Navigator.of(context, rootNavigator: true);
  final themes = InheritedTheme.capture(from: context, to: navigator.context);
  return navigator.push<T>(
    _PhoneDialogRoute<T>(
      duration: phoneMotionDuration(context, 220),
      reverseDuration: phoneMotionDuration(context, 150),
      barrierLabel: MaterialLocalizations.of(context).modalBarrierDismissLabel,
      pageBuilder: (context, _, _) =>
          themes.wrap(SafeArea(child: Builder(builder: builder))),
    ),
  );
}

class _PhoneDialogRoute<T> extends RawDialogRoute<T> {
  _PhoneDialogRoute({
    required Duration duration,
    required this.reverseDuration,
    required super.barrierLabel,
    required super.pageBuilder,
  }) : super(
         barrierDismissible: true,
         barrierColor: const Color(0x99000000),
         transitionDuration: duration,
         transitionBuilder: (_, animation, _, child) =>
             _PhoneDialogTransition(animation: animation, child: child),
       );

  final Duration reverseDuration;
  @override
  Duration get reverseTransitionDuration => reverseDuration;
}

class _PhoneDialogTransition extends StatefulWidget {
  const _PhoneDialogTransition({required this.animation, required this.child});

  final Animation<double> animation;
  final Widget child;

  @override
  State<_PhoneDialogTransition> createState() => _PhoneDialogTransitionState();
}

class _PhoneDialogTransitionState extends State<_PhoneDialogTransition> {
  late final _progress = CurvedAnimation(
    parent: widget.animation,
    curve: phoneEaseOut,
    reverseCurve: phoneEaseIn.flipped,
  );
  late final _opacity = CurvedAnimation(
    parent: widget.animation,
    curve: const Interval(0, 180 / 220, curve: phoneEaseOut),
    reverseCurve: phoneEaseIn.flipped,
  );

  @override
  void dispose() {
    _progress.dispose();
    _opacity.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final progress = _progress.value;
    return Opacity(
      opacity: _opacity.value,
      child: Transform.translate(
        offset: Offset(0, 4 * (1 - progress)),
        child: Transform.scale(
          scale: .98 + .02 * progress,
          child: widget.child,
        ),
      ),
    );
  }
}

/// Disposes [notifiers] when this leaves the tree. A sheet's future completes
/// when it starts closing, while its fields still build through the closing
/// animation, so controllers made for a sheet are disposed here, not after the
/// await.
class DisposeWhenGone extends StatefulWidget {
  const DisposeWhenGone({
    super.key,
    required this.notifiers,
    required this.child,
  });

  final List<ChangeNotifier> notifiers;
  final Widget child;

  @override
  State<DisposeWhenGone> createState() => _DisposeWhenGoneState();
}

class _DisposeWhenGoneState extends State<DisposeWhenGone> {
  @override
  void dispose() {
    for (final notifier in widget.notifiers) {
      notifier.dispose();
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.child;
}

/// A bottom picker uses the web's slide curve, not Material's sheet curve.
Future<T?> showPhoneSheet<T>({
  required BuildContext context,
  required WidgetBuilder builder,
  int milliseconds = 280,
  int reverseMilliseconds = 200,
  Curve curve = phoneSheetEase,
  Color? backgroundColor,
  Color barrierColor = const Color(0x4D000000),
}) {
  final navigator = Navigator.of(context);
  final themes = InheritedTheme.capture(from: context, to: navigator.context);
  return navigator.push<T>(
    _PhoneSheetRoute<T>(
      duration: phoneMotionDuration(context, milliseconds),
      reverseDuration: phoneMotionDuration(context, reverseMilliseconds),
      barrierLabel: MaterialLocalizations.of(context).modalBarrierDismissLabel,
      barrierColor: barrierColor,
      pageBuilder: (context, animation, _) => themes.wrap(
        Align(
          alignment: Alignment.bottomCenter,
          child: Padding(
            padding: EdgeInsets.only(
              bottom: MediaQuery.viewInsetsOf(context).bottom,
            ),
            child: _PhoneSlide(
              animation: animation,
              curve: curve,
              from: const Offset(0, 1),
              child: Material(
                color: backgroundColor ?? KantoColors.of(context).content,
                borderRadius: const BorderRadius.vertical(
                  top: Radius.circular(23.4),
                ),
                clipBehavior: Clip.antiAlias,
                child: MediaQuery.removeViewInsets(
                  context: context,
                  removeBottom: true,
                  child: Builder(builder: builder),
                ),
              ),
            ),
          ),
        ),
      ),
      transitionBuilder: (context, animation, _, child) => child,
    ),
  );
}

class _PhoneSheetRoute<T> extends RawDialogRoute<T> {
  _PhoneSheetRoute({
    required Duration duration,
    required this.reverseDuration,
    required super.barrierLabel,
    required super.barrierColor,
    required super.pageBuilder,
    required super.transitionBuilder,
  }) : super(barrierDismissible: true, transitionDuration: duration);

  final Duration reverseDuration;
  @override
  Duration get reverseTransitionDuration => reverseDuration;
}

/// Height disclosures retain their content through the closing animation.
class PhoneCollapse extends StatefulWidget {
  const PhoneCollapse({super.key, required this.open, required this.child});
  final bool open;
  final Widget child;

  @override
  State<PhoneCollapse> createState() => _PhoneCollapseState();
}

class _PhoneCollapseState extends State<PhoneCollapse>
    with SingleTickerProviderStateMixin {
  late final _animation = AnimationController(
    vsync: this,
    value: widget.open ? 1 : 0,
  );

  bool _reduced = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final reduced = phoneReducedMotion(context);
    if (reduced && !_reduced) _animation.value = widget.open ? 1 : 0;
    _reduced = reduced;
  }

  @override
  void didUpdateWidget(PhoneCollapse oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.open == widget.open) return;
    final target = widget.open ? 1.0 : 0.0;
    if (_reduced) {
      _animation.value = target;
    } else {
      _animation.animateTo(
        target,
        duration: const Duration(milliseconds: 180),
        curve: widget.open ? phoneEaseOut : phoneEaseIn,
      );
    }
  }

  @override
  void dispose() {
    _animation.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: _animation,
    child: widget.child,
    builder: (context, child) {
      final progress = _animation.value;
      if (!widget.open && progress == 0) return const SizedBox.shrink();
      return ExcludeFocus(
        excluding: !widget.open,
        child: IgnorePointer(
          ignoring: !widget.open,
          child: ExcludeSemantics(
            excluding: !widget.open,
            child: ClipRect(
              child: Align(
                alignment: Alignment.topCenter,
                heightFactor: progress,
                child: Opacity(
                  opacity: (progress * 180 / 150).clamp(0, 1),
                  child: child,
                ),
              ),
            ),
          ),
        ),
      );
    },
  );
}

/// The transcript's rise/drop entrance.
class PhoneAppear extends StatelessWidget {
  const PhoneAppear({
    super.key,
    required this.child,
    this.milliseconds = 220,
    this.animate = true,
    this.offset = const Offset(0, 6),
  });
  final Widget child;
  final int milliseconds;
  final bool animate;
  final Offset offset;

  @override
  Widget build(BuildContext context) => TweenAnimationBuilder<double>(
    tween: Tween(
      begin: !animate || phoneReducedMotion(context) ? 1 : 0,
      end: 1,
    ),
    duration: phoneMotionDuration(context, milliseconds),
    curve: phoneEaseOut,
    child: child,
    builder: (context, value, child) => Opacity(
      opacity: value,
      child: Transform.translate(offset: offset * (1 - value), child: child),
    ),
  );
}

/// Phone panels slide from the right without Material's zoom or fade.
Route<void> phonePanelRoute(
  BuildContext context, {
  required WidgetBuilder builder,
  int milliseconds = 150,
  Curve curve = phoneEaseOut,
}) => PageRouteBuilder<void>(
  transitionDuration: phoneMotionDuration(context, milliseconds),
  reverseTransitionDuration: phoneMotionDuration(context, milliseconds),
  pageBuilder: (context, animation, secondaryAnimation) => builder(context),
  transitionsBuilder: (_, animation, _, child) => _PhoneSlide(
    animation: animation,
    curve: curve,
    from: const Offset(1, 0),
    child: child,
  ),
);

class _PhoneSlide extends StatefulWidget {
  const _PhoneSlide({
    required this.animation,
    required this.curve,
    required this.from,
    required this.child,
  });

  final Animation<double> animation;
  final Curve curve;
  final Offset from;
  final Widget child;

  @override
  State<_PhoneSlide> createState() => _PhoneSlideState();
}

class _PhoneSlideState extends State<_PhoneSlide> {
  late final _curve = CurvedAnimation(
    parent: widget.animation,
    curve: widget.curve,
    reverseCurve: widget.curve.flipped,
  );
  late final _position = Tween<Offset>(
    begin: widget.from,
    end: Offset.zero,
  ).animate(_curve);

  @override
  void dispose() {
    _curve.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) =>
      SlideTransition(position: _position, child: widget.child);
}
