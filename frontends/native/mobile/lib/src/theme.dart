import 'package:flutter/material.dart';

import 'color_tokens.dart';

/// The phone theme, built from the web tokens: neutral surfaces, monochrome
/// primary actions, and no ripples, tints or blue focus rings.
ThemeData kantoTheme(
  Brightness brightness, {
  KantoColors? appearance,
  bool compact = false,
}) {
  final colors =
      appearance ??
      (brightness == Brightness.dark ? KantoColors.dark : KantoColors.light);
  final radius = BorderRadius.circular(6);
  return ThemeData(
    useMaterial3: true,
    visualDensity: compact ? VisualDensity.compact : VisualDensity.standard,
    fontFamily: 'Phone Sans',
    brightness: brightness,
    colorScheme: _scheme(brightness, colors),
    scaffoldBackgroundColor: colors.canvas,
    dividerColor: colors.border,
    highlightColor: colors.hover,
    splashFactory: NoSplash.splashFactory,
    textTheme: _textTheme(colors),
    appBarTheme: AppBarTheme(
      backgroundColor: colors.canvas,
      foregroundColor: colors.textPrimary,
      elevation: 0,
      scrolledUnderElevation: 0,
      surfaceTintColor: Colors.transparent,
      shape: Border(bottom: BorderSide(color: colors.border)),
      centerTitle: false,
    ),
    iconButtonTheme: IconButtonThemeData(
      style: IconButton.styleFrom(
        minimumSize: const Size(44, 44),
        tapTargetSize: MaterialTapTargetSize.padded,
      ),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(
        minimumSize: const Size(44, 44),
        shape: RoundedRectangleBorder(borderRadius: radius),
        textStyle: const TextStyle(
          fontFamily: 'Phone Sans',
          fontWeight: FontWeight.w600,
        ),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        minimumSize: const Size(44, 44),
        foregroundColor: colors.textPrimary,
        side: BorderSide(color: colors.border),
        shape: RoundedRectangleBorder(borderRadius: radius),
      ),
    ),
    inputDecorationTheme: InputDecorationTheme(
      filled: true,
      fillColor: colors.input,
      isDense: true,
      contentPadding: const EdgeInsets.symmetric(horizontal: 10, vertical: 10),
      hintStyle: TextStyle(color: colors.textMuted),
      border: OutlineInputBorder(
        borderRadius: radius,
        borderSide: BorderSide(color: colors.border),
      ),
      enabledBorder: OutlineInputBorder(
        borderRadius: radius,
        borderSide: BorderSide(color: colors.border),
      ),
      focusedBorder: OutlineInputBorder(
        borderRadius: radius,
        borderSide: BorderSide(color: colors.textSecondary),
      ),
    ),
    floatingActionButtonTheme: FloatingActionButtonThemeData(
      backgroundColor: colors.textPrimary,
      foregroundColor: colors.textInverse,
      elevation: 0,
      focusElevation: 0,
      hoverElevation: 0,
      highlightElevation: 0,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
    ),
  );
}

/// Every role a phone widget can show comes from the tokens. The roles left
/// unset keep Material's defaults for the brightness and are not drawn here.
ColorScheme _scheme(Brightness brightness, KantoColors colors) {
  final base = brightness == Brightness.dark
      ? ColorScheme.dark()
      : ColorScheme.light();
  return base.copyWith(
    primary: colors.textPrimary,
    onPrimary: colors.textInverse,
    primaryContainer: colors.selected,
    onPrimaryContainer: colors.textPrimary,
    secondary: colors.textSecondary,
    onSecondary: colors.canvas,
    secondaryContainer: colors.selected,
    onSecondaryContainer: colors.textPrimary,
    tertiary: colors.textMuted,
    onTertiary: colors.canvas,
    error: colors.danger,
    onError: colors.canvas,
    surface: colors.canvas,
    onSurface: colors.textPrimary,
    onSurfaceVariant: colors.textSecondary,
    surfaceContainerLowest: colors.canvas,
    surfaceContainerLow: colors.sidebar,
    surfaceContainer: colors.panel,
    surfaceContainerHigh: colors.raised,
    surfaceContainerHighest: colors.selected,
    outline: colors.border,
    outlineVariant: colors.border,
    surfaceTint: Colors.transparent,
    inverseSurface: colors.textPrimary,
    onInverseSurface: colors.canvas,
    inversePrimary: colors.textSecondary,
  );
}

/// Phone sizes from the web's phone layout: 16px chat text, 14px lists and
/// buttons, 13px tool lines and notes. Every style is Inter (Phone Sans), like
/// the web; the app bar title is titleLarge, so it shares that family too.
TextTheme _textTheme(KantoColors colors) {
  return const TextTheme(
    titleLarge: TextStyle(fontSize: 13, fontWeight: FontWeight.w600),
    bodyLarge: TextStyle(fontSize: 16, height: 1.6),
    bodyMedium: TextStyle(fontSize: 14, height: 1.5),
    bodySmall: TextStyle(fontSize: 13, height: 1.55),
    labelLarge: TextStyle(fontSize: 14, fontWeight: FontWeight.w400),
  ).apply(
    fontFamily: 'Phone Sans',
    bodyColor: colors.textPrimary,
    displayColor: colors.textPrimary,
  );
}
