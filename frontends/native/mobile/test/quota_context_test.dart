import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/quota_usage_page.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart';

import 'support/fake_bridge.dart';

Future<void> pump(WidgetTester tester, Widget page) async {
  await tester.pumpWidget(MaterialApp(home: page));
  await tester.pumpAndSettle();
}

class _QuotaReadBridge extends FakeBridge {
  bool rejectReads = false;
  int rangeReads = 0;
  int summaryReads = 0;

  @override
  Future<List<api.UsageRangeChoice>> usageRanges() async {
    rangeReads++;
    if (rejectReads) throw StateError('private ranges');
    return super.usageRanges();
  }

  @override
  Future<api.UsageSummary> usageSummary({
    required String machineId,
    required int days,
    String? providerId,
    String search = '',
  }) async {
    summaryReads++;
    if (rejectReads) throw StateError('private usage');
    return super.usageSummary(
      machineId: machineId,
      days: days,
      providerId: providerId,
      search: search,
    );
  }
}

void main() {
  testWidgets('failed usage refresh keeps ranges, filters and last report', (
    tester,
  ) async {
    final bridge = _QuotaReadBridge();
    await pump(tester, QuotaUsagePage(bridge: bridge, machineId: 'machine-a'));
    await tester.tap(find.text('7 days'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Filters'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'work');
    await tester.tap(find.text('Apply'));
    await tester.pumpAndSettle();
    bridge.rejectReads = true;
    await tester
        .widget<PhoneSettingsDetail>(find.byType(PhoneSettingsDetail))
        .onRefresh!();
    await tester.pump();
    expect(find.text('7 days'), findsOneWidget);
    expect(find.byTooltip('Filters, 1 on'), findsOneWidget);
    expect(find.text('0 requests'), findsOneWidget);
    expect(find.textContaining('private'), findsNothing);
    expect(find.text('Retry'), findsNothing);
    bridge.rejectReads = false;
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(bridge.rangeReads, 3);
    expect(bridge.summaryReads, 5);
    expect(bridge.usageQueries.last.days, 7);
    expect(bridge.usageQueries.last.search, 'work');
  });

  testWidgets('quota shows the totals and each account with its plan', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..usageSummaryValue = api.UsageSummary(
        from: 1791072000,
        until: 1793664000,
        granularity: api.UsageGranularity.day,
        totalTokensPartial: false,
        requests: 12,
        succeeded: 10,
        failed: 2,
        inputTokens: 1000,
        outputTokens: null,
        costs: [
          api.UsageCost(
            currency: 'USD',
            basis: api.UsageCostBasis.estimatedApi,
            millionths: 420000,
          ),
        ],
        buckets: [],
        providers: [],
        truncated: false,
      )
      ..usageAccountsValue = [
        api.UsageAccountRow(
          accountId: 'work-key',
          providerId: 'openai',
          providerLabel: 'OpenAI',
          label: 'Work key',
          plan: 'Pro',
          enabled: true,
          limits: ['Weekly: 30.00 remaining'],
        ),
      ];
    await pump(tester, QuotaUsagePage(bridge: bridge, machineId: 'machine-a'));

    expect(find.text('12 requests · API estimate'), findsOneWidget);
    expect(find.text('\$0.42'), findsOneWidget);
    final scroll = find.byType(Scrollable).first;
    await tester.scrollUntilVisible(
      find.text('Work key'),
      150,
      scrollable: scroll,
    );
    expect(find.text('OpenAI · Pro'), findsOneWidget);
    final details = find.widgetWithText(InkWell, 'Report details');
    await tester.scrollUntilVisible(details, 150, scrollable: scroll);
    await tester.pumpAndSettle();
    expect(details.hitTestable(), findsOneWidget);
    await tester.tap(details);
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
      find.text('Output tokens'),
      150,
      scrollable: scroll,
    );
    expect(find.text('12'), findsOneWidget);
    expect(find.text('1000'), findsOneWidget);
    expect(find.text('Not reported'), findsOneWidget);
    final limits = find.text('Limits');
    await tester.scrollUntilVisible(limits, -150, scrollable: scroll);
    await tester.tap(limits);
    await tester.pumpAndSettle();
    expect(find.textContaining('Weekly: 30.00 remaining'), findsOneWidget);
    expect(find.text('Saved resets'), findsNothing);
  });

  testWidgets('saved resets are used and their history read on Limits', (
    tester,
  ) async {
    final soon = DateTime.now().add(const Duration(days: 2));
    final bridge = FakeBridge()
      ..usageAccountsValue = [
        api.UsageAccountRow(
          accountId: 'work',
          providerId: 'openai_codex',
          providerLabel: 'OpenAI Codex',
          label: 'Work',
          enabled: true,
          limits: const ['5 hours: 100.0% used'],
          resets: api.PhoneSavedResets(
            saved: [
              api.PhoneSavedReset(
                id: 'soon',
                kind: api.PhoneResetKind.session,
                expiresAt: soon.millisecondsSinceEpoch ~/ 1000,
              ),
              const api.PhoneSavedReset(id: 'odd'),
            ],
            usable: true,
          ),
        ),
      ]
      ..resetHistoryValue = [
        api.PhoneUsedReset(
          id: 'op-1',
          kind: api.PhoneResetKind.full,
          usedAt: soon.millisecondsSinceEpoch ~/ 1000,
        ),
      ];
    await pump(tester, QuotaUsagePage(bridge: bridge, machineId: 'machine-a'));
    final scroll = find.byType(Scrollable).first;
    final limits = find.text('Limits');
    await tester.scrollUntilVisible(limits, 150, scrollable: scroll);
    await tester.tap(limits);
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
      find.text('Saved reset'),
      150,
      scrollable: scroll,
    );
    expect(find.text('Saved resets'), findsOneWidget);
    expect(find.text('Available 2'), findsOneWidget);
    expect(find.text('5-hour reset'), findsOneWidget);
    expect(find.textContaining('Expires '), findsOneWidget);
    // The machine uses the one that expires soonest.
    expect(find.text('Use reset'), findsOneWidget);
    await tester.tap(find.text('Use reset'));
    await tester.pumpAndSettle();
    expect(find.text('Use a 5-hour reset?'), findsOneWidget);
    await tester.tap(find.widgetWithText(FilledButton, 'Use reset'));
    await tester.pumpAndSettle();
    expect(bridge.resetUses.single.accountId, 'work');
    expect(find.text('Limits restored'), findsOneWidget);
    await tester.pump(const Duration(seconds: 4));
    await tester.tap(find.text('History'));
    await tester.pumpAndSettle();
    expect(bridge.resetHistoryReads, ['work']);
    expect(find.text('Full reset'), findsOneWidget);
    expect(find.textContaining('Used '), findsOneWidget);
    bridge.resetHistoryValue = [];
    await tester.tap(find.text('Available 2'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('History'));
    await tester.pumpAndSettle();
    expect(find.text('None used yet'), findsOneWidget);
  });

  testWidgets('a reset that fails keeps the operation for the next try', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..useResetFails = true
      ..usageAccountsValue = [
        const api.UsageAccountRow(
          accountId: 'spare',
          providerId: 'openai_codex',
          providerLabel: 'OpenAI Codex',
          label: 'Spare',
          enabled: true,
          limits: [],
          resets: api.PhoneSavedResets(
            saved: [api.PhoneSavedReset(id: 'one')],
            usable: true,
          ),
        ),
      ];
    await pump(tester, QuotaUsagePage(bridge: bridge, machineId: 'machine-a'));
    final scroll = find.byType(Scrollable).first;
    final limits = find.text('Limits');
    await tester.scrollUntilVisible(limits, 150, scrollable: scroll);
    await tester.tap(limits);
    await tester.pumpAndSettle();
    Future<void> use() async {
      final button = find.widgetWithText(TextButton, 'Use reset');
      await tester.scrollUntilVisible(button, 150, scrollable: scroll);
      await tester.tap(button);
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, 'Use reset'));
      await tester.pumpAndSettle();
    }

    await use();
    expect(find.text("Couldn't use the reset."), findsOneWidget);
    expect(find.textContaining('private'), findsNothing);
    await tester.pump(const Duration(seconds: 4));
    bridge.useResetFails = false;
    await use();
    expect(bridge.resetUses, hasLength(2));
    expect(
      bridge.resetUses.last.operationId,
      bridge.resetUses.first.operationId,
    );
    expect(find.text('Limits restored'), findsOneWidget);
    await tester.pump(const Duration(seconds: 4));
  });

  testWidgets('the token chart heading follows the requested range', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pump(tester, QuotaUsagePage(bridge: bridge, machineId: 'machine-a'));

    await tester.tap(find.text('Past 24h'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Tokens'));
    await tester.pumpAndSettle();
    expect(bridge.usageSummaryDays.last, 1);
    expect(find.text('Hourly tokens'), findsOneWidget);

    await tester.tap(find.text('7 days'));
    await tester.pumpAndSettle();
    expect(bridge.usageSummaryDays.last, 7);
    expect(find.text('Daily tokens'), findsOneWidget);
  });
}
