import 'dart:convert';

import 'package:flutter/foundation.dart';

import 'bridge.dart';

const toolExpansionShortcutId = 'app.tools.expand';

/// The latest acknowledged bindings for this device, shared by settings and chat.
class DeviceShortcuts extends ValueNotifier<Map<String, dynamic>?> {
  DeviceShortcuts._(this._bridge) : super(null);

  static final _devices = Expando<DeviceShortcuts>();

  static DeviceShortcuts of(KantoBridge bridge) =>
      _devices[bridge] ??= DeviceShortcuts._(bridge);

  final KantoBridge _bridge;
  Future<String>? _reading;

  static Map<String, dynamic> _decode(String raw) {
    final page = jsonDecode(raw);
    if (page is! Map<String, dynamic> ||
        page['rows'] is! List ||
        page['overrides'] is! Map) {
      throw const FormatException('Invalid shortcut settings');
    }
    return page;
  }

  Future<void> load() async {
    final reading = _reading ??= _bridge.shortcutSettings();
    try {
      final page = _decode(await reading);
      if (identical(_reading, reading)) value = page;
    } finally {
      if (identical(_reading, reading)) _reading = null;
    }
  }

  /// Acknowledges a write without treating an unreadable reply as a rejected write.
  Future<bool> save(String overrides) async {
    final reply = await _bridge.saveShortcutSettings(overrides);
    _reading = null;
    try {
      value = _decode(reply);
      return true;
    } on FormatException {
      return false;
    }
  }
}
