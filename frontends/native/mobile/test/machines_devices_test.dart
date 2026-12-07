import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/bridge.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/grabber_sheet.dart';
import 'package:kanto/src/settings/connected_machines_page.dart';
import 'package:kanto/src/settings/paired_devices_section.dart';
import 'package:kanto/src/settings/settings_widgets.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';

Future<void> pump(WidgetTester tester, Widget page) async {
  await tester.pumpWidget(MaterialApp(home: page));
  await tester.pumpAndSettle();
}

class _RejectingBridge extends FakeBridge {
  _RejectingBridge({super.machines});

  bool reject = true;
  int deviceReadFailures = 0;
  int deviceReads = 0;
  final actions = <String>[];

  @override
  Future<void> setDefaultMachine(String id) async {
    actions.add('default:$id');
    if (reject) throw StateError('private default detail');
    await super.setDefaultMachine(id);
  }

  @override
  Future<void> forgetMachine(String id) async {
    actions.add('forget:$id');
    throw StateError('private forget detail');
  }

  @override
  Future<List<api.DeviceRow>> pairedDevices(String machineId) async {
    deviceReads++;
    if (deviceReadFailures > 0) {
      deviceReadFailures--;
      throw StateError('private list detail');
    }
    return super.pairedDevices(machineId);
  }

  @override
  Future<bool> revokeDevice({
    required String machineId,
    required String deviceId,
  }) async {
    actions.add('revoke:$deviceId');
    if (reject) throw StateError('private revoke detail');
    return super.revokeDevice(machineId: machineId, deviceId: deviceId);
  }

  @override
  Future<api.PairingOfferView> createPairingOffer(String machineId) async {
    actions.add('offer:$machineId');
    if (reject) throw StateError('private offer detail');
    return super.createPairingOffer(machineId);
  }
}

class _DetailsBridge extends FakeBridge {
  final reads = <String>[];
  int deviceCount = 1;

  @override
  Future<api.MachineDetails> machineDetails(String machineId) async {
    reads.add(machineId);
    return api.MachineDetails(
      machineId: machineId,
      runtimeId: 'remote-runtime',
      machineName: 'Remote workstation',
      platform: 'linux',
      pairedDeviceCount: deviceCount,
    );
  }
}

void main() {
  test('machine details follow matching invalidations and reconnect baselines',
      () async {
    final bridge = _DetailsBridge();
    final counts = <int>[];
    final initial = Completer<void>();
    final done = bridge.watchMachineDetails('desk').forEach((details) {
      expect(details.machineId, 'desk');
      expect(details.runtimeId, 'remote-runtime');
      counts.add(details.pairedDeviceCount);
      if (!initial.isCompleted) initial.complete();
    });
    await initial.future;

    bridge.deviceCount = 2;
    bridge.machineUpdates
      ..add(const api.MachineUpdate.dataChanged(
        machineId: 'other',
        domain: api.PhoneChangeDomain.machines,
      ))
      ..add(const api.MachineUpdate.dataChanged(
        machineId: 'desk',
        domain: api.PhoneChangeDomain.accounts,
      ));
    await Future<void>.delayed(Duration.zero);
    expect(counts, [1]);

    for (final (domain, count) in [
      (api.PhoneChangeDomain.machines, 2),
      (api.PhoneChangeDomain.configuration, 3),
      (api.PhoneChangeDomain.all, 4),
    ]) {
      bridge.deviceCount = count;
      if (domain == api.PhoneChangeDomain.all) {
        bridge.machineUpdates.add(
          const api.MachineUpdate.reconnecting(reason: 'Disconnected'),
        );
        await Future<void>.delayed(Duration.zero);
        expect(counts, [1, 2, 3]);
      }
      bridge.machineUpdates.add(
        api.MachineUpdate.dataChanged(machineId: 'desk', domain: domain),
      );
      await Future<void>.delayed(Duration.zero);
    }
    await bridge.machineUpdates.close();
    await done;
    expect(bridge.reads, ['desk', 'desk', 'desk', 'desk']);
    expect(counts, [1, 2, 3, 4]);
  });

  Future<void> openName(WidgetTester tester) async {
    await tester.tap(find.text('Name'));
    await tester.pumpAndSettle();
  }

  Future<void> toggleDefault(WidgetTester tester) async {
    await openName(tester);
    await tester.tap(
      find.descendant(
        of: find.widgetWithText(SettingsSwitchRow, 'Open this machine first'),
        matching: find.byType(Switch),
      ),
    );
    await tester.pumpAndSettle();
  }

  bool defaultSwitch(WidgetTester tester) => tester
      .widget<Switch>(
        find.descendant(
          of: find.widgetWithText(SettingsSwitchRow, 'Open this machine first'),
          matching: find.byType(Switch),
        ),
      )
      .value;

  testWidgets(
    'machine actions report rejection without losing the list on refresh',
    (tester) async {
      final bridge = _RejectingBridge(
        machines: [
          api.MachineSummary(
            id: 'desk',
            label: 'Desk computer',
            isDefault: false,
          ),
        ],
      );
      await pump(tester, ConnectedMachinesPage(bridge: bridge));

      await toggleDefault(tester);
      expect(find.text("Couldn't save."), findsOneWidget);
      expect(bridge.machines.single.isDefault, isFalse);
      await openName(tester);
      await tester.tap(find.widgetWithText(PhoneSheetAction, 'Forget machine'));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(PhoneSheetAction, 'Forget'));
      await tester.pumpAndSettle();
      expect(find.text("Couldn't remove the machine."), findsOneWidget);
      expect(banner, findsOneWidget);
      expect(find.textContaining('private'), findsNothing);
      expect(bridge.machines.single.label, 'Desk computer');

      await dismissBanner(tester);
      bridge.reject = false;
      bridge.failPairedReads = 1;
      // A saved change refreshes the list; the failed read retries once.
      final readsBefore = bridge.pairedReads;
      await toggleDefault(tester);
      expect(find.text('Desk computer'), findsWidgets);
      expect(banner, findsNothing);
      expect(find.textContaining('paired read detail'), findsNothing);
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      expect(bridge.pairedReads - readsBefore, 2);
      expect(bridge.actions, ['default:desk', 'forget:desk', 'default:desk']);
      await openName(tester);
      expect(defaultSwitch(tester), isTrue);
    },
  );

  testWidgets(
    'device actions use one toast and a failed refresh keeps the list',
    (tester) async {
      final bridge = _RejectingBridge()
        ..pairedDevicesValue = [
          api.DeviceRow(id: 'phone-1', name: 'Work phone', enabled: true),
        ];
      await pump(
        tester,
        Scaffold(
          body: ListView(
            children: [PairedDevicesSection(bridge: bridge, machineId: 'desk')],
          ),
        ),
      );
      Future<void> revoke() async {
        await tester.tap(find.text('Work phone'));
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(PhoneSheetAction, 'Revoke access'));
        await tester.pumpAndSettle();
      }

      await tester.tap(find.text('Add device'));
      await tester.pumpAndSettle();
      expect(find.text("Couldn't add the device."), findsOneWidget);
      await revoke();
      expect(find.text("Couldn't remove the device."), findsOneWidget);
      expect(banner, findsOneWidget);
      expect(find.text('Work phone'), findsOneWidget);
      expect(find.textContaining('private'), findsNothing);

      await dismissBanner(tester);
      bridge.reject = false;
      bridge.deviceReadFailures = 1;
      await revoke();
      expect(banner, findsNothing);
      expect(find.text('Work phone'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      expect(find.text('Work phone'), findsNothing);
      expect(bridge.deviceReads, 3);
      expect(bridge.actions, [
        'offer:desk',
        'revoke:phone-1',
        'revoke:phone-1',
      ]);
    },
  );

  testWidgets('the default machine shows in its sheet, not as a badge', (
    tester,
  ) async {
    final bridge = FakeBridge(
      machines: [
        api.MachineSummary(id: 'desk', label: 'Desk computer', isDefault: true),
        api.MachineSummary(id: 'lab', label: 'Lab box', isDefault: false),
      ],
    );
    await pump(tester, ConnectedMachinesPage(bridge: bridge));

    // The default machine is shown first and the header switches machines.
    expect(find.text('Desk computer'), findsWidgets);
    expect(find.text('Default'), findsNothing);
    expect(find.text('In use'), findsNothing);
    await openName(tester);
    expect(defaultSwitch(tester), isTrue);
  });

  testWidgets('making a machine the default saves it', (tester) async {
    final bridge = FakeBridge(
      machines: [
        api.MachineSummary(id: 'desk', label: 'Desk computer', isDefault: true),
        api.MachineSummary(id: 'lab', label: 'Lab box', isDefault: false),
      ],
    );
    await pump(tester, ConnectedMachinesPage(bridge: bridge));

    await tester.tap(find.bySemanticsLabel(RegExp('^Settings for Desk')));
    await tester.pumpAndSettle();
    expect(find.text('Settings for'), findsOneWidget);
    await tester.tap(find.text('Lab box').last);
    await tester.pumpAndSettle();
    await toggleDefault(tester);

    expect(bridge.defaultChanges.single, 'lab');
    await openName(tester);
    expect(defaultSwitch(tester), isTrue);
  });

  testWidgets(
    'forgetting a machine asks first and removes it from this phone',
    (tester) async {
      final bridge = FakeBridge(
        machines: [
          api.MachineSummary(id: 'lab', label: 'Lab box', isDefault: false),
        ],
      );
      await pump(tester, ConnectedMachinesPage(bridge: bridge));

      await openName(tester);
      await tester.tap(find.widgetWithText(PhoneSheetAction, 'Forget machine'));
      await tester.pumpAndSettle();
      expect(find.text('Forget Lab box?'), findsOneWidget);
      await tester.tap(find.widgetWithText(PhoneSheetAction, 'Forget'));
      await tester.pumpAndSettle();

      expect(bridge.forgotten.single, 'lab');
      expect(find.text('Lab box'), findsNothing);
      expect(find.text('No machines are paired yet.'), findsOneWidget);
    },
  );

  testWidgets('paired devices open a sheet whose button revokes the device', (
    tester,
  ) async {
    final bridge = FakeBridge(
      machines: [
        api.MachineSummary(id: 'desk', label: 'Desk', isDefault: true),
      ],
    )
      ..pairedDevicesValue = [
        api.DeviceRow(id: 'phone-1', name: 'Work phone', enabled: true),
        api.DeviceRow(id: 'phone-2', name: 'Old tablet', enabled: false),
      ];
    await pump(tester, ConnectedMachinesPage(bridge: bridge));

    expect(find.text('Paired devices'), findsOneWidget);
    expect(find.text('Revoked'), findsOneWidget);
    expect(find.byTooltip('Refresh'), findsNothing);
    await tester.tap(find.text('Work phone'));
    await tester.pumpAndSettle();
    expect(
      find.text('It has to pair again to reconnect. Its chats stay.'),
      findsOneWidget,
    );
    await tester.tap(find.widgetWithText(PhoneSheetAction, 'Revoke access'));
    await tester.pumpAndSettle();

    expect(bridge.revokedDevices.single, 'phone-1');
    expect(find.text('Work phone'), findsNothing);
  });

  testWidgets('Add device shows a code to copy for another device', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..pairingOfferValue = api.PairingOfferView(
        ticket: 'abc-123',
        expiresAt: DateTime.now().millisecondsSinceEpoch ~/ 1000 + 3600,
      );
    await pump(
      tester,
      Scaffold(
        body: ListView(
          children: [PairedDevicesSection(bridge: bridge, machineId: 'desk')],
        ),
      ),
    );

    String? copied;
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') copied = call.arguments['text'];
      return null;
    });
    addTearDown(
      () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
    );
    await tester.tap(find.text('Add device'));
    await tester.pumpAndSettle();

    expect(find.text('Add a device'), findsOneWidget);
    expect(find.text('abc-123'), findsOneWidget);
    await tester.tap(find.widgetWithText(PhoneSheetAction, 'Copy code'));
    await tester.pump();
    await tester.pump();
    expect(copied, 'abc-123');
    expect(find.widgetWithText(PhoneSheetAction, 'Copied'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  group('owner password', () {
    Future<void> openPassword(WidgetTester tester, FakeBridge bridge) async {
      await pump(tester, ConnectedMachinesPage(bridge: bridge));
      await tester.tap(find.text('Password'));
      await tester.pumpAndSettle();
    }

    Finder field(String label) => find.descendant(
      of: find.widgetWithText(PhoneField, label),
      matching: find.byType(TextField),
    );

    List<api.MachineSummary> desk() => [
      api.MachineSummary(id: 'machine-a', label: 'Desk', isDefault: true),
    ];

    testWidgets('a new owner password is saved and the row says so', (
      tester,
    ) async {
      final bridge = FakeBridge(machines: desk())
        ..accountValue = api.AccountStatus(username: 'owner', hasPassword: false);
      await pump(tester, ConnectedMachinesPage(bridge: bridge));
      expect(find.text('Not set'), findsOneWidget);
      await tester.tap(find.text('Password'));
      await tester.pumpAndSettle();

      expect(find.text('Set password'), findsOneWidget);
      expect(find.text('owner'), findsOneWidget);
      expect(field('Current password'), findsNothing);
      await tester.enterText(field('New password'), 'correct horse battery');
      await tester.enterText(
        field('Repeat new password'),
        'correct horse battery',
      );
      await tester.tap(find.widgetWithText(PhoneSheetAction, 'Save'));
      await tester.pumpAndSettle();

      expect(bridge.ownerPasswordSaves.single.machineId, 'machine-a');
      expect(bridge.ownerPasswordSaves.single.currentPassword, isNull);
      expect(bridge.ownerPasswordSaves.single.password, 'correct horse battery');
      expect(find.text('Set password'), findsNothing);
      expect(find.text('Set'), findsOneWidget);
    });

    testWidgets('a rejected password save keeps the sheet and what was typed', (
      tester,
    ) async {
      final bridge = FakeBridge(machines: desk())
        ..accountValue = api.AccountStatus(username: 'owner', hasPassword: true)
        ..ownerPasswordError =
            'The current password is incorrect, or the session has ended.';
      await openPassword(tester, bridge);

      expect(find.text('Change password'), findsOneWidget);
      await tester.enterText(field('Current password'), 'wrong password');
      await tester.enterText(field('New password'), 'correct horse battery');
      await tester.enterText(
        field('Repeat new password'),
        'correct horse battery',
      );
      await tester.tap(find.widgetWithText(PhoneSheetAction, 'Save'));
      await tester.pumpAndSettle();

      expect(bridge.ownerPasswordSaves, isEmpty);
      expect(
        tester.widget<TextField>(field('Repeat new password')).controller!.text,
        'correct horse battery',
      );
      expect(
        find.textContaining('The current password is incorrect'),
        findsNothing,
      );
      expect(find.text("Couldn't save the password."), findsOneWidget);
      await dismissBanner(tester);
      await tester.enterText(field('Repeat new password'), 'updated password');
      await tester.pump();
      expect(find.text("Couldn't save the password."), findsNothing);
    });

    testWidgets('the password row waits for the account and keeps it on a '
        'failed read', (tester) async {
      final bridge = FakeBridge(machines: desk())
        ..accountError = 'private account detail';
      await pump(tester, ConnectedMachinesPage(bridge: bridge));
      expect(find.text('Set'), findsNothing);
      expect(find.text('Not set'), findsNothing);
      expect(find.textContaining('private account detail'), findsNothing);
      await tester.tap(find.text('Password'));
      await tester.pumpAndSettle();
      expect(find.text('Set password'), findsNothing);

      bridge.accountError = null;
      bridge.accountValue = api.AccountStatus(
        username: 'Jamie',
        hasPassword: true,
      );
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      expect(find.text('Set'), findsOneWidget);
    });
  });
}
