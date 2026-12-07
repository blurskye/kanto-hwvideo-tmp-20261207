import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';

Future<void> _openComposer(WidgetTester tester, FakeBridge bridge) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.light),
      home: ChatScreen(
        bridge: bridge,
        machineId: 'm1',
        chatId: 3,
        title: 'Chat',
        pendingSends: PendingSends(),
      ),
    ),
  );
  await tester.pumpAndSettle();
  await tester.tap(find.byKey(const ValueKey('composer-sheet-button')));
  await tester.pumpAndSettle();
}

/// A chat on a model with the given speed variants.
FakeBridge _bridge(List<api.SpeedChoice> speeds) {
  final bridge = FakeBridge();
  bridge.agentChoices = const [
    api.AgentChoice(
      id: 'sisyphus',
      name: 'Sisyphus',
      isMainAgent: true,
      isSubagent: false,
      defaultEffort: 'default',
      defaultEffortLabel: 'Default',
    ),
  ];
  bridge.modelChoices = [
    api.ProviderModels(
      providerId: 'openai_codex',
      accountId: 'a1',
      accountLabel: 'openai_codex',
      ready: true,
      catalogRevision: 9,
      models: [
        api.ModelChoice(
          protocol: api.PhoneModelProtocol.openAiResponses,
          supportsForcedToolChoice: false,
          id: 'gpt-6.1-sol',
          label: 'GPT-6.1 Sol',
          efforts: const [api.EffortOption(key: 'default', label: 'Default')],
          notice: null,
          speedVariants: speeds,
        ),
      ],
    ),
  ];
  bridge.runtime = const api.ChatRuntime(
    agentId: 'sisyphus',
    providerId: 'openai_codex',
    modelId: 'gpt-6.1-sol',
    effort: 'default',
    access: api.AccessChoice.workspaceWrite,
  );
  return bridge;
}

void main() {
  testWidgets('the chat sends with the speed picked in the composer', (
    tester,
  ) async {
    final bridge = _bridge(const [
      api.SpeedChoice(key: 'default', label: 'Default'),
      api.SpeedChoice(key: 'normal', label: 'Normal'),
      api.SpeedChoice(key: 'fast', label: 'Fast'),
    ]);
    await _openComposer(tester, bridge);

    expect(find.text('Speed'), findsOneWidget);
    await tester.tap(find.text('Speed'));
    await tester.pumpAndSettle();
    expect(find.text('Use model default'), findsOneWidget);
    await tester.tap(find.text('Fast'));
    await tester.pumpAndSettle();

    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    await tester.enterText(
      find.byKey(const ValueKey('composer-field')),
      'Use the chosen speed',
    );
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('send-button')));
    await tester.pump();
    await tester.pump();
    expect(bridge.sends.single.text, 'Use the chosen speed');
    expect(bridge.sentSpeeds.single, 'fast');
  });

  testWidgets('a model with one speed variant has no Speed row', (
    tester,
  ) async {
    await _openComposer(
      tester,
      _bridge(const [api.SpeedChoice(key: 'default', label: 'Default')]),
    );

    expect(find.text('Speed'), findsNothing);
  });
}
