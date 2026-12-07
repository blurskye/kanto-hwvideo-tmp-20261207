import 'dart:convert';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/settings/editor_terminal_page.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:kanto/src/settings/storage_data_page.dart';
import 'support/banner.dart';
import 'support/fake_bridge.dart';

Future<void> pump(WidgetTester tester, Widget page) async {
  await tester.pumpWidget(MaterialApp(home: page));
  await tester.pumpAndSettle();
}

class _RetryBridge extends FakeBridge {
  int editorReads = 0;
  int storageReads = 0;
  int vimWrites = 0;

  @override
  Future<String> editorSettings(String machineId) async {
    if (++editorReads == 1) throw StateError('Private editor read');
    return super.editorSettings(machineId);
  }

  @override
  Future<String> saveEditorSettings(String machineId, String value) async {
    vimWrites++;
    return super.saveEditorSettings(machineId, value);
  }

  @override
  Future<String> storageSettings(String machineId) async {
    if (++storageReads == 2) throw StateError('Private storage read');
    return super.storageSettings(machineId);
  }
}

void main() {
  testWidgets(
    'editor retries silently and keeps Vim off when saving is rejected',
    (tester) async {
      final bridge = _RetryBridge()..editorSaveFails = true;
      await tester.pumpWidget(
        MaterialApp(
          home: EditorTerminalPage(bridge: bridge, machineId: 'desk'),
        ),
      );
      await tester.pump();
      expect(bridge.editorReads, 1);
      expect(find.textContaining('Private editor read'), findsNothing);
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      expect(bridge.editorReads, 2);
      await tester.tap(find.byType(Switch));
      await tester.pumpAndSettle();
      expect(bannerWith("Couldn't save the Vim setting."), findsOneWidget);
      expect(find.textContaining('Settings changed elsewhere.'), findsNothing);
      expect(tester.widget<Switch>(find.byType(Switch)).value, isFalse);
      expect(bridge.vimWrites, 1);
      expect(bridge.editorSaves, isEmpty);
    },
  );

  testWidgets(
    'storage keeps readings until a quiet retry supplies new values',
    (tester) async {
      final bridge = _RetryBridge();
      await pump(tester, StorageDataPage(bridge: bridge, machineId: 'desk'));
      final data = jsonDecode(bridge.storageSettingsValue);
      data['usage']['sqlite'] = {
        'bytes': null,
        'explanation': 'Private diagnostic',
      };
      data['usage']['local_files'] = data['usage']['sqlite'];
      data['infrastructure']['vector_kind'] = 'Private index';
      bridge.storageSettingsValue = jsonEncode(data);
      await tester
          .widget<PhoneSettingsDetail>(find.byType(PhoneSettingsDetail))
          .onRefresh!();
      await tester.pump();
      expect(find.text('1.1 MB'), findsOneWidget);
      expect(find.text('Local'), findsOneWidget);
      expect(find.textContaining('Private storage read'), findsNothing);
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      expect(bridge.storageReads, 3);
      expect(find.text('—'), findsNWidgets(3));
      expect(find.textContaining('Private'), findsNothing);
      expect(find.text('/var/lib/kanto/attachments'), findsNothing);
    },
  );

  testWidgets(
    'editor opens without saving and saves a command with separate arguments',
    (tester) async {
      final bridge = FakeBridge();
      await pump(tester, EditorTerminalPage(bridge: bridge, machineId: 'desk'));
      expect(find.text('Built-in editor'), findsOneWidget);
      expect(find.text('System default'), findsOneWidget);
      expect(find.text('Using the default for each language'), findsOneWidget);
      expect(bridge.editorSaves, isEmpty);
      await tester.tap(find.text('External editor'));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byType(TextFormField).at(0),
        '/opt/editor with spaces',
      );
      await tester.enterText(
        find.byType(TextFormField).at(1),
        r'["--wait", "multi\nline", ""]',
      );
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      final saved =
          jsonDecode(bridge.editorSaves.single) as Map<String, dynamic>;
      expect(saved['revision'], 1);
      expect(saved['preferences']['editor']['external_editor'], {
        'executable': '/opt/editor with spaces',
        'arguments': ['--wait', 'multi\nline', ''],
      });
      expect(saved['preferences']['editor']['code_tools'], false);
      expect(find.text('/opt/editor with spaces'), findsOneWidget);
    },
  );

  testWidgets('editor conflict keeps the command draft open', (tester) async {
    final bridge = FakeBridge()..editorSaveFails = true;
    await pump(tester, EditorTerminalPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.text('Shell'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextFormField).first, '/bin/zsh');
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't save."), findsOneWidget);
    expect(find.textContaining('Settings changed elsewhere.'), findsNothing);
    expect(
      tester
          .widget<TextFormField>(find.byType(TextFormField).first)
          .controller!
          .text,
      '/bin/zsh',
    );
    expect(bridge.editorSaves, isEmpty);
  });

  testWidgets('language settings add, validate duplicates and remove', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pump(tester, EditorTerminalPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.text('Add language'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextFormField).at(0), 'rust');
    await tester.enterText(find.byType(TextFormField).at(1), 'rust-analyzer');
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(find.text('rust-analyzer'), findsOneWidget);
    await tester.tap(find.text('Add language'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextFormField).at(0), 'RUST');
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(find.text('That language is already set up.'), findsOneWidget);
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    await tester.tap(find.text('rust'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Remove'));
    await tester.pumpAndSettle();
    expect(find.text('Using the default for each language'), findsOneWidget);
  });

  testWidgets('vim keys save immediately without changing the command', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pump(tester, EditorTerminalPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();
    final editor = jsonDecode(
      bridge.editorSaves.single,
    )['preferences']['editor'];
    expect(editor['vim_mode'], true);
    expect(editor['external_editor'], null);
  });

  testWidgets('storage uses measured values and distinguishes lower bounds', (
    tester,
  ) async {
    await pump(
      tester,
      StorageDataPage(bridge: FakeBridge(), machineId: 'desk'),
    );
    expect(find.text('1.1 MB'), findsOneWidget);
    expect(find.text('At least 256 KB'), findsOneWidget);
    expect(find.text('2 · 512 B'), findsOneWidget);
    expect(find.text('/var/lib/kanto/attachments'), findsNothing);
    expect(find.text('Local'), findsOneWidget);
    expect(
      find.text(
        'Manual cleanup can remove usage snapshots and provider response events older than 30 days.',
      ),
      findsOneWidget,
    );
  });
}
