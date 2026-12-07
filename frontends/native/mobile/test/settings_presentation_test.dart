import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_preferences.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart'
    show PhoneSettingsDetail;
import 'package:kanto/src/settings/phone_settings_shell.dart';
import 'package:kanto/src/settings/settings_screen.dart';
import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';

void main() {
  for (final brightness in Brightness.values) {
    testWidgets('segmented labels use the bundled font ($brightness)', (
      tester,
    ) async {
      await tester.pumpWidget(
        MaterialApp(
          theme: kantoTheme(brightness),
          home: Scaffold(
            body: Column(
              children: [
                SegmentedButton<int>(
                  segments: const [
                    ButtonSegment(value: 0, label: Text('System')),
                    ButtonSegment(value: 1, label: Text('On')),
                  ],
                  selected: const {0},
                  onSelectionChanged: (_) {},
                ),
                PhoneSettingsChoices<int>(
                  value: 100,
                  options: const [(100, '100%'), (125, '125%')],
                  onChanged: (_) {},
                ),
                TextButton(onPressed: () {}, child: const Text('Done')),
                OutlinedButton(onPressed: () {}, child: const Text('Cancel')),
                FilledButton(onPressed: () {}, child: const Text('Save')),
                FilledButton.icon(
                  onPressed: () {},
                  icon: const Icon(Icons.add),
                  label: const Text('Add connection'),
                ),
              ],
            ),
          ),
        ),
      );
      for (final label in [
        'System',
        'On',
        '100%',
        '125%',
        'Done',
        'Cancel',
        'Save',
        'Add connection',
      ]) {
        expect(
          DefaultTextStyle.of(
            tester.element(find.text(label)),
          ).style.fontFamily,
          'Phone Sans',
        );
      }
    });
  }

  testWidgets('settings button labels retain the theme font', (tester) async {
    final theme = ThemeData(fontFamily: 'Settings sans');
    await tester.pumpWidget(
      MaterialApp(
        theme: theme,
        home: PhoneSettingsDetail(
          title: 'Settings',
          children: [
            PhoneSettingsChoices<int>(
              value: 100,
              options: const [(100, '100%'), (125, '125%')],
              onChanged: (_) {},
            ),
            FilledButton(onPressed: () {}, child: const Text('Save')),
            OutlinedButton(onPressed: () {}, child: const Text('Cancel')),
          ],
        ),
      ),
    );
    for (final label in ['100%', '125%', 'Save', 'Cancel']) {
      expect(
        DefaultTextStyle.of(tester.element(find.text(label))).style.fontFamily,
        'Settings sans',
        reason: '$label must not fall back to the test font',
      );
    }
  });

  testWidgets('phone settings keep the web header and index geometry', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final bridge = FakeBridge();
    final preferences = PhonePreferences(bridge);
    await preferences.load();
    addTearDown(preferences.dispose);
    await tester.pumpWidget(
      PhonePreferencesScope(
        preferences: preferences,
        child: MaterialApp(
          theme: kantoTheme(Brightness.dark),
          home: SettingsScreen(bridge: bridge),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final search = find.byType(TextField);
    expect(tester.getTopLeft(search), const Offset(16, 69));
    expect(tester.getSize(search), const Size(358, 44));
    final general = find.byKey(const ValueKey('settings-destination-app'));
    expect(tester.getSize(general).height, 48);
    expect(tester.getTopLeft(find.text('App')).dx, 16);
    expect(
      tester.getCenter(find.text('Settings')).dx,
      moreOrLessEquals(195, epsilon: 1),
    );
    expect(tester.takeException(), isNull);
  });

  for (final reduced in [false, true]) {
    testWidgets('settings slide and back preserve search (reduced: $reduced)', (
      tester,
    ) async {
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge = FakeBridge()
        ..devicePreferencesValue = phonePreferences(
          motion: reduced ? api.PhoneMotion.reduced : api.PhoneMotion.full,
        );
      final preferences = PhonePreferences(bridge);
      await preferences.load();
      addTearDown(preferences.dispose);
      await tester.pumpWidget(
        PhonePreferencesScope(
          preferences: preferences,
          child: MaterialApp(home: SettingsScreen(bridge: bridge)),
        ),
      );
      await tester.enterText(find.byType(TextField), 'Appearance');
      await tester.pumpAndSettle();
      await tester.tap(
        find.byKey(const ValueKey('settings-destination-appearance')),
      );
      await tester.pump();
      if (reduced) {
        expect(tester.getTopLeft(find.text('Color scheme')).dx, 16);
      } else {
        await tester.pump(const Duration(milliseconds: 75));
        final x = tester.getTopLeft(find.text('Color scheme')).dx;
        expect(x, greaterThan(16));
        expect(x, lessThan(390));
      }
      await tester.pumpAndSettle();
      expect(tester.getTopLeft(find.text('Color scheme')).dx, 16);
      await tester.tap(find.byTooltip('Back to settings'));
      await tester.pumpAndSettle();
      expect(find.text('Appearance'), findsWidgets);
      expect(
        tester
            .state<EditableTextState>(find.byType(EditableText))
            .textEditingValue
            .text,
        'Appearance',
      );
      expect(tester.takeException(), isNull);
    });
  }
}
