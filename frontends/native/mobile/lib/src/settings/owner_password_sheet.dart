import 'package:flutter/material.dart';

import '../bridge.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'settings_form_dialog.dart';
import 'settings_widgets.dart';

/// Sets or changes the owner password of one machine. True once saved; a
/// failed save keeps the sheet and what was typed.
Future<bool> showOwnerPasswordSheet(
  BuildContext context, {
  required KantoBridge bridge,
  required String machineId,
  required api.AccountStatus account,
}) async {
  final current = TextEditingController();
  final password = TextEditingController();
  final repeat = TextEditingController();

  Future<void> save() async {
    try {
      await bridge.saveOwnerPassword(
        machineId: machineId,
        currentPassword: account.hasPassword ? current.text : null,
        password: password.text,
        repeat: repeat.text,
      );
    } on PasswordSaveRefusal catch (error) {
      throw SettingsFormMessage(error.message);
    } catch (_) {
      throw const SettingsFormMessage("Couldn't save the password.");
    }
  }

  final saved = await showPhoneSheet<bool>(
    context: context,
    builder: (_) => SettingsFormDialog(
      title: account.hasPassword ? 'Change password' : 'Set password',
      subtitle: account.username,
      // The sheet disposes them when it closes.
      controllers: [current, password, repeat],
      onSave: save,
      fields: [
        if (account.hasPassword)
          PhoneField(
            label: 'Current password',
            child: PhoneSecretInput(
              controller: current,
              autofillHints: const [AutofillHints.password],
            ),
          ),
        PhoneField(
          label: 'New password',
          child: PhoneSecretInput(
            controller: password,
            autofillHints: const [AutofillHints.newPassword],
          ),
        ),
        PhoneField(
          label: 'Repeat new password',
          child: PhoneSecretInput(
            controller: repeat,
            autofillHints: const [AutofillHints.newPassword],
          ),
        ),
      ],
    ),
  );
  return saved == true;
}
