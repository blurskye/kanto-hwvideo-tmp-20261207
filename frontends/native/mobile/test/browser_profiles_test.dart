import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/grabber_sheet.dart';
import 'package:kanto/src/settings/browser_profiles_page.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:kanto/src/settings/phone_settings_dropdown.dart';
import 'package:kanto/src/theme.dart';

import 'support/banner.dart';
import 'support/browser_profiles_fixture.dart';

Future<void> _pumpPage(WidgetTester tester, BrowserProfilesFixture bridge) async {
  tester.view.physicalSize = const Size(390, 1200);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(MaterialApp(
    theme: kantoTheme(Brightness.light),
    home: BrowserProfilesPage(bridge: bridge, machineId: 'a'),
  ));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('clear browsing data asks first, then says it cleared', (
    tester,
  ) async {
    final bridge = BrowserProfilesFixture();
    await _pumpPage(tester, bridge);
    expect(find.text('Browsing data'), findsOneWidget);

    await tester.tap(find.text('Clear browsing data'));
    await tester.pumpAndSettle();
    expect(find.text('Clear browsing data?'), findsOneWidget);
    expect(
      find.text(
        'Saved pages and history in the Kanto browser are removed. '
        'Sign-ins stay.',
      ),
      findsOneWidget,
    );
    // The confirm sheet closes on a tap outside it.
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(bridge.browsingDataClears, 0);

    await tester.tap(find.text('Clear browsing data'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Clear'));
    await tester.pumpAndSettle();
    expect(bridge.browsingDataClears, 1);
    expect(find.text('Cleared'), findsOneWidget);
  });

  testWidgets('a failed clear says so in one line', (tester) async {
    final bridge = BrowserProfilesFixture()..clearBrowsingDataFails = true;
    await _pumpPage(tester, bridge);
    await tester.tap(find.text('Clear browsing data'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Clear'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't clear browsing data."), findsOneWidget);
    expect(find.textContaining('private detail'), findsNothing);
  });

  testWidgets('an unconfirmed agent change keeps the selection and says so', (
    tester,
  ) async {
    final bridge = BrowserProfilesFixture();
    await tester.pumpWidget(MaterialApp(
      theme: kantoTheme(Brightness.light),
      home: BrowserProfilesPage(bridge: bridge, machineId: 'a'),
    ));
    await tester.pumpAndSettle();
    final picker = find.byType(PhoneSettingsDropdown<String>);
    await tester.tap(picker);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(PhoneSheetRow, 'Work'));
    await tester.pumpAndSettle();
    bridge.reply.completeError(StateError('private detail'));
    await tester.pumpAndSettle();
    expect(find.text('Separate session (signed out)'), findsOneWidget);
    expect(bannerWith("Couldn't confirm the profile change."), findsOneWidget);
    await waitOutBanner(tester);
    expect(banner, findsNothing);
    expect(find.text('Separate session (signed out)'), findsOneWidget);
  });

  const cases = [
    ('create', 'Save'),
    ('rename', 'Save'),
    ('set_default', 'Make default'),
    ('delete', 'Delete'),
    ('set_agent', 'Agent profile'),
  ];
  for (final (action, label) in cases) {
    for (final succeeds in [false, true]) {
      testWidgets('$action profile: pending and completion ($succeeds)', (tester) async {
        final bridge = BrowserProfilesFixture();
        await tester.pumpWidget(MaterialApp(
          theme: kantoTheme(Brightness.light),
          home: BrowserProfilesPage(bridge: bridge, machineId: 'a'),
        ));
        await tester.pumpAndSettle();
        final staleDelete = action == 'delete' && !succeeds;
        Future<void>? refresh;
        if (staleDelete) {
          bridge.refreshGate = Completer<void>();
          refresh = tester.widget<PhoneSettingsDetail>(
            find.byType(PhoneSettingsDetail),
          ).onRefresh!();
        }
        Finder control;
        if (action == 'set_agent') {
          control = find.byType(PhoneSettingsDropdown<String>);
          await tester.tap(control);
          await tester.pumpAndSettle();
          await tester.tap(find.text('Work').last);
        } else {
          await tester.tap(find.text(action == 'create' ? 'Add profile' : 'Work').first);
          await tester.pumpAndSettle();
          if (action == 'create' || action == 'rename') {
            await tester.enterText(find.byType(TextField), 'Research');
            await tester.pump();
          }
          control = switch (action) {
            'set_default' => find.widgetWithText(OutlinedButton, label),
            'delete' => find.widgetWithText(TextButton, label),
            _ => find.widgetWithText(FilledButton, label),
          };
          await tester.tap(control);
          if (action == 'delete') {
            await tester.pumpAndSettle();
            expect(find.text('Delete Work?'), findsOneWidget);
            if (staleDelete) {
              bridge.revision = 6;
              bridge.profiles['work'] = 'Renamed work';
              bridge.refreshGate!.complete();
              await refresh;
              await tester.pumpAndSettle();
            }
            await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
          }
        }
        await tester.pumpAndSettle();
        expect(bridge.writes.single['expected_revision'], 5);
        final change = bridge.writes.single['change'] as Map<String, dynamic>;
        expect(change['action'], action);
        if (action == 'set_agent') expect(change, {'action': 'set_agent', 'id': 'work'});
        final widget = tester.widget(control);
        expect(switch (widget) {
          ButtonStyleButton(:final onPressed) => onPressed,
          PhoneSettingsDropdown<String>(:final onChanged) => onChanged,
          _ => throw StateError('Wrong control'),
        }, isNull);
        if (succeeds || staleDelete) {
          bridge.reply.complete();
        } else {
          bridge.reply.completeError(StateError('private detail'));
        }
        await tester.pumpAndSettle();
        final message = switch (action) {
          'set_agent' => "Couldn't confirm the profile change.",
          'set_default' => "Couldn't change the default profile.",
          'delete' when staleDelete =>
            'Profiles changed. Review them before trying again.',
          'delete' => "Couldn't delete the profile.",
          _ => "Couldn't save the profile.",
        };
        expect(find.text(message), succeeds ? findsNothing : findsOneWidget);
        expect(find.textContaining('private detail'), findsNothing);
        if (staleDelete) {
          expect(bridge.profiles['work'], 'Renamed work');
          await tester.tap(control);
          await tester.pumpAndSettle();
          expect(find.text('Delete Renamed work?'), findsOneWidget);
          expect(bridge.writes, hasLength(1));
        }
        if (!succeeds) return;
        switch (action) {
          case 'create' || 'rename': expect(find.text('Research').hitTestable(), findsOneWidget);
          case 'set_default': expect(find.text('This is the default'), findsOneWidget);
          case 'delete': expect(find.text('Work'), findsNothing);
          case 'set_agent': expect(tester.widget<PhoneSettingsDropdown<String>>(control).initialValue, 'work');
        }
      });
    }
  }
}
