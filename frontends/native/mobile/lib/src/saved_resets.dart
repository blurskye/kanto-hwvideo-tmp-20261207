// Saved resets: what each restores, and using one. After the mock's
// settings/resets and settings/use-reset.
import 'dart:math' as math;

import 'package:flutter/widgets.dart';

import 'bridge.dart';
import 'rust/api.dart' as api;
import 'settings/phone_confirm_sheet.dart';

/// "Full reset" or "5-hour reset"; "Saved reset" when the provider doesn't
/// say which limits it restores.
String resetName(api.PhoneResetKind? kind) => switch (kind) {
  api.PhoneResetKind.full => 'Full reset',
  api.PhoneResetKind.session => '5-hour reset',
  null => 'Saved reset',
};

/// What a reset gives back, in a few words.
String _restores(api.PhoneResetKind? kind) => switch (kind) {
  api.PhoneResetKind.full => 'the 5-hour and weekly limits',
  api.PhoneResetKind.session => 'the 5-hour limit',
  null => 'the limits',
};

/// The operation of a use whose outcome hasn't come back, by account, so
/// trying again reads that use back instead of using a second reset.
final _pending = <String, String>{};
final _random = math.Random.secure();

/// Asks first, since a reset is gone once used, then uses the account's reset
/// that expires soonest ([reset]; the machine always picks that one). Returns
/// the line to show, or null when the ask was cancelled.
Future<String?> useSavedReset({
  required BuildContext context,
  required KantoBridge bridge,
  required String machineId,
  required String providerId,
  required String accountId,
  required String accountName,
  required api.PhoneSavedReset reset,
}) async {
  final name = resetName(reset.kind);
  final confirmed = await confirmPhoneAction(
    context: context,
    title: 'Use a ${name.toLowerCase()}?',
    message:
        'It restores ${_restores(reset.kind)} of $accountName now. Each '
        'reset can be used once.',
    confirmLabel: 'Use reset',
    danger: false,
  );
  if (!confirmed) return null;
  final key = '$machineId\n$providerId\n$accountId';
  final operation = _pending[key] ??=
      'phone_${DateTime.now().microsecondsSinceEpoch}_'
      '${_random.nextInt(1 << 32)}';
  final api.PhoneResetOutcome outcome;
  try {
    outcome = await bridge.useSavedReset(
      machineId: machineId,
      providerId: providerId,
      accountId: accountId,
      operationId: operation,
    );
  } catch (_) {
    return "Couldn't use the reset.";
  }
  if (outcome != api.PhoneResetOutcome.checking) _pending.remove(key);
  return switch (outcome) {
    api.PhoneResetOutcome.used => 'Limits restored',
    api.PhoneResetOutcome.notUsed => "Couldn't use the reset.",
    api.PhoneResetOutcome.checking => 'Reset in progress.',
  };
}
