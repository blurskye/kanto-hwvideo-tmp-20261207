import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/connectors_page.dart';
import 'package:kanto/src/settings/secret_detail_page.dart';
import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';

const _bot = api.BotInfo(
  id: 'bot',
  name: 'Researcher',
  icon: '',
  avatarSeed: 'original',
  instructions: '',
  agentId: 'main',
  modelSelection: api.PhoneModelSelection.direct(
    providerId: 'deepseek',
    accountId: 'local',
    modelId: 'flash',
    protocol: api.PhoneModelProtocol.openAiCompatible,
  ),
  provider: 'deepseek',
  model: 'flash',
  effort: 'low',
  tag: '',
  browser: false,
  engine: api.BotEngine.host(),
  askFirst: [],
  secrets: [],
  projects: api.BotProjects(
    rows: [],
    anyProject: false,
  ),
  revision: 1,
);

FakeBridge _bridge() => FakeBridge()..bots = [_bot];

Future<void> _open(
  WidgetTester tester,
  FakeBridge bridge,
  String service,
) async {
  tester.view.physicalSize = const Size(390, 1200);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.dark),
      home: ConnectorsPage(bridge: bridge, machineId: 'desk'),
    ),
  );
  await tester.pumpAndSettle();
  await tester.tap(find.text(service));
  await tester.pumpAndSettle();
}

Finder _action(String label) => find.widgetWithText(FilledButton, label);

Future<void> _enterToken(WidgetTester tester, int index, String value) async {
  await tester.enterText(
    find.descendant(
      of: find.byType(SecretInput).at(index),
      matching: find.byType(TextField),
    ),
    value,
  );
  await tester.pump();
}

Map<String, dynamic> _saved(FakeBridge bridge, int index) =>
    jsonDecode(bridge.savedConnectors[index]) as Map<String, dynamic>;

void main() {
  testWidgets('Telegram connects in three steps and pairs chats by code', (
    tester,
  ) async {
    final bridge = _bridge();
    await _open(tester, bridge, 'Telegram');
    expect(find.text('Connect Telegram'), findsOneWidget);
    expect(find.text('Step 1 of 3'), findsOneWidget);
    expect(find.text('Send /newbot and pick a name'), findsOneWidget);
    // Step 1 says it, and the phone shows the link as its own button.
    expect(find.text('Open BotFather'), findsNWidgets(2));
    expect(
      find.ancestor(
        of: find.text('Open BotFather'),
        matching: find.byWidgetPredicate((widget) => widget is OutlinedButton),
      ),
      findsOneWidget,
    );
    expect(tester.widget<FilledButton>(_action('Next')).onPressed, isNull);

    await _enterToken(tester, 0, ' 123:abc ');
    await tester.tap(_action('Next'));
    await tester.pumpAndSettle();
    final first = _saved(bridge, 0);
    expect(first['id'], isNull);
    expect(first['draft']['label'], 'Researcher on Telegram');
    expect(first['draft']['bot_id'], 'bot');
    expect(first['draft']['access'], {
      'sender_ids': [],
      'destinations': [],
      'actions': [],
      'response_mode': 'mention_or_direct',
    });
    expect(first['replacement'], {'bot_token': '123:abc', 'app_token': null});
    expect(jsonDecode(bridge.connectorChecks.single), {
      'id': 'connector-test',
      'expected_revision': 1,
    });

    expect(find.text('Step 2 of 3'), findsOneWidget);
    expect(find.text('kanto_desk_bot'), findsOneWidget);
    expect(find.text('Researcher'), findsOneWidget);
    await tester.tap(find.text('Every message'));
    await tester.pump();
    await tester.tap(_action('Next'));
    await tester.pumpAndSettle();
    final second = _saved(bridge, 1);
    expect(second['expected_revision'], 1);
    expect(second['replacement'], isNull);
    expect(second['draft']['access']['response_mode'], 'all_permitted');
    expect(bridge.connectorPairCodes, [('connector-test', 2)]);

    expect(find.text('Step 3 of 3'), findsOneWidget);
    expect(
      find.text('Send this to kanto_desk_bot from each chat you want to use'),
      findsOneWidget,
    );
    expect(find.text('/pair 0123456789abcdef'), findsOneWidget);
    expect(find.text('Waiting for your message…'), findsOneWidget);
    expect(_action('Finish without chats'), findsOneWidget);

    bridge.connectorPairCandidatesValue = const [
      api.PhoneConnectorPairCandidate(
        senderId: '812',
        destination: api.PhoneConnectorDestination(
          sourceId: '812',
          conversationId: '812',
          direct: true,
        ),
      ),
    ];
    await tester.pump(const Duration(seconds: 2));
    await tester.pump();
    expect(find.text('812'), findsOneWidget);
    expect(find.text('Direct chat'), findsOneWidget);

    await tester.tap(find.text('Add by hand'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField).last, '555');
    await tester.tap(find.widgetWithText(OutlinedButton, 'Add'));
    await tester.pump();
    expect(find.text('555'), findsOneWidget);

    await tester.tap(_action('Finish'));
    await tester.pumpAndSettle();
    final last = _saved(bridge, 2);
    expect(last['expected_revision'], 2);
    expect(last['draft']['access'], {
      'sender_ids': ['812', '555'],
      'destinations': [
        {
          'source_id': '812',
          'conversation_id': '812',
          'thread_id': null,
          'direct': true,
        },
        {
          'source_id': '555',
          'conversation_id': '555',
          'thread_id': null,
          'direct': true,
        },
      ],
      'actions': ['receive_text', 'send_text'],
      'response_mode': 'all_permitted',
    });
    expect(find.text('Connect Telegram'), findsNothing);
    expect(bridge.connectorRemovals, isEmpty);
  });

  testWidgets('a removed chat stays out when the code is seen again', (
    tester,
  ) async {
    final bridge = _bridge()
      ..connectorPairCandidatesValue = const [
        api.PhoneConnectorPairCandidate(
          senderId: '812',
          destination: api.PhoneConnectorDestination(
            sourceId: '812',
            conversationId: '812',
            direct: true,
          ),
        ),
      ];
    await _open(tester, bridge, 'Telegram');
    await _enterToken(tester, 0, 'token');
    await tester.tap(_action('Next'));
    await tester.pumpAndSettle();
    await tester.tap(_action('Next'));
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 2));
    await tester.pump();
    await tester.tap(find.byTooltip('Remove 812'));
    await tester.pump();
    await tester.pump(const Duration(seconds: 2));
    await tester.pump();
    expect(find.text('812'), findsNothing);
    expect(find.text('Waiting for your message…'), findsOneWidget);

    tester.state<NavigatorState>(find.byType(Navigator)).pop();
    await tester.pumpAndSettle();
  });

  testWidgets('an expired code is replaced while pairing', (tester) async {
    final bridge = _bridge()..connectorPairExpiresIn = 0;
    await _open(tester, bridge, 'Telegram');
    await _enterToken(tester, 0, 'token');
    await tester.tap(_action('Next'));
    await tester.pumpAndSettle();
    await tester.tap(_action('Next'));
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 2));
    await tester.pump();
    expect(bridge.connectorPairCodes, hasLength(2));

    tester.state<NavigatorState>(find.byType(Navigator)).pop();
    await tester.pumpAndSettle();
  });

  testWidgets('closing before Finish removes the half-set connection', (
    tester,
  ) async {
    final bridge = _bridge();
    await _open(tester, bridge, 'Slack');
    expect(find.text('App token'), findsOneWidget);
    expect(find.text('Bot token'), findsOneWidget);
    await _enterToken(tester, 0, 'xapp-1');
    expect(tester.widget<FilledButton>(_action('Next')).onPressed, isNull);
    await _enterToken(tester, 1, 'xoxb-1');
    await tester.tap(_action('Next'));
    await tester.pumpAndSettle();
    expect(_saved(bridge, 0)['replacement'], {
      'bot_token': 'xoxb-1',
      'app_token': 'xapp-1',
    });

    tester.state<NavigatorState>(find.byType(Navigator)).pop();
    await tester.pumpAndSettle();
    expect(bridge.connectorRemovals, [('connector-test', 1)]);
  });

  testWidgets('a token that fails its check stays on the first step', (
    tester,
  ) async {
    final bridge = _bridge()..connectorCheckError = 'refused';
    await _open(tester, bridge, 'Discord');
    await _enterToken(tester, 0, 'MTA1');
    await tester.tap(_action('Next'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't check the token."), findsOneWidget);
    expect(find.text('Step 1 of 3'), findsOneWidget);

    bridge.connectorCheckError = null;
    await tester.tap(_action('Next'));
    await tester.pumpAndSettle();
    expect(_saved(bridge, 1)['id'], 'connector-test');
    expect(_saved(bridge, 1)['replacement']['bot_token'], 'MTA1');
    expect(find.text('Not on Discord'), findsOneWidget);
    await tester.tap(find.text('Every message'));
    await tester.pump();
    await tester.tap(_action('Next'));
    await tester.pumpAndSettle();
    expect(
      _saved(bridge, 2)['draft']['access']['response_mode'],
      'mention_or_direct',
    );

    tester.state<NavigatorState>(find.byType(Navigator)).pop();
    await tester.pumpAndSettle();
  });

  testWidgets('without a bot the token step says to make one', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await _open(tester, bridge, 'Telegram');
    await _enterToken(tester, 0, 'token');
    expect(find.text('Make a bot first; it answers here.'), findsOneWidget);
    expect(tester.widget<FilledButton>(_action('Next')).onPressed, isNull);
  });
}
