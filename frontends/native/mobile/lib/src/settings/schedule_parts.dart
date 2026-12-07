import 'dart:async';

import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'phone_settings_shell.dart' show PhoneSettingsCard;
import 'schedule_time.dart' show shortMonths, scheduleWeekdays;
import 'settings_widgets.dart' show PhoneSearchField;

/// "9:00", the way the rest of the app writes a time.
String clockLabel(int hour, int minute) =>
    '$hour:${minute.toString().padLeft(2, '0')}';

/// A zone's short name: Local for this phone's own zone, otherwise its city.
String zoneLabel(String zone, String? local) =>
    zone == local ? 'Local' : zone.split('/').last.replaceAll('_', ' ');

String _two(int value) => value.toString().padLeft(2, '0');

/// A day as a Once schedule writes it: 2026-11-03.
String dayKey(DateTime day) => '${day.year}-${_two(day.month)}-${_two(day.day)}';

/// The next 90 days, Today and Tomorrow first, then "Mon, Nov 3". A chosen
/// day outside them stays first, so a saved one still shows.
List<ScheduleOption<String>> dayOptions(DateTime? current, {DateTime? now}) {
  final today = now ?? DateTime.now();
  final days = [
    for (var index = 0; index < 90; index++)
      DateTime(today.year, today.month, today.day + index),
  ];
  String label(int index, DateTime day) => switch (index) {
    0 => 'Today',
    1 => 'Tomorrow',
    _ =>
      '${scheduleWeekdays[day.weekday % 7].$2}, '
          '${shortMonths[day.month - 1]} ${day.day}',
  };
  final options = [
    for (final (index, day) in days.indexed)
      ScheduleOption(value: dayKey(day), label: label(index, day)),
  ];
  if (current != null && !options.any((day) => day.value == dayKey(current))) {
    options.insert(
      0,
      ScheduleOption(value: dayKey(current), label: dayKey(current)),
    );
  }
  return options;
}

/// The label a day option shows, for the Day row.
String dayLabel(DateTime day, {DateTime? now}) => dayOptions(
  day,
  now: now,
).firstWhere((option) => option.value == dayKey(day)).label;

/// One choice in a picker sheet.
class ScheduleOption<T> {
  const ScheduleOption({required this.value, required this.label, this.hint});

  final T value;
  final String label;
  final String? hint;
}

/// A row that names a setting and shows its value; tapping it opens the
/// choices in a sheet.
class SchedulePickerRow extends StatelessWidget {
  const SchedulePickerRow({
    super.key,
    required this.label,
    required this.value,
    this.placeholder = 'Choose',
    this.invalid = false,
    required this.onTap,
  });

  final String label;
  final String? value;
  final String placeholder;
  final bool invalid;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final shown = value;
    return Semantics(
      container: true,
      button: true,
      label: '$label: ${shown ?? placeholder}',
      excludeSemantics: true,
      child: InkWell(
        onTap: onTap,
        hoverColor: colors.hover,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 50),
          child: Padding(
            padding: const EdgeInsets.fromLTRB(14, 0, 10, 0),
            child: Row(
              spacing: 12,
              children: [
                Text(
                  label,
                  style: TextStyle(
                    color: colors.textPrimary,
                    fontSize: 14,
                    fontWeight: FontWeight.w500,
                  ),
                ),
                Expanded(
                  child: Text(
                    shown ?? placeholder,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    textAlign: TextAlign.right,
                    style: TextStyle(
                      fontSize: 13,
                      color: invalid
                          ? colors.danger
                          : shown == null
                          ? colors.textMuted
                          : colors.textSecondary,
                    ),
                  ),
                ),
                MockIcon('right', size: 15, color: colors.textMuted),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// A row with its control at the end, or under its label with [wrap].
class ScheduleLine extends StatelessWidget {
  const ScheduleLine({
    super.key,
    required this.label,
    required this.child,
    this.wrap = false,
  });

  final String label;
  final Widget child;
  final bool wrap;

  @override
  Widget build(BuildContext context) {
    final title = Text(
      label,
      style: TextStyle(
        color: KantoColors.of(context).textPrimary,
        fontSize: 14,
        fontWeight: FontWeight.w500,
      ),
    );
    return ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 50),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(14, 6, 8, 6),
        child: wrap
            ? Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                spacing: 12,
                children: [title, child],
              )
            : Row(
                spacing: 12,
                children: [
                  Expanded(child: title),
                  child,
                ],
              ),
      ),
    );
  }
}

/// A segment that fills its row: equal buttons, the chosen one raised.
class ScheduleSegment<T> extends StatelessWidget {
  const ScheduleSegment({
    super.key,
    required this.label,
    required this.value,
    required this.options,
    required this.onChanged,
    this.fill = true,
    this.multiple = false,
    this.chosen = const {},
  });

  final String label;
  final T? value;
  final List<(T, String)> options;
  final ValueChanged<T> onChanged;

  /// Equal buttons across the row; otherwise each button fits its words.
  final bool fill;

  /// Any number can be on (Days); [chosen] holds them.
  final bool multiple;
  final Set<T> chosen;

  static const _dayNames = [
    'Sunday',
    'Monday',
    'Tuesday',
    'Wednesday',
    'Thursday',
    'Friday',
    'Saturday',
  ];

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    Widget button(int index, T option, String text) {
      final on = multiple ? chosen.contains(option) : value == option;
      final child = Semantics(
        label: multiple && options.length == 7 ? _dayNames[index] : null,
        button: true,
        inMutuallyExclusiveGroup: !multiple,
        checked: multiple ? null : on,
        toggled: multiple ? on : null,
        excludeSemantics: multiple && options.length == 7,
        child: TextButton(
          onPressed: () => onChanged(option),
          style: TextButton.styleFrom(
            minimumSize: const Size(0, 40),
            padding: const EdgeInsets.symmetric(horizontal: 9),
            tapTargetSize: MaterialTapTargetSize.shrinkWrap,
            foregroundColor: on ? colors.textPrimary : colors.textMuted,
            backgroundColor: on ? colors.selected : Colors.transparent,
            animationDuration: phoneMotionDuration(context, 150),
            textStyle: TextStyle(
              fontFamily: 'Phone Sans',
              fontSize: 13,
              fontWeight: multiple ? FontWeight.w500 : null,
            ),
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(6),
            ),
          ),
          child: Text(text, maxLines: 1, overflow: TextOverflow.ellipsis),
        ),
      );
      return fill ? Expanded(child: child) : child;
    }

    return Semantics(
      container: true,
      label: label,
      child: Container(
        padding: const EdgeInsets.all(2),
        decoration: BoxDecoration(
          color: colors.raised,
          borderRadius: BorderRadius.circular(8),
        ),
        child: Row(
          mainAxisSize: fill ? MainAxisSize.max : MainAxisSize.min,
          children: [
            for (final (index, (option, text)) in options.indexed)
              button(index, option, text),
          ],
        ),
      ),
    );
  }
}

/// − value +, the schedule limits' stepper. With [steps] it walks a ladder of
/// friendly values; a saved value off the ladder steps to its neighbours.
class ScheduleStepper extends StatelessWidget {
  const ScheduleStepper({
    super.key,
    required this.label,
    required this.value,
    required this.onChanged,
    this.steps,
    this.min = 0,
    this.max,
    this.format,
  });

  final String label;
  final int value;
  final ValueChanged<int> onChanged;
  final List<int>? steps;
  final int min;
  final int? max;
  final String Function(int value)? format;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final ladder = steps;
    final lower = ladder == null
        ? value - 1
        : ladder.reversed.where((step) => step < value).firstOrNull;
    final higher = ladder == null
        ? value + 1
        : ladder.where((step) => step > value).firstOrNull;
    Widget step(String icon, String name, int? next) {
      final enabled =
          next != null && next >= min && (max == null || next <= max!);
      return Semantics(
        container: true,
        button: true,
        enabled: enabled,
        label: '$name ${label.toLowerCase()}',
        excludeSemantics: true,
        child: InkWell(
          borderRadius: BorderRadius.circular(10),
          hoverColor: colors.hover,
          onTap: enabled ? () => onChanged(next) : null,
          child: SizedBox.square(
            dimension: 44,
            child: Center(
              child: MockIcon(
                icon,
                size: 15,
                color: enabled ? colors.textSecondary : colors.textMuted,
              ),
            ),
          ),
        ),
      );
    }

    return Semantics(
      container: true,
      label: label,
      child: Container(
        height: 44,
        decoration: BoxDecoration(
          color: colors.raised,
          borderRadius: BorderRadius.circular(10),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            step('minus', 'Fewer', lower),
            ConstrainedBox(
              constraints: const BoxConstraints(minWidth: 56),
              child: Semantics(
                liveRegion: true,
                child: Text(
                  format?.call(value) ?? '$value',
                  textAlign: TextAlign.center,
                  style: TextStyle(
                    color: colors.textPrimary,
                    fontSize: 14,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
              ),
            ),
            step('plus', 'More', higher),
          ],
        ),
      ),
    );
  }
}

/// One of a few choices, each with a line about it and a radio at the end.
class ScheduleChoiceRow extends StatelessWidget {
  const ScheduleChoiceRow({
    super.key,
    required this.title,
    required this.on,
    required this.onTap,
    this.icon,
    this.description,
  });

  final String title;
  final bool on;
  final VoidCallback? onTap;
  final String? icon;
  final String? description;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Semantics(
      inMutuallyExclusiveGroup: true,
      checked: on,
      button: true,
      enabled: onTap != null,
      child: Opacity(
        opacity: onTap == null ? .45 : 1,
        child: InkWell(
          onTap: onTap,
          hoverColor: colors.hover,
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 50),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 9),
              child: Row(
                spacing: 12,
                children: [
                  if (icon case final icon?)
                    Container(
                      width: 30,
                      height: 30,
                      decoration: BoxDecoration(
                        color: colors.raised,
                        borderRadius: BorderRadius.circular(8),
                      ),
                      child: Center(
                        child: MockIcon(
                          icon,
                          size: 16,
                          color: colors.textPrimary,
                        ),
                      ),
                    ),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      spacing: 1,
                      children: [
                        Text(
                          title,
                          style: TextStyle(
                            color: colors.textPrimary,
                            fontSize: 14,
                            fontWeight: FontWeight.w500,
                          ),
                        ),
                        if (description case final description?)
                          Text(
                            description,
                            style: TextStyle(
                              color: colors.textMuted,
                              fontSize: 12,
                              height: 1.45,
                            ),
                          ),
                      ],
                    ),
                  ),
                  AnimatedContainer(
                    duration: phoneMotionDuration(context, 150),
                    width: 16,
                    height: 16,
                    decoration: BoxDecoration(
                      shape: BoxShape.circle,
                      border: Border.all(
                        color: on ? colors.textPrimary : colors.textMuted,
                        width: on ? 5 : 1.5,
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

/// The schedule editor's sheet: a grabber, the title with a close button,
/// then [body]. It slides up over 280ms and down over 200ms.
Future<T?> showScheduleSheet<T>({
  required BuildContext context,
  required String title,
  required Widget Function(BuildContext sheet) body,
}) {
  final colors = KantoColors.of(context);
  return showPhoneSheet<T>(
    context: context,
    milliseconds: 280,
    reverseMilliseconds: 200,
    curve: phoneDrawerEase,
    backgroundColor: colors.panel,
    barrierColor: const Color(0x73000000),
    builder: (sheet) => SafeArea(
      top: false,
      child: ConstrainedBox(
        constraints: BoxConstraints(
          maxHeight: MediaQuery.sizeOf(sheet).height * .8,
        ),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(12, 0, 12, 12),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Center(
                child: Container(
                  width: 36,
                  height: 4,
                  margin: const EdgeInsets.fromLTRB(0, 8, 0, 4),
                  decoration: BoxDecoration(
                    color: colors.border,
                    borderRadius: BorderRadius.circular(2),
                  ),
                ),
              ),
              Padding(
                padding: const EdgeInsets.fromLTRB(4, 0, 0, 6),
                child: Row(
                  spacing: 12,
                  children: [
                    Expanded(
                      child: Semantics(
                        header: true,
                        child: Text(
                          title,
                          style: TextStyle(
                            color: colors.textPrimary,
                            fontSize: 15,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                    ),
                    SizedBox.square(
                      dimension: 30,
                      child: IconButton(
                        tooltip: 'Close',
                        padding: EdgeInsets.zero,
                        onPressed: () => Navigator.of(sheet).pop(),
                        icon: MockIcon('x', size: 16, color: colors.textMuted),
                      ),
                    ),
                  ],
                ),
              ),
              Flexible(child: body(sheet)),
            ],
          ),
        ),
      ),
    ),
  );
}

/// A picker row's choices in a sheet; picking one closes it.
Future<void> showSchedulePicker<T>({
  required BuildContext context,
  required String title,
  required List<ScheduleOption<T>> options,
  required T? selected,
  required ValueChanged<T> onPick,
  bool searchable = false,
  String empty = 'No matches',
}) => showScheduleSheet<void>(
  context: context,
  title: title,
  body: (sheet) => _OptionList<T>(
    label: title,
    options: options,
    selected: selected,
    searchable: searchable,
    empty: empty,
    onPick: (value) {
      Navigator.of(sheet).pop();
      onPick(value);
    },
  ),
);

class _OptionList<T> extends StatefulWidget {
  const _OptionList({
    required this.label,
    required this.options,
    required this.selected,
    required this.searchable,
    required this.empty,
    required this.onPick,
  });

  final String label;
  final List<ScheduleOption<T>> options;
  final T? selected;
  final bool searchable;
  final String empty;
  final ValueChanged<T> onPick;

  @override
  State<_OptionList<T>> createState() => _OptionListState<T>();
}

class _OptionListState<T> extends State<_OptionList<T>> {
  // The list opens scrolled to the chosen option, two rows above it showing.
  late final _scroll = ScrollController(
    initialScrollOffset: 49.0 * _rowsAbove(),
  );

  int _rowsAbove() {
    final at = widget.options.indexWhere(
      (option) => option.value == widget.selected,
    );
    return at < 2 ? 0 : at - 2;
  }
  String _query = '';

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final words = _query.trim().toLowerCase();
    final shown = words.isEmpty
        ? widget.options
        : [
            for (final option in widget.options)
              if ('${option.label} ${option.hint ?? ''}'.toLowerCase().contains(
                words,
              ))
                option,
          ];
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (widget.searchable)
          Padding(
            padding: const EdgeInsets.only(bottom: 6),
            child: PhoneSearchField(
              hint: 'Search',
              onChanged: (value) => setState(() => _query = value),
            ),
          ),
        Flexible(
          child: ScheduleOptionRows<T>(
            options: shown,
            selected: widget.selected,
            empty: widget.empty,
            controller: _scroll,
            onPick: widget.onPick,
          ),
        ),
      ],
    );
  }
}

/// The rows of a sheet's choices, with a check on the chosen one.
class ScheduleOptionRows<T> extends StatelessWidget {
  const ScheduleOptionRows({
    super.key,
    required this.options,
    required this.selected,
    required this.onPick,
    this.empty = 'No matches',
    this.controller,
  });

  final List<ScheduleOption<T>> options;
  final T? selected;
  final ValueChanged<T> onPick;
  final String empty;
  final ScrollController? controller;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    if (options.isEmpty) {
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 12),
        child: Text(
          empty,
          style: TextStyle(color: colors.textMuted, fontSize: 13),
        ),
      );
    }
    return ListView.separated(
      controller: controller,
      shrinkWrap: true,
      padding: EdgeInsets.zero,
      itemCount: options.length,
      separatorBuilder: (_, _) => const SizedBox(height: 1),
      itemBuilder: (context, index) {
        final option = options[index];
        final on = option.value == selected;
        return Semantics(
          selected: on,
          button: true,
          child: InkWell(
            borderRadius: BorderRadius.circular(10),
            hoverColor: colors.hover,
            onTap: () => onPick(option.value),
            child: ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 48),
              child: Padding(
                padding: const EdgeInsets.symmetric(
                  horizontal: 12,
                  vertical: 8,
                ),
                child: Row(
                  spacing: 10,
                  children: [
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text(
                            option.label,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(
                              color: colors.textPrimary,
                              fontSize: 14,
                            ),
                          ),
                          if (option.hint case final hint?)
                            Text(
                              hint,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: TextStyle(
                                color: colors.textMuted,
                                fontSize: 12,
                              ),
                            ),
                        ],
                      ),
                    ),
                    if (on)
                      MockIcon('check', size: 16, color: colors.textPrimary),
                  ],
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}

/// Every zone the sheet offers: this phone's own first, then UTC, then the
/// rest by name.
List<String> scheduleZoneNames(api.ScheduleZones zones) => [
  ?zones.local,
  if (zones.local != 'UTC') 'UTC',
  for (final name in zones.zones)
    if (name != zones.local && name != 'UTC') name,
];

/// The time sheet: an hour wheel and a minute wheel, the zone behind one row,
/// and Done. [zoneFirst] opens it on the zone list (the Time zone row).
Future<void> showScheduleTimeSheet({
  required BuildContext context,
  required int hour,
  required int minute,
  required String zone,
  required api.ScheduleZones zones,
  required void Function(int hour, int minute) onTime,
  required ValueChanged<String> onZone,
  bool zoneFirst = false,
}) => showScheduleSheet<void>(
  context: context,
  title: zoneFirst ? 'Time zone' : 'Time',
  body: (sheet) => ScheduleTimeSheet(
    hour: hour,
    minute: minute,
    zone: zone,
    zones: zones,
    zoneFirst: zoneFirst,
    onTime: onTime,
    onZone: onZone,
    onDone: () => Navigator.of(sheet).pop(),
  ),
);

class ScheduleTimeSheet extends StatefulWidget {
  const ScheduleTimeSheet({
    super.key,
    required this.hour,
    required this.minute,
    required this.zone,
    required this.zones,
    required this.onTime,
    required this.onZone,
    required this.onDone,
    this.zoneFirst = false,
  });

  final int hour;
  final int minute;
  final String zone;
  final api.ScheduleZones zones;
  final void Function(int hour, int minute) onTime;
  final ValueChanged<String> onZone;
  final VoidCallback onDone;
  final bool zoneFirst;

  @override
  State<ScheduleTimeSheet> createState() => _ScheduleTimeSheetState();
}

class _ScheduleTimeSheetState extends State<ScheduleTimeSheet> {
  late int _hour = widget.hour;
  late int _minute = widget.minute;
  late String _zone = widget.zone;
  late bool _zoneView = widget.zoneFirst;
  String _query = '';

  static final _hours = [for (var hour = 0; hour < 24; hour++) hour];

  List<int> get _minutes => {
    for (var step = 0; step < 12; step++) step * 5,
    _minute,
  }.toList()..sort();

  void _set(int hour, int minute) {
    if (hour == _hour && minute == _minute) return;
    setState(() {
      _hour = hour;
      _minute = minute;
    });
    widget.onTime(hour, minute);
  }

  @override
  Widget build(BuildContext context) =>
      _zoneView ? _zones(context) : _time(context);

  Widget _time(BuildContext context) {
    final colors = KantoColors.of(context);
    final minutes = _minutes;
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 8,
      children: [
        SizedBox(
          height: 220,
          child: Stack(
            children: [
              Positioned(
                top: 88,
                left: 0,
                right: 0,
                height: 44,
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    color: colors.hover,
                    borderRadius: BorderRadius.circular(10),
                  ),
                ),
              ),
              Row(
                children: [
                  Expanded(
                    child: ScheduleWheel(
                      label: 'Hour',
                      values: _hours,
                      at: _hours.indexOf(_hour),
                      text: (value) => '$value',
                      onPick: (value) => _set(value, _minute),
                    ),
                  ),
                  Expanded(
                    child: ScheduleWheel(
                      label: 'Minute',
                      values: minutes,
                      at: minutes.indexOf(_minute),
                      text: _two,
                      onPick: (value) => _set(_hour, value),
                    ),
                  ),
                ],
              ),
            ],
          ),
        ),
        PhoneSettingsCard(
          children: [
            SchedulePickerRow(
              label: 'Time zone',
              value: zoneLabel(_zone, widget.zones.local),
              onTap: () => setState(() {
                _query = '';
                _zoneView = true;
              }),
            ),
          ],
        ),
        FilledButton(
          style: FilledButton.styleFrom(minimumSize: const Size(0, 44)),
          onPressed: widget.onDone,
          child: const Text('Done'),
        ),
      ],
    );
  }

  Widget _zones(BuildContext context) {
    final colors = KantoColors.of(context);
    final local = widget.zones.local;
    final words = _query.trim().toLowerCase();
    final names = [
      for (final name in scheduleZoneNames(widget.zones))
        if (words.isEmpty ||
            name.toLowerCase().replaceAll('_', ' ').contains(words))
          name,
    ];
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.only(bottom: 4),
          child: Row(
            spacing: 4,
            children: [
              IconButton(
                tooltip: 'Back to time',
                onPressed: () => setState(() => _zoneView = false),
                icon: MockIcon('back', size: 16, color: colors.textSecondary),
              ),
              Text(
                'Time zone',
                style: TextStyle(
                  color: colors.textPrimary,
                  fontSize: 13,
                  fontWeight: FontWeight.w500,
                ),
              ),
            ],
          ),
        ),
        Padding(
          padding: const EdgeInsets.only(bottom: 6),
          child: PhoneSearchField(
            hint: 'Search cities',
            onChanged: (value) => setState(() => _query = value),
          ),
        ),
        Flexible(
          child: ScheduleOptionRows<String>(
            options: [
              for (final name in names)
                ScheduleOption(
                  value: name,
                  label: name == local ? 'Local time' : zoneLabel(name, null),
                  hint: name.replaceAll('_', ' '),
                ),
            ],
            selected: _zone,
            onPick: (name) {
              setState(() {
                _zone = name;
                _zoneView = false;
              });
              widget.onZone(name);
            },
          ),
        ),
      ],
    );
  }
}

/// One wheel of the time sheet: rows 44 high that snap into the middle band.
/// A pick settles 90ms after the wheel stops; tapping a row picks it.
class ScheduleWheel extends StatefulWidget {
  const ScheduleWheel({
    super.key,
    required this.label,
    required this.values,
    required this.at,
    required this.text,
    required this.onPick,
  });

  final String label;
  final List<int> values;
  final int at;
  final String Function(int value) text;
  final ValueChanged<int> onPick;

  @override
  State<ScheduleWheel> createState() => _ScheduleWheelState();
}

class _ScheduleWheelState extends State<ScheduleWheel> {
  late final _controller = FixedExtentScrollController(initialItem: widget.at);
  Timer? _settle;

  @override
  void didUpdateWidget(ScheduleWheel oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!_controller.hasClients || _controller.selectedItem == widget.at) {
      return;
    }
    // The minute list gains or loses the odd minute: the rows moved, so the
    // wheel jumps. Otherwise it turns to the picked row.
    if (oldWidget.values.length != widget.values.length) {
      _controller.jumpToItem(widget.at);
    } else {
      _controller.animateToItem(
        widget.at,
        duration: phoneMotionDuration(context, 200),
        curve: phoneEaseOut,
      );
    }
  }

  @override
  void dispose() {
    _settle?.cancel();
    _controller.dispose();
    super.dispose();
  }

  void _pick(int index) {
    final at = index.clamp(0, widget.values.length - 1);
    if (at != widget.at) widget.onPick(widget.values[at]);
  }

  void _step(int by) {
    final at = (widget.at + by).clamp(0, widget.values.length - 1);
    _pick(at);
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final at = widget.at;
    return Semantics(
      label: widget.label,
      value: widget.text(widget.values[at]),
      increasedValue: at + 1 < widget.values.length
          ? widget.text(widget.values[at + 1])
          : null,
      decreasedValue: at > 0 ? widget.text(widget.values[at - 1]) : null,
      onIncrease: at + 1 < widget.values.length ? () => _step(1) : null,
      onDecrease: at > 0 ? () => _step(-1) : null,
      child: ShaderMask(
        blendMode: BlendMode.dstIn,
        shaderCallback: (bounds) => const LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [
            Colors.transparent,
            Colors.black,
            Colors.black,
            Colors.transparent,
          ],
          stops: [0, .35, .65, 1],
        ).createShader(bounds),
        child: NotificationListener<ScrollNotification>(
          onNotification: (notification) {
            if (notification is ScrollEndNotification) {
              _settle?.cancel();
              _settle = Timer(const Duration(milliseconds: 90), () {
                if (mounted && _controller.hasClients) {
                  _pick(_controller.selectedItem);
                }
              });
            } else if (notification is ScrollStartNotification) {
              _settle?.cancel();
            }
            return false;
          },
          child: ListWheelScrollView.useDelegate(
            controller: _controller,
            itemExtent: 44,
            diameterRatio: 1000,
            physics: const FixedExtentScrollPhysics(),
            childDelegate: ListWheelChildBuilderDelegate(
              childCount: widget.values.length,
              builder: (context, index) {
                final on = index == at;
                return GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onTap: () => _pick(index),
                  child: Center(
                    child: Text(
                      widget.text(widget.values[index]),
                      style: TextStyle(
                        fontSize: 17,
                        fontFeatures: const [FontFeature.tabularFigures()],
                        color: on ? colors.textPrimary : colors.textMuted,
                        fontWeight: on ? FontWeight.w600 : FontWeight.w400,
                      ),
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      ),
    );
  }
}
