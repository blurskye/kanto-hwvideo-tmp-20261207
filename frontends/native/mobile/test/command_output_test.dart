import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/color_tokens.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/workspace/command_output.dart';
import 'package:kanto/src/workspace/tool_style.dart';
import 'package:kanto/src/workspace/workspace_panel.dart';

import 'support/phone_tools_fixture.dart';

final _job = 'job-${'0' * 31}7';
final CommandJob _pytest = (id: _job, command: 'pytest');
const _gone = 'The output of this command is no longer available.';

/// Still motion, so a running command's cursor doesn't keep frames coming.
Widget _still(Widget child) => Builder(
  builder: (context) => MediaQuery(
    data: MediaQuery.of(context).copyWith(disableAnimations: true),
    child: child,
  ),
);

Future<ToolsBridge> _output(WidgetTester tester) async {
  final bridge = ToolsBridge();
  await surface(
    tester,
    _still(
      Scaffold(
        body: PhoneCommandOutput(
          bridge: bridge,
          machineId: 'a',
          chatId: 1,
          job: _pytest,
        ),
      ),
    ),
  );
  return bridge;
}

api.PhoneJobOutputUpdate _frame(
  String text,
  int offset, {
  bool running = true,
  int? exit,
}) => api.PhoneJobOutputUpdate.output(
  nextOffset: offset,
  running: running,
  exitCode: exit,
  text: text,
);

String _shown(WidgetTester tester) => tester
    .widget<Text>(find.byType(Text).last)
    .textSpan!
    .toPlainText(includePlaceholders: false);

/// A stream event lands in pump's last microtask flush, after its frame when
/// nothing else asked for one (the cursor is still), so a second pump draws it.
Future<void> _deliver(WidgetTester tester) async {
  await tester.pump();
  await tester.pump();
}

/// The span that drew one printed line.
TextSpan _line(WidgetTester tester, String text) {
  TextSpan? found;
  tester.widget<Text>(find.byType(Text).last).textSpan!.visitChildren((span) {
    if (span is TextSpan && span.text == text) found = span;
    return found == null;
  });
  return found!;
}

void main() {
  testWidgets('the command, what it printed, then the prompt once it ends', (
    tester,
  ) async {
    final bridge = await _output(tester);
    expect(bridge.jobOutputReads.single, (jobId: _job, afterOffset: null));
    expect(_shown(tester), '\$ pytest\n');

    bridge.jobOutput!.add(_frame('collected 3 items\n', 18));
    await _deliver(tester);
    expect(_shown(tester), '\$ pytest\ncollected 3 items\n');

    bridge.jobOutput!.add(
      _frame('2 passed, 1 failed\n^C\n', 40, running: false, exit: 130),
    );
    await bridge.jobOutput!.close();
    await _deliver(tester);
    expect(
      _shown(tester),
      '\$ pytest\ncollected 3 items\n2 passed, 1 failed\n^C\n\$ ',
    );
    final colors = KantoColors.of(tester.element(find.byType(Text).last));
    expect(_line(tester, '2 passed, 1 failed\n').style?.color, colors.danger);
    expect(_line(tester, '^C\n').style?.color, colors.textMuted);
    expect(_line(tester, 'collected 3 items\n').style, isNull);
    expect(find.bySemanticsLabel(RegExp(r'^Output of pytest')), findsOneWidget);

    await tester.pump(const Duration(seconds: 20));
    expect(bridge.jobOutputReads, hasLength(1));
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('a dropped read goes on from where it stopped', (tester) async {
    final bridge = await _output(tester);
    bridge.jobOutput!.add(_frame('step 1\n', 7));
    await _deliver(tester);
    bridge.jobOutput!.add(
      const api.PhoneJobOutputUpdate.error(message: 'private detail'),
    );
    await _deliver(tester);
    expect(find.textContaining('private detail'), findsNothing);
    expect(find.text(_gone), findsNothing);
    await tester.pump(const Duration(seconds: 2));
    expect(bridge.jobOutputReads.last, (jobId: _job, afterOffset: 7));
    bridge.jobOutput!.add(_frame('step 2\n', 14));
    await _deliver(tester);
    expect(_shown(tester), '\$ pytest\nstep 1\nstep 2\n');
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets("output it can't read is gone until a read works", (
    tester,
  ) async {
    final bridge = await _output(tester);
    bridge.jobOutput!.addError(StateError('private detail'));
    await _deliver(tester);
    expect(find.text(_gone), findsOneWidget);
    await tester.pump(const Duration(seconds: 2));
    expect(bridge.jobOutputReads, hasLength(2));
    expect(bridge.jobOutputReads.last.afterOffset, isNull);
    bridge.jobOutput!.add(_frame('ok\n', 3));
    await _deliver(tester);
    expect(find.text(_gone), findsNothing);
    expect(_shown(tester), '\$ pytest\nok\n');
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('Ctrl+C stops a running command; a refused stop says so', (
    tester,
  ) async {
    final bridge = await _output(tester);
    Future<void> ctrlC() async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pump();
    }

    await ctrlC();
    expect(bridge.stoppedJobs, [_job]);
    bridge.refuseStopJob = true;
    await ctrlC();
    expect(find.text("Couldn't stop the command."), findsOneWidget);
    expect(find.textContaining('private detail'), findsNothing);

    bridge.jobOutput!.add(_frame('^C\n', 3, running: false, exit: 130));
    await _deliver(tester);
    bridge.refuseStopJob = false;
    await ctrlC();
    expect(bridge.stoppedJobs, [_job]);
    await tester.pump(const Duration(seconds: 4));
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('a background command opens as its own tab, named for it', (
    tester,
  ) async {
    final bridge = ToolsBridge();
    await surface(
      tester,
      _still(
        WorkspacePanel(
          bridge: bridge,
          machineId: 'a',
          chatId: 1,
          pendingSends: PendingSends(),
          job: _pytest,
        ),
      ),
    );
    expect(find.widgetWithText(ToolTitle, 'pytest'), findsOneWidget);
    expect(find.byType(PhoneCommandOutput), findsOneWidget);
    expect(bridge.jobOutputReads.single.jobId, _job);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('New tab never offers Output', (tester) async {
    await workspace(tester, ToolsBridge());
    expect(find.text('Browser'), findsWidgets);
    expect(find.text('Output'), findsNothing);
  });
}
