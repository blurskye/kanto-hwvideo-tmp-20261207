import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import 'phone_settings_detail.dart' show PhoneSettingsTile;
import 'settings_widgets.dart' show PhoneField;

/// A phone settings picker. In a form it is the mock's Field: the label above
/// a 44 high outlined trigger with the value and a chevron. With [row] it is
/// the mock's value row instead (`Label  Value ›`), for a card. Either opens
/// a titled sheet of choices with the current one checked.
class PhoneSettingsDropdown<T extends Object> extends StatelessWidget {
  const PhoneSettingsDropdown({
    super.key,
    required this.items,
    required this.onChanged,
    this.initialValue,
    this.uncontrolled = false,
    this.decoration = const InputDecoration(),
    this.title,
    this.hint,
    this.validator,
    this.searchable = false,
    this.row = false,
    this.icon,
    this.subtitle,
    this.trailing,
  });

  final List<DropdownMenuItem<T>> items;
  final ValueChanged<T?>? onChanged;
  final T? initialValue;
  final bool uncontrolled;

  /// Its labelText is the field's label; its helper and error lines show
  /// under the control.
  final InputDecoration decoration;

  /// The sheet's title, and the label when [decoration] has none.
  final String? title;
  final Widget? hint;
  final FormFieldValidator<T>? validator;
  final bool searchable;

  /// Draw a value row for a card instead of a field.
  final bool row;

  /// The value row's icon tile (a MockIcon name).
  final String? icon;

  /// A value row's muted line and end widget (the mock's job row: a switch,
  /// the picked model under the name). With [trailing] the value is not
  /// repeated at the end.
  final String? subtitle;
  final Widget? trailing;

  String get _label => decoration.labelText ?? title ?? '';

  @override
  Widget build(BuildContext context) => FormField<T>(
    key: ValueKey(initialValue),
    initialValue: initialValue,
    validator: validator,
    builder: (field) {
      final colors = KantoColors.of(context);
      final selectedValue = uncontrolled ? field.value : initialValue;
      final selected = items
          .where((item) => item.value == selectedValue)
          .firstOrNull;
      final enabled =
          onChanged != null &&
          items.any((item) => item.enabled && item.value != null);
      Future<void> open() async {
        final value = await showGrabberSheet<T>(
          context,
          builder: (_) => _OptionsSheet<T>(
            title: title ?? _label,
            items: items,
            value: selectedValue,
            searchable: searchable,
          ),
        );
        if (value == null || !field.mounted) return;
        if (uncontrolled) field.didChange(value);
        onChanged!(value);
      }

      final valueText = selected == null ? null : _plain(selected.child);
      if (row) {
        return Semantics(
          button: true,
          enabled: enabled,
          label: _label,
          child: PhoneSettingsTile(
            title: _label,
            subtitle: subtitle,
            iconWidget: icon == null ? null : MockIcon(icon!, size: 14.4),
            value: trailing != null
                ? null
                : valueText ?? (hint == null ? null : _plain(hint!)),
            trailing: trailing,
            chevron: true,
            onTap: enabled ? open : null,
          ),
        );
      }
      final error = field.errorText ?? decoration.errorText;
      final trigger = Semantics(
        button: true,
        enabled: enabled,
        label: _label,
        child: InkWell(
          onTap: enabled ? open : null,
          borderRadius: BorderRadius.circular(10.8),
          splashFactory: NoSplash.splashFactory,
          highlightColor: colors.hover,
          child: Container(
            constraints: const BoxConstraints(minHeight: 44),
            padding: const EdgeInsets.symmetric(horizontal: 10.8),
            decoration: BoxDecoration(
              border: Border.all(
                color: colors.border,
              ),
              borderRadius: BorderRadius.circular(10.8),
            ),
            child: Row(
              children: [
                Expanded(
                  child: DefaultTextStyle.merge(
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      color: enabled && selected != null
                          ? colors.textPrimary
                          : colors.textMuted,
                      fontSize: 13.5,
                    ),
                    child: selected?.child ?? hint ?? const SizedBox.shrink(),
                  ),
                ),
                const SizedBox(width: 7.2),
                MockIcon('chevron', size: 14.4, color: colors.textMuted),
              ],
            ),
          ),
        ),
      );
      final body = Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          trigger,
          if (error != null)
            Padding(
              padding: const EdgeInsets.only(top: 5.4),
              child: Text(
                error,
                style: TextStyle(color: colors.textSecondary, fontSize: 10.8),
              ),
            )
          else if (decoration.helperText case final helper?)
            Padding(
              padding: const EdgeInsets.only(top: 5.4),
              child: Text(
                helper,
                style: TextStyle(color: colors.textMuted, fontSize: 12),
              ),
            ),
        ],
      );
      return _label.isEmpty ? body : PhoneField(label: _label, child: body);
    },
  );
}

/// The words a choice shows, for value rows and search.
String? _plain(Widget child) => switch (child) {
  Text(:final data?) => data,
  Text(:final textSpan?) => textSpan.toPlainText(),
  _ => null,
};

class _OptionsSheet<T extends Object> extends StatefulWidget {
  const _OptionsSheet({
    required this.title,
    required this.items,
    required this.value,
    required this.searchable,
  });

  final String title;
  final List<DropdownMenuItem<T>> items;
  final T? value;
  final bool searchable;

  @override
  State<_OptionsSheet<T>> createState() => _OptionsSheetState<T>();
}

class _OptionsSheetState<T extends Object> extends State<_OptionsSheet<T>> {
  final _selectedRow = GlobalKey();
  String _query = '';

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (_selectedRow.currentContext case final context?) {
        Scrollable.ensureVisible(context, alignment: .5);
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final items = widget.items.where((item) {
      final text = _plain(item.child);
      return _query.isEmpty || (text?.toLowerCase().contains(_query) ?? false);
    }).toList();
    final keyboard = MediaQuery.viewInsetsOf(context).bottom;
    return Padding(
      padding: EdgeInsets.only(bottom: keyboard),
      child: Semantics(
        scopesRoute: true,
        namesRoute: true,
        explicitChildNodes: true,
        label: widget.title,
        child: GrabberSheetBody(
          children: [
            if (widget.title.isNotEmpty) PhoneSheetTitle(widget.title),
            if (widget.searchable)
              Padding(
                padding: const EdgeInsets.only(bottom: 7.2),
                child: TextField(
                  style: TextStyle(color: colors.textPrimary, fontSize: 13.5),
                  decoration: InputDecoration(
                    hintText: 'Search…',
                    isDense: true,
                    constraints: const BoxConstraints(minHeight: 44),
                    prefixIcon: Padding(
                      padding: const EdgeInsets.only(left: 10, right: 6),
                      child: MockIcon(
                        'search',
                        size: 15,
                        color: colors.textMuted,
                      ),
                    ),
                    prefixIconConstraints: const BoxConstraints(minWidth: 32),
                    border: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(10.8),
                      borderSide: BorderSide(color: colors.border),
                    ),
                    enabledBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(10.8),
                      borderSide: BorderSide(color: colors.border),
                    ),
                  ),
                  onChanged: (value) =>
                      setState(() => _query = value.trim().toLowerCase()),
                ),
              ),
            if (items.isEmpty)
              Padding(
                padding: const EdgeInsets.all(10.8),
                child: Text(
                  'No options found.',
                  style: TextStyle(color: colors.textMuted, fontSize: 12.6),
                ),
              ),
            for (final item in items)
              KeyedSubtree(
                key: item.value == widget.value ? _selectedRow : null,
                child: _row(context, item, item.value == widget.value),
              ),
          ],
        ),
      ),
    );
  }
}

Widget _row<T extends Object>(
  BuildContext context,
  DropdownMenuItem<T> item,
  bool selected,
) {
  final onTap = item.enabled && item.value != null
      ? () => Navigator.of(context).pop(item.value)
      : null;
  final label = _plain(item.child);
  return label != null
      ? PhoneSheetRow(label: label, selected: selected, onTap: onTap)
      : _WidgetRow(selected: selected, onTap: onTap, child: item.child);
}

/// A sheet row for a choice drawn as its own widget.
class _WidgetRow extends StatelessWidget {
  const _WidgetRow({
    required this.selected,
    required this.onTap,
    required this.child,
  });

  final bool selected;
  final VoidCallback? onTap;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Semantics(
      button: true,
      selected: selected,
      child: InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(12.6),
        splashFactory: NoSplash.splashFactory,
        highlightColor: colors.hover,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: Padding(
            padding: const EdgeInsets.symmetric(
              horizontal: 10.8,
              vertical: 5.4,
            ),
            child: Row(
              children: [
                Expanded(
                  child: DefaultTextStyle.merge(
                    style: TextStyle(
                      color: onTap == null
                          ? colors.textMuted
                          : colors.textPrimary,
                      fontSize: 13.5,
                    ),
                    child: child,
                  ),
                ),
                if (selected)
                  MockIcon('check', size: 14.4, color: colors.textPrimary),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
