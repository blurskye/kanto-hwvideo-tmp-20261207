import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/color_tokens.dart';

// `flutter test` runs from the package root, so these paths start there.
const _stylesheets = {
  Brightness.light: '../../graphical/shared/src/features/appearance/light.css',
  Brightness.dark: '../../graphical/shared/src/features/appearance/dark.css',
};

/// The `--kanto-<name>: <value>;` declarations of one stylesheet, by name.
Map<String, String> _tokens(String path) {
  final css = File(path).readAsStringSync();
  return {
    for (final match in RegExp(
      r'--kanto-([a-z-]+):\s*([^;]+);',
    ).allMatches(css))
      match.group(1)!: match.group(2)!.trim(),
  };
}

Color _hex(String value) {
  final match = RegExp(r'^#([0-9a-fA-F]{6})$').firstMatch(value);
  if (match == null) fail('Not a #rrggbb color: "$value"');
  return Color(0xFF000000 | int.parse(match.group(1)!, radix: 16));
}

void main() {
  for (final brightness in Brightness.values) {
    test('${brightness.name} tokens match the web stylesheet', () {
      final tokens = _tokens(_stylesheets[brightness]!);
      final colors = brightness == Brightness.dark
          ? KantoColors.dark
          : KantoColors.light;
      final expected = {
        'canvas': colors.canvas,
        'sidebar': colors.sidebar,
        'panel': colors.panel,
        'content': colors.content,
        'raised': colors.raised,
        'input': colors.input,
        'selected': colors.selected,
        'hover': colors.hover,
        'border': colors.border,
        'text-primary': colors.textPrimary,
        'text-secondary': colors.textSecondary,
        'text-muted': colors.textMuted,
        'text-inverse': colors.textInverse,
        'link': colors.link,
        'danger': colors.danger,
        'warning': colors.warning,
        'success': colors.success,
        'diff-add': colors.diffAdd,
        'diff-remove': colors.diffRemove,
        'switch': colors.switchTrack,
      };
      for (final entry in expected.entries) {
        final value = tokens[entry.key];
        expect(value, isNotNull, reason: '--kanto-${entry.key} is missing');
        expect(_hex(value!), entry.value, reason: '--kanto-${entry.key}');
      }
    });
  }
}
