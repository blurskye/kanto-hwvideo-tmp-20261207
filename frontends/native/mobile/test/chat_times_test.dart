import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/chat_times.dart';

int _at(DateTime time) => time.millisecondsSinceEpoch ~/ 1000;

void main() {
  final now = DateTime(2026, 11, 30, 18);

  test('day labels read Today, Yesterday, a weekday, then the date', () {
    expect(chatDayLabel(_at(DateTime(2026, 11, 30, 9)), now), 'Today');
    expect(chatDayLabel(_at(DateTime(2026, 11, 29, 23)), now), 'Yesterday');
    // Nov 26 2026 is a Thursday.
    expect(chatDayLabel(_at(DateTime(2026, 11, 26, 8)), now), 'Thursday');
    expect(chatDayLabel(_at(DateTime(2026, 11, 18, 8)), now), 'Nov 18');
    expect(chatDayLabel(_at(DateTime(2025, 12, 2, 8)), now), 'Dec 2, 2025');
    expect(chatClock(_at(DateTime(2026, 11, 30, 9, 5))), '9:05');
  });

  test('runs group by who spoke, with your time at the end of yours', () {
    final times = {
      'a': _at(DateTime(2026, 11, 30, 9)),
      'b': _at(DateTime(2026, 11, 30, 9, 1)),
      'c': _at(DateTime(2026, 11, 30, 9, 2)),
      // No time: it takes the one before it.
      'd': null,
      'e': _at(DateTime(2026, 11, 30, 9, 30)),
    };
    final rows = chatRowTimes(
      times.keys.toList(),
      you: (id) => id == 'a' || id == 'b' || id == 'e',
      timeOf: (id) => times[id],
      pauses: true,
      now: now,
    );
    expect(rows.map((row) => row.dayLine), ['Today 9:00', null, null, null, null]);
    expect(rows.map((row) => row.foot), [null, '9:01', null, null, '9:30']);
    expect(rows.map((row) => row.head), [false, false, true, false, false]);
    expect(rows[2].headClock, '9:02');
  });

  test('a long pause gets a time line in a chat with one bot only', () {
    final times = {
      'a': _at(DateTime(2026, 11, 30, 9)),
      'b': _at(DateTime(2026, 11, 30, 11)),
    };
    List<String?> lines({required bool pauses}) => [
      for (final row in chatRowTimes(
        times.keys.toList(),
        you: (_) => false,
        timeOf: (id) => times[id],
        pauses: pauses,
        now: now,
      ))
        row.dayLine,
    ];
    expect(lines(pauses: true), ['Today 9:00', 'Today 11:00']);
    expect(lines(pauses: false), ['Today 9:00', null]);
  });

  test('a gap over ten minutes or the New line starts a new run', () {
    final times = {
      'a': _at(DateTime(2026, 11, 30, 9)),
      'b': _at(DateTime(2026, 11, 30, 9, 20)),
      'c': _at(DateTime(2026, 11, 30, 9, 21)),
    };
    final rows = chatRowTimes(
      times.keys.toList(),
      you: (_) => false,
      timeOf: (id) => times[id],
      pauses: false,
      now: now,
      newAt: 2,
    );
    expect(rows.map((row) => row.head), [true, true, true]);
  });

  test('rows without any time show no lines or times', () {
    final rows = chatRowTimes(
      ['a', 'b'],
      you: (id) => id == 'a',
      timeOf: (_) => null,
      pauses: true,
      now: now,
    );
    expect(rows.map((row) => row.dayLine), [null, null]);
    expect(rows.map((row) => row.foot), [null, null]);
    expect(rows[1].head, isTrue);
    expect(rows[1].headClock, isNull);
  });

  test('in a group a run breaks when another bot writes', () {
    final at = _at(DateTime(2026, 11, 30, 9));
    final writers = {'b': 'scout', 'c': 'scout', 'e': 'quill'};
    final rows = chatRowTimes(
      ['a', 'b', 'c', 'd', 'e'],
      you: (id) => id == 'a',
      timeOf: (_) => at,
      authorOf: (id) => writers[id],
      pauses: false,
      now: now,
    );
    // An unnamed row stays in the run around it.
    expect(rows.map((row) => row.head), [false, true, false, false, true]);
    expect(rows[1].author, 'scout');
    expect(rows[4].author, 'quill');
  });

  test('a run that starts unnamed takes the first bot named in it', () {
    final at = _at(DateTime(2026, 11, 30, 9));
    final rows = chatRowTimes(
      ['work', 'reply'],
      you: (_) => false,
      timeOf: (_) => at,
      authorOf: (id) => id == 'reply' ? 'quill' : null,
      pauses: false,
      now: now,
    );
    expect(rows.map((row) => row.head), [true, false]);
    expect(rows[0].author, 'quill');
    expect(rows[0].headClock, '9:00');
  });
}
