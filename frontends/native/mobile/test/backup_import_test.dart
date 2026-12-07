import 'dart:convert';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/grabber_sheet.dart';
import 'package:kanto/src/settings/backup_import_page.dart';
import 'package:kanto/src/settings/settings_widgets.dart';

import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';

Future<void> open(WidgetTester tester, FakeBridge bridge) async {
  await tester.pumpWidget(
    MaterialApp(
      theme: autoUpdateGoldenFiles ? kantoTheme(Brightness.dark) : null,
      debugShowCheckedModeBanner: !autoUpdateGoldenFiles,
      home: BackupImportPage(bridge: bridge, machineId: 'desk'),
    ),
  );
  await tester.pumpAndSettle();
}

const _collisionKey = {
  'preview_id': 'preview-one',
  'revision': 7,
  'kind': 'agent_profile',
  'position': 0,
};

class _BackupBridge extends FakeBridge {
  int botReads = 0;
  bool rejectPreview = false;

  @override
  Future<String> backupBots(String machineId) async {
    if (++botReads == 1) throw StateError('private bot read');
    return super.backupBots(machineId);
  }

  @override
  Future<String> exportBackup(String machineId, String request) async {
    await super.exportBackup(machineId, request);
    throw StateError('private export failure');
  }

  @override
  Future<String> previewBackupImport(String machineId, String request) async {
    final preview = await super.previewBackupImport(machineId, request);
    if (rejectPreview) throw StateError('private preview failure');
    final result = jsonDecode(preview) as Map<String, dynamic>;
    result['collisions'] = [
      {'key': _collisionKey, 'name': 'Main', 'copy_name': 'Main (copy)'},
    ];
    return jsonEncode(result);
  }
}

final class _PickedBackup extends PlatformFile {
  @override
  String get name => 'backup.json';
  @override
  int? lengthSync() => 20;
  @override
  Future<int?> length() async => lengthSync();
  @override
  Future<Uint8List> readAsBytes() async =>
      utf8.encode('{"format_version":1,"data":{"agent_profiles":[]}}');
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _BackupPicker extends FilePickerPlatform {
  bool reject = true;

  @override
  Future<List<PlatformFile>> pickFiles({
    String? dialogTitle,
    String? initialDirectory,
    FileType type = FileType.any,
    List<String>? allowedExtensions,
    Function(FilePickerStatus)? onFileLoading,
    int compressionQuality = 0,
    AndroidOptions androidOptions = const AndroidOptions(),
    DarwinOptions darwinOptions = const DarwinOptions(),
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) async {
    if (reject) throw StateError('private file failure');
    return [_PickedBackup()];
  }
}

void main() {
  if (autoUpdateGoldenFiles) setUpAll(loadPhoneFonts);
  testWidgets(
    'portable transfer offers supported scopes without exporting on open',
    (tester) async {
      final bridge = FakeBridge();
      await open(tester, bridge);
      expect(find.text('Import & export'), findsOneWidget);
      expect(find.text('Agent profiles'), findsOneWidget);
      expect(find.text('Export file'), findsOneWidget);
      expect(find.text('From a Kanto export file'), findsOneWidget);
      expect(find.textContaining("This isn't a full restore."), findsNothing);
      expect(bridge.backupExports, isEmpty);
      expect(bridge.backupImports, isEmpty);
      await tester.tap(find.text('Agent profiles'));
      await tester.pumpAndSettle();
      expect(find.text('Bot chats'), findsOneWidget);
      expect(find.text('Keyboard shortcuts'), findsOneWidget);
    },
  );

  testWidgets('bot chat export requires a real owned bot selection', (
    tester,
  ) async {
    if (autoUpdateGoldenFiles) {
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
    }
    final bridge = _BackupBridge();
    await open(tester, bridge);
    expect(find.textContaining('private bot read'), findsNothing);
    expect(find.text('Try again'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    expect(bridge.botReads, 2);
    await tester.tap(find.text('Agent profiles'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Bot chats').last);
    await tester.pumpAndSettle();
    Finder exportRow() => find.widgetWithText(PhoneAddRow, 'Export file');
    expect(tester.widget<PhoneAddRow>(exportRow()).onTap, isNull);
    await tester.tap(find.text('Choose a bot'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('My bot').last);
    await tester.pumpAndSettle();
    expect(tester.widget<PhoneAddRow>(exportRow()).onTap, isNotNull);
    await tester.tap(exportRow());
    await tester.pumpAndSettle();
    expect(find.text("Couldn't create the export."), findsOneWidget);
    expect(find.textContaining('private export failure'), findsNothing);
    expect(find.text('My bot'), findsOneWidget);
    if (autoUpdateGoldenFiles) {
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/capture_backup_export.png'),
      );
    }
    expect(jsonDecode(bridge.backupExports.single)['scope'], {
      'bot_transcripts': {'bot_id': 'bot-one'},
    });
  });

  testWidgets('import does not preview or apply before choosing a file', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await open(tester, bridge);
    await tester.tap(find.text('From a Kanto export file'));
    await tester.pumpAndSettle();
    expect(find.byType(PhoneSheetTitle), findsOneWidget);
    expect(find.text('File'), findsOneWidget);
    expect(find.text('Choose file'), findsOneWidget);
    expect(find.text('No file chosen'), findsOneWidget);
    expect(
      tester
          .widget<PhoneSheetAction>(
            find.widgetWithText(PhoneSheetAction, 'Preview'),
          )
          .onPressed,
      isNull,
    );
    expect(bridge.backupPreviews, isEmpty);
    expect(bridge.backupImports, isEmpty);
    // A tap outside closes the sheet; it has no Cancel or close button.
    expect(find.text('Cancel'), findsNothing);
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(find.byType(PhoneSheetTitle), findsNothing);
    expect(find.text('Import finished.'), findsNothing);
  });

  testWidgets(
    'import gives one local message and never repeats an uncertain apply',
    (tester) async {
      final original = FilePickerPlatform.instance;
      final picker = _BackupPicker();
      FilePickerPlatform.instance = picker;
      addTearDown(() => FilePickerPlatform.instance = original);
      final bridge = _BackupBridge()
        ..rejectPreview = true
        ..backupImportFails = true;
      if (autoUpdateGoldenFiles) {
        tester.view.physicalSize = const Size(390, 844);
        tester.view.devicePixelRatio = 1;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);
      }
      await open(tester, bridge);
      await tester.tap(find.text('From a Kanto export file'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Choose file'));
      await tester.pumpAndSettle();
      expect(find.text("Couldn't read the file."), findsOneWidget);
      expect(find.textContaining('private file failure'), findsNothing);
      picker.reject = false;
      await tester.tap(find.text('Choose file'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Preview'));
      await tester.pumpAndSettle();
      expect(find.text("That file isn't a Kanto export."), findsOneWidget);
      expect(find.textContaining('private preview failure'), findsNothing);
      if (autoUpdateGoldenFiles) {
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/capture_backup_preview.png'),
        );
      }
      expect(find.text('backup.json'), findsOneWidget);
      bridge.rejectPreview = false;
      await tester.tap(find.text('Preview'));
      await tester.pumpAndSettle();
      expect(find.text('Existing drafts are kept.'), findsNothing);
      await tester.tap(find.byKey(const ValueKey('import-preview-one-0')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Skip').last);
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(PhoneSheetAction, 'Import'));
      await tester.pumpAndSettle();
      expect(find.text("Couldn't confirm the import."), findsOneWidget);
      if (autoUpdateGoldenFiles) {
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/capture_backup_import.png'),
        );
      }
      expect(find.textContaining('Connection lost.'), findsNothing);
      expect(find.widgetWithText(PhoneSheetAction, 'Import'), findsNothing);
      expect(find.text('backup.json'), findsOneWidget);
      const originalRequest = {
        'preview_id': 'preview-one',
        'expected_revision': 7,
        'decisions': [
          {'key': _collisionKey, 'choice': 'skip'},
        ],
        'observe_only': false,
      };
      expect(jsonDecode(bridge.backupImports.single), originalRequest);
      bridge.backupImportFails = false;
      await tester.tap(find.widgetWithText(PhoneSheetAction, 'Check status'));
      await tester.pumpAndSettle();
      expect(bridge.backupImports.map(jsonDecode), [
        originalRequest,
        {...originalRequest, 'observe_only': true},
      ]);
      expect(find.text('Import finished.'), findsOneWidget);
    },
  );
}
