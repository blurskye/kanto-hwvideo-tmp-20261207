import 'package:flutter/material.dart';
import 'package:kanto/src/settings/phone_settings_dropdown.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/media_voice_page.dart';
import 'package:kanto/src/settings/model_overrides_page.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:kanto/src/settings/provider_accounts_page.dart';
import 'package:kanto/src/settings/quota_usage_page.dart';
import 'package:kanto/src/settings/settings_widgets.dart';
import 'package:kanto/src/settings/usage_chart.dart';

import 'support/fake_bridge.dart';

const machines = [
  api.MachineSummary(id: 'one', label: 'One', isDefault: true),
  api.MachineSummary(id: 'two', label: 'Two', isDefault: false),
];

Future<void> pump(WidgetTester tester, Widget page) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(MaterialApp(home: page));
  await tester.pumpAndSettle();
}

class MachineBridge extends FakeBridge {
  MachineBridge() : super(machines: machines);
  final mediaLoads = <String>[];
  final accountLoads = <String>[];

  @override
  Future<api.MediaPreferences> loadMediaPreferences(
    String machineId, {
    bool includeChoices = true,
  }) {
    mediaLoads.add(machineId);
    return super.loadMediaPreferences(machineId, includeChoices: includeChoices);
  }

  @override
  Future<api.AccountsPage> providerAccountsPage(String machineId) {
    accountLoads.add(machineId);
    return super.providerAccountsPage(machineId);
  }
}

class _ChartCanvas implements Canvas {
  late Path path;
  final dots = <Offset>[];

  @override
  void drawPath(Path value, Paint paint) {
    path = value;
  }

  @override
  void drawCircle(Offset center, double radius, Paint paint) {
    dots.add(center);
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => null;
}

class _UnavailableUsage extends FakeBridge {
  @override
  Future<api.UsageSummary> usageSummary({
    required String machineId,
    required int days,
    String? providerId,
    String search = '',
  }) async => throw StateError('Private usage detail');
}

class _ModelReadBridge extends FakeBridge {
  bool rejectReads = false;
  int reads = 0;

  @override
  Future<api.ModelRulesPage> modelRules(String machineId) async {
    reads++;
    if (rejectReads) throw StateError('private model rules');
    return super.modelRules(machineId);
  }
}

void main() {
  testWidgets('model rules survive missed reads', (tester) async {
    final bridge = _ModelReadBridge();
    await pump(tester, ModelOverridesPage(bridge: bridge, machineId: 'one'));
    bridge.rejectReads = true;
    await tester
        .widget<PhoneSettingsDetail>(find.byType(PhoneSettingsDetail))
        .onRefresh!();
    await tester.pump();
    expect(find.text('gpt-5.5'), findsOneWidget);
    expect(find.textContaining('private'), findsNothing);
    expect(find.text('No models match'), findsNothing);
    bridge
      ..rejectReads = false
      ..modelRulesValue = api.ModelRulesPage(
        revision: 2,
        all: bridge.modelRulesValue.all,
        providers: const [],
        prompts: bridge.modelRulesValue.prompts,
      );
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(bridge.reads, 3);
    expect(find.text('gpt-5.5'), findsNothing);
    expect(find.text('No models match'), findsOneWidget);
  });







  testWidgets('an automatic usage read failure leaves the page quiet', (
    tester,
  ) async {
    await pump(
      tester,
      QuotaUsagePage(bridge: _UnavailableUsage(), machineId: 'one'),
    );
    expect(find.byTooltip('Filters'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
    expect(find.byType(UsageChart), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'usage filters reach the backend, reset and stay scoped to a machine',
    (tester) async {
      final bridge = FakeBridge(machines: machines)
        ..usageSummaryValue = const api.UsageSummary(
          from: 1791072000,
          until: 1793664000,
          granularity: api.UsageGranularity.day,
          totalTokensPartial: false,
          requests: 4,
          succeeded: 4,
          failed: 0,
          inputTokens: 100,
          outputTokens: 50,
          totalTokens: 150,
          costs: [
            api.UsageCost(
              currency: 'USD',
              basis: api.UsageCostBasis.estimatedApi,
              millionths: 420000,
            ),
          ],
          truncated: true,
          providers: [
            api.UsageProviderTotal(
              id: 'openai',
              label: 'OpenAI',
              requests: 4,
              tokens: 150,
              costs: [
                api.UsageCost(
                  currency: 'USD',
                  basis: api.UsageCostBasis.providerBilled,
                  millionths: 420000,
                ),
              ],
            ),
          ],
          buckets: [
            api.UsageBucket(
              totalTokensPartial: false,
              startsAt: 1793577600,
              inputTokens: 100,
              outputTokens: 50,
              totalTokens: 150,
              costs: [
                api.UsageCost(
                  currency: 'USD',
                  basis: api.UsageCostBasis.providerBilled,
                  millionths: 420000,
                ),
              ],
            ),
          ],
        );
      await pump(tester, QuotaUsagePage(bridge: bridge, machineId: 'one'));
      expect(find.byType(UsageChart), findsOneWidget);
      expect(find.textContaining('Partial results.'), findsOneWidget);
      expect(find.text(r'$0.42'), findsWidgets);
      expect(find.text('4 requests · API estimate'), findsOneWidget);
      await tester.tap(find.text('Tokens'));
      await tester.pumpAndSettle();
      expect(tester.widget<UsageChart>(find.byType(UsageChart)).tokens, isTrue);
      await tester.tap(find.byTooltip('Filters'));
      await tester.pumpAndSettle();
      await tester.tap(find.byType(PhoneSettingsDropdown<String>).last);
      await tester.pumpAndSettle();
      await tester.tap(find.text('OpenAI').last);
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), 'gpt');
      await tester.tap(find.text('Apply'));
      await tester.pumpAndSettle();
      expect(bridge.usageQueries.last.providerId, 'openai');
      expect(bridge.usageQueries.last.search, 'gpt');
      // With filters on, the button says how many.
      await tester.tap(find.byTooltip('Filters, 2 on'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Reset'));
      await tester.pumpAndSettle();
      expect(bridge.usageQueries.last.providerId, isNull);
      expect(bridge.usageQueries.last.search, isEmpty);
      await tester.tap(find.byType(PhoneSettingsMachinePicker));
      await tester.pumpAndSettle();
      bridge.usageSummaryValue = null;
      await tester.tap(find.text('Two').last);
      await tester.pumpAndSettle();
      expect(bridge.usageQueries.last.machineId, 'two');
      expect(find.text('This report is partial.'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'chart leaves missing measurements as gaps and separates costs',
    (tester) async {
      const missing = api.UsageBucket(
        startsAt: 172800,
        inputTokens: 12,
        totalTokensPartial: true,
        costs: [],
      );
      const reported = api.UsageBucket(
        startsAt: 86400,
        inputTokens: 12,
        outputTokens: 3,
        totalTokens: 17,
        totalTokensPartial: false,
        costs: [
          api.UsageCost(
            currency: 'USD',
            basis: api.UsageCostBasis.providerBilled,
            millionths: 2000000,
          ),
          api.UsageCost(
            currency: 'USD',
            basis: api.UsageCostBasis.subscriptionApiEquivalent,
            millionths: 3000000,
          ),
          api.UsageCost(
            currency: 'EUR',
            basis: api.UsageCostBasis.providerBilled,
            millionths: 4000000,
          ),
        ],
      );
      const tokens = UsageChart(
        buckets: [
          api.UsageBucket(
            startsAt: 0,
            totalTokens: 17,
            totalTokensPartial: false,
            costs: [],
          ),
          reported,
          missing,
          api.UsageBucket(
            startsAt: 259200,
            totalTokens: 17,
            totalTokensPartial: false,
            costs: [],
          ),
          api.UsageBucket(
            startsAt: 345600,
            totalTokens: 17,
            totalTokensPartial: false,
            costs: [],
          ),
        ],
        tokens: true,
        from: 0,
        until: 432000,
        granularity: api.UsageGranularity.day,
      );
      const dollars = UsageChart(
        buckets: [],
        tokens: false,
        from: 0,
        until: 86400,
        granularity: api.UsageGranularity.day,
        costSeries: ('USD', api.UsageCostBasis.providerBilled),
      );
      expect(tokens.value(missing), isNull);
      expect(tokens.value(reported), 17);
      expect(dollars.value(missing), isNull);
      expect(dollars.value(reported), 2);

      await pump(tester, Scaffold(body: tokens));
      final paint = find.descendant(
        of: find.byType(UsageChart),
        matching: find.byType(CustomPaint),
      );
      final canvas = _ChartCanvas();
      tester.widget<CustomPaint>(paint).painter!.paint(
        canvas,
        const Size(690, 230),
      );
      final segments = canvas.path.computeMetrics().toList();
      expect(segments, hasLength(2));
      expect(segments.last.length, closeTo(segments.first.length, 0.01));
      expect(canvas.dots, hasLength(4));
      final firstDay = canvas.dots[1].dx - canvas.dots[0].dx;
      final missingDay = canvas.dots[2].dx - canvas.dots[1].dx;
      final lastDay = canvas.dots[3].dx - canvas.dots[2].dx;
      expect(firstDay, greaterThan(0));
      expect(missingDay / firstDay, closeTo(2, 0.001));
      expect(lastDay / firstDay, closeTo(1, 0.001));
    },
  );

  testWidgets('provider picker reloads accounts for the selected machine', (
    tester,
  ) async {
    final bridge = MachineBridge();
    await pump(tester, ProviderAccountsPage(bridge: bridge, machineId: 'one'));
    await tester.tap(find.byType(PhoneSettingsMachinePicker));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Two').last);
    await tester.pumpAndSettle();
    expect(bridge.accountLoads, ['one', 'two']);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'media picker reloads preferences and cannot discard an unsaved edit',
    (tester) async {
      final bridge = MachineBridge();
      await pump(tester, MediaVoicePage(bridge: bridge, machineId: 'one'));
      await tester.tap(find.byType(PhoneSettingsMachinePicker));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Two').last);
      await tester.pumpAndSettle();
      expect(bridge.mediaLoads, ['one', 'two']);
      await tester.dragUntilVisible(
        find.text('Send media to the provider'),
        find.byType(ListView),
        const Offset(0, -150),
      );
      final upload = find.descendant(
        of: find.widgetWithText(SettingsSwitchRow, 'Send media to the provider'),
        matching: find.byType(Switch),
      );
      await tester.ensureVisible(upload);
      await tester.pump();
      await tester.tap(upload);
      await tester.pumpAndSettle();
      expect(
        tester
            .widget<PhoneSettingsMachinePicker>(
              find.byType(PhoneSettingsMachinePicker),
            )
            .onChanged,
        isNull,
      );
      expect(tester.takeException(), isNull);
    },
  );
}
