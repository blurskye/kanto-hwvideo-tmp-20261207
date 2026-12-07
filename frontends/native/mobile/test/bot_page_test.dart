import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:image/image.dart' as image;
import 'package:kanto/src/avatar_picture.dart';
import 'package:kanto/src/bot_avatar.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:kanto/src/sidebar/bot_page.dart';
import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';

const _agents = [
  api.AgentChoice(
    id: 'main',
    name: 'Main',
    isMainAgent: true,
    isSubagent: false,
    defaultEffort: 'high',
    defaultEffortLabel: 'High',
  ),
];

const _models = [
  api.ProviderModels(
    providerId: 'deepseek',
    accountId: 'local',
    accountLabel: 'DeepSeek',
    ready: true,
    models: [
      api.ModelChoice(
        id: 'flash',
        label: 'Flash',
        protocol: api.PhoneModelProtocol.openAiCompatible,
        supportsForcedToolChoice: false,
        efforts: [
          api.EffortOption(key: 'default', label: 'Default'),
          api.EffortOption(key: 'low', label: 'Low'),
          api.EffortOption(key: 'high', label: 'High'),
        ],
        speedVariants: [],
      ),
    ],
  ),
];

const _flash = api.PhoneModelSelection.direct(
  providerId: 'deepseek',
  accountId: 'local',
  modelId: 'flash',
  protocol: api.PhoneModelProtocol.openAiCompatible,
);

const _noProjects = api.BotProjects(
  rows: [],
  anyProject: false,
);

const _bot = api.BotInfo(
  id: 'bot',
  name: 'Researcher',
  icon: '',
  avatarSeed: 'original',
  instructions: '',
  agentId: 'main',
  modelSelection: _flash,
  provider: 'deepseek',
  model: 'flash',
  effort: 'low',
  tag: '',
  browser: false,
  engine: api.BotEngine.host(),
  askFirst: [],
  secrets: [],
  projects: _noProjects,
  revision: 1,
);

FakeBridge _bridge() => FakeBridge()
  ..agentChoices = _agents
  ..modelChoices = _models
  ..bots = [_bot];

/// Opens the page from a button so it can close like it does in the app.
Future<void> _open(
  WidgetTester tester,
  FakeBridge bridge, {
  api.BotInfo? bot,
  AvatarImagePicker? pickImage,
}) async {
  tester.view.physicalSize = const Size(390, 2600);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.dark),
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () => Navigator.of(context).push<void>(
              MaterialPageRoute(
                builder: (_) => BotPage(
                  bridge: bridge,
                  machineId: 'm',
                  bot: bot,
                  pickImage: pickImage,
                ),
              ),
            ),
            child: const Text('Open'),
          ),
        ),
      ),
    ),
  );
  await tester.tap(find.text('Open'));
  await tester.pumpAndSettle();
}

Finder _tile(String title) => find.widgetWithText(PhoneSettingsTile, title);

Finder _switchOf(String title) => find.descendant(
  of: _tile(title),
  matching: find.byType(PhoneSettingsSwitch),
);

Future<void> _closeSheet(WidgetTester tester) async {
  await tester.tapAt(const Offset(195, 20));
  await tester.pumpAndSettle();
}

Future<void> _done(WidgetTester tester) async {
  await tester.pumpWidget(const SizedBox.shrink());
  await tester.pump(const Duration(seconds: 5));
}

void main() {
  test('the delete line says what goes with the bot', () {
    expect(
      botRemovalText(
        const api.BotBelongingsView(
          schedules: 0,
          channels: 0,
          secrets: 0,
          projects: 0,
        ),
      ),
      'Its chats stay. It stops answering.',
    );
    expect(
      botRemovalText(
        const api.BotBelongingsView(
          schedules: 2,
          channels: 1,
          secrets: 3,
          projects: 0,
        ),
      ),
      'Its chats stay. Deleted with it: 2 schedules, 1 channel link and '
      '3 secrets.',
    );
  });

  test('status is the running chat, else the next run', () {
    final now = DateTime(2026, 11, 30, 9);
    final tomorrow = DateTime(2026, 12, 1, 2).millisecondsSinceEpoch ~/ 1000;
    final next = api.ScheduleRow(
      id: 's',
      revision: 1,
      name: 'Morning',
      definition: '{}',
      needsApproval: false,
      paused: false,
      nextAt: tomorrow,
      botId: 'bot',
    );
    expect(botStatus(_bot, const [], const [], now), 'Idle');
    expect(
      botStatus(_bot, const [], [next], now),
      'Idle · next run tomorrow 2:00',
    );
    expect(
      botStatus(
        _bot,
        const [
          api.ProjectGroup(
            title: 'Lab',
            chats: [
              api.ChatSummary(
                unread: 0,
                id: 1,
                title: 'Price check',
                runningRunId: 'r',
                botIds: ['bot'],
              ),
            ],
          ),
        ],
        [next],
        now,
      ),
      'Running · Price check',
    );
  });

  testWidgets('a new bot is added once it has a name', (tester) async {
    final bridge = _bridge();
    await _open(tester, bridge);
    expect(find.text('New bot'), findsOneWidget);
    final add = find.widgetWithText(TextButton, 'Add');
    expect(tester.widget<TextButton>(add).onPressed, isNull);
    await tester.tap(find.text('Name your bot'));
    await tester.pumpAndSettle();
    expect(find.text('Name and tag'), findsOneWidget);
    await tester.enterText(
      find.widgetWithText(TextField, 'Name your bot'),
      'Scout',
    );
    await tester.enterText(
      find.widgetWithText(TextField, 'Support, Research…'),
      'Support',
    );
    await _closeSheet(tester);
    await tester.tap(_tile('Model'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Flash').last);
    await tester.pumpAndSettle();
    expect(find.text('High'), findsOneWidget);
    expect(find.text('Default'), findsNothing);
    await tester.tap(add);
    await tester.pumpAndSettle();
    final saved = bridge.savedBots.single;
    expect(saved.name, 'Scout');
    expect(saved.tag, 'Support');
    expect(saved.agentId, 'main');
    expect(saved.modelSelection, _flash);
    expect(saved.effort, 'high');
    expect(saved.engine, const api.BotEngine.host());
    expect(saved.projects.rows, isEmpty);
    expect(find.byType(BotPage), findsNothing);
    await _done(tester);
  });

  testWidgets('a taken name keeps Add off', (tester) async {
    final bridge = _bridge();
    await _open(tester, bridge);
    await tester.tap(find.text('Name your bot'));
    await tester.pumpAndSettle();
    await tester.enterText(
      find.widgetWithText(TextField, 'Name your bot'),
      'researcher',
    );
    await _closeSheet(tester);
    expect(find.text('That name is taken.'), findsOneWidget);
    final add = find.widgetWithText(TextButton, 'Add');
    expect(tester.widget<TextButton>(add).onPressed, isNull);
    await _done(tester);
  });

  testWidgets('Cancel asks before it drops a started bot', (tester) async {
    final bridge = _bridge();
    await _open(tester, bridge);
    await tester.tap(find.text('Name your bot'));
    await tester.pumpAndSettle();
    await tester.enterText(
      find.widgetWithText(TextField, 'Name your bot'),
      'Scout',
    );
    await _closeSheet(tester);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(find.text('Discard this bot?'), findsOneWidget);
    expect(find.text("It hasn't been added yet."), findsOneWidget);
    await tester.tap(find.widgetWithText(FilledButton, 'Discard'));
    await tester.pumpAndSettle();
    expect(find.byType(BotPage), findsNothing);
    expect(bridge.savedBots, isEmpty);
    await _done(tester);
  });

  testWidgets('an existing bot saves a switch at once', (tester) async {
    final bridge = _bridge();
    await _open(tester, bridge, bot: _bot);
    expect(find.text('Researcher'), findsWidgets);
    expect(find.text('Idle'), findsOneWidget);
    await tester.tap(_switchOf('Uses its browser'));
    await tester.pump();
    await tester.pump();
    expect(bridge.savedBots.single.browser, isTrue);
    expect(find.text('Saved'), findsOneWidget);
    await tester.pumpAndSettle();
    await _done(tester);
  });

  testWidgets('instructions save after a pause', (tester) async {
    final bridge = _bridge();
    await _open(tester, bridge, bot: _bot);
    final own = find.text('Only Researcher');
    await tester.ensureVisible(own);
    await tester.pumpAndSettle();
    await tester.tap(own);
    await tester.pumpAndSettle();
    await tester.enterText(
      find.widgetWithText(TextField, 'What Researcher does and how it works.'),
      'Cite primary sources.',
    );
    await tester.pump(const Duration(milliseconds: 300));
    expect(bridge.savedBots, isEmpty);
    await tester.pump(const Duration(milliseconds: 400));
    await tester.pumpAndSettle();
    expect(bridge.savedBots.single.instructions, 'Cite primary sources.');
    await _done(tester);
  });

  testWidgets('a bot changed elsewhere keeps both changes', (tester) async {
    final bridge = _bridge()..botSaveConflicts = 1;
    await _open(tester, bridge, bot: _bot);
    bridge.bots = [
      api.BotInfo(
        id: _bot.id,
        name: _bot.name,
        icon: _bot.icon,
        avatarSeed: _bot.avatarSeed,
        instructions: _bot.instructions,
        agentId: _bot.agentId,
        modelSelection: _bot.modelSelection,
        provider: _bot.provider,
        model: _bot.model,
        effort: _bot.effort,
        tag: 'Research',
        browser: false,
        engine: _bot.engine,
        askFirst: const [],
        secrets: const [],
        projects: _noProjects,
        revision: 2,
      ),
    ];
    await tester.tap(_switchOf('Uses its browser'));
    await tester.pumpAndSettle();
    final saved = bridge.savedBots.single;
    expect(saved.browser, isTrue);
    expect(saved.tag, 'Research');
    expect(saved.revision, 2);
    await _done(tester);
  });

  testWidgets('a failed save shows one plain toast', (tester) async {
    final bridge = _bridge()..saveBotError = StateError('private marker');
    await _open(tester, bridge, bot: _bot);
    await tester.tap(_switchOf('Uses its browser'));
    await tester.pump();
    await tester.pump();
    expect(find.text("Couldn't save the bot."), findsOneWidget);
    expect(find.textContaining('private marker'), findsNothing);
    await _done(tester);
  });

  testWidgets('projects get a row with a level and switches', (tester) async {
    final bridge = _bridge()
      ..botProjectsValue = const [
        api.ProjectChoice(
          value: 'lab',
          label: 'Research lab',
          projectId: 2,
          directoryId: 'lab',
        ),
      ];
    await _open(tester, bridge, bot: _bot);
    expect(
      tester.widget<PhoneSettingsSwitch>(_switchOf('Any project')).value,
      isFalse,
    );
    await tester.tap(find.text('Add project'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Research lab'));
    await tester.pumpAndSettle();
    expect(
      bridge.savedBots.last.projects.rows,
      const [
        api.BotGrant(projectId: 'lab'),
      ],
    );
    expect(find.text('Works in its own copy'), findsOneWidget);
    await tester.tap(find.descendant(
      of: find.ancestor(
        of: find.text('Any project'), matching: find.byType(PhoneSettingsTile),
      ),
      matching: find.byType(PhoneSettingsSwitch),
    ));
    await tester.pumpAndSettle();
    expect(bridge.savedBots.last.projects.anyProject, isTrue);
    expect(bridge.savedBots.last.projects.rows, const [api.BotGrant(projectId: 'lab')]);
    expect(find.text('Can resume your chats'), findsNothing);
    await tester.tap(find.text('Can use'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Remove from Researcher'));
    await tester.pumpAndSettle();
    expect(bridge.savedBots.last.projects.rows, isEmpty);
    expect(bridge.savedBots.last.projects.anyProject, isTrue);
    await _done(tester);
  });

  testWidgets('machine secrets are granted by ID', (tester) async {
    final bridge = _bridge()
      ..secretsValue = [
        const api.SecretRow(
          name: 'GITHUB_TOKEN',
          state: 'Configured',
          id: 'one',
          revision: 1,
          definition: '{"metadata":{"kind":"token"}}',
        ),
        const api.SecretRow(
          name: 'OLD_KEY',
          state: 'Revoked',
          id: 'two',
          revision: 1,
          definition: '{}',
        ),
      ];
    await _open(tester, bridge, bot: _bot);
    expect(find.text('No secrets yet'), findsOneWidget);
    await tester.tap(find.text('Add secret'));
    await tester.pumpAndSettle();
    expect(find.text('OLD_KEY'), findsNothing);
    await tester.tap(find.text('GITHUB_TOKEN'));
    await tester.pumpAndSettle();
    expect(bridge.savedBots.last.secrets, const [api.BotSecretGrant(id: 'one')]);
    expect(find.text('Token · Yours'), findsOneWidget);
    await tester.tap(find.text('Can use'));
    await tester.pumpAndSettle();
    expect(find.text('Ask first'), findsNothing);
    await tester.tap(find.text('Remove from Researcher'));
    await tester.pumpAndSettle();
    expect(bridge.savedBots.last.secrets, isEmpty);
    expect(bridge.savedBots.last.askFirst, isEmpty);
    await _done(tester);
  });

  testWidgets('its own secrets are made, listed and deleted here', (
    tester,
  ) async {
    final bridge = _bridge()
      ..secretsValue = [
        const api.SecretRow(
          name: 'GITHUB_TOKEN',
          state: 'Configured',
          id: 'one',
          revision: 1,
          definition: '{"metadata":{"kind":"token"}}',
        ),
        const api.SecretRow(
          name: 'SHIP_KEY',
          state: 'Configured',
          id: 'own',
          revision: 1,
          definition: '{"owner":{"kind":"bot","id":"bot"},"metadata":{"kind":"ssh"}}',
        ),
      ];
    await _open(tester, bridge, bot: _bot);
    expect(find.text('SHIP_KEY'), findsOneWidget);
    expect(find.text('SSH key · Its own'), findsOneWidget);
    expect(find.text('No secrets yet'), findsNothing);

    await tester.tap(find.text('Add secret'));
    await tester.pumpAndSettle();
    expect(find.text('GITHUB_TOKEN'), findsOneWidget);
    expect(find.text('Only Researcher can use it'), findsOneWidget);
    await tester.tap(find.text('New secret…'));
    await tester.pumpAndSettle();
    expect(find.text('New secret'), findsOneWidget);
    expect(find.text('Only Researcher can use it'), findsOneWidget);
    expect(find.text('Belongs to'), findsNothing);
    // The sheet's own scroll view; the Kind choices scroll sideways in it.
    final fields = find.descendant(
      of: find
          .ancestor(
            of: find.text('New secret'),
            matching: find.byType(SingleChildScrollView),
          )
          .first,
      matching: find.byType(TextField),
    );
    await tester.enterText(fields.at(0), 'DEPLOY_TOKEN');
    await tester.enterText(fields.at(1), 'private');
    await tester.tap(find.widgetWithText(FilledButton, 'Add secret'));
    await tester.pumpAndSettle();
    final definition = jsonDecode(bridge.secretSaves.single)['definition'];
    expect(definition['owner'], {'kind': 'bot', 'id': 'bot'});
    expect(definition['consumers'], [
      {'kind': 'tool_environment', 'id': 'command_run', 'slot': 'ENVIRONMENT'},
    ]);
    // Its commands can read it by name.
    expect(bridge.savedBots, isEmpty, reason: 'its own secret needs no grant');
    expect(find.text('Token · Its own'), findsOneWidget);

    await tester.tap(
      find.descendant(
        of: find.byKey(const ValueKey('bot-own-secret-own')),
        matching: find.text('Can use'),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Delete secret'));
    await tester.pumpAndSettle();
    expect(find.text('Delete SHIP_KEY?'), findsOneWidget);
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(bridge.secretDeletes, [('own', 1)]);
    expect(find.text('SHIP_KEY'), findsNothing);
    await _done(tester);
  });

  testWidgets('Runs on Podman shows its rows and saves', (tester) async {
    final bridge = _bridge();
    await _open(tester, bridge, bot: _bot);
    await tester.tap(_tile('Runs on'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Podman').last);
    await tester.pumpAndSettle();
    expect(
      bridge.savedBots.last.engine,
      const api.BotEngine.container(
        image: 'debian:stable',
        network: true,
        desktop: true,
      ),
    );
    expect(_tile('Image'), findsOneWidget);
    expect(
      find.text('Desktop starts when needed, stops when idle'),
      findsOneWidget,
    );
    await tester.tap(_switchOf('Ask before risky commands'));
    await tester.pumpAndSettle();
    expect(bridge.savedBots.last.askFirst, ['commands']);
    await _done(tester);
  });

  testWidgets('a bot that is off says so under Model', (tester) async {
    final bridge = _bridge()
      ..agentChoices = const [
        api.AgentChoice(
          id: 'main',
          name: 'Main',
          isMainAgent: false,
          isSubagent: false,
          defaultEffort: '',
          defaultEffortLabel: '',
        ),
      ];
    await _open(tester, bridge, bot: _bot);
    expect(
      find.text('Turn on a main agent under Agents first.'),
      findsOneWidget,
    );
    await _done(tester);
  });

  testWidgets('Delete confirms what goes with it', (tester) async {
    final bridge = _bridge()
      ..botBelongingsValue = const api.BotBelongingsView(
        schedules: 1,
        channels: 0,
        secrets: 0,
        projects: 0,
      );
    await _open(tester, bridge, bot: _bot);
    await tester.tap(find.byTooltip('More actions'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Delete Researcher'));
    await tester.pumpAndSettle();
    expect(find.text('Delete Researcher?'), findsOneWidget);
    expect(
      find.text('Its chats stay. Deleted with it: 1 schedule.'),
      findsOneWidget,
    );
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(bridge.deletedBots, ['bot']);
    expect(find.byType(BotPage), findsNothing);
    await _done(tester);
  });

  for (final (pick, deletes) in [
    ('Keep Garden', false),
    ('Delete Garden too', true),
  ]) {
    testWidgets('deleting a bot that made a project asks: $pick', (
      tester,
    ) async {
      final bridge = _bridge()
        ..botBelongingsValue = const api.BotBelongingsView(
          schedules: 0,
          channels: 0,
          secrets: 0,
          projects: 1,
        )
        ..botProjectsValue = const [
          api.ProjectChoice(
            value: 'garden',
            label: 'Garden',
            projectId: 4,
            directoryId: 'garden',
            madeBy: 'bot',
          ),
        ];
      await _open(tester, bridge, bot: _bot);
      await tester.tap(find.byTooltip('More actions'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Delete Researcher'));
      await tester.pumpAndSettle();
      expect(
        find.text('Its chats stay. It stops answering. It made Garden.'),
        findsOneWidget,
      );
      expect(find.text('It becomes yours'), findsOneWidget);
      expect(find.text('Its files stay'), findsOneWidget);
      await tester.tap(find.text(pick));
      await tester.pumpAndSettle();
      expect(bridge.deletedBotProjects, [('bot', deletes)]);
      expect(find.byType(BotPage), findsNothing);
      await _done(tester);
    });
  }

  testWidgets('the chats it started open from its page', (tester) async {
    final opened = <api.ChatSummary>[];
    final bridge = _bridge()
      ..botProjectsValue = const [
        api.ProjectChoice(
          value: 'garden',
          label: 'Garden',
          projectId: 4,
          directoryId: 'garden',
          madeBy: 'bot',
        ),
      ]
      ..botStartedPageSize = 1
      ..botStartedChatsValue = {
        'bot': [
          api.BotStartedChatRow(
            chatId: 9,
            title: 'Watering plan',
            projectId: 4,
            updatedAt:
                DateTime.now().millisecondsSinceEpoch ~/ 1000 - 4 * 60,
          ),
          const api.BotStartedChatRow(chatId: 3, title: 'Old notes'),
        ],
      };
    tester.view.physicalSize = const Size(390, 2600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.dark),
        home: BotPage(
          bridge: bridge,
          machineId: 'm',
          bot: _bot,
          onOpenChat: opened.add,
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(bridge.botStartedReads, [('bot', null), ('bot', 9)]);
    expect(find.text('Chats  2'), findsOneWidget);
    expect(find.text('Garden · 4m'), findsOneWidget);
    expect(find.text('Old notes'), findsOneWidget);
    await tester.tap(find.text('Watering plan'));
    await tester.pumpAndSettle();
    expect(opened.single.id, 9);
    expect(opened.single.botIds, ['bot']);
    await _done(tester);
  });

  testWidgets('a project the bot made says so and comes first', (
    tester,
  ) async {
    final bridge = _bridge()
      ..botProjectsValue = const [
        api.ProjectChoice(
          value: 'lab',
          label: 'Research lab',
          projectId: 2,
          directoryId: 'lab',
        ),
        api.ProjectChoice(
          value: 'garden',
          label: 'Garden',
          projectId: 4,
          directoryId: 'garden',
          madeBy: 'bot',
        ),
      ];
    const bot = api.BotInfo(
      id: 'bot',
      name: 'Researcher',
      icon: '',
      avatarSeed: 'original',
      instructions: '',
      agentId: 'main',
      modelSelection: _flash,
      provider: 'deepseek',
      model: 'flash',
      effort: 'low',
      tag: '',
      browser: false,
      engine: api.BotEngine.host(),
      askFirst: [],
      secrets: [],
      projects: api.BotProjects(
        rows: [
          api.BotGrant(projectId: 'lab'),
          api.BotGrant(
            projectId: 'garden',
          ),
        ],
        anyProject: false,
      ),
      revision: 1,
    );
    await _open(tester, bridge, bot: bot);
    expect(find.text('Lives in its home folder'), findsOneWidget);
    expect(find.text('Can resume your chats'), findsNothing);
    expect(find.text('Remove from Researcher'), findsNothing);
    expect(bridge.savedBots, isEmpty);
    await tester.tap(find.text('Add project'));
    await tester.pumpAndSettle();
    expect(find.text('Research lab'), findsOneWidget);
    expect(find.text('Garden'), findsOneWidget);
    await _closeSheet(tester);
    await _done(tester);
  });

  testWidgets('its schedules use the Scheduled row and switch', (
    tester,
  ) async {
    final definition = jsonEncode({
      'timing': {'kind': 'daily', 'timezone': 'UTC', 'hour': 9, 'minute': 0},
    });
    final bridge = _bridge()
      ..schedulesValue = [
        api.ScheduleRow(
          id: 'digest',
          revision: 3,
          name: 'Morning digest',
          definition: definition,
          needsApproval: true,
          paused: false,
          botId: 'bot',
        ),
        api.ScheduleRow(
          id: 'stuck',
          revision: 1,
          name: 'Night check',
          definition: definition,
          needsApproval: false,
          paused: true,
          supportReason: 'The selected pool is unavailable.',
          botId: 'bot',
        ),
      ];
    await _open(tester, bridge, bot: _bot);
    expect(find.text('Needs approval · Every day 9:00'), findsOneWidget);
    Finder switchOf(String id) => find.descendant(
      of: find.byKey(ValueKey('schedule-$id')),
      matching: find.byType(Switch),
    );
    // One this machine can't run says why instead of turning on.
    await tester.tap(switchOf('stuck'));
    await tester.pumpAndSettle();
    expect(find.text('The selected pool is unavailable.'), findsOneWidget);
    expect(bridge.pauseChanges, isEmpty);
    await tester.tap(switchOf('digest'));
    await tester.pumpAndSettle();
    expect(bridge.pauseChanges, [(id: 'digest', revision: 3, paused: true)]);
    await _done(tester);
  });

  testWidgets('a failed delete keeps the page with one toast', (tester) async {
    final bridge = _bridge()..deleteBotError = StateError('private marker');
    await _open(tester, bridge, bot: _bot);
    await tester.tap(find.byTooltip('More actions'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Delete Researcher'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pump();
    await tester.pump();
    expect(find.byType(BotPage), findsOneWidget);
    expect(find.text("Couldn't delete the bot."), findsOneWidget);
    await _done(tester);
  });

  testWidgets('the face uploads a picture, then removes it', (tester) async {
    final bridge = _bridge();
    late Completer<Uint8List?> picked;
    await _open(
      tester,
      bridge,
      bot: _bot,
      pickImage: () => picked.future,
    );
    await tester.tap(find.byTooltip('Change picture'));
    await tester.pumpAndSettle();
    expect(find.text('New look'), findsOneWidget);
    expect(find.text('Remove picture'), findsNothing);
    await tester.runAsync(() async {
      picked = Completer<Uint8List?>();
    });
    await tester.tap(find.text('Upload picture'));
    // A spinner turns while the picker is open; let the menu close only.
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    await tester.runAsync(() async {
      picked.complete(image.encodePng(image.Image(width: 8, height: 8)));
    });
    // Decoding and the JPEG encode run on real engine and isolate time.
    for (var tries = 0; tries < 50; tries++) {
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 100)),
      );
      await tester.pump();
      if (bridge.savedBots.isNotEmpty &&
          bridge.savedBots.last.icon.startsWith('data:image/jpeg;base64,')) {
        break;
      }
    }
    await tester.pump(const Duration(milliseconds: 400));
    expect(bridge.savedBots.last.icon, startsWith('data:image/jpeg;base64,'));
    await tester.tap(find.byTooltip('Change picture'));
    await tester.pumpAndSettle();
    expect(find.text('New look'), findsNothing);
    await tester.tap(find.text('Remove picture'));
    await tester.pumpAndSettle();
    expect(bridge.savedBots.last.icon, isEmpty);
    final face = tester.widget<BotAvatar>(find.byType(BotAvatar).first);
    expect(face.seed, 'original');
    await _done(tester);
  });
}
