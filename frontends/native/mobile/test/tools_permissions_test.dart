import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/browser_profiles_page.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:kanto/src/settings/tools_permissions_page.dart';

import 'support/fake_bridge.dart';

Future<FakeBridge> _page(WidgetTester tester, [FakeBridge? given]) async {
  final bridge = given ?? FakeBridge();
  await tester.pumpWidget(
    MaterialApp(
      home: ToolsPermissionsPage(bridge: bridge, machineId: 'desk'),
    ),
  );
  await tester.pumpAndSettle();
  return bridge;
}

Finder _switch(String title) => find.descendant(
  of: find.widgetWithText(PhoneSettingsTile, title),
  matching: find.byType(Switch),
);

bool _on(WidgetTester tester, String title) =>
    tester.widget<Switch>(_switch(title)).value;

Future<void> _tap(WidgetTester tester, String text) async {
  await tester.ensureVisible(find.text(text).last);
  await tester.pump();
  await tester.tap(find.text(text).last);
  await tester.pumpAndSettle();
}

Future<void> _back(WidgetTester tester) async {
  await tester.tap(find.byTooltip('Back to settings').last);
  await tester.pumpAndSettle();
}

api.PhoneToolRuleChange _last(FakeBridge bridge) =>
    bridge.toolRuleChanges.last.change;

void main() {
  testWidgets("the mock's rows: built-in, MCP and extension, Codemode", (
    tester,
  ) async {
    await _page(tester);
    for (final (label, meta) in [
      ('Run commands', 'Shell commands on this machine'),
      ('Edit files', 'Create, change and delete files'),
      ('Web search', 'Search and read web pages'),
      ('Browser', 'Agent profile: Sandbox'),
      ('Subagents', 'Hand separate work to another agent'),
      ('To-dos', 'Track steps for longer work'),
    ]) {
      expect(find.widgetWithText(PhoneSettingsTile, label), findsOneWidget);
      expect(find.text(meta), findsOneWidget);
      expect(_on(tester, label), isTrue);
    }
    expect(find.text('No MCP or extension tools'), findsOneWidget);
    expect(find.text('Codemode per model'), findsOneWidget);
    expect(
      find.text('Off, On or Only, and the guide each model gets'),
      findsOneWidget,
    );
    expect(find.text('Internet access'), findsNothing);

    await _tap(tester, 'To-dos');
    expect(find.text('When it asks'), findsNothing);
    await _tap(tester, 'Browser');
    expect(find.byType(BrowserProfilesPage), findsOneWidget);
  });

  testWidgets('a switch saves at once and holds while it saves', (
    tester,
  ) async {
    final bridge = await _page(tester);
    final save = Completer<void>();
    bridge.onSaveToolRule = () => save.future;
    await tester.tap(_switch('Run commands'));
    await tester.pump();
    expect(_on(tester, 'Run commands'), isFalse);
    save.complete();
    await tester.pumpAndSettle();
    expect(bridge.toolRuleChanges.single.tool, 'command_run');
    expect(_last(bridge), const api.PhoneToolRuleChange.turn(on_: false));
    expect(_on(tester, 'Run commands'), isFalse);
  });

  testWidgets('MCP and extension tools start off and offer On', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..toolRuleChoicesValue = const [
        api.ToolRuleChoice(
          tool: 'mcp:library:search',
          label: 'MCP Library · Search',
        ),
      ];
    await _page(tester, bridge);
    expect(find.text('No MCP or extension tools'), findsNothing);
    expect(_on(tester, 'MCP Library · Search'), isFalse);

    await _tap(tester, 'MCP Library · Search');
    expect(find.text('MCP or extension tool'), findsOneWidget);
    expect(find.text('Limit to'), findsNothing);
    await _tap(tester, 'When it asks');
    for (final label in ['Off', 'On', 'Always allow']) {
      expect(find.text(label), findsWidgets);
    }
    expect(find.text('Default'), findsNothing);
    await _tap(tester, 'On');
    expect(bridge.toolRuleChanges.single.tool, 'mcp:library:search');
    expect(
      _last(bridge),
      const api.PhoneToolRuleChange.approval(approval: api.PhoneApproval.ask),
    );
    await _back(tester);
    expect(_on(tester, 'MCP Library · Search'), isTrue);
  });

  testWidgets('a tool page saves when it asks and the project it applies to', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..projectChoices = const [
        api.ProjectChoice(
          value: 'kanto',
          label: 'kanto',
          directoryId: 'dir-kanto',
        ),
      ];
    await _page(tester, bridge);
    await _tap(tester, 'Run commands');
    expect(find.text('Built-in tool'), findsOneWidget);
    expect(find.text('Default'), findsOneWidget);
    expect(find.text('All projects'), findsOneWidget);
    expect(find.byTooltip('More actions'), findsNothing);

    await _tap(tester, 'When it asks');
    expect(find.text('Off'), findsWidgets);
    await _tap(tester, 'Always allow');
    expect(
      _last(bridge),
      const api.PhoneToolRuleChange.approval(
        approval: api.PhoneApproval.alwaysAllow,
      ),
    );
    expect(find.text('Always allow'), findsOneWidget);

    await _tap(tester, 'Applies to');
    await _tap(tester, 'kanto');
    expect(
      _last(bridge),
      const api.PhoneToolRuleChange.project(project: 'dir-kanto'),
    );
    expect(find.text('kanto'), findsOneWidget);

    await _back(tester);
    expect(find.text('Always allow · Limited'), findsOneWidget);
  });

  testWidgets('a limit list saves after a pause and says why it is refused', (
    tester,
  ) async {
    final bridge = await _page(tester);
    await _tap(tester, 'Web search');
    expect(find.text('Websites'), findsOneWidget);
    expect(find.text('Any'), findsOneWidget);
    expect(find.byType(TextField), findsNothing);

    await tester.tap(_switch('Websites'));
    await tester.pumpAndSettle();
    expect(
      _last(bridge),
      const api.PhoneToolRuleChange.limit(
        limit: api.PhoneToolLimit.hosts,
        text: '',
      ),
    );
    expect(find.text('Only these'), findsOneWidget);
    expect(find.text('One per line, like github.com'), findsOneWidget);

    await tester.enterText(find.byType(TextField), 'github.com');
    await tester.pump(const Duration(milliseconds: 300));
    expect(bridge.toolRuleChanges, hasLength(1));
    await tester.pump(const Duration(milliseconds: 400));
    await tester.pumpAndSettle();
    expect(
      _last(bridge),
      const api.PhoneToolRuleChange.limit(
        limit: api.PhoneToolLimit.hosts,
        text: 'github.com',
      ),
    );

    const why = '"GitHub.com" is not an exact lower-case host name.';
    bridge.toolRuleInvalid = why;
    await tester.enterText(find.byType(TextField), 'GitHub.com');
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pumpAndSettle();
    expect(find.text(why), findsOneWidget);
    expect(bridge.toolRuleChanges, hasLength(2));

    bridge.toolRuleInvalid = null;
    await tester.enterText(find.byType(TextField), 'github.com\nexample.org');
    await _back(tester);
    expect(
      _last(bridge),
      const api.PhoneToolRuleChange.limit(
        limit: api.PhoneToolLimit.hosts,
        text: 'github.com\nexample.org',
      ),
    );
    expect(find.text('Limited'), findsOneWidget);
  });

  testWidgets('Reset to default puts a changed tool back', (tester) async {
    final bridge = FakeBridge()
      ..toolRulesValue = [
        const api.ToolRuleRow(
          tool: 'file_patch',
          approval: api.PhoneApproval.alwaysAllow,
          builtIn: true,
          saved: true,
          paths: ['src'],
        ),
      ];
    await _page(tester, bridge);
    expect(find.text('Always allow · Limited'), findsOneWidget);
    await _tap(tester, 'Edit files');
    expect(find.text('src'), findsOneWidget);
    await tester.tap(find.byTooltip('More actions'));
    await tester.pumpAndSettle();
    await _tap(tester, 'Reset to default');
    expect(_last(bridge), const api.PhoneToolRuleChange.reset());
    expect(find.text('Default'), findsOneWidget);
    expect(find.text('Any'), findsOneWidget);
    expect(find.byTooltip('More actions'), findsNothing);
  });

  testWidgets('a refused switch says so once and goes back', (tester) async {
    final bridge = await _page(tester)
      ..toolRuleError = 'private rule detail';
    await tester.tap(_switch('Edit files'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't save."), findsOneWidget);
    expect(find.textContaining('private rule detail'), findsNothing);
    expect(_on(tester, 'Edit files'), isTrue);
    expect(bridge.toolRuleChanges, isEmpty);
    await tester.pump(const Duration(seconds: 4));
  });

  testWidgets('rules changed elsewhere are read again, not overwritten', (
    tester,
  ) async {
    final bridge = await _page(tester);
    bridge
      ..toolPolicyRevision = 5
      ..toolRulesValue = [
        const api.ToolRuleRow(
          tool: 'command_run',
          approval: api.PhoneApproval.off,
          builtIn: true,
          saved: true,
        ),
      ];
    await tester.tap(_switch('Edit files'));
    await tester.pumpAndSettle();
    expect(find.text('These rules changed elsewhere.'), findsOneWidget);
    expect(bridge.toolRuleChanges, isEmpty);
    expect(_on(tester, 'Run commands'), isFalse);
    expect(find.text('Edit files'), findsNothing);
    await tester.pump(const Duration(seconds: 4));
  });
}
