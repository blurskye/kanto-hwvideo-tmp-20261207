import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/appearance_page.dart';
import 'package:kanto/src/settings/phone_preferences.dart';
import 'package:kanto/src/settings/settings_widgets.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';

Future<PhonePreferences> pumpAppearance(
  WidgetTester tester,
  FakeBridge bridge,
) async {
  final preferences = PhonePreferences(bridge);
  await preferences.load();
  await tester.pumpWidget(
    MaterialApp(
      home: PhonePreferencesScope(
        preferences: preferences,
        child: AppearancePage(bridge: bridge),
      ),
    ),
  );
  await tester.pumpAndSettle();
  return preferences;
}

class _OptionsBridge extends FakeBridge {
  int reads = 0;

  @override
  Future<api.AppearanceOptions> appearanceOptions() async {
    if (++reads == 1) throw StateError('raw-options-marker');
    return super.appearanceOptions();
  }
}

void main() {
  testWidgets('options retry quietly without hiding the saved theme', (
    tester,
  ) async {
    final bridge = _OptionsBridge();
    await pumpAppearance(tester, bridge);
    expect(bridge.reads, 1);
    expect(find.text('Dark'), findsOneWidget);
    expect(find.textContaining('raw-options-marker'), findsNothing);
    expect(banner, findsNothing);

    expect(find.text('Size'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(bridge.reads, 2);
    await tester.scrollUntilVisible(
      find.text('Size'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Size'));
    await tester.pumpAndSettle();
    expect(find.text('125%'), findsOneWidget);
  });

  testWidgets('the theme choice is saved on this phone', (tester) async {
    final bridge = FakeBridge();
    await pumpAppearance(tester, bridge);

    await tester.tap(find.text('Dark'));
    await tester.pumpAndSettle();

    expect(bridge.devicePreferencesSaves.single.theme, api.PhoneTheme.dark);
  });

  testWidgets('the interface scale choice is saved on this phone', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pumpAppearance(tester, bridge);

    await tester.scrollUntilVisible(
      find.text('Size'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Size'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('125%'));
    await tester.pumpAndSettle();

    expect(bridge.devicePreferencesSaves.single.scale, 125);
  });

  testWidgets('code size offers only its range and saves the pick', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..devicePreferencesValue = phonePreferences(codeSize: 10);
    await pumpAppearance(tester, bridge);

    await tester.scrollUntilVisible(
      find.text('Code size'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.pumpAndSettle();
    expect(find.text('10 px'), findsOneWidget);
    await tester.tap(find.text('Code size'));
    await tester.pumpAndSettle();
    expect(find.text('9 px'), findsNothing);
    expect(find.text('18 px'), findsOneWidget);
    expect(find.text('19 px'), findsNothing);
    await tester.tap(find.text('11 px'));
    await tester.pumpAndSettle();

    expect(bridge.devicePreferencesSaves.single.codeSize, 11);
    expect(find.text('11 px'), findsOneWidget);
  });

  testWidgets('chat width, code wrap and tool views save on this phone', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pumpAppearance(tester, bridge);

    for (final label in ['Wide', 'Full', 'Tools']) {
      await tester.scrollUntilVisible(
        find.text(label).first,
        200,
        scrollable: find.byType(Scrollable).first,
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text(label).first);
      await tester.pumpAndSettle();
    }
    final toggle = find.descendant(
      of: find.widgetWithText(SettingsSwitchRow, 'Wrap long lines'),
      matching: find.byType(Switch),
    );
    await tester.ensureVisible(toggle);
    await tester.pumpAndSettle();
    await tester.tap(toggle);
    await tester.pumpAndSettle();

    final saved = bridge.devicePreferencesSaves.last;
    expect(saved.chatWidth, api.PhoneChatWidth.wide);
    expect(saved.toolCalls, api.PhoneToolCallView.full);
    expect(saved.codemodeCalls, api.PhoneCodemodeCallView.tools);
    expect(saved.codeWrap, isTrue);
  });

  testWidgets('reduced motion choice is saved on this phone', (tester) async {
    final bridge = FakeBridge();
    await pumpAppearance(tester, bridge);

    await tester.scrollUntilVisible(
      find.text('On'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('On'));
    await tester.pumpAndSettle();

    expect(
      bridge.devicePreferencesSaves.single.motion,
      api.PhoneMotion.reduced,
    );
  });

  testWidgets('a choice the phone cannot save goes back and says why', (
    tester,
  ) async {
    final bridge = FakeBridge()..devicePreferencesSaveFails = true;
    final preferences = await pumpAppearance(tester, bridge);

    await tester.tap(find.text('Dark'));
    await tester.pumpAndSettle();

    expect(preferences.value?.theme, api.PhoneTheme.system);
    expect(banner, findsOneWidget);
    expect(find.text("Couldn't save."), findsOneWidget);
    expect(find.textContaining("Couldn't save phone settings."), findsNothing);
  });
}
