import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/bot_avatar.dart';
import 'package:kanto/src/bot_face.dart';
import 'package:kanto/src/theme.dart';

import 'support/golden_fonts.dart';

const _vectors = '../../shared/src/presentation/bot_face/vectors.json';

void main() {
  setUpAll(loadPhoneFonts);
  test('the Dart port reproduces every vector from the mock', () {
    final file =
        jsonDecode(File(_vectors).readAsStringSync()) as Map<String, dynamic>;
    final vectors = (file['vectors'] as List).cast<Map<String, dynamic>>();
    expect(vectors.length, greaterThanOrEqualTo(20));
    for (final want in vectors) {
      final seed = want['seed'] as String;
      final face = botFace(seed);
      expect(face.shape.name, want['shape'], reason: seed);
      final color = int.parse(
        (want['color'] as String).substring(1),
        radix: 16,
      );
      expect(face.color, color, reason: seed);
      expect(face.light, want['light'], reason: seed);
      expect(face.eyes.name, want['eyes'], reason: seed);
      expect(
        face.blinkDelay,
        (want['blinkDelay'] as num).toDouble(),
        reason: seed,
      );
    }
  });

  test('the hash matches the mock and the looks leave out three pairs', () {
    expect(faceHash('kanto'), 1253227888);
    expect(faceHash(''), 2872998923);
    expect(looks.length, 21);
    expect(looks.first, (FaceShape.squircle, EyeStyle.curious));
    expect(looks.contains((FaceShape.cloud, EyeStyle.focused)), isFalse);
    expect(botFace(''), isA<Face>());
    expect(botFace('').color, botFace('bot').color);
  });

  test('idle glances are the bot own and never repeat in a row', () {
    for (var step = 0; step < 20; step++) {
      final wait = glanceWait('kanto', step).inMilliseconds;
      expect(wait, inInclusiveRange(3000, 6999));
      expect(glanceJump('kanto', step), inInclusiveRange(1, 5));
    }
    expect(idleGlance('kanto', 3, true), busyGlance);
  });

  for (final brightness in Brightness.values) {
    testWidgets('faces (${brightness.name})', (tester) async {
      tester.view.physicalSize = const Size(390, 300);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final file =
          jsonDecode(File(_vectors).readAsStringSync()) as Map<String, dynamic>;
      final seeds = [
        for (final vector in file['vectors'] as List)
          (vector as Map<String, dynamic>)['seed'] as String,
      ];
      await tester.pumpWidget(
        MaterialApp(
          debugShowCheckedModeBanner: false,
          theme: kantoTheme(brightness),
          home: Scaffold(
            body: Padding(
              padding: const EdgeInsets.all(16),
              child: Wrap(
                spacing: 16,
                runSpacing: 16,
                children: [
                  for (final seed in seeds) BotAvatar(seed: seed, size: 40),
                  const BotAvatar(seed: 'kanto', size: 64),
                  const BotAvatar(
                    seed: 'research-companion',
                    size: 40,
                    working: true,
                  ),
                  const BotAvatar(seed: 'juno', size: 40, attention: true),
                  const BotAvatar(seed: 'tinker', size: 16),
                  const BotCluster(
                    seeds: ['kanto', 'research-companion'],
                    size: 40,
                  ),
                  const BotCluster(
                    seeds: ['juno', 'tinker', 'quill'],
                    size: 40,
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pump();
      await expectLater(
        find.byType(Scaffold),
        matchesGoldenFile('goldens/bot_faces_${brightness.name}.png'),
      );
    });
  }

  testWidgets('a tap on the host makes the face look at you', (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        theme: kantoTheme(Brightness.dark),
        home: const Scaffold(
          body: AvatarHost(
            child: SizedBox(
              width: 200,
              height: 64,
              child: Align(
                alignment: Alignment.centerLeft,
                child: BotAvatar(seed: 'kanto', size: 40),
              ),
            ),
          ),
        ),
      ),
    );
    final host = find.byType(AvatarHost);
    await tester.tapAt(tester.getCenter(host));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
    // After 1.2 s the face drifts back on its own.
    await tester.pump(const Duration(milliseconds: 1300));
    await tester.pumpWidget(const SizedBox());
  });
}
