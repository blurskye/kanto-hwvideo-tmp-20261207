import 'package:flutter/material.dart';

import '../mock_icons.dart';
import 'focus_settings_dialog.dart';
import 'notification_delivery.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'settings_widgets.dart';

/// Notifications: whether this phone may show them, which events notify, and
/// quiet hours. The mock's DevicePanel 'notifications' section on a phone is
/// the spec. The schedule and reset rows are the desktop mock's; the phone
/// delivers both, so they stay.
class NotificationsPage extends StatefulWidget {
  const NotificationsPage({super.key});

  @override
  State<NotificationsPage> createState() => _NotificationsPageState();
}

class _NotificationsPageState extends State<NotificationsPage> {
  static const _sameTimes = "Start and end can't be the same.";

  static const _kinds = [
    ('completion', 'check'),
    ('bot_ask', 'shield'),
    ('question', 'help'),
    ('failure', 'x'),
    ('low_quota', 'gauge'),
    ('schedule', 'calendar'),
    ('reset_expiry', 'clock'),
  ];

  final _feedback = PhoneSettingsFeedback();
  String? _quietError;
  bool _reconnecting = false;

  Future<void> _allow(NotificationDelivery delivery, String permission) async {
    final finish = _feedback.begin(context);
    final opened = permission == 'denied'
        ? await delivery.requestPermission()
        : await delivery.openSettings();
    finish(opened ? null : "Couldn't open notification settings.");
  }

  Future<void> _reconnect(NotificationDelivery delivery) async {
    if (_reconnecting) return;
    final finish = _feedback.begin(context);
    setState(() => _reconnecting = true);
    var ok = true;
    for (final machineId in delivery.endedMachines.toList()) {
      if (!await delivery.reconnect(machineId)) ok = false;
    }
    if (!mounted) return;
    setState(() => _reconnecting = false);
    finish(ok ? null : "Couldn't reconnect.");
  }

  void _toggle(PhonePreferences preferences, String kind, bool enabled) =>
      _feedback.save(
        context,
        preferences,
        (current) => current.copyWith(
          notifications: changeNotification(
            current.notifications ?? defaultNotifications,
            kind,
            enabled,
          ),
        ),
      );

  /// Quiet hours on or off, or new times: `null` start and end turn it off.
  Future<void> _setQuiet(
    PhonePreferences preferences, {
    required bool on,
    int? start,
    int? end,
  }) async {
    if (on && start != null && start == end) {
      setState(() => _quietError = _sameTimes);
      return;
    }
    setState(() => _quietError = null);
    final finish = _feedback.begin(context);
    var failure = PhoneSettingsFeedback.saveFailure;
    final ok = await preferences.update(
      (current) {
        final quiet = current.notifications ?? defaultNotifications;
        final from = start ?? quiet.quietStart;
        final to = end ?? quiet.quietEnd;
        if (on && from != null && from == to) return null;
        return current.copyWith(
          notifications: changeNotification(
            quiet,
            'quiet',
            on,
            start: from,
            end: to,
          ),
        );
      },
      onRejected: (_) => failure = _sameTimes,
    );
    if (!mounted) return;
    if (!ok && failure == _sameTimes) {
      setState(() => _quietError = _sameTimes);
      finish(null);
      return;
    }
    finish(ok ? null : failure);
  }

  static String _time(int minute) =>
      '${(minute ~/ 60).toString().padLeft(2, '0')}:'
      '${(minute % 60).toString().padLeft(2, '0')}';

  /// Every quarter hour, keeping a saved time that is off the grid.
  static List<DropdownMenuItem<int>> _times(int current) {
    final minutes = {for (var m = 0; m < 24 * 60; m += 15) m, current}.toList()
      ..sort();
    return [
      for (final minute in minutes)
        DropdownMenuItem(value: minute, child: Text(_time(minute))),
    ];
  }

  @override
  Widget build(BuildContext context) {
    final delivery = NotificationDeliveryScope.maybeOf(context);
    final preferences = PhonePreferencesScope.maybeOf(context);
    final saved = preferences?.value;
    final value = saved?.notifications ?? defaultNotifications;
    final permission = delivery?.permission ?? 'unavailable';
    final askable = permission == 'denied';
    final blocked = permission == 'settings' || permission == 'channel_blocked';
    final disconnected = delivery != null && delivery.endedMachines.isNotEmpty;
    // Which events notify can be picked before the system allows them.
    final ready = preferences != null && saved != null;
    final quietStart = value.quietStart;
    final quietEnd = value.quietEnd;
    return PhoneSettingsDetail(
      title: 'Notifications',
      surfaceColor: focusSettingsBackground(context),
      children: [
        if (askable || blocked || disconnected)
          PhoneSettingsSection(
            title: 'Delivery',
            child: Column(
              children: [
                if (askable || blocked)
                  PhoneSettingsCard(
                    iconRows: true,
                    children: [
                      PhoneSettingsTile(
                        title: blocked
                            ? 'Notifications are blocked'
                            : 'Allow notifications',
                        subtitle: blocked
                            ? 'Turn them on in your system settings.'
                            : null,
                        iconWidget: const MockIcon('bell', size: 14.4),
                        trailing: PhoneRowButton(
                          label: blocked ? 'Open settings' : 'Allow',
                          primary: true,
                          onPressed: () => _allow(delivery!, permission),
                        ),
                      ),
                    ],
                  ),
                if ((askable || blocked) && disconnected)
                  const SizedBox(height: 10.8),
                if (disconnected)
                  PhoneSettingsCard(
                    iconRows: true,
                    children: [
                      PhoneSettingsTile(
                        title: 'Notifications are disconnected',
                        iconWidget: const MockIcon('error', size: 14.4),
                        trailing: PhoneRowButton(
                          label: 'Reconnect',
                          onPressed: _reconnecting
                              ? null
                              : () => _reconnect(delivery),
                        ),
                      ),
                    ],
                  ),
              ],
            ),
          ),
        PhoneSettingsSection(
          title: 'Notify me about',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              for (final (kind, icon) in _kinds)
                SettingsSwitchRow(
                  key: ValueKey(kind),
                  title: notificationLabels[kind]!,
                  icon: icon,
                  value: notificationEnabled(value, kind),
                  onChanged: ready
                      ? (on) => _toggle(preferences, kind, on)
                      : null,
                ),
            ],
          ),
        ),
        PhoneSettingsSection(
          title: 'Quiet hours',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              PhoneSettingsCard(
                iconRows: true,
                children: [
                  SettingsSwitchRow(
                    title: 'Mute notifications at set times',
                    icon: 'moon',
                    value: quietStart != null,
                    onChanged: ready
                        ? (on) => _setQuiet(preferences, on: on)
                        : null,
                  ),
                  if (quietStart != null && quietEnd != null) ...[
                    PhoneSettingsDropdown<int>(
                      row: true,
                      title: 'From',
                      icon: 'clock',
                      initialValue: quietStart,
                      items: _times(quietStart),
                      onChanged: ready
                          ? (minute) => _setQuiet(
                              preferences,
                              on: true,
                              start: minute,
                              end: quietEnd,
                            )
                          : null,
                    ),
                    PhoneSettingsDropdown<int>(
                      row: true,
                      title: 'Until',
                      icon: 'clock',
                      initialValue: quietEnd,
                      items: _times(quietEnd),
                      onChanged: ready
                          ? (minute) => _setQuiet(
                              preferences,
                              on: true,
                              start: quietStart,
                              end: minute,
                            )
                          : null,
                    ),
                  ],
                ],
              ),
              if (_quietError case final error?)
                SettingsNote(error, isError: true),
            ],
          ),
        ),
      ],
    );
  }
}
