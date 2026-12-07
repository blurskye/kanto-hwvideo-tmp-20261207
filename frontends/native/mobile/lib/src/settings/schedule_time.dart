/// Month names as the mock writes dates: Jan … Dec.
const shortMonths = [
  'Jan',
  'Feb',
  'Mar',
  'Apr',
  'May',
  'Jun',
  'Jul',
  'Aug',
  'Sep',
  'Oct',
  'Nov',
  'Dec',
];

/// A moment in local time as the mock writes it: Today 2:00, Tomorrow 2:00,
/// Yesterday 9:30 or Dec 4 18:00. Used for next runs and expiry dates.
String dayAndTime(int seconds, DateTime now) {
  final time = DateTime.fromMillisecondsSinceEpoch(seconds * 1000).toLocal();
  final local = now.toLocal();
  final day = DateTime(time.year, time.month, time.day);
  final today = DateTime(local.year, local.month, local.day);
  // Whole days apart, even across a clock change.
  final days = (day.difference(today).inHours / 24).round();
  final clock = '${time.hour}:${time.minute.toString().padLeft(2, '0')}';
  return switch (days) {
    0 => 'Today $clock',
    1 => 'Tomorrow $clock',
    -1 => 'Yesterday $clock',
    _ => '${shortMonths[time.month - 1]} ${time.day} $clock',
  };
}

/// Weekdays as the schedule contract spells them, Sunday first, with the
/// mock's short names.
const scheduleWeekdays = [
  ('sunday', 'Sun'),
  ('monday', 'Mon'),
  ('tuesday', 'Tue'),
  ('wednesday', 'Wed'),
  ('thursday', 'Thu'),
  ('friday', 'Fri'),
  ('saturday', 'Sat'),
];

/// The two events a schedule can start after, as the mock names them, with
/// the project-work outcome each one waits for.
const scheduleEvents = [('Chat finished', 'succeeded'), ('Chat failed', 'failed')];

/// Whether a saved definition starts after an event rather than on a clock.
bool scheduleIsEvent(Map<String, dynamic> definition) =>
    (definition['timing'] as Map?)?['kind'] == 'after_project_work';

/// The event a definition starts after, by its mock name.
String scheduleEventOf(Map<String, dynamic> definition) {
  final outcomes = (definition['timing'] as Map?)?['outcomes'] as List?;
  return outcomes?.length == 1 && outcomes!.single == 'failed'
      ? 'Chat failed'
      : 'Chat finished';
}

/// "Every day 9:00", "Weekdays 9:00", "Mon, Wed 9:00", "Once on Nov 21 9:00"
/// or "After chat finished". The clock is the next run's in local time, else
/// the saved one with its zone's city.
String scheduleWhen(Map<String, dynamic> definition, int? nextAt) {
  final timing = (definition['timing'] as Map?) ?? const {};
  String clock(int hour, int minute) =>
      '$hour:${minute.toString().padLeft(2, '0')}';
  String saved() {
    final zone = '${timing['timezone'] ?? 'UTC'}';
    final city = zone.split('/').last.replaceAll('_', ' ');
    return '${clock(timing['hour'] as int? ?? 9, timing['minute'] as int? ?? 0)}'
        '${zone == 'UTC' ? '' : ' $city'}';
  }

  String local(int seconds) {
    final at = DateTime.fromMillisecondsSinceEpoch(seconds * 1000).toLocal();
    return clock(at.hour, at.minute);
  }

  switch (timing['kind']) {
    case 'after_project_work':
      return 'After ${scheduleEventOf(definition).toLowerCase()}';
    case 'once':
      final at = timing['at'] as int?;
      if (at == null || at <= 0) return 'Once';
      final day = DateTime.fromMillisecondsSinceEpoch(at * 1000).toLocal();
      return 'Once on ${shortMonths[day.month - 1]} ${day.day} ${local(at)}';
    case 'weekly':
      final days = ((timing['days'] as List?) ?? const []).cast<String>();
      final words = days.length == 7
          ? 'Every day'
          : days.length == 5 &&
                const [
                  'monday',
                  'tuesday',
                  'wednesday',
                  'thursday',
                  'friday',
                ].every(days.contains)
          ? 'Weekdays'
          : [
              for (final (day, name) in scheduleWeekdays)
                if (days.contains(day)) name,
            ].join(', ');
      return '$words ${nextAt == null ? saved() : local(nextAt)}';
    default:
      return 'Every day ${nextAt == null ? saved() : local(nextAt)}';
  }
}

/// The Scheduled page's day cards, in the order they are listed.
enum ScheduleGroup {
  today('Today'),
  tomorrow('Tomorrow'),
  later('Later'),
  event('After an event'),
  off('Off');

  const ScheduleGroup(this.label);
  final String label;
}

/// Where a schedule is listed: off, after an event, or by its next run's day.
ScheduleGroup scheduleGroupOf(
  bool paused,
  Map<String, dynamic> definition,
  int? nextAt,
  DateTime now,
) {
  if (paused) return ScheduleGroup.off;
  if (scheduleIsEvent(definition)) return ScheduleGroup.event;
  if (nextAt == null) return ScheduleGroup.off;
  final at = DateTime.fromMillisecondsSinceEpoch(nextAt * 1000).toLocal();
  final local = now.toLocal();
  final days =
      (DateTime(at.year, at.month, at.day)
                  .difference(DateTime(local.year, local.month, local.day))
                  .inHours /
              24)
          .round();
  return days <= 0
      ? ScheduleGroup.today
      : days == 1
      ? ScheduleGroup.tomorrow
      : ScheduleGroup.later;
}
