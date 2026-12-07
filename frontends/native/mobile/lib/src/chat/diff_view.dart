import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../workspace/tool_style.dart' show codeFontFamily, codeWrap;
import '../rust/api.dart' as api;
import 'code_highlight.dart';
import 'intraline_diff.dart';

/// Line numbers and context folds use the shared Rust diff, not parsed tool text.
class DiffView extends StatefulWidget {
  const DiffView({
    super.key,
    required this.file,
    this.showPath = true,
    this.full = false,
  });
  final api.DiffFile file;
  final bool showPath;
  final bool full;

  @override
  State<DiffView> createState() => _DiffViewState();
}

class _DiffViewState extends State<DiffView> {
  final Set<int> _open = {};
  List<List<TextSpan>> _before = [];
  List<List<TextSpan>> _after = [];
  api.DiffFile? _highlighted;
  KantoColors? _colors;
  final Map<api.DiffLine, String> _counterparts = {};
  int _columns = 0;
  int _digits = 1;

  @override
  void didUpdateWidget(covariant DiffView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.file != oldWidget.file) _open.clear();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final lines = widget.file.lines;
    if (_highlighted != widget.file || _colors != colors) {
      _before = highlightCode(
        lines
            .where((line) => line.kind != 'add')
            .map((line) => line.text)
            .join('\n'),
        widget.file.path,
        colors,
      );
      _after = highlightCode(
        lines
            .where((line) => line.kind != 'remove')
            .map((line) => line.text)
            .join('\n'),
        widget.file.path,
        colors,
      );
      _columns = 0;
      _digits = 1;
      for (final line in lines) {
        var columns = 0;
        for (final unit in line.text.codeUnits) {
          columns += unit == 9 ? 8 : (unit < 128 ? 1 : 2);
        }
        _columns = math.max(_columns, columns);
        _digits = math.max(
          _digits,
          math.max(line.oldLine ?? 0, line.newLine ?? 0).toString().length,
        );
      }
      _counterparts.clear();
      for (var i = 0; i < lines.length;) {
        if (lines[i].kind == 'context') {
          i++;
          continue;
        }
        final removed = <api.DiffLine>[];
        final added = <api.DiffLine>[];
        while (i < lines.length && lines[i].kind != 'context') {
          final line = lines[i++];
          (line.kind == 'remove' ? removed : added).add(line);
        }
        for (var j = 0; j < removed.length && j < added.length; j++) {
          _counterparts[removed[j]] = added[j].text;
          _counterparts[added[j]] = removed[j].text;
        }
      }
      _highlighted = widget.file;
      _colors = colors;
    }
    final written = lines.every((line) => line.oldLine == null);
    final wrap = codeWrap(context);
    final font = TextStyle(
      fontFamily: codeFontFamily(context),
      fontSize: 11,
      height: 1.75,
    );
    final measure = TextPainter(
      text: TextSpan(
        text: '0' * _digits,
        style: DefaultTextStyle.of(context).style.merge(font),
      ),
      textDirection: Directionality.of(context),
      textScaler: MediaQuery.textScalerOf(context),
    )..layout();
    final numberWidth = math.max(30.0, measure.width.ceilToDouble() + 8);
    final cellWidth = measure.width / _digits;
    measure.dispose();

    // Non-source rows refer to the same context block as their toggle.
    final rows = <({int line, bool toggle})>[];
    final folds = <int, int>{};
    for (var i = 0; i < lines.length;) {
      final start = i;
      if (lines[i].kind == 'context') {
        while (i < lines.length && lines[i].kind == 'context') {
          i++;
        }
        final length = i - start;
        if (length > 4 && !widget.full && !_open.contains(start)) {
          if (start > 0) {
            rows.add((line: start, toggle: false));
            rows.add((line: start + 1, toggle: false));
          }
          final count =
              length - (start > 0 ? 2 : 0) - (i < lines.length ? 2 : 0);
          folds[start] = count;
          rows.add((line: start, toggle: true));
          if (i < lines.length) {
            rows.add((line: i - 2, toggle: false));
            rows.add((line: i - 1, toggle: false));
          }
        } else {
          for (var index = start; index < i; index++) {
            rows.add((line: index, toggle: false));
          }
          if (length > 4 && !widget.full) {
            rows.add((line: start, toggle: true));
          }
        }
      } else {
        rows.add((line: i++, toggle: false));
      }
    }
    final useList = rows.length > 120;
    Widget rowAt(int index) {
      final row = rows[index];
      if (!row.toggle) {
        return _line(
          lines[row.line],
          colors,
          written,
          wrap || useList,
          numberWidth,
          font,
        );
      }
      final start = row.line;
      final count = folds[start];
      if (count == null) {
        return TextButton(
          onPressed: () => setState(() => _open.remove(start)),
          child: Text(
            'Changes only',
            style: TextStyle(color: colors.textMuted, fontSize: 11),
          ),
        );
      }
      return Semantics(
        expanded: false,
        child: InkWell(
          onTap: () => setState(() => _open.add(start)),
          child: Container(
            height: 44,
            alignment: Alignment.center,
            decoration: BoxDecoration(
              border: Border.symmetric(
                horizontal: BorderSide(color: colors.border),
              ),
            ),
            child: Text(
              '··· $count unchanged lines · Show',
              style: TextStyle(color: colors.textMuted, fontSize: 11),
            ),
          ),
        ),
      );
    }

    final Widget body;
    if (useList) {
      final list = SizedBox(
        height: 360,
        child: ListView.builder(
          primary: false,
          padding: EdgeInsets.zero,
          itemCount: rows.length,
          itemBuilder: (context, index) => rowAt(index),
        ),
      );
      body = wrap
          ? list
          : LayoutBuilder(
              builder: (context, constraints) => SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: SizedBox(
                  width: math.max(
                    constraints.maxWidth,
                    numberWidth + 28 + cellWidth * (_columns + 2),
                  ),
                  child: list,
                ),
              ),
            );
    } else {
      final column = Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [for (var i = 0; i < rows.length; i++) rowAt(i)],
      );
      body = wrap
          ? column
          : LayoutBuilder(
              builder: (context, constraints) => SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: ConstrainedBox(
                  constraints: BoxConstraints(minWidth: constraints.maxWidth),
                  child: IntrinsicWidth(child: column),
                ),
              ),
            );
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (widget.showPath && widget.file.path.isNotEmpty)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
            child: Text(
              widget.file.path,
              style: TextStyle(color: colors.textMuted, fontSize: 11),
            ),
          ),
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 12),
          child: body,
        ),
        if (widget.file.newlineNote != null)
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 0, 12, 8),
            child: Text(
              '\\ ${widget.file.newlineNote}',
              style: TextStyle(color: colors.textMuted, fontSize: 11),
            ),
          ),
      ],
    );
  }

  Widget _line(
    api.DiffLine line,
    KantoColors colors,
    bool written,
    bool constrainCode,
    double numberWidth,
    TextStyle font,
  ) {
    final removed = !written && line.kind == 'remove';
    final added = !written && line.kind == 'add';
    final number = removed ? line.oldLine : line.newLine;
    final tokens = removed ? _before : _after;
    final index = (number ?? 1) - 1;
    final spans = index >= 0 && index < tokens.length
        ? tokens[index]
        : [TextSpan(text: line.text)];
    final counterpart = _counterparts[line];
    final emphasized = !written && counterpart != null
        ? emphasizeChanges(
            spans,
            line.text,
            counterpart,
            (removed ? colors.diffRemoveText : colors.diffAddText)
                .withValues(alpha: 0.22),
          )
        : spans;
    final code = SelectableText.rich(
      TextSpan(
        children: [
          if (!written)
            TextSpan(
              text: removed ? '− ' : added ? '+ ' : '  ',
              style: TextStyle(color: colors.textMuted),
            ),
          ...emphasized,
        ],
      ),
      style: font.copyWith(color: colors.textSecondary),
    );
    return Container(
      decoration: BoxDecoration(
        color: removed
            ? colors.diffRemove
            : added
            ? colors.diffAdd
            : Colors.transparent,
        border: removed || added
            ? Border(
                left: BorderSide(
                  color: removed ? colors.diffRemoveText : colors.diffAddText,
                  width: 3,
                ),
              )
            : null,
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Container(
            width: numberWidth,
            padding: const EdgeInsets.only(right: 8),
            child: Text(
              '${number ?? ''}',
              textAlign: TextAlign.right,
              maxLines: 1,
              style: font.copyWith(
                color: removed
                    ? colors.diffRemoveText
                    : added
                    ? colors.diffAddText
                    : colors.textMuted,
              ),
            ),
          ),
          const SizedBox(width: 8),
          if (constrainCode) Expanded(child: code) else code,
          const SizedBox(width: 12),
        ],
      ),
    );
  }
}
