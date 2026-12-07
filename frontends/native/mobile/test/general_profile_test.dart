import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/grabber_sheet.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/general_profile_page.dart';
import 'package:kanto/src/settings/notification_delivery.dart';
import 'package:kanto/src/settings/phone_preferences.dart';
import 'package:kanto/src/settings/settings_widgets.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';

Future<void> pumpPage(
  WidgetTester tester,
  FakeBridge bridge, {
  String? machineId = 'machine-a',
  Future<void> Function(String machineId)? onOpenMachine,
  VoidCallback? onMachinesChanged,
}) async {
  final preferences = PhonePreferences(bridge);
  await preferences.load();
  await tester.pumpWidget(
    MaterialApp(
      home: PhonePreferencesScope(
        preferences: preferences,
        child: GeneralProfilePage(
          bridge: bridge,
          machineId: machineId,
          onOpenMachine: onOpenMachine ?? ((_) async {}),
          onMachinesChanged: onMachinesChanged,
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

/// Lower rows are built as they scroll in.
Future<void> scrollTo(WidgetTester tester, Finder finder) async {
  await tester.scrollUntilVisible(
    finder,
    150,
    scrollable: find.byType(Scrollable).first,
  );
  await tester.pumpAndSettle();
}

Finder switchOf(String title) => find.descendant(
  of: find.widgetWithText(SettingsSwitchRow, title),
  matching: find.byType(Switch),
);

class _DetailsBridge extends FakeBridge {
  _DetailsBridge({super.machines});

  final offline = <String>{};

  @override
  Future<api.MachineDetails> machineDetails(String machineId) async {
    if (offline.contains(machineId)) throw StateError('private detail');
    return api.MachineDetails(
      machineId: machineId,
      runtimeId: 'runtime-$machineId',
      platform: 'linux',
      pairedDeviceCount: 1,
    );
  }
}

List<api.MachineSummary> _machines() => [
  api.MachineSummary(id: 'machine-a', label: 'Desk', isDefault: true),
  api.MachineSummary(id: 'machine-b', label: 'Lab box', isDefault: false),
];

void main() {
  testWidgets('machine rows show their meta, the one in use, and open it', (
    tester,
  ) async {
    final bridge = _DetailsBridge(machines: _machines())
      ..offline.add('machine-b');
    final opened = <String>[];
    await pumpPage(
      tester,
      bridge,
      onOpenMachine: (id) async => opened.add(id),
    );

    expect(find.text('Linux · 1 device'), findsOneWidget);
    expect(find.text('Offline'), findsOneWidget);
    expect(find.text('In use'), findsOneWidget);
    expect(find.textContaining('private detail'), findsNothing);
    await tester.tap(find.text('Lab box'));
    await tester.pumpAndSettle();
    expect(opened, ['machine-b']);
  });

  testWidgets('Add remote machine opens the pairing sheet and pairs', (
    tester,
  ) async {
    final bridge = FakeBridge(machines: _machines())
      ..failPairs = 1
      ..pairResult = api.MachineSummary(
        id: 'machine-c',
        label: 'New box',
        isDefault: false,
      );
    var changed = 0;
    await pumpPage(tester, bridge, onMachinesChanged: () => changed++);

    await tester.tap(find.text('Add remote machine'));
    await tester.pumpAndSettle();
    expect(find.text('Add a machine'), findsOneWidget);
    expect(find.text('Pairing code'), findsOneWidget);
    final continueButton = find.widgetWithText(PhoneSheetAction, 'Continue');
    expect(
      tester.widget<PhoneSheetAction>(continueButton).onPressed,
      isNull,
    );

    await tester.enterText(
      find.byKey(const ValueKey('pairing-code')),
      ' kanto-device-x ',
    );
    await tester.pump();
    await tester.tap(continueButton);
    await tester.pumpAndSettle();
    expect(find.text("Couldn't connect to that machine."), findsOneWidget);
    expect(find.textContaining('private pairing detail'), findsNothing);
    expect(find.text('Add a machine'), findsOneWidget);

    await tester.tap(continueButton);
    await tester.pumpAndSettle();
    expect(bridge.pairTickets, ['kanto-device-x', 'kanto-device-x']);
    expect(find.text('Add a machine'), findsNothing);
    expect(changed, 1);
  });

  testWidgets('a machine that needs its owner first keeps the sheet open', (
    tester,
  ) async {
    final bridge = _OwnerFirstBridge(machines: _machines());
    await pumpPage(tester, bridge);

    await tester.tap(find.text('Add remote machine'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const ValueKey('pairing-code')), 'code');
    await tester.pump();
    await tester.tap(find.widgetWithText(PhoneSheetAction, 'Continue'));
    await tester.pumpAndSettle();
    expect(
      find.text('Set up the owner on another device first.'),
      findsOneWidget,
    );
  });

  testWidgets('a switch saves the setting on this phone', (tester) async {
    final bridge = FakeBridge();
    await pumpPage(tester, bridge);

    final contextSwitch = switchOf('Context sent to the model');
    await scrollTo(tester, contextSwitch);
    await tester.tap(contextSwitch);
    await tester.pumpAndSettle();

    expect(bridge.devicePreferencesSaves.single.showContextInjection, isTrue);
    expect(tester.widget<Switch>(contextSwitch).value, isTrue);
  });

  testWidgets('a setting the phone cannot save goes back to its old value', (
    tester,
  ) async {
    final bridge = FakeBridge()..devicePreferencesSaveFails = true;
    await pumpPage(tester, bridge);

    final stats = switchOf('Response stats');
    await scrollTo(tester, stats);
    await tester.tap(stats);
    await tester.pumpAndSettle();

    expect(tester.widget<Switch>(stats).value, isFalse);
    expect(banner, findsOneWidget);
    expect(find.text("Couldn't save."), findsOneWidget);
  });

  testWidgets('Open with, paste, sound and delete prompts are saved', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pumpPage(tester, bridge);

    await tester.tap(find.text('Dashboard'));
    await tester.pumpAndSettle();
    expect(
      bridge.devicePreferencesSaves.last.startupDestination,
      api.PhoneStartupDestination.dashboard,
    );

    for (final (title, saved) in <(String, bool Function(api.DevicePreferences))>[
      ('Paste files as attachments', (value) => value.pasteFiles ?? true),
      ('Copy buttons', (value) => value.clipboardCopy),
      (
        'Sound when a chat ends',
        (value) => (value.notifications ?? defaultNotifications).sound,
      ),
      ('Ask before deleting a chat', (value) => value.confirmDelete),
    ]) {
      await scrollTo(tester, switchOf(title));
      final before = tester.widget<Switch>(switchOf(title)).value;
      await tester.tap(switchOf(title));
      await tester.pumpAndSettle();
      expect(saved(bridge.devicePreferencesSaves.last), !before, reason: title);
      expect(tester.widget<Switch>(switchOf(title)).value, !before);
    }
  });

  testWidgets('the send key choice is saved on this phone', (tester) async {
    final bridge = FakeBridge();
    await pumpPage(tester, bridge);

    await scrollTo(tester, find.text('Ctrl+Enter'));
    await tester.tap(find.text('Enter'));
    await tester.pumpAndSettle();

    expect(
      bridge.devicePreferencesSaves.single.sendShortcut,
      api.PhoneSendShortcut.enter,
    );
  });

  testWidgets('a rejected send key choice shows one toast and rolls back', (
    tester,
  ) async {
    final bridge = FakeBridge()..devicePreferencesSaveFails = true;
    await pumpPage(tester, bridge);
    await scrollTo(tester, find.text('Ctrl+Enter'));
    await tester.tap(find.text('Enter'));
    await tester.pumpAndSettle();

    expect(find.text("Couldn't save."), findsOneWidget);
    expect(banner, findsOneWidget);
    expect(
      PhonePreferencesScope.of(
        tester.element(find.byType(GeneralProfilePage)),
      ).value?.sendShortcut,
      api.PhoneSendShortcut.controlEnter,
    );
    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();
    expect(banner, findsNothing);
  });

  testWidgets('General keeps its machines when the read after pairing fails', (
    tester,
  ) async {
    final bridge = FakeBridge(machines: _machines())
      ..pairResult = api.MachineSummary(
        id: 'machine-c',
        label: 'New box',
        isDefault: false,
      );
    await pumpPage(tester, bridge);
    expect(find.text('Desk'), findsOneWidget);

    await tester.tap(find.text('Add remote machine'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const ValueKey('pairing-code')), 'code');
    await tester.pump();
    bridge.failPairedReads = 1;
    await tester.tap(find.widgetWithText(PhoneSheetAction, 'Continue'));
    await tester.pumpAndSettle();
    expect(find.text('Desk'), findsOneWidget);
    expect(find.textContaining('paired read detail'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(bridge.pairedReads, 3);
  });
}

class _OwnerFirstBridge extends FakeBridge {
  _OwnerFirstBridge({super.machines});

  @override
  Future<api.MachineSummary?> pairMachine(String ticket) async => null;
}
