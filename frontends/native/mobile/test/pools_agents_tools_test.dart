import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/grabber_sheet.dart' show PhoneSheetAction;
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/agents_page.dart';
import 'package:kanto/src/settings/pools_models_page.dart';
import 'package:kanto/src/settings/provider_tools_section.dart';
import 'package:kanto/src/settings/tools_permissions_page.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';

Future<void> pump(WidgetTester tester, Widget page) async {
  await tester.pumpWidget(MaterialApp(home: page));
  await tester.pumpAndSettle();
}

class _PoolReadBridge extends FakeBridge {
  int listReads = 0;
  int formReads = 0;

  @override
  Future<api.PoolListPage> poolRows(String machineId, {String? after}) async {
    if (++listReads == 1) throw StateError('private list marker');
    return super.poolRows(machineId, after: after);
  }

  @override
  Future<String> poolForm(String machineId) async {
    if (++formReads == 1) throw StateError('private form marker');
    return super.poolForm(machineId);
  }
}

class _ToolReadBridge extends FakeBridge {
  bool failProviderRead = false;
  int providerReads = 0;

  @override
  Future<String> providerTools(String machineId) async {
    providerReads++;
    if (failProviderRead) throw StateError('private provider lookup');
    return super.providerTools(machineId);
  }
}

void main() {
  testWidgets('provider changes stay locked until a refresh succeeds', (
    tester,
  ) async {
    final bridge = _ToolReadBridge()
      ..settingsSaveFails = true
      ..providerToolsValue = jsonEncode([
        {
          'name': 'web_search',
          'label': 'Web search',
          'provider_id': 'openai',
          'provider_label': 'OpenAI',
          'enabled': true,
          'account_id': 'work',
          'accounts': [
            {'id': 'work', 'label': 'Work'},
            {'id': 'home', 'label': 'Home'},
          ],
        },
      ]);
    await pump(tester, ToolsPermissionsPage(bridge: bridge, machineId: 'desk'));
    final toggle = find.descendant(
      of: find.byType(ProviderToolsSection),
      matching: find.byType(Switch),
    );
    bridge.failProviderRead = true;
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(find.text("Couldn't save."), findsOneWidget);
    expect(find.textContaining('Save failed'), findsNothing);
    expect(bridge.providerReads, 2);
    expect(bridge.providerToolChanges, isEmpty);
    expect(tester.widget<Switch>(toggle).onChanged, isNull);
    expect(
      find.descendant(
        of: find.byType(ProviderToolsSection),
        matching: find.text('OpenAI web search'),
      ),
      findsOneWidget,
    );
    // Two accounts: the row shows the pinned one and picks from a sheet.
    expect(
      find.descendant(
        of: find.byType(ProviderToolsSection),
        matching: find.text('Work'),
      ),
      findsOneWidget,
    );
    expect(find.byType(DropdownButtonFormField<String>), findsNothing);
    expect(find.textContaining('private provider lookup'), findsNothing);

    bridge.failProviderRead = false;
    bridge.settingsSaveFails = false;
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(bridge.providerReads, 4);
    expect(jsonDecode(bridge.providerToolChanges.single), {
      'tool_name': 'web_search',
      'expected_account_id': 'work',
      'expected_enabled': true,
      'account_id': 'work',
      'enabled': false,
    });
  });

  testWidgets('pools show their account count and a paused chip', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..poolsValue = [
        api.PoolRow(
          id: 'pool-1',
          label: 'Main pool',
          routing: 'In order',
          paused: true,
          retired: false,
          members: 3,
          revision: 1,
          aliases: const [],
        ),
      ];
    await pump(tester, PoolsModelsPage(bridge: bridge, machineId: 'machine-a'));

    expect(find.text('Main pool'), findsOneWidget);
    expect(find.text('3 accounts'), findsOneWidget);
    expect(find.text('Paused'), findsOneWidget);
  });

  testWidgets('search filters all saved pools without changing them', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..poolsValue = [
        for (var i = 0; i < 12; i++)
          api.PoolRow(
            id: 'pool-$i',
            label: 'Pool $i',
            routing: 'In order',
            paused: false,
            retired: false,
            members: 2,
            revision: 1,
            aliases: const [],
          ),
      ];
    await pump(tester, PoolsModelsPage(bridge: bridge, machineId: 'machine-a'));
    await tester.enterText(find.byType(TextField), 'pOoL 11');
    await tester.pumpAndSettle();
    expect(find.text('Pool 11'), findsOneWidget);
    expect(find.text('Pool 0'), findsNothing);
    await tester.enterText(find.byType(TextField), 'missing');
    await tester.pumpAndSettle();
    expect(find.text('No pools match'), findsOneWidget);
    expect(find.text('No pools yet'), findsNothing);
    await tester.enterText(find.byType(TextField), '');
    await tester.pumpAndSettle();
    expect(find.text('Pool 0'), findsOneWidget);
    expect(bridge.poolsValue, hasLength(12));
  });

  testWidgets('pool reads recover and a new pool saves', (tester) async {
    final bridge = _PoolReadBridge()
      ..poolFormValue = jsonEncode({
        'draft': {
          'slug': '',
          'label': '',
          'description': '',
          'paused': false,
          'members': [],
          'aliases': [],
          'strategy': 'quota_aware',
          'max_alternates': 1,
          'limits': {
            'concurrent_operations': 4,
            'physical_attempts': null,
            'reserved_tokens': null,
          },
          'reset_policy': 'manual_only',
        },
        'accounts': [
          {
            'provider_id': 'openai',
            'id': 'acc-1',
            'label': 'Main',
            'models': [
              {'id': 'gpt-5', 'label': 'GPT-5', 'protocol': 'OpenAiResponses'},
            ],
            'conversation_models': ['gpt-5'],
          },
        ],
        'routing_strategies': {'quota_aware': 'Most quota left'},
      });
    await pump(tester, PoolsModelsPage(bridge: bridge, machineId: 'machine-a'));
    expect(find.textContaining('private list marker'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(find.text('No pools yet'), findsOneWidget);

    await tester.tap(find.text('Add pool'));
    await tester.pumpAndSettle();
    final toast = find.text("Couldn't open the pool.");
    expect(toast, findsOneWidget);
    expect(find.textContaining('private form marker'), findsNothing);
    await dismissBanner(tester);
    await tester.tap(find.text('Add pool'));
    await tester.pumpAndSettle();
    expect(toast, findsNothing);
    expect(bridge.formReads, 2);
    expect(find.text('New pool'), findsOneWidget);

    await tester.enterText(find.byType(TextField).first, 'Shared model');
    await tester.pump();
    await tester.tap(find.text('Add account'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Main'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(PhoneSheetAction, 'Add pool'));
    await tester.pumpAndSettle();
    final draft = jsonDecode(bridge.savedPools.single)['draft'];
    expect(draft['label'], 'Shared model');
    expect(draft['slug'], 'shared-model');
    // The machine's routing defaults are kept.
    expect(draft['max_alternates'], 1);
    expect(draft['limits']['concurrent_operations'], 4);
    expect(draft['strategy'], 'quota_aware');
    expect(draft['reset_policy'], 'manual_only');
    expect(bridge.listReads, 3);
    expect(find.text('New pool'), findsNothing);
  });

  testWidgets('agents show their independent chat and subagent roles', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..agentsValue = [
        api.AgentRow(
          id: 'agent-1',
          name: 'Reviewer',
          role: 'Subagent',
          description: 'Reviews changes',
          modelLine: 'OpenAI · gpt-5',
          icon: 'agent',
        ),
      ];
    await pump(tester, AgentsPage(bridge: bridge, machineId: 'machine-a'));

    expect(find.text('Reviewer'), findsOneWidget);
    expect(find.text('Reviews changes · OpenAI · gpt-5'), findsOneWidget);
    expect(find.text('Add agent'), findsOneWidget);
    bridge.agentEditor = const api.AgentEditor(
      revision: 1,
      id: 'agent-1',
      name: 'Reviewer',
      main: false,
      subagent: true,
      description: 'Reviews changes',
      provider: 'openai',
      model: 'gpt-5',
      thinking: '',
      instructions: '',
      icon: 'agent',
    );
    await tester.tap(find.text('Reviewer'));
    await tester.pumpAndSettle();
    expect(find.text('Reviews changes'), findsOneWidget);
    expect(find.text('Use as a subagent'), findsOneWidget);
    expect(find.text('Saved model'), findsOneWidget);
    expect(find.text('gpt-5'), findsNothing);
  });
}
