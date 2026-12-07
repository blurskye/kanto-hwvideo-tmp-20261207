import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/about_page.dart';
import 'package:kanto/src/settings/settings_form_dialog.dart';

import 'package:kanto/src/theme.dart';

import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';

Future<void> pump(WidgetTester tester, Widget page) async {
  await tester.pumpWidget(
    MaterialApp(
      theme: autoUpdateGoldenFiles ? kantoTheme(Brightness.dark) : null,
      debugShowCheckedModeBanner: !autoUpdateGoldenFiles,
      home: page,
    ),
  );
  await tester.pumpAndSettle();
}

class _RecoveringAboutBridge extends FakeBridge {
  int metadataReads = 0;
  int licenceReads = 0;

  @override
  Future<String> updateSettings(String machineId) async {
    if (++metadataReads == 1) throw StateError('private metadata failure');
    return super.updateSettings(machineId);
  }

  @override
  Future<String> serverLicences(String machineId) async {
    if (++licenceReads == 1) throw StateError('private licence read');
    if (licenceReads == 2) return super.serverLicences(machineId);
    return '{"build_id":"build-two","complete":true,"notices":[{"package":"Recovered","version":"2","expression":"MIT","notice":"Exact second notice"}]}';
  }
}

void main() {
  if (autoUpdateGoldenFiles) setUpAll(loadPhoneFonts);
  const package = MethodChannel('bot.kanto.flutter/app');
  setUp(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(package, (_) async => '0.1.0');
  });
  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(package, null);
  });
  testWidgets('Server health reads the safe report only on request', (
    tester,
  ) async {
    if (autoUpdateGoldenFiles) {
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
    }
    final bridge = FakeBridge()
      ..diagnosticsValue = const api.DiagnosticsView(
        runtimeId: 'runtime-one',
        endpointId: 'endpoint-one',
        address: 'relay.example:443',
        protocolVersion: 1,
      );
    final bundle =
        jsonDecode(bridge.diagnosticsBundleValue) as Map<String, dynamic>;
    bundle['observed_at'] = 1793664000;
    bundle['checks'].add({'name': 'private_check', 'state': 'ok'});
    bundle['events'].add({
      'at': 1793664000,
      'operation': 'private_operation',
      'outcome': 'failed',
    });
    bridge.diagnosticsBundleValue = jsonEncode(bundle);
    Object? copied;
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') copied = call.arguments['text'];
      return null;
    });
    addTearDown(
      () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
    );
    await pump(tester, AboutUpdatesPage(bridge: bridge, machineId: 'desk'));

    expect(bridge.diagnosticsBundleCalls, 0);
    expect(bridge.diagnosticsCalls, 0);
    expect(find.text('Server health'), findsOneWidget);
    expect(find.text('Copy report'), findsNothing);
    await tester.tap(find.text('Run check'));
    await tester.pumpAndSettle();
    expect(bridge.diagnosticsBundleCalls, 1);
    expect(bridge.diagnosticsCalls, 1);
    final context = tester.element(find.byType(AboutUpdatesPage));
    final l10n = MaterialLocalizations.of(context);
    final local = DateTime.fromMillisecondsSinceEpoch(1793664000000);
    final when =
        '${l10n.formatShortDate(local)}, '
        '${l10n.formatTimeOfDay(TimeOfDay.fromDateTime(local))}';
    expect(find.text('Checked $when'), findsOneWidget);
    expect(find.text('Connected to relay.example:443'), findsOneWidget);
    expect(find.text('Check again'), findsOneWidget);
    // A check that works stays quiet; a failed event gets one row.
    expect(find.text('Storage'), findsNothing);
    expect(find.text('Available'), findsNothing);
    expect(find.text('Activity'), findsOneWidget);
    expect(find.text('Failed'), findsOneWidget);
    expect(find.textContaining(' · '), findsNothing);
    for (final raw in [
      'SQLite is available',
      'Messages are left out',
      'private_',
      'Protected backups are not available',
    ]) {
      expect(find.textContaining(raw), findsNothing);
    }
    if (autoUpdateGoldenFiles) {
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/capture_diagnostics.png'),
      );
    }
    await tester.tap(find.text('Copy report'));
    await tester.pump();
    expect(jsonDecode(copied as String), bundle);
    expect(find.text('Copied'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 1600));
    expect(find.text('Copy report'), findsOneWidget);
  });

  testWidgets('a rejected check keeps the last report and shows one toast', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pump(tester, AboutUpdatesPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.text('Run check'));
    await tester.pumpAndSettle();
    bridge.diagnosticsBundleValue = 'private diagnostic failure';
    await tester.tap(find.text('Check again'));
    await tester.pumpAndSettle();
    expect(bridge.diagnosticsBundleCalls, 2);
    expect(find.text('Server connection'), findsOneWidget);
    expect(find.text("Couldn't reach the machine."), findsOneWidget);
    expect(find.textContaining('private diagnostic failure'), findsNothing);
  });

  testWidgets('a background read silently recovers the installed version', (
    tester,
  ) async {
    final bridge = _RecoveringAboutBridge();
    await pump(tester, AboutUpdatesPage(bridge: bridge, machineId: 'desk'));
    expect(find.textContaining('private metadata failure'), findsNothing);
    expect(find.text("Couldn't check."), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(bridge.metadataReads, 2);
    // A manual install says who updates it and offers no button.
    expect(find.text('Managed by whoever installed Kanto'), findsOneWidget);
    expect(find.text('Check for updates'), findsNothing);
    expect(find.text('Licences'), findsOneWidget);
    expect(find.text('App licences'), findsNothing);
    expect(find.text('Server licences'), findsNothing);

    await tester.ensureVisible(find.text('Installation details'));
    await tester.pump();
    await tester.tap(find.text('Installation details'));
    await tester.pumpAndSettle();
    expect(find.text('Kanto app'), findsOneWidget);
    expect(find.text('Kanto server'), findsOneWidget);
    expect(find.text('0.1.0'), findsNWidgets(2));
    expect(find.text('build-one'), findsOneWidget);
    expect(find.text('Linux'), findsOneWidget);
  });

  FakeBridge updateBridge() => FakeBridge()
    ..updateSettingsValue =
        '{"runtime_id":"server-one","revision":7,"daemon":{"version":"0.1.0"},"update_support":{"state":"installation_owner","policy":"review"}}'
    ..updateCheckValue =
        '{"state":"available","checked_at":"2026-11-03","candidate":{"version":"0.1.1"},"candidate_id":"candidate-one"}';

  Future<void> review(WidgetTester tester, FakeBridge bridge) async {
    await pump(tester, AboutUpdatesPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.text('Check for updates'));
    await tester.pumpAndSettle();
    expect(bridge.updateChecks, [7]);
    await tester.tap(find.text('Review'));
    await tester.pumpAndSettle();
    expect(bridge.updatePreviews, [(7, 'candidate-one')]);
  }

  testWidgets('updates apply only the reviewed candidate and preview', (
    tester,
  ) async {
    final bridge = updateBridge()
      ..updateOutcomeValue =
          '{"state":"applied","installed":{"version":"0.1.1"}}';
    await review(tester, bridge);
    bridge.updateSettingsValue =
        '{"runtime_id":"server-one","revision":8,"daemon":{"version":"0.1.1"},"update_support":{"state":"installation_owner","policy":"review"}}';
    await tester.tap(find.text('Update server').last);
    await tester.pumpAndSettle();
    final request =
        jsonDecode(bridge.updateApplies.single) as Map<String, dynamic>;
    expect(request['expected_revision'], 7);
    expect(request['preview_id'], 'preview-one');
    expect(request['candidate_id'], 'candidate-one');
    expect(request['operation_id'], startsWith('phone-update-'));
    expect(find.text('Updated to 0.1.1.'), findsOneWidget);
    expect(find.text('Version 0.1.1'), findsOneWidget);
    await tester.tap(find.text('Check for updates'));
    await tester.pumpAndSettle();
    expect(bridge.updateChecks, [7, 8]);
  });

  testWidgets('a blocked update uses one safe toast', (tester) async {
    if (autoUpdateGoldenFiles) {
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
    }
    final bridge = updateBridge()
      ..updateOutcomeValue =
          '{"state":"blocked","reason":"private update detail"}';
    await review(tester, bridge);
    await tester.tap(find.text('Update server').last);
    await tester.pumpAndSettle();
    expect(bridge.updateApplies, hasLength(1));
    expect(find.text("Couldn't update."), findsOneWidget);
    if (autoUpdateGoldenFiles) {
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/capture_update_toast.png'),
      );
    }
    expect(find.textContaining('private update detail'), findsNothing);
    expect(find.text('Version 0.1.0'), findsOneWidget);
  });

  testWidgets('blocked preview cannot install an update', (tester) async {
    final bridge = updateBridge()
      ..updatePreviewValue =
          '{"expected_revision":7,"candidate_id":"candidate-one","preview_id":"preview-one","impact":{"explanation":"Server restarts"},"can_apply":false,"blocked_reason":"Finish unsent work first."}';
    await review(tester, bridge);
    expect(find.text('Finish unsent work first.'), findsOneWidget);
    expect(find.text('Server restarts'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Update server'), findsNothing);
    expect(bridge.updateApplies, isEmpty);
  });

  testWidgets('lost update reply is checked without repeating installation', (
    tester,
  ) async {
    final bridge = updateBridge()..updateApplyFails = true;
    await review(tester, bridge);
    await tester.tap(find.text('Update server').last);
    await tester.pumpAndSettle();
    expect(find.byType(SettingsFormDialog), findsOneWidget);
    expect(find.textContaining('Connection lost.'), findsNothing);
    expect(find.text("Couldn't save."), findsNothing);
    expect(
      tester
          .widget<FilledButton>(
            find.widgetWithText(FilledButton, 'Update server'),
          )
          .onPressed,
      isNull,
    );
    expect(bridge.updateApplies, hasLength(1));
    // The sheet closes on a tap outside it.
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(find.text("The last update wasn't confirmed"), findsOneWidget);
    await tester.tap(find.text('Check'));
    await tester.pumpAndSettle();
    final request =
        jsonDecode(bridge.updateApplies.single) as Map<String, dynamic>;
    expect(bridge.updateStatusChecks, [request['operation_id']]);
    expect(bridge.updateApplies, hasLength(1));
  });

  testWidgets('the Diagnostics heading lines up with Update server', (
    tester,
  ) async {
    await pump(tester, AboutUpdatesPage(bridge: updateBridge(), machineId: 'desk'));
    expect(
      tester.getTopLeft(find.text('Diagnostics')).dx,
      tester.getTopLeft(find.text('Update server')).dx,
    );
  });

  testWidgets('licences keep this app and reload the server notices', (
    tester,
  ) async {
    final bridge = _RecoveringAboutBridge();
    await pump(tester, AboutUpdatesPage(bridge: bridge, machineId: 'desk'));
    await tester.ensureVisible(find.text('Licences'));
    await tester.pump();
    await tester.tap(find.text('Licences'));
    await tester.pumpAndSettle();
    expect(find.text('This app').hitTestable(), findsOneWidget);
    // The first read failed on its own: no error, just a way to try again.
    expect(find.text("Couldn't check server licences."), findsNothing);
    expect(find.textContaining('private licence read'), findsNothing);
    expect(bridge.licenceReads, 1);

    await tester.tap(find.text('Try again'));
    await tester.pumpAndSettle();
    expect(bridge.licenceReads, 2);
    expect(find.text('Try again'), findsNothing);
    expect(find.text('List may be incomplete'), findsOneWidget);
    await tester.tap(find.text('Test package 1 · MIT'));
    await tester.pumpAndSettle();
    expect(find.text('Exact notice Ω\r\n'), findsOneWidget);
    expect(find.text('Copy'), findsOneWidget);

    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Licences'));
    await tester.pumpAndSettle();
    expect(bridge.licenceReads, 3);
    expect(find.text('List may be incomplete'), findsNothing);
    expect(find.text('Test package 1 · MIT'), findsNothing);
    expect(find.text('Recovered 2 · MIT'), findsOneWidget);
  });
}
