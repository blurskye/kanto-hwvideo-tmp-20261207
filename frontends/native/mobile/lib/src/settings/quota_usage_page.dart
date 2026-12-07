import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../dashboard/usage_section.dart' show compact, money;
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../saved_resets.dart';
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_preferences.dart' show PhoneSettingsFeedback;
import 'phone_settings_detail.dart'
    show
        PhoneSettingsDetail,
        PhoneSettingsMachinePicker,
        PhoneSettingsTile,
        SettingsRead,
        phoneFieldDecorationTheme;
import 'phone_settings_dropdown.dart';
import 'phone_settings_shell.dart';
import 'schedule_time.dart' show dayAndTime;
import 'settings_disclosure.dart';
import 'settings_widgets.dart';
import 'usage_chart.dart';

typedef _UsageQuery = ({int days, String? providerId, String search});

class QuotaUsagePage extends StatefulWidget {
  const QuotaUsagePage({
    super.key,
    required this.bridge,
    required this.machineId,
  });
  final KantoBridge bridge;
  final String? machineId;

  @override
  State<QuotaUsagePage> createState() => _QuotaUsagePageState();
}

class _QuotaUsagePageState extends State<QuotaUsagePage> {
  final _ranges = SettingsRead<List<api.UsageRangeChoice>>();
  final _summary = SettingsRead<(_UsageQuery, api.UsageSummary)>();
  final _accountsRead = SettingsRead<List<api.UsageAccountRow>>();
  final _feedback = PhoneSettingsFeedback();
  late String? _machineId = widget.machineId;
  int _days = 30;
  String _tab = 'Cost', _search = '';
  String? _providerId;
  UsageCostSeries? _costSeries;
  List<api.UsageProviderTotal> _providers = [];
  int _resource = 0;

  _UsageQuery get _query => (days: _days, providerId: _providerId, search: _search);

  @override
  void initState() {
    super.initState();
    _refresh();
  }

  @override
  void didUpdateWidget(QuotaUsagePage oldWidget) {
    super.didUpdateWidget(oldWidget);
    final bridgeChanged = oldWidget.bridge != widget.bridge;
    if (bridgeChanged || oldWidget.machineId != widget.machineId) {
      if (bridgeChanged) _ranges.cancel(clear: true);
      _select(widget.machineId);
    }
  }

  @override
  void dispose() {
    _ranges.cancel();
    _summary.cancel();
    _accountsRead.cancel();
    _feedback.clear();
    super.dispose();
  }

  void _select(String? id) {
    _resource++;
    _ranges.cancel();
    _summary.cancel(clear: true);
    _accountsRead.cancel(clear: true);
    setState(() {
      _machineId = id;
      _providerId = null;
      _search = '';
      _providers = [];
      _costSeries = null;
    });
    if (id != null) _refresh();
  }

  Future<void> _loadRanges() =>
      _ranges.load(widget.bridge.usageRanges, () => setState(() {}));

  Future<void> _refresh() async {
    final id = _machineId;
    if (id == null) return;
    await Future.wait([_loadRanges(), _loadSummary(), _loadAccounts()]);
  }

  Future<void> _loadAccounts() {
    final id = _machineId!;
    final bridge = widget.bridge;
    return _accountsRead.load(
      () => bridge.usageAccounts(id),
      () => setState(() {}),
    );
  }

  Future<void> _loadSummary() {
    final id = _machineId!;
    final bridge = widget.bridge;
    final query = _query;
    return _summary.load(
      () async => (
        query,
        await bridge.usageSummary(
          machineId: id,
          days: query.days,
          providerId: query.providerId,
          search: query.search,
        ),
      ),
      () => setState(() {
        if (query.providerId == null && query.search.isEmpty) {
          _providers = _summary.value!.$2.providers;
        }
      }),
    );
  }

  Future<void> _filters() async {
    final resource = _resource;
    final filters = await showPhoneSheet<(String?, String)>(
      context: context,
      builder: (_) => _UsageFiltersSheet(
        providers: _providers,
        providerId: _providerId,
        search: _search,
      ),
    );
    if (filters != null && mounted && resource == _resource) {
      setState(() {
        _providerId = filters.$1;
        _search = filters.$2;
      });
      _loadSummary();
    }
  }

  @override
  Widget build(BuildContext context) {
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: 'Usage',
      surfaceColor: focusSettingsBackground(context),
      onRefresh: _refresh,
      machinePicker: PhoneSettingsMachinePicker(
        referenceStyle: true,
        bridge: widget.bridge,
        value: _machineId,
        onChanged: _select,
      ),
      children: [
        if (_machineId == null)
          const SettingsNote('No machine is chosen.')
        else ...[
          if (_ranges.value case final ranges?)
            PhoneSettingsChoices<int>(
              referenceStyle: true,
              expand: true,
              value: _days,
              options: [
                for (final range in ranges)
                  (
                    range.days,
                    range.days == 1 ? 'Past 24h' : '${range.days} days',
                  ),
              ],
              onChanged: (days) {
                setState(() => _days = days);
                _loadSummary();
              },
            ),
          const SizedBox(height: 7.2),
          Row(
            children: [
              Expanded(
                child: PhoneSettingsChoices<String>(
                  referenceStyle: true,
                  expand: true,
                  value: _tab,
                  options: const [
                    ('Cost', 'Cost'),
                    ('Tokens', 'Tokens'),
                    ('Limits', 'Limits'),
                  ],
                  onChanged: (tab) => setState(() => _tab = tab),
                ),
              ),
              const SizedBox(width: 3.6),
              _FilterButton(
                on:
                    (_providerId != null ? 1 : 0) +
                    (_search.isNotEmpty ? 1 : 0),
                onPressed: _filters,
              ),
            ],
          ),
          Builder(
            builder: (context) {
              if (_tab == 'Limits') {
                final accounts = _accountsRead.value;
                return accounts == null
                    ? const SizedBox.shrink()
                    : _accounts(accounts, showLimits: true);
              }
              final data = _summary.value;
              if (data == null || data.$1 != _query) {
                return const SizedBox.shrink();
              }
              final (_, summary) = data;
              final colors = KantoColors.of(context);
              final tokens = _tab == 'Tokens';
              final period = summary.granularity == api.UsageGranularity.hour
                  ? 'Hourly'
                  : 'Daily';
              final series = {
                for (final bucket in summary.buckets)
                  for (final cost in bucket.costs) (cost.currency, cost.basis),
              };
              final selected = series.contains(_costSeries)
                  ? _costSeries
                  : series.firstOrNull;
              return Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  const SizedBox(height: 19.8),
                  Text(
                    tokens
                        ? switch (summary.totalTokens) {
                            final total? => '${compact(total)} tokens',
                            null => '—',
                          }
                        : (summary.costs.isEmpty
                              ? '—'
                              : summary.costs.map(_money).join(' + ')),
                    style: TextStyle(
                      color: colors.textPrimary,
                      fontSize: 27,
                      height: 1.2,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  const SizedBox(height: 3.6),
                  Text(
                    [
                      '${summary.requests} requests',
                      if (!tokens && summary.costs.isNotEmpty)
                        _basisLabel(summary.costs.first.basis),
                    ].join(' · '),
                    key: const ValueKey('usage-total-requests'),
                    style: TextStyle(color: colors.textMuted, fontSize: 10.8),
                  ),
                  if (summary.truncated)
                    const SettingsNote(
                      'Partial results. Try a shorter range or fewer filters.',
                    ),
                  if (tokens && summary.totalTokensPartial)
                    const SettingsNote(
                      'Some requests did not report total tokens.',
                    ),
                  const SizedBox(height: 14.4),
                  for (var i = 0; i < summary.providers.length; i++)
                    _provider(summary, i, tokens),
                  const SizedBox(height: 28.8),
                  Text(
                    tokens ? '$period tokens' : '$period cost',
                    style: TextStyle(
                      color: colors.textPrimary,
                      fontSize: 11.7,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  if (!tokens && series.length > 1)
                    PhoneSettingsDropdown<UsageCostSeries>(
                      row: true,
                      title: 'Cost series',
                      initialValue: selected,
                      items: [
                        for (final value in series)
                          DropdownMenuItem(
                            value: value,
                            child: Text(costSeriesLabel(value)),
                          ),
                      ],
                      onChanged: (value) => setState(() => _costSeries = value),
                    ),
                  UsageChart(
                    buckets: summary.buckets,
                    tokens: tokens,
                    from: summary.from,
                    until: summary.until,
                    granularity: summary.granularity,
                    costSeries: selected,
                  ),
                  SettingsDisclosure(
                    indent: 0,
                    title: 'See the numbers',
                    children: [
                      for (final bucket in summary.buckets)
                        SettingsFact(
                          label:
                              DateTime.fromMillisecondsSinceEpoch(
                                    bucket.startsAt * 1000,
                                    isUtc: true,
                                  )
                                  .toIso8601String()
                                  .replaceFirst('T', ' ')
                                  .substring(0, 16),
                          value: tokens
                              ? switch (bucket.totalTokens) {
                                  null => 'Not reported',
                                  final total => bucket.totalTokensPartial
                                      ? '$total (partial)'
                                      : '$total',
                                }
                              : _bucketCost(bucket, selected),
                        ),
                    ],
                  ),
                  const SizedBox(height: 22),
                  PhoneSettingsSection(
                    referenceStyle: true,
                    title: 'Totals',
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        for (final (label, value) in [
                          (
                            'Processed tokens',
                            _tokens(summary.totalTokens),
                          ),
                          ('Input', _tokens(summary.inputTokens)),
                          ('Output', _tokens(summary.outputTokens)),
                          ('Failed', '${summary.failed}'),
                        ])
                          Padding(
                            padding: const EdgeInsets.only(bottom: 14),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  label,
                                  style: TextStyle(
                                    color: colors.textMuted,
                                    fontSize: 11,
                                  ),
                                ),
                                const SizedBox(height: 3),
                                Text(
                                  value,
                                  style: const TextStyle(
                                    fontSize: 18,
                                    height: 1.4,
                                    fontWeight: FontWeight.w500,
                                  ),
                                ),
                              ],
                            ),
                          ),
                      ],
                    ),
                  ),
                  if (_accountsRead.value case final accounts?)
                    _accounts(accounts),
                  SettingsDisclosure(
                    title: 'Report details',
                    children: [
                      SettingsFact(
                        label: 'Requests',
                        value: '${summary.requests}',
                      ),
                      SettingsFact(
                        label: 'Succeeded',
                        value: '${summary.succeeded}',
                      ),
                      SettingsFact(label: 'Failed', value: '${summary.failed}'),
                      SettingsFact(
                        label: 'Input tokens',
                        value:
                            summary.inputTokens?.toString() ?? 'Not reported',
                      ),
                      SettingsFact(
                        label: 'Output tokens',
                        value:
                            summary.outputTokens?.toString() ?? 'Not reported',
                      ),
                    ],
                  ),
                ],
              );
            },
          ),
        ],
      ],
    );
  }

  String _bucketCost(api.UsageBucket bucket, UsageCostSeries? selected) {
    final cost = costFor(bucket, selected);
    return cost == null
        ? 'Not reported'
        : '${cost.currency} ${(cost.millionths / 1000000).toStringAsFixed(2)}';
  }

  /// One provider, as the mock's legend row: its colour, its share and
  /// counts under the name, and its total at the end.
  Widget _provider(api.UsageSummary summary, int index, bool tokens) {
    final colors = KantoColors.of(context);
    final row = summary.providers[index];
    const palette = [
      Color(0xFFA075E9),
      Color(0xFF3185EB),
      Color(0xFF13A47C),
      Color(0xFFF16B27),
    ];
    final share = _share(summary, row, tokens);
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 5.4),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 5.4, right: 9),
            child: Container(
              width: 7.2,
              height: 7.2,
              decoration: BoxDecoration(
                color: palette[index % palette.length],
                shape: BoxShape.circle,
              ),
            ),
          ),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  row.label,
                  style: TextStyle(color: colors.textPrimary, fontSize: 12.6),
                ),
                Text(
                  [
                    ?share,
                    '${row.requests} requests',
                    if (row.tokens case final total?) '${compact(total)} tokens',
                  ].join(' · '),
                  style: TextStyle(color: colors.textMuted, fontSize: 11.7),
                ),
              ],
            ),
          ),
          const SizedBox(width: 9),
          // The total keeps to the row's end, like the mock's legend.
          ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 160),
            child: Text(
              tokens
                  ? _tokens(row.tokens)
                  : row.costs.isEmpty
                  ? '—'
                  : row.costs.map(_money).join(' + '),
              textAlign: TextAlign.end,
              style: TextStyle(
                color: colors.textPrimary,
                fontSize: 12.6,
                fontWeight: FontWeight.w600,
              ),
            ),
          ),
        ],
      ),
    );
  }

  /// Each account's plan, after the mock's Plan & billing. On the Limits
  /// tab it also lists the account's limits and saved resets.
  Widget _accounts(
    List<api.UsageAccountRow> accounts, {
    bool showLimits = false,
  }) => PhoneSettingsSection(
    referenceStyle: true,
    title: showLimits ? 'Limits' : 'Plan & billing',
    child: accounts.isEmpty
        ? const SettingsNote('No accounts yet.')
        : PhoneSettingsCard(
            children: [
              for (final account in accounts) ...[
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: account.label,
                  subtitle: [
                    [
                      account.providerLabel,
                      if (account.plan != null) account.plan!,
                    ].join(' · '),
                    if (showLimits) ...account.limits,
                  ].join('\n'),
                  trailing: account.enabled ? null : const PhoneChip('Off'),
                  onTap: showLimits
                      ? null
                      : () => setState(() => _tab = 'Limits'),
                ),
                if ((showLimits, account.resets, _machineId)
                    case (true, final resets?, final machineId?))
                  _SavedResets(
                    key: ValueKey(
                      'resets ${account.providerId} ${account.accountId}',
                    ),
                    bridge: widget.bridge,
                    machineId: machineId,
                    account: account,
                    resets: resets,
                    onUsed: (line) {
                      _feedback.begin(context)(line);
                      unawaited(_loadAccounts());
                    },
                  ),
              ],
            ],
          ),
  );
}

/// The one filter control beside the tabs; a blue dot while a filter is on.
class _FilterButton extends StatelessWidget {
  const _FilterButton({required this.on, required this.onPressed});

  /// How many filters are on.
  final int on;
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return IconButton(
      tooltip: on > 0 ? 'Filters, $on on' : 'Filters',
      onPressed: onPressed,
      constraints: const BoxConstraints.tightFor(width: 44, height: 44),
      icon: Stack(
        clipBehavior: Clip.none,
        children: [
          MockIcon('filter', size: 16.2, color: colors.textMuted),
          if (on > 0)
            Positioned(
              right: -3,
              top: -3,
              child: Container(
                width: 6.3,
                height: 6.3,
                decoration: BoxDecoration(
                  color: colors.accent,
                  shape: BoxShape.circle,
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// An account's saved resets: the ones left, soonest to expire first, and
/// the ones it used. After the mock's QuotaCapacity.
class _SavedResets extends StatefulWidget {
  const _SavedResets({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.account,
    required this.resets,
    required this.onUsed,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.UsageAccountRow account;
  final api.PhoneSavedResets resets;

  /// Shows the line a use came to and reads the accounts again.
  final ValueChanged<String> onUsed;

  @override
  State<_SavedResets> createState() => _SavedResetsState();
}

class _SavedResetsState extends State<_SavedResets> {
  final _used = SettingsRead<List<api.PhoneUsedReset>>();
  bool _history = false;
  bool _using = false;

  @override
  void dispose() {
    _used.cancel();
    super.dispose();
  }

  void _show(bool history) {
    setState(() => _history = history);
    if (!history) return;
    final bridge = widget.bridge;
    final account = widget.account;
    unawaited(
      _used.load(
        () => bridge.resetHistory(
          machineId: widget.machineId,
          providerId: account.providerId,
          accountId: account.accountId,
        ),
        () => setState(() {}),
      ),
    );
  }

  Future<void> _use(api.PhoneSavedReset reset) async {
    final account = widget.account;
    setState(() => _using = true);
    final line = await useSavedReset(
      context: context,
      bridge: widget.bridge,
      machineId: widget.machineId,
      providerId: account.providerId,
      accountId: account.accountId,
      accountName: '${account.providerLabel} · ${account.label}',
      reset: reset,
    );
    if (!mounted) return;
    setState(() => _using = false);
    if (line == null) return;
    _used.cancel(clear: true);
    widget.onUsed(line);
  }

  @override
  Widget build(BuildContext context) {
    final saved = widget.resets.saved;
    final used = _used.value;
    final now = DateTime.now();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        PhoneSettingsTile(
          referenceStyle: true,
          title: 'Saved resets',
          subtitle:
              'Each restores the 5-hour limit, the weekly limit or both, once',
          trailing: PhoneSettingsChoices<bool>(
            referenceStyle: true,
            fontSize: 13,
            value: _history,
            options: [(false, 'Available ${saved.length}'), (true, 'History')],
            onChanged: _show,
          ),
        ),
        if (!_history) ...[
          for (final (index, reset) in saved.indexed)
            PhoneSettingsTile(
              referenceStyle: true,
              title: resetName(reset.kind),
              subtitle: switch (reset.expiresAt) {
                final at? => 'Expires ${dayAndTime(at, now)}',
                null => null,
              },
              // The machine uses the one that expires soonest.
              trailing: index == 0 && widget.resets.usable
                  ? TextButton(
                      onPressed: _using ? null : () => unawaited(_use(reset)),
                      child: const Text('Use reset'),
                    )
                  : null,
            ),
          if (saved.isEmpty) const PhoneEmptyLine('None left'),
        ] else if (used != null) ...[
          for (final reset in used)
            PhoneSettingsTile(
              referenceStyle: true,
              title: resetName(reset.kind),
              subtitle: 'Used ${dayAndTime(reset.usedAt, now)}',
            ),
          if (used.isEmpty) const PhoneEmptyLine('None used yet'),
        ],
      ],
    );
  }
}

String _basisLabel(api.UsageCostBasis basis) => switch (basis) {
  api.UsageCostBasis.providerBilled => 'Billed',
  api.UsageCostBasis.estimatedApi => 'API estimate',
  api.UsageCostBasis.subscriptionApiEquivalent => 'API equivalent',
};

String _money(api.UsageCost cost) =>
    money(cost.millionths / 1000000, cost.currency);

String _tokens(int? value) => value == null ? '—' : compact(value);

/// A provider's share of the total, "50.2%": by cost when both report one
/// currency, else by tokens or requests.
String? _share(
  api.UsageSummary summary,
  api.UsageProviderTotal row,
  bool tokens,
) {
  double? part, whole;
  if (!tokens && summary.costs.length == 1 && row.costs.length == 1) {
    final total = summary.costs.single;
    final own = row.costs.single;
    if (own.currency == total.currency && own.basis == total.basis) {
      part = own.millionths.toDouble();
      whole = total.millionths.toDouble();
    }
  }
  if (part == null && tokens) {
    if ((row.tokens, summary.totalTokens) case (final own?, final total?)) {
      part = own.toDouble();
      whole = total.toDouble();
    }
  }
  part ??= row.requests.toDouble();
  whole ??= summary.requests.toDouble();
  if (whole <= 0 || summary.providers.length < 2) return null;
  return '${(part / whole * 100).toStringAsFixed(1)}%';
}

class _UsageFiltersSheet extends StatefulWidget {
  const _UsageFiltersSheet({
    required this.providers,
    required this.providerId,
    required this.search,
  });
  final List<api.UsageProviderTotal> providers;
  final String? providerId;
  final String search;

  @override
  State<_UsageFiltersSheet> createState() => _UsageFiltersSheetState();
}

class _UsageFiltersSheetState extends State<_UsageFiltersSheet> {
  late final _query = TextEditingController(text: widget.search);
  late String? _provider = widget.providerId;
  bool get _searchTooLong => utf8.encode(_query.text.trim()).length > 256;

  @override
  void dispose() {
    _query.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final active = widget.providerId != null || widget.search.isNotEmpty;
    return Padding(
      padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
      child: Theme(
        data: Theme.of(context).copyWith(
          inputDecorationTheme: phoneFieldDecorationTheme(colors),
        ),
        child: GrabberSheetBody(
          footer: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 7.2,
            children: [
              PhoneSheetAction(
                label: 'Apply',
                onPressed: _searchTooLong
                    ? null
                    : () => Navigator.of(
                        context,
                      ).pop((_provider, _query.text.trim())),
              ),
              if (active)
                PhoneRowButton(
                  label: 'Reset',
                  onPressed: () => Navigator.of(context).pop((null, '')),
                ),
            ],
          ),
          children: [
            const PhoneSheetTitle('Filters'),
            PhoneSettingsCard(
              children: [
                PhoneSettingsDropdown<String>(
                  row: true,
                  title: 'Provider',
                  initialValue: _provider ?? '',
                  items: [
                    const DropdownMenuItem(
                      value: '',
                      child: Text('All providers'),
                    ),
                    for (final row in widget.providers)
                      DropdownMenuItem(value: row.id, child: Text(row.label)),
                  ],
                  onChanged: (value) =>
                      setState(() => _provider = value == '' ? null : value),
                ),
              ],
            ),
            const SizedBox(height: 10.8),
            PhoneField(
              label: 'Search',
              child: TextField(
                controller: _query,
                onChanged: (_) => setState(() {}),
              ),
            ),
            if (_searchTooLong)
              const SettingsNote('Use 256 bytes or fewer.'),
          ],
        ),
      ),
    );
  }
}
