import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/chat/message_views.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/pairing/pairing_screen.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/theme.dart';
import 'package:kanto/src/settings/phone_preferences.dart';

import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';

// The web reference shots are 390x844 CSS pixels at DPR 1; goldens match them.
const _phone = Size(390, 844);

const _runtime = api.ChatRuntime(
  agentId: 'main',
  providerId: 'test',
  modelId: 'model',
  effort: 'default',
  access: api.AccessChoice.workspaceWrite,
);

const _title = 'Add Note Title Length Function';
const _groupSummary = 'Read 2 files · edited 1 file · ran 1 command';

Future<void> _phoneSurface(
  WidgetTester tester,
  Brightness brightness,
  Widget home, {
  Size size = _phone,
}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  final theme = kantoTheme(brightness);
  await tester.pumpWidget(
    MaterialApp(debugShowCheckedModeBanner: false, theme: theme, home: home),
  );
  await tester.pump();
  await tester.pump();
  // Let entrance animations finish; indeterminate spinners keep the tree busy, so no pumpAndSettle.
  await tester.pump(const Duration(milliseconds: 600));
}

/// The chat of the web's tool-group reference: a request, one folded group
/// with a failed call, and the reply under it.
api.ChatHistory _toolGroupHistory() => api.ChatHistory(writers: [], times: [],
  rows: [
    api.ChatRow.user(
      steered: false,
      attachments: const [],
      id: 'm:1',
      text:
          "Read README.md and src/lib.rs. Then add a function named note_title_len to src/lib.rs that returns the number of characters in a note's title, and tell me in two sentences what you changed.",
    ),
    api.ChatRow.toolGroup(
      id: 'group:m:2',
      summary: _groupSummary,
      failed: 1,
      count: 4,
      running: false,
    ),
    api.ChatRow.tool(
      files: const [],
      id: 'tool:a',
      title: 'Read',
      target: 'README.md',
      durationMs: BigInt.from(20),
      state: api.ToolState.succeeded,
      details: '',
      inGroup: true,
      scriptCall: false,
      script: null,
    ),
    api.ChatRow.tool(
      files: const [],
      id: 'tool:b',
      title: 'Read',
      target: 'src/lib.rs',
      durationMs: BigInt.from(22),
      state: api.ToolState.succeeded,
      details: '',
      inGroup: true,
      scriptCall: false,
      script: null,
    ),
    api.ChatRow.tool(
      files: const [],
      id: 'tool:c',
      title: 'Edited src/lib.rs',
      target: null,
      durationMs: BigInt.from(70),
      state: api.ToolState.succeeded,
      details: 'Raw presentation:\n{"kind":"edit","target":"src/lib.rs"}',
      presentation: const api.PhoneToolPresentation(kind: 'edit', askHasCall: false, sources: []),
      inGroup: true,
      scriptCall: false,
      script: null,
    ),
    api.ChatRow.tool(
      files: const [],
      id: 'tool:d',
      title: 'Run command',
      target: 'cargo test',
      durationMs: BigInt.from(161),
      state: api.ToolState.failed,
      details:
          '{"scope":"kanto-command-9ea3d718f252dc7561e1ce9302000b27.scope","status":"exited","exit_code":1,"signal":null,"stdout_bytes":0,"stderr_bytes":247,"output_lossy":false,"output_truncated":false,"cleanup_confirmed":true}\nProcess tree settled. Project writes, if any, remain applied.\n\nRaw presentation:\n{"kind":"command"}',
      presentation: const api.PhoneToolPresentation(kind: 'command', askHasCall: false, sources: []),
      inGroup: true,
      scriptCall: false,
      script: null,
    ),
    api.ChatRow.assistant(
      id: 'm:6',
      text:
          'Added `note_title_len` to `src/lib.rs`, counting Unicode characters in a note’s title. `cargo test` could not run because no Rust toolchain is configured.',
      streaming: false,
      finalAnswer: false,
    ),
  ],
  nextBefore: null,
  activeRun: null,
);

/// The web's Sol reply: the prompt, its reasoning, and the answer.
api.ChatHistory _reasoningHistory() => api.ChatHistory(writers: [], times: [],
  rows: [
    api.ChatRow.user(
      steered: false,
      attachments: const [],
      id: 'm:1',
      text:
          'A train leaves the station at 3:40 pm going 84 km/h. A second train leaves the same station at 4:10 pm going 112 km/h on the same track, in the same direction. At what time does the second train catch the first? Show brief working.',
    ),
    api.ChatRow.thinking(
      id: 'thinking:1',
      text:
          '**Solving calculations**\n\nI need to solve the equation 84 multiplied by 0.5, which equals 42. Then, I want to consider adding 1.5 hours to 4:10, which would give me 5:40. This seems straightforward, and I don’t think I need any tools for these calculations. Keeping my explanation brief and clear is the goal, so I’ll make sure everything is easy to follow!',
      streaming: false,
    ),
    api.ChatRow.assistant(
      id: 'm:2',
      text:
          'The first train’s 30-minute head start puts it 84 × 0.5 = 42 km ahead.\n\nThe second train gains 112 − 84 = 28 km/h, so it catches up in 42 ÷ 28 = 1.5 hours.\n\n**4:10 pm + 1 hour 30 minutes = 5:40 pm.**',
      streaming: false,
      finalAnswer: false,
    ),
  ],
  nextBefore: null,
  activeRun: null,
);

void main() {
  setUpAll(loadPhoneFonts);

  testWidgets('thinking streaming', (tester) async {
    await _phoneSurface(
      tester,
      Brightness.dark,
      MediaQuery(
        data: const MediaQueryData(size: _phone, disableAnimations: true),
        child: Scaffold(
          body: Padding(
            padding: const EdgeInsets.all(14),
            child: ThinkingBlock(
              text: (_reasoningHistory().rows[1] as api.ChatRow_Thinking).text,
              streaming: true,
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    await expectLater(
      find.byType(MaterialApp),
      matchesGoldenFile('goldens/thinking_streaming.png'),
    );
  });

  testWidgets('pairing screen (failure)', (tester) async {
    await _phoneSurface(
      tester,
      Brightness.dark,
      PairingScreen(bridge: FakeBridge()..failPairs = 1, onPaired: (_) {}),
    );
    await tester.enterText(find.byType(TextField), 'saved-ticket');
    FocusManager.instance.primaryFocus?.unfocus();
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('pair-button')));
    await tester.pumpAndSettle();
    await expectLater(
      find.byType(MaterialApp),
      matchesGoldenFile('goldens/pairing_failure.png'),
    );
  });

  testWidgets('pairing screen (small)', (tester) async {
    await _phoneSurface(
      tester,
      Brightness.dark,
      PairingScreen(bridge: FakeBridge(), onPaired: (_) {}),
      size: const Size(390, 640),
    );
    await expectLater(
      find.byType(MaterialApp),
      matchesGoldenFile('goldens/pairing_small.png'),
    );
    final lastStep = find.text('Scan the code');
    await tester.ensureVisible(lastStep);
    await tester.pumpAndSettle();
    expect(lastStep.hitTestable(), findsOneWidget);
  });

  for (final brightness in Brightness.values) {
    final mode = brightness.name;

    testWidgets('pairing screen ($mode)', (tester) async {
      await _phoneSurface(
        tester,
        brightness,
        PairingScreen(bridge: FakeBridge(), onPaired: (_) {}),
      );
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/pairing_$mode.png'),
      );
    });

    testWidgets('thinking full ($mode)', (tester) async {
      final bridge = FakeBridge(history: _reasoningHistory())
        ..runtime = _runtime
        ..devicePreferencesValue = phonePreferences(expandReasoning: true);
      final preferences = PhonePreferences(bridge);
      await preferences.load();
      addTearDown(preferences.dispose);
      await _phoneSurface(
        tester,
        brightness,
        PhonePreferencesScope(
          preferences: preferences,
          child: ChatScreen(
            bridge: bridge,
            machineId: 'm1',
            chatId: 3,
            title: 'Train Catch Up Time Calculation',
            pendingSends: PendingSends(),
          ),
        ),
      );
      await tester.pumpAndSettle();
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/thinking_full_$mode.png'),
      );
    });

    testWidgets('tool group folded ($mode)', (tester) async {
      await _phoneSurface(
        tester,
        brightness,
        ChatScreen(
          bridge: FakeBridge(history: _toolGroupHistory())
            ..runtime = _runtime
            ..devicePreferencesValue = phonePreferences().copyWith(
              toolCalls: api.PhoneToolCallView.compressed,
            ),
          machineId: 'm1',
          chatId: 3,
          title: _title,
          pendingSends: PendingSends(),
        ),
      );
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/tool_group_$mode.png'),
      );
    });

    testWidgets('tool group expanded ($mode)', (tester) async {
      await _phoneSurface(
        tester,
        brightness,
        ChatScreen(
          bridge: FakeBridge(history: _toolGroupHistory())
            ..runtime = _runtime
            ..devicePreferencesValue = phonePreferences().copyWith(
              toolCalls: api.PhoneToolCallView.compressed,
            ),
          machineId: 'm1',
          chatId: 3,
          title: _title,
          pendingSends: PendingSends(),
        ),
      );
      await tester.tap(find.widgetWithText(TextButton, 'Worked for 1s · 4 steps'));
      await tester.pump(const Duration(milliseconds: 300));
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/tool_group_expanded_$mode.png'),
      );
    });
  }
}
