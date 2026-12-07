/// When something happened: now, 4m, 2h, 3d, then the date ("Nov 21"). A
/// time ahead reads "in 4m". [ago] is for a sentence: "4m ago" (now and dates
/// stay as they are). Empty when the time is unknown.
String relativeTime(int? at, int now, {bool ago = false}) {
  if (at == null || at <= 0) return '';
  final seconds = (now - at).abs();
  if (seconds < 60) return 'now';
  if (seconds < 7 * 86400) {
    final short = seconds < 3600
        ? '${seconds ~/ 60}m'
        : seconds < 86400
        ? '${seconds ~/ 3600}h'
        : '${seconds ~/ 86400}d';
    if (at > now) return 'in $short';
    return ago ? '$short ago' : short;
  }
  final date = DateTime.fromMillisecondsSinceEpoch(at * 1000, isUtc: true);
  return '${_months[date.month - 1]} ${date.day}';
}

const _months = [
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

/// Unix seconds now.
int nowSeconds() => DateTime.now().millisecondsSinceEpoch ~/ 1000;
