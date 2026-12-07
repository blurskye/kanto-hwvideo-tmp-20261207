import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/composer/composer_sheet.dart';
import 'package:kanto/src/composer/saved_files_page.dart';
import 'package:kanto/src/rust/api.dart' as api;

import 'support/fake_bridge.dart';

Future<void> pump(WidgetTester tester, Widget page) async {
  await tester.pumpWidget(MaterialApp(home: Scaffold(body: page)));
  await tester.pumpAndSettle();
}

final _note = api.SavedFileRow(
  directoryId: 'workspace',
  file: api.AttachmentInfo(
    id: 'notes',
    name: 'notes.md',
    contentType: 'text/markdown',
    size: BigInt.from(2048),
    sizeLabel: '2 KB',
  ),
  kind: 'File',
  sizeLabel: '2 KB',
  imagePreview: false,
);

class _FlakyFiles extends FakeBridge {
  _FlakyFiles({this.failAfter = 'notes'});

  final String? failAfter;
  final reads = <String?>[];
  bool _failed = false;
  int directoryReads = 0;

  @override
  Future<String?> savedFilesDirectory(String machineId, int chatId) async {
    directoryReads++;
    return null;
  }

  @override
  Future<api.SavedFilePage> savedFiles(
    String machineId,
    String directoryId,
    String? after,
  ) async {
    reads.add(after);
    expect(directoryId, 'workspace');
    if (after == failAfter && !_failed) {
      _failed = true;
      throw StateError('Private files detail');
    }
    return api.SavedFilePage(
      directoryId: directoryId,
      rows: switch (after) {
        null => [_note],
        'notes' => [
          api.SavedFileRow(
            directoryId: directoryId,
            file: api.AttachmentInfo(
              id: 'plan',
              name: 'plan.md',
              contentType: 'text/markdown',
              size: BigInt.one,
              sizeLabel: '1 B',
            ),
            kind: 'File',
            sizeLabel: '1 B',
            imagePreview: false,
          ),
        ],
        _ => [],
      },
      nextAfter: switch (after) {null => 'notes', 'notes' => 'plan', _ => null},
    );
  }
}

void main() {
  testWidgets('a failed initial read stays quiet and retries', (tester) async {
    final bridge = _FlakyFiles(failAfter: null);
    await pump(
      tester,
      SavedFilesPage(
        bridge: bridge,
        machineId: 'desk',
        directoryId: 'workspace',
        onBack: () {},
      ),
    );

    expect(bridge.reads, [null]);
    expect(find.textContaining('Private files detail'), findsNothing);
    expect(find.text('No saved files here'), findsNothing);
    expect(find.text('notes.md'), findsNothing);
    expect(find.byType(Text), findsOneWidget); // Back is the only text.
    await tester.pump(const Duration(milliseconds: 500));

    expect(bridge.reads, [null, null]);
    expect(find.text('notes.md'), findsOneWidget);
  });

  testWidgets('saved files show each page and retry only its continuation', (
    tester,
  ) async {
    final bridge = _FlakyFiles();
    await pump(
      tester,
      SavedFilesPage(
        bridge: bridge,
        machineId: 'desk',
        directoryId: 'workspace',
        onBack: () {},
      ),
    );

    expect(bridge.reads, [null]);
    expect(find.text('notes.md'), findsOneWidget);
    expect(find.text('plan.md'), findsNothing);
    final more = find.text('Load more');
    await tester.tap(more);
    // Do not let ink animations advance the fake clock past the retry.
    await tester.pump();
    expect(bridge.reads, [null, 'notes']);
    expect(find.textContaining('Private files detail'), findsNothing);
    expect(find.text('No saved files here'), findsNothing);
    expect(find.text('notes.md'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 500));

    expect(bridge.reads, [null, 'notes', 'notes']);
    expect(find.text('plan.md'), findsOneWidget);
    await tester.tap(more);
    await tester.pumpAndSettle();
    expect(bridge.reads, [null, 'notes', 'notes', 'plan']);
    expect(more, findsNothing);
    expect(find.text('notes.md'), findsOneWidget);
    expect(find.text('plan.md'), findsOneWidget);
  });

  testWidgets('saved files show their name, kind and size, read-only', (
    tester,
  ) async {
    final bridge = FakeBridge()..savedFilesValue = [_note];
    await pump(
      tester,
      SavedFilesPage(
        bridge: bridge,
        machineId: 'desk',
        directoryId: 'workspace',
        onBack: () {},
      ),
    );

    expect(find.text('notes.md'), findsOneWidget);
    expect(find.text('File · 2 KB'), findsOneWidget);
  });

  testWidgets('Saved distinguishes an empty project from no project', (
    tester,
  ) async {
    await pump(
      tester,
      SavedFilesPage(
        bridge: FakeBridge(),
        machineId: 'desk',
        directoryId: 'workspace',
        onBack: () {},
      ),
    );

    expect(find.text('No saved files here'), findsOneWidget);

    final bridge = _FlakyFiles();
    await pump(
      tester,
      ComposerSheet(
        bridge: bridge,
        machineId: 'desk',
        chatId: 1,
        onAttached: (_) {},
        speed: 'default',
        onSpeed: (_) {},
        // A locked chat cannot switch projects from the Saved action.
        isProjectLocked: () => true,
      ),
    );
    await tester.tap(find.text('Saved'));
    await tester.pumpAndSettle();
    expect(bridge.directoryReads, 1);
    expect(find.text('Choose a project to see saved files.'), findsOneWidget);
    expect(bridge.reads, isEmpty);
  });
}
