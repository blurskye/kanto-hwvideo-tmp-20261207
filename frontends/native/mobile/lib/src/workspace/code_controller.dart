import 'package:flutter/material.dart';

enum CodeLanguage {
  python('Python', hashComments: true),
  rust('Rust'),
  dart('Dart'),
  javascript('JavaScript'),
  typescript('TypeScript'),
  json('JSON'),
  yaml('YAML', hashComments: true),
  css('CSS'),
  shell('Shell', hashComments: true),
  markdown('Markdown', highlight: false),
  html('HTML', highlight: false),
  plain('Plain text', highlight: false);

  const CodeLanguage(
    this.label, {
    this.highlight = true,
    this.hashComments = false,
  });

  final String label;
  final bool highlight;
  final bool hashComments;

  static CodeLanguage forPath(String path) {
    final name = path.split('/').last;
    final dot = name.lastIndexOf('.');
    if (dot <= 0) return plain;
    return switch (name.substring(dot + 1).toLowerCase()) {
      'py' => python,
      'rs' => rust,
      'dart' => dart,
      'js' || 'jsx' => javascript,
      'ts' || 'tsx' => typescript,
      'json' => json,
      'yaml' || 'yml' => yaml,
      'css' => css,
      'sh' => shell,
      'md' => markdown,
      'html' => html,
      _ => plain,
    };
  }
}

/// Small lexical highlighting for editable source; IME ranges stay owned by Flutter.
class CodeController extends TextEditingController {
  CodeController({required String text, required String path})
    : language = CodeLanguage.forPath(path),
      super(text: text);
  final CodeLanguage language;
  // Large files remain editable without synchronously building thousands of spans.
  static const _highlightLimit = 64 * 1024;
  static final _word = RegExp(r'@[\w.]+|\d+(?:\.\d+)?|[A-Za-z_]\w*');
  static final _call = RegExp(r'\s*\(');
  static final _rustLifetime = RegExp(
    r"'[_\p{XID_Start}]\p{XID_Continue}*",
    unicode: true,
  );
  static const _keywords = {
    'as',
    'async',
    'await',
    'break',
    'case',
    'catch',
    'class',
    'const',
    'continue',
    'def',
    'default',
    'else',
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
    'if',
    'impl',
    'import',
    'in',
    'interface',
    'is',
    'let',
    'match',
    'mod',
    'new',
    'None',
    'null',
    'of',
    'pass',
    'private',
    'pub',
    'public',
    'raise',
    'return',
    'self',
    'static',
    'struct',
    'super',
    'switch',
    'this',
    'throw',
    'trait',
    'true',
    'True',
    'try',
    'type',
    'use',
    'var',
    'void',
    'while',
    'with',
    'yield',
  };

  @override
  TextSpan buildTextSpan({
    required BuildContext context,
    TextStyle? style,
    required bool withComposing,
  }) {
    if (withComposing &&
        value.isComposingRangeValid &&
        !value.composing.isCollapsed) {
      return super.buildTextSpan(
        context: context,
        style: style,
        withComposing: withComposing,
      );
    }
    if (text.length > _highlightLimit || !language.highlight) {
      return TextSpan(text: text, style: style);
    }
    final dark = Theme.of(context).brightness == Brightness.dark;
    final purple = dark ? const Color(0xffc5a5d5) : const Color(0xff795da3);
    final orange = dark ? const Color(0xffce9178) : const Color(0xffa31515);
    final green = dark ? const Color(0xff6a9955) : const Color(0xff008000);
    final blue = dark ? const Color(0xff569cd6) : const Color(0xff0000ff);
    final number = dark ? const Color(0xffd7ba7d) : const Color(0xff098658);
    final function = dark ? const Color(0xffdcdcaa) : const Color(0xff795e26);
    final bracket = dark ? const Color(0xffffff00) : const Color(0xff0431fa);
    final spans = <TextSpan>[];
    final hashComments = language.hashComments;
    final slashComments = !hashComments && language != CodeLanguage.json;
    var plain = 0;
    var start = 0;
    while (start < text.length) {
      final first = text[start];
      var end = start + 1;
      Color? color;
      if ((hashComments && first == '#') ||
          (slashComments && text.startsWith('//', start))) {
        final newline = text.indexOf('\n', end);
        end = newline == -1 ? text.length : newline;
        color = green;
      } else if (slashComments && text.startsWith('/*', start)) {
        final close = text.indexOf('*/', start + 2);
        end = close == -1 ? text.length : close + 2;
        color = green;
      } else if (language == CodeLanguage.rust && first == "'") {
        final lifetime = _rustLifetime.matchAsPrefix(text, start);
        if (lifetime != null && !text.startsWith("'", lifetime.end)) {
          end = lifetime.end;
        } else {
          end = _stringEnd(text, start, first);
          color = orange;
        }
      } else if (first == '"' || first == "'" || first == '`') {
        final triple = first * 3;
        final delimiter = first != '`' && text.startsWith(triple, start)
            ? triple
            : first;
        end = _stringEnd(text, start, delimiter);
        color = orange;
      } else if ('()[]{}'.contains(first)) {
        color = bracket;
      } else if (_word.matchAsPrefix(text, start) case final match?) {
        end = match.end;
        final token = match[0]!;
        if (first == '@') {
          color = blue;
        } else if ('0123456789'.contains(first)) {
          color = number;
        } else if (_keywords.contains(token)) {
          color = purple;
        } else if (_call.matchAsPrefix(text, end) != null) {
          color = function;
        }
      }
      if (color != null) {
        if (plain < start) {
          spans.add(TextSpan(text: text.substring(plain, start)));
        }
        spans.add(
          TextSpan(
            text: text.substring(start, end),
            style: TextStyle(color: color),
          ),
        );
        plain = end;
      }
      start = end;
    }
    if (plain < text.length) spans.add(TextSpan(text: text.substring(plain)));
    return TextSpan(style: style, children: spans);
  }

  static int _stringEnd(String text, int start, String delimiter) {
    var index = start + delimiter.length;
    while (index < text.length) {
      if (text.startsWith(delimiter, index)) return index + delimiter.length;
      if (text.codeUnitAt(index) == 0x5c) {
        index += 2;
      } else {
        index++;
      }
    }
    return text.length;
  }
}
