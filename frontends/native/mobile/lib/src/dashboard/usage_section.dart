// The dashboard's Usage section: one line per account with the limit that
// runs out first (the rest are in its sheet), then what the last seven days
// cost at API prices, split by provider, with a usual day as a line. After the
// mock's PhoneDashboard Usage section.
import 'dart:math' as math;

import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/material.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../color_tokens.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../saved_resets.dart';
import '../settings/schedule_time.dart' show dayAndTime;
import 'dashboard_board.dart';
import 'dashboard_style.dart';
import 'timeline.dart' show localTime;

/// How a limit stands: fine, nearly used, or used up.
enum UsageLevel { ok, low, out }

UsageLevel levelOf(int left) => left <= 0
    ? UsageLevel.out
    : left <= 10
    ? UsageLevel.low
    : UsageLevel.ok;

/// A pay-as-you-go balance under this many units reads low.
const _lowBalance = 5.0;

typedef AccountLine = ({
  String figure,
  int? fill,
  UsageLevel level,
  String note,
});

/// An account's figure, meter fill and the line under the figure.
AccountLine accountLine(api.DashboardAccount account, int now, int? offset) {
  final limit = account.limits.firstOrNull;
  if (limit != null) {
    final reset = limit.resetAt;
    return (
      figure: '${limit.left}%',
      fill: limit.left,
      level: levelOf(limit.left),
      note: [
        limit.label,
        if (reset != null) 'resets ${resetText(reset, now, offset)}',
      ].join(' · '),
    );
  }
  return switch (account.spend) {
    api.DashboardSpend_Budget(
      :final left,
      :final limit,
      :final currency,
      :final period,
    ) =>
      (
        figure: money(left, currency),
        fill: (left / limit * 100).round().clamp(0, 100),
        level: levelOf((left / limit * 100).round()),
        note: [
          'of ${money(limit, currency)}',
          ?period,
        ].join(' '),
      ),
    api.DashboardSpend_Balance(:final left, :final currency) => (
      figure: money(math.max(0.0, left), currency),
      fill: null,
      level: left <= 0
          ? UsageLevel.out
          : left < _lowBalance
          ? UsageLevel.low
          : UsageLevel.ok,
      note: 'Pay as you go',
    ),
    null => (figure: '', fill: null, level: UsageLevel.ok, note: ''),
  };
}

/// "$1,234.50", or "12.00 EUR" in another currency.
String money(double value, String currency) {
  final fixed = value.toStringAsFixed(2);
  final dot = fixed.indexOf('.');
  final whole = fixed.substring(0, dot);
  final grouped = whole.replaceAllMapped(
    RegExp(r'\B(?=(\d{3})+(?!\d))'),
    (_) => ',',
  );
  final text = '$grouped${fixed.substring(dot)}';
  return currency == 'USD' ? '\$$text' : '$text $currency';
}

/// Millionths of a dollar at API prices; a sliver reads "<$0.01".
String usd(int millionths) {
  final value = millionths / 1000000;
  return value > 0 && value < .01 ? '<\$0.01' : money(value, 'USD');
}

/// "1.2M", "34.5K", "812".
String compact(int value) => value >= 1000000000
    ? '${(value / 1000000000).toStringAsFixed(1)}B'
    : value >= 1000000
    ? '${(value / 1000000).toStringAsFixed(1)}M'
    : value >= 1000
    ? '${(value / 1000).toStringAsFixed(1)}K'
    : '$value';

const _weekdays = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
const _months = [
  'Jan',
  'Feb',
  'Mar',
  'Apr',
  'May',
  'Jun',
  'Jul',
  'Aug',
  'Sep',
  'Oct',
  'Nov',
  'Dec',
];

/// When a limit starts over: "now", "in 42m", "in 3h 20m", then the day and
/// time ("Thu 9:00"), then the date ("Nov 21").
String resetText(int at, int now, int? offset) {
  final gap = at - now;
  if (gap <= 60) return 'now';
  if (gap < 3600) return 'in ${gap ~/ 60}m';
  if (gap < 86400) {
    final minutes = gap % 3600 ~/ 60;
    return 'in ${gap ~/ 3600}h${minutes > 0 ? ' ${minutes}m' : ''}';
  }
  final date = localTime(at * 1000, offset);
  if (gap < 7 * 86400) {
    final minutes = '${date.minute}'.padLeft(2, '0');
    return '${_weekdays[date.weekday - 1]} ${date.hour}:$minutes';
  }
  return '${_months[date.month - 1]} ${date.day}';
}

/// One day in the Used card across every machine.
typedef UsedDay = ({
  int start,
  int cost,
  int byNow,
  int? tokens,
  List<({String id, String name, int cost})> parts,
});

/// The machines' weeks added up day by day; providers in the same order every
/// day, the biggest over the week first. Null until a week is read.
List<UsedDay>? usedWeek(List<MachineBoard> machines, int today) {
  final weeks = [
    for (final machine in machines)
      if (machine.weekFor == today && machine.week != null) machine.week!,
  ];
  if (weeks.isEmpty) return null;
  final totals = <String, int>{};
  final names = <String, String>{};
  for (final week in weeks) {
    for (final day in week) {
      for (final part in day.parts) {
        totals[part.providerId] = (totals[part.providerId] ?? 0) + part.cost;
        names[part.providerId] = part.name;
      }
    }
  }
  final providers = totals.keys.toList()
    ..sort((a, b) {
      final order = totals[b]!.compareTo(totals[a]!);
      return order != 0 ? order : a.compareTo(b);
    });
  final longest = weeks.map((week) => week.length).reduce(math.max);
  return [
    for (var index = 0; index < longest; index++)
      _addUp(
        [
          for (final week in weeks)
            if (index < week.length) week[index],
        ],
        providers,
        names,
      ),
  ];
}

UsedDay _addUp(
  List<api.UsedDay> days,
  List<String> providers,
  Map<String, String> names,
) {
  int? tokens;
  for (final day in days) {
    final more = day.tokens;
    if (more != null) tokens = (tokens ?? 0) + more;
  }
  return (
    start: days.first.startsAt,
    cost: days.fold(0, (sum, day) => sum + day.cost),
    byNow: days.fold(0, (sum, day) => sum + day.byNow),
    tokens: tokens,
    parts: [
      for (final id in providers)
        (
          id: id,
          name: names[id]!,
          cost: days.fold(
            0,
            (sum, day) =>
                sum +
                day.parts
                    .where((part) => part.providerId == id)
                    .fold(0, (sum, part) => sum + part.cost),
          ),
        ),
    ],
  );
}

/// A usual day: the mean of the earlier days that had any use (`byNow`: up to
/// this time of day). Null when there is nothing to compare with.
double? usualDay(List<UsedDay> days, {bool byNow = false}) {
  final earlier = days
      .take(math.max(0, days.length - 1))
      .where((day) => day.cost > 0)
      .toList();
  if (earlier.isEmpty) return null;
  final sum = earlier.fold(
    0,
    (sum, day) => sum + (byNow ? day.byNow : day.cost),
  );
  return sum / earlier.length;
}

/// Today so far against a usual day by this time, in plain words; empty when
/// there is no usual day yet.
String versusUsual(int cost, double? usualByNow) {
  if (usualByNow == null || usualByNow <= 0) return '';
  final change = ((cost - usualByNow) / usualByNow * 100).round();
  if (change.abs() < 10) return 'About usual for this time';
  return '${change.abs()}% ${change > 0 ? 'more' : 'less'} than usual by now';
}

/// A provider's series colour, by its place in the week.
Color seriesColor(BuildContext context, int index) {
  final dark = Theme.of(context).brightness == Brightness.dark;
  return switch (index) {
    0 => dark ? const Color(0xff3987e5) : const Color(0xff2a78d6),
    1 => dark ? const Color(0xff8e6bd8) : const Color(0xff7a56c9),
    2 => dark ? const Color(0xff199e70) : const Color(0xff1baf7a),
    _ => dark ? const Color(0xffd55181) : const Color(0xffd8578c),
  };
}

typedef AccountTap =
    void Function(MachineBoard machine, api.DashboardAccount account);

/// The Usage section's rows: the accounts, then the Used card. Empty until
/// something is read.
List<Widget> usageSection(
  BuildContext context, {
  required List<MachineBoard> machines,
  required int now,
  required int today,
  required int? offset,
  required AccountTap onAccount,
  required void Function(MachineBoard machine) onConnect,
  required VoidCallback onUsed,
}) {
  final colors = KantoColors.of(context);
  final read = machines.where((machine) => machine.usage != null).toList();
  final week = usedWeek(machines, today);
  final used = week != null && week.any((day) => day.cost > 0);
  if (read.isEmpty && !used) return const [];
  final rows = [
    for (final machine in read)
      for (final account in machine.usage!.accounts) (machine, account),
  ];
  final everyRead = read.length == machines.length;
  return [
    Padding(
      padding: const EdgeInsets.fromLTRB(gutter, 18, gutter, 7.2),
      child: Semantics(
        header: true,
        child: Text(
          'Usage',
          // `.pd-title`, like the other sections.
          style: pdText(
            colors.textMuted,
            size: 11.7,
            weight: FontWeight.w600,
          ),
        ),
      ),
    ),
    if (rows.isNotEmpty)
      pdCard(context, [
        for (final (index, (machine, account)) in rows.indexed)
          _AccountRow(
            key: ValueKey((
              machine.summary.id,
              account.providerId,
              account.accountId,
            )),
            name: machines.length > 1
                ? '${account.name} · ${machine.label}'
                : account.name,
            account: account,
            line: accountLine(account, now, offset),
            border: index > 0,
            onPressed: () => onAccount(machine, account),
          ),
      ])
    else if (everyRead)
      pdCard(context, [
        _ConnectRow(
          label: read.any((machine) => machine.usage!.connected)
              ? 'These accounts don’t report a limit'
              : 'Connect an account',
          onPressed: () => onConnect(machines.first),
        ),
      ]),
    if (used) _UsedCard(week: week, offset: offset, onPressed: onUsed),
  ];
}

class _AccountRow extends StatelessWidget {
  const _AccountRow({
    super.key,
    required this.name,
    required this.account,
    required this.line,
    required this.border,
    required this.onPressed,
  });

  final String name;
  final api.DashboardAccount account;
  final AccountLine line;
  final bool border;
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final logo = account.logoSvg;
    final figureColor = switch (line.level) {
      UsageLevel.ok => colors.textPrimary,
      UsageLevel.low => colors.accent,
      UsageLevel.out => colors.danger,
    };
    return Semantics(
      button: true,
      label:
          '${[name, if (account.sub.isNotEmpty) account.sub].join(', ')}: '
          '${line.figure} left. ${line.note}',
      excludeSemantics: true,
      child: InkWell(
        onTap: onPressed,
        splashFactory: NoSplash.splashFactory,
        highlightColor: colors.hover,
        child: Container(
          constraints: const BoxConstraints(minHeight: touch + 6.4),
          padding: const EdgeInsets.fromLTRB(10.8, 9, 10.8, 9),
          decoration: border
              ? BoxDecoration(
                  border: Border(top: BorderSide(color: colors.border)),
                )
              : null,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                children: [
                  // `.pd-lead`: the provider's mark, no tile around it.
                  Container(
                    width: 25.2,
                    height: 25.2,
                    alignment: Alignment.center,
                    child: logo == null
                        ? null
                        : SvgPicture.string(
                            logo,
                            width: 16,
                            height: 16,
                            theme: SvgTheme(currentColor: colors.textSecondary),
                          ),
                  ),
                  const SizedBox(width: 10.8),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        _oneLine(
                          name,
                          pdText(colors.textPrimary, weight: FontWeight.w500),
                        ),
                        if (account.sub.isNotEmpty)
                          _oneLine(
                            account.sub,
                            pdText(colors.textMuted, size: 11.7),
                          ),
                      ],
                    ),
                  ),
                  const SizedBox(width: 10.8),
                  Column(
                    crossAxisAlignment: CrossAxisAlignment.end,
                    children: [
                      Text.rich(
                        TextSpan(
                          children: [
                            TextSpan(
                              text: line.figure,
                              style: pdText(
                                figureColor,
                                size: 15.3,
                                weight: FontWeight.w600,
                              ),
                            ),
                            const TextSpan(text: ' left'),
                          ],
                        ),
                        style: pdText(colors.textMuted, size: 10.8),
                      ),
                      if (line.note.isNotEmpty)
                        Text(
                          line.note,
                          style: pdText(colors.textSecondary, size: 10.8),
                        ),
                    ],
                  ),
                ],
              ),
              if (line.fill != null)
                Padding(
                  padding: const EdgeInsets.only(left: 35.8, top: 5.4),
                  child: Meter(fill: line.fill!, level: line.level),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

/// `.pd-meter`: what is left, draining; the accent when low, red when out.
class Meter extends StatelessWidget {
  const Meter({super.key, required this.fill, required this.level});

  /// Percent left.
  final int fill;
  final UsageLevel level;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final out = level == UsageLevel.out;
    return Container(
      height: 4.5,
      decoration: BoxDecoration(
        color: out
            ? colors.danger.withValues(alpha: .3)
            : colors.textPrimary.withValues(alpha: .1),
        borderRadius: BorderRadius.circular(2.7),
      ),
      alignment: Alignment.centerLeft,
      clipBehavior: Clip.antiAlias,
      child: TweenAnimationBuilder<double>(
        tween: Tween(end: fill / 100),
        duration: phoneMotionDuration(context, 400),
        curve: const Cubic(.2, .7, .2, 1),
        builder: (context, value, _) => FractionallySizedBox(
          widthFactor: value.clamp(0.0, 1.0),
          child: Container(
            constraints: BoxConstraints(minWidth: out ? 0 : 2.7),
            decoration: BoxDecoration(
              color: level == UsageLevel.low
                  ? colors.accent
                  : colors.textPrimary.withValues(alpha: .7),
              borderRadius: BorderRadius.circular(2.7),
            ),
          ),
        ),
      ),
    );
  }
}

class _ConnectRow extends StatelessWidget {
  const _ConnectRow({required this.label, required this.onPressed});
  final String label;
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Semantics(
      button: true,
      child: InkWell(
        onTap: onPressed,
        splashFactory: NoSplash.splashFactory,
        highlightColor: colors.hover,
        child: Container(
          constraints: const BoxConstraints(minHeight: touch + 6.4),
          padding: const EdgeInsets.symmetric(horizontal: 10.8),
          child: Row(
            children: [
              Expanded(
                child: Text(
                  label,
                  style: pdText(colors.textPrimary, weight: FontWeight.w500),
                ),
              ),
              Glyph(DashGlyph.right, size: 16.2, color: colors.textMuted),
            ],
          ),
        ),
      ),
    );
  }
}

/// `.pd-used`: today's cost, its tokens and how it compares, the week as
/// stacked bars with a usual day as a line, and today's providers.
class _UsedCard extends StatelessWidget {
  const _UsedCard({
    required this.week,
    required this.offset,
    required this.onPressed,
  });
  final List<UsedDay> week;
  final int? offset;
  final VoidCallback onPressed;

  static const _barsHeight = 93.6;
  static const _labelHeight = 16.2;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final today = week.last;
    final usual = usualDay(week);
    final versus = versusUsual(today.cost, usualDay(week, byNow: true));
    final peak = [
      usual ?? 0.0,
      for (final day in week) day.cost.toDouble(),
    ].reduce(math.max);
    final scale = peak > 0 ? peak : 1.0;
    final tokens = today.tokens;
    final figureLine = tokens == null
        ? 'at API prices'
        : 'at API prices · ${compact(tokens)} tokens';
    final small = pdText(colors.textSecondary, size: 10.8, height: 15.3 / 10.8);
    final legend = [
      for (final (index, part) in today.parts.indexed)
        if (part.cost >= 5000) (index, part),
    ];
    return Padding(
      padding: const EdgeInsets.fromLTRB(gutter, 10.8, gutter, 0),
      child: Semantics(
        button: true,
        label:
            'Used today: ${usd(today.cost)} at API prices'
            '${tokens == null ? '' : ', ${compact(tokens)} tokens'}. '
            'Open Usage.',
        excludeSemantics: true,
        child: Material(
          type: MaterialType.transparency,
          child: InkWell(
            onTap: onPressed,
            borderRadius: BorderRadius.circular(10.8),
            splashFactory: NoSplash.splashFactory,
            highlightColor: colors.hover,
            child: Container(
              padding: const EdgeInsets.all(12.6),
              decoration: BoxDecoration(
                border: Border.all(color: colors.border),
                borderRadius: BorderRadius.circular(10.8),
              ),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Expanded(
                        flex: 10,
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              'Used today',
                              style: pdText(
                                colors.textPrimary,
                                weight: FontWeight.w600,
                              ),
                            ),
                            const SizedBox(height: 7.2),
                            Text(
                              usd(today.cost),
                              style: pdText(
                                colors.textPrimary,
                                size: 23.4,
                                weight: FontWeight.w600,
                                height: 27 / 23.4,
                              ).copyWith(letterSpacing: -.03 * 23.4),
                            ),
                            Text(figureLine, style: small),
                            if (versus.isNotEmpty) Text(versus, style: small),
                          ],
                        ),
                      ),
                      const SizedBox(width: 14.4),
                      Expanded(
                        flex: 11,
                        child: SizedBox(
                          height: _barsHeight,
                          child: LayoutBuilder(
                            builder: (context, box) {
                              final track = box.maxHeight - _labelHeight;
                              return Stack(
                                children: [
                                  if (usual != null)
                                    Positioned(
                                      left: 0,
                                      right: 0,
                                      bottom:
                                          _labelHeight + track * usual / scale,
                                      child: Container(
                                        height: 1,
                                        color: colors.border,
                                      ),
                                    ),
                                  Row(
                                    crossAxisAlignment: CrossAxisAlignment.end,
                                    children: [
                                      for (final (index, day) in week.indexed)
                                        Expanded(
                                          child: _Bar(
                                            day: day,
                                            height: track * day.cost / scale,
                                            today: index == week.length - 1,
                                            offset: offset,
                                          ),
                                        ),
                                    ],
                                  ),
                                ],
                              );
                            },
                          ),
                        ),
                      ),
                    ],
                  ),
                  if (legend.isNotEmpty) ...[
                    const SizedBox(height: 10.8),
                    Container(
                      padding: const EdgeInsets.only(top: 9.9),
                      decoration: BoxDecoration(
                        border: Border(top: BorderSide(color: colors.border)),
                      ),
                      child: Wrap(
                        spacing: 14.4,
                        runSpacing: 5.4,
                        children: [
                          for (final (index, part) in legend)
                            Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Container(
                                  width: 7.2,
                                  height: 7.2,
                                  decoration: BoxDecoration(
                                    color: seriesColor(context, index),
                                    borderRadius: BorderRadius.circular(1.8),
                                  ),
                                ),
                                const SizedBox(width: 5.4),
                                Text(
                                  part.name,
                                  style: pdText(
                                    colors.textSecondary,
                                    size: 10.8,
                                  ),
                                ),
                                const SizedBox(width: 5.4),
                                Text(
                                  usd(part.cost),
                                  style: pdText(
                                    colors.textPrimary,
                                    size: 10.8,
                                    weight: FontWeight.w500,
                                  ),
                                ),
                              ],
                            ),
                        ],
                      ),
                    ),
                  ],
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _Bar extends StatelessWidget {
  const _Bar({
    required this.day,
    required this.height,
    required this.today,
    required this.offset,
  });
  final UsedDay day;
  final double height;
  final bool today;
  final int? offset;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    // Noon, so a clock change never moves the day.
    final weekday = localTime((day.start + 12 * 3600) * 1000, offset).weekday;
    return Column(
      mainAxisAlignment: MainAxisAlignment.end,
      children: [
        Opacity(
          opacity: today ? 1 : .5,
          child: CustomPaint(
            size: Size(16.2, height),
            painter: _StackPainter([
              for (final (index, part) in day.parts.indexed)
                if (part.cost > 0)
                  (part.cost.toDouble(), seriesColor(context, index)),
            ]),
          ),
        ),
        SizedBox(
          height: _UsedCard._labelHeight,
          child: Padding(
            padding: const EdgeInsets.only(top: 3.6),
            child: Text(
              'MTWTFSS'[weekday - 1],
              style: pdText(
                today ? colors.textPrimary : colors.textMuted,
                size: 9.9,
                weight: today ? FontWeight.w600 : FontWeight.w400,
              ),
            ),
          ),
        ),
      ],
    );
  }
}

/// A day's providers stacked from the bottom, a hairline apart, with rounded
/// top corners.
class _StackPainter extends CustomPainter {
  const _StackPainter(this.parts);
  final List<(double, Color)> parts;

  @override
  void paint(Canvas canvas, Size size) {
    final total = parts.fold(0.0, (sum, part) => sum + part.$1);
    if (total <= 0 || size.height <= 0) return;
    canvas.clipRRect(
      RRect.fromRectAndCorners(
        Offset.zero & size,
        topLeft: const Radius.circular(3.6),
        topRight: const Radius.circular(3.6),
      ),
    );
    const gap = 1.8;
    var bottom = size.height;
    for (final (index, (cost, color)) in parts.indexed) {
      final height = size.height * cost / total;
      final top = bottom - height;
      final drawn = index < parts.length - 1 && height > gap ? top + gap : top;
      canvas.drawRect(
        Rect.fromLTRB(0, drawn, size.width, bottom),
        Paint()..color = color,
      );
      bottom = top;
    }
  }

  @override
  bool shouldRepaint(_StackPainter old) => !listEquals(old.parts, parts);
}

/// An account's limits, each with what is left and when it resets, its saved
/// resets, then Open usage.
class AccountSheet extends StatelessWidget {
  const AccountSheet({
    super.key,
    required this.name,
    required this.account,
    required this.now,
    required this.offset,
    required this.onUseReset,
  });

  final String name;
  final api.DashboardAccount account;
  final int now;
  final int? offset;

  /// Runs once the sheet has closed.
  final ValueChanged<api.PhoneSavedReset> onUseReset;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final resets = account.resets;
    final saved = resets?.saved ?? const <api.PhoneSavedReset>[];
    final clock = DateTime.fromMillisecondsSinceEpoch(now * 1000);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SheetHeading(title: name),
        if (account.sub.isNotEmpty)
          Padding(
            padding: const EdgeInsets.fromLTRB(gutter, 0, gutter, 5.4),
            child: Text(
              account.sub,
              style: pdText(colors.textMuted, size: 11.7),
            ),
          ),
        for (final (index, limit) in account.limits.indexed)
          Container(
            margin: const EdgeInsets.symmetric(horizontal: gutter),
            padding: const EdgeInsets.fromLTRB(0, 9, 0, 10.8),
            decoration: index > 0
                ? BoxDecoration(
                    border: Border(top: BorderSide(color: colors.border)),
                  )
                : null,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Row(
                  children: [
                    Expanded(
                      child: Text(
                        limit.label,
                        style: pdText(colors.textPrimary, size: 13.5),
                      ),
                    ),
                    Text(
                      '${limit.left}% left',
                      style: pdText(
                        switch (levelOf(limit.left)) {
                          UsageLevel.ok => colors.textPrimary,
                          UsageLevel.low => colors.accent,
                          UsageLevel.out => colors.danger,
                        },
                        size: 13.5,
                        weight: FontWeight.w600,
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 5.4),
                Meter(fill: limit.left, level: levelOf(limit.left)),
                if (limit.resetAt != null) ...[
                  const SizedBox(height: 5.4),
                  Text(
                    'Resets ${resetText(limit.resetAt!, now, offset)}',
                    style: pdText(colors.textSecondary, size: 11.7),
                  ),
                ],
              ],
            ),
          ),
        if (saved.isNotEmpty) ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(gutter, 10.8, gutter, 3.6),
            child: Text(
              'Saved resets',
              style: pdText(
                colors.textMuted,
                size: 11.7,
                weight: FontWeight.w500,
              ),
            ),
          ),
          SheetOptions(
            children: [
              for (final (index, reset) in saved.indexed)
                // The machine uses the one that expires soonest.
                if (index == 0 && resets!.usable)
                  SheetOption(
                    label: resetName(reset.kind),
                    description: _expires(reset, clock),
                    end: 'Use',
                    onPressed: () {
                      Navigator.pop(context);
                      onUseReset(reset);
                    },
                  )
                else
                  SheetOption(
                    label: resetName(reset.kind),
                    description: _expires(reset, clock),
                    shown: true,
                  ),
            ],
          ),
        ],
        SheetOptions(
          children: [
            SheetOption(
              label: 'Open usage',
              onPressed: () => Navigator.pop(context, true),
            ),
          ],
        ),
      ],
    );
  }
}

String _expires(api.PhoneSavedReset reset, DateTime now) =>
    switch (reset.expiresAt) {
      final at? => 'Expires ${dayAndTime(at, now)}',
      null => '',
    };

Text _oneLine(String text, TextStyle style) => Text(
  text,
  maxLines: 1,
  softWrap: false,
  overflow: TextOverflow.ellipsis,
  style: style,
);
