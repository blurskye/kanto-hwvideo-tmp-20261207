import 'dart:async';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../loading_spinner.dart';
import '../mock_icons.dart';
import '../rust/api.dart' as api;
import 'appearance_colors.dart';
import 'focus_settings_dialog.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart'
    show PhoneSettingsDetail, PhoneSettingsTile;
import 'phone_settings_dropdown.dart';
import 'phone_settings_shell.dart';
import 'settings_widgets.dart';

/// Appearance, after the mock's AppearancePanel on a phone: colour scheme,
/// themes, interface, typography and how tool calls show. It all saves on
/// this phone at once.
class AppearancePage extends StatefulWidget {
  const AppearancePage({super.key, required this.bridge});
  final KantoBridge bridge;

  @override
  State<AppearancePage> createState() => _AppearancePageState();
}

class _AppearancePageState extends State<AppearancePage> {
  final _feedback = PhoneSettingsFeedback();
  api.AppearanceOptions? _options;
  Timer? _optionsRetry;
  int _optionsRead = 0;

  @override
  void initState() {
    super.initState();
    _loadOptions(++_optionsRead, 1);
  }

  @override
  void didUpdateWidget(AppearancePage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.bridge, widget.bridge)) {
      _optionsRetry?.cancel();
      _options = null;
      _loadOptions(++_optionsRead, 1);
    }
  }

  @override
  void dispose() {
    _optionsRetry?.cancel();
    super.dispose();
  }

  Future<void> _loadOptions(int read, int delay) async {
    bool current() => mounted && read == _optionsRead;
    if (!current()) return;
    try {
      final options = await widget.bridge.appearanceOptions();
      if (current()) setState(() => _options = options);
    } catch (_) {
      if (!current()) return;
      _optionsRetry = Timer(Duration(seconds: delay), () {
        _loadOptions(read, delay < 16 ? delay * 2 : delay);
      });
    }
  }

  /// A card row with its title above a full-width segmented choice, as the
  /// mock's phone rows with segments.
  Widget _control(String title, Widget child) => Padding(
    padding: const EdgeInsets.fromLTRB(10.8, 9, 10.8, 9),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          title,
          style: const TextStyle(
            fontSize: 12.6,
            height: 1.35,
            fontWeight: FontWeight.w500,
          ),
        ),
        const SizedBox(height: 7.2),
        child,
      ],
    ),
  );

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final preferences = PhonePreferencesScope.of(context);
    final value = preferences.value;
    final options = _options;
    Future<void> save(PreferenceEdit edit) =>
        _feedback.save(context, preferences, edit);
    return PhoneSettingsDetail(
      title: 'Appearance',
      referenceStyle: true,
      topPadding: 16,
      surfaceColor: focusSettingsBackground(context),
      children: [
        if (preferences.invalid)
          PhoneSettingsTile(
            title: 'Saved phone settings are invalid',
            trailing: PhoneRowButton(
              label: 'Reset settings',
              onPressed: preferences.resetting
                  ? null
                  : () async {
                      final finish = _feedback.begin(context);
                      if (!await preferences.reset()) {
                        finish("Couldn't reset phone settings.");
                      }
                    },
            ),
          )
        else if (value == null && !preferences.loaded)
          const LoadingSpinner('Loading'),
        if (value != null) ...[
          PhoneSettingsSection(
            title: 'Color scheme',
            referenceStyle: true,
            bottomSpacing: 22,
            child: Row(
              children: [
                for (final (theme, label) in const [
                  (api.PhoneTheme.system, 'System'),
                  (api.PhoneTheme.light, 'Light'),
                  (api.PhoneTheme.dark, 'Dark'),
                ]) ...[
                  if (theme != api.PhoneTheme.system) const SizedBox(width: 5),
                  Expanded(
                    child: Semantics(
                      button: true,
                      selected: value.theme == theme,
                      child: InkWell(
                        borderRadius: BorderRadius.circular(12),
                        hoverColor: colors.hover,
                        mouseCursor: SystemMouseCursors.click,
                        onTap: () => save((saved) => saved.copyWith(theme: theme)),
                        child: Ink(
                          padding: const EdgeInsets.all(7),
                          decoration: BoxDecoration(
                            color: colors.panel,
                            borderRadius: BorderRadius.circular(12),
                            border: Border.all(
                              color: value.theme == theme
                                  ? colors.textPrimary
                                  : colors.border,
                            ),
                          ),
                          child: Stack(
                            children: [
                              Column(
                                children: [
                                  SizedBox(
                                    height: 57.6,
                                    child: _SchemePreview(theme: theme),
                                  ),
                                  const SizedBox(height: 7),
                                  Text(
                                    label,
                                    style: TextStyle(
                                      fontSize: 13,
                                      fontWeight: FontWeight.w400,
                                      height: 1.5,
                                      color: value.theme == theme
                                          ? colors.textPrimary
                                          : colors.textMuted,
                                    ),
                                  ),
                                ],
                              ),
                              if (value.theme == theme)
                                const Positioned(
                                  right: 0,
                                  bottom: 1,
                                  child: _Picked(),
                                ),
                            ],
                          ),
                        ),
                      ),
                    ),
                  ),
                ],
              ],
            ),
          ),
          PhoneSettingsSection(
            title: 'Themes',
            referenceStyle: true,
            bottomSpacing: 22,
            child: Column(
              children: [
                for (var row = 0; row < 3; row++) ...[
                  if (row > 0) const SizedBox(height: 10.8),
                  Row(
                    children: [
                      for (var col = 0; col < 2; col++) ...[
                        if (col > 0) const SizedBox(width: 10.8),
                        Expanded(
                          child: _PaletteCard(
                            index: row * 2 + col,
                            value: value,
                            save: save,
                          ),
                        ),
                      ],
                    ],
                  ),
                ],
              ],
            ),
          ),
          PhoneSettingsSection(
            title: 'Interface',
            referenceStyle: true,
            child: PhoneSettingsCard(
              children: [
                if (options != null)
                  PhoneSettingsDropdown<int>(
                    key: ValueKey('scale ${value.scale}'),
                    row: true,
                    title: 'Size',
                    initialValue: value.scale,
                    items: [
                      for (final scale in {...options.scales, value.scale})
                        DropdownMenuItem(value: scale, child: Text('$scale%')),
                    ],
                    onChanged: (v) =>
                        save((saved) => saved.copyWith(scale: v)),
                  ),
                _control(
                  'Density',
                  PhoneSettingsChoices<bool>(
                    expand: true,
                    value: value.compact ?? false,
                    options: const [(false, 'Comfortable'), (true, 'Compact')],
                    onChanged: (v) =>
                        save((saved) => saved.copyWith(compact: v)),
                  ),
                ),
                _control(
                  'Chat width',
                  PhoneSettingsChoices<api.PhoneChatWidth>(
                    expand: true,
                    value: value.chatWidth,
                    options: const [
                      (api.PhoneChatWidth.reading, 'Reading'),
                      (api.PhoneChatWidth.wide, 'Wide'),
                    ],
                    onChanged: (v) =>
                        save((saved) => saved.copyWith(chatWidth: v)),
                  ),
                ),
                _control(
                  'Reduce motion',
                  PhoneSettingsChoices<api.PhoneMotion>(
                    expand: true,
                    value: value.motion,
                    options: const [
                      (api.PhoneMotion.system, 'System'),
                      (api.PhoneMotion.reduced, 'On'),
                      (api.PhoneMotion.full, 'Off'),
                    ],
                    onChanged: (v) =>
                        save((saved) => saved.copyWith(motion: v)),
                  ),
                ),
              ],
            ),
          ),
          PhoneSettingsSection(
            title: 'Typography',
            referenceStyle: true,
            child: PhoneSettingsCard(
              children: [
                PhoneSettingsDropdown<api.PhoneCodeFont>(
                  key: ValueKey('font ${value.codeFont}'),
                  row: true,
                  title: 'Code font',
                  subtitle: 'Code, diffs and the terminal',
                  initialValue: value.codeFont ?? api.PhoneCodeFont.system,
                  items: const [
                    DropdownMenuItem(
                      value: api.PhoneCodeFont.system,
                      child: Text('Default'),
                    ),
                    DropdownMenuItem(
                      value: api.PhoneCodeFont.jetBrainsMono,
                      child: Text('JetBrains Mono'),
                    ),
                  ],
                  onChanged: (v) =>
                      save((saved) => saved.copyWith(codeFont: v)),
                ),
                if (options != null)
                  PhoneSettingsDropdown<int>(
                    key: ValueKey('code ${value.codeSize}'),
                    row: true,
                    title: 'Code size',
                    initialValue: value.codeSize,
                    items: [
                      for (final size in {
                        for (
                          var px = options.codeSizeMin;
                          px <= options.codeSizeMax;
                          px++
                        )
                          px,
                        value.codeSize,
                      })
                        DropdownMenuItem(value: size, child: Text('$size px')),
                    ],
                    onChanged: (v) =>
                        save((saved) => saved.copyWith(codeSize: v)),
                  ),
                SettingsSwitchRow(
                  title: 'Wrap long lines',
                  note: 'In code, diffs and file previews',
                  value: value.codeWrap ?? false,
                  onChanged: (v) =>
                      save((saved) => saved.copyWith(codeWrap: v)),
                ),
              ],
            ),
          ),
          PhoneSettingsSection(
            title: 'Tool calls',
            referenceStyle: true,
            child: PhoneSettingsCard(
              children: [
                _control(
                  'Show tool calls',
                  PhoneSettingsChoices<api.PhoneToolCallView>(
                    expand: true,
                    value: value.toolCalls,
                    options: const [
                      (api.PhoneToolCallView.compressed, 'Compact'),
                      (api.PhoneToolCallView.minimal, 'Minimal'),
                      (api.PhoneToolCallView.full, 'Full'),
                    ],
                    onChanged: (v) =>
                        save((saved) => saved.copyWith(toolCalls: v)),
                  ),
                ),
                _control(
                  'Show thinking',
                  PhoneSettingsChoices<api.PhoneThinkingView>(
                    expand: true,
                    value: value.thinking,
                    options: const [
                      (api.PhoneThinkingView.compressed, 'Compact'),
                      (api.PhoneThinkingView.compact, 'Minimal'),
                      (api.PhoneThinkingView.full, 'Full'),
                    ],
                    onChanged: (v) =>
                        save((saved) => saved.copyWith(thinking: v)),
                  ),
                ),
                _control(
                  'Show scripts as',
                  PhoneSettingsChoices<api.PhoneCodemodeCallView>(
                    expand: true,
                    value: value.codemodeCalls,
                    options: const [
                      (api.PhoneCodemodeCallView.script, 'Script'),
                      (api.PhoneCodemodeCallView.tools, 'Tools'),
                    ],
                    onChanged: (v) =>
                        save((saved) => saved.copyWith(codemodeCalls: v)),
                  ),
                ),
              ],
            ),
          ),
        ],
      ],
    );
  }
}

/// A theme's card, after the mock's: the theme's window in light and in
/// dark. The card picks the theme for both modes; each half picks that mode
/// only.
class _PaletteCard extends StatelessWidget {
  const _PaletteCard({
    required this.index,
    required this.value,
    required this.save,
  });
  final int index;
  final api.DevicePreferences value;
  final ValueChanged<PreferenceEdit> save;

  bool _uses(bool dark) =>
      ((dark ? value.themeDark : value.themeLight) ?? 0) == index;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final light = _uses(false), dark = _uses(true);
    final any = light || dark, both = light && dark;
    return Semantics(
      button: true,
      selected: both,
      label: 'Use ${paletteNames[index]} for light and dark',
      child: InkWell(
        borderRadius: BorderRadius.circular(12),
        hoverColor: colors.hover,
        mouseCursor: SystemMouseCursors.click,
        onTap: () =>
            save((saved) => saved.copyWith(themeLight: index, themeDark: index)),
        child: Ink(
          padding: const EdgeInsets.fromLTRB(10.8, 9, 10.8, 9),
          decoration: BoxDecoration(
            color: colors.panel,
            border: Border.all(
              color: any ? colors.textPrimary : colors.border,
            ),
            borderRadius: BorderRadius.circular(12),
          ),
          child: Stack(
            children: [
              Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  ClipRRect(
                    borderRadius: BorderRadius.circular(7),
                    child: SizedBox(
                      height: 57.6,
                      child: Row(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          for (final half in [false, true])
                            Expanded(
                              child: Semantics(
                                button: true,
                                selected: _uses(half),
                                label:
                                    'Use ${paletteNames[index]} in '
                                    '${half ? 'dark' : 'light'} mode',
                                child: GestureDetector(
                                  behavior: HitTestBehavior.opaque,
                                  onTap: () => save(
                                    (saved) => half
                                        ? saved.copyWith(themeDark: index)
                                        : saved.copyWith(themeLight: index),
                                  ),
                                  child: Stack(
                                    fit: StackFit.expand,
                                    children: [
                                      _MiniWindow.theme(index, dark: half),
                                      if (_uses(half) && !both)
                                        Positioned(
                                          top: 4.5,
                                          left: 4.5,
                                          child: _ModeMark(
                                            index: index,
                                            dark: half,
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
                  ),
                  const SizedBox(height: 7.2),
                  Text.rich(
                    TextSpan(
                      text: paletteNames[index],
                      children: [
                        if (any && !both)
                          TextSpan(
                            text: light ? '  Light mode' : '  Dark mode',
                            style: TextStyle(
                              color: colors.textMuted,
                              fontSize: 10.8,
                              fontWeight: FontWeight.w400,
                            ),
                          ),
                      ],
                    ),
                    style: TextStyle(
                      color: colors.textPrimary,
                      fontSize: 11.7,
                      height: 1.5,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ],
              ),
              if (any)
                const Positioned(right: 0, bottom: 1, child: _Picked()),
            ],
          ),
        ),
      ),
    );
  }
}

/// The mock's picked mark: a small filled circle with a check.
class _Picked extends StatelessWidget {
  const _Picked();

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Container(
      width: 16.2,
      height: 16.2,
      decoration: BoxDecoration(
        color: colors.textPrimary,
        shape: BoxShape.circle,
      ),
      alignment: Alignment.center,
      child: MockIcon('check', size: 10.8, color: colors.canvas),
    );
  }
}

/// The sun or moon on the one half a theme is used for.
class _ModeMark extends StatelessWidget {
  const _ModeMark({required this.index, required this.dark});
  final int index;
  final bool dark;

  @override
  Widget build(BuildContext context) => Container(
    width: 16.2,
    height: 16.2,
    decoration: BoxDecoration(
      color: paletteAccent(index, dark),
      shape: BoxShape.circle,
    ),
    alignment: Alignment.center,
    child: MockIcon(
      dark ? 'moon' : 'sun',
      size: 9.9,
      color: const Color(0xffffffff),
    ),
  );
}

class _SchemePreview extends StatelessWidget {
  const _SchemePreview({required this.theme});
  final api.PhoneTheme theme;
  @override
  Widget build(BuildContext context) {
    final accent = KantoColors.of(context).textPrimary;
    return ClipRRect(
      borderRadius: BorderRadius.circular(7),
      child: theme == api.PhoneTheme.system
          ? Stack(
              fit: StackFit.expand,
              children: [
                _MiniWindow.scheme(dark: false, accent: accent),
                ClipRect(
                  clipper: _DarkHalf(),
                  child: _MiniWindow.scheme(dark: true, accent: accent),
                ),
              ],
            )
          : _MiniWindow.scheme(
              dark: theme == api.PhoneTheme.dark,
              accent: accent,
            ),
    );
  }
}

/// The mock's `sk-mini`: a tiny window with a sidebar, a few lines, a
/// reply bubble and a composer box.
class _MiniWindow extends StatelessWidget {
  const _MiniWindow({
    required this.background,
    required this.side,
    required this.line,
    required this.bar,
    required this.accent,
    this.tight = false,
  });

  /// A colour scheme's window, in the app's fixed light or dark greys.
  factory _MiniWindow.scheme({required bool dark, required Color accent}) =>
      _MiniWindow(
        background: Color(dark ? 0xff17181b : 0xffffffff),
        side: Color(dark ? 0xff101114 : 0xffe9ecf1),
        line: Color(dark ? 0xff2c2e33 : 0xffd3d7de),
        bar: Color(dark ? 0xff3a3d44 : 0xffc6cbd3),
        accent: accent,
      );

  /// A theme's window in one mode: its tinted surfaces and its accent.
  factory _MiniWindow.theme(int index, {required bool dark}) {
    final line = dark ? .345 : .87;
    return _MiniWindow(
      background: paletteSurface(index, dark ? .25 : .995),
      side: paletteSurface(index, dark ? .185 : .95),
      line: paletteSurface(index, line),
      bar: paletteSurface(index, dark ? line + .07 : line - .07),
      accent: paletteAccent(index, dark),
      tight: true,
    );
  }

  final Color background, side, line, bar, accent;

  /// A theme half is narrower: less padding, a lower box.
  final bool tight;

  @override
  Widget build(BuildContext context) {
    Widget stroke(double widthFactor, {Color? color, double opacity = 1}) =>
        FractionallySizedBox(
          widthFactor: widthFactor,
          child: Container(
            height: 4.5,
            decoration: BoxDecoration(
              color: (color ?? bar).withValues(alpha: opacity),
              borderRadius: BorderRadius.circular(2.7),
            ),
          ),
        );
    final pad = tight ? 7.2 : 9.0;
    final inset = tight ? 5.4 : 7.2;
    return ColoredBox(
      color: background,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Expanded(
            flex: 26,
            child: ColoredBox(
              color: side,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 5.4, vertical: 7.2),
                child: Column(
                  spacing: 4.5,
                  children: [for (var i = 0; i < 3; i++) stroke(1)],
                ),
              ),
            ),
          ),
          Expanded(
            flex: 74,
            child: Stack(
              children: [
                Padding(
                  padding: EdgeInsets.all(pad),
                  child: Column(
                    spacing: 4.5,
                    children: [
                      Align(
                        alignment: Alignment.centerRight,
                        child: stroke(.34, color: accent, opacity: .7),
                      ),
                      Align(
                        alignment: Alignment.centerLeft,
                        child: stroke(.7),
                      ),
                      Align(
                        alignment: Alignment.centerLeft,
                        child: stroke(.45),
                      ),
                    ],
                  ),
                ),
                Positioned(
                  left: inset,
                  right: inset,
                  bottom: inset,
                  child: Container(
                    height: tight ? 12.6 : 16.2,
                    padding: const EdgeInsets.symmetric(horizontal: 4.5),
                    decoration: BoxDecoration(
                      border: Border.all(color: line),
                      borderRadius: BorderRadius.circular(4.5),
                    ),
                    child: Row(
                      mainAxisAlignment: MainAxisAlignment.spaceBetween,
                      children: [
                        Flexible(child: stroke(.4)),
                        Container(
                          width: 7.2,
                          height: 7.2,
                          decoration: BoxDecoration(
                            color: accent,
                            shape: BoxShape.circle,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _DarkHalf extends CustomClipper<Rect> {
  @override
  Rect getClip(Size size) =>
      Rect.fromLTWH(size.width / 2, 0, size.width / 2, size.height);
  @override
  bool shouldReclip(_DarkHalf oldClipper) => false;
}
