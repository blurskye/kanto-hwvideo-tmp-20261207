import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'phone_settings_detail.dart' show PhoneSettingsSwitch, PhoneSettingsTile;
import 'phone_settings_shell.dart' show PhoneSettingsChoices;

import '../color_tokens.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../sidebar/sidebar_parts.dart' show RunningSpinner;

/// A card row whose segmented choice wraps under its title and fills the
/// row, starting at the title when the row has an icon (the mock's phone Row
/// with a segment at its end).
class PhoneSegmentRow<T> extends StatelessWidget {
  const PhoneSegmentRow({
    super.key,
    required this.title,
    required this.value,
    required this.options,
    required this.onChanged,
    this.icon,
  });

  final String title;
  final T value;
  final List<(T, String)> options;
  final ValueChanged<T>? onChanged;

  /// A MockIcon name for the row's icon tile.
  final String? icon;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 10.8, vertical: 9),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 27),
            child: Row(
              children: [
                if (icon case final icon?) ...[
                  Container(
                    width: 27,
                    height: 27,
                    decoration: BoxDecoration(
                      color: colors.raised,
                      borderRadius: BorderRadius.circular(7.2),
                    ),
                    alignment: Alignment.center,
                    child: MockIcon(
                      icon,
                      size: 14.4,
                      color: colors.textPrimary,
                    ),
                  ),
                  const SizedBox(width: 9),
                ],
                Expanded(
                  child: Text(
                    title,
                    style: TextStyle(
                      color: colors.textPrimary,
                      fontSize: 12.6,
                      height: 1.35,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(height: 7.2),
          Padding(
            padding: EdgeInsets.only(left: icon == null ? 0 : 37.8),
            child: Semantics(
              label: title,
              container: true,
              child: PhoneSettingsChoices<T>(
                value: value,
                options: options,
                onChanged: onChanged,
                expand: true,
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// A settings row that opens another page: the mock's Row with an optional
/// icon tile, its title and a chevron.
class SettingsRow extends StatelessWidget {
  const SettingsRow({
    super.key,
    required this.label,
    required this.onTap,
    this.icon,
    this.iconWidget,
    this.compact = false,
    this.meta,
  });

  final String label;
  final VoidCallback? onTap;

  /// The row's icon, shown before the label.
  final IconData? icon;
  final Widget? iconWidget;
  final bool compact;

  /// A muted line under the label.
  final String? meta;

  @override
  Widget build(BuildContext context) => PhoneSettingsTile(
    title: label,
    subtitle: meta,
    icon: icon,
    iconWidget: iconWidget,
    onTap: onTap,
    chevron: onTap != null,
  );
}

/// A label over its value, the way the web's settings show a fact.
class SettingsFact extends StatelessWidget {
  const SettingsFact({super.key, required this.label, required this.value});

  final String label;
  final String value;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            label,
            style: TextStyle(
              color: colors.textPrimary,
              fontSize: 14.4,
              fontWeight: FontWeight.w600,
            ),
          ),
          const SizedBox(height: 2),
          Text(
            value,
            style: TextStyle(color: colors.textSecondary, fontSize: 14.4),
          ),
        ],
      ),
    );
  }
}

/// A short help line under a setting (`.sk-note`), or one quiet failure line
/// (`.sk-alert`) when [isError].
class SettingsNote extends StatelessWidget {
  const SettingsNote(this.text, {super.key, this.isError = false});

  final String text;
  final bool isError;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: const EdgeInsets.fromLTRB(0, 7.2, 0, 7.2),
      child: Text(
        text,
        style: TextStyle(
          color: isError ? colors.danger : colors.textMuted,
          fontSize: 12,
          height: 1.45,
        ),
      ),
    );
  }
}

/// A row with a switch at its end (the mock's Row with a Switch): an optional
/// icon tile, the title and a one-line muted note under it.
class SettingsSwitchRow extends StatelessWidget {
  const SettingsSwitchRow({
    super.key,
    required this.title,
    required this.value,
    required this.onChanged,
    this.note,
    this.icon,
  });

  final String title;
  final String? note;
  final bool value;

  /// A MockIcon name for the row's tile.
  final String? icon;

  /// Null while the value cannot be changed yet.
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) => Semantics(
    toggled: value,
    child: PhoneSettingsTile(
      title: title,
      subtitle: note,
      iconWidget: icon == null ? null : MockIcon(icon!, size: 14.4),
      padding: const EdgeInsets.symmetric(horizontal: 10.8, vertical: 8),
      minimumHeight: 44,
      trailing: PhoneSettingsSwitch(value: value, onChanged: onChanged),
    ),
  );
}

/// The label over a typed input (`.sk-field-label`).
class SettingsFieldLabel extends StatelessWidget {
  const SettingsFieldLabel(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 5.4),
    child: Text(
      text,
      style: TextStyle(
        color: KantoColors.of(context).textMuted,
        fontSize: 13,
        fontWeight: FontWeight.w500,
        height: 16 / 13,
      ),
    ),
  );
}

/// The title of a group of rows on a settings page.
class SettingsSectionTitle extends StatelessWidget {
  const SettingsSectionTitle(this.title, {super.key});

  final String title;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: const EdgeInsets.only(bottom: 5.4),
      child: Text(
        title,
        style: TextStyle(
          color: colors.textMuted,
          fontSize: 11.7,
          fontWeight: FontWeight.w600,
          height: 1.3,
        ),
      ),
    );
  }
}

/// A read-only row: a title, a detail line under it, and an optional value at the end.
class SettingsInfoRow extends StatelessWidget {
  const SettingsInfoRow({
    super.key,
    required this.title,
    required this.detail,
    this.trailing,
  });

  final String title;
  final String detail;
  final String? trailing;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final end = trailing;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  title,
                  style: TextStyle(color: colors.textPrimary, fontSize: 15.2),
                ),
                const SizedBox(height: 2),
                Text(
                  detail,
                  style: TextStyle(
                    color: colors.textMuted,
                    fontSize: 13,
                    height: 1.4,
                  ),
                ),
              ],
            ),
          ),
          if (end != null) ...[
            const SizedBox(width: 12),
            Text(
              end,
              style: TextStyle(color: colors.textSecondary, fontSize: 13),
            ),
          ],
        ],
      ),
    );
  }
}

/// A list's add action (`.sk-add-row`): its last row, on the rows' lead and
/// title columns, a muted + and the label in the secondary colour.
class PhoneAddRow extends StatelessWidget {
  const PhoneAddRow({
    super.key,
    required this.label,
    required this.onTap,
    this.icon = 'plus',
  });

  final String label;
  final VoidCallback? onTap;

  /// A MockIcon name for the lead.
  final String icon;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Semantics(
      button: true,
      enabled: onTap != null,
      child: InkWell(
        onTap: onTap,
        splashFactory: NoSplash.splashFactory,
        highlightColor: colors.hover,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 48),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 14.4, vertical: 10.8),
            child: Opacity(
              opacity: onTap == null ? .6 : 1,
              child: Row(
                children: [
                  SizedBox(
                    width: 16.2,
                    child: MockIcon(icon, size: 13.5, color: colors.textMuted),
                  ),
                  const SizedBox(width: 10.8),
                  Flexible(
                    child: Text(
                      label,
                      style: TextStyle(
                        color: onTap == null
                            ? colors.textMuted
                            : colors.textSecondary,
                        fontSize: 13.5,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// "No X yet" on the rows' title column (`.sk-empty-line`).
class PhoneEmptyLine extends StatelessWidget {
  const PhoneEmptyLine(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) => ConstrainedBox(
    constraints: const BoxConstraints(minHeight: 48),
    child: Padding(
      padding: const EdgeInsets.fromLTRB(41.4, 10.8, 14.4, 10.8),
      child: Align(
        alignment: Alignment.centerLeft,
        child: Text(
          text,
          style: TextStyle(
            color: KantoColors.of(context).textMuted,
            fontSize: 13.5,
          ),
        ),
      ),
    ),
  );
}

/// A button at a row's end (`.sk-btn`): outlined, or filled when [primary],
/// such as Notifications' Allow.
class PhoneRowButton extends StatelessWidget {
  const PhoneRowButton({
    super.key,
    required this.label,
    required this.onPressed,
    this.primary = false,
    this.busy = false,
  });

  final String label;
  final VoidCallback? onPressed;
  final bool primary;

  /// The action is running: the spinner sits over the kept label, as the
  /// web's `sk-busy-control`.
  final bool busy;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final enabled = onPressed != null;
    return Opacity(
      opacity: enabled ? 1 : .45,
      child: Material(
        color: primary ? colors.textPrimary : Colors.transparent,
        shape: RoundedRectangleBorder(
          side: BorderSide(color: primary ? colors.textPrimary : colors.border),
          borderRadius: BorderRadius.circular(7.2),
        ),
        clipBehavior: Clip.antiAlias,
        child: InkWell(
          onTap: onPressed,
          splashFactory: NoSplash.splashFactory,
          child: Container(
            constraints: const BoxConstraints(minHeight: 39.6, minWidth: 44),
            padding: const EdgeInsets.symmetric(horizontal: 10.8),
            // Hugs its label: an aligned Container would stretch to the
            // full width inside a Wrap.
            child: Center(
              widthFactor: 1,
              heightFactor: 1,
              child: Stack(
                alignment: Alignment.center,
                children: [
                  Opacity(
                    opacity: busy ? 0 : 1,
                    alwaysIncludeSemantics: true,
                    child: Text(
                      label,
                      maxLines: 1,
                      style: TextStyle(
                        color: primary ? colors.textInverse : colors.textPrimary,
                        fontSize: 11.7,
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                  ),
                  if (busy) const ExcludeSemantics(child: RunningSpinner()),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// A small pill at a row's end (`.sk-chip`), such as a machine's In use.
class PhoneChip extends StatelessWidget {
  const PhoneChip(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Container(
      constraints: const BoxConstraints(minHeight: 18),
      padding: const EdgeInsets.symmetric(horizontal: 7.2),
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: colors.raised,
        borderRadius: BorderRadius.circular(999),
      ),
      child: Text(
        text,
        style: TextStyle(
          color: colors.textSecondary,
          fontSize: 10.35,
          fontWeight: FontWeight.w500,
          height: 1,
        ),
      ),
    );
  }
}

/// The section head's Saved mark: it fades in after a save and out again.
class PhoneSavedMark extends StatelessWidget {
  const PhoneSavedMark({super.key, required this.on});

  final bool on;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Semantics(
      liveRegion: true,
      child: AnimatedOpacity(
        opacity: on ? 1 : 0,
        duration: phoneMotionDuration(context, 200),
        curve: Curves.ease,
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            MockIcon('check', size: 13, color: colors.textMuted),
            const SizedBox(width: 4),
            Text(
              'Saved',
              style: TextStyle(color: colors.textMuted, fontSize: 12),
            ),
          ],
        ),
      ),
    );
  }
}

/// A detail page's head: its icon tile, its name and a line under it.
class PhoneDetailHero extends StatelessWidget {
  const PhoneDetailHero({
    super.key,
    required this.lead,
    required this.title,
    required this.subtitle,
  });

  /// The tile's icon or logo, 20 high.
  final Widget lead;
  final String title;
  final String subtitle;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: const EdgeInsets.fromLTRB(4, 8, 4, 0),
      child: Row(
        children: [
          Container(
            width: 40,
            height: 40,
            decoration: BoxDecoration(
              color: colors.raised,
              borderRadius: BorderRadius.circular(10),
            ),
            child: Center(
              child: IconTheme(
                data: IconThemeData(color: colors.textSecondary),
                child: lead,
              ),
            ),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  title,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    color: colors.textPrimary,
                    fontSize: 20,
                    fontWeight: FontWeight.w600,
                    letterSpacing: -.3,
                  ),
                ),
                const SizedBox(height: 2),
                Text(
                  subtitle,
                  style: TextStyle(color: colors.textSecondary, fontSize: 14),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

/// A value row's current choice and its chevron.
class PhoneRowValue extends StatelessWidget {
  const PhoneRowValue(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 180),
          child: Text(
            text,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(color: colors.textMuted, fontSize: 13.5),
          ),
        ),
        const SizedBox(width: 3.6),
        MockIcon('right', size: 13.5, color: colors.textMuted),
      ],
    );
  }
}

/// The one form field (`.sk-field`): a small muted label above a full-width
/// control, an optional hint under the label. In a sheet the fields sit on
/// the sheet, never in a card.
class PhoneField extends StatelessWidget {
  const PhoneField({
    super.key,
    required this.label,
    required this.child,
    this.hint,
  });

  final String label;
  final String? hint;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          label,
          style: TextStyle(
            color: colors.textMuted,
            fontSize: 13,
            fontWeight: FontWeight.w500,
            height: 16 / 13,
          ),
        ),
        if (hint case final hint?) ...[
          const SizedBox(height: 3.6),
          Text(
            hint,
            style: TextStyle(color: colors.textMuted, fontSize: 12, height: 1.3),
          ),
        ],
        const SizedBox(height: 5.4),
        child,
      ],
    );
  }
}

/// A secret typed into a Field: hidden, with an eye button to show it.
class PhoneSecretInput extends StatefulWidget {
  const PhoneSecretInput({
    super.key,
    required this.controller,
    this.hint,
    this.validator,
    this.enabled = true,
    this.onChanged,
    this.autofillHints,
  });

  final TextEditingController controller;
  final String? hint;
  final FormFieldValidator<String>? validator;
  final bool enabled;
  final ValueChanged<String>? onChanged;
  final Iterable<String>? autofillHints;

  @override
  State<PhoneSecretInput> createState() => _PhoneSecretInputState();
}

class _PhoneSecretInputState extends State<PhoneSecretInput> {
  bool _shown = false;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return TextFormField(
      controller: widget.controller,
      obscureText: !_shown,
      enabled: widget.enabled,
      validator: widget.validator,
      onChanged: widget.onChanged,
      autofillHints: widget.autofillHints,
      autocorrect: false,
      enableSuggestions: false,
      style: TextStyle(color: colors.textPrimary, fontSize: 13.5),
      decoration: InputDecoration(
        hintText: widget.hint,
        suffixIcon: IconButton(
          tooltip: _shown ? 'Hide' : 'Show',
          onPressed: () => setState(() => _shown = !_shown),
          icon: MockIcon(
            _shown ? 'eye-off' : 'eye',
            size: 16,
            color: colors.textMuted,
          ),
        ),
      ),
    );
  }
}

/// A settings search: a 44 high bordered field with the search icon inside.
class PhoneSearchField extends StatelessWidget {
  const PhoneSearchField({
    super.key,
    required this.hint,
    required this.onChanged,
  });

  final String hint;
  final ValueChanged<String> onChanged;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    OutlineInputBorder border(Color color) => OutlineInputBorder(
      borderRadius: BorderRadius.circular(10.8),
      borderSide: BorderSide(color: color),
    );
    return TextField(
      onChanged: onChanged,
      textInputAction: TextInputAction.search,
      style: TextStyle(color: colors.textPrimary, fontSize: 13.5),
      decoration: InputDecoration(
        hintText: hint,
        hintStyle: TextStyle(color: colors.textMuted, fontSize: 13.5),
        constraints: const BoxConstraints.tightFor(height: 44),
        isDense: true,
        filled: false,
        contentPadding: const EdgeInsets.fromLTRB(0, 12, 10, 12),
        prefixIcon: Padding(
          padding: const EdgeInsets.only(left: 10, right: 6),
          child: MockIcon('search', size: 16, color: colors.textMuted),
        ),
        prefixIconConstraints: const BoxConstraints(minWidth: 32),
        border: border(colors.border),
        enabledBorder: border(colors.border),
        focusedBorder: border(colors.textMuted),
      ),
    );
  }
}

/// A value with a Copy button that reads Copied for a moment.
class CopyField extends StatefulWidget {
  const CopyField({super.key, required this.text, required this.label});

  final String text;
  final String label;

  @override
  State<CopyField> createState() => _CopyFieldState();
}

class _CopyFieldState extends State<CopyField> {
  bool _copied = false;
  Timer? _fade;

  @override
  void dispose() {
    _fade?.cancel();
    super.dispose();
  }

  Future<void> _copy() async {
    try {
      await Clipboard.setData(ClipboardData(text: widget.text));
    } catch (_) {
      return;
    }
    if (!mounted) return;
    _fade?.cancel();
    setState(() => _copied = true);
    _fade = Timer(const Duration(milliseconds: 1500), () {
      if (mounted) setState(() => _copied = false);
    });
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Container(
      padding: const EdgeInsets.only(left: 12),
      decoration: BoxDecoration(
        border: Border.all(color: colors.border),
        borderRadius: BorderRadius.circular(8),
      ),
      child: Row(
        children: [
          Expanded(
            child: Text(
              widget.text,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(fontFamily: 'Phone Mono', fontSize: 13),
            ),
          ),
          TextButton.icon(
            onPressed: _copy,
            icon: MockIcon(_copied ? 'check' : 'copy', size: 14),
            label: Semantics(
              label: widget.label,
              child: Text(_copied ? 'Copied' : 'Copy'),
            ),
          ),
        ],
      ),
    );
  }
}
