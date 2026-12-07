import 'package:flutter/material.dart';

import '../color_tokens.dart';

final _numberStart = RegExp(r'^\d');
final _typeStart = RegExp(r'^[A-Z]');
final _callAfter = RegExp(r'\s*\(');
final _propertyAfter = RegExp(r'\s*:');
final _pythonTokens = RegExp(
  r'''#[^\n]*|\"\"\"[\s\S]*?(?:\"\"\"|$)|'''
      "'''[\\s\\S]*?(?:'''|\$)|"
      r'''\"(?:\\[\s\S]|[^\"\\\n])*\"?|'(?:\\[\s\S]|[^'\\\n])*'?|\b(?:0[xX][\da-fA-F_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?)\b|[A-Za-z_$][\w$]*''',
);
// Match closed character literals before lifetimes and labels.
final _rustTokens = RegExp(
  r'''//[^\n]*|/\*[\s\S]*?(?:\*/|$)|"(?:\\[\s\S]|[^"\\\n])*"?|'(?:\\(?:u\{[\da-fA-F_]+\}|x[\da-fA-F]{2}|[^\n])|[^'\\\n])'|'[A-Za-z_][\w]*|\b(?:0[xX][\da-fA-F_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?)\b|[A-Za-z_$][\w$]*''',
  unicode: true,
);
final _commonTokens = RegExp(
  r'''//[^\n]*|/\*[\s\S]*?(?:\*/|$)|\"(?:\\[\s\S]|[^\"\\\n])*\"?|'(?:\\[\s\S]|[^'\\\n])*'?|`(?:\\[\s\S]|[^`\\])*`?|\b(?:0[xX][\da-fA-F_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?)\b|[A-Za-z_$][\w$]*''',
);

/// Tokenize complete before/after sources so multiline strings and comments
/// keep their color across unchanged and folded rows. Unknown files stay plain.
List<List<TextSpan>> highlightCode(
  String source,
  String path,
  KantoColors colors,
) {
  final extension = path.split('.').last.toLowerCase();
  if (!{
    'py',
    'rs',
    'ts',
    'tsx',
    'js',
    'jsx',
    'json',
    'dart',
  }.contains(extension)) {
    return source.split('\n').map((line) => [TextSpan(text: line)]).toList();
  }
  final python = extension == 'py';
  final json = extension == 'json';
  final purple = colors == KantoColors.dark
      ? const Color(0xFFC4A7D5)
      : const Color(0xFF82519F);
  final keywords = {
    'and',
    'as',
    'assert',
    'async',
    'await',
    'break',
    'case',
    'catch',
    'class',
    'const',
    'continue',
    'def',
    'del',
    'do',
    'else',
    'elif',
    'enum',
    'except',
    'export',
    'extends',
    'false',
    'False',
    'final',
    'finally',
    'fn',
    'for',
    'from',
    'function',
    'if',
    'impl',
    'import',
    'in',
    'interface',
    'is',
    'let',
    'match',
    'mod',
    'mut',
    'new',
    'None',
    'not',
    'null',
    'or',
    'pass',
    'pub',
    'raise',
    'return',
    'self',
    'Self',
    'static',
    'struct',
    'super',
    'switch',
    'throw',
    'trait',
    'true',
    'True',
    'try',
    'type',
    'typeof',
    'use',
    'var',
    'void',
    'where',
    'while',
    'with',
    'yield',
  };
  final tokens = switch (extension) {
    'py' => _pythonTokens,
    'rs' => _rustTokens,
    _ => _commonTokens,
  };
  final rows = <List<TextSpan>>[[]];
  void append(String text, TextStyle? style) {
    final parts = text.split('\n');
    for (var i = 0; i < parts.length; i++) {
      if (i > 0) rows.add([]);
      if (parts[i].isNotEmpty) {
        rows.last.add(TextSpan(text: parts[i], style: style));
      }
    }
  }

  var offset = 0;
  for (final token in tokens.allMatches(source)) {
    append(source.substring(offset, token.start), null);
    final text = token.group(0)!;
    final comment = python
        ? text.startsWith('#')
        : text.startsWith('//') || text.startsWith('/*');
    final string =
        text.startsWith('"') ||
        text.startsWith('`') ||
        (text.startsWith("'") &&
            (extension != 'rs' || text.endsWith("'")));
    final number = _numberStart.hasMatch(text);
    final function = !json && _callAfter.matchAsPrefix(source, token.end) != null;
    final type = !json && _typeStart.hasMatch(text);
    final property =
        json && string && _propertyAfter.matchAsPrefix(source, token.end) != null;
    append(
      text,
      TextStyle(
        color: comment
            ? colors.textMuted
            : property || keywords.contains(text) || type
            ? purple
            : string || number
            ? colors.warning
            : function
            ? colors.textPrimary
            : null,
        fontWeight: function && !keywords.contains(text)
            ? FontWeight.w500
            : null,
      ),
    );
    offset = token.end;
  }
  append(source.substring(offset), null);
  return rows;
}
