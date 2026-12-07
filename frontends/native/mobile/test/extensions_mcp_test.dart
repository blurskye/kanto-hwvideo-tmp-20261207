import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart'
    show Int64List;
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/settings/phone_settings_dropdown.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/extensions_mcp_page.dart';
import 'package:kanto/src/settings/settings_widgets.dart';

import 'support/fake_bridge.dart';

/// The text field under a label-above field.
Finder field(String label) => find.descendant(
  of: find.widgetWithText(PhoneField, label),
  matching: find.byType(TextFormField),
);

Future<void> pump(WidgetTester tester, Widget page) async {
  await tester.pumpWidget(MaterialApp(home: page));
  await tester.pumpAndSettle();
}

class _ExtensionReadBridge extends FakeBridge {
  int reads = 0;

  @override
  Future<api.PhoneMcpPage> mcpList(String machineId, {String? after}) async {
    if (++reads == 1) throw StateError('private server lookup');
    return super.mcpList(machineId, after: after);
  }
}

void main() {
  testWidgets('server reads recover silently without showing discovery', (
    tester,
  ) async {
    final bridge = _ExtensionReadBridge()
      ..extensionsValue = [
        api.PhoneExtensionView(
          reference: api.PhoneExtensionRef(id: 'github', revision: 1),
          name: 'Github helper',
          version: '1.2.0',
          kind: 'Plugin',
          enabled: true,
          availableTools: ['read', 'write'],
          grantedTools: ['read', 'write'],
          instructionsGranted: false,
          digest: 'digest',
          versions: Int64List.fromList([1]),
        ),
      ]
      ..mcpValue = [
        api.PhoneMcpServer(
          reference: api.PhoneMcpRef(id: 'docs', revision: 1),
          name: 'docs-server',
          definition: '{}',
          enabled: false,
          tools: [
            for (final name in ['read', 'search', 'list'])
              api.PhoneMcpTool(name: name, description: '', inputSchema: '{}'),
          ],
          grantedTools: ['read'],
          discovery: 'Private discovery detail',
        ),
      ];
    await pump(tester, ExtensionsMcpPage(bridge: bridge, machineId: 'desk'));

    expect(find.text('Github helper'), findsOneWidget);
    expect(
      find.text('2 of 2 tools on · Version 1.2.0'),
      findsOneWidget,
    );
    expect(bridge.reads, 1);
    expect(find.text('docs-server'), findsNothing);
    expect(find.textContaining('private server lookup'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    await tester.pump();
    expect(bridge.reads, 2);
    expect(find.text('docs-server'), findsOneWidget);
    expect(find.text('1 of 3 tools on'), findsOneWidget);
    expect(find.textContaining('Private discovery detail'), findsNothing);
    expect(find.text('Off'), findsOneWidget);
    expect(find.byType(Switch), findsNothing);
  });

  testWidgets('advanced server settings keep the project and secret binding', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..botProjectsValue = const [
        api.ProjectChoice(value: 'proj-42', label: 'Team docs'),
      ];
    await pump(tester, ExtensionsMcpPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.text('Add server'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New server'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Local command'));
    await tester.pumpAndSettle();
    await tester.enterText(field('Name'), 'Docs');
    await tester.enterText(field('Command'), 'docs');
    await tester.ensureVisible(find.text('Advanced'));
    await tester.pump();
    await tester.tap(find.text('Advanced'));
    await tester.pumpAndSettle();
    final project = find.byType(PhoneSettingsDropdown<String>);
    await tester.ensureVisible(project);
    await tester.pump();
    await tester.tap(project);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Team docs').last);
    await tester.pumpAndSettle();
    expect(find.text('proj-42'), findsNothing);
    final binding = {
      'name': 'API_KEY',
      'secret': {'id': 'team-key', 'revision': 7},
    };
    final secrets = field('Secrets');
    await tester.ensureVisible(secrets);
    await tester.enterText(secrets, jsonEncode([binding]));
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    final saved = jsonDecode(bridge.savedMcpServers.single);
    expect(saved['definition']['transport']['project_id'], 'proj-42');
    expect(saved['definition']['transport']['environment'], [binding]);
  });

  testWidgets('a pasted MCP config is imported, a definition is saved', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pump(tester, ExtensionsMcpPage(bridge: bridge, machineId: 'desk'));
    Future<void> paste(String json) async {
      await tester.tap(find.text('Add server'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Import JSON…'));
      await tester.pumpAndSettle();
      expect(find.text('Import server'), findsOneWidget);
      await tester.enterText(field('Server JSON'), json);
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
    }

    const config =
        '{"mcpServers":{"files":{"command":"npx",'
        '"args":["-y","files"],"env":{"TOKEN":"value"}}}}';
    await paste(config);
    expect(bridge.importedMcpConfigs, [config]);
    expect(bridge.savedMcpServers, isEmpty);
    expect(find.text('Import server'), findsNothing);

    const definition =
        '{"id":"docs","label":"Docs","transport":'
        '{"kind":"streamable_http","endpoint":"https://example.test/mcp",'
        '"bearer":null}}';
    await paste(definition);
    final saved = jsonDecode(bridge.savedMcpServers.single);
    expect(saved['definition'], jsonDecode(definition));
    expect(bridge.importedMcpConfigs, hasLength(1));

    await paste('not json');
    expect(find.text("Couldn't read the JSON."), findsOneWidget);
    expect(find.text('Import server'), findsOneWidget);
    expect(bridge.savedMcpServers, hasLength(1));
    await tester.pump(const Duration(seconds: 4));
  });

  testWidgets('empty lists say so', (tester) async {
    await pump(
      tester,
      ExtensionsMcpPage(bridge: FakeBridge(), machineId: 'desk'),
    );

    expect(find.text('No extensions yet'), findsOneWidget);
    expect(find.text('Add extension'), findsOneWidget);
    expect(find.text('Add server'), findsOneWidget);
    expect(find.text('No servers yet'), findsOneWidget);
  });
}
