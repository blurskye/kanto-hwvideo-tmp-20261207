import 'dart:convert';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/settings/editor_terminal_page.dart';
import 'package:kanto/src/theme.dart';
import 'support/fake_bridge.dart';

void main() {
  testWidgets('editor disclosure saves code tools without replacing commands', (
    tester,
  ) async {
    const editor = {
      'executable': 'code',
      'arguments': ['--wait'],
    };
    const shell = {
      'executable': '/bin/zsh',
      'arguments': ['-l'],
    };
    const servers = [
      {
        'language': 'rust',
        'server_id': 'rust-analyzer',
        'formatting': true,
        'diagnostics': false,
      },
    ];
    final bridge = FakeBridge()
      ..editorSettingsValue = jsonEncode({
        'revision': 1,
        'preferences': {
          'editor': {
            'vim_mode': false,
            'external_editor': editor,
            'shell': shell,
            'language_servers': servers,
            'code_tools': false,
            'format_after_edits': false,
          },
        },
      });
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.dark),
        home: EditorTerminalPage(bridge: bridge, machineId: 'a'),
      ),
    );
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('More settings'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('More settings'));
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('Language server access'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Language server access'));
    await tester.pumpAndSettle();
    await tester.tap(find.byType(Switch).at(1));
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    final saved = jsonDecode(
      bridge.editorSaves.single,
    )['preferences']['editor'];
    expect(saved['code_tools'], true);
    expect(saved['format_after_edits'], false);
    expect(saved['external_editor'], editor);
    expect(saved['shell'], shell);
    expect(saved['language_servers'], servers);
  });

}
