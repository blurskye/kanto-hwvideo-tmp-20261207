import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/chat/script_card.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_preferences.dart';
import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';
import 'support/script_fixture.dart';

void main() {
  setUpAll(loadPhoneFonts);
  for (final brightness in Brightness.values) {
    testWidgets('recorded script card ${brightness.name}', (tester) async {
      tester.view.physicalSize = const Size(780, 1688);
      tester.view.devicePixelRatio = 2;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge =
          FakeBridge(
              history: api.ChatHistory(writers: [], times: [],
                rows: [
                  api.ChatRow.tool(
                    id: 'script',
                    title: 'exec',
                    state: api.ToolState.succeeded,
                    details: '',
                    files: [],
                    inGroup: false,
                    scriptCall: false,
                    script: recordedScript,
                  ),
                ],
                nextBefore: null,
                activeRun: null,
              ),
            )
            ..runtime = const api.ChatRuntime(
              agentId: 'main',
              providerId: 'test',
              modelId: 'model',
              effort: 'default',
              access: api.AccessChoice.workspaceWrite,
            )
            ..devicePreferencesValue = phonePreferences().copyWith(
              toolCalls: api.PhoneToolCallView.full,
              codemodeCalls: api.PhoneCodemodeCallView.script,
            );
      final preferences = PhonePreferences(bridge);
      await preferences.load();
      await tester.pumpWidget(
        MaterialApp(
          debugShowCheckedModeBanner: false,
          theme: kantoTheme(brightness),
          home: PhonePreferencesScope(
            preferences: preferences,
            child: ChatScreen(
              bridge: bridge,
              machineId: 'm1',
              chatId: 3,
              title: 'Sample-size guard review',
              pendingSends: PendingSends(),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final semantics = tester.ensureSemantics();
      expect(find.byType(ScriptCard), findsOneWidget);
      expect(find.bySemanticsLabel(RegExp(r'^Script, 4 calls')), findsOneWidget);
      // The code stays folded until the head is tapped.
      expect(find.byKey(const ValueKey('script-code-block')), findsNothing);
      semantics.dispose();
      final scroll = tester.state<ScrollableState>(
        find.byType(Scrollable).first,
      );
      scroll.position.jumpTo(0);
      await tester.pumpAndSettle();
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/script_card_${brightness.name}.png'),
      );
      expect(tester.takeException(), isNull);
    });
  }
}
