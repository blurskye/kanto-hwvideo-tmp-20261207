import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/answer_quote.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/composer/composer_sheet.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/settings_screen.dart';
import 'package:kanto/src/theme.dart';
import 'package:kanto/src/workspace/workspace_panel.dart';

import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';

// The phone surface the web's phone shots use: 390x844 at DPR 1.
const _phone = Size(390, 844);

Future<void> _surface(
  WidgetTester tester,
  Brightness brightness,
  Widget home,
) async {
  tester.view.physicalSize = _phone;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  final theme = kantoTheme(brightness);
  await tester.pumpWidget(
    MaterialApp(debugShowCheckedModeBanner: false, theme: theme, home: home),
  );
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 400));
}

/// A chat screen stand-in with the sheet's button; the sheet opens over it.
Widget _host(FakeBridge bridge) => Scaffold(
  body: Builder(
    builder: (context) => Center(
      child: TextButton(
        onPressed: () => showComposerSheet(
          context,
          bridge: bridge,
          machineId: 'm1',
          chatId: 3,
          onAttached: (_) {},
          speed: 'default',
          onSpeed: (_) {},
        ),
        child: const Text('open sheet'),
      ),
    ),
  ),
);

/// The runtime the web's sheet shows: Sisyphus, a model with efforts, the
/// project-only access, and the default project.
FakeBridge _bridge() {
  final bridge = FakeBridge();
  bridge.agentChoices = const [
    api.AgentChoice(
      id: 'sisyphus',
      name: 'Sisyphus',
      isMainAgent: true,
      isSubagent: false,
      defaultEffort: 'low',
      defaultEffortLabel: 'Low',
    ),
    api.AgentChoice(
      id: 'explore',
      name: 'Explore',
      isMainAgent: true,
      isSubagent: false,
      defaultEffort: 'default',
      defaultEffortLabel: 'Default',
    ),
  ];
  bridge.modelChoices = const [
    api.ProviderModels(
      providerId: 'opencode-zen',
      accountId: 'a1',
      accountLabel: 'opencode-zen',
      ready: true,
      catalogRevision: 9,
      models: [
        api.ModelChoice(
          protocol: api.PhoneModelProtocol.openAiResponses,
          supportsForcedToolChoice: false,
          speedVariants: [],
          id: 'kimi-k2',
          label: 'Kimi K2',
          efforts: [
            api.EffortOption(key: 'low', label: 'Low'),
            api.EffortOption(key: 'high', label: 'High'),
          ],
          notice: null,
        ),
        api.ModelChoice(
          protocol: api.PhoneModelProtocol.openAiResponses,
          supportsForcedToolChoice: false,
          speedVariants: [],
          id: 'glm-4',
          label: 'GLM 4',
          efforts: [],
          notice: null,
        ),
      ],
    ),
  ];
  bridge.projectChoices = const [
    api.ProjectChoice(value: 'workspace', label: 'workspace'),
  ];
  bridge.runtime = const api.ChatRuntime(
    agentId: 'sisyphus',
    providerId: 'opencode-zen',
    modelId: 'kimi-k2',
    modelSelection: api.PhoneModelSelection_Direct(
      providerId: 'opencode-zen',
      accountId: 'a1',
      modelId: 'kimi-k2',
      protocol: api.PhoneModelProtocol.openAiResponses,
    ),
    effort: 'low',
    access: api.AccessChoice.workspaceWrite,
  );
  bridge.contextUsageValue = api.ContextUsage(
    usedTokens: BigInt.from(3200),
    contextWindow: BigInt.from(272000),
    cost: 0.0018,
  );
  return bridge;
}

/// The state the web frame shows: GPT-6.1 Sol on Codex, on a chat that has no
/// message yet, with no advanced controls.
void main() {
  setUpAll(loadPhoneFonts);

  testWidgets('quoting an answer adds one chip and sends it with its note', (
    tester,
  ) async {
    const answer =
        'I found one edge case worth tightening: incomplete windows can currently '
        'produce a result that looks final. I’ve prepared a small guard and a '
        'regression test.';
    const note = 'Is this still true?';
    final bridge = FakeBridge(
      history: const api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.assistant(
            id: 'm:1',
            finalAnswer: false,
            text: 'I read research/pipeline.py.',
            streaming: false,
          ),
          api.ChatRow.assistant(
            id: 'm:2',
            text: answer,
            streaming: false,
            finalAnswer: true,
          ),
          api.ChatRow.assistant(
            id: 'm:3',
            finalAnswer: true,
            text:
                'The change preserves the existing window size and makes insufficient evidence explicit.',
            streaming: false,
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    )..runtime = _bridge().runtime;
    await _surface(
      tester,
      Brightness.dark,
      ChatScreen(
        bridge: bridge,
        machineId: 'm1',
        chatId: 3,
        title: 'Review the research pipeline',
        pendingSends: PendingSends(),
        onMenu: () {},
        onFork: (_) {},
      ),
    );

    final paragraph = find.text(answer, findRichText: true).first;
    await tester.longPressAt(
      tester.getTopLeft(paragraph) + const Offset(24, 12),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Select all'));
    await tester.pumpAndSettle();
    await expectLater(
      find.byType(MaterialApp),
      matchesGoldenFile('goldens/quote_selection_dark.png'),
    );

    await tester.tap(find.text('Quote'));
    await tester.pumpAndSettle();
    expect(find.byType(QuoteChip), findsOneWidget);
    expect(find.text('Quote · “I found one edge case…”'), findsOneWidget);
    await tester.enterText(find.widgetWithText(TextField, 'Add a note'), note);
    await tester.pumpAndSettle();
    await expectLater(
      find.byType(MaterialApp),
      matchesGoldenFile('goldens/quote_note_dark.png'),
    );

    await tester.tap(find.text('Done'));
    await tester.pumpAndSettle();
    await expectLater(
      find.byType(MaterialApp),
      matchesGoldenFile('goldens/quote_draft_dark.png'),
    );

    await tester.tap(find.byKey(const ValueKey('send-button')));
    await tester.pumpAndSettle();
    expect(bridge.sends.single.text, contains('> $answer'));
    expect(bridge.sends.single.text, contains(note));
    expect(find.byType(QuoteChip), findsOneWidget);
    expect(find.textContaining(note, findRichText: true), findsOneWidget);
    await expectLater(
      find.byType(MaterialApp),
      matchesGoldenFile('goldens/quote_sent_dark.png'),
    );
  });

  for (final brightness in Brightness.values) {
    final mode = brightness.name;

    testWidgets('composer sheet ($mode)', (tester) async {
      final bridge = _bridge();
      await _surface(tester, brightness, _host(bridge));
      await tester.tap(find.text('open sheet'));
      await tester.pumpAndSettle();
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/sheet_$mode.png'),
      );
    });

    for (final (row, file) in [
      ('Access', 'sheet_access'),
      ('Agent', 'sheet_agent'),
      ('Model', 'sheet_model'),
      ('Effort', 'sheet_effort'),
      ('Project', 'sheet_project'),
    ]) {
      testWidgets('$row list ($mode)', (tester) async {
        final bridge = _bridge();
        await _surface(tester, brightness, _host(bridge));
        await tester.tap(find.text('open sheet'));
        await tester.pumpAndSettle();
        await tester.tap(find.text(row).first);
        await tester.pumpAndSettle();
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/${file}_$mode.png'),
        );
      });
    }

    testWidgets('saved files ($mode)', (tester) async {
      final bridge = _bridge();
      bridge.runtime = const api.ChatRuntime(
        agentId: 'sisyphus',
        providerId: 'opencode-zen',
        modelId: 'kimi-k2',
        modelSelection: api.PhoneModelSelection_Direct(
          providerId: 'opencode-zen',
          accountId: 'a1',
          modelId: 'kimi-k2',
          protocol: api.PhoneModelProtocol.openAiResponses,
        ),
        effort: 'low',
        access: api.AccessChoice.workspaceWrite,
        project: api.ProjectChoice(
          value: 'workspace',
          label: 'workspace',
          directoryId: 'workspace',
        ),
      );
      bridge.savedFilesValue = [
        api.SavedFileRow(
          directoryId: 'workspace',
          file: api.AttachmentInfo(
            id: 'notes',
            name: 'notes.md',
            contentType: 'text/markdown',
            size: BigInt.from(2048),
            sizeLabel: '2 KB',
          ),
          kind: 'File',
          sizeLabel: '2 KB',
          imagePreview: false,
        ),
        api.SavedFileRow(
          directoryId: 'workspace',
          file: api.AttachmentInfo(
            id: 'diagram',
            name: 'diagram.png',
            contentType: 'image/png',
            size: BigInt.from(49152),
            sizeLabel: '48 KB',
          ),
          kind: 'Image',
          sizeLabel: '48 KB',
          imagePreview: true,
        ),
      ];
      await _surface(tester, brightness, _host(bridge));
      await tester.tap(find.text('open sheet'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Saved').first);
      await tester.pumpAndSettle();
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/sheet_saved_$mode.png'),
      );
    });

    testWidgets('effort list for GPT-6.1 Sol ($mode)', (tester) async {
      final bridge = _bridge();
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
      bridge.modelChoices = const [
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
              speedVariants: [],
              id: 'gpt-6.1-sol',
              label: 'GPT-6.1 Sol',
              efforts: [
                api.EffortOption(key: 'default', label: 'Default'),
                api.EffortOption(key: 'low', label: 'Low'),
                api.EffortOption(key: 'medium', label: 'Medium'),
                api.EffortOption(key: 'high', label: 'High'),
                api.EffortOption(key: 'xhigh', label: 'XHigh'),
                api.EffortOption(key: 'max', label: 'Max'),
              ],
              notice: null,
            ),
          ],
        ),
      ];
      bridge.runtime = const api.ChatRuntime(
        agentId: 'sisyphus',
        providerId: 'openai_codex',
        modelId: 'gpt-6.1-sol',
        modelSelection: api.PhoneModelSelection_Direct(
          providerId: 'openai_codex',
          accountId: 'a1',
          modelId: 'gpt-6.1-sol',
          protocol: api.PhoneModelProtocol.openAiResponses,
        ),
        effort: 'high',
        access: api.AccessChoice.workspaceWrite,
      );
      await _surface(tester, brightness, _host(bridge));
      await tester.tap(find.text('open sheet'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Effort').first);
      await tester.pumpAndSettle();
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/sheet_effort_sol_$mode.png'),
      );
    });

    testWidgets('workspace panel ($mode)', (tester) async {
      await _surface(
        tester,
        brightness,
        WorkspacePanel(
          bridge: FakeBridge(),
          machineId: 'machine-a',
          chatId: 1,
          pendingSends: PendingSends(),
        ),
      );
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/workspace_$mode.png'),
      );
    });

    testWidgets('settings landing ($mode)', (tester) async {
      await _surface(
        tester,
        brightness,
        SettingsScreen(bridge: FakeBridge(), machineId: 'machine-a'),
      );
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/settings_$mode.png'),
      );
    });
  }
}
