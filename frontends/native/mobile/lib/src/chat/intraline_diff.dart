import 'package:flutter/painting.dart';

/// Keep common edges and words unmarked, independently of syntax tokens.
List<TextRange> changedRanges(String text, String counterpart) {
  final a = text.runes.toList();
  final b = counterpart.runes.toList();
  var prefix = 0;
  var suffix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] == b[prefix]) {
    prefix++;
  }
  while (suffix < a.length - prefix &&
      suffix < b.length - prefix &&
      a[a.length - suffix - 1] == b[b.length - suffix - 1]) {
    suffix++;
  }
  final start = String.fromCharCodes(a.take(prefix)).length;
  final end =
      text.length - String.fromCharCodes(a.skip(a.length - suffix)).length;
  if (start == end) return [];
  final otherEnd =
      counterpart.length -
      String.fromCharCodes(b.skip(b.length - suffix)).length;
  final words = RegExp(r'\w+|\s+|[^\w\s]', unicode: true);
  final oldWords = words.allMatches(text.substring(start, end)).toList();
  final newWords = words
      .allMatches(counterpart.substring(start, otherEnd))
      .toList();
  if (oldWords.length * newWords.length > 16384) {
    return [TextRange(start: start, end: end)];
  }
  final lengths = List.generate(
    oldWords.length + 1,
    (_) => List.filled(newWords.length + 1, 0),
  );
  for (var i = oldWords.length - 1; i >= 0; i--) {
    for (var j = newWords.length - 1; j >= 0; j--) {
      lengths[i][j] = oldWords[i][0] == newWords[j][0]
          ? lengths[i + 1][j + 1] + 1
          : (lengths[i + 1][j] > lengths[i][j + 1]
                ? lengths[i + 1][j]
                : lengths[i][j + 1]);
    }
  }
  final ranges = <TextRange>[];
  var i = 0;
  var j = 0;
  while (i < oldWords.length) {
    if (j < newWords.length && oldWords[i][0] == newWords[j][0]) {
      i++;
      j++;
    } else if (j == newWords.length || lengths[i + 1][j] >= lengths[i][j + 1]) {
      final word = oldWords[i++];
      final at = start + word.start;
      final until = start + word.end;
      if (ranges.isNotEmpty && ranges.last.end == at) {
        ranges[ranges.length - 1] = TextRange(
          start: ranges.last.start,
          end: until,
        );
      } else {
        ranges.add(TextRange(start: at, end: until));
      }
    } else {
      j++;
    }
  }
  return ranges;
}

/// Split syntax spans only where a changed word starts or ends.
List<TextSpan> emphasizeChanges(
  List<TextSpan> tokens,
  String text,
  String counterpart,
  Color background,
) {
  final ranges = changedRanges(text, counterpart);
  final result = <TextSpan>[];
  if (ranges.isEmpty) return tokens;
  var offset = 0;
  var rangeIndex = 0;
  for (final token in tokens) {
    final value = token.text ?? '';
    final end = offset + value.length;
    var cursor = offset;
    while (cursor < end) {
      while (rangeIndex < ranges.length && ranges[rangeIndex].end <= cursor) {
        rangeIndex++;
      }
      final range = rangeIndex < ranges.length ? ranges[rangeIndex] : null;
      final changed = range != null && range.start <= cursor;
      final boundary = range == null
          ? end
          : changed
          ? range.end
          : range.start;
      final next = boundary < end ? boundary : end;
      result.add(
        TextSpan(
          text: value.substring(cursor - offset, next - offset),
          style: changed
              ? (token.style ?? const TextStyle()).copyWith(
                  backgroundColor: background,
                )
              : token.style,
        ),
      );
      cursor = next;
    }
    offset = end;
  }
  return result;
}
