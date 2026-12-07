import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:kanto/src/settings/phone_settings_dropdown.dart';
import 'package:kanto/src/settings/settings_screen.dart';
import 'package:kanto/src/settings/settings_widgets.dart';

import 'support/fake_bridge.dart';

/// Opens a Settings row, dragging the landing list down to it first.
Future<void> openRow(WidgetTester tester, String row) async {
  await tester.dragUntilVisible(
    find.text(row),
    find.byType(ListView),
    const Offset(0, -200),
  );
  await tester.ensureVisible(find.text(row));
  await tester.pumpAndSettle();
  await tester.tap(find.text(row));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('network and import open real pages without a chosen machine', (
    tester,
  ) async {
    await tester.pumpWidget(
      MaterialApp(home: SettingsScreen(bridge: FakeBridge())),
    );
    await tester.pumpAndSettle();

    // Network settings live on Machines, which says when none is paired.
    await openRow(tester, 'Machines');
    expect(find.text('No machines are paired yet.'), findsOneWidget);
    expect(find.text('Add proxy'), findsNothing);
    await tester.tap(find.byTooltip('Back to settings').last);
    await tester.pumpAndSettle();

    await openRow(tester, 'Import & export');
    expect(find.text('Import & export'), findsOneWidget);
    expect(
      find.text('Choose a machine for agent or chat backups.'),
      findsOneWidget,
    );
    final scope = tester.widget<PhoneSettingsDropdown<String>>(
      find.byWidgetPredicate(
        (widget) =>
            widget is PhoneSettingsDropdown<String> &&
            widget.title == 'Export',
      ),
    );
    expect(scope.initialValue, 'shortcuts');
    expect(scope.items.map((item) => item.value), ['shortcuts']);
    expect(
      tester.widget<PhoneAddRow>(find.byType(PhoneAddRow)).onTap,
      isNotNull,
    );
    expect(
      tester.widget<PhoneSettingsTile>(
        find.widgetWithText(PhoneSettingsTile, 'Import'),
      ).onTap,
      isNotNull,
    );
  });
}
