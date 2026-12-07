import '../settings/schedule_time.dart' show shortMonths;

/// Messages from one author closer together than this share a group.
const groupGapSeconds = 10 * 60;

/// In a chat with one bot, a pause this long gets its own time line, even on
/// the same day.
const pauseSeconds = 60 * 60;

const _weekdays = [
  'Monday',
  'Tuesday',
  'Wednesday',
  'Thursday',
  'Friday',
  'Saturday',
  'Sunday',
];

DateTime _local(int seconds) =>
    DateTime.fromMillisecondsSinceEpoch(seconds * 1000).toLocal();

/// "9:05", in the viewer's time zone.
String chatClock(int seconds) {
  final time = _local(seconds);
  return '${time.hour}:${time.minute.toString().padLeft(2, '0')}';
}

/// "Today", "Yesterday", a weekday in the last week, else "Nov 18" (with the
/// year when it isn't this one).
String chatDayLabel(int seconds, DateTime now) {
  final time = _local(seconds);
  final local = now.toLocal();
  final day = DateTime(time.year, time.month, time.day);
  final today = DateTime(local.year, local.month, local.day);
  // Whole days apart, even across a clock change.
  final days = (today.difference(day).inHours / 24).round();
  if (days == 0) return 'Today';
  if (days == 1) return 'Yesterday';
  if (days > 1 && days < 7) return _weekdays[time.weekday - 1];
  final date = '${shortMonths[time.month - 1]} ${time.day}';
  return time.year == local.year ? date : '$date, ${time.year}';
}

bool _sameDay(int a, int b) {
  final x = _local(a), y = _local(b);
  return x.year == y.year && x.month == y.month && x.day == y.day;
}

/// What one row of a bot chat shows around it: a day (or pause) line above,
/// the head that opens a bot's run, and the time under the last of your
/// messages in a run.
class ChatRowTime {
  const ChatRowTime({
    this.dayLine,
    this.head = false,
    this.headClock,
    this.author,
    this.foot,
  });

  /// "Today 9:05", above the row.
  final String? dayLine;

  /// The row starts a run of the bot's: its face (and time) go above it.
  final bool head;
  final String? headClock;

  /// The bot whose run this head starts, when the chat says which one.
  final String? author;

  /// "9:05" under the row: it ends a run of your messages.
  final String? foot;
}

/// A bot chat as messaging: rows grouped by who said them, with day lines.
/// [ids] run oldest first; [you] says which rows are your messages; [timeOf]
/// gives a row's time, if it has one (rows without one take the time before
/// them). [authorOf] names the bot that wrote a row; a row it can't name
/// stays in the run around it. [newAt] is the row the "New" line sits above,
/// which starts a run.
List<ChatRowTime> chatRowTimes(
  List<String> ids, {
  required bool Function(String id) you,
  required int? Function(String id) timeOf,
  String? Function(String id)? authorOf,
  required bool pauses,
  required DateTime now,
  int newAt = -1,
}) {
  final out = List<ChatRowTime?>.filled(ids.length, null);
  int? carried;
  int? lastAt;
  int? day;
  // The run being built: whose it is and where it started.
  bool? runYou;
  String? runAuthor;
  var runStart = -1;
  int? runEnded;
  String? dayLine;

  void closeRun(int end) {
    if (runStart < 0) return;
    if (runYou == true && runEnded != null) {
      final last = out[end];
      out[end] = ChatRowTime(
        dayLine: last?.dayLine,
        head: last?.head ?? false,
        headClock: last?.headClock,
        author: last?.author,
        foot: chatClock(runEnded),
      );
    }
  }

  for (var index = 0; index < ids.length; index++) {
    final id = ids[index];
    final at = timeOf(id) ?? carried;
    carried = at;
    dayLine = null;
    var breakRun = false;
    if (at != null &&
        (day == null ||
            !_sameDay(at, day) ||
            (pauses && lastAt != null && at - lastAt >= pauseSeconds))) {
      dayLine = '${chatDayLabel(at, now)} ${chatClock(at)}';
      day = at;
      breakRun = true;
    }
    if (index == newAt) breakRun = true;
    final mine = you(id);
    final author = mine ? null : authorOf?.call(id);
    if (runStart < 0 ||
        breakRun ||
        runYou != mine ||
        (author != null && runAuthor != null && author != runAuthor) ||
        (at != null && lastAt != null && at - lastAt > groupGapSeconds)) {
      closeRun(index - 1);
      runYou = mine;
      runAuthor = author;
      runStart = index;
      runEnded = null;
      out[index] = ChatRowTime(
        dayLine: dayLine,
        head: !mine,
        headClock: !mine && at != null ? chatClock(at) : null,
        author: author,
      );
    } else {
      out[index] = ChatRowTime(dayLine: dayLine);
      // A run that started on a row no one was named for takes the first
      // bot named in it.
      if (author != null && runAuthor == null) {
        runAuthor = author;
        final start = out[runStart]!;
        out[runStart] = ChatRowTime(
          dayLine: start.dayLine,
          head: start.head,
          headClock: start.headClock,
          author: author,
        );
      }
    }
    if (at != null) runEnded = lastAt = at;
  }
  closeRun(ids.length - 1);
  return [for (final time in out) time ?? const ChatRowTime()];
}
