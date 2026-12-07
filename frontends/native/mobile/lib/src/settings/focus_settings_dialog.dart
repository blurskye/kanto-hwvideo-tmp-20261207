import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../phone_motion.dart';
import 'phone_settings_shell.dart';
import 'phone_preferences.dart';

// The web settings surface sits above the app canvas in the dark theme.
Color focusSettingsBackground(BuildContext context) {
  final dark = Theme.of(context).brightness == Brightness.dark;
  final value = PhonePreferencesScope.maybeOf(context)?.value;
  final palette = dark ? value?.themeDark : value?.themeLight;
  return dark && (palette ?? 0) == 0
      ? const Color(0xff181818)
      : KantoColors.of(context).canvas;
}

/// The web's overlay fade and dialog scale, including the exit timeline.
Future<T?> showFocusSettingsDialog<T>(
  BuildContext context, {
  required WidgetBuilder builder,
  bool bottom = false,
}) => showGeneralDialog<T>(
  context: context,
  barrierDismissible: false,
  barrierLabel: 'Close',
  barrierColor: const Color(0x99000000),
  transitionDuration: Duration(
    milliseconds: phoneReducedMotion(context) ? 0 : 180,
  ),
  pageBuilder: (context, animation, secondaryAnimation) => Align(
    alignment: bottom ? Alignment.bottomCenter : Alignment.center,
    child: builder(context),
  ),
  transitionBuilder: (context, animation, secondaryAnimation, child) {
    final curved = CurvedAnimation(
      parent: animation,
      curve: phoneSettingsEase,
      reverseCurve: const Cubic(.4, 0, 1, 1),
    );
    return FadeTransition(
      opacity: curved,
      child: ScaleTransition(
        scale: Tween<double>(begin: .96, end: 1).animate(curved),
        alignment: bottom ? Alignment.bottomCenter : Alignment.center,
        child: child,
      ),
    );
  },
);
