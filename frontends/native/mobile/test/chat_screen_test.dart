import 'dart:async';

import 'package:flutter/foundation.dart' show debugDefaultTargetPlatformOverride;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/chat/composer.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/chat/tool_views.dart';
import 'package:kanto/src/device_shortcuts.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/theme.dart';
import 'package:kanto/src/settings/phone_preferences.dart';

import 'support/banner.dart';
import 'support/chat_activity_fixture.dart';
import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';
import 'support/retry_fixture.dart';

Future<void> pumpChat(
  WidgetTester tester,
  FakeBridge bridge, {
  PhonePreferences? preferences,
  Brightness brightness = Brightness.light,
}) async {
  // The default test view is 266x200 logical pixels, too short for the phone
  // composer and a few tool rows, so give the chat the goldens' phone view.
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  final app = MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: kantoTheme(brightness),
      home: ChatScreen(
        bridge: bridge,
        machineId: 'machine-1',
        chatId: 7,
        title: 'Chat',
        pendingSends: PendingSends(),
      ),
  );
  await tester.pumpWidget(preferences == null ? app : PhonePreferencesScope(preferences: preferences, child: app));
  await tester.pump();
  await tester.pump();
}

/// The text currently in the composer field.
String _composerText(WidgetTester tester) => tester
    .widget<TextField>(find.byKey(const ValueKey('composer-field')))
    .controller!
    .text;

/// Pumps a chat on a phone with the given metrics, such as a keyboard open.
Future<void> pumpChatOnPhone(
  WidgetTester tester,
  FakeBridge bridge,
  MediaQueryData phone,
) async {
  tester.view.physicalSize = phone.size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.light),
      home: MediaQuery(
        data: phone,
        child: ChatScreen(
          bridge: bridge,
          machineId: 'machine-1',
          chatId: 7,
          title: 'Chat',
          pendingSends: PendingSends(),
        ),
      ),
    ),
  );
  await tester.pump();
  await tester.pump();
}

class _GoalBridge extends FakeBridge {
  bool refuseGoal = true;
  final changes = <(api.GoalIntent, int?)>[];

  @override
  api.GoalIntent? parseGoalCommand(String text) => switch (text) {
    '/goal Ship it' => const api.GoalIntent.set_(value: 'Ship it'),
    _ => null,
  };

  @override
  Future<api.ChatGoal> applyChatGoal(
    String machineId,
    int chatId,
    api.GoalIntent intent, {
    int? expectedRevision,
  }) async {
    if (intent is api.GoalIntent_Show) {
      return api.ChatGoal(chatId: chatId, revision: 4);
    }
    changes.add((intent, expectedRevision));
    if (refuseGoal) throw StateError('Goal was refused');
    return api.ChatGoal(chatId: chatId, revision: 5, value: 'Ship it');
  }
}

class _RuntimeBridge extends FakeBridge {
  final runtimeResult = Completer<api.ChatRuntime?>();

  @override
  Future<api.ChatRuntime?> chatRuntime(String machineId, int chatId) =>
      runtimeResult.future;
}

class _PasteBridge extends FakeBridge {
  final pasted = <(String, int, String, String, List<int>)>[];
  @override
  Future<api.AttachmentInfo> uploadAttachment(
    String machineId, int chatId, String name, String contentType, List<int> bytes,
  ) {
    pasted.add((machineId, chatId, name, contentType, bytes));
    return super.uploadAttachment(machineId, chatId, name, contentType, bytes);
  }
}

class _GatedWorkerDraft extends FakeBridge {
  final workerDraft = Completer<void>();
  int workerDraftReads = 0;

  @override
  Future<api.DraftState> loadDraft(String machineId, int chatId) async {
    if (chatId == 8) {
      workerDraftReads++;
      await workerDraft.future;
    }
    return super.loadDraft(machineId, chatId);
  }
}

void main() {
  if (autoUpdateGoldenFiles) setUpAll(loadPhoneFonts);
  testWidgets('explicit clipboard files reach the captured chat once', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.android;
    try {
      const channel = MethodChannel('bot.kanto.flutter/clipboard_files');
      final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final bridge = _PasteBridge()..draftText = 'Keep this draft';
      Future<void> paste() async {
        await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyV);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
        await tester.pump();
      }
      messenger.setMockMethodCallHandler(channel, (_) async => {
        'text': null,
        'files': [
          {'name': 'note.txt', 'mime': 'text/plain', 'bytes': Uint8List.fromList([65])},
        ],
      });
      await pumpChat(tester, bridge);
      await tester.tap(find.byKey(const ValueKey('composer-field')));
      await paste();
      final (machine, chat, name, mime, bytes) = bridge.pasted.single;
      expect((machine, chat, name, mime), ('machine-1', 7, 'note.txt', 'text/plain'));
      expect(bytes, [65]);
      messenger.setMockMethodCallHandler(channel, (_) async => {'text': null, 'files': []});
      await paste();
      expect(bridge.pasted, hasLength(1));
      expect(_composerText(tester), 'Keep this draft');
    } finally {
      debugDefaultTargetPlatformOverride = null;
    }
  });

  testWidgets('reloaded paste setting prevents file acquisition', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.android;
    try {
      const channel = MethodChannel('bot.kanto.flutter/clipboard_files');
      final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      var acquisitions = 0;
      messenger.setMockMethodCallHandler(channel, (_) async {
        acquisitions++;
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final bridge = _PasteBridge();
      final saved = PhonePreferences(bridge);
      await saved.load();
      await saved.update((current) => current.copyWith(pasteFiles: false));
      saved.dispose();
      final reloaded = PhonePreferences(bridge);
      addTearDown(reloaded.dispose);
      await reloaded.load();
      await pumpChat(tester, bridge, preferences: reloaded);
      await tester.tap(find.byKey(const ValueKey('composer-field')));
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyV);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pump();
      expect(acquisitions, 0);
      expect(bridge.pasted, isEmpty);
    } finally {
      debugDefaultTargetPlatformOverride = null;
    }
  });

  testWidgets('the saved chat width applies to the transcript and composer', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1200, 860);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.thinking(
            id: 'thought',
            text: 'A thought',
            streaming: false,
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    )..draftText = 'Keep this draft';
    final saved = PhonePreferences(bridge);
    await saved.load();
    await saved.update(
      (current) => current.copyWith(chatWidth: api.PhoneChatWidth.wide),
    );
    saved.dispose();
    final reloaded = PhonePreferences(bridge);
    await reloaded.load();
    addTearDown(reloaded.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: PhonePreferencesScope(
          preferences: reloaded,
          child: ChatScreen(
            bridge: bridge,
            machineId: 'machine-1',
            chatId: 7,
            title: 'Chat',
            pendingSends: PendingSends(),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(reloaded.value!.chatWidth, api.PhoneChatWidth.wide);
    final transcript = find.byType(ListView);
    final composer = find.byType(Composer);
    final wideTranscript = tester.getRect(transcript);
    final wideComposer = tester.getRect(composer);
    expect(wideTranscript.center.dx, wideComposer.center.dx);
    await reloaded.update(
      (current) => current.copyWith(chatWidth: api.PhoneChatWidth.reading),
    );
    await tester.pumpAndSettle();
    expect(tester.getSize(transcript).width, lessThan(wideTranscript.width));
    expect(tester.getSize(composer).width, lessThan(wideComposer.width));
    expect(_composerText(tester), 'Keep this draft');
  });
  for (final accepted in [true, false]) {
    testWidgets('failed turn retries through its own receipt (accepted: $accepted)',
        (tester) async {
      final bridge = RetryFixture();
      await pumpChat(tester, bridge);
      bridge.finishWithFailure();
      await tester.pumpAndSettle();

      final retry = find.widgetWithText(OutlinedButton, 'Try again');
      expect(find.text("Couldn't finish."), findsOneWidget);
      await tester.tap(retry);
      await tester.pump();
      expect(retry, findsNothing);
      expect(find.text("Couldn't finish."), findsNothing);
      final (request, readOnly) = bridge.requests.single;
      expect(readOnly, isFalse);
      expect(request, containsPair('chat_id', 7));
      expect(request, containsPair('runtime_id', '0123456789abcdef0123456789abcdef'));
      expect(request, containsPair('source_run_id', 'failed-run'));
      expect(request['operation_id'], isNotEmpty);

      if (accepted) {
        bridge.accept();
        await tester.pumpAndSettle();
        expect(bridge.watched, ['failed-run', 'fresh-run']);
        expect(retry, findsNothing);
      } else {
        bridge.reply.completeError(StateError('private detail'));
        await tester.pumpAndSettle();
        expect(find.text("Couldn't retry."), findsOneWidget);
        expect(find.textContaining('private detail'), findsNothing);
        expect(tester.widget<OutlinedButton>(retry).onPressed, isNotNull);
        bridge.reply = Completer<String>();
        await tester.tap(retry);
        await tester.pump();
        expect(bridge.requests.last.$1, request);
        expect(bridge.requests.last.$2, isTrue);
        bridge.accept();
        await tester.pumpAndSettle();
        expect(bridge.watched, ['failed-run', 'fresh-run']);
        expect(retry, findsNothing);
      }
    });
  }

  testWidgets('the subagent bar opens a worker and follows owner updates', (
    tester,
  ) async {
    // A live agent leads with the running spinner; stilled, the bar can settle.
    tester.platformDispatcher.accessibilityFeaturesTestValue =
        const FakeAccessibilityFeatures(disableAnimations: true);
    addTearDown(tester.platformDispatcher.clearAccessibilityFeaturesTestValue);
    final bridge = FakeBridge()
      ..subagentBar = const api.PhoneSubagentBar(
        label: 'Sisyphus · Compare the source evidence',
        agents: [
          api.PhoneBarAgent(chatId: 8, name: 'Sisyphus',
              task: 'Compare the source evidence', live: true),
        ],
      );
    if (autoUpdateGoldenFiles) {
      await pumpChat(tester, bridge, brightness: Brightness.dark);
      await expectLater(find.byType(MaterialApp),
          matchesGoldenFile('goldens/capture_subagent_bar_dark.png'));
    }
    await pumpChat(tester, bridge);
    if (autoUpdateGoldenFiles) {
      // MaterialApp eases from the dark theme over 200ms; let it land.
      await tester.pump(const Duration(milliseconds: 300));
      await expectLater(find.byType(MaterialApp),
          matchesGoldenFile('goldens/capture_subagent_bar.png'));
    }
    await tester.tap(find.text('Sisyphus · Compare the source evidence'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Compare the source evidence'));
    await tester.pumpAndSettle();
    expect(find.text('Talking to Sisyphus'), findsOneWidget);
    await tester.tap(find.text('Main chat'));
    await tester.pumpAndSettle();
    bridge.subagentBar = const api.PhoneSubagentBar(label: '', agents: []);
    bridge.machineUpdates.add(const api.MachineUpdate.workersChanged(chatId: 7));
    await tester.pumpAndSettle();
    expect(find.text('Sisyphus · Compare the source evidence'), findsNothing);
  });

  testWidgets('worker drafts survive leaving Workspace before the read', (
    tester,
  ) async {
    final bridge = _GatedWorkerDraft()
      ..draftRevision = 4
      ..workers = const [
        api.PhoneWorker(
          runId: 'worker-run',
          chatId: 8,
          name: 'Sisyphus',
          assignment: 'Verify tests',
          status: api.PhoneWorkerStatus.done,
          active: false,
        ),
      ]
      ..subagentBar = const api.PhoneSubagentBar(
        label: 'Worker conversations',
        agents: [
          api.PhoneBarAgent(
            chatId: 8,
            name: 'Sisyphus',
            task: 'Verify tests',
            live: false,
          ),
        ],
      );
    await pumpChat(tester, bridge);
    await tester.tap(find.bySemanticsLabel('Open workspace'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Subagents'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Verify tests'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Open conversation'));
    await tester.pumpAndSettle();
    expect(bridge.workerDraftReads, 1);

    await tester.enterText(
      find.byKey(const ValueKey('composer-field')),
      'Keep this worker draft',
    );
    tester.state<NavigatorState>(find.byType(Navigator)).popUntil(
      (route) => route.isFirst,
    );
    await tester.pumpAndSettle();
    expect(bridge.saves, isEmpty);

    await tester.tap(find.text('Worker conversations'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Verify tests'));
    await tester.pumpAndSettle();
    expect(bridge.workerDraftReads, 2);
    expect(_composerText(tester), 'Keep this worker draft');

    bridge.workerDraft.complete();
    await tester.pumpAndSettle();
    expect(bridge.saves, [
      (text: 'Keep this worker draft', expectedRevision: 4),
    ]);
  });

  testWidgets('a finished turn has one fold, open in Full', (tester) async {
    final bridge = FakeBridge(history: activityHistory())
      ..devicePreferencesValue = phonePreferences().copyWith(
        toolCalls: api.PhoneToolCallView.full,
      );
    await pumpChat(tester, bridge);
    final fold = find.text('Worked for 36s · 3 steps');
    expect(fold, findsOneWidget);
    expect(find.text('Read transcript.css'), findsOneWidget);
    await tester.tap(fold);
    await tester.pump();
    expect(find.text('Read transcript.css'), findsNothing);
    expect(find.text('Run transcript tests'), findsOneWidget);
    expect(find.text('The spacing is tighter.'), findsOneWidget);
  });

  testWidgets('reset toggle keeps state on error and follows automatic resume', (
    tester,
  ) async {
    final bridge = FakeBridge(history: usageHistory(limitState()));
    await pumpChat(tester, bridge);
    expect(find.text('Usage limit reached · OpenCode'), findsOneWidget);
    expect(find.textContaining('Resets in '), findsOneWidget);
    final toggle = find.widgetWithText(FilterChip, 'Resume at reset');
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(find.text("Couldn't save."), findsOneWidget);
    expect(tester.widget<FilterChip>(toggle).selected, isFalse);

    bridge.usageWrite = limitState(queued: true);
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(tester.widget<FilterChip>(toggle).selected, isTrue);
    expect(bridge.resetRequests.last, ('machine-1', 7, 'run-limit', true));
    bridge.usageRead = limitState(resumedAtReset: true, successor: 'after-reset');
    bridge.machineUpdates.add(const api.MachineUpdate.runChanged(
      runId: 'after-reset', chatId: 7, status: 'running',
    ));
    await tester.pumpAndSettle();
    expect(find.text('Resumed at reset'), findsOneWidget);
    expect(toggle, findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('the account sheet resumes the stopped run on a selected account', (
    tester,
  ) async {
    final bridge = FakeBridge(history: usageHistory(limitState()))
      ..usageResume = limitState(resumedAccount: 'Workspace', successor: 'next');
    await pumpChat(tester, bridge);
    final open = find.widgetWithText(OutlinedButton, 'Use another account');
    await tester.tap(open);
    await tester.pumpAndSettle();
    expect(find.text('No other account'), findsOneWidget);
    expect(find.text('Models'), findsOneWidget);
    Navigator.of(tester.element(find.text('No other account'))).pop();
    await tester.pumpAndSettle();

    bridge.resumeAccounts = [const api.PhoneUsageAccount(id: 'other', label: 'Workspace')];
    await tester.tap(open);
    await tester.pumpAndSettle();
    await tester.tap(find.text('OpenCode · Workspace'));
    await tester.pumpAndSettle();
    expect(bridge.resumeRequests.single, ('machine-1', 7, 'run-limit', 'other'));
    expect(find.text('Resumed on OpenCode · Workspace'), findsOneWidget);
    expect(open, findsNothing);
    expect(bridge.sentSpeeds, isEmpty);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('an ineligible saved failure has no retry action', (tester) async {
    await pumpChat(tester, FakeBridge(history: failedHistory));
    expect(find.text("Couldn't finish."), findsOneWidget);
    expect(find.text('Try again'), findsNothing);
  });

  testWidgets('an eligible saved failure retries its recorded run', (tester) async {
    final bridge = RetryFixture()
      ..history = const api.ChatHistory(writers: [], times: [], rows: [
        api.ChatRow.notice(
          id: 'm:2', kind: api.NoticeKind.error, text: "Couldn't finish.",
          failedRun: api.FailedRunNotice(runId: 'saved-run', retryAllowed: true),
          names: [],
        ),
      ]);
    await pumpChat(tester, bridge);
    final retry = find.widgetWithText(OutlinedButton, 'Try again');
    expect(retry, findsOneWidget);
    await tester.tap(retry);
    await tester.pump();
    expect(bridge.requests.single.$1['source_run_id'], 'saved-run');
    bridge.accept();
    await tester.pumpAndSettle();
    expect(retry, findsNothing);
  });

  testWidgets('a scheduled rate-limit retry shows its attempt', (tester) async {
    final bridge = FakeBridge()
      ..history = const api.ChatHistory(writers: [], times: [],
        nextBefore: null,
        activeRun: null,
        rows: [
          api.ChatRow.retry(id: 'retry', delayMs: 6000, attempt: 2, max: 3),
        ],
      );
    await pumpChat(tester, bridge);
    expect(find.text('Rate limited · retrying in 6s (2/3)'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('access label stays empty until the runtime loads', (
    tester,
  ) async {
    final bridge = _RuntimeBridge();
    await pumpChat(tester, bridge);
    final composer = find.byType(Composer);
    final before = tester.getRect(composer);
    expect(tester.widget<Composer>(composer).accessLabel, '');
    expect(find.text('Access'), findsNothing);
    bridge.runtimeResult.complete(
      const api.ChatRuntime(
        agentId: 'main',
        providerId: 'test',
        modelId: 'model',
        effort: 'default',
        access: api.AccessChoice.workspaceWrite,
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('Workspace write'), findsOneWidget);
    expect(tester.getRect(composer), before);
  });

  testWidgets('with the keyboard open the greeting and a long draft fit', (
    tester,
  ) async {
    // A 320x640 phone, a 280px keyboard and a 24px top inset: the header, the
    // greeting and the composer must fit above the keyboard without overflow.
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [],
        nextBefore: null,
        activeRun: null,
      ),
    );
    await pumpChatOnPhone(
      tester,
      bridge,
      const MediaQueryData(
        size: Size(320, 640),
        viewInsets: EdgeInsets.only(bottom: 280),
        padding: EdgeInsets.only(top: 24),
      ),
    );
    await tester.enterText(
      find.byKey(const ValueKey('composer-field')),
      List.filled(11, 'line').join('\n'),
    );
    await tester.pump();

    expect(tester.takeException(), isNull);
    expect(
      tester.getRect(find.byKey(const ValueKey('send-button'))).bottom,
      lessThanOrEqualTo(360),
    );

    // A shorter window leaves 75 px below the header when the keyboard opens.
    await pumpChatOnPhone(
      tester,
      bridge,
      const MediaQueryData(
        size: Size(320, 640),
        viewInsets: EdgeInsets.only(bottom: 489),
        padding: EdgeInsets.only(top: 24),
      ),
    );
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
    await tester.tap(find.byKey(const ValueKey('send-button')));
    await tester.pump();
    expect(bridge.sends, hasLength(1));
  });

  testWidgets('a second tap on Stop does not stop the run again', (
    tester,
  ) async {
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [],
        nextBefore: null,
        activeRun: api.ActiveRun(runId: 'run-1', replayAfter: 0),
      ),
    );
    await pumpChat(tester, bridge);
    await tester.tap(find.byKey(const ValueKey('stop-button')));
    await tester.pump();
    // The first tap may already have ended the run; then there is no button.
    if (find.byKey(const ValueKey('stop-button')).evaluate().isNotEmpty) {
      await tester.tap(find.byKey(const ValueKey('stop-button')));
      await tester.pump();
    }
    expect(bridge.stoppedRuns, ['run-1']);
  });

  testWidgets('a sent message clears the composer', (tester) async {
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [],
        nextBefore: null,
        activeRun: null,
      ),
    );
    await pumpChat(tester, bridge);
    await tester.enterText(
      find.byKey(const ValueKey('composer-field')),
      'Ship it',
    );
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('send-button')));
    await tester.pump();
    await tester.pump();

    expect(bridge.sends.map((send) => send.text), ['Ship it']);
    expect(_composerText(tester), '');

    bridge.sendGate = Completer<void>();
    await tester.pumpWidget(const SizedBox.shrink());
    await pumpChat(tester, bridge);
    final field = find.byKey(const ValueKey('composer-field'));
    await tester.enterText(field, 'Next step');
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('send-button')));
    await tester.pump();
    expect(bridge.sends.last.text, 'Next step');
    await tester.enterText(field, 'Next step ');
    await tester.pump();
    bridge.sendGate!.complete();
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 800));
    expect(_composerText(tester), 'Next step ');
    expect(bridge.draftText, 'Next step ');
  });

  testWidgets('a failed send keeps the draft for another try', (tester) async {
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [],
        nextBefore: null,
        activeRun: null,
      ),
    )..failSends = 1;
    await pumpChat(tester, bridge);
    await tester.enterText(
      find.byKey(const ValueKey('composer-field')),
      'Try again',
    );
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('send-button')));
    await tester.pump();
    await tester.pump();

    expect(bridge.sends, hasLength(1));
    expect(_composerText(tester), 'Try again');
    expect(find.text("Couldn't send."), findsOneWidget);
  });

  testWidgets('a refused goal command keeps the draft for retry', (tester) async {
    final goal = _GoalBridge()..draftText = '/goal Ship it';
    await pumpChat(tester, goal);
    final field = find.byKey(const ValueKey('composer-field'));
    final send = find.byKey(const ValueKey('send-button'));
    await tester.enterText(field, '/goal Ship it');
    await tester.pump();
    await tester.tap(send);
    await tester.pumpAndSettle();
    expect(_composerText(tester), '/goal Ship it');
    const failure = "Couldn't open or change the goal.";
    expect(find.text(failure), findsOneWidget);

    goal.refuseGoal = false;
    await dismissBanner(tester);
    await tester.tap(send);
    await tester.pumpAndSettle();
    expect(goal.changes, [
      (const api.GoalIntent.set_(value: 'Ship it'), 4),
      (const api.GoalIntent.set_(value: 'Ship it'), 4),
    ]);
    expect(goal.sends, isEmpty);
    expect(_composerText(tester), isEmpty);
    expect(find.text(failure), findsNothing);
    await tester.pump(const Duration(milliseconds: 800));
    expect(goal.saves.last.text, isEmpty);
    expect(goal.draftText, isEmpty);
  });

  testWidgets('a streamed token is appended to the last message', (
    tester,
  ) async {
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [],
        nextBefore: null,
        activeRun: api.ActiveRun(runId: 'run-1', replayAfter: 0),
      ),
    );
    await pumpChat(tester, bridge);

    bridge.runs.add(
      const api.RunUpdate(
        runId: 'run-1',
        lastSequence: 1,
        order: ['run:run-1:0'],
        rows: [
          api.ChatRow.assistant(
            id: 'run:run-1:0',
            text: 'He',
            streaming: true,
            finalAnswer: false,
          ),
        ],
        appends: [],
        status: api.RunStatus.running(),
      ),
    );
    // The update arrives through the bridge stream; one more frame lets the
    // list build the new row.
    await tester.pump();
    await tester.pump();
    expect(tester.widget<MarkdownBody>(find.byType(MarkdownBody)).data, 'He');

    bridge.runs.add(
      const api.RunUpdate(
        runId: 'run-1',
        lastSequence: 2,
        order: null,
        rows: [],
        appends: [api.RowAppend(id: 'run:run-1:0', text: 'llo')],
        status: api.RunStatus.running(),
      ),
    );
    await tester.pump();
    expect(
      tester.widget<MarkdownBody>(find.byType(MarkdownBody)).data,
      'Hello',
    );
    expect(find.byType(MarkdownBody), findsOneWidget);
  });

  testWidgets('a recorded spawned agent opens its workspace detail', (
    tester,
  ) async {
    final bridge =
        FakeBridge(
            history: const api.ChatHistory(writers: [], times: [],
              rows: [
                api.ChatRow.tool(
                  id: 'spawn',
                  title: 'Delegate',
                  target: 'Sisyphus',
                  state: api.ToolState.succeeded,
                  details:
                      '{"run_id":"sources-run"}\n\nRaw presentation:\n{"version":1,"kind":"delegate","title":"Delegate","target":"Sisyphus","arguments":{"agent_id":"Sisyphus","task":"Compare the source evidence","background":true}}',
                  presentation: api.PhoneToolPresentation(
                    kind: 'delegate',
                    agent: 'Sisyphus',
                    task: 'Compare the source evidence',
                    background: true,
                    workerRunId: 'sources-run',
                    askHasCall: false,
                    sources: [],
                  ),
                  files: [],
                  inGroup: false,
                  scriptCall: false,
                ),
              ],
              nextBefore: null,
              activeRun: null,
            ),
          )
          ..workers = const [
            api.PhoneWorker(
              runId: 'sources-run',
              chatId: 8,
              name: 'Sisyphus',
              assignment: 'Compare the source evidence',
              status: api.PhoneWorkerStatus.done,
              active: false,
            ),
          ]
          ..devicePreferencesValue = phonePreferences().copyWith(
            toolCalls: api.PhoneToolCallView.full,
          );
    await pumpChat(tester, bridge);
    await tester.pumpAndSettle();
    expect(find.text('background'), findsNothing);
    expect(find.text('Sisyphus'), findsOneWidget);
    await tester.tap(find.text('Compare the source evidence'));
    await tester.pumpAndSettle();
    expect(find.text('Subagents'), findsOneWidget);
    expect(find.text('Sisyphus · '), findsOneWidget);
    expect(find.text('Compare the source evidence'), findsOneWidget);
  });

  testWidgets('the saved tools shortcut cycles Full Minimal Compressed', (
    tester,
  ) async {
    final bridge = FakeBridge();
    bridge.devicePreferencesValue = phonePreferences().copyWith(
      toolCalls: api.PhoneToolCallView.full,
    );
    await pumpChat(tester, bridge);
    for (final view in [
      api.PhoneToolCallView.minimal,
      api.PhoneToolCallView.compressed,
      api.PhoneToolCallView.full,
    ]) {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyO);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pump();
      expect(bridge.devicePreferencesSaves.last.toolCalls, view);
    }
    expect(
      await DeviceShortcuts.of(bridge).save(
        '{"app.tools.expand":[{"key":"j","control":true,"shift":false,"alt":false,"meta":false}]}',
      ),
      isTrue,
    );
    await tester.pump();
    final count = bridge.devicePreferencesSaves.length;
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyO);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pump();
    expect(bridge.devicePreferencesSaves.length, count + 1);
    expect(
      bridge.devicePreferencesSaves.last.toolCalls,
      api.PhoneToolCallView.minimal,
    );
  });

  testWidgets('a tool-call group opens on tap and shows its calls', (
    tester,
  ) async {
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.toolGroup(
            id: 'group:tool:a',
            summary: 'Read 2 files',
            failed: 0,
            count: 2,
            running: false,
          ),
          api.ChatRow.tool(
            files: [],
            id: 'tool:a',
            title: 'Read a.md',
            target: null,
            state: api.ToolState.succeeded,
            details: 'alpha',
            inGroup: true,
            scriptCall: false,
            script: null,
          ),
          api.ChatRow.tool(
            files: [],
            id: 'tool:b',
            title: 'Read b.md',
            target: null,
            state: api.ToolState.succeeded,
            details: 'beta',
            inGroup: true,
            scriptCall: false,
            script: null,
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    );
    bridge.devicePreferencesValue = phonePreferences().copyWith(
      toolCalls: api.PhoneToolCallView.compressed,
    );
    await pumpChat(tester, bridge);

    expect(find.text('Read 2 files'), findsOneWidget);
    expect(find.byType(ToolLine), findsNothing);

    await tester.tap(find.byType(ToolGroupHeader));
    await tester.pump();
    expect(find.byType(ToolLine), findsNWidgets(2));
  });

  testWidgets('a question sits on the composer and Answer sends the chosen option', (
    tester,
  ) async {
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.question(
            id: 'q:question-1',
            questionId: 'question-1',
            runId: 'run-1',
            answers: [],
            prompts: [
              api.QuestionPrompt(
                text: 'Which one?',
                header: null,
                kind: api.PromptKind.choice,
                options: ['Alpha', 'Beta'],
                optionDescriptions: ['', ''],
                answerLimit: 16384,
                multiSelect: false,
                // The mock's asks always take an own answer.
                allowOther: true,
              ),
            ],
            status: api.PhoneQuestionStatus.pending,
          ),
        ],
        nextBefore: null,
        activeRun: api.ActiveRun(runId: 'run-1', replayAfter: 0),
      ),
    );
    await pumpChat(tester, bridge);
    // The composer grows to fit the card before it takes taps.
    await tester.pump(const Duration(milliseconds: 300));

    // The field stays for a typed answer; Answer waits for a pick.
    expect(find.byKey(const ValueKey('composer-field')), findsOneWidget);
    final answer = find.bySemanticsLabel('Answer the question');
    expect(
      tester.getSemantics(answer),
      isSemantics(isButton: true, isEnabled: false),
    );
    expect(find.byKey(const ValueKey('stop-button')), findsOneWidget);
    await tester.tap(find.text('Beta'));
    await tester.pump();
    expect(bridge.answers, isEmpty);
    expect(
      find.text(
        'Type your own answer, or leave this blank to use the selected option',
      ),
      findsOneWidget,
    );
    await tester.tap(answer);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 250));
    expect(find.text('Beta'), findsNothing);

    expect(bridge.answers, hasLength(1));
    expect(bridge.answers.single.questionId, 'question-1');
    expect(bridge.answers.single.selected, [
      [1],
    ]);
    expect(bridge.answers.single.other, ['']);
  });

  testWidgets('stop asks the runtime to stop the run in progress', (
    tester,
  ) async {
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [],
        nextBefore: null,
        activeRun: api.ActiveRun(runId: 'run-1', replayAfter: 0),
      ),
    );
    await pumpChat(tester, bridge);

    await tester.tap(find.byKey(const ValueKey('stop-button')));
    await tester.pump();

    expect(bridge.stoppedRuns, ['run-1']);
  });

  testWidgets('Full opens new calls and cycling clears a hand-closed call', (
    tester,
  ) async {
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.toolGroup(
            id: 'group:tool:a',
            summary: 'Read 2 files',
            failed: 0,
            count: 2,
            running: false,
          ),
          api.ChatRow.tool(
            files: [],
            id: 'tool:a',
            title: 'Read a.md',
            target: null,
            state: api.ToolState.succeeded,
            details: 'alpha',
            inGroup: true,
            scriptCall: false,
            script: null,
          ),
          api.ChatRow.tool(
            files: [],
            id: 'tool:b',
            title: 'Read b.md',
            target: null,
            state: api.ToolState.succeeded,
            details: 'beta',
            inGroup: true,
            scriptCall: false,
            script: null,
          ),
        ],
        nextBefore: null,
        activeRun: api.ActiveRun(runId: 'run-1', replayAfter: 0),
      ),
    );
    bridge.devicePreferencesValue = phonePreferences().copyWith(
      toolCalls: api.PhoneToolCallView.compressed,
    );
    await pumpChat(tester, bridge);

    // Ctrl+O cycles Compressed to Full; group headers disappear.
    expect(find.byType(ToolLine), findsNothing);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyO);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pump();
    expect(find.byType(ToolLine), findsNWidgets(2));
    // The details of both calls show as well.
    expect(find.byType(SelectableText), findsNWidgets(2));

    // A group that arrives while the full view is on is open too.
    bridge.runs.add(
      const api.RunUpdate(
        runId: 'run-1',
        lastSequence: 1,
        order: [
          'group:tool:a',
          'tool:a',
          'tool:b',
          'group:tool:c',
          'tool:c',
          'tool:d',
        ],
        rows: [
          api.ChatRow.toolGroup(
            id: 'group:tool:c',
            summary: 'Ran 2 commands',
            failed: 0,
            count: 2,
            running: false,
          ),
          api.ChatRow.tool(
            files: [],
            id: 'tool:c',
            title: 'Run tests',
            target: null,
            state: api.ToolState.succeeded,
            details: 'ok',
            inGroup: true,
            scriptCall: false,
            script: null,
          ),
          api.ChatRow.tool(
            files: [],
            id: 'tool:d',
            title: 'Run lint',
            target: null,
            state: api.ToolState.succeeded,
            details: 'ok',
            inGroup: true,
            scriptCall: false,
            script: null,
          ),
        ],
        appends: [],
        status: api.RunStatus.running(),
      ),
    );
    await tester.pump();
    expect(find.byType(ToolLine), findsNWidgets(4));

    expect(find.byType(ToolGroupHeader), findsNothing);
    await tester.tap(find.text('Read a.md'));
    await tester.pump();
    expect(find.byType(SelectableText), findsNWidgets(3));

    // Minimal keeps the calls, without details or groups.
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyO);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pump();
    expect(find.byType(ToolLine), findsNWidgets(4));
    expect(find.byType(SelectableText), findsNothing);

    // Compressed shows only the groups.
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyO);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pump();
    expect(find.byType(ToolLine), findsNothing);
    expect(find.byType(ToolGroupHeader), findsNWidgets(2));
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyO);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pump();
    expect(find.byType(ToolLine), findsNWidgets(4));
    expect(find.byType(SelectableText), findsNWidgets(4));
  });

  testWidgets('a proposed plan shows as a card and Execute plan starts it', (
    tester,
  ) async {
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.user(
            id: 'm:1',
            text: 'Plan the move',
            attachments: [],
            steered: false,
          ),
          api.ChatRow.tool(
            files: [],
            id: 'tool:old',
            title: 'Plan',
            target: null,
            state: api.ToolState.succeeded,
            details: '',
            inGroup: false,
            scriptCall: false,
            script: null,
            plan: 'Old plan',
          ),
          api.ChatRow.user(
            id: 'm:3',
            text: 'Try again',
            attachments: [],
            steered: false,
          ),
          api.ChatRow.tool(
            files: [],
            id: 'tool:new',
            title: 'Plan',
            target: null,
            state: api.ToolState.succeeded,
            details: '',
            inGroup: false,
            scriptCall: false,
            script: null,
            plan: '# Move\n\nCopy the files first.',
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    )..draftText = 'Keep this draft';
    await pumpChat(tester, bridge);
    await tester.pumpAndSettle();

    expect(find.text('Implementation plan'), findsNWidgets(2));
    // An earlier plan you answered is only saved; the latest waits for you.
    expect(find.text('Saved plan'), findsOneWidget);
    expect(find.text('Ready for your review'), findsOneWidget);
    expect(find.text('Copy the files first.'), findsOneWidget);
    expect(find.byType(ToolLine), findsNothing);
    expect(
      find.text('Approve this plan to start implementation and verification.'),
      findsOneWidget,
    );

    await tester.tap(find.text('Execute plan'));
    await tester.pump();
    await tester.pump();
    expect(bridge.queuedSends, ['execute it']);
    expect(bridge.sends, isEmpty);
    expect(_composerText(tester), 'Keep this draft');
    expect(find.text('execute it'), findsOneWidget);
    expect(find.text('Execute plan'), findsNothing);
    expect(find.text('Saved plan'), findsNWidgets(2));
  });

  testWidgets('a plan waits while the machine is offline', (tester) async {
    final bridge = FakeBridge(
      history: const api.ChatHistory(
        writers: [],
        times: [],
        rows: [
          api.ChatRow.user(
            id: 'm:1',
            text: 'Plan the move',
            attachments: [],
            steered: false,
          ),
          api.ChatRow.tool(
            files: [],
            id: 'tool:plan',
            title: 'Plan',
            target: null,
            state: api.ToolState.succeeded,
            details: '',
            inGroup: false,
            scriptCall: false,
            script: null,
            plan: 'Copy the files first.',
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    );
    await pumpChat(tester, bridge);
    await tester.pumpAndSettle();
    // The card names the machine the chat runs on.
    const offline = ' is offline. Execute it once it is back.';
    const ready = 'Approve this plan to start implementation and verification.';
    expect(find.text(ready), findsOneWidget);

    bridge.machineUpdates.add(
      const api.MachineUpdate.reconnecting(reason: 'Link dropped'),
    );
    // With no frame scheduled, pump() delivers the stream event only after
    // its frame step; the second pump draws the card it changed.
    await tester.pump();
    await tester.pump();
    expect(find.textContaining(offline), findsOneWidget);
    expect(find.text(ready), findsNothing);
    await tester.tap(find.text('Execute plan'));
    await tester.pump();
    expect(bridge.queuedSends, isEmpty);

    // The machine's next push means it is back.
    bridge.machineUpdates.add(
      const api.MachineUpdate.dataChanged(
        machineId: 'machine-1',
        domain: api.PhoneChangeDomain.all,
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text(ready), findsOneWidget);
    await tester.tap(find.text('Execute plan'));
    await tester.pump();
    await tester.pump();
    expect(bridge.queuedSends, ['execute it']);
  });
}

