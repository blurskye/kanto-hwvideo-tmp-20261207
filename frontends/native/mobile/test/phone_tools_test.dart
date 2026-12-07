import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:url_launcher_platform_interface/url_launcher_platform_interface.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/phone_focus.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/workspace/workspace_panel.dart';
import 'package:kanto/src/workspace/terminal_screen.dart';
import 'package:kanto/src/workspace/terminal.dart';
import 'package:kanto/src/workspace/tool_style.dart';
import 'package:kanto/src/workspace/code_controller.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';
import 'support/phone_tools_fixture.dart';

class _Launcher extends UrlLauncherPlatform {
  final requests = <(String, PreferredLaunchMode)>[];
  @override
  get linkDelegate => null;
  @override
  Future<bool> launchUrl(String url, LaunchOptions options) async {
    requests.add((url, options.mode));
    return true;
  }
}

Future<void> _openTerminal(WidgetTester tester, ToolsBridge bridge) async {
  await surface(
    tester,
    Scaffold(
      body: PhoneTerminal(bridge: bridge, machineId: 'a', chatId: 1),
    ),
  );
  await _startTerminal(tester);
}

/// A new Terminal tab starts its shell by itself.
Future<void> _startTerminal(WidgetTester tester) => tester.pumpAndSettle();

Future<void> _openEditor(WidgetTester tester, ToolsBridge bridge) async {
  await workspace(tester, bridge);
  await tester.tap(find.text('Editor'));
  await tester.pumpAndSettle();
  await tester.tap(find.byTooltip('Open file'));
  await tester.pumpAndSettle();
  await tester.tap(find.text('main.dart'));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('Project tools become usable after a quiet read retry', (
    tester,
  ) async {
    final bridge = ToolsBridge()..missFirstProjectRead = true;
    await workspace(tester, bridge);
    expect(bridge.projectReads, 1);
    expect(find.textContaining('RAW PROJECT READ'), findsNothing);
    expect(find.text("Couldn't check the project."), findsOneWidget);
    expect(find.text('Retry'), findsOneWidget);
    await tester.tap(find.text('Terminal'));
    expect(find.text('Open a tool'), findsOneWidget);
    await tester.pump(const Duration(seconds: 1));
    expect(bridge.projectReads, 2);
    await tester.tap(find.text('Terminal'));
    await tester.pumpAndSettle();
    expect(bridge.starts, hasLength(1));
  });

  testWidgets('pane keys move to the visible tools bar and back', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Editor'));
    await tester.pumpAndSettle();
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await tester.pump();
    final bar = tester
        .element(find.byTooltip('Tools, 1 open'))
        .findAncestorWidgetOfExactType<PhoneFocusRegion>();
    expect(
      FocusManager.instance.primaryFocus!.context!
          .findAncestorWidgetOfExactType<PhoneFocusRegion>(),
      same(bar),
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pump();
    expect(
      FocusManager.instance.primaryFocus!.context!
          .findAncestorWidgetOfExactType<PhoneFocusRegion>(),
      isNot(same(bar)),
    );
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('reader keys scroll the transcript without editing the draft', (
    tester,
  ) async {
    final bridge = FakeBridge(
      history: api.ChatHistory(writers: [], times: [],
        rows: [
          for (var i = 0; i < 30; i++)
            api.ChatRow.user(
              steered: false,
              id: 'm:$i',
              text: 'Message $i',
              attachments: const [],
            ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    );
    await surface(
      tester,
      ChatScreen(
        bridge: bridge,
        machineId: 'a',
        chatId: 1,
        title: 'Chat',
        pendingSends: PendingSends(),
      ),
    );
    final scroll = tester
        .widget<ListView>(find.byType(ListView).first)
        .controller!;
    await tester.sendKeyEvent(LogicalKeyboardKey.keyG);
    await tester.pumpAndSettle();
    expect(scroll.offset, scroll.position.maxScrollExtent);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    expect(scroll.offset, lessThan(scroll.position.maxScrollExtent));
    await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
    expect(scroll.offset, scroll.position.maxScrollExtent);
    await tester.tap(find.byKey(const ValueKey('composer-field')));
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    expect(scroll.offset, scroll.position.maxScrollExtent);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('list keys move between tool choices', (tester) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await tester.pump();
    final first = FocusManager.instance.primaryFocus;
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await tester.pump();
    expect(FocusManager.instance.primaryFocus, isNot(same(first)));
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('pane keys stay inside the open tools sheet', (tester) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Editor'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Tools, 1 open'));
    await tester.pumpAndSettle();
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pump();
    final owner = FocusManager.instance.primaryFocus!.enclosingScope;
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pump();
    expect(FocusManager.instance.primaryFocus!.enclosingScope, same(owner));
    expect(find.byType(BottomSheet), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('pane keys keep an editor selection and composition', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Editor'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('main.dart'));
    await tester.pumpAndSettle();
    final field = find.byType(EditableText).last;
    await tester.tap(field);
    final editor = tester.widget<EditableText>(field);
    editor.controller.value = editor.controller.value.copyWith(
      selection: const TextSelection(baseOffset: 0, extentOffset: 3),
      composing: const TextRange(start: 0, end: 3),
    );
    final focus = FocusManager.instance.primaryFocus;
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pump();
    expect(FocusManager.instance.primaryFocus, same(focus));
    expect(editor.controller.selection.isCollapsed, isFalse);
    expect(editor.controller.value.composing.isCollapsed, isFalse);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('More opens the loaded page in the system browser', (
    tester,
  ) async {
    final previous = UrlLauncherPlatform.instance;
    final launcher = _Launcher();
    UrlLauncherPlatform.instance = launcher;
    addTearDown(() => UrlLauncherPlatform.instance = previous);
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Browser'));
    await tester.pumpAndSettle();
    bridge.browser.add(
      api.PhoneBrowserUpdate.view(
        view: api.PhoneBrowserView(
          session: BigInt.from(41),
          revision: BigInt.one,
          viewportWidth: 1280,
          viewportHeight: 800,
          url: 'https://example.com/research',
          title: 'Research',
          tabs: const [],
          lease: Uint8List(16),
        ),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('More'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Open in system browser'));
    await tester.pumpAndSettle();
    expect(launcher.requests, [
      ('https://example.com/research', PreferredLaunchMode.externalApplication),
    ]);
    expect(find.byType(BottomSheet), findsNothing);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('More leaves browser link actions out for a blank page', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Browser'));
    await tester.pumpAndSettle();
    bridge.browser.add(api.PhoneBrowserUpdate.view(view: bridge.browserView));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('More'));
    await tester.pumpAndSettle();
    expect(find.text('Copy link'), findsNothing);
    expect(find.text('Open in system browser'), findsNothing);
    expect(find.text('Close tab'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Loaded pages show Reload; typing shows Clear', (tester) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Browser'));
    await tester.pumpAndSettle();
    bridge.browser.add(
      api.PhoneBrowserUpdate.view(
        view: api.PhoneBrowserView(
          session: BigInt.from(41),
          revision: BigInt.one,
          viewportWidth: 1280,
          viewportHeight: 800,
          url: 'https://example.com',
          title: 'Example',
          tabs: const [],
          lease: Uint8List(16),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.byTooltip('Reload'), findsOneWidget);
    expect(find.byTooltip('Clear'), findsNothing);
    await tester.enterText(find.byType(TextField), 'example.org');
    await tester.pumpAndSettle();
    expect(find.byTooltip('Reload'), findsNothing);
    expect(find.byTooltip('Clear'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets(
    'Terminal keeps output and recovers silently after a read fails',
    (tester) async {
      final bridge = ToolsBridge()..failTerminalRead = true;
      await _openTerminal(tester, bridge);
      // Opening can take a poll or two; count from the first failed read.
      await tester.pump(const Duration(milliseconds: 500));
      expect(find.bySemanticsLabel('real output'), findsOneWidget);
      expect(find.textContaining('Private terminal'), findsNothing);
      expect(bridge.terminalReads, greaterThanOrEqualTo(1));
      final failed = bridge.terminalReads;
      bridge.failTerminalRead = false;
      bridge.terminal = terminalView(
        rows: [terminalCells('new output')],
        revision: 2,
      );
      // A failed read waits twice as long (1 s) before the next one.
      await tester.pump(const Duration(seconds: 1));
      await tester.pump();
      expect(find.bySemanticsLabel('new output'), findsOneWidget);
      expect(bridge.terminalReads, greaterThan(failed));
      await tester.pumpWidget(const SizedBox());
      await bridge.browser.close();
    },
  );

  testWidgets('An uncertain terminal write is not replayed', (tester) async {
    final bridge = ToolsBridge()..failInput = true;
    await _openTerminal(tester, bridge);
    final reads = bridge.terminalReads;
    await tester.tap(find.text('Ctrl C'));
    await tester.pump();
    await tester.pump();
    expect(
      find.text('Close and reopen Terminal before sending more input.'),
      findsOneWidget,
    );
    expect(find.textContaining('Private input'), findsNothing);
    expect(find.bySemanticsLabel('real output'), findsOneWidget);
    bridge.failInput = false;
    await tester.tap(find.text('Tab'));
    await tester.pump();
    expect(bridge.inputs, ['\x03']);
    // Neither the lost write nor the next key reads or replays anything.
    expect(bridge.terminalReads, reads);
    await tester.pumpWidget(const SizedBox());
    await tester.pump();
    expect(bridge.inputs, ['\x03', 'close']);
    expect(bridge.terminal.running, isFalse);
    await bridge.browser.close();
  });

  testWidgets('Terminal keeps final output without a bridge label', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    bridge.terminal = terminalView(
      rows: [terminalCells('last output')],
      running: false,
      cleanupConfirmed: true,
      detail: 'Exited · exit 2',
    );
    await surface(
      tester,
      Scaffold(
        body: PhoneTerminal(bridge: bridge, machineId: 'a', chatId: 1),
      ),
    );
    await _startTerminal(tester);
    expect(find.bySemanticsLabel('last output'), findsOneWidget);
    expect(find.text('Exited · exit 2'), findsNothing);
    expect(find.text('Terminal stopped.'), findsOneWidget);
    expect(find.text('Restart Terminal (full host access)'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Desktop opens as its own tab without a project', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await surface(
      tester,
      WorkspacePanel(
        bridge: bridge,
        machineId: 'a',
        chatId: 1,
        pendingSends: PendingSends(),
      ),
    );
    await tester.tap(find.text('Desktop'));
    await tester.pumpAndSettle();
    expect(find.text('Open a tool'), findsNothing);
    expect(find.text('Desktop'), findsOneWidget);
    expect(find.text('Start desktop'), findsOneWidget);
    expect(bridge.desktopActions, [const api.PhoneDesktopAction.view()]);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Project tools are disabled without a project', (tester) async {
    await surface(
      tester,
      WorkspacePanel(
        bridge: FakeBridge(),
        machineId: 'a',
        chatId: 1,
        pendingSends: PendingSends(),
      ),
    );
    expect(find.text('Open a tool'), findsOneWidget);
    final rows = [
      for (final tool in [
        'Browser',
        'Terminal',
        'Editor',
        'Desktop',
        'Subagents',
      ])
        tester.getTopLeft(find.text(tool)).dy,
    ];
    expect(rows, orderedEquals([...rows]..sort()));
    expect(find.text('Pick a project first'), findsNWidgets(2));
    await tester.tap(find.text('Terminal'));
    await tester.pump(const Duration(milliseconds: 200));
    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    expect(find.text('Open Terminal (full host access)'), findsNothing);
    await tester.tap(find.text('Editor'));
    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    expect(find.byTooltip('Open file'), findsNothing);
    expect(find.text('Open a tool'), findsOneWidget);
    expect(find.byTooltip('More'), findsNothing);
  });

  testWidgets('Explorer opens below the tabs, not in a sheet', (tester) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Editor'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    expect(find.byType(BottomSheet), findsNothing);
    expect(tester.getTopLeft(find.text('main.dart')).dy, greaterThan(52));
    expect(tester.getTopLeft(find.text('main.dart')).dy, lessThan(260));
    await tester.tap(find.text('main.dart'));
    await tester.pumpAndSettle();
    expect(find.text('original'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Tools opens independent terminals and real browser tabs', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Terminal'));
    await tester.pumpAndSettle();
    await _startTerminal(tester);
    await tester.tap(find.byTooltip('Tools, 1 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New terminal'));
    await tester.pumpAndSettle();
    expect(find.text('Terminal 2'), findsOneWidget);
    await _startTerminal(tester);
    expect(bridge.starts.toSet(), hasLength(2));
    await tester.tap(find.byTooltip('Tools, 2 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New browser'));
    await tester.pumpAndSettle();
    bridge.browser.add(api.PhoneBrowserUpdate.view(view: bridge.browserView));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Tools, 3 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New browser'));
    await tester.pumpAndSettle();
    expect(bridge.browserInputs, contains((api.PhoneBrowserAction.newTab, '')));
    await tester.tap(find.byTooltip('Tools, 4 open'));
    await tester.pumpAndSettle();
    expect(find.text('New tab'), findsNWidgets(2));
    await tester.tap(find.text('New tab').first);
    await tester.pumpAndSettle();
    expect(bridge.browserInputs.last, (api.PhoneBrowserAction.selectTab, '1'));
    await tester.tap(find.byTooltip('Tools, 4 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Close New tab').last);
    await tester.pumpAndSettle();
    expect(bridge.browserInputs.last, (api.PhoneBrowserAction.closeTab, '2'));
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Code highlighting keeps exact text and IME composition', (
    tester,
  ) async {
    final controller = CodeController(
      path: 'pipeline.py',
      text: 'from statistics import mean\n# comment\nsamples = 12',
    );
    addTearDown(controller.dispose);
    await surface(tester, Scaffold(body: TextField(controller: controller)));
    final context = tester.element(find.byType(TextField));
    final span = controller.buildTextSpan(
      context: context,
      style: const TextStyle(),
      withComposing: true,
    );
    expect(span.toPlainText(), controller.text);
    expect(
      span.children!.whereType<TextSpan>().any(
        (span) => span.text == 'from' && span.style?.color != null,
      ),
      isTrue,
    );
    controller.value = controller.value.copyWith(
      composing: const TextRange(start: 0, end: 4),
    );
    final composing = controller.buildTextSpan(
      context: context,
      style: const TextStyle(),
      withComposing: true,
    );
    expect(composing.toPlainText(), controller.text);
    expect(
      composing.children!.whereType<TextSpan>().any(
        (span) => span.style?.decoration == TextDecoration.underline,
      ),
      isTrue,
    );
  });

  testWidgets('Branch picker confirms selection and protects unsaved files', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await _openEditor(tester, bridge);
    await tester.tap(find.byTooltip('Tools, 1 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New editor'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Branch / worktree'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('feature'));
    await tester.pumpAndSettle();
    expect(find.text('Switch to feature?'), findsOneWidget);
    expect(bridge.checkouts, isEmpty);
    await tester.tap(find.text('Switch'));
    await tester.pumpAndSettle();
    expect(bridge.checkouts, ['feature']);
    expect(bridge.stashes, [true]);
    await tester.tap(find.byTooltip('Tools, 2 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Editor').first);
    await tester.pumpAndSettle();
    expect(find.text('original'), findsNothing);
    bridge.source = 'new checkout';
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('main.dart'));
    await tester.pumpAndSettle();
    expect(find.text('new checkout'), findsOneWidget);
    expect(bridge.openedFiles, ['main.dart', 'main.dart']);
    await tester.enterText(find.byType(TextField), 'unsaved');
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Branch / worktree'));
    await tester.pumpAndSettle();
    expect(
      find.text(
        'Save or close changed files before switching branch or worktree.',
      ),
      findsOneWidget,
    );
    expect(find.text('unsaved'), findsOneWidget);
    expect(bridge.checkouts, ['feature']);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Working copy lists Agent picks, worktrees and free branches', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await _openEditor(tester, bridge);
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Branch / worktree'));
    await tester.pumpAndSettle();
    expect(find.text('Agent picks'), findsOneWidget);
    expect(find.text('Starts on the current branch'), findsOneWidget);
    expect(find.text('Main checkout'), findsOneWidget);
    expect(find.text('topic'), findsOneWidget);
    expect(find.text('topic · 3 changed'), findsOneWidget);
    expect(find.text('feature'), findsOneWidget);
    expect(find.text('main'), findsOneWidget);

    await tester.enterText(find.byType(TextField).last, 'feat');
    await tester.pump();
    expect(find.text('Agent picks'), findsNothing);
    expect(find.text('Main checkout'), findsNothing);
    expect(find.text('feature'), findsOneWidget);

    await tester.tap(find.byType(Switch).last);
    await tester.pump();
    await tester.tap(find.text('feature'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Switch'));
    await tester.pumpAndSettle();
    expect(bridge.checkouts, ['feature']);
    expect(bridge.stashes, [false]);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Agent picks in the main checkout clears the pin at once', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await _openEditor(tester, bridge);
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Branch / worktree'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Agent picks'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Switch to'), findsNothing);
    expect(bridge.checkouts, ['Agent picks']);
    expect(find.text('original'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Agent picks from a worktree goes back to the main checkout', (
    tester,
  ) async {
    final bridge = ToolsBridge()
      ..checkoutPath = '/project/.kanto/worktrees/topic';
    await _openEditor(tester, bridge);
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Branch / worktree'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Agent picks'));
    await tester.pumpAndSettle();
    expect(find.text('Switch to Main checkout?'), findsOneWidget);
    expect(bridge.checkouts, isEmpty);
    await tester.tap(find.text('Switch'));
    await tester.pumpAndSettle();
    expect(bridge.checkouts, ['Agent picks']);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Agent picks and the open worktree are never both current', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await _openEditor(tester, bridge);
    VoidCallback? tapOf(String title) =>
        tester.widget<ToolRow>(find.widgetWithText(ToolRow, title)).onTap;
    Future<void> openPicker() async {
      await tester.tap(find.byTooltip('Open file'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Branch / worktree'));
      await tester.pumpAndSettle();
    }

    await openPicker();
    expect(tapOf('Agent picks'), isNotNull);
    expect(tapOf('Main checkout'), isNull);
    tester.state<NavigatorState>(find.byType(Navigator).last).pop();
    await tester.pumpAndSettle();

    bridge.agentPicks = true;
    await openPicker();
    expect(tapOf('Agent picks'), isNull);
    expect(tapOf('Main checkout'), isNotNull);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets(
    'Browser audio uses PCM output and stops when the tool is hidden',
    (tester) async {
      const channel = MethodChannel('bot.kanto.flutter/browser_audio');
      final calls = <MethodCall>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, (
        call,
      ) async {
        calls.add(call);
        return null;
      });
      addTearDown(
        () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          channel,
          null,
        ),
      );
      final bridge = ToolsBridge();
      await workspace(tester, bridge);
      await tester.tap(find.text('Browser'));
      await tester.pumpAndSettle();
      bridge.browser.add(
        api.PhoneBrowserUpdate.view(
          view: api.PhoneBrowserView(
            session: BigInt.from(41),
            revision: BigInt.one,
            viewportWidth: 1280,
            viewportHeight: 800,
            url: 'https://example.com',
            title: 'Example',
            tabs: const [],
            lease: Uint8List(16),
          ),
        ),
      );
      await tester.pump();
      await tester.pump();
      expect(find.text('Unmute'), findsNothing);
      await tester.tap(find.byTooltip('More'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Page keyboard'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Esc'));
      await tester.pump();
      expect(calls.map((call) => call.method), isNot(contains('start')));
      bridge.browser.add(
        const api.PhoneBrowserUpdate.audio(
          data: 'AAAAAA==',
          sampleRate: 48000,
          channels: 2,
        ),
      );
      await tester.pump();
      await tester.pump();
      expect(
        calls.map((call) => call.method),
        containsAllInOrder(['start', 'push']),
      );
      await tester.tap(find.byTooltip('Tools, 1 open'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      await tester.tap(find.text('New editor'));
      await tester.pump();
      expect(calls.last.method, 'stop');
      await tester.pumpWidget(const SizedBox());
      await bridge.browser.close();
    },
  );

  testWidgets('Tools has the four phone tools and a dismissible sheet', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    expect(find.text('Open a tool'), findsOneWidget);
    expect(find.text('Browser'), findsOneWidget);
    expect(find.text('Terminal'), findsOneWidget);
    expect(find.text('Editor'), findsOneWidget);
    expect(find.text('Subagents'), findsOneWidget);
    expect(find.text('Workflows'), findsNothing);
    final label = tester.element(find.text('Open a tool'));
    expect(DefaultTextStyle.of(label).style.fontFamily, 'Phone Sans');
    await tester.tap(find.text('Browser'));
    await tester.pumpAndSettle();
    bridge.browser.add(api.PhoneBrowserUpdate.view(view: bridge.browserView));
    await tester.pumpAndSettle();
    // A new tab is ready to type into.
    final address = tester.widget<TextField>(find.byType(TextField).first);
    expect(address.focusNode?.hasFocus, isTrue);
    await tester.tap(find.byTooltip('Tools, 1 open'));
    await tester.pumpAndSettle();
    expect(find.text('New tab'), findsOneWidget);
    expect(find.bySemanticsLabel('Open a new tool'), findsOneWidget);
    await tester.tapAt(const Offset(195, 20));
    await tester.pumpAndSettle();
    expect(find.text('New tab'), findsNothing);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Subagents greys out with a reason until the chat has one', (
    tester,
  ) async {
    final bridge = ToolsBridge()..phoneWorkers = const [];
    await workspace(tester, bridge);
    expect(find.text('No subagents in this chat'), findsOneWidget);
    await tester.tap(find.text('Subagents'));
    await tester.pumpAndSettle();
    expect(find.text('Open a tool'), findsOneWidget);
    expect(find.byTooltip('Back to chat'), findsNWidgets(2));
    // The bar keeps the tools slot with nothing open.
    await tester.tap(find.byTooltip('Tools'));
    await tester.pumpAndSettle();
    expect(find.text('New browser'), findsOneWidget);
    expect(find.text('New desktop'), findsOneWidget);
    await tester.tapAt(const Offset(195, 20));
    await tester.pumpAndSettle();

    bridge.phoneWorkers = const [
      api.PhoneWorker(
        runId: 'first-worker',
        chatId: 9,
        name: 'Sol',
        assignment: 'Verify tests',
        status: api.PhoneWorkerStatus.running,
        active: true,
      ),
    ];
    bridge.machineUpdates.add(const api.MachineUpdate.workersChanged(chatId: 1));
    await tester.pumpAndSettle();
    expect(find.text('No subagents in this chat'), findsNothing);
    // A working row's spinner never stops; pump past the motion instead.
    Future<void> settleWorking() async {
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 500));
    }

    await tester.tap(find.text('Subagents'));
    await settleWorking();
    expect(find.text('Verify tests'), findsOneWidget);
    expect(find.text('Working'), findsOneWidget);
    // A working row stops from the list, without opening it.
    await tester.tap(find.byTooltip('Stop Sol'));
    await settleWorking();
    expect(bridge.stoppedRuns, ['first-worker']);
    expect(find.text('Verify tests'), findsOneWidget);
    // An open list is not offered again; tools you start still are.
    await tester.tap(find.byTooltip('Tools, 1 open'));
    await settleWorking();
    expect(find.text('Tools'), findsOneWidget);
    // The page title and the open row; no third row offers it again.
    expect(find.text('Subagents'), findsNWidgets(2));
    expect(find.byTooltip('Close Subagents'), findsOneWidget);
    expect(find.text('New browser'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('A sideways swipe past a third closes a tool; More closes too', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Terminal'));
    await tester.pumpAndSettle();
    expect(find.text('Full access'), findsNothing);
    await tester.tap(find.byTooltip('Tools, 1 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Subagents').last);
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Tools, 2 open'));
    await tester.pumpAndSettle();
    // A short drag springs back.
    await tester.drag(find.text('Terminal').first, const Offset(-60, 0));
    await tester.pumpAndSettle();
    expect(find.byTooltip('Close Terminal'), findsOneWidget);
    await tester.drag(find.text('Terminal').first, const Offset(-200, 0));
    await tester.pumpAndSettle();
    expect(find.byTooltip('Close Terminal'), findsNothing);
    expect(find.byTooltip('Close Subagents'), findsOneWidget);
    await tester.tapAt(const Offset(195, 20));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('More'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Close Subagents'));
    await tester.pumpAndSettle();
    expect(find.text('Open a tool'), findsOneWidget);
    expect(find.byTooltip('More'), findsNothing);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Editor retains text across switching and saves exact text', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Editor'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('main.dart'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'changed\n日本語');
    await tester.tap(find.byTooltip('Tools, 1 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Subagents').last);
    await tester.pumpAndSettle();
    expect(find.text('Verify tests'), findsOneWidget);
    // A finished run sits under Previous with its count; no status word.
    expect(find.text('Previous'), findsOneWidget);
    expect(find.text('Working'), findsNothing);
    expect(find.text('Done'), findsNothing);
    await tester.tap(find.byTooltip('Tools, 2 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Editor').first);
    await tester.pumpAndSettle();
    expect(find.text('changed\n日本語'), findsOneWidget);
    final source = tester.widget<TextField>(find.byType(TextField));
    expect(source.style?.fontFamily, 'Phone Mono');
    expect(source.style?.fontSize, 12);
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(bridge.fileSaves.single, (
      'a',
      1,
      const api.PhoneFile(
        directoryId: 'project',
        path: 'main.dart',
        revision: 'revision',
        content: 'changed\n日本語',
      ),
    ));
    expect(bridge.fileRevision, 'revision-next');
    expect(find.text('Save'), findsNothing);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Subagents keep their rows while a read retries quietly', (
    tester,
  ) async {
    final bridge = ToolsBridge()..rootWorkerChatId = 1;
    await workspace(tester, bridge, chatId: 8);
    await tester.tap(find.text('Subagents'));
    await tester.pumpAndSettle();
    expect(find.text('Verify tests'), findsOneWidget);

    bridge.failWorkerRead = true;
    bridge.machineUpdates.add(const api.MachineUpdate.workersChanged(chatId: 1));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pump();
    // The panel's own read decides whether Subagents can open.
    expect(bridge.workerReads, 3);
    expect(find.text('Verify tests'), findsOneWidget);
    expect(find.textContaining('Private worker read detail'), findsNothing);

    bridge.failWorkerRead = false;
    bridge.phoneWorkers = [];
    await tester.pump(const Duration(seconds: 2));
    await tester.pump();
    expect(find.text('Verify tests'), findsNothing);
    expect(find.text('No subagents in this chat'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('Subagents follow a worker chat when it starts its own run', (
    tester,
  ) async {
    final bridge = ToolsBridge()..rootWorkerChatId = 1;
    await workspace(tester, bridge, chatId: 8);
    await tester.tap(find.text('Subagents'));
    await tester.pumpAndSettle();
    expect(find.text('Verify tests'), findsOneWidget);

    bridge
      ..rootWorkerChatId = 8
      ..phoneWorkers = const [
        api.PhoneWorker(
          runId: 'new-worker',
          chatId: 9,
          name: 'Sol',
          assignment: 'Check the new run',
          status: api.PhoneWorkerStatus.running,
          active: true,
        ),
      ];
    bridge.machineUpdates.add(
      const api.MachineUpdate.runChanged(
        runId: 'new-root',
        chatId: 8,
        status: 'running',
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pump();
    expect(find.text('Verify tests'), findsNothing);
    expect(find.text('Check the new run'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets(
    'Subagent detail maps status and a rejected Stop can be retried',
    (tester) async {
      final bridge = ToolsBridge()
        ..failStop = true
        ..phoneWorkers = const [
          api.PhoneWorker(
            runId: 'child-run',
            chatId: 8,
            name: 'Sol',
            assignment: 'Verify tests',
            status: api.PhoneWorkerStatus.running,
            active: true,
            error: 'Private worker detail',
          ),
        ];
      await workspace(tester, bridge);
      await tester.tap(find.text('Subagents'));
      await tester.pump();
      await tester.pump();
      bridge.failWorkerRead = true;
      await tester.tap(find.text('Verify tests'));
      await tester.pumpAndSettle();
      expect(find.text('Stop'), findsNothing);
      bridge.failWorkerRead = false;
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();
      expect(find.text('Running'), findsOneWidget);
      expect(find.text('Working'), findsNothing);
      expect(find.textContaining('Private worker detail'), findsNothing);
      expect(find.widgetWithText(OutlinedButton, 'Open conversation'), findsOneWidget);

      final stop = find.widgetWithText(OutlinedButton, 'Stop');
      final toast = find.text("Couldn't stop it.");
      await tester.tap(stop);
      await tester.pumpAndSettle();
      expect(bridge.stoppedRuns, ['child-run']);
      expect(find.textContaining('Private stop detail'), findsNothing);
      expect(toast, findsOneWidget);
      expect(tester.widget<OutlinedButton>(stop).onPressed, isNotNull);

      bridge.failStop = false;
      await dismissBanner(tester);
      await tester.tap(stop);
      await tester.pump();
      await tester.pump();
      expect(bridge.stoppedRuns, ['child-run', 'child-run']);
      expect(toast, findsNothing);
      await tester.pumpWidget(const SizedBox());
    },
  );

  testWidgets('Editor keeps listed files when a refresh needs a retry', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await _openEditor(tester, bridge);
    final reads = bridge.directoryReads;
    bridge.failDirectory = true;
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    expect(bridge.directoryReads, reads + 1);
    expect(find.widgetWithText(ToolRow, 'main.dart'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
    expect(find.textContaining('Private directory'), findsNothing);
    bridge.failDirectory = false;
    bridge.fileName = 'new.dart';
    await tester.pump(const Duration(milliseconds: 500));
    await tester.pump();
    expect(find.text('new.dart'), findsOneWidget);
    expect(bridge.directoryReads, reads + 2);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('A refused file open leaves the current file selected', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await _openEditor(tester, bridge);
    bridge.fileName = 'other.dart';
    bridge.failOpen = true;
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('other.dart'));
    await tester.pumpAndSettle();
    expect(bridge.openedFiles, ['main.dart', 'other.dart']);
    expect(find.text('original'), findsOneWidget);
    expect(find.text("Couldn't open the file."), findsOneWidget);
    expect(find.textContaining('Private file'), findsNothing);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('A refused checkout switch leaves the current file open', (
    tester,
  ) async {
    final bridge = ToolsBridge()..failCheckout = true;
    await _openEditor(tester, bridge);
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Branch / worktree'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('feature'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Switch'));
    await tester.pumpAndSettle();
    expect(bridge.checkouts, ['feature']);
    expect(find.text('original'), findsOneWidget);
    expect(find.text("Couldn't switch."), findsOneWidget);
    expect(find.textContaining('Private checkout'), findsNothing);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('An unconfirmed branch switch leaves every editor read-only', (
    tester,
  ) async {
    final bridge = ToolsBridge()..checkoutUnconfirmed = true;
    await _openEditor(tester, bridge);
    await tester.tap(find.byTooltip('Tools, 1 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New editor'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('main.dart'));
    await tester.pumpAndSettle();

    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Branch / worktree'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('feature'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Switch'));
    await tester.pumpAndSettle();
    expect(bridge.checkouts, ['feature']);
    expect(find.byType(TextField), findsNothing);

    await tester.tap(find.byTooltip('Tools, 2 open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Editor').first);
    await tester.pumpAndSettle();
    expect(find.text('original'), findsNothing);
    expect(find.byType(TextField), findsNothing);
    expect(bridge.fileSaves, isEmpty);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Editor keeps unsaved text after a conflict', (tester) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Editor'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Open file'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('main.dart'));
    await tester.pumpAndSettle();
    bridge.fileRevision = 'remote-revision';
    await tester.enterText(find.byType(TextField), 'unsaved');
    await tester.pump();
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(find.text('unsaved'), findsOneWidget);
    expect(find.text('The file changed on the machine.'), findsOneWidget);
    expect(find.text('Read current file'), findsOneWidget);
    await tester.tap(find.text('Read current file'));
    await tester.pumpAndSettle();
    expect(find.text('File on machine'), findsOneWidget);
    expect(find.text('original'), findsOneWidget);
    await tester.tap(find.text('Keep my edits'));
    await tester.pumpAndSettle();
    expect(find.text('unsaved'), findsOneWidget);
    expect(find.text('Save'), findsOneWidget);
    expect(bridge.fileSaves, isEmpty);
    await tester.pumpWidget(const SizedBox());
    await bridge.browser.close();
  });

  testWidgets('Terminal opens at once and sends real key bytes', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await workspace(tester, bridge);
    await tester.tap(find.text('Terminal'));
    await tester.pumpAndSettle();
    expect(find.byType(AlertDialog), findsNothing);
    expect(find.text('Open Terminal (full host access)'), findsNothing);
    expect(bridge.starts, hasLength(1));
    expect(find.bySemanticsLabel('real output'), findsOneWidget);
    expect(find.byType(TerminalScreen), findsOneWidget);
    await tester.tap(find.text('Ctrl C'));
    await tester.pump();
    await tester.tap(find.bySemanticsLabel('↑'));
    await tester.pump();
    expect(bridge.inputs, ['\x03', '\x1b[A']);
    final input = tester.widget<TextField>(find.byType(TextField)).controller!;
    final previousInput = input.text;
    input.text = '${previousInput}dictated line\n';
    await tester.pumpAndSettle();
    expect(bridge.inputs, ['\x03', '\x1b[A']);
    expect(
      tester.widget<TextFormField>(find.byType(TextFormField)).initialValue,
      'dictated line\n',
    );
    await tester.tap(find.text('Paste'));
    await tester.pumpAndSettle();
    expect(bridge.pastes, ['dictated line\n']);
    expect(input.text, previousInput);
    input.text = '${previousInput}single line';
    await tester.pump();
    expect(bridge.pastes, ['dictated line\n', 'single line']);
    tester.view.physicalSize = const Size(390, 500);
    await tester.pump();
    await tester.pump();
    expect(bridge.sizes, isNotEmpty);
    await tester.pumpWidget(const SizedBox());
    await tester.pump();
    expect(bridge.inputs.last, 'close');
    await bridge.browser.close();
  });
}
