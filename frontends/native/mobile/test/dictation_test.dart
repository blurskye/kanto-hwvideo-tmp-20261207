import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/dictation.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/theme.dart';
import 'package:kanto/src/workspace/audio_routes.dart';

import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';

class _Bridge extends FakeBridge {
  var result = Completer<String>();
  bool ready = true;
  Uint8List? received;
  final attempts = <(String, bool)>[];
  int recordingUploads = 0;
  int transcriptions = 0;
  @override
  Future<api.MediaPreferences> loadMediaPreferences(
    String machineId, {
    bool includeChoices = true,
  }) async =>
      api.MediaPreferences(
        revision: 1,
        selections: ['', '', ready ? 'transcription' : '', '', ''],
        choices: [],
        partial: false,
        allowProviderUpload: true,
        allowMicrophone: true,
        captureLimitSeconds: 60,
        autoplaySpeech: false,
      );
  @override
  Future<String> uploadRecording(
    String machineId,
    int chatId,
    String operationId,
    Uint8List bytes,
  ) async {
    expect((machineId, chatId), ('a', 42));
    received = bytes;
    recordingUploads++;
    return 'recording-attachment';
  }

  @override
  Future<String> transcribeRecording(
    String machineId,
    int chatId,
    String operationId,
    String attachment,
    bool resume,
  ) {
    expect((machineId, chatId), ('a', 42));
    expect(attachment, 'recording-attachment');
    attempts.add((operationId, resume));
    transcriptions++;
    return result.future;
  }
}

void main() {
  testWidgets('route reads and selection do not start a recording', (tester) async {
    const channel = MethodChannel('bot.kanto.flutter/dictation');
    final calls = <MethodCall>[];
    final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call);
      return {
        'routes': [
          {'id': 'built-in', 'name': 'Phone', 'input': true, 'output': false},
        ],
        'active': 'built-in',
      };
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    const routes = PhoneAudioRoutes(AudioDirection.input);
    expect((await routes.read()).routes.single.input, true);
    expect((await routes.select('removed')).active!.id, 'built-in');
    expect(calls.map((call) => call.method), ['routes', 'selectRoute']);
    expect(calls.last.arguments, 'removed');
    final acquired = await routes.acquire(
      'saved-but-removed',
      captureLimitSeconds: 60,
    );
    expect(calls.last.method, 'start');
    expect(calls.last.arguments, {
      'preferredRoute': 'saved-but-removed',
      'captureLimitSeconds': 60,
    });
    expect(acquired.active!.id, 'built-in');
  });

  setUpAll(loadPhoneFonts);
  const channel = MethodChannel('bot.kanto.flutter/dictation');
  testWidgets('mic is shown only when dictation is set up', (tester) async {
    final bridge = FakeBridge();
    final text = TextEditingController();
    addTearDown(text.dispose);
    for (final (model, microphone, upload) in [
      ('', true, true),
      ('transcription', false, true),
      ('transcription', true, false),
      ('transcription', true, true),
    ]) {
      bridge.mediaPreferences = api.MediaPreferences(
        revision: 1,
        selections: ['', '', model, '', ''],
        choices: [],
        partial: false,
        allowProviderUpload: upload,
        allowMicrophone: microphone,
        captureLimitSeconds: 60,
        autoplaySpeech: false,
      );
      bridge.machineUpdates.add(const api.MachineUpdate.dataChanged(
        machineId: 'a',
        domain: api.PhoneChangeDomain.configuration,
      ));
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: DictationButton(
              bridge: bridge,
              machineId: 'a',
              chatId: 42,
              text: text,
              onChanged: (_) {},
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final ready = model.isNotEmpty && microphone && upload;
      expect(find.byTooltip('Dictate'), ready ? findsOneWidget : findsNothing);
      if (!ready) {
        expect(tester.getSize(find.byType(DictationButton)), Size.zero);
      }
    }
  });
  for (final message in [
    'Set up dictation in Media & voice.',
    'Record something first.',
    "Couldn't transcribe.",
  ]) {
    testWidgets('dictation shows one action toast: $message', (tester) async {
      final bridge = _Bridge();
      final text = TextEditingController(text: 'Draft');
      addTearDown(text.dispose);
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final calls = <String>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, (
        call,
      ) async {
        calls.add(call.method);
        if (call.method != 'stop') return null;
        return message.startsWith('Record')
            ? Uint8List(0)
            : Uint8List.fromList([1, 2, 3]);
      });
      addTearDown(
        () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          channel,
          null,
        ),
      );
      await tester.pumpWidget(
        MaterialApp(
          theme: kantoTheme(Brightness.dark),
          debugShowCheckedModeBanner: false,
          home: Scaffold(
            body: Align(
              alignment: Alignment.bottomLeft,
              child: DictationButton(
                bridge: bridge,
                machineId: 'a',
                chatId: 42,
                text: text,
                onChanged: (_) {},
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final notSetUp = message.startsWith('Set up');
      final transcribe = message.startsWith("Couldn't");
      bridge.ready = !notSetUp;
      await tester.tap(find.byTooltip('Dictate'));
      await tester.pumpAndSettle();
      if (!notSetUp) {
        await tester.tap(find.byTooltip('Stop recording'));
        await tester.pump();
      }
      if (transcribe) {
        bridge.result.completeError(StateError('private voice detail'));
      }
      await tester.pumpAndSettle();
      expect(find.text(message), findsOneWidget);
      expect(find.textContaining('private voice detail'), findsNothing);
      expect(text.text, 'Draft');
      expect(calls, notSetUp ? isEmpty : ['start', 'stop']);
      expect(bridge.transcriptions, transcribe ? 1 : 0);
      if (transcribe) {
        if (const bool.fromEnvironment('captureFeedback')) {
          await expectLater(
            find.byType(Overlay).first,
            matchesGoldenFile('goldens/dictation_feedback.png'),
          );
        }
        expect(bridge.received, [1, 2, 3]);
        expect(find.byTooltip('Retry transcription'), findsOneWidget);
        await tester.pump(const Duration(seconds: 61));
        // The banner's time ran out inside that pump; let its out motion run.
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 300));
        await tester.pump();
        expect(bridge.transcriptions, 1);
        expect(find.text(message), findsNothing);
        expect(calls, ['start', 'stop']);
        bridge.result = Completer<String>()..complete('Retry result');
        await tester.tap(find.byTooltip('Retry transcription'));
        await tester.pumpAndSettle();
        expect(bridge.transcriptions, 2);
        expect(bridge.recordingUploads, 1);
        expect(bridge.received, [1, 2, 3]);
        expect(bridge.attempts.last, (bridge.attempts.first.$1, true));
        expect(text.text, 'DraftRetry result');
      }
      await tester.pumpWidget(const SizedBox.shrink());
    });
  }

  for (final changed in [false, true]) {
    testWidgets(
      'dictation inserts only into its unchanged draft: changed=$changed',
      (tester) async {
        final bridge = _Bridge();
        final text = TextEditingController(text: 'Before ');
        text.selection = const TextSelection.collapsed(offset: 7);
        addTearDown(text.dispose);
        final calls = <String>[];
        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          channel,
          (call) async {
            calls.add(call.method);
            return call.method == 'stop' ? Uint8List.fromList([1, 2, 3]) : null;
          },
        );
        addTearDown(
          () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
            channel,
            null,
          ),
        );
        String? saved;
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: DictationButton(
                bridge: bridge,
                machineId: 'a',
                chatId: 42,
                text: text,
                onChanged: (value) => saved = value,
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.byTooltip('Dictate'));
        await tester.pumpAndSettle();
        expect(calls, ['start']);
        await tester.tap(find.byTooltip('Stop recording'));
        await tester.pump();
        expect(bridge.received, [1, 2, 3]);
        if (changed) text.text = 'A new draft';
        bridge.result.complete('spoken words');
        await tester.pumpAndSettle();
        if (changed) {
          expect(text.text, 'A new draft');
          expect(saved, isNull);
          expect(find.text('Transcript'), findsOneWidget);
          expect(find.text('spoken words'), findsOneWidget);
        } else {
          expect(text.text, 'Before spoken words');
          expect(saved, text.text);
          expect(text.selection.extentOffset, text.text.length);
        }
        await tester.pumpWidget(const SizedBox.shrink());
        expect(tester.takeException(), isNull);
      },
    );
  }
}
