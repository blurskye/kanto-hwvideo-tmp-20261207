import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/script_card.dart';
import 'package:kanto/src/rust/api.dart';
import 'package:kanto/src/sidebar/sidebar_parts.dart' show WorkEnd, WorkMark;
import 'package:kanto/src/theme.dart';

import 'support/script_fixture.dart';

void main() {
  testWidgets('script code copy keeps clipboard and feedback', (tester) async {
    String? copied;
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (call) async {
        if (call.method == 'Clipboard.setData') {
          copied = call.arguments['text'] as String;
        }
        return null;
      },
    );
    addTearDown(
      () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        null,
      ),
    );
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SingleChildScrollView(
            child: ScriptCard(
              script: recordedScript,
              expanded: true,
              onToggle: () {},
            ),
          ),
        ),
      ),
    );
    // The enlarged target works away from the small icon, too.
    await tester.tapAt(
      tester.getTopLeft(find.byTooltip('Copy script')) + const Offset(1, 1),
    );
    await tester.pump();
    expect(copied, recordedScript.code);
    expect(find.byTooltip('Copied'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 1600));
    expect(find.byTooltip('Copy script'), findsOneWidget);
  });

  testWidgets('the script head folds and unfolds the code', (tester) async {
    var expanded = true;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SingleChildScrollView(
            child: StatefulBuilder(
              builder: (context, setState) => ScriptCard(
                script: recordedScript,
                expanded: expanded,
                onToggle: () => setState(() => expanded = !expanded),
              ),
            ),
          ),
        ),
      ),
    );
    final code = find.byKey(const ValueKey('script-code-block'));
    expect(code, findsOneWidget);
    expect(find.text('4 calls'), findsOneWidget);
    await tester.tap(find.text('Script'));
    await tester.pumpAndSettle();
    expect(code, findsNothing);
    // The calls and the result stay while the code is folded.
    expect(find.byKey(const ValueKey('script-calls')), findsOneWidget);
    expect(find.byKey(const ValueKey('script-output')), findsOneWidget);
    await tester.tap(find.text('Script'));
    await tester.pumpAndSettle();
    expect(code, findsOneWidget);
  });

  testWidgets('a failed call is marked on its row and opens its error', (
    tester,
  ) async {
    for (final failed in [false, true]) {
      final script = ToolScript(
        code: recordedScript.code,
        output: recordedScript.output,
        recorded: true,
        calls: [
          ScriptCall(
            name: 'file.read',
            target: 'notes',
            failed: failed,
            pending: false,
            error: failed ? 'private call marker' : null,
          ),
        ],
      );
      await tester.pumpWidget(
        MaterialApp(
          theme: kantoTheme(Brightness.light),
          home: Scaffold(
            body: SingleChildScrollView(
              child: ScriptCard(
                script: script,
                expanded: true,
                onToggle: () {},
              ),
            ),
          ),
        ),
      );
      // One quiet marker: no failure count in the head.
      expect(find.text('1 failed'), findsNothing);
      expect(find.text('1 call'), findsOneWidget);
      final mark = tester.widget<WorkMark>(
        find.descendant(
          of: find.byKey(const ValueKey('script-calls')),
          matching: find.byType(WorkMark),
        ),
      );
      expect(mark.end, failed ? WorkEnd.failed : WorkEnd.done);
      expect(find.text('notes'), findsOneWidget);
      expect(find.textContaining('private call marker'), findsNothing);
      expect(find.byTooltip('Copy script'), findsOneWidget);
      expect(find.text('Show all 13 lines'), findsOneWidget);
      if (failed) {
        await tester.tap(find.text('file.read'));
        await tester.pumpAndSettle();
        expect(find.text('private call marker'), findsOneWidget);
      }
    }
  });

  testWidgets('Show all expands the complete recorded output', (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SingleChildScrollView(
            child: ScriptCard(
              script: recordedScript,
              expanded: true,
              onToggle: () {},
            ),
          ),
        ),
      ),
    );
    final output = find.byKey(const ValueKey('script-output'));
    expect(tester.widget<SelectableText>(output).data!.split('\n').length, 8);
    await tester.ensureVisible(find.text('Show all 13 lines'));
    await tester.pump();
    await tester.tap(find.text('Show all 13 lines'));
    await tester.pumpAndSettle();
    expect(tester.widget<SelectableText>(output).data, recordedScript.output);
    expect(find.text('Show less'), findsOneWidget);
  });
}
