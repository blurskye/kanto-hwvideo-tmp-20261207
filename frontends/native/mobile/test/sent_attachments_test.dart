import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/attached_files.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';
import 'support/pump_until.dart';

final _thumbnail = base64Decode(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNwaDgAAAKEAYEml6crAAAAAElFTkSuQmCC',
);
final _fullImage = base64Decode(
  'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGNwaDgARAwQCgAoDgYBQzpj2gAAAABJRU5ErkJggg==',
);
const _thumbnailRead = ('machine-1', 'image-1', false);
const _fullRead = ('machine-1', 'image-1', true);

class _PreviewBridge extends FakeBridge {
  _PreviewBridge({super.history, this.recovery});

  final Completer<Uint8List?>? recovery;
  final reads = <(String, String, bool)>[];

  @override
  Future<Uint8List?> attachmentPreview(
    String machineId,
    String id,
    bool expanded,
  ) async {
    reads.add((machineId, id, expanded));
    if (recovery != null) {
      if (reads.length == 1 || expanded) {
        throw StateError('private preview detail');
      }
      if (reads.length == 2) return Uint8List.fromList([1, 2, 3]);
      return recovery!.future;
    }
    return expanded ? _fullImage : _thumbnail;
  }
}

void main() {
  setUpAll(loadPhoneFonts);

  Future<RawImage> renderedImage(WidgetTester tester, Finder owner) async {
    final image = find.descendant(of: owner, matching: find.byType(RawImage));
    await pumpUntil(
      tester,
      () => image.evaluate().length == 1 &&
          tester.widget<RawImage>(image).image != null,
    );
    return tester.widget<RawImage>(image);
  }

  final image = api.AttachmentInfo(
    id: 'image-1',
    name: '研究.png',
    contentType: 'image/png',
    size: BigInt.from(42),
    sizeLabel: '1 KB',
  );
  final document = api.AttachmentInfo(
    id: 'doc-1',
    name: 'notes.txt',
    contentType: 'text/plain',
    size: BigInt.from(12),
    sizeLabel: '1 KB',
  );

  Future<void> pumpHistory(WidgetTester tester, FakeBridge bridge) async {
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.dark),
        debugShowCheckedModeBanner: false,
        home: ChatScreen(
          bridge: bridge,
          machineId: 'machine-1',
          chatId: 7,
          title: 'Chat',
          pendingSends: PendingSends(),
        ),
      ),
    );
    await tester.pump();
    await tester.pump();
  }

  testWidgets('file-only history wraps files without draft remove controls', (
    tester,
  ) async {
    final bridge = FakeBridge(
      history: api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.user(
            steered: false,
            id: 'm:7',
            text: '',
            attachments: [
              document,
              api.AttachmentInfo(
                id: 'doc-2',
                name: 'other.txt',
                contentType: 'text/plain',
                size: BigInt.one,
                sizeLabel: '1 KB',
              ),
              api.AttachmentInfo(
                id: 'doc-3',
                name: 'third.txt',
                contentType: 'text/plain',
                size: BigInt.one,
                sizeLabel: '1 KB',
              ),
            ],
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    );
    await pumpHistory(tester, bridge);
    expect(find.byType(SentAttachments), findsOneWidget);
    expect(find.text('notes.txt'), findsOneWidget);
    expect(find.byTooltip('Remove notes.txt'), findsNothing);
    expect(
      tester.getTopLeft(find.text('third.txt')).dy,
      greaterThan(tester.getTopLeft(find.text('notes.txt')).dy),
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets('restored images show a thumbnail and open an expanded preview', (
    tester,
  ) async {
    final bridge = _PreviewBridge(
      history: api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.user(
            steered: false,
            id: 'm:7',
            text: 'Look at this',
            attachments: [image],
          ),
        ],
        nextBefore: null,
        activeRun: null,
      ),
    );
    await pumpHistory(tester, bridge);
    expect(find.text('Look at this'), findsOneWidget);
    final thumbnail = await renderedImage(tester, find.byType(SentAttachments));
    expect(thumbnail.image!.width, 1);
    expect(bridge.reads, [_thumbnailRead]);
    await tester.tap(find.text('研究.png'));
    await tester.pump();
    final fullImage = await renderedImage(tester, find.byType(InteractiveViewer));
    expect(fullImage.image!.width, 2);
    expect(bridge.reads, [_thumbnailRead, _fullRead]);
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Close preview'));
    await tester.pumpAndSettle();
    expect(find.byType(SentAttachments), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('thumbnail read and decode problems leave the tile usable', (
    tester,
  ) async {
    final photo = api.AttachmentInfo(
      id: image.id,
      name: 'photo.png',
      contentType: image.contentType,
      size: image.size,
      sizeLabel: image.sizeLabel,
    );
    final history = api.ChatHistory(writers: [], times: [],
      rows: [
        api.ChatRow.user(
          steered: false,
          id: 'm:7',
          text: '',
          attachments: [photo],
        ),
      ],
      nextBefore: null,
      activeRun: null,
    );
    final recovery = Completer<Uint8List?>();
    final bridge = _PreviewBridge(history: history, recovery: recovery);
    await pumpHistory(tester, bridge);
    await tester.pumpAndSettle();
    expect(bridge.reads, [_thumbnailRead]);

    await tester.pump(const Duration(seconds: 1));
    expect(bridge.reads, [_thumbnailRead, _thumbnailRead]);
    // The third read proves the corrupt second response finished decoding and
    // scheduled another retry. Keep its reply pending to inspect the fallback.
    await pumpUntil(
      tester,
      () => bridge.reads.length >= 3,
      step: const Duration(seconds: 2),
    );
    expect(bridge.reads, [_thumbnailRead, _thumbnailRead, _thumbnailRead]);
    final tile = find.byType(SentAttachments);
    expect(
      find.descendant(
        of: tile,
        matching: find.byIcon(Icons.insert_drive_file_outlined),
      ),
      findsOneWidget,
    );
    expect(find.descendant(of: tile, matching: find.byType(Image)), findsNothing);
    expect(
      find.descendant(
        of: tile,
        matching: find.byType(CircularProgressIndicator),
      ),
      findsNothing,
    );
    expect(find.text('photo.png'), findsOneWidget);
    expect(find.text('Preview unavailable'), findsNothing);
    expect(find.text('Retry preview'), findsNothing);
    expect(find.textContaining('private preview detail'), findsNothing);
    if (const bool.fromEnvironment('captureFeedback')) {
      await expectLater(
        find.byType(Overlay).first,
        matchesGoldenFile('goldens/quiet_attachment.png'),
      );
    }
    recovery.complete(_thumbnail);
    final restored = await renderedImage(tester, tile);
    expect(restored.image!.width, 1);
    await tester.tap(find.text('photo.png'));
    await tester.pumpAndSettle();
    expect(bridge.reads, [
      _thumbnailRead,
      _thumbnailRead,
      _thumbnailRead,
      _fullRead,
    ]);
    expect(find.text("Couldn't open the preview."), findsOneWidget);
    expect(find.textContaining('private preview detail'), findsNothing);
    await tester.tap(find.byTooltip('Close preview'));
    await tester.pumpAndSettle();
    await tester.pumpWidget(const SizedBox.shrink());
    final dismissed = _PreviewBridge(
      history: history,
      recovery: Completer<Uint8List?>(),
    );
    await pumpHistory(tester, dismissed);
    await tester.pumpAndSettle();
    expect(dismissed.reads, [_thumbnailRead]);
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pump(const Duration(seconds: 8));
    expect(dismissed.reads, [_thumbnailRead]);
    expect(tester.takeException(), isNull);
  });
}
