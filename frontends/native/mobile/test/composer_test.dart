import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/composer.dart';
import 'package:kanto/src/theme.dart';

Future<void> _pumpComposer(
  WidgetTester tester, {
  required TextEditingController text,
  required bool running,
  required VoidCallback onSend,
  required VoidCallback onStop,
  bool sendOnEnter = false,
  bool sending = false,
  bool hasAttachments = false,
}) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.light),
      home: CallbackShortcuts(
        bindings: {const SingleActivator(LogicalKeyboardKey.escape): onStop},
        child: Scaffold(
          body: Align(
            alignment: Alignment.bottomCenter,
            child: Composer(
              text: text,
              running: running,
              stopping: false,
              sending: sending,
              sendOnEnter: sendOnEnter,
              hasAttachments: hasAttachments,
              onChanged: (_) {},
              onSend: onSend,
              onStop: onStop,
              onOpenSheet: null,
              maxFieldHeight: 264,
            ),
          ),
        ),
      ),
    ),
  );
  await tester.pump();
}

void main() {
  testWidgets('send sends a draft with text', (tester) async {
    var sent = 0;
    await _pumpComposer(
      tester,
      text: TextEditingController(text: 'Hello'),
      running: false,
      onSend: () => sent++,
      onStop: () {},
    );
    await tester.tap(find.byKey(const ValueKey('send-button')));
    await tester.pump();
    expect(sent, 1);
  });

  testWidgets('send does nothing for a blank draft', (tester) async {
    var sent = 0;
    await _pumpComposer(
      tester,
      text: TextEditingController(text: '   '),
      running: false,
      onSend: () => sent++,
      onStop: () {},
    );
    await tester.tap(find.byKey(const ValueKey('send-button')));
    await tester.pump();
    expect(sent, 0);
  });

  testWidgets('send accepts an attachment-only draft', (tester) async {
    var sent = 0;
    final text = TextEditingController();
    addTearDown(text.dispose);
    await _pumpComposer(
      tester,
      text: text,
      running: false,
      hasAttachments: true,
      onSend: () => sent++,
      onStop: () {},
    );
    await tester.tap(find.byKey(const ValueKey('send-button')));
    await tester.pump();
    expect(sent, 1);
  });

  testWidgets('send does nothing while a send is pending', (tester) async {
    var sent = 0;
    await _pumpComposer(
      tester,
      text: TextEditingController(text: 'Hello'),
      running: false,
      sending: true,
      onSend: () => sent++,
      onStop: () {},
    );
    await tester.tap(find.byKey(const ValueKey('send-button')));
    await tester.pump();
    expect(sent, 0);
  });

  testWidgets('stop replaces send while a run is active', (tester) async {
    var stopped = 0;
    await _pumpComposer(
      tester,
      text: TextEditingController(),
      running: true,
      onSend: () {},
      onStop: () => stopped++,
    );
    expect(find.byKey(const ValueKey('send-button')), findsNothing);
    await tester.tap(find.byKey(const ValueKey('stop-button')));
    await tester.pump();
    expect(stopped, 1);
  });
  testWidgets('Enter sends and Shift+Enter stays with the editor', (
    tester,
  ) async {
    var sent = 0;
    final text = TextEditingController(text: 'Hello');
    addTearDown(text.dispose);
    await _pumpComposer(
      tester,
      text: text,
      running: false,
      sendOnEnter: true,
      onSend: () => sent++,
      onStop: () {},
    );
    await tester.showKeyboard(find.byType(TextField));
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    expect(sent, 0);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    expect(sent, 1);
  });

  testWidgets('Ctrl+Enter preference leaves plain Enter for the editor', (
    tester,
  ) async {
    var sent = 0;
    final text = TextEditingController(text: 'Hello');
    addTearDown(text.dispose);
    await _pumpComposer(
      tester,
      text: text,
      running: false,
      onSend: () => sent++,
      onStop: () {},
    );
    await tester.showKeyboard(find.byType(TextField));
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    expect(sent, 0);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    expect(sent, 1);
  });

  testWidgets('Alt+Enter is not consumed or sent', (tester) async {
    var sent = 0;
    final text = TextEditingController(text: '/pl');
    addTearDown(text.dispose);
    await _pumpComposer(
      tester,
      text: text,
      running: false,
      sendOnEnter: true,
      onSend: () => sent++,
      onStop: () {},
    );
    final field = tester.widget<TextField>(find.byType(TextField));
    final focus = tester.widget<Focus>(
      find
          .ancestor(of: find.byType(TextField), matching: find.byType(Focus))
          .first,
    );
    await tester.sendKeyDownEvent(LogicalKeyboardKey.altLeft);
    expect(
      focus.onKeyEvent!(
        field.focusNode!,
        const KeyDownEvent(
          physicalKey: PhysicalKeyboardKey.enter,
          logicalKey: LogicalKeyboardKey.enter,
          timeStamp: Duration.zero,
        ),
      ),
      KeyEventResult.ignored,
    );
    expect(text.text, '/pl');
    text.text = 'Hello';
    await tester.showKeyboard(find.byType(TextField));
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.altLeft);
    expect(sent, 0);
  });

  testWidgets('Ctrl+Tab leaves slash completion alone', (tester) async {
    final text = TextEditingController();
    addTearDown(text.dispose);
    await _pumpComposer(
      tester,
      text: text,
      running: false,
      onSend: () {},
      onStop: () {},
    );
    await tester.enterText(find.byType(TextField), '/pl');
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    expect(text.text, '/pl');
  });

  testWidgets('/plan partial Enter completes and exact Enter sends', (
    tester,
  ) async {
    var sent = 0;
    final text = TextEditingController();
    await _pumpComposer(
      tester,
      text: text,
      running: false,
      sendOnEnter: true,
      onSend: () => sent++,
      onStop: () {},
    );
    await tester.enterText(find.byType(TextField), '/pl');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    expect(text.text, '/plan ');
    expect(sent, 0);
    await tester.enterText(find.byType(TextField), '/plan');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    expect(sent, 1);
  });

  testWidgets('Escape dismisses suggestions before stopping a run', (
    tester,
  ) async {
    var stopped = 0;
    final text = TextEditingController();
    await _pumpComposer(
      tester,
      text: text,
      running: true,
      onSend: () {},
      onStop: () => stopped++,
    );
    await tester.enterText(find.byType(TextField), '/');
    await tester.pump();
    expect(find.text('/plan'), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pump();
    expect(find.text('/plan'), findsNothing);
    expect(text.text, '/');
    expect(stopped, 0);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    expect(stopped, 1);
  });

  testWidgets('tap completes without sending or dropping attachments', (
    tester,
  ) async {
    var sent = 0;
    final text = TextEditingController();
    await _pumpComposer(
      tester,
      text: text,
      running: false,
      hasAttachments: true,
      onSend: () => sent++,
      onStop: () {},
    );
    await tester.enterText(find.byType(TextField), '/p');
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('slash-plan')));
    await tester.pump();
    expect(text.text, '/plan ');
    expect(sent, 0);
    expect(
      tester.widget<Composer>(find.byType(Composer)).hasAttachments,
      isTrue,
    );
    expect(
      tester.widget<TextField>(find.byType(TextField)).focusNode!.hasFocus,
      isTrue,
    );
  });

  testWidgets('arrows select the wired command and Tab completes', (
    tester,
  ) async {
    final text = TextEditingController();
    await _pumpComposer(
      tester,
      text: text,
      running: false,
      onSend: () {},
      onStop: () {},
    );
    await tester.enterText(find.byType(TextField), '/p');
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    expect(text.text, '/plan ');
    expect(text.selection, const TextSelection.collapsed(offset: 6));
  });

  testWidgets('IME keeps its composing text and Enter', (tester) async {
    var sent = 0;
    final text = TextEditingController();
    await _pumpComposer(
      tester,
      text: text,
      running: false,
      sendOnEnter: true,
      onSend: () => sent++,
      onStop: () {},
    );
    await tester.showKeyboard(find.byType(TextField));
    tester.testTextInput.updateEditingValue(
      const TextEditingValue(
        text: '/pl',
        selection: TextSelection.collapsed(offset: 3),
        composing: TextRange(start: 0, end: 3),
      ),
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    expect(sent, 0);
    expect(text.text, '/pl');
    expect(text.value.composing, const TextRange(start: 0, end: 3));
    await tester.testTextInput.receiveAction(TextInputAction.send);
    expect(sent, 0);
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('send-button')));
    expect(sent, 0);
    expect(text.value.composing, const TextRange(start: 0, end: 3));
  });

  testWidgets('normal text keeps newline input and has no suggestions', (
    tester,
  ) async {
    final text = TextEditingController();
    await _pumpComposer(
      tester,
      text: text,
      running: false,
      onSend: () {},
      onStop: () {},
    );
    await tester.enterText(find.byType(TextField), 'Write a plan\n');
    await tester.pump();
    expect(text.text, 'Write a plan\n');
    expect(
      tester.widget<TextField>(find.byType(TextField)).textInputAction,
      TextInputAction.newline,
    );
    expect(find.text('/plan'), findsNothing);
  });
}
