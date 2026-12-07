import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/composer/choice_page.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/model_overrides_page.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:kanto/src/settings/settings_widgets.dart';
import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';

const _all = api.ModelRuleScope.all();
const _openai = api.ModelRuleScope.provider(id: 'openai');

Future<void> _pump(WidgetTester tester, FakeBridge bridge) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.dark),
      home: ModelOverridesPage(bridge: bridge, machineId: 'one'),
    ),
  );
  await tester.pumpAndSettle();
}

Future<void> _tap(WidgetTester tester, Finder finder) async {
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  await tester.tap(finder);
  await tester.pumpAndSettle();
}

/// Whether the segment named [label] is the chosen one.
bool _picked(WidgetTester tester, String label) {
  final segment = find.ancestor(
    of: find.widgetWithText(TextButton, label),
    matching: find.byWidgetPredicate(
      (widget) => widget is Semantics && widget.properties.selected != null,
    ),
  );
  return tester.widget<Semantics>(segment.first).properties.selected!;
}

Finder _field(String label) => find.descendant(
  of: find.widgetWithText(PhoneField, label),
  matching: find.byType(TextField),
);

Finder _switch(String title) => find.descendant(
  of: find.widgetWithText(PhoneSettingsTile, title),
  matching: find.byType(PhoneSettingsSwitch),
);

List<(String?, api.PhonePromptPart, bool)> _stack(api.PhoneModelRule rule) => [
  for (final row in rule.prompts!) (row.promptId, row.part_, row.on_),
];

void main() {
  testWidgets('the list shows the defaults and each provider model', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await _pump(tester, bridge);
    expect(find.text('Defaults for every model'), findsOneWidget);
    expect(find.text('Scripts only'), findsOneWidget);
    expect(find.text('OpenAI  2'), findsOneWidget);
    expect(find.text('All OpenAI models'), findsOneWidget);
    expect(find.text('Follows All models'), findsOneWidget);
    expect(find.text('gpt-5.5'), findsOneWidget);
    expect(find.text('400K context · 4 efforts'), findsOneWidget);
    expect(find.text('200K context · 2 efforts'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'mini');
    await tester.pump();
    expect(find.text('gpt-5.5'), findsNothing);
    expect(find.text('gpt-5.5-mini'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'claude');
    await tester.pump();
    expect(find.text('No models match'), findsOneWidget);
  });

  testWidgets('codemode for every model saves and shows on the list', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await _pump(tester, bridge);
    await _tap(tester, find.text('Defaults for every model'));
    expect(find.text('Work OpenAI'), findsNothing);
    expect(_picked(tester, 'Only'), isTrue);
    await _tap(tester, find.widgetWithText(TextButton, 'Off'));
    final save = bridge.modelRuleSaves.single;
    expect(save.scope, _all);
    const off = api.PhoneModelRule(codemode: api.PhoneCodemode.off);
    expect(save.rule, off);
    expect(_picked(tester, 'Off'), isTrue);
    expect(find.byTooltip("Use Every model's setting"), findsNothing);
    await _tap(tester, find.byTooltip('Back to settings'));
    expect(find.text('Tool calls'), findsOneWidget);
  });

  testWidgets('a model follows its provider until it sets its own', (
    tester,
  ) async {
    final bridge = FakeBridge();
    bridge.modelRulesValue = modelRulesWith(
      bridge.modelRulesValue,
      _openai,
      const api.PhoneModelRule(codemode: api.PhoneCodemode.off),
      1,
    );
    await _pump(tester, bridge);
    expect(find.text('Codemode Off'), findsOneWidget);
    await _tap(tester, find.text('gpt-5.5'));
    expect(find.text('Work OpenAI'), findsOneWidget);
    expect(_picked(tester, 'Off'), isTrue);
    const follow = "Use All OpenAI models' setting";
    expect(find.byTooltip(follow), findsNothing);
    await _tap(tester, find.widgetWithText(TextButton, 'On'));
    expect(
      bridge.modelRuleSaves.last.scope,
      const api.ModelRuleScope.model(id: 'gpt-5.5'),
    );
    expect(bridge.modelRuleSaves.last.rule.codemode, api.PhoneCodemode.on_);
    expect(_picked(tester, 'On'), isTrue);
    await _tap(tester, find.byTooltip(follow));
    expect(bridge.modelRuleSaves.last.rule, const api.PhoneModelRule());
    expect(_picked(tester, 'Off'), isTrue);
    expect(find.byTooltip(follow), findsNothing);
  });

  testWidgets('limits out of bounds say why and never save', (tester) async {
    final bridge = FakeBridge();
    await _pump(tester, bridge);
    await _tap(tester, find.text('gpt-5.5'));
    // The Context section sits below the fold, so it is built only once shown.
    await tester.scrollUntilVisible(
      find.text('Context limit'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.pumpAndSettle();
    await tester.enterText(_field('Context limit'), '500');
    await tester.pump();
    expect(
      find.text('Context limit must be at least 1,024 tokens.'),
      findsOneWidget,
    );
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pumpAndSettle();
    expect(bridge.modelRuleSaves, isEmpty);
    await tester.enterText(_field('Context limit'), '500000');
    await tester.pump();
    expect(find.text('Up to 409,600 for this model.'), findsOneWidget);
    await tester.enterText(_field('Context limit'), '120000');
    await tester.pump();
    expect(find.textContaining('Up to'), findsNothing);
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pumpAndSettle();
    final limit = bridge.modelRuleSaves.single.rule.contextLimit;
    expect(limit, BigInt.from(120000));
    await tester.enterText(_field('Compact at'), '5');
    await tester.pump();
    expect(
      find.text('Compact at must be a whole number from 10 to 100%.'),
      findsOneWidget,
    );
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pumpAndSettle();
    expect(bridge.modelRuleSaves, hasLength(1));
  });

  testWidgets('the prompt stack switches, adds and moves prompts', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await _pump(tester, bridge);
    await _tap(tester, find.text('Defaults for every model'));
    expect(find.text("Agent's system prompt"), findsOneWidget);
    expect(find.text("Agent's reminder prompt"), findsOneWidget);
    await _tap(tester, _switch("Agent's system prompt"));
    expect(_stack(bridge.modelRuleSaves.last.rule), [
      (null, api.PhonePromptPart.system, false),
      (null, api.PhonePromptPart.reminder, true),
    ]);
    await _tap(tester, find.text('Add prompt').first);
    // The phone's sheet slides up its own route; its list is a ChoicePage.
    final sheet = find.byWidgetPredicate((widget) => widget is ChoicePage);
    Finder inSheet(String text) =>
        find.descendant(of: sheet, matching: find.text(text));
    expect(inSheet('Terse replies'), findsOneWidget);
    expect(inSheet('Compaction'), findsOneWidget);
    // Every agent already gets Kanto as a system prompt.
    expect(inSheet('Kanto'), findsNothing);
    await _tap(tester, inSheet('Terse replies'));
    expect(sheet, findsNothing);
    expect(_stack(bridge.modelRuleSaves.last.rule), [
      (null, api.PhonePromptPart.system, false),
      ('terse', api.PhonePromptPart.system, true),
      (null, api.PhonePromptPart.reminder, true),
    ]);
    await _tap(tester, find.text('Terse replies'));
    expect(
      find.text("Linked: edits in the library show up everywhere it's used."),
      findsOneWidget,
    );
    await _tap(tester, find.byTooltip('More for Terse replies'));
    await _tap(tester, find.text('Send as reminder'));
    expect(_stack(bridge.modelRuleSaves.last.rule), [
      (null, api.PhonePromptPart.system, false),
      (null, api.PhonePromptPart.reminder, true),
      ('terse', api.PhonePromptPart.reminder, true),
    ]);
    await _tap(tester, find.byTooltip('More for Terse replies'));
    await _tap(tester, find.text('Remove'));
    expect(_stack(bridge.modelRuleSaves.last.rule), [
      (null, api.PhonePromptPart.system, false),
      (null, api.PhonePromptPart.reminder, true),
    ]);
    expect(find.text('Terse replies'), findsNothing);
  });

  testWidgets('a save against changed rules says so and shows them', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await _pump(tester, bridge);
    await _tap(tester, find.text('Defaults for every model'));
    bridge.modelRulesValue = modelRulesWith(
      bridge.modelRulesValue,
      _all,
      const api.PhoneModelRule(codemode: api.PhoneCodemode.on_),
      2,
    );
    await _tap(tester, find.widgetWithText(TextButton, 'Off'));
    expect(bridge.modelRuleSaves, isEmpty);
    expect(find.text('These rules changed elsewhere.'), findsOneWidget);
    expect(_picked(tester, 'On'), isTrue);
    await tester.pump(const Duration(seconds: 4));
  });

  testWidgets('reset puts every default back after a confirm', (
    tester,
  ) async {
    final bridge = FakeBridge();
    bridge.modelRulesValue = modelRulesWith(
      bridge.modelRulesValue,
      _all,
      const api.PhoneModelRule(codemode: api.PhoneCodemode.off, compactAt: 70),
      1,
    );
    await _pump(tester, bridge);
    await _tap(tester, find.text('Defaults for every model'));
    expect(_picked(tester, 'Off'), isTrue);
    expect(find.widgetWithText(TextField, '70'), findsOneWidget);
    await _tap(tester, find.byTooltip('More actions'));
    await _tap(tester, find.text('Reset to Kanto defaults'));
    expect(find.text('Reset to Kanto defaults?'), findsOneWidget);
    await _tap(tester, find.widgetWithText(FilledButton, 'Reset'));
    expect(bridge.modelRuleSaves.single.rule, const api.PhoneModelRule());
    expect(_picked(tester, 'Only'), isTrue);
    expect(find.widgetWithText(TextField, '70'), findsNothing);
    expect(find.byTooltip('More actions'), findsNothing);
  });
}
