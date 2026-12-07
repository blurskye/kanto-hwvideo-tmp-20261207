import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/chat/tool_views.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_preferences.dart';
import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';



// The opening of mock-crisp/src/lib/showcase.ts, with the bridge's captured
// presentation shape (mobile_bridge/src/transcript.rs::full_tool_details).
final _history = api.ChatHistory(writers: [], times: [],
  rows: [
    const api.ChatRow.user(
      steered: false,
      id: 'request',
      attachments: [],
      text:
          'Windows with too few observations are being summarized as if they were final. Add a minimum-sample guard to the pipeline, cover it with a test and note the rule. Have one agent check the sources and another verify the result. Keep the change small.',
    ),
    const api.ChatRow.thinking(
      id: 'thought',
      streaming: false,
      text:
          'A window with too few observations should never come back looking final. `min_samples` is already in the config, but `summarize` never reads it, so the smallest change is a guard there, a test for each path and a note that records the rule. I will ask Sisyphus to check the sources and verify the result.',
    ),
    const api.ChatRow.toolGroup(
      id: 'group',
      summary: 'Spawned 1 agent · searched once · read 1 file',
      failed: 0,
      count: 3,
      running: false,
    ),
    const api.ChatRow.tool(
      id: 'spawn',
      title: 'Delegate',
      target: 'Sisyphus',
      state: api.ToolState.succeeded,
      details:
          '{"run_id":"sources-run"}\n\nRaw presentation:\n{"version":1,"kind":"delegate","title":"Delegate","target":"Sisyphus","arguments":{"agent_id":"Sisyphus","task":"Check the sources","background":true}}',
      presentation: api.PhoneToolPresentation(
        kind: 'delegate',
        agent: 'Sisyphus',
        task: 'Check the sources',
        background: true,
        workerRunId: 'sources-run',
        askHasCall: false,
        sources: [],
      ),
      files: [],
      inGroup: true,
      scriptCall: false,
    ),
    const api.ChatRow.tool(
      id: 'search',
      title: 'Search',
      target: 'sample size validation methodology',
      state: api.ToolState.succeeded,
      details:
          '3 illustrative source results\n1. Research methodology — sample design\n2. Validation notes — independent controls\n3. Project guide — preserving evidence',
      presentation: api.PhoneToolPresentation(
        kind: 'search',
        askHasCall: false,
        sources: [
          api.PhoneToolSource(
            title: 'Research methodology — sample design',
            url: 'https://example.org/research/methodology/sample-design',
            excerpt: 'Report a window only once it holds the minimum number of observations; anything smaller is provisional.',
          ),
          api.PhoneToolSource(
            title: 'Validation notes — independent controls',
            url: 'https://example.org/research/validation/independent-controls',
            excerpt: 'Each result is reviewed on its own, with the evidence that produced it attached.',
          ),
          api.PhoneToolSource(
            title: 'Project guide — preserving evidence',
            url: 'https://example.org/research/guide/preserving-evidence',
            excerpt: 'Keep the observations and the validation outcome together, so a number can always be traced.',
          ),
        ],
      ),
      files: [],
      inGroup: true,
      scriptCall: false,
    ),
    const api.ChatRow.tool(
      id: 'read',
      title: 'Read',
      target: 'research/pipeline.py',
      state: api.ToolState.succeeded,
      details:
          'from dataclasses import dataclass\n\n\n@dataclass\nclass ResearchConfig:\n    min_samples: int = 12\n\n\ndef summarize(observations, config):\n    return {"count": len(observations), "mean": sum(observations) / len(observations)}',
      files: [],
      inGroup: true,
      scriptCall: false,
    ),
  ],
  nextBefore: null,
  activeRun: null,
);

void main() {
  setUpAll(loadPhoneFonts);
  for (final brightness in Brightness.values) {
    testWidgets('Full sample-size review (${brightness.name})', (tester) async {
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge = FakeBridge(history: _history)
        ..runtime = const api.ChatRuntime(
          agentId: 'main',
          providerId: 'test',
          modelId: 'model',
          effort: 'default',
          access: api.AccessChoice.workspaceWrite,
        )
        ..workers = const [
          api.PhoneWorker(
            runId: 'sources-run',
            chatId: 4,
            name: 'Sisyphus',
            assignment: 'Check the sources',
            status: api.PhoneWorkerStatus.done,
            active: false,
          ),
        ];
      bridge.devicePreferencesValue = phonePreferences().copyWith(
        toolCalls: api.PhoneToolCallView.full,
        thinking: api.PhoneThinkingView.compressed,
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
      final scroll = tester.state<ScrollableState>(
        find.byType(Scrollable).first,
      );
      scroll.position.jumpTo(scroll.position.maxScrollExtent);
      await tester.pumpAndSettle();
      // The spawned agent is the mock's work card: its name, then its task
      // on the same line.
      Finder inCard(String text) => find.descendant(
        of: find.byType(SpawnCard),
        matching: find.text(text),
      );
      expect(inCard('Sisyphus'), findsOneWidget);
      expect(
        tester.getTopLeft(inCard('Check the sources')).dy,
        tester.getTopLeft(inCard('Sisyphus')).dy,
      );
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/tool_full_${brightness.name}.png'),
      );
    });
  }
}
