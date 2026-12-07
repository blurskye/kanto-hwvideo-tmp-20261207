import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/chat_controller.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_preferences.dart';

import 'support/fake_bridge.dart';

ChatController controllerFor(FakeBridge bridge, PendingSends pendingSends) =>
    ChatController(
      bridge: bridge,
      machineId: 'machine-1',
      chatId: 7,
      pendingSends: pendingSends,
    );

List<String> userTexts(ChatController controller) => [
  for (final id in controller.visibleIds.value)
    if (controller.rowNotifier(id)!.value case api.ChatRow_User(:final text))
      text,
];

const _viewHistory = api.ChatHistory(writers: [], times: [],
  rows: [
    api.ChatRow.toolGroup(
      id: 'g',
      summary: 'Read 1 file',
      failed: 0,
      count: 1,
      running: false,
    ),
    api.ChatRow.tool(
      id: 't',
      title: 'Read',
      state: api.ToolState.succeeded,
      details: 'hello',
      files: [],
      inGroup: true,
      scriptCall: false,
    ),
  ],
  nextBefore: null,
  activeRun: null,
);

class _RecoveringReads extends FakeBridge {
  int opens = 0;
  int drafts = 0;
  final cursors = <int>[];

  @override
  Future<api.ChatHistory> openChat(String machineId, int chatId) async {
    if (++opens == 1) throw StateError('private history detail');
    return const api.ChatHistory(writers: [], times: [],
      rows: [
        api.ChatRow.user(
          steered: false,
          id: 'latest',
          text: 'Latest',
          attachments: [],
        ),
      ],
      nextBefore: 7,
      activeRun: api.ActiveRun(runId: 'running', replayAfter: 4),
    );
  }

  @override
  Future<api.DraftState> loadDraft(String machineId, int chatId) async {
    if (++drafts == 1) throw StateError('private draft detail');
    return const api.DraftState(text: 'Saved draft', revision: 2);
  }

  @override
  Future<api.EarlierRows> earlierRows(
    String machineId,
    int chatId,
    int before,
  ) async {
    cursors.add(before);
    if (cursors.length == 1) throw StateError('private earlier detail');
    return const api.EarlierRows(writers: [], times: [],
      rows: [
        api.ChatRow.user(
          steered: false,
          id: 'earlier',
          text: 'Earlier',
          attachments: [],
        ),
      ],
      nextBefore: null,
    );
  }
}

class _BlockedFirstDraftSave extends FakeBridge {
  final started = Completer<void>();
  final finish = Completer<void>();

  @override
  Future<api.DraftState> saveDraft(
    String machineId,
    int chatId,
    int expectedRevision,
    String text,
  ) async {
    if (text == 'first') {
      started.complete();
      await finish.future;
    }
    return super.saveDraft(machineId, chatId, expectedRevision, text);
  }
}

class _LostSendReply extends FakeBridge {
  api.SendOutcome? _receipt;
  final attemptedRevisions = <int>[];

  @override
  Future<api.SendOutcome> sendMessage(
    String machineId,
    int chatId,
    String text,
    int draftRevision,
    List<String> attachmentIds,
    String speed, {
    String? botId,
    bool readOnly = false,
  }) async {
    if (readOnly && _receipt == null) throw api.ChatSendFailure.notObserved;
    attemptedRevisions.add(draftRevision);
    if (_receipt case final receipt?) return receipt;
    final sent = await super.sendMessage(
      machineId,
      chatId,
      text,
      draftRevision,
      attachmentIds,
      speed,
      botId: botId,
    );
    _receipt = api.SendOutcome(
      runId: sent.runId,
      userMessageId: sent.userMessageId,
      draftRevision: sent.draftRevision,
      draftConsumed: true,
      reconciled: true,
    );
    throw api.ChatSendFailure.unconfirmed;
  }
}

class _UnconfirmedSteer extends FakeBridge {
  @override
  Future<void> steerChat(
    String machineId,
    int chatId,
    String runId,
    String text,
    List<String> attachmentIds,
    String clientId,
  ) async {
    await super.steerChat(
      machineId,
      chatId,
      runId,
      text,
      attachmentIds,
      clientId,
    );
    if (steers.length == 1) throw StateError('Reply lost');
  }
}

class _GatedDraft extends FakeBridge {
  final draftStarted = Completer<void>();
  final draftRead = Completer<void>();

  @override
  Future<api.DraftState> loadDraft(String machineId, int chatId) async {
    if (!draftStarted.isCompleted) draftStarted.complete();
    await draftRead.future;
    return super.loadDraft(machineId, chatId);
  }
}

void main() {
  test('reopening restores edits made before the draft load', () async {
    final bridge = _GatedDraft()
      ..draftText = 'Saved remotely'
      ..draftRevision = 4;
    final pending = PendingSends();
    final first = controllerFor(bridge, pending);
    final opening = first.open();
    await bridge.draftStarted.future;
    first.draftChanged('Typed before leaving');
    first.dispose();

    final reopened = controllerFor(bridge, pending);
    addTearDown(reopened.dispose);
    expect(bridge.saves, isEmpty);
    final reopening = reopened.open();
    bridge.draftRead.complete();
    await opening;
    await reopening;

    expect(bridge.saves, [
      (text: 'Typed before leaving', expectedRevision: 4),
    ]);
    expect(bridge.draftText, 'Typed before leaving');
  });

  testWidgets(
    'opening and paging recover independently while the run stays visible',
    (tester) async {
      final bridge = _RecoveringReads();
      final controller = controllerFor(bridge, PendingSends());
      addTearDown(controller.dispose);
      final opening = controller.open();
      await tester.pump();
      expect(bridge.opens, 1);
      expect(bridge.drafts, 1);
      await tester.pump(const Duration(milliseconds: 500));
      expect((await opening)?.text, 'Saved draft');
      expect(userTexts(controller), ['Latest']);
      expect(bridge.watchAfter, [4]);

      final earlier = controller.loadEarlier();
      bridge.runs.add(
        const api.RunUpdate(
          runId: 'running',
          lastSequence: 5,
          rows: [],
          appends: [],
          status: api.RunStatus.reconnecting(
            reason: 'private reconnect detail',
          ),
        ),
      );
      await tester.pump();
      expect(userTexts(controller), ['Latest']);
      expect(controller.status.value.runId, 'running');
      expect(controller.status.value.running, isTrue);

      await tester.pump(const Duration(milliseconds: 500));
      await earlier;
      expect(bridge.cursors, [7, 7]);
      expect(userTexts(controller), ['Earlier', 'Latest']);
      expect(bridge.sends, isEmpty);
    },
  );

  testWidgets('an unsaved edit retries after a transient failure', (
    tester,
  ) async {
    final bridge = FakeBridge()..failSaves = 1;
    final controller = controllerFor(bridge, PendingSends());
    addTearDown(controller.dispose);
    await controller.open();
    controller.draftChanged('Keep this draft');
    await tester.pump(const Duration(milliseconds: 800));
    expect(bridge.draftText, isEmpty);
    await tester.pump(const Duration(milliseconds: 500));
    expect(bridge.draftText, 'Keep this draft');
    expect(bridge.saves.map((save) => save.text), [
      'Keep this draft',
      'Keep this draft',
    ]);
  });

  test('Full hides groups and opens every call', () async {
    final bridge = FakeBridge(history: _viewHistory);
    bridge.devicePreferencesValue = phonePreferences().copyWith(
      toolCalls: api.PhoneToolCallView.full,
    );
    final controller = controllerFor(bridge, PendingSends());
    await controller.open();
    expect(controller.visibleIds.value, ['t']);
    expect(controller.isDetailsShown('t'), isTrue);
    controller.dispose();
  });
  test('Minimal hides groups and opens only a tapped call', () async {
    final controller = controllerFor(
      FakeBridge(history: _viewHistory),
      PendingSends(),
    );
    await controller.open();
    expect(controller.visibleIds.value, ['t']);
    expect(controller.isDetailsShown('t'), isFalse);
    controller.toggleOverride('t');
    expect(controller.isDetailsShown('t'), isTrue);
    controller.dispose();
  });
  test('Compressed shows a group then its Minimal calls when opened', () async {
    final bridge = FakeBridge(history: _viewHistory);
    bridge.devicePreferencesValue = phonePreferences().copyWith(
      toolCalls: api.PhoneToolCallView.compressed,
    );
    final controller = controllerFor(bridge, PendingSends());
    await controller.open();
    expect(controller.visibleIds.value, ['g']);
    controller.toggleOverride('g');
    expect(controller.visibleIds.value, ['g', 't']);
    expect(controller.isDetailsShown('t'), isFalse);
    controller.dispose();
  });
  test(
    'changing the saved view clears hand-opened and hand-closed rows',
    () async {
      final controller = controllerFor(
        FakeBridge(history: _viewHistory),
        PendingSends(),
      );
      await controller.open();
      controller.toggleOverride('t');
      await controller.cycleToolView(); // Minimal -> Compressed
      controller.toggleOverride('g');
      expect(controller.isDetailsShown('t'), isFalse);
      await controller.cycleToolView(); // Compressed -> Full
      controller.toggleOverride('t');
      expect(controller.isDetailsShown('t'), isFalse);
      await controller.cycleToolView();
      await controller.cycleToolView();
      expect(controller.isGroupOpen('g'), isFalse);
      await controller.cycleToolView();
      expect(controller.isDetailsShown('t'), isTrue);
      controller.dispose();
    },
  );
  test(
    'Tools replaces a loaded script with its calls; Script hides the calls',
    () async {
      final bridge = FakeBridge(
        history: const api.ChatHistory(writers: [], times: [],
          rows: [
            api.ChatRow.tool(
              id: 'script',
              title: 'exec',
              state: api.ToolState.succeeded,
              details: '',
              files: [],
              inGroup: false,
              scriptCall: false,
              script: api.ToolScript(
                code: 'read()',
                output: '',
                calls: [],
                recorded: true,
              ),
            ),
            api.ChatRow.tool(
              id: 'call',
              title: 'Read',
              state: api.ToolState.succeeded,
              details: '',
              files: [],
              inGroup: false,
              scriptCall: true,
            ),
            api.ChatRow.tool(
              id: 'unloaded',
              title: 'exec',
              state: api.ToolState.succeeded,
              details: '',
              files: [],
              inGroup: false,
              scriptCall: false,
              script: api.ToolScript(
                code: 'read()',
                output: '',
                calls: [],
                recorded: false,
              ),
            ),
          ],
          nextBefore: null,
          activeRun: null,
        ),
      );
      final controller = controllerFor(bridge, PendingSends());
      await controller.open();
      expect(controller.visibleIds.value, ['call', 'unloaded']);
      await controller.preferences.update(
        (saved) => saved.copyWith(
          codemodeCalls: api.PhoneCodemodeCallView.script,
        ),
      );
      expect(controller.visibleIds.value, ['script', 'unloaded']);
      controller.dispose();
    },
  );

  test('a file-only send waits for the saved draft', () async {
    final bridge = FakeBridge()
      ..draftText = 'Saved draft'
      ..draftRevision = 3;
    final controller = controllerFor(bridge, PendingSends());
    addTearDown(controller.dispose);
    controller.addAttachment(
      await bridge.uploadAttachment('machine-1', 7, 'a.txt', 'text/plain', [1]),
    );

    final opening = controller.open();
    expect(await controller.send(''), isNull);
    expect(bridge.sends, isEmpty);
    final draft = await opening;
    expect(draft?.text, 'Saved draft');
    expect(controller.attachments.value.single.name, 'a.txt');
  });

  test('a delayed send consumes only its captured attachments', () async {
    final bridge = FakeBridge()..sendGate = Completer<void>();
    final controller = controllerFor(bridge, PendingSends());
    await controller.open();
    final a = await bridge.uploadAttachment(
      'machine-1',
      7,
      'a.txt',
      'text/plain',
      [1],
    );
    final b = await bridge.uploadAttachment(
      'machine-1',
      7,
      'b.txt',
      'text/plain',
      [2],
    );
    controller.addAttachment(a);
    final sent = controller.send('first');
    await Future<void>.delayed(Duration.zero);
    expect(bridge.sentAttachments.single, [a.id]);
    controller.addAttachment(b);
    bridge.sendGate!.complete();
    await sent;
    expect(controller.attachments.value.map((file) => file.id), [b.id]);
    final user =
        controller.rowNotifier(controller.visibleIds.value.last)!.value
            as api.ChatRow_User;
    expect(user.attachments, [a]);
    await controller.send('second');
    expect(bridge.sentAttachments.last, [b.id]);
    controller.dispose();
  });

  test(
    'reopened composers retain files, speed and a late upload under their owner',
    () async {
      final bridge = FakeBridge();
      final pending = PendingSends();
      final first = ChatController(
        bridge: bridge,
        machineId: 'a',
        chatId: 7,
        pendingSends: pending,
      );
      await first.open();
      final a = await bridge.uploadAttachment('a', 7, 'a.txt', 'text/plain', [
        1,
      ]);
      first.addAttachment(a);
      first.speed.value = 'fast';
      first.dispose();
      final other = ChatController(
        bridge: bridge,
        machineId: 'b',
        chatId: 7,
        pendingSends: pending,
      );
      await other.open();
      expect(other.attachments.value, isEmpty);
      expect(other.speed.value, 'default');
      // The upload callback still belongs to the old controller after navigation.
      final b = await bridge.uploadAttachment('a', 7, 'b.txt', 'text/plain', [
        2,
      ]);
      final reopened = ChatController(
        bridge: bridge,
        machineId: 'a',
        chatId: 7,
        pendingSends: pending,
      );
      await reopened.open();
      first.addAttachment(b);
      expect(reopened.attachments.value.map((file) => file.id), [a.id, b.id]);
      await reopened.send('hello');
      expect(bridge.sentAttachments.single, [a.id, b.id]);
      expect(bridge.sentSpeeds.single, 'fast');
      reopened.dispose();
      other.dispose();
    },
  );
  test(
    'a reopened chat resends an unconfirmed message with its original identity',
    () async {
      final pendingSends = PendingSends();
      final bridge = FakeBridge()..failSends = 1;

      final first = controllerFor(bridge, pendingSends);
      await first.open();
      expect(await first.send('hello'), isNull);
      expect(bridge.sends.single.draftRevision, 0);
      first.dispose();

      // While the chat was away the draft moved on: the text was saved at another revision.
      bridge.draftRevision = 4;
      bridge.draftText = 'hello';

      final second = controllerFor(bridge, pendingSends);
      await second.open();
      expect(await second.send('hello'), isNotNull);
      // The runtime is asked about the original submission, not the revision it now holds.
      expect(bridge.sends.last.draftRevision, 0);
      second.dispose();
    },
  );

  test(
    'a send the runtime already had reloads the chat instead of adding a row or watching from zero',
    () async {
      final bridge = FakeBridge()..sendReconciles = true;
      final controller = controllerFor(bridge, PendingSends());
      await controller.open();

      // The earlier attempt was accepted; the chat now shows that run.
      bridge.history = api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.user(
            steered: false,
            id: 'm:1',
            text: 'hello',
            attachments: [],
          ),
        ],
        nextBefore: null,
        activeRun: const api.ActiveRun(runId: 'run-1', replayAfter: 4),
      );
      await controller.send('hello');
      await Future<void>.delayed(Duration.zero);

      expect(userTexts(controller), ['hello']);
      expect(bridge.watchAfter, [4]);
      controller.dispose();
    },
  );

  testWidgets('a conflicting draft is kept until the user resolves it', (
    tester,
  ) async {
    final bridge = FakeBridge();
    final controller = controllerFor(bridge, PendingSends());
    addTearDown(controller.dispose);
    await controller.open();

    bridge.draftRevision = 5;
    bridge.draftText = 'draft from another client';
    controller.draftChanged('draft one');
    await tester.pump(const Duration(milliseconds: 800));
    await tester.pump(const Duration(milliseconds: 500));

    expect(bridge.draftText, 'draft from another client');
    expect(bridge.saves.map((save) => save.expectedRevision), [0]);
    final other = controller.draftConflict.value!;
    expect(other.text, 'draft from another client');
    expect(controller.resolveDraftConflict(other, keepMine: true), isTrue);
    await tester.pump();

    expect(bridge.draftText, 'draft one');
    expect(bridge.draftRevision, 6);
    expect(bridge.saves.map((save) => save.expectedRevision), [0, 5]);
  });

  test('a consumed draft waits for its lost send reply after reopening', () async {
    final bridge = _LostSendReply();
    final pending = PendingSends();
    final first = controllerFor(bridge, pending);
    await first.open();
    first.draftChanged('Already sent');
    expect(await first.send('Already sent'), isNull);
    first.dispose();

    final reopened = controllerFor(bridge, pending);
    addTearDown(reopened.dispose);
    expect((await reopened.open())?.text, 'Already sent');
    expect((await reopened.send('Already sent'))?.draftConsumed, isTrue);
    expect(reopened.draftConflict.value, isNull);
    expect(bridge.draftText, isEmpty);
    expect(bridge.attemptedRevisions, [0, 0]);
    expect(bridge.sends, hasLength(1));
  });

  test('leaving during an unconfirmed send keeps the unsaved draft', () async {
    final bridge = FakeBridge()
      ..sendGate = Completer<void>()
      ..failSends = 1
      ..failSaves = 1;
    final pending = PendingSends();
    final controller = controllerFor(bridge, pending);
    await controller.open();
    controller.draftChanged('unsaved');
    final sent = controller.send('unsaved');
    await Future<void>.delayed(Duration.zero);
    expect(bridge.sends.single.text, 'unsaved');
    controller.dispose();
    bridge.sendGate!.complete();
    expect(await sent, isNull);
    await Future<void>.delayed(Duration.zero);

    final reopened = controllerFor(bridge, pending);
    addTearDown(reopened.dispose);
    expect((await reopened.open())?.text, 'unsaved');
    await Future<void>.delayed(Duration.zero);
    expect(bridge.draftText, 'unsaved');
  });

  test(
    'a successful run drains one message, a failed run pauses the rest',
    () async {
      final bridge = FakeBridge();
      final controller = controllerFor(bridge, PendingSends());
      await controller.open();
      await controller.send('First');
      expect(controller.enqueue('Second'), isTrue);
      expect(controller.enqueue('Third'), isTrue);
      void finish(api.RunOutcome outcome) => bridge.runs.add(
        api.RunUpdate(
          runId: controller.status.value.runId!,
          lastSequence: 1,
          status: api.RunStatus.ended(outcome: outcome),
          rows: [],
          appends: [],
          order: null,
        ),
      );
      expect(bridge.queuedSends, isEmpty);
      finish(api.RunOutcome.completed);
      await Future<void>.delayed(Duration.zero);
      expect(bridge.queuedSends, ['Second']);
      finish(api.RunOutcome.failed);
      await Future<void>.delayed(Duration.zero);
      expect(controller.queue.value.paused, isTrue);
      controller.resumeQueue();
      await Future<void>.delayed(Duration.zero);
      expect(bridge.queuedSends, ['Second', 'Third']);
      controller.dispose();
    },
  );

  test(
    'Send now steers the displayed run and retries an unconfirmed send there',
    () async {
      final bridge = FakeBridge();
      final controller = controllerFor(bridge, PendingSends());
      await controller.open();
      await controller.send('First');
      expect(controller.enqueue('While working'), isTrue);
      await controller.sendQueued(
        controller.queue.value.messages.single,
        sendNow: true,
      );
      expect(bridge.queuedSends, isEmpty);
      expect(
        controller.rowNotifier(controller.visibleIds.value.last)!.value,
        isA<api.ChatRow_User>().having((row) => row.steered, 'steered', true),
      );
      bridge.steerReplies = false;
      controller.enqueue('Next run');
      await controller.sendQueued(
        controller.queue.value.messages.single,
        sendNow: true,
      );
      expect(bridge.steers, ['While working', 'Next run']);
      expect(bridge.queuedSends, isEmpty);
      expect(controller.queue.value.messages.single.text, 'Next run');
      expect(controller.queue.value.paused, isTrue);
      final attempt = bridge.steerTargets.last;
      controller.status.value = controller.status.value.copyWith(runId: 'run-b');
      bridge.steerReplies = true;
      await controller.sendQueued(
        controller.queue.value.messages.single,
        sendNow: true,
      );
      expect(bridge.steers, ['While working', 'Next run', 'Next run']);
      expect(bridge.steerTargets.last, attempt);
      expect(bridge.steerTargets.last.runId, 'run-sent');
      expect(bridge.queuedSends, isEmpty);
      expect(controller.queue.value.messages, isEmpty);
      controller.dispose();
    },
  );

  test('an uncertain steer is retried as a steer after the run ends', () async {
    final bridge = _UnconfirmedSteer();
    final controller = controllerFor(bridge, PendingSends());
    addTearDown(controller.dispose);
    await controller.open();
    await controller.send('First');
    expect(controller.enqueue('Next'), isTrue);
    final item = controller.queue.value.messages.single;
    await controller.sendQueued(item, sendNow: true);
    expect(controller.queue.value.paused, isTrue);

    bridge.runs.add(
      api.RunUpdate(
        runId: controller.status.value.runId!,
        lastSequence: 1,
        status: const api.RunStatus.ended(outcome: api.RunOutcome.completed),
        rows: [],
        appends: [],
      ),
    );
    await Future<void>.delayed(Duration.zero);
    await controller.sendQueued(item, sendNow: true);

    expect(bridge.steers, ['Next', 'Next']);
    expect(bridge.queuedSends, isEmpty);
    expect(controller.queue.value.messages, isEmpty);
  });

  test('closing a reopening chat saves after the preceding close', () async {
    final bridge = _BlockedFirstDraftSave()..draftRevision = 5;
    final pending = PendingSends();
    final first = controllerFor(bridge, pending);
    await first.open();
    first.draftChanged('first');
    first.dispose();
    await bridge.started.future;

    final second = controllerFor(bridge, pending);
    final reopening = second.open();
    second.draftChanged('second');
    second.dispose();

    final third = controllerFor(bridge, pending);
    addTearDown(third.dispose);
    final reopened = third.open();
    bridge.finish.complete();
    expect(await reopening, isNull);

    expect((await reopened)?.text, 'second');
    expect(bridge.saves.map((save) => save.expectedRevision), [5, 6]);
    expect(third.draftConflict.value, isNull);
  });

  test('leaving the chat saves the newest text', () async {
    final bridge = FakeBridge();
    final controller = controllerFor(bridge, PendingSends());
    await controller.open();

    controller.draftChanged('draft two');
    controller.dispose();
    await Future<void>.delayed(const Duration(milliseconds: 50));

    expect(bridge.draftText, 'draft two');
  });

  testWidgets('a background command is read again only while it runs', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..backgroundJobReads.addAll([
        [
          const api.PhoneBackgroundJob(
            id: 'job-1',
            state: api.PhoneJobState.running,
          ),
        ],
        [
          const api.PhoneBackgroundJob(
            id: 'job-1',
            state: api.PhoneJobState.done,
          ),
        ],
      ]);
    final controller = controllerFor(bridge, PendingSends());
    controller.watchJob('job-1');
    controller.watchJob('job-1');
    await tester.pump();
    expect(controller.jobStates.value, {'job-1': api.PhoneJobState.running});
    expect(bridge.backgroundJobCalls, 1);

    await tester.pump(const Duration(seconds: 3));
    expect(controller.jobStates.value, {'job-1': api.PhoneJobState.done});
    await tester.pump(const Duration(seconds: 6));
    expect(bridge.backgroundJobCalls, 2);
    controller.dispose();
  });
}
