import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../bridge.dart';
import '../rust/api.dart' as api;
import 'phone_preferences.dart';

const defaultNotifications = api.PhoneNotifications(
  completion: false,
  botAsk: true,
  question: false,
  failure: false,
  quota: false,
  schedule: false,
  resetExpiry: false,
  sound: false,
);

const notificationLabels = {
  'completion': 'Run finished',
  'bot_ask': 'Approval needed',
  'question': 'Question for you',
  'sign_in': 'Sign in',
  'failure': 'Run failed',
  'low_quota': 'Quota low',
  'exhausted_quota': 'Quota low',
  'schedule': 'Scheduled results',
  'reset_expiry': 'Unused resets expiring',
};

bool notificationEnabled(api.PhoneNotifications value, String kind) =>
    switch (kind) {
      'completion' => value.completion,
      'bot_ask' => value.botAsk,
      'question' || 'sign_in' => value.question,
      'failure' => value.failure,
      'low_quota' || 'exhausted_quota' => value.quota,
      'schedule' => value.schedule,
      'reset_expiry' => value.resetExpiry,
      'sound' => value.sound,
      'quiet' => value.quietStart != null,
      _ => false,
    };

api.PhoneNotifications changeNotification(
  api.PhoneNotifications value,
  String kind,
  bool enabled, {
  int? start,
  int? end,
}) => api.PhoneNotifications(
  completion: kind == 'completion' ? enabled : value.completion,
  botAsk: kind == 'bot_ask' ? enabled : value.botAsk,
  question: kind == 'question' ? enabled : value.question,
  failure: kind == 'failure' ? enabled : value.failure,
  quota: kind == 'low_quota' ? enabled : value.quota,
  schedule: kind == 'schedule' ? enabled : value.schedule,
  resetExpiry: kind == 'reset_expiry' ? enabled : value.resetExpiry,
  sound: kind == 'sound' ? enabled : value.sound,
  quietStart: kind == 'quiet'
      ? (enabled ? start ?? 1320 : null)
      : value.quietStart,
  quietEnd: kind == 'quiet' ? (enabled ? end ?? 420 : null) : value.quietEnd,
);

bool quietNow(api.PhoneNotifications value, DateTime now) {
  final start = value.quietStart;
  final end = value.quietEnd;
  if (start == null || end == null) return false;
  final minute = now.hour * 60 + now.minute;
  return start < end
      ? minute >= start && minute < end
      : minute >= start || minute < end;
}

enum NotificationLink { connecting, connected, reconnecting, ended }

class _MachineDelivery {
  _MachineDelivery(this.machine);
  api.MachineSummary machine;
  StreamSubscription<api.MachineUpdate>? subscription;
  NotificationLink link = NotificationLink.connecting;
  Future<bool>? reading;
  bool pending = false;
  bool rejected = false;
  bool baseline = false;
  Timer? retry;
  int retrySeconds = 1;
}

/// One app-wide reader. A push wakes only the machine that changed.
class NotificationDelivery extends ChangeNotifier {
  NotificationDelivery(this.bridge, this.preferences);
  final KantoBridge bridge;
  final PhonePreferences preferences;
  static const channel = MethodChannel('bot.kanto.flutter/notifications');
  String permission = 'unavailable';
  Timer? _permissionRetry;
  int _permissionRead = 0;
  bool _requestingPermission = false;
  bool _disposed = false;
  bool? _selectedSound;
  final Map<String, BigInt> _cursors = {};
  final Map<String, _MachineDelivery> _machines = {};

  NotificationLink? linkFor(String machineId) => _machines[machineId]?.link;

  /// Machines whose notification stream has ended; [reconnect] reopens one.
  Iterable<String> get endedMachines => _machines.entries
      .where((entry) => entry.value.link == NotificationLink.ended)
      .map((entry) => entry.key);

  bool get _sound =>
      (preferences.value?.notifications ?? defaultNotifications).sound;

  Map<String, bool> get _channelChoice => {'sound': _sound};

  Future<void> start() {
    if (_selectedSound == null) preferences.addListener(_preferencesChanged);
    _selectedSound = _sound;
    return refreshPermission();
  }

  void _preferencesChanged() {
    if (_selectedSound == _sound) return;
    _selectedSound = _sound;
    unawaited(refreshPermission());
  }

  void updateMachines(List<api.MachineSummary> machines) {
    if (_disposed) return;
    final ids = machines.map((machine) => machine.id).toSet();
    for (final id in _machines.keys.toList()) {
      if (ids.contains(id)) continue;
      removeMachine(id);
    }
    for (final machine in machines) {
      final watch = _machines[machine.id];
      if (watch == null) {
        _open(machine);
      } else {
        watch.machine = machine;
      }
    }
  }

  void removeMachine(String id) {
    if (_disposed) return;
    final watch = _machines.remove(id);
    watch?.retry?.cancel();
    unawaited(watch?.subscription?.cancel());
    _cursors.remove(id);
    unawaited(_clearNotifications(id));
  }

  Future<void> _clearNotifications(String id) async {
    try {
      await channel.invokeMethod<void>('reconcile', {
        'prefix': '$id:',
        'open': <String>[],
      });
    } catch (_) {
      // Native notifications are optional.
    }
  }

  _MachineDelivery _open(api.MachineSummary machine, {bool baseline = false}) {
    final watch = _MachineDelivery(machine)..baseline = baseline;
    _machines[machine.id] = watch;
    watch.subscription = bridge.watchMachineWithLink(machine.id).listen(
      (update) {
        if (!_current(watch)) return;
        switch (update) {
          case api.MachineUpdate_Reconnecting():
            _link(watch, NotificationLink.reconnecting);
          case api.MachineUpdate_Ended():
            _link(watch, NotificationLink.ended);
          case api.MachineUpdate_DataChanged(:final machineId, :final domain)
              when machineId == machine.id &&
                  (domain == api.PhoneChangeDomain.all ||
                      domain == api.PhoneChangeDomain.notifications ||
                      domain == api.PhoneChangeDomain.accounts):
            _link(watch, NotificationLink.connected);
            unawaited(_wake(watch));
          default:
            break;
        }
      },
      onError: (Object _) => _link(watch, NotificationLink.reconnecting),
      onDone: () => _link(watch, NotificationLink.ended),
    );
    return watch;
  }

  bool _current(_MachineDelivery watch) =>
      !_disposed && identical(_machines[watch.machine.id], watch);

  void _link(_MachineDelivery watch, NotificationLink link) {
    if (!_current(watch) || watch.link == link) return;
    watch.link = link;
    notifyListeners();
  }

  /// Replaces just this reader, leaving other machines and subscribers alone.
  /// Establishes a fresh baseline rather than showing older notices.
  Future<bool> reconnect(String machineId) async {
    final old = _machines[machineId];
    if (_disposed || old == null) return false;
    old.retry?.cancel();
    unawaited(old.subscription?.cancel());
    final watch = _open(old.machine, baseline: true);
    notifyListeners();
    return _wake(watch);
  }

  Future<void> refreshPermission() {
    if (_requestingPermission || _disposed) return Future.value();
    _permissionRetry?.cancel();
    return _readPermission(++_permissionRead, 1);
  }

  Future<void> _readPermission(int read, int delay) async {
    if (_disposed || read != _permissionRead) return;
    try {
      final result = await channel.invokeMethod<String>(
        'permission',
        _channelChoice,
      );
      _setPermission(read, result);
    } on MissingPluginException {
      // Optional on some devices. Leave any last-known permission in place.
    } catch (_) {
      if (_disposed || read != _permissionRead) return;
      _permissionRetry = Timer(Duration(seconds: delay), () {
        _readPermission(read, delay < 16 ? delay * 2 : delay);
      });
    }
  }

  void _setPermission(int read, String? result) {
    if (_disposed || read != _permissionRead || result == null) return;
    final changed = permission != result;
    final wasBlocked = permission == 'channel_blocked';
    permission = result;
    for (final watch in _machines.values) {
      if (result == 'granted') {
        if (watch.rejected) {
          watch.baseline = false;
          unawaited(_wake(watch));
        } else if (changed) {
          watch.baseline =
              !wasBlocked || !_cursors.containsKey(watch.machine.id);
          if (watch.link == NotificationLink.connected) unawaited(_wake(watch));
        }
      } else {
        watch.retry?.cancel();
        watch.retry = null;
        watch.retrySeconds = 1;
      }
    }
    if (changed) notifyListeners();
  }

  Future<bool> requestPermission() async {
    if (_requestingPermission || _disposed) return false;
    _requestingPermission = true;
    _permissionRetry?.cancel();
    final read = ++_permissionRead;
    try {
      final result = await channel.invokeMethod<String>(
        'request',
        _channelChoice,
      );
      _setPermission(read, result);
      return true;
    } catch (_) {
      if (!_disposed && read == _permissionRead) {
        unawaited(_readPermission(read, 1));
      }
      return false;
    } finally {
      _requestingPermission = false;
    }
  }

  Future<bool> openSettings() async {
    try {
      await channel.invokeMethod<void>('settings', _channelChoice);
    } catch (_) {
      return false;
    }
    return true;
  }

  Future<bool> _wake(_MachineDelivery watch) {
    if (!_current(watch) || permission != 'granted') {
      return Future.value(false);
    }
    watch.pending = true;
    if (watch.retry != null) return Future.value(false);
    return watch.reading ??= _drain(watch)
        .whenComplete(() => watch.reading = null)
        .onError<PlatformException>((_, _) {
          if (_current(watch)) {
            watch.rejected = true;
            unawaited(refreshPermission());
          }
          return false;
        });
  }

  void _retryRead(_MachineDelivery watch) {
    if (!_current(watch) || permission != 'granted') return;
    watch.retry = Timer(Duration(seconds: watch.retrySeconds), () {
      watch.retry = null;
      unawaited(_wake(watch));
    });
    if (watch.retrySeconds < 16) watch.retrySeconds *= 2;
  }

  Future<bool> _drain(_MachineDelivery watch) async {
    final machine = watch.machine;
    bool ok = false;
    while (watch.pending && _current(watch) && permission == 'granted') {
      watch.pending = false;
      try {
        bool more;
        do {
          final after = watch.baseline ? null : _cursors[machine.id];
          final source = await bridge.notificationPage(machine.id, after);
          if (!_current(watch) || permission != 'granted') return false;
          final page = jsonDecode(source) as Map<String, dynamic>;
          final open = (page['open_requests'] as List).cast<String>().toSet();
          final prefix = '${machine.id}:';
          await channel.invokeMethod<void>('reconcile', {
            'prefix': prefix,
            'open': open.map((id) => '$prefix$id').toList(),
          });
          if (!_current(watch) || permission != 'granted') return false;
          if (after != null) {
            for (final event in page['events'] as List) {
              final cursor = BigInt.parse('${event['cursor']}');
              final value =
                  preferences.value?.notifications ?? defaultNotifications;
              final kind = event['kind'] as String;
              final needsYou =
                  kind == 'bot_ask' || kind == 'question' || kind == 'sign_in';
              final enabled = notificationEnabled(value, kind);
              if (enabled &&
                  (!needsYou || open.contains(event['event_id'])) &&
                  !quietNow(value, DateTime.now())) {
                await channel.invokeMethod<void>('show', {
                  'id': '${machine.id}:${event['event_id']}',
                  'title': notificationLabels[kind] ?? 'Kanto',
                  'body': machine.label,
                  'sound': value.sound,
                });
                if (!_current(watch) || permission != 'granted') return false;
              }
              _cursors[machine.id] = cursor;
            }
          }
          _cursors[machine.id] = BigInt.parse('${page['next']}');
          watch.rejected = false;
          watch.baseline = false;
          more = page['more'] == true;
        } while (more);
        watch.retrySeconds = 1;
        ok = true;
      } on PlatformException catch (error) {
        if (error.code == 'channel_blocked' || error.code == 'denied') {
          // Android declined the post. Leave its cursor untouched.
          rethrow;
        }
        _retryRead(watch);
        return false;
      } catch (_) {
        _retryRead(watch);
        return false;
      }
    }
    return ok;
  }

  @override
  void dispose() {
    _disposed = true;
    if (_selectedSound != null) preferences.removeListener(_preferencesChanged);
    for (final watch in _machines.values) {
      watch.retry?.cancel();
      unawaited(watch.subscription?.cancel());
    }
    _machines.clear();
    _permissionRetry?.cancel();
    super.dispose();
  }
}

class NotificationDeliveryScope
    extends InheritedNotifier<NotificationDelivery> {
  const NotificationDeliveryScope({
    super.key,
    required NotificationDelivery delivery,
    required super.child,
  }) : super(notifier: delivery);
  static NotificationDelivery? maybeOf(BuildContext context) => context
      .dependOnInheritedWidgetOfExactType<NotificationDeliveryScope>()
      ?.notifier;
}
