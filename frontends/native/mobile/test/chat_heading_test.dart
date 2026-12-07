import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/bot_avatar.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';

api.BotInfo _bot(String id, String name, {String tag = ''}) => api.BotInfo(
  id: id,
  name: name,
  icon: '',
  avatarSeed: id,
  instructions: 'Reads the news\nand more',
  agentId: 'main',
  modelSelection: const api.PhoneModelSelection.direct(
    providerId: 'deepseek',
    accountId: 'local',
    modelId: 'flash',
    protocol: api.PhoneModelProtocol.openAiCompatible,
  ),
  provider: 'deepseek',
  model: 'flash',
  effort: 'low',
  tag: tag,
  browser: false,
  engine: const api.BotEngine.host(),
  askFirst: const [],
  secrets: const [],
  projects: const api.BotProjects(
    rows: [],
    anyProject: false,
  ),
  revision: 1,
);

final _scout = _bot('scout', 'Scout', tag: 'Research');
final _quill = _bot('quill', 'Quill');

const _empty = api.ChatHistory(
  writers: [],
  times: [],
  rows: [],
  nextBefore: null,
  activeRun: null,
);

Future<void> _pump(
  WidgetTester tester,
  FakeBridge bridge, {
  String title = 'Chat',
  String? projectTitle,
  List<String> botIds = const [],
  List<api.BotInfo>? opened,
  List<String>? projectChanges,
}) async {
  tester.view.physicalSize = const Size(400, 860);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.light),
      home: ChatScreen(
        bridge: bridge,
        machineId: 'machine-1',
        chatId: 7,
        title: title,
        projectTitle: projectTitle,
        openingChat: api.ChatSummary(
          id: 7,
          title: title,
          botIds: botIds,
          unread: 0,
        ),
        botId: botIds.length == 1 ? botIds.single : null,
        bots: [_scout, _quill],
        onOpenBot: opened?.add,
        onProjectChanged: () => projectChanges?.add('changed'),
        pendingSends: PendingSends(),
      ),
    ),
  );
  await tester.pump();
  await tester.pump();
}

void main() {
  testWidgets('the header has no New chat button', (tester) async {
    await _pump(tester, FakeBridge(history: _empty), projectTitle: 'kanto');
    expect(find.bySemanticsLabel('New chat'), findsNothing);
    expect(find.text('Chat'), findsOneWidget);
    expect(find.text('kanto'), findsOneWidget);
  });

  testWidgets('an empty project chat asks what is next and can drop the '
      'project', (tester) async {
    final bridge = FakeBridge(history: _empty);
    final changes = <String>[];
    await _pump(tester, bridge, projectTitle: 'kanto', projectChanges: changes);
    expect(find.text('What’s next in kanto?'), findsOneWidget);
    await tester.tap(find.text('or start without a project'));
    await tester.pump();
    expect(bridge.projectOpens, ['']);
    expect(changes, ['changed']);
  });

  testWidgets('an empty chat without a project asks what is on your mind', (
    tester,
  ) async {
    await _pump(tester, FakeBridge(history: _empty));
    expect(find.text('What’s on your mind?'), findsOneWidget);
    expect(find.text('or start without a project'), findsNothing);
  });

  testWidgets('a bot chat introduces the bot and its starters fill the '
      'composer', (tester) async {
    final opened = <api.BotInfo>[];
    await _pump(
      tester,
      FakeBridge(history: _empty),
      title: 'New chat',
      botIds: ['scout'],
      opened: opened,
    );
    expect(find.text('Scout'), findsNWidgets(2));
    expect(find.text('Research'), findsOneWidget);
    expect(find.text('What’s next in kanto?'), findsNothing);

    await tester.tap(find.text('What do you know about me?'));
    await tester.pump();
    final field = tester.widget<TextField>(
      find.byKey(const ValueKey('composer-field')),
    );
    expect(field.controller!.text, 'What do you know about me?');
    expect(field.focusNode!.hasFocus, isTrue);

    await tester.tap(find.bySemanticsLabel('Open Scout'));
    await tester.pump();
    expect(opened, [_scout]);
  });

  testWidgets('a group header lists its bots and opens one', (tester) async {
    final opened = <api.BotInfo>[];
    await _pump(
      tester,
      FakeBridge(history: _empty),
      title: 'Team',
      botIds: ['scout', 'quill'],
      opened: opened,
    );
    expect(find.text('Scout, Quill'), findsOneWidget);
    expect(find.byType(BotCluster), findsOneWidget);
    await tester.tap(find.bySemanticsLabel('Show members'));
    await tester.pumpAndSettle();
    expect(find.text('Quill'), findsOneWidget);
    await tester.tap(find.text('Quill'));
    await tester.pumpAndSettle();
    expect(opened, [_quill]);
  });

  testWidgets('a project chat a bot started shows what the bot said', (
    tester,
  ) async {
    final opened = <api.BotInfo>[];
    final bridge = FakeBridge(
      history: api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.user(
            id: 'm:1',
            text: 'Look at the failing build',
            attachments: const [],
            steered: false,
            botId: 'scout',
          ),
          api.ChatRow.user(
            id: 'm:2',
            text: 'I can help too',
            attachments: const [],
            steered: false,
          ),
        ],
        nextBefore: null,
        activeRun: null,
        startedBy: 'scout',
      ),
    );
    await _pump(
      tester,
      bridge,
      title: 'Build check',
      projectTitle: 'kanto',
      opened: opened,
    );
    expect(find.text('kanto · Scout'), findsOneWidget);
    expect(find.text('Look at the failing build'), findsOneWidget);
    // The bot's name sits above its message, and its face beside it. Your own
    // message keeps the plain bubble.
    expect(find.text('Scout'), findsOneWidget);
    expect(find.byType(BotAvatar), findsNWidgets(2));
    await tester.tap(
      find
          .ancestor(
            of: find.byType(BotAvatar).last,
            matching: find.byType(InkResponse),
          )
          .first,
    );
    await tester.pump();
    expect(opened, [_scout]);
  });

  testWidgets('a bot chat has day lines, the bot\'s face and times', (
    tester,
  ) async {
    final now = DateTime.now();
    final yesterday = DateTime(now.year, now.month, now.day - 1, 20);
    final today = DateTime(now.year, now.month, now.day, 0, 10);
    int seconds(DateTime at) => at.millisecondsSinceEpoch ~/ 1000;
    final opened = <api.BotInfo>[];
    final bridge = FakeBridge(
      history: api.ChatHistory(
        writers: [],
        times: [
          api.RowTime(id: 'm:1', at: seconds(yesterday)),
          api.RowTime(
            id: 'm:2',
            at: seconds(yesterday.add(const Duration(minutes: 1))),
          ),
          api.RowTime(id: 'm:3', at: seconds(today)),
        ],
        rows: const [
          api.ChatRow.user(
            id: 'm:1',
            text: 'Any news?',
            attachments: [],
            steered: false,
          ),
          api.ChatRow.assistant(
            id: 'm:2',
            text: 'Two stories',
            streaming: false,
            finalAnswer: true,
          ),
          api.ChatRow.user(
            id: 'm:3',
            text: 'Thanks',
            attachments: [],
            steered: false,
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    );
    await _pump(tester, bridge, title: 'Scout', botIds: ['scout'], opened: opened);
    await tester.pumpAndSettle();

    expect(find.text('Yesterday 20:00'), findsOneWidget);
    expect(find.text('Today 0:10'), findsOneWidget);
    // Your run ends with its time; the bot's starts with its face and time.
    expect(find.text('20:00'), findsOneWidget);
    expect(find.text('20:01'), findsOneWidget);
    expect(find.text('0:10'), findsOneWidget);
    expect(
      tester.getTopLeft(find.text('Yesterday 20:00')).dy,
      lessThan(tester.getTopLeft(find.text('Any news?')).dy),
    );
    await tester.tap(find.bySemanticsLabel("Open Scout's page"));
    await tester.pump();
    expect(opened, [_scout]);
  });

  testWidgets('a project chat keeps the transcript without times', (
    tester,
  ) async {
    final bridge = FakeBridge(
      history: api.ChatHistory(
        writers: [],
        times: [
          api.RowTime(
            id: 'm:1',
            at: DateTime.now().millisecondsSinceEpoch ~/ 1000,
          ),
        ],
        rows: const [
          api.ChatRow.user(
            id: 'm:1',
            text: 'Fix the build',
            attachments: [],
            steered: false,
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    );
    await _pump(tester, bridge, projectTitle: 'kanto');
    await tester.pumpAndSettle();
    expect(find.text('Fix the build'), findsOneWidget);
    expect(find.textContaining('Today'), findsNothing);
  });

  testWidgets('a group run starts with the face and name of the bot that '
      'wrote it', (tester) async {
    final at = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    final opened = <api.BotInfo>[];
    final bridge = FakeBridge(
      history: api.ChatHistory(
        writers: const [
          api.RowWriter(id: 'm:2', botId: 'scout'),
          api.RowWriter(id: 'm:3', botId: 'quill'),
        ],
        times: [
          for (final id in ['m:1', 'm:2', 'm:3']) api.RowTime(id: id, at: at),
        ],
        rows: const [
          api.ChatRow.user(
            id: 'm:1',
            text: 'Who has the numbers?',
            attachments: [],
            steered: false,
          ),
          api.ChatRow.assistant(
            id: 'm:2',
            text: 'I found three sources.',
            streaming: false,
            finalAnswer: false,
          ),
          api.ChatRow.assistant(
            id: 'm:3',
            text: 'I can draft the summary.',
            streaming: false,
            finalAnswer: true,
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    );
    await _pump(
      tester,
      bridge,
      title: 'Team',
      botIds: ['scout', 'quill'],
      opened: opened,
    );
    await tester.pumpAndSettle();

    expect(find.bySemanticsLabel("Open Scout's page"), findsOneWidget);
    expect(find.bySemanticsLabel("Open Quill's page"), findsOneWidget);
    double top(Finder finder) => tester.getTopLeft(finder).dy;
    final quill = find.bySemanticsLabel("Open Quill's page");
    expect(top(quill), greaterThan(top(find.text('I found three sources.'))));
    expect(top(quill), lessThan(top(find.text('I can draft the summary.'))));
    await tester.tap(quill);
    await tester.pump();
    expect(opened, [_quill]);
  });
}

