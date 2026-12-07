import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/video_preview.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/theme.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';
import 'support/pump_until.dart';

class _VideoBridge extends FakeBridge {
  bool holdFirstChunk = false;
  final chunkReply = Completer<void>();
  int chunkRequests = 0;

  @override
  Future<api.AttachmentChunk> savedFileChunk(
    String machineId,
    String directoryId,
    String id,
    BigInt offset,
  ) async {
    chunkRequests++;
    if (holdFirstChunk && offset == BigInt.zero) await chunkReply.future;
    return super.savedFileChunk(machineId, directoryId, id, offset);
  }
}

void main() {
  setUpAll(loadPhoneFonts);
  const channel = MethodChannel('bot.kanto.flutter/media');
  late Directory cache;

  setUp(() async {
    cache = await Directory.systemTemp.createTemp('kanto-video-test-');
  });
  tearDown(() async {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null);
    await cache.delete(recursive: true);
  });

  Future<void> open(WidgetTester tester, FakeBridge bridge) async {
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.dark),
        debugShowCheckedModeBanner: false,
        home: Builder(
          builder: (context) => Scaffold(
            body: TextButton(
              onPressed: () => Navigator.push<void>(
                context,
                MaterialPageRoute(
                  builder: (_) => VideoPreview(
                    bridge: bridge,
                    machineId: 'm',
                    file: api.AttachmentInfo(
                      id: 'video',
                      name: 'clip.mp4',
                      contentType: 'video/mp4',
                      size: BigInt.from(4),
                      sizeLabel: '1 KB',
                    ),
                  ),
                ),
              ),
              child: const Text('Open video'),
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('Open video'));
    await tester.pump();
  }

  testWidgets(
    'video plays the complete file and cleans up even when playback is closed',
    (tester) async {
      final bridge = FakeBridge();
      final paths = <String>[];
      Completer<void>? playReply;
      var closeCalls = 0;
      var releases = 0;
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, (call) async {
            if (call.method == 'cacheDir') return cache.path;
            if (call.method == 'playVideo') {
              final path = (call.arguments as Map)['path'] as String;
              expect(File(path).readAsBytesSync(), bridge.videoBytes);
              expect((call.arguments as Map)['name'], 'clip.mp4');
              paths.add(path);
              await playReply?.future;
            } else if (call.method == 'closeVideo') {
              closeCalls++;
              playReply!.complete();
            } else if (call.method == 'releaseCacheDir') {
              releases++;
            }
            return null;
          });
      await open(tester, bridge);
      await pumpUntil(tester, () => releases == 1);
      await tester.pumpAndSettle();
      expect(bridge.videoOffsets, [BigInt.zero, BigInt.two]);
      expect(File(paths.single).existsSync(), isFalse);
      expect(find.text('Open video'), findsOneWidget);
      expect(closeCalls, 0);

      playReply = Completer<void>();
      await tester.tap(find.text('Open video'));
      await tester.pump();
      await pumpUntil(tester, () => paths.length == 2);
      expect(File(paths.last).existsSync(), isTrue);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(closeCalls, 1);
      await pumpUntil(tester, () => releases == 2);
      expect(cache.listSync(), isEmpty);
      expect(File(paths.last).existsSync(), isFalse);
      expect(find.text('Open video'), findsOneWidget);
      expect(bridge.videoOffsets, [
        BigInt.zero,
        BigInt.two,
        BigInt.zero,
        BigInt.two,
      ]);
    },
  );

  testWidgets('video failure shows one safe toast and can be retried', (
    tester,
  ) async {
    final bridge = _VideoBridge()..videoBytes = [1];
    var played = false;
    var releases = 0;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
          if (call.method == 'cacheDir') return cache.path;
          if (call.method == 'playVideo') played = true;
          if (call.method == 'releaseCacheDir') releases++;
          return null;
        });
    await open(tester, bridge);
    final retry = find.widgetWithText(TextButton, 'Retry');
    await pumpUntil(
      tester,
      () => retry.evaluate().isNotEmpty && releases == 1,
    );
    await tester.pumpAndSettle();
    const message = "Couldn't play the video.";
    expect(find.text(message), findsOneWidget);
    expect(find.textContaining('download was incomplete'), findsNothing);
    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(tester.widget<TextButton>(retry).onPressed, isNotNull);
    if (const bool.fromEnvironment('captureFeedback')) {
      await expectLater(
        find.byType(Overlay).first,
        matchesGoldenFile('goldens/video_feedback.png'),
      );
    }
    expect(played, isFalse);
    expect(cache.listSync(), isEmpty);

    await dismissBanner(tester);
    bridge.videoBytes = [1, 2, 3, 4];
    await tester.tap(retry);
    await tester.pump();
    expect(find.text(message), findsNothing);
    await pumpUntil(tester, () => played && releases == 2);
    await tester.pumpAndSettle();
    expect(cache.listSync(), isEmpty);
    expect(find.text('Open video'), findsOneWidget);

    bridge.holdFirstChunk = true;
    played = false;
    final before = bridge.chunkRequests;
    await tester.tap(find.text('Open video'));
    await tester.pump();
    await pumpUntil(tester, () => bridge.chunkRequests > before);
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(cache.listSync(), isNotEmpty);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(find.text('Open video'), findsOneWidget);
    bridge.chunkReply.complete();
    await pumpUntil(tester, () => releases == 3);
    expect(cache.listSync(), isEmpty);
    expect(bridge.chunkRequests, before + 1);
    expect(played, isFalse);
  });
}
