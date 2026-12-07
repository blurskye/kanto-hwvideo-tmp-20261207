import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/bridge.dart';
import 'package:kanto/src/composer/choice_page.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/memory_page.dart';

import 'support/fake_bridge.dart';

/// [label] in the open choice sheet; the page also has a Memory agent row
/// and section.
Finder _choice(String label) => find.descendant(
  of: find.byWidgetPredicate((widget) => widget is ChoicePage),
  matching: find.text(label),
);

const _models = [
  api.ProviderModels(
    providerId: 'openai',
    accountId: 'a1',
    accountLabel: 'Work',
    ready: true,
    catalogRevision: 2,
    models: [
      api.ModelChoice(
        protocol: api.PhoneModelProtocol.openAiResponses,
        supportsForcedToolChoice: false,
        speedVariants: [],
        id: 'mini',
        label: 'Mini',
        efforts: [],
        notice: null,
      ),
    ],
  ),
];

Future<void> _pump(WidgetTester tester, FakeBridge bridge) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(home: MemoryPage(bridge: bridge, machineId: 'm')),
  );
  await tester.pumpAndSettle();
}

bool _switch(WidgetTester tester, int index) =>
    tester.widget<Switch>(find.byType(Switch).at(index)).value;

double _savedMark(WidgetTester tester) => tester
    .widget<AnimatedOpacity>(
      find.ancestor(
        of: find.text('Saved'),
        matching: find.byType(AnimatedOpacity),
      ),
    )
    .opacity;

void main() {
  testWidgets('the page shows both layers, the model and the count', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..memorySettingsValue = const api.MemorySettingsView(
        revision: 3,
        file: true,
        agent: false,
        defaultModel: 'DeepSeek V4.1 Flash',
      );
    await _pump(tester, bridge);

    expect(find.text('How agents remember'), findsOneWidget);
    expect(find.text('Memory folder'), findsOneWidget);
    expect(find.text('Bots always have both.'), findsOneWidget);
    expect((_switch(tester, 0), _switch(tester, 1)), (true, false));
    expect(find.text('DeepSeek V4.1 Flash'), findsOneWidget);
    expect(find.text('Nothing learned yet'), findsOneWidget);
    expect(find.text('Saved'), findsOneWidget);
    expect(_savedMark(tester), 0);
  });

  testWidgets('a layer switch saves at once and shows Saved', (tester) async {
    final bridge = FakeBridge()..memoryKnowledgeCountValue = 12;
    await _pump(tester, bridge);
    expect(find.text('Nothing learned yet'), findsNothing);
    expect(find.text('What it knows  12'), findsOneWidget);

    await tester.tap(find.byType(Switch).at(1));
    await tester.pumpAndSettle();
    final saved = bridge.memorySaves.single;
    expect((saved.revision, saved.file, saved.agent), (1, true, false));
    expect(_switch(tester, 1), isFalse);
    expect(_savedMark(tester), 1);
    await tester.pump(const Duration(milliseconds: 1600));
    await tester.pumpAndSettle();
    expect(_savedMark(tester), 0);
  });

  testWidgets('the memory agent model comes from the composer list', (
    tester,
  ) async {
    final bridge = FakeBridge()..modelChoices = _models;
    await _pump(tester, bridge);
    await tester.tap(find.text('Model'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Mini'));
    await tester.pumpAndSettle();

    expect(
      bridge.memorySaves.single.agentModel,
      const api.PhoneModelSelection_Direct(
        providerId: 'openai',
        accountId: 'a1',
        modelId: 'mini',
        protocol: api.PhoneModelProtocol.openAiResponses,
      ),
    );
    expect(find.text('Mini'), findsOneWidget);
    expect(find.text('DeepSeek V4.1 Flash'), findsNothing);
    await tester.pump(const Duration(milliseconds: 1600));
  });

  for (final (error, message) in <(Object, String)>[
    (StateError('private memory marker'), "Couldn't save memory settings."),
    ('memory_settings_conflict', 'These settings changed elsewhere.'),
    (const MemorySaveUnconfirmed(), "Couldn't confirm the save."),
  ]) {
    testWidgets('a failed save puts the switch back: $message', (tester) async {
      final bridge = FakeBridge()..memorySaveError = error;
      await _pump(tester, bridge);
      await tester.tap(find.byType(Switch).first);
      await tester.pumpAndSettle();

      expect(_switch(tester, 0), isTrue);
      expect(bridge.memorySaves, isEmpty);
      expect(find.text(message), findsOneWidget);
      expect(find.textContaining('private'), findsNothing);
    });
  }

  testWidgets('embeddings on picks a provider model and search by meaning', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await _pump(tester, bridge);
    expect(find.text('Off: searches memories by their words'), findsOneWidget);
    expect(find.text('Embedding model'), findsNothing);

    await tester.tap(find.byType(Switch).at(2));
    await tester.pumpAndSettle();
    expect(bridge.memorySaves.single.embedding, 'provider-small');
    expect(bridge.embeddingStarts, isEmpty);
    expect(find.text('Searches memories by meaning'), findsOneWidget);
    expect(find.text('text-embedding-3-small / Work'), findsOneWidget);
    expect(find.text('OpenAI · provider request'), findsOneWidget);

    await tester.tap(find.byType(Switch).at(2));
    await tester.pumpAndSettle();
    expect(bridge.memorySaves.last.embedding, isNull);
    expect(find.text('Embedding model'), findsNothing);
    await tester.pump(const Duration(milliseconds: 1600));
  });

  testWidgets('a local model downloads, then searches by meaning', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..embeddingModelsValue = [_localModel]
      ..embeddingDownloadPercent = 40;
    await _pump(tester, bridge);
    await tester.tap(find.byType(Switch).at(2));
    await tester.pumpAndSettle();
    // Nothing is downloaded unasked.
    expect(bridge.memorySaves, isEmpty);
    expect(find.text('Needs an embedding model'), findsOneWidget);

    await tester.tap(find.text('Embedding model'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('all-MiniLM-L6-v2'));
    await tester.pumpAndSettle();
    expect(bridge.memorySaves.single.embedding, 'local-all-minilm-l6-v2');
    expect(bridge.embeddingStarts, [(2, 'local-all-minilm-l6-v2')]);
    expect(
      find.text('Searches by words until the model is downloaded'),
      findsOneWidget,
    );
    expect(find.text('Downloading…'), findsOneWidget);

    await tester.pump(const Duration(milliseconds: 1500));
    await tester.pumpAndSettle();
    expect(find.text('Downloading 40%'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 1500));
    await tester.pumpAndSettle();
    expect(find.text('Searches memories by meaning'), findsOneWidget);
    expect(find.text('Runs on this machine'), findsOneWidget);
    // It knew nothing, so nothing is embedded again.
    expect(bridge.reembeds, isEmpty);
  });

  testWidgets('Embed them embeds what it knows once the model is ready', (
    tester,
  ) async {
    final bridge = FakeBridge(groups: [_chats])
      ..memoryKnowledgeCountValue = 2
      ..memoryFacts = [_fact('a', 'Likes green tea')]
      ..embeddingModelsValue = [_localModel]
      ..reembedQueued = 2
      ..embeddedShares.addAll([50, null]);
    await _pump(tester, bridge);
    await tester.tap(find.byType(Switch).at(2));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Embed them'));
    await tester.pumpAndSettle();
    expect(bridge.memoryForgetAll, 0);
    await tester.tap(find.text('Embedding model'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('all-MiniLM-L6-v2'));
    await tester.pumpAndSettle();
    await tester.pump(const Duration(milliseconds: 1500));
    await tester.pumpAndSettle();
    expect(bridge.reembeds, isEmpty);
    await tester.pump(const Duration(milliseconds: 1500));
    await tester.pumpAndSettle();
    expect(bridge.reembeds, [(bridge.embeddingStarts.single.$1, 3)]);
    expect(find.text('Embedding what it knows 0%'), findsOneWidget);

    await tester.pump(const Duration(seconds: 3));
    await tester.pumpAndSettle();
    expect(find.text('Embedding what it knows 50%'), findsOneWidget);
    await tester.pump(const Duration(seconds: 3));
    await tester.pumpAndSettle();
    expect(find.text('Searches memories by meaning'), findsOneWidget);
  });

  testWidgets('a failed model setup says so in its row', (tester) async {
    final bridge = FakeBridge()
      ..embeddingModelsValue = [_localModel]
      ..embeddingSetupEnd = 'failed'
      ..memorySettingsValue = const api.MemorySettingsView(
        revision: 4,
        file: true,
        agent: true,
        defaultModel: 'DeepSeek V4.1 Flash',
        embedding: 'local-all-minilm-l6-v2',
      );
    await _pump(tester, bridge);
    await tester.tap(find.text('Embedding model'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('all-MiniLM-L6-v2').last);
    await tester.pumpAndSettle();
    expect(bridge.memorySaves, isEmpty);
    expect(bridge.embeddingStarts, [(4, 'local-all-minilm-l6-v2')]);
    await tester.pump(const Duration(milliseconds: 1500));
    await tester.pump(const Duration(milliseconds: 1500));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't get the model ready"), findsOneWidget);
  });

  testWidgets('turning embeddings on asks, and Start over forgets first', (
    tester,
  ) async {
    final bridge = FakeBridge(groups: [_chats])
      ..memoryKnowledgeCountValue = 2
      ..memoryFacts = [_fact('a', 'Likes green tea')];
    await _pump(tester, bridge);
    await tester.tap(find.byType(Switch).at(2));
    await tester.pumpAndSettle();
    expect(find.text('Embed what it knows?'), findsOneWidget);
    expect(find.textContaining('2 memories.'), findsOneWidget);
    await tester.tap(find.text('Start over'));
    await tester.pumpAndSettle();
    expect(bridge.memoryForgetAll, 1);
    expect(bridge.memorySaves.single.embedding, 'provider-small');
    expect(bridge.reembeds, isEmpty);
    expect(find.text('Nothing learned yet'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 1600));
  });

  testWidgets('what it knows is searched from your newest chat and forgotten', (
    tester,
  ) async {
    final at = DateTime.now().subtract(const Duration(minutes: 4));
    final bridge = FakeBridge(groups: [_chats])
      ..memoryKnowledgeCountValue = 2
      ..memoryFacts = [
        _fact('a', 'Likes green tea', folder: 'personal/food', at: at),
        _fact('b', 'Ships on Fridays', scope: 'bot:scout'),
      ];
    await _pump(tester, bridge);
    expect(find.text('Search what it knows'), findsOneWidget);
    expect(find.text('Keywords'), findsOneWidget);
    expect(find.text('Likes green tea'), findsNothing);

    await tester.enterText(find.byType(TextField), 'tea');
    await tester.pump(const Duration(milliseconds: 250));
    await tester.pumpAndSettle();
    expect(bridge.memorySearches.single, (3, 'tea', false));
    expect(find.text('Likes green tea'), findsOneWidget);
    expect(find.text('About you › personal › food · 4m ago'), findsOneWidget);

    await tester.tap(find.byTooltip('Forget'));
    await tester.pumpAndSettle();
    expect(bridge.memoryForgets, [('a', 1)]);
    expect(find.text('Likes green tea'), findsNothing);
    expect(find.text('What it knows  1'), findsOneWidget);

    await tester.enterText(find.byType(TextField), 'fridays');
    await tester.pump(const Duration(milliseconds: 250));
    await tester.pumpAndSettle();
    expect(find.text('A removed bot · now'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'nothing');
    await tester.pump(const Duration(milliseconds: 250));
    await tester.pumpAndSettle();
    expect(find.text('No matches'), findsOneWidget);
  });

  testWidgets('a failed forget puts the match back with one toast', (
    tester,
  ) async {
    final bridge = FakeBridge(groups: [_chats])
      ..memoryKnowledgeCountValue = 1
      ..memoryForgetFails = true
      ..memoryFacts = [_fact('a', 'Likes green tea')];
    await _pump(tester, bridge);
    await tester.enterText(find.byType(TextField), 'tea');
    await tester.pump(const Duration(milliseconds: 250));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Forget'));
    await tester.pumpAndSettle();
    expect(find.text('Likes green tea'), findsOneWidget);
    expect(find.text("Couldn't forget it."), findsOneWidget);
  });

  testWidgets('Meaning is the way to search while embeddings are on', (
    tester,
  ) async {
    final bridge = FakeBridge(groups: [_chats])
      ..memoryKnowledgeCountValue = 1
      ..memoryFacts = [_fact('a', 'Likes green tea')]
      ..memorySettingsValue = const api.MemorySettingsView(
        revision: 4,
        file: true,
        agent: true,
        defaultModel: 'DeepSeek V4.1 Flash',
        embedding: 'provider-small',
      );
    await _pump(tester, bridge);
    expect(find.text('Meaning'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'tea');
    await tester.pump(const Duration(milliseconds: 250));
    await tester.pumpAndSettle();
    expect(bridge.memorySearches.last, (3, 'tea', true));

    await tester.tap(find.text('Meaning'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Keywords'));
    await tester.pump(const Duration(milliseconds: 250));
    await tester.pumpAndSettle();
    expect(bridge.memorySearches.last, (3, 'tea', false));
  });

  testWidgets('the memory agent answers a question when you send it', (
    tester,
  ) async {
    final bridge = FakeBridge(groups: [_chats])
      ..memoryKnowledgeCountValue = 1
      ..memoryFacts = [_fact('a', 'Likes green tea')]
      ..memoryAskWait = Completer<api.MemoryAgentAnswerView>();
    await _pump(tester, bridge);
    await tester.tap(find.text('Keywords'));
    await tester.pumpAndSettle();
    await tester.tap(_choice('Memory agent'));
    await tester.pumpAndSettle();
    expect(find.text('Ask the memory agent'), findsOneWidget);

    await tester.enterText(find.byType(TextField), 'what do I drink?');
    await tester.pump(const Duration(milliseconds: 300));
    expect(bridge.memorySearches, isEmpty);
    await tester.tap(find.byTooltip('Ask'));
    await tester.pump();
    expect(bridge.memoryQuestions.single, (3, 'what do I drink?'));
    expect(find.text('Asking the memory agent'), findsOneWidget);

    bridge.memoryAskWait!.complete(
      const api.MemoryAgentAnswerView(
        answer: 'You drink green tea.',
        matches: [],
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('Asking the memory agent'), findsNothing);
    expect(find.text('You drink green tea.'), findsOneWidget);
    expect(find.byTooltip('Forget'), findsNothing);

    await tester.enterText(find.byType(TextField), 'what else?');
    await tester.pump();
    expect(find.text('You drink green tea.'), findsNothing);
  });

  testWidgets('each note the memory agent cited can be forgotten', (
    tester,
  ) async {
    final bridge = FakeBridge(groups: [_chats])
      ..memoryKnowledgeCountValue = 2
      ..memoryFacts = [_fact('a', 'Likes green tea')]
      ..memoryAnswer = const api.MemoryAgentAnswerView(
        answer: 'You drink green tea.',
        matches: [
          api.MemoryAgentMatchRow(
            id: 'a',
            version: 3,
            text: 'Likes green tea',
          ),
          api.MemoryAgentMatchRow(id: 'b', version: 1, text: 'Tea at four'),
        ],
      );
    await _pump(tester, bridge);
    await tester.tap(find.text('Keywords'));
    await tester.pumpAndSettle();
    await tester.tap(_choice('Memory agent'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'what do I drink?');
    // Ask turns on once the typed question is drawn.
    await tester.pump();
    await tester.tap(find.byTooltip('Ask'));
    await tester.pumpAndSettle();
    expect(find.text('You drink green tea.'), findsOneWidget);
    expect(find.text('Likes green tea'), findsOneWidget);
    expect(find.text('Tea at four'), findsOneWidget);

    await tester.tap(find.byTooltip('Forget').first);
    await tester.pumpAndSettle();
    expect(bridge.memoryForgets, [('a', 3)]);
    expect(find.text('Likes green tea'), findsNothing);
    expect(find.text('Tea at four'), findsOneWidget);
    expect(find.text('You drink green tea.'), findsOneWidget);
    expect(find.text('What it knows  1'), findsOneWidget);
  });

  testWidgets('a cited note that fails to go comes back with one toast', (
    tester,
  ) async {
    final bridge = FakeBridge(groups: [_chats])
      ..memoryKnowledgeCountValue = 1
      ..memoryForgetFails = true
      ..memoryAnswer = const api.MemoryAgentAnswerView(
        answer: 'You drink green tea.',
        matches: [
          api.MemoryAgentMatchRow(
            id: 'a',
            version: 3,
            text: 'Likes green tea',
          ),
        ],
      );
    await _pump(tester, bridge);
    await tester.tap(find.text('Keywords'));
    await tester.pumpAndSettle();
    await tester.tap(_choice('Memory agent'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'tea?');
    // Ask turns on once the typed question is drawn.
    await tester.pump();
    await tester.tap(find.byTooltip('Ask'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Forget'));
    await tester.pumpAndSettle();
    expect(find.text('Likes green tea'), findsOneWidget);
    expect(find.text("Couldn't forget it."), findsOneWidget);
    await tester.pump(const Duration(seconds: 4));
  });

  testWidgets('a question the memory agent cannot answer says so once', (
    tester,
  ) async {
    final bridge = FakeBridge(groups: [_chats])
      ..memoryKnowledgeCountValue = 1
      ..memoryAskError = StateError('provider down');
    await _pump(tester, bridge);
    await tester.tap(find.text('Keywords'));
    await tester.pumpAndSettle();
    await tester.tap(_choice('Memory agent'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'tea?');
    await tester.testTextInput.receiveAction(TextInputAction.send);
    await tester.pumpAndSettle();
    expect(find.text("Couldn't ask the memory agent."), findsOneWidget);
    expect(find.text('Asking the memory agent'), findsNothing);
    await tester.pump(const Duration(seconds: 4));
  });
}

const _localModel = api.EmbeddingModelRow(
  id: 'local-all-minilm-l6-v2',
  label: 'all-MiniLM-L6-v2',
  source: 'This machine',
  local: true,
  ready: false,
);

/// Chat 3 is the newest of yours; the bot's chat is newer but not yours.
final _chats = api.ProjectGroup(
  title: 'Chats',
  chats: [
    api.ChatSummary(
      id: 1,
      title: 'Old',
      botIds: const [],
      updatedAt: 10,
      unread: 0,
    ),
    api.ChatSummary(
      id: 3,
      title: 'New',
      botIds: const [],
      updatedAt: 30,
      unread: 0,
    ),
    api.ChatSummary(
      unread: 0,
      id: 9,
      title: 'Bot',
      botIds: const ['scout'],
      updatedAt: 90,
    ),
  ],
);

api.MemoryFact _fact(
  String id,
  String text, {
  String scope = 'you',
  String folder = '',
  DateTime? at,
}) => api.MemoryFact(
  id: id,
  version: 1,
  text: text,
  scope: scope,
  folder: folder,
  updatedAt: (at ?? DateTime.now()).toUtc().toIso8601String(),
);
