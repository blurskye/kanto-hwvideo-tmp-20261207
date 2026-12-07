import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/asked_card.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';

const _call = api.AskedProjectCall(
  projectId: 'dir-site',
  chatId: 42,
  runId: 'run-7',
);

final _summary = api.RememberedChatSummary(
  chat: api.ChatSummary(
    id: 42,
    title: 'Fix the header',
    botIds: const [],
    unread: 0,
  ),
  projectId: 2,
);

api.AskedChatView _view(api.PhoneRowStatus status, {String? answer}) =>
    api.AskedChatView(
      chat: _summary,
      status: status,
      answer: answer,
    );

api.BotChangeInfo _change({int files = 2}) => api.BotChangeInfo(
  botId: 'scout',
  projectId: 'dir-site',
  path: '/copies/scout/site',
  branch: 'scout/site',
  files: files,
  added: 12,
  removed: 3,
  paths: const ['src/header.ts', 'src/app.css'],
  comparisonUnavailable: false,
  updatedAt: 10,
);

/// Merging clears the bot's copy, as the machine does.
class _MergeBridge extends FakeBridge {
  @override
  Future<String> mergeBotChanges(
    String machineId,
    String botId,
    String projectId,
  ) async {
    final said = await super.mergeBotChanges(machineId, botId, projectId);
    botChanges = [];
    return said;
  }
}

Future<List<api.RememberedChatSummary>> _pump(
  WidgetTester tester,
  FakeBridge bridge, {
  api.ToolState state = api.ToolState.succeeded,
}) async {
  final opened = <api.RememberedChatSummary>[];
  bridge.projectNamesValue = const [
    api.ProjectName(id: 'dir-site', name: 'Site'),
  ];
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.light),
      // The asking spinner stands still, so the card can settle.
      builder: (context, child) => MediaQuery(
        data: MediaQuery.of(context).copyWith(disableAnimations: true),
        child: child!,
      ),
      home: Scaffold(
        body: SingleChildScrollView(
          child: AskedCard(
            bridge: bridge,
            machineId: 'm1',
            call: _call,
            toolState: state,
            botId: 'scout',
            onOpenChat: opened.add,
          ),
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
  return opened;
}

void main() {
  test('a chat that waits on you is still being asked', () {
    expect(
      askedState(api.ToolState.running, null),
      AskedState.asking,
    );
    expect(
      askedState(api.ToolState.succeeded, api.PhoneRowStatus.ask),
      AskedState.asking,
    );
    expect(
      askedState(api.ToolState.succeeded, api.PhoneRowStatus.idle),
      AskedState.done,
    );
    expect(
      askedState(api.ToolState.succeeded, api.PhoneRowStatus.failed),
      AskedState.failed,
    );
    expect(askedState(api.ToolState.failed, null), AskedState.failed);
  });

  testWidgets('asking follows the project chat until it answers', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..askedChats[42] = [
        _view(api.PhoneRowStatus.working),
        _view(api.PhoneRowStatus.done, answer: 'The header is fixed.'),
      ];
    final opened = await _pump(tester, bridge);
    expect(find.text('Asking Site…'), findsOneWidget);
    expect(find.text('The header is fixed.'), findsNothing);

    await tester.pump(const Duration(seconds: 3));
    await tester.pumpAndSettle();
    expect(find.text('Asked Site'), findsOneWidget);
    expect(find.text('Done'), findsOneWidget);
    expect(find.text('The header is fixed.'), findsOneWidget);
    expect(bridge.askedChatReads, [42, 42]);

    await tester.tap(find.text('Open'));
    expect(opened.single.chat.id, 42);
  });

  testWidgets('Review shows the copy, and Discard settles it', (tester) async {
    final bridge = FakeBridge()
      ..askedChats[42] = [_view(api.PhoneRowStatus.done, answer: 'Done.')]
      ..botChanges = [_change()]
      ..attention = const api.AttentionFeed(
        rows: [
          api.AttentionRow(
            eventId: 'changes:rev',
            kind: api.AttentionKind.changes(
              botId: 'scout',
              projectId: 'dir-site',
              revision: 'rev-3',
              files: 2,
              added: 12,
              removed: 3,
            ),
            since: 10,
            seen: false,
          ),
        ],
        count: 1,
      );
    await _pump(tester, bridge);
    expect(find.text('src/header.ts'), findsNothing);
    await tester.tap(find.text('Review 2 files'));
    await tester.pumpAndSettle();
    expect(find.text('src/header.ts'), findsOneWidget);
    expect(find.text('+12 −3'), findsOneWidget);
    expect(find.text('Merge into Site'), findsOneWidget);

    await tester.tap(find.text('Discard'));
    await tester.pumpAndSettle();
    expect(bridge.discarded, ['scout:dir-site']);
    expect(find.text('Discarded'), findsOneWidget);
    expect(find.text('Review 2 files'), findsNothing);
  });

  testWidgets('Merge settles once nothing is left to merge', (tester) async {
    final bridge = _MergeBridge()
      ..askedChats[42] = [_view(api.PhoneRowStatus.idle)]
      ..botChanges = [_change(files: 1)];
    await _pump(tester, bridge);
    await tester.tap(find.text('Review 1 file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Merge into Site'));
    await tester.pumpAndSettle();
    expect(bridge.merged, ['scout:dir-site']);
    expect(find.text('Merged'), findsOneWidget);
  });

  testWidgets('a discard with no copy to match says to review again', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..askedChats[42] = [_view(api.PhoneRowStatus.done)]
      ..botChanges = [_change()];
    await _pump(tester, bridge);
    await tester.tap(find.text('Review 2 files'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Discard'));
    await tester.pumpAndSettle();
    expect(bridge.discarded, isEmpty);
    expect(
      find.text('The copy changed. Review it again before discarding.'),
      findsOneWidget,
    );
    expect(find.text('Discarded'), findsNothing);
    await tester.pump(const Duration(seconds: 4));
  });

  testWidgets("a failed project chat didn't finish", (tester) async {
    final bridge = FakeBridge()
      ..askedChats[42] = [_view(api.PhoneRowStatus.failed)];
    await _pump(tester, bridge);
    expect(find.text('Asked Site'), findsOneWidget);
    expect(find.text("Didn't finish"), findsOneWidget);
    expect(find.text('Retry'), findsOneWidget);
    expect(bridge.askedChatReads, [42]);
  });
}
