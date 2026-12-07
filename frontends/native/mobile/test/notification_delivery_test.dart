import 'dart:async';
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/notification_delivery.dart';
import 'package:kanto/src/settings/phone_preferences.dart';

import 'support/fake_bridge.dart';

class _NotificationBridge extends FakeBridge {
  _NotificationBridge() : super(machines: const [a, b]);
  static const a = api.MachineSummary(id: 'a', label: 'Computer', isDefault: true);
  static const b = api.MachineSummary(id: 'b', label: 'Other', isDefault: false);
  final cursors = <(String, BigInt?)>[];
  final opens = <String>[];
  final closes = <String>[];
  final watches = <String, StreamController<api.MachineUpdate>>{};
  int current = 10;

  @override
  Stream<api.MachineUpdate> watchMachine(String machineId) {
    opens.add(machineId);
    return (watches[machineId] = StreamController(
      onCancel: () { closes.add(machineId); },
    )).stream;
  }

  void push(String id, api.PhoneChangeDomain domain) => watches[id]!.add(
    api.MachineUpdate.dataChanged(machineId: id, domain: domain),
  );

  @override
  Future<String> notificationPage(String machineId, BigInt? after) async {
    cursors.add((machineId, after));
    final hasNew = after != null && after.toInt() < current;
    return jsonEncode({
      'runtime_id': machineId,
      'baseline': current,
      'next': current,
      'more': false,
      'open_requests': <String>[],
      'events': hasNew
          ? [{'event_id': 'finished-$current', 'cursor': current, 'kind': 'completion'}]
          : [],
    });
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('quiet hours cover midnight and exclude the end minute', () {
    final value = changeNotification(defaultNotifications, 'quiet', true);
    expect(quietNow(value, DateTime(2026, 1, 1, 22)), isTrue);
    expect(quietNow(value, DateTime(2026, 1, 2, 6, 59)), isTrue);
    expect(quietNow(value, DateTime(2026, 1, 2, 7)), isFalse);
    expect(quietNow(value, DateTime(2026, 1, 1, 21, 59)), isFalse);
    expect(
      quietNow(
        changeNotification(value, 'quiet', false),
        DateTime(2026, 1, 1, 23),
      ),
      isFalse,
    );
  });

  Future<(NotificationDelivery, _NotificationBridge, List<String>)> reader() async {
    final bridge = _NotificationBridge();
    final preferences = PhonePreferences(bridge);
    addTearDown(preferences.dispose);
    await preferences.load();
    await preferences.update((saved) => saved.copyWith(
      notifications: changeNotification(defaultNotifications, 'completion', true),
    ));
    final shown = <String>[];
    final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(NotificationDelivery.channel, (call) async {
      if (call.method == 'permission') return 'granted';
      if (call.method == 'show') shown.add(call.arguments['id'] as String);
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(NotificationDelivery.channel, null));
    final delivery = NotificationDelivery(bridge, preferences);
    addTearDown(delivery.dispose);
    await delivery.start();
    delivery.updateMachines(const [_NotificationBridge.a, _NotificationBridge.b]);
    bridge.push('a', api.PhoneChangeDomain.all);
    await pumpEventQueue();
    return (delivery, bridge, shown);
  }

  test('a committed push reads and delivers once with no idle reads', () async {
    final (_, bridge, shown) = await reader();
    expect(bridge.cursors, [('a', null)]);
    bridge.current = 11;
    bridge.push('a', api.PhoneChangeDomain.notifications);
    await pumpEventQueue();
    expect(shown, ['a:finished-11']);
    expect(bridge.cursors, [('a', null), ('a', BigInt.from(10))]);
  });

  test('reconnect replaces only its reader and skips earlier notices', () async {
    final (delivery, bridge, shown) = await reader();
    bridge.current = 11;
    expect(await delivery.reconnect('a'), isTrue);
    expect(bridge.opens, ['a', 'b', 'a']);
    expect(bridge.closes, ['a']);
    expect(bridge.cursors.last, ('a', null));
    bridge.push('a', api.PhoneChangeDomain.all);
    await pumpEventQueue();
    expect(delivery.linkFor('a'), NotificationLink.connected);
    expect(shown, isEmpty);
    bridge.current = 12;
    bridge.push('a', api.PhoneChangeDomain.notifications);
    await pumpEventQueue();
    expect(shown, ['a:finished-12']);
  });

  test(
    'every notification choice and quiet times persist without changing other preferences',
    () async {
      final bridge = FakeBridge();
      final preferences = PhonePreferences(bridge);
      await preferences.load();
      var value = changeNotification(defaultNotifications, 'bot_ask', false);
      expect(notificationEnabled(value, 'bot_ask'), isFalse);
      expect(notificationLabels['bot_ask'], 'Approval needed');
      for (final kind in [
        'completion',
        'bot_ask',
        'question',
        'failure',
        'low_quota',
        'schedule',
        'reset_expiry',
        'sound',
        'quiet',
      ]) {
        value = changeNotification(value, kind, true);
        await preferences.update(
          (saved) => saved.copyWith(notifications: value),
        );
        expect(
          notificationEnabled(
            bridge.devicePreferencesValue.notifications!,
            kind,
          ),
          true,
        );
      }
      final reloaded = PhonePreferences(bridge);
      await reloaded.load();
      expect(reloaded.value!.notifications, value);
      expect(reloaded.value!.codeSize, preferences.value!.codeSize);
      reloaded.dispose();
      preferences.dispose();
    },
  );
}
