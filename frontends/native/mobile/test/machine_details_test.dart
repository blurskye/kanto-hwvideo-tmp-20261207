import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/machine_details.dart';
import 'package:kanto/src/theme.dart';

import 'support/machine_details_fixture.dart';

void main() {
  testWidgets('details only show measured values for the selected machine', (tester) async {
    final bridge = MachineDetailsFixture();
    await tester.pumpWidget(MaterialApp(
      theme: kantoTheme(Brightness.light),
      home: Scaffold(body: MachineDetailsView(bridge: bridge, machineId: 'selected')),
    ));
    expect(bridge.requests, ['selected']);
    expect(find.byType(LinearProgressIndicator), findsOneWidget);
    bridge.response.completeError(StateError('private detail'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't load machine details."), findsOneWidget);
    expect(find.textContaining('private detail'), findsNothing);
    final retry = find.widgetWithText(TextButton, 'Try again');
    bridge.response = Completer();
    await tester.tap(retry);
    await tester.pump();
    expect(retry, findsNothing);
    expect(find.byType(LinearProgressIndicator), findsOneWidget);
    bridge.response.complete(const api.MachineDetails(
      machineId: 'selected', runtimeId: 'authenticated', pairedDeviceCount: 2,
    ));
    await tester.pumpAndSettle();
    expect(bridge.requests, ['selected', 'selected']);
    expect(find.text('Paired devices'), findsOneWidget);
    expect(find.text('2'), findsOneWidget);
    expect(find.text('Platform'), findsNothing);
    expect(find.text('Machine name'), findsNothing);
  });
}
