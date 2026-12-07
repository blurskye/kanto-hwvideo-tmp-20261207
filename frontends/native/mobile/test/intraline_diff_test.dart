import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/diff_view.dart';
import 'package:kanto/src/chat/intraline_diff.dart';
import 'package:kanto/src/rust/api.dart';
import 'package:kanto/src/theme.dart';

void main() {
  String changed(String text, String other) => changedRanges(
    text,
    other,
  ).map((range) => text.substring(range.start, range.end)).join('|');

  test('common edges and separated unchanged words stay unmarked', () {
    expect(changed('limit = 12', 'limit = 24'), '12');
    expect(changed('red + keep + blue', 'tan + keep + gold'), 'red|blue');
    expect(changed('same', 'same'), '');
    expect(changed('abc', 'abc!'), '');
    expect(changed('abc!', 'abc'), '!');
  });

  test('Unicode edges and emoji are not split into invalid UTF-16', () {
    expect(changed('😀 café 日本語', '😀 café 中国語'), '日本');
    expect(changed('x😀z', 'x😃z'), '😀');
  });

  test('syntax colors survive a changed range crossing token boundaries', () {
    const tokens = [
      TextSpan(
        text: 'x = ',
        style: TextStyle(color: Colors.blue),
      ),
      TextSpan(
        text: 'old',
        style: TextStyle(color: Colors.purple),
      ),
      TextSpan(text: '_value'),
    ];
    final spans = emphasizeChanges(
      tokens,
      'x = old_value',
      'x = new_value',
      Colors.red,
    );
    expect(spans.map((span) => span.text).join(), 'x = old_value');
    expect(
      spans
          .where((span) => span.style?.backgroundColor != null)
          .map((span) => span.text)
          .join(),
      'old',
    );
    expect(spans.first.style?.color, Colors.blue);
    expect(spans[1].style?.color, Colors.purple);
  });

  testWidgets('paired replacement rows emphasize only changed text', (
    tester,
  ) async {
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.dark),
        home: const Scaffold(
          body: DiffView(
            file: DiffFile(
              path: 'test.py',
              after: 'limit = 24\nunpaired = 30\n',
              lines: [
                DiffLine(oldLine: 1, kind: 'remove', text: 'limit = 12'),
                DiffLine(newLine: 1, kind: 'add', text: 'limit = 24'),
                DiffLine(newLine: 2, kind: 'add', text: 'unpaired = 30'),
              ],
            ),
          ),
        ),
      ),
    );
    final rows = tester
        .widgetList<SelectableText>(find.byType(SelectableText))
        .toList();
    String marked(SelectableText row) => row.textSpan!.children!
        .whereType<TextSpan>()
        .where((span) => span.style?.backgroundColor != null)
        .map((span) => span.text)
        .join();
    expect(marked(rows[0]), '12');
    expect(marked(rows[1]), '24');
    expect(marked(rows[2]), '');
    expect(tester.takeException(), isNull);
  });
}
