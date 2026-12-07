import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:image/image.dart' as image;
import 'package:kanto/src/avatar_picture.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/device_profile.dart';
import 'package:kanto/src/settings/phone_preferences.dart';
import 'package:kanto/src/settings/settings_screen.dart';

import 'support/fake_bridge.dart';

Future<void> _pump(WidgetTester tester, Widget home, FakeBridge bridge) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  final preferences = PhonePreferences(bridge);
  await preferences.load();
  addTearDown(preferences.dispose);
  await tester.pumpWidget(
    PhonePreferencesScope(
      preferences: preferences,
      child: MaterialApp(home: home),
    ),
  );
  await tester.pumpAndSettle();
}

/// A page with one button that opens the profile sheet. The opener returns
/// once the sheet is up; `result` completes when the sheet closes.
Future<({Future<api.DeviceProfileInfo?> result})> Function() _sheet(
  WidgetTester tester,
  FakeBridge bridge, {
  api.DeviceProfileInfo? profile,
  AvatarImagePicker? pickImage,
}) {
  Future<api.DeviceProfileInfo?>? result;
  return () async {
    await _pump(
      tester,
      Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () => result = showDeviceProfileSheet(
              context,
              bridge: bridge,
              profile: profile,
              pickImage: pickImage,
            ),
            child: const Text('Open'),
          ),
        ),
      ),
      bridge,
    );
    await tester.tap(find.text('Open'));
    await tester.pumpAndSettle();
    return (result: result!);
  };
}

/// Lets the real image work (engine decode and `compute`) finish, pumping
/// between short real waits. Bounded, so a stuck decode fails instead of
/// hanging.
Future<void> _waitForPicture(WidgetTester tester) async {
  for (
    var i = 0;
    i < 100 && find.bySemanticsLabel('Opening image').evaluate().isNotEmpty;
    i++
  ) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 20)),
    );
    await tester.pump();
  }
}

void main() {
  testWidgets('the settings index opens the profile and saves its name', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..deviceProfileValue = const api.DeviceProfileInfo(
        name: 'Pixel 8',
        pending: 0,
      );
    await _pump(tester, SettingsScreen(bridge: bridge), bridge);
    expect(find.text('Pixel 8'), findsOneWidget);
    expect(find.bySemanticsLabel('Edit device profile'), findsOneWidget);

    // Searching hides the card.
    await tester.enterText(find.byType(TextField), 'appearance');
    await tester.pumpAndSettle();
    expect(find.text('Pixel 8'), findsNothing);
    await tester.enterText(find.byType(TextField), '');
    await tester.pumpAndSettle();

    await tester.tap(find.text('Pixel 8'));
    await tester.pumpAndSettle();
    expect(find.text('Device name'), findsOneWidget);
    expect(
      find.text('Choose a picture with the camera button.'),
      findsOneWidget,
    );
    expect(find.text('Remove avatar'), findsNothing);
    await tester.enterText(find.byType(TextField).last, '  Work phone ');
    await tester.tap(find.text('Save profile'));
    await tester.pumpAndSettle();
    expect(bridge.deviceProfileSaves.single, (
      name: 'Work phone',
      avatar: null,
    ));
    expect(find.text('Save profile'), findsNothing);
    expect(find.text('Work phone'), findsOneWidget);
  });

  testWidgets('a name the phone cannot take says why', (tester) async {
    final bridge = FakeBridge();
    final open = _sheet(
      tester,
      bridge,
      profile: const api.DeviceProfileInfo(name: 'Pixel 8', pending: 0),
    );
    await open();
    final field = find.byType(TextField);

    await tester.enterText(field, '   ');
    await tester.tap(find.text('Save profile'));
    await tester.pumpAndSettle();
    expect(find.text('Enter a name.'), findsOneWidget);

    await tester.enterText(field, 'Tab\there');
    await tester.tap(find.text('Save profile'));
    await tester.pumpAndSettle();
    expect(find.text(deviceNameRule), findsOneWidget);
    expect(bridge.deviceProfileSaves, isEmpty);

    bridge.deviceProfileSaveError = deviceNameRule;
    await tester.enterText(field, 'Fine name');
    await tester.tap(find.text('Save profile'));
    await tester.pumpAndSettle();
    expect(find.text(deviceNameRule), findsOneWidget);

    bridge.deviceProfileSaveError = StateError('private detail');
    await tester.tap(find.text('Save profile'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't save the profile."), findsOneWidget);
    expect(find.textContaining('private detail'), findsNothing);
    expect(find.text('Save profile'), findsOneWidget);
  });

  testWidgets('the camera button sets a picture and Remove avatar clears it', (
    tester,
  ) async {
    final bridge = FakeBridge();
    late Completer<Uint8List?> picked;
    final open = _sheet(
      tester,
      bridge,
      profile: const api.DeviceProfileInfo(name: 'Pixel 8', pending: 0),
      pickImage: () => picked.future,
    );
    picked = Completer<Uint8List?>();
    final opened = await open();
    await tester.tap(find.bySemanticsLabel('Change avatar'));
    await tester.pump();
    expect(find.bySemanticsLabel('Opening image'), findsOneWidget);
    picked.complete(image.encodePng(image.Image(width: 8, height: 8)));
    await tester.pump();
    await _waitForPicture(tester);
    await tester.pumpAndSettle();
    expect(find.bySemanticsLabel('Opening image'), findsNothing);
    expect(find.text('Remove avatar'), findsOneWidget);

    await tester.tap(find.text('Save profile'));
    await tester.pumpAndSettle();
    final saved = bridge.deviceProfileSaves.single;
    expect(saved.name, 'Pixel 8');
    expect(saved.avatar, startsWith('data:image/jpeg;base64,'));
    final first = await opened.result;
    expect(first?.avatar, saved.avatar);

    final again = _sheet(tester, bridge, profile: first);
    await again();
    await tester.tap(find.text('Remove avatar'));
    await tester.pumpAndSettle();
    expect(find.text('Remove avatar'), findsNothing);
    await tester.tap(find.text('Save profile'));
    await tester.pumpAndSettle();
    expect(bridge.deviceProfileSaves.last.avatar, isNull);
  });

  testWidgets('a picture that will not open keeps the old one', (
    tester,
  ) async {
    final bridge = FakeBridge();
    final open = _sheet(
      tester,
      bridge,
      profile: const api.DeviceProfileInfo(name: 'Pixel 8', pending: 0),
      pickImage: () async => Uint8List(0),
    );
    await open();
    await tester.tap(find.bySemanticsLabel('Change avatar'));
    await tester.pump();
    await _waitForPicture(tester);
    await tester.pumpAndSettle();
    expect(find.text("Couldn't open this image."), findsOneWidget);
    expect(find.text('Remove avatar'), findsNothing);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(find.text('Device name'), findsNothing);
    expect(bridge.deviceProfileSaves, isEmpty);
  });
}
