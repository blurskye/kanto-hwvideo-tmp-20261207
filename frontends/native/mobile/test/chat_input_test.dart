import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/composer.dart';
import 'package:kanto/src/chat/message_views.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_preferences.dart';

import 'support/fake_bridge.dart';

/// With [settle] false, only a frame is pumped, for a child that animates
/// for as long as it shows.
Future<void> pumpWithPreferences(
  WidgetTester tester,
  FakeBridge bridge,
  Widget child, {
  bool settle = true,
}) async {
  final preferences = PhonePreferences(bridge);
  await preferences.load();
  await tester.pumpWidget(
    MaterialApp(
      home: PhonePreferencesScope(
        preferences: preferences,
        child: Scaffold(body: child),
      ),
    ),
  );
  if (settle) {
    await tester.pumpAndSettle();
  } else {
    await tester.pump(const Duration(milliseconds: 50));
  }
}

Composer composer(
  TextEditingController text, {
  required bool sendOnEnter,
  required VoidCallback onSend,
}) => Composer(
  text: text,
  running: false,
  stopping: false,
  sending: false,
  onChanged: (_) {},
  onSend: onSend,
  onStop: () {},
  onOpenSheet: null,
  maxFieldHeight: 200,
  sendOnEnter: sendOnEnter,
);

void main() {
  testWidgets('Markdown code uses the bundled mono font', (tester) async {
    await pumpWithPreferences(
      tester,
      FakeBridge()
        ..devicePreferencesValue = phonePreferences(expandReasoning: true),
      const Column(
        children: [
          AssistantMessage(text: '`code`'),
          ThinkingBlock(text: '`code`', streaming: false),
        ],
      ),
    );
    final markdown = tester.widgetList<MarkdownBody>(find.byType(MarkdownBody));
    expect(markdown, hasLength(2));
    for (final body in markdown) {
      expect(body.styleSheet?.code?.fontFamily, 'Phone Mono');
    }
  });

  testWidgets(
    'with Enter sending, the keyboard action sends a message that is written',
    (tester) async {
      final text = TextEditingController(text: 'hello');
      addTearDown(text.dispose);
      var sent = 0;
      await pumpWithPreferences(
        tester,
        FakeBridge(),
        composer(text, sendOnEnter: true, onSend: () => sent++),
      );

      await tester.tap(find.byKey(const ValueKey('composer-field')));
      await tester.pump();
      await tester.testTextInput.receiveAction(TextInputAction.send);
      await tester.pump();

      expect(sent, 1);
    },
  );

  testWidgets(
    'with Enter making a new line, the keyboard action does not send',
    (tester) async {
      final text = TextEditingController(text: 'hello');
      addTearDown(text.dispose);
      var sent = 0;
      await pumpWithPreferences(
        tester,
        FakeBridge(),
        composer(text, sendOnEnter: false, onSend: () => sent++),
      );

      final field = tester.widget<TextField>(
        find.byKey(const ValueKey('composer-field')),
      );
      expect(field.textInputAction, TextInputAction.newline);
      await tester.tap(find.byKey(const ValueKey('composer-field')));
      await tester.pump();
      await tester.testTextInput.receiveAction(TextInputAction.newline);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(sent, 0);
    },
  );

  testWidgets('thinking label follows streaming', (tester) async {
    final bridge = FakeBridge();
    await pumpWithPreferences(
      tester,
      bridge,
      const ThinkingBlock(text: 'weighing the options', streaming: true),
      settle: false,
    );
    expect(find.text('Thinking'), findsOneWidget);
    expect(find.text('Thought'), findsNothing);
    await pumpWithPreferences(
      tester,
      bridge,
      const ThinkingBlock(text: 'weighing the options', streaming: false),
    );
    expect(find.text('Thinking'), findsNothing);
    expect(find.text('Thought'), findsOneWidget);
  });

  testWidgets('the saved reasoning default and the block toggle are separate', (
    tester,
  ) async {
    final bridge = FakeBridge();
    final saved = PhonePreferences(bridge);
    await saved.load();
    await saved.update(
      (current) => current.copyWith(
        expandReasoning: true,
        thinking: api.PhoneThinkingView.compressed,
      ),
    );
    addTearDown(saved.dispose);

    const text = 'weighing the options';
    await pumpWithPreferences(
      tester,
      bridge,
      const ThinkingBlock(text: text, streaming: false),
    );

    expect(find.text(text, findRichText: true), findsOneWidget);
    await tester.tap(find.text('Thought'));
    await tester.pumpAndSettle();
    expect(find.text(text, findRichText: true), findsNothing);

    final reloaded = PhonePreferencesScope.of(
      tester.element(find.byType(ThinkingBlock)),
    );
    await reloaded.update((current) => current.copyWith(expandReasoning: false));
    await tester.pumpAndSettle();
    expect(find.text(text, findRichText: true), findsNothing);
    await tester.tap(find.text('Thought'));
    await tester.pumpAndSettle();
    expect(find.text(text, findRichText: true), findsOneWidget);
    await tester.tap(find.text('Thought'));
    await tester.pumpAndSettle();
    await reloaded.update((current) => current.copyWith(expandReasoning: true));
    await tester.pumpAndSettle();
    expect(find.text(text, findRichText: true), findsOneWidget);
  });

  testWidgets('reasoning opens while running even with the default folded', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pumpWithPreferences(
      tester,
      bridge,
      const ThinkingBlock(text: 'weighing the options', streaming: true),
      settle: false,
    );
    expect(find.byType(SelectableText), findsOneWidget);

    await pumpWithPreferences(
      tester,
      bridge,
      const ThinkingBlock(text: 'weighing the options', streaming: false),
    );
    expect(find.byType(SelectableText), findsNothing);
  });

  testWidgets('copy response is offered only when copy actions are allowed', (
    tester,
  ) async {
    Finder copyAction() => find.byWidgetPredicate(
      (widget) =>
          widget is Semantics && widget.properties.label == 'Copy response',
    );

    await pumpWithPreferences(
      tester,
      FakeBridge()
        ..devicePreferencesValue = phonePreferences(clipboardCopy: false),
      const AssistantMessage(text: 'an answer'),
    );
    expect(copyAction(), findsNothing);

    await pumpWithPreferences(
      tester,
      FakeBridge(),
      const AssistantMessage(text: 'an answer'),
    );
    expect(copyAction(), findsOneWidget);
  });
}
