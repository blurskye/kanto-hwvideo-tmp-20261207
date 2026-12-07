import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/about_page.dart';
import 'package:kanto/src/settings/agent_editor_page.dart';
import 'package:kanto/src/settings/agents_page.dart';
import 'package:kanto/src/settings/connected_machines_page.dart';
import 'package:kanto/src/settings/notification_delivery.dart';
import 'package:kanto/src/settings/notifications_page.dart';
import 'package:kanto/src/settings/memory_page.dart';
import 'package:kanto/src/settings/skills_page.dart';
import 'package:kanto/src/settings/connectors_page.dart';
import 'package:kanto/src/settings/general_profile_page.dart';
import 'package:kanto/src/settings/extensions_mcp_page.dart';
import 'package:kanto/src/settings/phone_preferences.dart';
import 'package:kanto/src/settings/pools_models_page.dart';
import 'package:kanto/src/settings/provider_accounts_page.dart';
import 'package:kanto/src/settings/tools_permissions_page.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:kanto/src/settings/provider_tools_section.dart';
import 'package:kanto/src/settings/media_voice_page.dart';
import 'package:kanto/src/settings/model_overrides_page.dart';
import 'package:kanto/src/settings/quota_usage_page.dart';
import 'package:kanto/src/settings/settings_widgets.dart';
import 'package:kanto/src/theme.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';

// Settings pages the web's phone shots are compared with, on the same 390x844 DPR 1 surface.
const _phone = Size(390, 844);
const _desk = [
  api.MachineSummary(id: 'desk', label: 'Desk', isDefault: true),
];
const _machineA = [
  api.MachineSummary(id: 'machine-a', label: 'Desk', isDefault: true),
];

Future<void> _surface(
  WidgetTester tester,
  Brightness brightness,
  Widget home,
) async {
  tester.view.physicalSize = _phone;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  final theme = kantoTheme(brightness);
  await tester.pumpWidget(
    MaterialApp(debugShowCheckedModeBanner: false, theme: theme, home: home),
  );
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 400));
}

void main() {
  setUpAll(loadPhoneFonts);
  const package = MethodChannel('bot.kanto.flutter/app');
  setUp(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(package, (_) async => '0.1.0');
  });
  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(package, null);
  });

  for (final brightness in Brightness.values) {
    final mode = brightness.name;
    testWidgets('phone_skill_install ($mode)', (tester) async {
      final bridge = FakeBridge()
        ..skillPreviews = jsonEncode([
          {
            'name': 'code-review',
            'description': 'Review a change before it ships.',
            'has_scripts': false,
            'files': [
              {'path': 'SKILL.md', 'bytes': 3482},
              {'path': 'references/checklist.md', 'bytes': 1820},
            ],
            'total_files': 2,
            'instructions':
                '# Code review\n\nRead the diff and call out correctness, safety and missing tests.\n\nKeep comments small and concrete.',
          },
        ]);
      final preferences = PhonePreferences(bridge);
      await preferences.load();
      await _surface(
        tester,
        brightness,
        PhonePreferencesScope(
          preferences: preferences,
          child: SkillsPage(bridge: bridge, machineId: 'machine-a'),
        ),
      );
      await tester.tap(find.text('Add skill'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('From git URL…'));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byType(TextField),
        'https://github.com/owner/skills.git',
      );
      await tester.pump();
      await tester.tap(find.text('Preview'));
      await tester.pumpAndSettle();
      expect(find.text('Install to'), findsOneWidget);
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/phone_skill_install_$mode.png'),
      );
    });
    testWidgets('s03-notifications-action ($mode)', (tester) async {
      final bridge = FakeBridge()..devicePreferencesSaveFails = true;
      final preferences = PhonePreferences(bridge);
      await preferences.load();
      final delivery = NotificationDelivery(bridge, preferences)
        ..permission = 'granted';
      addTearDown(delivery.dispose);
      await _surface(
        tester,
        brightness,
        PhonePreferencesScope(
          preferences: preferences,
          child: NotificationDeliveryScope(
            delivery: delivery,
            child: const NotificationsPage(),
          ),
        ),
      );
      await tester.tap(find.text('Run finished'));
      await tester.pumpAndSettle();
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/s03-notifications-action-$mode.png'),
      );
    });
    testWidgets('phone pool routing controls and list label ($mode)', (
      tester,
    ) async {
      final bridge = FakeBridge(machines: _machineA)
        ..poolsValue = [
          api.PoolRow(
            id: 'pool-1',
            label: 'Work models',
            routing: 'Most quota left',
            paused: false,
            retired: false,
            members: 2,
            revision: 1,
            aliases: const [],
          ),
        ];
      await _surface(
        tester,
        brightness,
        PoolsModelsPage(bridge: bridge, machineId: 'machine-a'),
      );
      expect(find.text('2 accounts'), findsOneWidget);
      expect(find.text('Effort'), findsOneWidget);
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/phone_pool_routing_$mode.png'),
      );
      await tester.tap(find.text('Add pool'));
      await tester.pumpAndSettle();
      expect(find.text('No accounts yet'), findsOneWidget);
      expect(find.text('Pick accounts by'), findsNothing);
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/phone_pool_editor_$mode.png'),
      );
    });
    testWidgets('phone provider rejection keeps the connection form ($mode)', (
      tester,
    ) async {
      final bridge = FakeBridge(machines: _machineA)
        ..accountsPageValue = api.AccountsPage(
          accounts: [
            api.ProviderAccountRow(
              providerId: 'openai',
              providerLabel: 'OpenAI',
              accountId: 'work',
              label: 'Work key',
              statusLine: 'Private status',
              enabled: true,
              revision: 1,
              canChange: true,
              pauseLabel: 'Pause',
            ),
          ],
        )
        ..apiKeyProvidersValue = [
          api.ProviderChoice(id: 'openai', label: 'OpenAI', method: 'api_key'),
        ]
        ..accountActionError = 'Private rejection';
      await _surface(
        tester,
        brightness,
        ProviderAccountsPage(bridge: bridge, machineId: 'machine-a'),
      );
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/phone_provider_account_$mode.png'),
      );
      await tester.tap(find.text('Add provider'));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.descendant(
          of: find.widgetWithText(PhoneField, 'Name'),
          matching: find.byType(TextField),
        ),
        'Main',
      );
      await tester.enterText(
        find.descendant(
          of: find.byType(PhoneSecretInput),
          matching: find.byType(TextField),
        ),
        'test-key',
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Connect'));
      await tester.pumpAndSettle();
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/phone_provider_action_$mode.png'),
      );
    });
    testWidgets('phone memory save feedback ($mode)', (tester) async {
      final bridge = FakeBridge(machines: _desk)
        ..memorySaveError = StateError('private memory marker');
      await _surface(
        tester,
        brightness,
        MemoryPage(bridge: bridge, machineId: 'desk'),
      );
      await tester.tap(find.byType(Switch).first);
      await tester.pumpAndSettle();
      expect(find.text("Couldn't save memory settings."), findsOneWidget);
      expect(find.textContaining('private memory marker'), findsNothing);
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/phone_memory_action_$mode.png'),
      );
    });
    for (final (file, build) in <(String, Widget Function(FakeBridge))>[
      (
        's01-app',
        (bridge) => GeneralProfilePage(
          bridge: bridge,
          machineId: 'desk',
          onOpenMachine: (_) async {},
        ),
      ),
      (
        's19-machines',
        (bridge) => ConnectedMachinesPage(bridge: bridge, activeMachineId: 'desk'),
      ),
    ]) {
      testWidgets('$file ($mode)', (tester) async {
        final bridge = FakeBridge(
          machines: const [
            api.MachineSummary(
              id: 'desk',
              label: 'Desk computer',
              isDefault: true,
            ),
            api.MachineSummary(
              id: 'lab',
              label: 'Research VPS',
              isDefault: false,
            ),
          ],
        );
        bridge
          ..pairedDevicesValue = [
            api.DeviceRow(id: 'phone-1', name: 'Kanto app', enabled: true),
          ]
          ..accountValue = api.AccountStatus(
            username: 'owner',
            hasPassword: true,
          )
          ..machineDetailsValue.addAll({
            for (final id in ['desk', 'lab'])
              id: api.MachineDetails(
                machineId: id,
                runtimeId: 'runtime-$id',
                machineName: id == 'desk' ? 'Desk computer' : 'Research VPS',
                platform: 'linux',
                pairedDeviceCount: 1,
              ),
          });
        final preferences = PhonePreferences(bridge);
        addTearDown(preferences.dispose);
        await preferences.load();
        await _surface(
          tester,
          brightness,
          PhonePreferencesScope(preferences: preferences, child: build(bridge)),
        );
        if (file == 's19-machines') {
          expect(find.text('In use · Default'), findsNothing);
          expect(find.text('Kanto app'), findsOneWidget);
        } else {
          expect(find.text('Linux · 1 device'), findsNWidgets(2));
          expect(find.text('In use'), findsOneWidget);
        }
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/$file-$mode.png'),
        );
      });
    }
    if (brightness == Brightness.dark) {
      testWidgets('phone agents and rejected draft', (tester) async {
        final bridge = FakeBridge(machines: _desk)
          ..agentsValue = [
            api.AgentRow(
              id: 'reviewer',
              name: 'Reviewer',
              role: 'Subagent',
              description: 'Reviews changes',
              modelLine: '',
              icon: 'agent',
            ),
          ]
          ..failAgentSave = true;
        await _surface(
          tester,
          brightness,
          AgentsPage(bridge: bridge, machineId: 'desk'),
        );
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/phone_agents_dark.png'),
        );
        await tester.tap(find.text('Add agent'));
        await tester.pumpAndSettle();
        await tester.enterText(find.byType(TextField).first, 'New reviewer');
        await tester.pump();
        await tester.tap(find.text('Add agent'));
        await tester.pumpAndSettle();
        expect(find.byType(AgentEditorPage), findsOneWidget);
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/phone_agent_action_dark.png'),
        );
      });

      testWidgets('phone saved agent model without a label', (tester) async {
        final bridge = FakeBridge()
          ..agentEditor = const api.AgentEditor(
            revision: 1,
            id: 'reviewer',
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
        await _surface(
          tester,
          brightness,
          AgentEditorPage(bridge: bridge, machineId: 'desk', id: 'reviewer'),
        );
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/phone_agent_saved_model_dark.png'),
        );
      });

      testWidgets('phone rejected shared settings form', (tester) async {
        final bridge = FakeBridge(machines: _desk)..settingsSaveFails = true;
        await _surface(
          tester,
          brightness,
          ExtensionsMcpPage(bridge: bridge, machineId: 'desk'),
        );
        await tester.tap(find.text('Add extension'));
        await tester.pumpAndSettle();
        await tester.tap(find.text('Instruction bundle'));
        await tester.pumpAndSettle();
        final name = find.byType(TextFormField).first;
        await tester.enterText(name, 'Review');
        await tester.tap(find.text('Install'));
        await tester.pumpAndSettle();
        final input = tester.widget<EditableText>(
          find.descendant(of: name, matching: find.byType(EditableText)),
        );
        expect(input.controller.text, 'Review');
        expect(input.focusNode.hasFocus, isFalse);
        expect(
          find.text("Couldn't save the instructions."),
          findsOneWidget,
        );

        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/phone_settings_form_action_dark.png'),
        );
      });

      testWidgets('phone unconfirmed update recovery', (tester) async {
        final bridge = FakeBridge()
          ..updateSettingsValue =
              '{"revision":7,"daemon":{"version":"0.1.0"},"update_support":{"state":"installation_owner","policy":"review"}}'
          ..updateCheckValue =
              '{"state":"available","checked_at":"2026-11-03","candidate":{"version":"0.1.1"},"candidate_id":"candidate-one"}'
          ..updateApplyFails = true;
        await _surface(
          tester,
          brightness,
          AboutUpdatesPage(bridge: bridge, machineId: 'desk'),
        );
        for (final action in [
          'Check for updates',
          'Review',
          'Update server',
        ]) {
          // The sheet's button sits over the page's section of the same name.
          final button = find.text(action).last;
          expect(button.hitTestable(), findsOneWidget);
          await tester.tap(button);
          await tester.pumpAndSettle();
        }
        expect(bridge.updateChecks, [7]);
        expect(bridge.updatePreviews, [(7, 'candidate-one')]);
        expect(bridge.updateApplies, hasLength(1));
        // The sheet closes on a tap outside it.
        await tester.tapAt(const Offset(10, 10));
        await tester.pumpAndSettle();
        expect(find.text("The last update wasn't confirmed"), findsOneWidget);
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/phone_update_recovery_dark.png'),
        );
      });

      testWidgets('phone provider tool refresh lock', (tester) async {
        final bridge = FakeBridge(machines: _desk)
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
        await _surface(
          tester,
          brightness,
          ToolsPermissionsPage(bridge: bridge, machineId: 'desk'),
        );
        await tester.tap(
          find.descendant(
            of: find.byType(ProviderToolsSection),
            matching: find.byType(Switch),
          ),
        );
        await tester.pumpAndSettle();
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/phone_provider_tool_action_dark.png'),
        );
      });

      testWidgets('phone proxy password validation', (tester) async {
        await _surface(
          tester,
          brightness,
          ConnectedMachinesPage(bridge: FakeBridge(machines: _desk)),
        );
        await tester.pumpAndSettle();
        await tester.scrollUntilVisible(
          find.text('Add proxy'),
          200,
          scrollable: find.byType(Scrollable).first,
        );
        await tester.tap(find.text('Add proxy'));
        await tester.pumpAndSettle();
        await tester.enterText(find.byType(TextFormField).at(0), 'Office');
        await tester.enterText(
          find.byType(TextFormField).at(1),
          'https://proxy.example.com',
        );
        await tester.enterText(find.byType(TextFormField).at(2), 'alice');
        FocusManager.instance.primaryFocus?.unfocus();
        await tester.tap(find.text('Done'));
        await tester.pumpAndSettle();
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/phone_proxy_password_dark.png'),
        );
      });

      testWidgets('phone partial media choices', (tester) async {
        final bridge = FakeBridge(machines: _desk)
          ..mediaPreferences = const api.MediaPreferences(
            revision: 1,
            selections: ['route', '', '', '', ''],
            choices: [],
            partial: true,
            allowProviderUpload: false,
            allowMicrophone: false,
            captureLimitSeconds: 60,
            autoplaySpeech: false,
          );
        await _surface(
          tester,
          brightness,
          MediaVoicePage(bridge: bridge, machineId: 'desk'),
        );
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/phone_media_choices_dark.png'),
        );
      });

      testWidgets('phone truncated usage identifies the incomplete totals', (
        tester,
      ) async {
        final bridge = FakeBridge(machines: _desk)
          ..usageSummaryValue = const api.UsageSummary(
            from: 1791072000,
            until: 1793664000,
            granularity: api.UsageGranularity.day,
            totalTokensPartial: true,
            requests: 12,
            succeeded: 10,
            failed: 2,
            inputTokens: 1000,
            outputTokens: null,
            costs: [
              api.UsageCost(
                currency: 'USD',
                basis: api.UsageCostBasis.providerBilled,
                millionths: 420000,
              ),
            ],
            truncated: true,
            providers: [
              api.UsageProviderTotal(
                id: 'openai',
                label: 'OpenAI',
                requests: 12,
                tokens: null,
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
                startsAt: 1793577600,
                totalTokensPartial: false,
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
        await _surface(
          tester,
          brightness,
          QuotaUsagePage(bridge: bridge, machineId: 'desk'),
        );
        expect(find.textContaining('Partial results.'), findsOneWidget);
        expect(find.text(r'$0.42'), findsNWidgets(2));
        expect(
          tester.widget<Text>(find.byKey(const ValueKey('usage-total-requests'))).data,
          '12 requests · Billed',
        );
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/phone_usage_quiet_dark.png'),
        );
      });

      testWidgets('phone model rule save failure keeps the choice', (
        tester,
      ) async {
        final bridge = FakeBridge(machines: _desk)
          ..modelRuleError = 'private rules';
        await _surface(
          tester,
          brightness,
          ModelOverridesPage(bridge: bridge, machineId: 'desk'),
        );
        await tester.tap(find.text('Defaults for every model'));
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(TextButton, 'Off'));
        await tester.pumpAndSettle();
        expect(bannerWith(PhoneSettingsFeedback.saveFailure), findsOneWidget);
        expect(find.textContaining('private'), findsNothing);
        expect(bridge.modelRuleSaves, isEmpty);
        final only = find.ancestor(
          of: find.widgetWithText(TextButton, 'Only'),
          matching: find.byWidgetPredicate(
            (widget) =>
                widget is Semantics && widget.properties.selected != null,
          ),
        );
        final choice = tester.widget<Semantics>(only.first);
        expect(choice.properties.selected, isTrue);
        await tester.pump(const Duration(seconds: 4));
      });

      testWidgets('settings tool rules add a rule', (tester) async {
        final bridge = FakeBridge(machines: _desk)
          ..toolRuleChoicesValue = const [
            api.ToolRuleChoice(
              tool: 'mcp:library:search',
              label: 'MCP Library · Search',
            ),
            api.ToolRuleChoice(
              tool: 'extension:notes:read',
              label: 'Notes · Read',
            ),
          ];
        await _surface(
          tester,
          brightness,
          ToolsPermissionsPage(bridge: bridge, machineId: 'desk'),
        );
        expect(find.text('MCP and extension tools'), findsOneWidget);
        await tester.ensureVisible(find.text('Notes · Read'));
        await tester.pump();
        await tester.tap(
          find.descendant(
            of: find.widgetWithText(PhoneSettingsTile, 'Notes · Read'),
            matching: find.byType(Switch),
          ),
        );
        await tester.pumpAndSettle();
        expect(bridge.toolRuleChanges.single.tool, 'extension:notes:read');
        expect(
          bridge.toolRuleChanges.single.change,
          const api.PhoneToolRuleChange.turn(on_: true),
        );
        // The Saved tick only flashes; the golden shows the page settled.
        await tester.pump(const Duration(seconds: 2));
        await tester.pumpAndSettle();
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/settings_tool_rules_dark.png'),
        );
      });

      testWidgets('phone rejected tool rule says so once', (tester) async {
        final bridge = FakeBridge(machines: _desk)
          ..toolRuleError = 'Private rule rejection';
        await _surface(
          tester,
          brightness,
          ToolsPermissionsPage(bridge: bridge, machineId: 'desk'),
        );
        await tester.tap(find.text('Run commands'));
        await tester.pumpAndSettle();
        await tester.tap(find.text('When it asks'));
        await tester.pumpAndSettle();
        await tester.tap(find.text('Always allow').last);
        await tester.pumpAndSettle();
        expect(find.text("Couldn't save."), findsOneWidget);
        expect(find.textContaining('Private rule'), findsNothing);
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/phone_tool_rule_action_dark.png'),
        );
        await tester.pump(const Duration(seconds: 4));
      });
    }
    final pages = <(String, Widget Function(FakeBridge))>[
      (
        'phone_add_remote_machine',
        (bridge) => GeneralProfilePage(
          bridge: bridge,
          machineId: 'machine-a',
          onOpenMachine: (_) async {},
        ),
      ),
      (
        'phone_licences',
        (bridge) => AboutUpdatesPage(bridge: bridge, machineId: 'machine-a'),
      ),
      (
        'phone_pool_list',
        (bridge) => PoolsModelsPage(bridge: bridge, machineId: 'machine-a'),
      ),
      (
        'settings_providers',
        (bridge) =>
            ProviderAccountsPage(bridge: bridge, machineId: 'machine-a'),
      ),
      (
        'settings_tools',
        (bridge) =>
            ToolsPermissionsPage(bridge: bridge, machineId: 'machine-a'),
      ),
      (
        'settings_connectors',
        (bridge) => ConnectorsPage(bridge: bridge, machineId: 'machine-a'),
      ),
    ];
    for (final (file, build) in pages) {
      testWidgets('$file ($mode)', (tester) async {
        final bridge = file == 'settings_tools'
            ? (FakeBridge(
                  machines: const [
                    api.MachineSummary(
                      id: 'machine-a',
                      label: 'Desk',
                      isDefault: true,
                    ),
                  ],
                )
                ..toolRulesValue = [
                  for (final tool in [
                    'command_run',
                    'file_patch',
                    'web_search',
                    'browser',
                    'subagent_start',
                    'todo_write',
                  ])
                    api.ToolRuleRow(
                      tool: tool,
                      approval: tool == 'web_search'
                          ? api.PhoneApproval.off
                          : api.PhoneApproval.ask,
                      builtIn: true,
                      saved: tool == 'web_search',
                    ),
                ])
            : FakeBridge(machines: _machineA);
        if (file == 'settings_providers') {
          // The mock's sample accounts.
          bridge.accountsPageValue = api.AccountsPage(
            accounts: [
              for (final (provider, label, account) in [
                ('opencode-zen', 'OpenCode Zen', 'Main'),
                ('openai-codex', 'OpenAI Codex', 'Workspace'),
                ('claude-subscription', 'Claude Subscription', 'Main'),
                ('openrouter', 'OpenRouter', 'Main'),
                ('openai', 'OpenAI', 'API'),
              ])
                api.ProviderAccountRow(
                  providerId: provider,
                  providerLabel: label,
                  accountId: '$provider-$account',
                  label: account,
                  statusLine: '$label · Ready',
                  enabled: true,
                  revision: 1,
                  canChange: true,
                  pauseLabel: 'Pause',
                ),
            ],
          );
        }
        if (file == 'settings_connectors') {
          // The mock's sample connections.
          bridge.connectorsValue = [
            for (final (id, label, service) in [
              ('kanto', 'Kanto on Telegram', 'Telegram'),
              ('market', '#market-watch', 'Slack'),
              ('forge', 'Forge on Telegram', 'Telegram'),
              ('launch', '#launch', 'Slack'),
              ('research', 'Research server', 'Discord'),
            ])
              api.ConnectorRow(
                id: id,
                label: label,
                service: service,
                status: 'Connected',
                explanation: '',
              ),
          ];
        }
        if (file == 'phone_add_remote_machine') {
          bridge.machineDetailsValue['machine-a'] = const api.MachineDetails(
            machineId: 'machine-a',
            runtimeId: 'runtime-a',
            platform: 'linux',
            pairedDeviceCount: 1,
          );
        }
        final preferences = PhonePreferences(bridge);
        await preferences.load();
        await _surface(
          tester,
          brightness,
          PhonePreferencesScope(preferences: preferences, child: build(bridge)),
        );
        if (file == 'phone_add_remote_machine') {
          await tester.tap(find.text('Add remote machine'));
          await tester.pumpAndSettle();
          expect(find.text('Add a machine'), findsOneWidget);
        }
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/${file}_$mode.png'),
        );
      });
    }
  }
}
