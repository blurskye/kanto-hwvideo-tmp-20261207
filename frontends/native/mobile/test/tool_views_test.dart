import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/message_views.dart';
import 'package:kanto/src/chat/tool_views.dart';
import 'package:kanto/src/mock_icons.dart';
import 'package:kanto/src/rust/api.dart';
import 'package:kanto/src/sidebar/sidebar_parts.dart'
    show RunningSpinner, WorkEnd, WorkMark;
import 'package:kanto/src/theme.dart';
import 'package:kanto/src/workspace/command_output.dart';
import 'package:url_launcher_platform_interface/url_launcher_platform_interface.dart';

import 'support/golden_fonts.dart';

class _Launcher extends UrlLauncherPlatform {
  final opened = <String>[];
  @override
  get linkDelegate => null;
  @override
  Future<bool> launchUrl(String url, LaunchOptions options) async {
    opened.add(url);
    return true;
  }
}

void main() {
  if (autoUpdateGoldenFiles) setUpAll(loadPhoneFonts);
  testWidgets(
    'a spawn that never started says so in one quiet line',
    (tester) async {
      const note = 'Child authority is no longer enabled.';
      if (autoUpdateGoldenFiles) {
        tester.view.physicalSize = const Size(390, 300);
        tester.view.devicePixelRatio = 1;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);
      }
      await tester.pumpWidget(
        MaterialApp(
          theme: kantoTheme(Brightness.dark),
          debugShowCheckedModeBanner: false,
          home: Scaffold(
            body: ToolLine(
              title: 'Delegate',
              target: 'Atlas',
              state: ToolState.failed,
              details: '$note\n\nArguments:\n{}',
              presentation: const PhoneToolPresentation(
                kind: 'delegate',
                agent: 'Atlas',
                task: 'Check the sources',
                background: true,
                failure: note,
                askHasCall: false,
                sources: [],
              ),
              durationMs: null,
              shown: true,
              onTap: () {},
            ),
          ),
        ),
      );
      expect(find.text('Atlas'), findsOneWidget);
      expect(find.text('Check the sources'), findsOneWidget);
      // No letter tile, no mode chip and not the machine's own words.
      expect(find.text('A'), findsNothing);
      expect(find.text('background'), findsNothing);
      expect(find.textContaining(note), findsNothing);
      expect(find.text("This agent didn't start."), findsOneWidget);
      if (autoUpdateGoldenFiles) {
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/capture_failed_worker.png'),
        );
      }
      expect(find.text('Failed'), findsOneWidget);
      // There is no conversation to open.
      expect(find.byType(InkWell), findsNothing);
    },
  );

  testWidgets('a spawned agent follows its run and opens its conversation', (
    tester,
  ) async {
    const presentation = PhoneToolPresentation(
      kind: 'delegate',
      agent: 'Atlas',
      task: 'Check the sources\nThen report back',
      background: true,
      workerRunId: 'run-1',
      askHasCall: false,
      sources: [],
    );
    PhoneWorker worker(PhoneWorkerStatus status) => PhoneWorker(
      runId: 'run-1',
      chatId: 8,
      name: 'Atlas',
      assignment: 'Check the sources\nThen report back',
      status: status,
      active: status == PhoneWorkerStatus.running,
    );
    final opened = <PhoneWorker>[];
    Future<void> show(PhoneWorkerStatus status) => tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.light),
        builder: (context, child) => MediaQuery(
          data: MediaQuery.of(context).copyWith(disableAnimations: true),
          child: child!,
        ),
        home: Scaffold(
          body: ToolLine(
            title: 'Delegate',
            target: 'Atlas',
            state: ToolState.succeeded,
            details: '',
            presentation: presentation,
            durationMs: null,
            shown: false,
            minimal: true,
            onTap: () {},
            worker: worker(status),
            onOpenWorker: opened.add,
          ),
        ),
      ),
    );

    await show(PhoneWorkerStatus.running);
    expect(find.byType(RunningSpinner), findsOneWidget);
    expect(find.text('Atlas'), findsOneWidget);
    expect(find.text('Check the sources'), findsOneWidget);

    await show(PhoneWorkerStatus.done);
    expect(find.byType(RunningSpinner), findsNothing);
    expect(
      tester.widget<WorkMark>(find.byType(WorkMark)).end,
      WorkEnd.done,
    );
    expect(find.text('Failed'), findsNothing);
    await tester.tap(find.text('Check the sources'));
    expect(opened.single.runId, 'run-1');

    await show(PhoneWorkerStatus.failed);
    // It started, so its conversation says what happened.
    expect(find.text('Failed'), findsOneWidget);
    expect(find.text("This agent didn't start."), findsNothing);
  });

  testWidgets('error notices stay out of the transcript', (tester) async {
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: NoticeLine(text: 'Private run reason', kind: NoticeKind.error),
        ),
      ),
    );
    expect(find.text('Private run reason'), findsNothing);
  });

  testWidgets('a sent reminder names the prompts it sent', (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.light),
        home: const Scaffold(
          body: NoticeLine(
            text: 'Stay in budget.',
            kind: NoticeKind.reminder,
            names: ['Stay in budget', 'Cite sources'],
          ),
        ),
      ),
    );
    expect(find.text('Reminded: Stay in budget, Cite sources'), findsOneWidget);
    await tester.tap(find.text('Reminded: Stay in budget, Cite sources'));
    await tester.pumpAndSettle();
    expect(find.text('Stay in budget.'), findsOneWidget);
  });

  testWidgets('a sent reminder is a quiet line that opens to its text', (
    tester,
  ) async {
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.light),
        home: const Scaffold(
          body: NoticeLine(
            text: 'Stay in budget.\nAsk before spending.',
            kind: NoticeKind.reminder,
          ),
        ),
      ),
    );
    expect(find.text('Reminded'), findsOneWidget);
    expect(find.byType(MockIcon), findsNWidgets(2));
    expect(find.text('Stay in budget.\nAsk before spending.'), findsNothing);

    await tester.tap(find.text('Reminded'));
    await tester.pumpAndSettle();
    expect(find.text('Stay in budget.\nAsk before spending.'), findsOneWidget);

    await tester.tap(find.text('Reminded'));
    await tester.pumpAndSettle();
    expect(find.text('Stay in budget.\nAsk before spending.'), findsNothing);
  });

  testWidgets('other Delegate calls keep their ordinary disclosure', (
    tester,
  ) async {
    var tapped = false;
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.light),
        home: Scaffold(
          body: ToolLine(
            title: 'Delegate',
            target: 'Sisyphus',
            state: ToolState.succeeded,
            details:
                'ok\n\nRaw presentation:\n{"kind":"delegate","arguments":{"run_id":"sources-run","message":"Continue"}}',
            presentation: const PhoneToolPresentation(kind: 'delegate', askHasCall: false, sources: []),
            durationMs: null,
            shown: false,
            onTap: () => tapped = true,
          ),
        ),
      ),
    );
    await tester.tap(find.text('Delegate Sisyphus'));
    expect(tapped, isTrue);
  });

  testWidgets('a background command opens its output instead of details', (
    tester,
  ) async {
    final job = 'job-${'0' * 31}7';
    final opened = <CommandJob>[];
    var toggled = false;
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.dark),
        home: Scaffold(
          body: ToolLine(
            title: 'Run command',
            target: 'pytest',
            state: ToolState.succeeded,
            details: '{"job_id":"$job","status":"running"}',
            presentation: PhoneToolPresentation(
              kind: 'command',
              askHasCall: false,
              sources: const [],
              jobId: job,
            ),
            durationMs: null,
            shown: false,
            onTap: () => toggled = true,
            onOpenOutput: opened.add,
          ),
        ),
      ),
    );
    await tester.tap(find.text('Started pytest in background'));
    expect(opened, [(id: job, command: 'pytest')]);
    expect(toggled, isFalse);
  });

  testWidgets('a background command says where it is', (tester) async {
    Future<void> show(PhoneJobState state) => tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.dark),
        home: Scaffold(
          body: ToolLine(
            title: 'Run command',
            target: 'pytest',
            state: ToolState.succeeded,
            details: '',
            presentation: PhoneToolPresentation(
              kind: 'command',
              askHasCall: false,
              sources: const [],
              jobId: 'job-1',
            ),
            durationMs: null,
            shown: false,
            minimal: true,
            onTap: () {},
            jobState: state,
          ),
        ),
      ),
    );
    await show(PhoneJobState.running);
    expect(find.text('Running pytest in background'), findsOneWidget);
    expect(find.text('Running'), findsNothing);
    await show(PhoneJobState.done);
    expect(find.text('Ran pytest in background'), findsOneWidget);
    await show(PhoneJobState.failed);
    expect(find.text('Run pytest in background'), findsOneWidget);
    expect(find.text('Failed'), findsOneWidget);
    await show(PhoneJobState.stopped);
    expect(find.text('Stopped'), findsOneWidget);
  });

  test(
    'returned URLs reject credentials, non-web schemes and ambiguous authority',
    () {
      expect(
        safeSourceUrl('https://example.org/research')?.host,
        'example.org',
      );
      for (final url in [
        'javascript:alert(1)',
        'https://user:secret@example.org',
        '//example.org',
        'https://example.org/a b',
        r'https://example.org\other',
        'https://example.org:99999',
      ]) {
        expect(safeSourceUrl(url), isNull);
      }
    },
  );

  testWidgets('a safe returned source opens through the platform launcher', (
    tester,
  ) async {
    final previous = UrlLauncherPlatform.instance;
    final launcher = _Launcher();
    UrlLauncherPlatform.instance = launcher;
    addTearDown(() => UrlLauncherPlatform.instance = previous);
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.light),
        home: Scaffold(
          body: ToolLine(
            title: 'Search',
            target: null,
            state: ToolState.succeeded,
            details: '',
            presentation: const PhoneToolPresentation(
              kind: 'search',
              askHasCall: false,
              sources: [
                PhoneToolSource(title: 'Safe', url: 'https://example.org/research'),
                PhoneToolSource(title: 'Unsafe', url: 'javascript:alert(1)'),
              ],
            ),
            durationMs: null,
            shown: true,
            onTap: () {},
          ),
        ),
      ),
    );
    await tester.tap(find.text('Safe'));
    await tester.pump();
    expect(launcher.opened, ['https://example.org/research']);
    await tester.tap(find.text('Unsafe'));
    expect(launcher.opened.length, 1);
  });

  testWidgets('a captured search with a provider title shows returned links', (
    tester,
  ) async {
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ToolLine(
            title: 'Claude web search',
            target: null,
            state: ToolState.succeeded,
            details: '',
            presentation: const PhoneToolPresentation(
              kind: 'search',
              askHasCall: false,
              sources: [
                PhoneToolSource(
                  title: 'Source',
                  url: 'https://example.org/research',
                ),
              ],
            ),
            durationMs: null,
            shown: true,
            onTap: () {},
          ),
        ),
      ),
    );
    expect(find.text('Source'), findsOneWidget);
    expect(find.text('https://example.org/research'), findsOneWidget);

    {
      const details =
          'Plain output\n\nRaw presentation:\n{"kind":"search"}';
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ToolLine(
              title: 'Claude web search',
              target: null,
              state: ToolState.succeeded,
              details: details,
              durationMs: null,
              shown: true,
              onTap: () {},
            ),
          ),
        ),
      );
      expect(find.text(details), findsOneWidget);
      expect(find.text('Raw output'), findsNothing);
      expect(find.text('Source'), findsNothing);
      expect(tester.takeException(), isNull);
    }
  });

  testWidgets('the failed group count has the mock eight-pixel gap', (
    tester,
  ) async {
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.light),
        home: Scaffold(
          body: ToolGroupHeader(
            summary: 'Ran 1 command',
            failed: 1,
            expanded: false,
            onTap: () {},
          ),
        ),
      ),
    );
    expect(
      tester.getRect(find.text('1 failed')).left -
          tester.getRect(find.text('Ran 1 command')).right,
      8,
    );
  });

  testWidgets('Minimal hides output until tapped; success has no word', (
    tester,
  ) async {
    var open = false;
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.light),
        home: Scaffold(
          body: StatefulBuilder(
            builder: (context, setState) => ToolLine(
              title: 'Search',
              target: 'sources',
              state: ToolState.succeeded,
              details: 'result\n\nRaw presentation:\n{"kind":"search"}',
              presentation: const PhoneToolPresentation(kind: 'search', askHasCall: false, sources: []),
              durationMs: null,
              shown: open,
              minimal: !open,
              onTap: () => setState(() => open = !open),
            ),
          ),
        ),
      ),
    );
    expect(find.text('Done'), findsNothing);
    expect(find.byType(SelectableText), findsNothing);
    await tester.tap(find.byType(InkWell));
    await tester.pumpAndSettle();
    // Success never gets a word, opened or not.
    expect(find.text('Done'), findsNothing);
    expect(find.text('Raw output'), findsOneWidget);
    await tester.tap(find.text('Raw output'));
    await tester.pumpAndSettle();
    expect(
      find.text('result\n\nRaw presentation:\n{"kind":"search"}'),
      findsOneWidget,
    );
  });

  final output = '${'x' * 300} END';

  testWidgets('a failed call shows its output only when opened', (
    tester,
  ) async {
    if (autoUpdateGoldenFiles) {
      tester.view.physicalSize = const Size(390, 300);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
    }
    var shown = false;
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.dark),
        debugShowCheckedModeBanner: false,
        home: Scaffold(
          body: StatefulBuilder(
            builder: (context, setState) => ToolLine(
              title: 'Run command',
              target: 'cargo test',
              state: ToolState.failed,
              details: output,
              durationMs: null,
              shown: shown,
              onTap: () => setState(() => shown = !shown),
            ),
          ),
        ),
      ),
    );
    await tester.pump();

    expect(find.text('Failed'), findsOneWidget);
    expect(find.byType(SelectableText), findsNothing);
    if (autoUpdateGoldenFiles) {
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/capture_failed_tool.png'),
      );
    }

    await tester.tap(find.byType(InkWell));
    await tester.pumpAndSettle();

    // Opened: the whole output.
    final text = tester
        .widget<SelectableText>(find.byType(SelectableText))
        .data!;
    expect(text, output);
  });

  testWidgets('inspecting failed output keeps an emoji whole', (tester) async {
    final emojiOutput = '${'x' * 279}😀 END';
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.light),
        home: Scaffold(
          body: ToolLine(
            title: 'Run command',
            target: null,
            state: ToolState.failed,
            details: emojiOutput,
            durationMs: null,
            shown: true,
            onTap: () {},
          ),
        ),
      ),
    );
    await tester.pump();

    final text = tester
        .widget<SelectableText>(find.byType(SelectableText))
        .data!;
    expect(text, emojiOutput);
  });
}
