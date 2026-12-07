import 'dart:async';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../rust/api.dart' as api;
import 'phone_settings_shell.dart' show PhoneSettingsHeader;

export 'phone_settings_shell.dart' show PhoneSettingsCard, PhoneSettingsSection;

/// Keeps the last good value. Failed reads retry unless the caller handles them.
class SettingsRead<T> {
  T? value;
  bool retrying = false;
  Timer? _retry;
  int _generation = 0;

  Future<void> load(
    Future<T> Function() read,
    void Function() onValue, {
    VoidCallback? onFailure,
    VoidCallback? onRetry,
  }) {
    cancel();
    final generation = _generation;
    var delay = 1;

    Future<void> attempt() async {
      try {
        final next = await read();
        if (generation != _generation) return;
        value = next;
        retrying = false;
      } catch (_) {
        if (generation != _generation) return;
        if (onFailure != null) {
          onFailure();
          return;
        }
        _retry = Timer(Duration(seconds: delay), attempt);
        delay = (delay * 2).clamp(1, 16);
        if (!retrying) {
          retrying = true;
          onRetry?.call();
        }
        return;
      }
      onValue();
    }

    return attempt();
  }

  /// Whether a follow-up read still belongs to the current load.
  bool Function() currentRead() {
    final generation = _generation;
    return () => generation == _generation;
  }

  void cancel({bool clear = false}) {
    _generation++;
    _retry?.cancel();
    retrying = false;
    if (clear) value = null;
  }
}

/// The phone detail layout. Feature pages own their data and actions. A
/// per-machine page passes [machinePicker], shown under the header's title.
class PhoneSettingsDetail extends StatelessWidget {
  const PhoneSettingsDetail({
    super.key,
    required this.title,
    required this.children,
    this.onRefresh,
    this.machinePicker,
    this.topPadding = 16,
    this.surfaceColor,
    this.headerBorder = true,
    this.referenceStyle = false,
    this.leading,
    this.actions,
    this.footer,
    this.backTooltip = 'Back to settings',
  });

  final String title;
  final List<Widget> children;

  /// The back button's label; pages outside Settings say plain Back.
  final String backTooltip;

  /// Replaces the header's back button.
  final Widget? leading;
  final List<Widget>? actions;
  final Future<void> Function()? onRefresh;
  final Widget? machinePicker;
  final double topPadding;
  final Color? surfaceColor;
  final bool headerBorder;
  final bool referenceStyle;

  /// Pinned under the page, such as a new item's Add button.
  final Widget? footer;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final background = surfaceColor ?? colors.canvas;
    final theme = Theme.of(context);
    final shape = RoundedRectangleBorder(
      borderRadius: BorderRadius.circular(10.8),
    );
    final buttonStyle = ButtonStyle(
      minimumSize: const WidgetStatePropertyAll(Size(44, 44)),
      padding: const WidgetStatePropertyAll(
        EdgeInsets.symmetric(horizontal: 12),
      ),
      shape: WidgetStatePropertyAll(shape),
      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
      textStyle: WidgetStatePropertyAll(
        theme.textTheme.labelLarge?.copyWith(
          fontSize: 12.6,
          fontWeight: FontWeight.w500,
          letterSpacing: 0,
        ),
      ),
    );
    final footer = this.footer;
    return Theme(
      data: theme.copyWith(
        scaffoldBackgroundColor: background,
        textTheme: theme.textTheme.apply(letterSpacingFactor: 0),
        inputDecorationTheme: phoneFieldDecorationTheme(colors),
        outlinedButtonTheme: OutlinedButtonThemeData(
          style: buttonStyle.copyWith(
            foregroundColor: WidgetStatePropertyAll(colors.textPrimary),
            side: WidgetStatePropertyAll(BorderSide(color: colors.border)),
          ),
        ),
        filledButtonTheme: FilledButtonThemeData(
          style: buttonStyle.copyWith(
            backgroundColor: WidgetStatePropertyAll(colors.textPrimary),
            foregroundColor: WidgetStatePropertyAll(background),
          ),
        ),
      ),
      child: Scaffold(
        backgroundColor: background,
        appBar: PhoneSettingsHeader(
          title: title,
          subtitle: machinePicker,
          backTooltip: backTooltip,
          backgroundColor: surfaceColor,
          showBorder: headerBorder,
          referenceStyle: referenceStyle,
          leading: leading,
          actions: actions,
        ),
        body: SafeArea(
          child: Column(
            children: [
              Expanded(
                child: onRefresh == null
                    ? _list()
                    : RefreshIndicator(onRefresh: onRefresh!, child: _list()),
              ),
              if (footer != null)
                Container(
                  padding: const EdgeInsets.fromLTRB(16, 9, 16, 9),
                  decoration: BoxDecoration(
                    color: background,
                    border: Border(top: BorderSide(color: colors.border)),
                  ),
                  child: footer,
                ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _list() => ListView(
    physics: const AlwaysScrollableScrollPhysics(),
    padding: EdgeInsets.fromLTRB(16, topPadding, 16, 24),
    children: children,
  );
}

/// The mock's phone Field control: 44 high, a 12 radius hairline, 15 type,
/// the label above it (see [PhoneField]) and never inside.
InputDecorationTheme phoneFieldDecorationTheme(KantoColors colors) {
  OutlineInputBorder border(Color color) => OutlineInputBorder(
    borderRadius: BorderRadius.circular(10.8),
    borderSide: BorderSide(color: color),
  );
  return InputDecorationTheme(
    isDense: true,
    filled: false,
    floatingLabelBehavior: FloatingLabelBehavior.never,
    hintStyle: TextStyle(
      color: colors.textMuted.withValues(alpha: .7),
      fontSize: 13.5,
    ),
    helperStyle: TextStyle(color: colors.textMuted, fontSize: 12),
    // A check that fails is one plain line under the field, never red chrome.
    errorStyle: TextStyle(
      color: colors.textSecondary,
      fontSize: 10.8,
      height: 1.3,
    ),
    contentPadding: const EdgeInsets.symmetric(horizontal: 10.8, vertical: 12),
    constraints: const BoxConstraints(minHeight: 44),
    border: border(colors.border),
    enabledBorder: border(colors.border),
    focusedBorder: border(colors.textMuted),
    disabledBorder: border(colors.border.withValues(alpha: .6)),
    errorBorder: border(colors.border),
    focusedErrorBorder: border(colors.textMuted),
  );
}

/// The machine under a per-machine page's title: its name and a small
/// chevron. Tapping it picks another machine from a titled sheet. It shows
/// nothing while fewer than two machines are paired.
class PhoneSettingsMachinePicker extends StatefulWidget {
  const PhoneSettingsMachinePicker({
    super.key,
    required this.bridge,
    required this.value,
    required this.onChanged,
    this.referenceStyle = false,
    this.fontSize = 10.8,
    this.machines,
  });

  final List<api.MachineSummary>? machines;
  final bool referenceStyle;
  final double fontSize;
  final KantoBridge bridge;
  final String? value;
  final ValueChanged<String>? onChanged;

  @override
  State<PhoneSettingsMachinePicker> createState() =>
      _PhoneSettingsMachinePickerState();
}

class _PhoneSettingsMachinePickerState
    extends State<PhoneSettingsMachinePicker> {
  final _machines = SettingsRead<List<api.MachineSummary>>();

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(PhoneSettingsMachinePicker oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        (oldWidget.machines == null) != (widget.machines == null)) {
      _machines.cancel(clear: true);
      _load();
    }
  }

  void _load() {
    if (widget.machines == null) {
      _machines.load(widget.bridge.pairedMachines, () => setState(() {}));
    }
  }

  @override
  void dispose() {
    _machines.cancel();
    super.dispose();
  }

  Future<void> _pick(List<api.MachineSummary> machines) async {
    final picked = await showPhoneChoiceSheet<String>(
      context,
      title: 'Settings for',
      selected: widget.value,
      choices: [
        for (final machine in machines)
          PhoneChoice(machine.id, machine.label, icon: 'laptop'),
      ],
    );
    if (picked != null && picked != widget.value && mounted) {
      widget.onChanged?.call(picked);
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final machines =
        widget.machines ?? _machines.value ?? const <api.MachineSummary>[];
    if (machines.length < 2) return const SizedBox.shrink();
    final current =
        machines.where((machine) => machine.id == widget.value).firstOrNull;
    final label = current?.label ?? 'Choose a machine';
    final onChanged = widget.onChanged;
    // Its own node with its own tap: the header title around it would
    // otherwise absorb the label, and excludeSemantics drops the InkWell's tap.
    return Semantics(
      container: true,
      button: true,
      enabled: onChanged != null,
      label: 'Settings for $label. Change machine',
      onTap: onChanged == null ? null : () => _pick(machines),
      excludeSemantics: true,
      child: InkWell(
        onTap: onChanged == null ? null : () => _pick(machines),
        borderRadius: BorderRadius.circular(6),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 7.2, vertical: 1),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Flexible(
                child: Text(
                  label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    color: colors.textMuted,
                    fontSize: widget.fontSize,
                    fontWeight: FontWeight.w500,
                    height: 1.2,
                  ),
                ),
              ),
              const SizedBox(width: 2.7),
              MockIcon('chevron', size: 10.8, color: colors.textMuted),
            ],
          ),
        ),
      ),
    );
  }
}

/// The one settings list row (the mock's Row): an optional icon tile, the
/// title with a muted line under it, an end slot, and a chevron when the row
/// opens something. [value] makes it a value row: the value and its chevron
/// on the right.
class PhoneSettingsTile extends StatelessWidget {
  const PhoneSettingsTile({
    super.key,
    required this.title,
    this.subtitle,
    this.icon,
    this.iconWidget,
    this.trailing,
    this.value,
    this.chevron,
    this.referenceStyle = false,
    this.padding = const EdgeInsets.symmetric(horizontal: 10.8, vertical: 9),
    this.minimumHeight = 30,
    this.onTap,
    this.monoTitle = false,
  });

  final String title;

  /// The title is a name to type exactly, such as a secret's, in mono.
  final bool monoTitle;
  final EdgeInsets padding;
  final double minimumHeight;
  final String? subtitle;
  final IconData? icon;
  final Widget? iconWidget;
  final bool referenceStyle;
  final Widget? trailing;

  /// The picked value, shown muted before the chevron.
  final String? value;

  /// Draw the chevron after [trailing] too. A row with [onTap] and no
  /// trailing always has one.
  final bool? chevron;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final showChevron =
        chevron ?? (onTap != null && trailing == null);
    return InkWell(
      onTap: onTap,
      splashFactory: NoSplash.splashFactory,
      highlightColor: colors.hover,
      child: Padding(
        padding: padding,
        child: ConstrainedBox(
          constraints: BoxConstraints(minHeight: minimumHeight),
          // The value keeps to the row's end, at most 55% of it like the
          // mock's `.sk-row-value`; the title takes the rest.
          child: LayoutBuilder(
            builder: (context, box) => Row(
            children: [
              if (icon != null || iconWidget != null) ...[
                Container(
                  width: 27,
                  height: 27,
                  decoration: BoxDecoration(
                    color: colors.raised,
                    borderRadius: BorderRadius.circular(7.2),
                  ),
                  child: IconTheme(
                    data: IconThemeData(size: 14.4, color: colors.textPrimary),
                    child: Center(
                      child:
                          iconWidget ??
                          Icon(icon, size: 16, color: colors.textPrimary),
                    ),
                  ),
                ),
                const SizedBox(width: 9),
              ],
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      title,
                      style: TextStyle(
                        color: colors.textPrimary,
                        fontSize: 12.6,
                        height: 1.35,
                        fontWeight: FontWeight.w500,
                        letterSpacing: 0,
                        fontFamily: monoTitle ? 'Phone Mono' : null,
                      ),
                    ),
                    if (subtitle != null && subtitle!.isNotEmpty) ...[
                      const SizedBox(height: .9),
                      Text(
                        subtitle!,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          color: colors.textMuted,
                          fontSize: 12,
                          height: 1.45,
                        ),
                      ),
                    ],
                  ],
                ),
              ),
              if (value case final value?) ...[
                const SizedBox(width: 9),
                ConstrainedBox(
                  constraints: BoxConstraints(maxWidth: box.maxWidth * .55),
                  child: Text(
                    value,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    textAlign: TextAlign.right,
                    style: TextStyle(color: colors.textMuted, fontSize: 13.5),
                  ),
                ),
              ],
              if (trailing != null) ...[
                const SizedBox(width: 9),
                trailing!,
              ],
              if (showChevron) ...[
                SizedBox(width: value != null ? 3.6 : 9),
                MockIcon('right', size: 13.5, color: colors.textMuted),
              ],
            ],
          ),
          ),
        ),
      ),
    );
  }
}

/// Keeps the phone's 44px touch target with the mock's compact switch track.
class PhoneSettingsSwitch extends StatelessWidget {
  const PhoneSettingsSwitch({
    super.key,
    required this.value,
    required this.onChanged,
  });

  final bool value;
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return SizedBox(
      width: 44,
      height: 44,
      child: Transform.scale(
        scale: .65,
        transformHitTests: false,
        child: Switch(
          value: value,
          onChanged: onChanged,
          trackOutlineColor: const WidgetStatePropertyAll(Colors.transparent),
          trackColor: WidgetStateProperty.resolveWith(
            (states) => states.contains(WidgetState.selected)
                ? colors.textPrimary
                : colors.border,
          ),
          thumbColor: WidgetStateProperty.resolveWith(
            (states) => states.contains(WidgetState.selected)
                ? colors.canvas
                : colors.textMuted,
          ),
        ),
      ),
    );
  }
}

