import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:kanto/src/chat/attached_files.dart';
import 'package:kanto/src/chat/chat_controller.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/chat/diff_view.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/chat/question_card.dart';
import 'package:kanto/src/composer/choice_page.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_preferences.dart';
import 'package:kanto/src/sidebar/chat_options.dart';
import 'package:kanto/src/theme.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';

Future<void> phone(
  WidgetTester tester,
  Widget child, {
  bool padded = true,
  bool reduceMotion = false,
}) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: kantoTheme(Brightness.dark),
      builder: reduceMotion
          ? (context, child) => MediaQuery(
              data: MediaQuery.of(context).copyWith(disableAnimations: true),
              child: child!,
            )
          : null,
      home: padded
          ? Scaffold(
              body: SafeArea(
                child: Padding(padding: const EdgeInsets.all(14), child: child),
              ),
            )
          : child,
    ),
  );
  await tester.pumpAndSettle();
}

List<api.ProjectGroup> _chatGroups(int lastMessageId) => [
  api.ProjectGroup(
    projectId: 2,
    title: 'Project',
    chats: [
      api.ChatSummary(
        unread: 0,
        id: 3,
        title: 'Old title',
        botIds: [],
        lastMessageId: lastMessageId,
      ),
    ],
  ),
];

class _RefusesChatDeletion extends FakeBridge {
  _RefusesChatDeletion({super.groups});

  @override
  Future<bool> editChat(
    String machineId,
    int chatId,
    String expectedTitle,
    int? projectId,
    String? title,
    int lastMessageId,
  ) async {
    await super.editChat(
      machineId, chatId, expectedTitle, projectId, title, lastMessageId,
    );
    return false;
  }
}

class _ActionBridge extends FakeBridge {
  _ActionBridge({super.history, super.groups});

  bool refuseAnswer = true;
  bool refuseStop = true;
  bool refuseChatAction = true;
  final forks = <(String, int, int)>[];

  @override
  Future<api.ChatSummary> forkChat(
    String machineId,
    int chatId,
    int messageId,
  ) async {
    forks.add((machineId, chatId, messageId));
    if (refuseChatAction) throw StateError('private chat detail');
    return super.forkChat(machineId, chatId, messageId);
  }

  @override
  Future<bool> editChat(
    String machineId,
    int chatId,
    String expectedTitle,
    int? projectId,
    String? title,
    int lastMessageId,
  ) async {
    expect(
      (machineId, chatId, expectedTitle, projectId),
      ('m', 3, 'Old title', 2),
    );
    final saved = await super.editChat(
      machineId,
      chatId,
      expectedTitle,
      projectId,
      title,
      lastMessageId,
    );
    if (refuseChatAction) throw StateError('private chat detail');
    return saved;
  }

  @override
  Future<void> moveChat(
    String machineId,
    int chatId,
    int? projectId,
    int? expectedProjectId,
  ) async {
    await super.moveChat(machineId, chatId, projectId, expectedProjectId);
    if (refuseChatAction) throw StateError('private chat detail');
  }

  @override
  Future<void> answerQuestion(
    String machineId,
    int chatId,
    String questionId,
    List<List<int>> selected,
    List<String> other,
  ) async {
    await super.answerQuestion(machineId, chatId, questionId, selected, other);
    if (refuseAnswer) throw StateError('private answer detail');
  }

  @override
  Future<void> stopRun(String machineId, String runId) async {
    await super.stopRun(machineId, runId);
    if (refuseStop) throw StateError('private stop detail');
  }
}

Future<void> _chatPhone(WidgetTester tester, FakeBridge bridge) async {
  await phone(
    tester,
    ChatScreen(
      bridge: bridge,
      machineId: 'm',
      chatId: 1,
      title: 'Research',
      pendingSends: PendingSends(),
    ),
  );
}

void main() {
  setUpAll(loadPhoneFonts);

  testWidgets('structured diff folds context without losing line numbers', (
    tester,
  ) async {
    await phone(
      tester,
      DiffView(
        file: api.DiffFile(
          path: 'pipeline.py',
          after: [
            for (var i = 1; i <= 10; i++) 'unchanged $i',
            'return None',
            '',
          ].join('\n'),
          lines: [
            for (var i = 1; i <= 10; i++)
              api.DiffLine(
                oldLine: i,
                newLine: i,
                kind: 'context',
                text: 'unchanged $i',
              ),
            const api.DiffLine(
              oldLine: 11,
              newLine: null,
              kind: 'remove',
              text: 'return 0',
            ),
            const api.DiffLine(
              oldLine: null,
              newLine: 11,
              kind: 'add',
              text: 'return None',
            ),
          ],
        ),
      ),
    );
    expect(find.text('··· 8 unchanged lines · Show'), findsOneWidget);
    expect(find.text('  unchanged 1'), findsNothing);
    await expectLater(
      find.byType(Scaffold),
      matchesGoldenFile('goldens/structured_diff_dark.png'),
    );
    expect(find.text('− return 0'), findsOneWidget);
    expect(find.text('+ return None'), findsOneWidget);
    await tester.tap(find.text('··· 8 unchanged lines · Show'));
    await tester.pumpAndSettle();
    expect(find.text('  unchanged 1'), findsOneWidget);
    expect(find.text('11'), findsNWidgets(2));
  });

  testWidgets('provider strip and search preserve exact model selection', (
    tester,
  ) async {
    String? picked;
    await phone(
      tester,
      ChoicePage<String>(
        title: 'Model',
        failureText: "Couldn't change the model.",
        searchable: true,
        selected: 'gpt',
        onBack: () {},
        onPick: (value) async => picked = value,
        items: const [
          ChoiceItem(
            value: 'gpt',
            label: 'GPT',
            provider: 'openai',
            detail: 'OpenAI',
          ),
          ChoiceItem(
            value: 'claude',
            label: 'Claude',
            provider: 'claude',
            detail: 'Anthropic',
            logoSvg:
                '<svg viewBox="0 0 24 24"><path fill="currentColor" d="M0 0h24v24H0z"/></svg>',
          ),
        ],
      ),
    );
    expect(find.byType(SvgPicture), findsOneWidget);
    expect(find.text('A'), findsNothing);
    await tester.tap(find.byTooltip('claude'));
    await tester.pumpAndSettle();
    expect(find.text('GPT'), findsNothing);
    expect(find.text('Claude'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'Anthropic');
    await tester.pumpAndSettle();
    await tester.tap(find.text('Claude'));
    await tester.pumpAndSettle();
    expect(picked, 'claude');
  });

  testWidgets(
    'send failure keeps the message and retries with its original identity',
    (tester) async {
      final bridge = FakeBridge()..failSends = 1;
      await _chatPhone(tester, bridge);
      final field = find.byKey(const ValueKey('composer-field'));
      final send = find.byKey(const ValueKey('send-button'));
      await tester.enterText(field, 'Keep this draft');
      await tester.pump();
      await tester.tap(send);
      await tester.pumpAndSettle();

      const message = "Couldn't send.";
      expect(find.text(message), findsOneWidget);
      expect(find.textContaining('the runtime did not confirm'), findsNothing);
      expect(
        tester.widget<TextField>(field).controller!.text,
        'Keep this draft',
      );
      await dismissBanner(tester);
      await tester.tap(send);
      await tester.pumpAndSettle();
      expect(find.text(message), findsNothing);
      expect(bridge.sends, [bridge.sends.first, bridge.sends.first]);
      expect(tester.widget<TextField>(field).controller!.text, isEmpty);
    },
  );

  testWidgets('stop failure leaves the stop action available to retry', (
    tester,
  ) async {
    final bridge = _ActionBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [],
        nextBefore: null,
        activeRun: api.ActiveRun(runId: 'running', replayAfter: 0),
      ),
    );
    await _chatPhone(tester, bridge);
    final stop = find.byKey(const ValueKey('stop-button'));
    await tester.tap(stop);
    await tester.pumpAndSettle();

    const message = "Couldn't stop it.";
    expect(find.text(message), findsOneWidget);
    expect(find.textContaining('private stop detail'), findsNothing);
    bridge.refuseStop = false;
    await dismissBanner(tester);
    await tester.tap(stop);
    await tester.pump();
    expect(find.text(message), findsNothing);
    expect(bridge.stoppedRuns, ['running', 'running']);
  });

  testWidgets(
    'Other keeps the typed answer on retry; Dismiss leaves the run going',
    (tester) async {
      const question = api.ChatRow_Question(
        id: 'q:sample',
        questionId: 'sample',
        runId: 'run-1',
        status: api.PhoneQuestionStatus.pending,
        answers: [],
        prompts: [
          api.QuestionPrompt(
            text: 'Which sample should the regression check use?',
            kind: api.PromptKind.choice,
            options: ['The 2025 holdout', 'A fresh 2026 split'],
            optionDescriptions: ['', ''],
            answerLimit: 16384,
            multiSelect: false,
            allowOther: true,
          ),
        ],
      );
      final bridge =
          _ActionBridge(
              history: api.ChatHistory(writers: [], times: [],
                rows: [
                  const api.ChatRow.assistant(
                    id: 'm:1',
                    finalAnswer: false,
                    text: 'I can check the change against another sample.',
                    streaming: false,
                  ),
                  question.copyWith(
                    id: 'q:old-1',
                    status: api.PhoneQuestionStatus.answered,
                    answers: ['The 2025 holdout'],
                  ),
                  question.copyWith(
                    id: 'q:old-2',
                    status: api.PhoneQuestionStatus.dismissed,
                  ),
                  question.copyWith(
                    id: 'q:old-3',
                    status: api.PhoneQuestionStatus.stopped,
                  ),
                  question,
                ],
                nextBefore: null,
                activeRun: const api.ActiveRun(runId: 'run-1', replayAfter: 0),
              ),
            )
            ..runtime = const api.ChatRuntime(
              agentId: 'vega',
              providerId: '',
              modelId: '',
              effort: '',
              access: api.AccessChoice.workspaceWrite,
            )
            ..agentsValue = [
              const api.AgentRow(
                id: 'vega',
                name: 'Vega',
                role: '',
                description: '',
                modelLine: '',
                icon: '',
              ),
            ];
      await phone(
        tester,
        ChatScreen(
          bridge: bridge,
          machineId: 'm',
          chatId: 1,
          title: 'Review the research pipeline',
          pendingSends: PendingSends(),
        ),
        padded: false,
        reduceMotion: true,
      );
      final screen = find.byType(ChatScreen);
      await expectLater(screen, matchesGoldenFile('goldens/question_dark.png'));
      await tester.tap(find.text('Something else'));
      await tester.pumpAndSettle();
      await expectLater(
        screen,
        matchesGoldenFile('goldens/question_other_dark.png'),
      );

      expect(find.text('Type your own answer'), findsOneWidget);
      await tester.enterText(
        find.byKey(const ValueKey('composer-field')),
        'The validation split',
      );
      await tester.pump();
      await tester.tap(find.bySemanticsLabel('Answer the question'));
      await tester.pumpAndSettle();
      const message = "Couldn't send your answer.";
      expect(find.text(message), findsOneWidget);
      expect(find.textContaining('private answer detail'), findsNothing);

      bridge.refuseAnswer = false;
      await tester.tap(find.bySemanticsLabel('Answer the question'));
      await tester.pumpAndSettle();
      expect(bridge.answers.map((answer) => answer.other), [
        ['The validation split'],
        ['The validation split'],
      ]);
      // A sent answer leaves the composer empty.
      expect(find.text('The validation split'), findsNothing);

      final next = question.copyWith(id: 'q:next', questionId: 'next');
      bridge.runs.add(
        api.RunUpdate(
          runId: 'run-1',
          lastSequence: 1,
          order: [next.id],
          rows: [
            question.copyWith(
              status: api.PhoneQuestionStatus.answered,
              answers: ['The validation split'],
            ),
            next,
          ],
          appends: [],
          status: const api.RunStatus.running(),
        ),
      );
      await tester.pumpAndSettle();
      await expectLater(
        screen,
        matchesGoldenFile('goldens/question_rows_dark.png'),
      );
      await tester.tap(find.byTooltip('Dismiss'));
      await tester.pumpAndSettle();
      expect(bridge.dismissedQuestions, [('m', 'run-1', 'next')]);
      expect(
        find.textContaining('Dismissed', findRichText: true),
        findsNWidgets(2),
      );
      expect(find.byKey(const ValueKey('stop-button')), findsOneWidget);
    },
  );

  testWidgets('waiting question spins unless motion is reduced', (
    tester,
  ) async {
    Future<void> show(bool reduced) => tester.pumpWidget(
      MaterialApp(
        home: MediaQuery(
          data: MediaQueryData(disableAnimations: reduced),
          child: const QuestionRow(
            question: api.ChatRow_Question(
              id: 'q',
              questionId: 'q',
              runId: 'run',
              prompts: [],
              status: api.PhoneQuestionStatus.pending,
              answers: [],
            ),
          ),
        ),
      ),
    );
    double turn() => tester
        .widget<RotationTransition>(find.byType(RotationTransition))
        .turns
        .value;
    await show(false);
    final first = turn();
    await tester.pump(const Duration(milliseconds: 300));
    expect(turn(), isNot(first));
    await show(true);
    final still = turn();
    await tester.pump(const Duration(milliseconds: 300));
    expect(turn(), still);
  });

  testWidgets(
    'queued messages can be edited, sent while working, and resumed after Stop',
    (tester) async {
      final bridge =
          FakeBridge(
              history: const api.ChatHistory(writers: [], times: [],
                rows: [
                  api.ChatRow.assistant(
                    id: 'a',
                    finalAnswer: false,
                    text: 'I can check the change against another sample.',
                    streaming: false,
                  ),
                ],
                nextBefore: null,
                activeRun: api.ActiveRun(runId: 'running', replayAfter: 0),
              ),
            )
            ..runtime = const api.ChatRuntime(
              agentId: 'vega',
              providerId: '',
              modelId: '',
              effort: '',
              access: api.AccessChoice.workspaceWrite,
            );
      await phone(
        tester,
        ChatScreen(
          bridge: bridge,
          machineId: 'm',
          chatId: 1,
          title: 'Review the research pipeline',
          pendingSends: PendingSends(),
        ),
        padded: false,
      );
      final field = find.byKey(const ValueKey('composer-field'));
      final send = find.byKey(const ValueKey('send-button'));
      final stop = find.byKey(const ValueKey('stop-button'));
      await tester.enterText(field, 'Then update the README');
      await tester.pumpAndSettle();
      await tester.tap(send);
      await tester.pumpAndSettle();
      expect(bridge.sends, isEmpty);
      expect(find.text('Then update the README'), findsOneWidget);
      expect(send, findsNothing);
      await tester.enterText(field, 'Also keep the old names');
      FocusManager.instance.primaryFocus?.unfocus();
      await tester.pumpAndSettle();
      expect(stop, findsOneWidget);
      expect(send, findsOneWidget);
      final chat = find.byType(ChatScreen);
      await expectLater(
        chat,
        matchesGoldenFile('goldens/queue_draft_stop_dark.png'),
      );

      await tester.tap(find.text('Then update the README'));
      await tester.pumpAndSettle();
      final edit = find.widgetWithText(TextField, 'Then update the README');
      await tester.enterText(edit, 'Then update the README and notes');
      await tester.pumpAndSettle();
      await expectLater(
        chat,
        matchesGoldenFile('goldens/queue_inline_edit_dark.png'),
      );
      await tester.tap(field);
      await tester.pumpAndSettle();
      await tester.tap(find.bySemanticsLabel('Send now'));
      await tester.pumpAndSettle();
      expect(bridge.steers, ['Then update the README and notes']);
      expect(find.text('Sent while it worked'), findsOneWidget);
      await expectLater(
        chat,
        matchesGoldenFile('goldens/queue_sent_while_working_dark.png'),
      );

      await tester.tap(send);
      await tester.pumpAndSettle();
      await tester.tap(stop);
      bridge.history = api.ChatHistory(writers: [], times: [],
        rows: [
          ...bridge.history!.rows,
          const api.ChatRow.user(
            id: 'm:2',
            text: 'Then update the README and notes',
            attachments: [],
            steered: true,
          ),
        ],
      );
      bridge.runs.add(
        const api.RunUpdate(
          runId: 'running',
          lastSequence: 1,
          status: api.RunStatus.ended(outcome: api.RunOutcome.cancelled),
          rows: [],
          appends: [],
          order: null,
        ),
      );
      await tester.pumpAndSettle();
      FocusManager.instance.primaryFocus?.unfocus();
      await tester.pumpAndSettle();
      expect(find.text('1 paused'), findsOneWidget);
      expect(find.text('Then update the README and notes'), findsOneWidget);
      expect(find.text('Sent while it worked'), findsOneWidget);
      await expectLater(
        chat,
        matchesGoldenFile('goldens/queue_paused_dark.png'),
      );
      await tester.tap(find.text('Resume'));
      await tester.pumpAndSettle();
      expect(bridge.queuedSends, ['Also keep the old names']);
      await tester.pumpWidget(const SizedBox());
    },
  );

  testWidgets('attachments retain metadata and remove the selected upload', (
    tester,
  ) async {
    String? removed;
    await phone(
      tester,
      AttachedFiles(
        files: [
          api.AttachmentInfo(
            id: 'a',
            name: 'notes.txt',
            contentType: 'text/plain',
            size: BigInt.from(2048),
            sizeLabel: '2 KB',
          ),
        ],
        onRemove: (id) => removed = id,
      ),
    );
    await expectLater(
      find.byType(Scaffold),
      matchesGoldenFile('goldens/attachments_dark.png'),
    );
    expect(find.text('2 KB'), findsOneWidget);
    await tester.tap(find.byTooltip('Remove notes.txt'));
    expect(removed, 'a');
  });

  testWidgets('chat sends let the machine select the current bot', (
    tester,
  ) async {
    final bridge = FakeBridge();
    final controller = ChatController(
      bridge: bridge,
      machineId: 'm',
      chatId: 1,
      pendingSends: PendingSends(),
    );
    addTearDown(controller.dispose);
    await controller.open();
    await controller.send('Investigate the sources');
    expect(bridge.sentBotIds, [null]);
  });

  testWidgets('both confirmation choices keep the chat when deletion is refused', (
    tester,
  ) async {
    final bridge = _RefusesChatDeletion(groups: _chatGroups(18));
    final preferences = PhonePreferences(bridge);
    await preferences.load();
    addTearDown(preferences.dispose);
    final outcomes = <String?>[];
    await phone(
      tester,
      PhonePreferencesScope(
        preferences: preferences,
        child: Builder(
          builder: (context) => TextButton(
            onPressed: () async {
              outcomes.add(
                await applyChatChoice(
                  context,
                  choice: const DeleteChat(),
                  bridge: bridge,
                  machineId: 'm',
                  chat: const api.ChatSummary(
                    unread: 0,
                    id: 3,
                    title: 'Old title',
                    botIds: [],
                    lastMessageId: 17,
                  ),
                  projectId: 2,
                ),
              );
            },
            child: const Text('Remove chat'),
          ),
        ),
      ),
    );

    await tester.tap(find.text('Remove chat'));
    await tester.pumpAndSettle();
    expect(bridge.chatEdits, isEmpty);
    bridge.groups[0] = _chatGroups(19).single;
    await tester.tap(find.widgetWithText(TextButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(bridge.chatEdits.single.lastMessageId, 18);
    expect(outcomes, isEmpty);
    expect(find.widgetWithText(TextButton, 'Delete'), findsNothing);
    await tester.tap(find.widgetWithText(TextButton, 'Reload'));
    await tester.pumpAndSettle();
    expect(bridge.chatEdits, hasLength(1));
    await tester.tap(find.widgetWithText(TextButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(bridge.chatEdits.last.lastMessageId, 19);
    expect(outcomes, isEmpty);
    await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
    await tester.pumpAndSettle();
    expect(outcomes, [null]);

    await preferences.update((saved) => saved.copyWith(confirmDelete: false));
    await tester.tap(find.text('Remove chat'));
    await tester.pumpAndSettle();
    expect(find.byType(AlertDialog), findsNothing);
    expect(outcomes, [null, null]);
    expect(
      bridge.chatEdits,
      [
        (id: 3, title: null, lastMessageId: 18),
        (id: 3, title: null, lastMessageId: 19),
        (id: 3, title: null, lastMessageId: 19),
      ],
    );
    expect(
      find.text('The chat changed or is busy. Choose Delete again.'),
      findsOneWidget,
    );
    await tester.pump(const Duration(seconds: 4));
    await tester.pumpAndSettle();
  });

  testWidgets('a rejected fork shows one safe toast and leaves the chat open', (
    tester,
  ) async {
    final bridge = _ActionBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.assistant(
            id: 'm:17',
            finalAnswer: true,
            text: 'Review the research pipeline.',
            streaming: false,
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    );
    api.ChatSummary? fork;
    await phone(
      tester,
      ChatScreen(
        bridge: bridge,
        machineId: 'm',
        chatId: 1,
        title: 'Review the research pipeline',
        pendingSends: PendingSends(),
        onFork: (chat) => fork = chat,
      ),
    );
    const message = "Couldn't fork the chat.";
    await tester.tap(find.bySemanticsLabel('Fork chat'));
    await tester.pumpAndSettle();
    expect(bridge.forks, [('m', 1, 17)]);
    expect(fork, isNull);
    expect(find.text(message), findsOneWidget);
    expect(find.textContaining('private chat detail'), findsNothing);
    if (const bool.fromEnvironment('captureFeedback')) {
      await expectLater(
        find.byType(Overlay).first,
        matchesGoldenFile('goldens/fork_feedback.png'),
      );
    }
    bridge.refuseChatAction = false;
    await dismissBanner(tester);
    await tester.tap(find.bySemanticsLabel('Fork chat'));
    await tester.pumpAndSettle();
    expect(find.text(message), findsNothing);
    expect(fork?.title, 'Fork');
  });

  testWidgets('rename keeps the typed title after a rejected save', (
    tester,
  ) async {
    final bridge = _ActionBridge();
    String? title;
    await phone(
      tester,
      Builder(
        builder: (context) => TextButton(
          onPressed: () async {
            const chat = api.ChatSummary(
              id: 3,
              title: 'Old title',
              botIds: [],
              unread: 0,
            );
            final choice = await showChatSheet(
              context,
              chat: chat,
              projects: const [],
              projectId: 2,
            );
            if (choice == null || !context.mounted) return;
            title = await applyChatChoice(
              context,
              choice: choice,
              bridge: bridge,
              machineId: 'm',
              chat: chat,
              projectId: 2,
            );
          },
          child: const Text('Options'),
        ),
      ),
    );
    await tester.tap(find.text('Options'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Rename'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'New title');
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    const message = "Couldn't rename the chat.";
    expect(find.text(message), findsOneWidget);
    expect(find.textContaining('private chat detail'), findsNothing);
    expect(find.text('New title'), findsOneWidget);
    expect(title, isNull);
    bridge.refuseChatAction = false;
    await dismissBanner(tester);
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(bridge.chatEdits.map((edit) => edit.title), [
      'New title',
      'New title',
    ]);
    expect(title, 'New title');
    expect(find.text(message), findsNothing);
  });

  for (final (choice, action) in [
    (const MoveChat(8), 'move'),
    (const DeleteChat(), 'delete'),
  ]) {
    testWidgets('rejected $action leaves the chat alone and shows one toast', (
      tester,
    ) async {
      final bridge = _ActionBridge(groups: _chatGroups(17));
      String? result;
      await phone(
        tester,
        Builder(
          builder: (context) => TextButton(
            onPressed: () async => result = await applyChatChoice(
              context,
              choice: choice,
              bridge: bridge,
              machineId: 'm',
              chat: const api.ChatSummary(
                unread: 0,
                id: 3,
                title: 'Old title',
                botIds: [],
                lastMessageId: 17,
              ),
              projectId: 2,
            ),
            child: const Text('Old title'),
          ),
        ),
      );
      await tester.tap(find.text('Old title'));
      await tester.pumpAndSettle();
      if (choice is DeleteChat) {
        expect(bridge.chatEdits, isEmpty);
        await tester.tap(find.text('Delete'));
        await tester.pumpAndSettle();
        expect(bridge.chatEdits.single.lastMessageId, 17);
        expect(find.text('Delete Old title?'), findsOneWidget);
      } else {
        expect(bridge.chatMoves.single.projectId, 8);
        expect(bridge.chatMoves.single.expectedProjectId, 2);
      }
      expect(result, isNull);
      expect(find.text('Old title'), findsOneWidget);
      expect(
        find.text("Couldn't $action the chat."),
        findsOneWidget,
      );
      expect(find.textContaining('private chat detail'), findsNothing);
      await tester.pump(const Duration(seconds: 5));
    });
  }
}
