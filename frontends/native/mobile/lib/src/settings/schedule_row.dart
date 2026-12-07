import 'dart:convert';

import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../bridge.dart';
import '../mock_icons.dart';
import '../rust/api.dart' as api;
import 'phone_settings_detail.dart';
import 'schedule_time.dart';

/// A listed schedule's saved definition, or an empty one when it can't be read.
Map<String, dynamic> scheduleDefinitionOf(api.ScheduleRow row) {
  try {
    return jsonDecode(row.definition) as Map<String, dynamic>;
  } on Object {
    return const {};
  }
}

/// Every schedule on the machine, page after page.
Future<List<api.ScheduleRow>> allSchedules(
  KantoBridge bridge,
  String machineId,
) async {
  final rows = <api.ScheduleRow>[];
  String? after;
  do {
    final page = await bridge.schedulesList(machineId, after: after);
    rows.addAll(page.schedules);
    after = page.nextAfter;
  } while (after != null);
  return rows;
}

/// The schedule's bot face, or a calendar for your own.
Widget scheduleMark(api.BotInfo? bot, double size) => bot == null
    ? const MockIcon('calendar', size: 16)
    : BotAvatar(seed: faceSeed(bot), picture: bot.icon, size: size);

/// The one schedule row: the bot's face or a calendar, the title, then
/// "[Needs approval ·] next run or when · project" under it, and its switch.
class ScheduleListRow extends StatelessWidget {
  const ScheduleListRow({
    super.key,
    required this.row,
    required this.bot,
    required this.project,
    required this.onOpen,
    required this.onTurn,
    this.now,
  });

  final api.ScheduleRow row;

  /// The bot the schedule runs as, when it is one you have.
  final api.BotInfo? bot;

  /// The project's name, or null for none or one that is gone.
  final String? project;
  final VoidCallback? onOpen;

  /// Turns it on or off; null while a change is saving.
  final ValueChanged<bool>? onTurn;
  final DateTime? now;

  @override
  Widget build(BuildContext context) {
    final definition = scheduleDefinitionOf(row);
    final next = row.paused || scheduleIsEvent(definition) ? null : row.nextAt;
    final meta = [
      if (row.needsApproval) 'Needs approval',
      next == null
          ? scheduleWhen(definition, row.nextAt)
          : dayAndTime(next, now ?? DateTime.now()),
      ?project,
    ].join(' · ');
    final title = row.name.trim().isEmpty ? 'Untitled' : row.name;
    return MergeSemantics(
      key: ValueKey('schedule-${row.id}'),
      child: PhoneSettingsTile(
        referenceStyle: true,
        title: title,
        subtitle: meta,
        iconWidget: scheduleMark(bot, 27),
        onTap: onOpen,
        trailing: Semantics(
          label: '$title: on',
          child: PhoneSettingsSwitch(value: !row.paused, onChanged: onTurn),
        ),
      ),
    );
  }
}
