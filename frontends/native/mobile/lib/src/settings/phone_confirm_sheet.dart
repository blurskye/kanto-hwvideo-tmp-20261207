import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../phone_motion.dart';

/// The phone confirm step: a sheet with the grabber, its title, one muted
/// line and one full-width action, red when it destroys something. A swipe
/// down or a tap outside cancels.
Future<bool> confirmPhoneAction({
  required BuildContext context,
  required String title,
  required String message,
  required String confirmLabel,
  bool danger = true,
}) async =>
    await showPhoneSheet<bool>(
      context: context,
      builder: (sheet) => Semantics(
        scopesRoute: true,
        namesRoute: true,
        explicitChildNodes: true,
        label: title,
        child: SizedBox(
          width: double.infinity,
          child: GrabberSheetBody(
            footer: PhoneSheetAction(
              label: confirmLabel,
              danger: danger,
              onPressed: () => Navigator.of(sheet).pop(true),
            ),
            children: [
              PhoneSheetTitle(title),
              Text(
                message,
                style: TextStyle(
                  color: KantoColors.of(sheet).textMuted,
                  fontSize: 12,
                  height: 1.5,
                ),
              ),
            ],
          ),
        ),
      ),
    ) ??
    false;
