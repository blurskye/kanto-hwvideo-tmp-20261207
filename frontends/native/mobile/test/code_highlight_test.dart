import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/code_highlight.dart';
import 'package:kanto/src/color_tokens.dart';

void main() {
  const colors = KantoColors.dark;

  test('Python keywords, types, functions and numbers keep exact source', () {
    const source =
        '@dataclass\nclass ResearchConfig:\n    min_samples: int = 12\n\ndef summarize(values):\n    return None';
    final rows = highlightCode(source, 'pipeline.py', colors);
    expect(
      rows.map((row) => TextSpan(children: row).toPlainText()).join('\n'),
      source,
    );
    TextSpan token(String text) =>
        rows.expand((row) => row).firstWhere((span) => span.text == text);
    expect(token('class').style?.color, const Color(0xFFC4A7D5));
    expect(token('ResearchConfig').style?.color, const Color(0xFFC4A7D5));
    expect(token('12').style?.color, colors.warning);
    expect(token('summarize').style?.color, colors.textPrimary);
  });

  test('multiline strings and comments retain their color across rows', () {
    const python = 'text = """first\nreturn 12\nlast"""\nreturn 3';
    final rows = highlightCode(python, 'source.py', colors);
    expect(rows[1].single.text, 'return 12');
    expect(rows[1].single.style?.color, colors.warning);
    expect(rows[3].first.style?.color, const Color(0xFFC4A7D5));
    final rust = highlightCode(
      '/* first\nreturn 12\n*/\nfn run() {}',
      'lib.rs',
      colors,
    );
    expect(rust[1].single.style?.color, colors.textMuted);
    expect(rust[3].first.style?.color, const Color(0xFFC4A7D5));
  });

  test('unknown languages, unicode and empty lines remain intact', () {
    const source = '你好 😀\n\nlast\n';
    final rows = highlightCode(source, 'notes.txt', colors);
    expect(
      rows.map((row) => TextSpan(children: row).toPlainText()).join('\n'),
      source,
    );
    expect(
      rows.expand((row) => row).every((span) => span.style == null),
      isTrue,
    );
  });

  test('JSON property names are distinct from string values', () {
    final rows = highlightCode(
      '{"name": "value", "count": 12}',
      'data.json',
      colors,
    );
    final spans = rows.single;
    expect(
      spans.firstWhere((span) => span.text == '"name"').style?.color,
      const Color(0xFFC4A7D5),
    );
    expect(
      spans.firstWhere((span) => span.text == '"value"').style?.color,
      colors.warning,
    );
  });
}
