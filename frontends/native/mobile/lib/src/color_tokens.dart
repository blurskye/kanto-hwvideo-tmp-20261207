import 'package:flutter/material.dart';

import 'settings/phone_preferences.dart';
import 'settings/appearance_colors.dart';

/// The web app's `--kanto-*` color tokens, from `features/appearance/dark.css`
/// and `light.css` in the shared graphical frontend. `test/color_tokens_test.dart`
/// reads those files and fails when a value here differs.
class KantoColors {
  const KantoColors({
    required this.canvas,
    required this.sidebar,
    required this.panel,
    required this.content,
    required this.raised,
    required this.input,
    required this.selected,
    required this.hover,
    required this.border,
    required this.textPrimary,
    required this.textSecondary,
    required this.textMuted,
    required this.textInverse,
    required this.link,
    required this.danger,
    required this.warning,
    required this.success,
    required this.diffAdd,
    required this.diffRemove,
    required this.diffAddText,
    required this.diffRemoveText,
    required this.switchTrack,
  });

  static const dark = KantoColors(
    canvas: Color(0xFF0F0F0F),
    sidebar: Color(0xFF0F0F0F),
    panel: Color(0xFF1D1D1D),
    content: Color(0xFF232323),
    raised: Color(0xFF292929),
    input: Color(0xFF1D1D1D),
    selected: Color(0xFF303030),
    hover: Color(0xFF292929),
    border: Color(0xFF383838),
    textPrimary: Color(0xFFF8F8F8),
    textSecondary: Color(0xFFB4B4B4),
    textMuted: Color(0xFF989898),
    textInverse: Color(0xFF202020),
    link: Color(0xFF70A7F7),
    danger: Color(0xFFFF9DA6),
    warning: Color(0xFFE6BD79),
    success: Color(0xFF78C995),
    diffAdd: Color(0xFF173B27),
    diffRemove: Color(0xFF4A211F),
    diffAddText: Color(0xFF78C995),
    diffRemoveText: Color(0xFFFF9DA6),
    switchTrack: Color(0xFF707070),
  );

  static const light = KantoColors(
    canvas: Color(0xFFF7F7F5),
    sidebar: Color(0xFFEFEFEC),
    panel: Color(0xFFF2F2EF),
    content: Color(0xFFFFFFFF),
    raised: Color(0xFFE9E9E5),
    input: Color(0xFFF3F3F0),
    selected: Color(0xFFE4E4DF),
    hover: Color(0xFFE8E8E4),
    border: Color(0xFFD8D8D3),
    textPrimary: Color(0xFF20201E),
    textSecondary: Color(0xFF5F5F5A),
    textMuted: Color(0xFF646460),
    textInverse: Color(0xFFF7F7F5),
    link: Color(0xFF1769C8),
    danger: Color(0xFFA9323B),
    warning: Color(0xFF855F15),
    success: Color(0xFF246F40),
    diffAdd: Color(0xFFDFF3E6),
    diffRemove: Color(0xFFF8DFDD),
    diffAddText: Color(0xFF246F40),
    diffRemoveText: Color(0xFFA9323B),
    switchTrack: Color(0xFF85857F),
  );

  /// The tokens for the brightness the app is showing.
  static KantoColors of(BuildContext context) {
    final isDark = Theme.of(context).brightness == Brightness.dark;
    final preferences = PhonePreferencesScope.maybeOf(context)?.value;
    return forAppearance(
      isDark,
      palette: isDark ? preferences?.themeDark : preferences?.themeLight,
    );
  }

  static KantoColors forAppearance(bool isDark, {int? palette}) {
    final base = isDark ? dark : light;
    if ((palette ?? 0) == 0) return base;
    Color surface(Color original, double darkL, double lightL) =>
        (palette ?? 0) == 0
        ? original
        : paletteSurface(palette!, isDark ? darkL : lightL);
    return KantoColors(
      canvas: surface(base.canvas, .215, .975),
      sidebar: surface(base.sidebar, .185, .95),
      panel: surface(base.panel, .23, .96),
      content: surface(base.content, .25, .995),
      raised: surface(base.raised, .275, .935),
      input: surface(base.input, .23, .995),
      selected: surface(base.selected, .31, .905),
      hover: surface(base.hover, .275, .935),
      border: surface(base.border, .345, .87),
      textPrimary: base.textPrimary,
      textSecondary: base.textSecondary,
      textMuted: base.textMuted,
      textInverse: base.textInverse,
      link: (palette ?? 0) == 0 ? base.link : paletteAccent(palette, isDark),
      danger: base.danger,
      success: base.success,
      warning: base.warning,
      diffAdd: base.diffAdd,
      diffRemove: base.diffRemove,
      diffAddText: base.diffAddText,
      diffRemoveText: base.diffRemoveText,
      switchTrack: base.switchTrack,
    );
  }

  Color get chatCanvas => canvas;

  /// `--accent`: filled controls and counts, and the link colour of a theme
  /// palette.
  Color get accent => link == dark.link ? const Color(0xff2f80ed) : link;
  // The phone shell overrides these tokens without changing Settings.
  Color get navigationCanvas =>
      sidebar == dark.sidebar ? const Color(0xff141414) : sidebar;
  Color get workspaceCanvas =>
      canvas == dark.canvas ? const Color(0xff181818) : canvas;
  Color get workspaceHeader => canvas == dark.canvas
      ? const Color(0xff0d0d0d)
      : canvas == light.canvas
      ? const Color(0xffe2e2de)
      : sidebar;

  /// Main background.
  final Color canvas;

  /// Chat list background.
  final Color sidebar;

  /// Code blocks and tool details.
  final Color panel;

  /// Composer field.
  final Color content;

  /// User messages and other raised surfaces.
  final Color raised;

  /// Text fields.
  final Color input;

  /// Selected items and segmented choices.
  final Color selected;

  /// Pressed rows and small chips.
  final Color hover;

  /// Dividers, outlines and borders.
  final Color border;

  final Color textPrimary;
  final Color textSecondary;
  final Color textMuted;

  /// Text on filled buttons and the send button.
  final Color textInverse;

  final Color link;
  final Color danger;
  final Color warning;
  final Color success;
  final Color diffAdd;
  final Color diffRemove;
  final Color diffAddText;
  final Color diffRemoveText;

  /// The track of a switch and the account circle.
  final Color switchTrack;
}
