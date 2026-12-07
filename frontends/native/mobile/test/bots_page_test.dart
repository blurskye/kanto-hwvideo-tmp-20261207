import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/bots_page.dart';
import 'package:kanto/src/sidebar/bot_page.dart';

import 'support/fake_bridge.dart';

api.BotInfo _bot(String id, String name, api.BotEngine engine) => api.BotInfo(
  id: id,
  name: name,
  icon: '',
  avatarSeed: id,
  instructions: '',
  agentId: 'main',
  provider: '',
  model: '',
  effort: 'medium',
  tag: '',
  browser: false,
  engine: engine,
  askFirst: const [],
  secrets: const [],
  projects: const api.BotProjects(
    rows: [],
    anyProject: false,
  ),
  revision: 1,
);

FakeBridge _bridge() =>
    FakeBridge(
        groups: const [
          api.ProjectGroup(
            title: 'Lab',
            chats: [
              api.ChatSummary(
                unread: 0,
                id: 1,
                title: 'Morning price check',
                runningRunId: 'r',
                botIds: ['scout'],
              ),
            ],
          ),
        ],
      )
      ..bots = [
        _bot('scout', 'Scout', const api.BotEngine.host()),
        _bot('nova', 'Nova', const api.BotEngine.sandbox(network: false)),
      ];

Future<void> _pump(WidgetTester tester, FakeBridge bridge) async {
  tester.view.physicalSize = const Size(390, 1200);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    // A running bot's face shows looping typing dots; still faces let the
    // page settle.
    MaterialApp(
      builder: (context, child) => MediaQuery(
        data: MediaQuery.of(context).copyWith(disableAnimations: true),
        child: child!,
      ),
      home: BotsPage(bridge: bridge, machineId: 'm'),
    ),
  );
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('lists bots with what they are doing', (tester) async {
    await _pump(tester, _bridge());
    expect(find.text('Bot defaults'), findsNothing);
    expect(find.text('Running · Morning price check'), findsOneWidget);
    expect(find.text('Sandbox'), findsOneWidget);
    expect(find.text('Add bot'), findsOneWidget);
    await tester.tap(find.text('Nova'));
    await tester.pumpAndSettle();
    expect(find.byType(BotPage), findsOneWidget);
  });


}
