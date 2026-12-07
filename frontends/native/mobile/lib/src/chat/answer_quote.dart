import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../color_tokens.dart';

class AnswerQuote {
  const AnswerQuote(this.text, {this.note = ''});

  final String text;
  final String note;

  String get excerpt => text.replaceAll(RegExp(r'\s+'), ' ').trim();

  String get label {
    final short = excerpt.characters.length > 24
        ? '${_beforeLastWord(excerpt.characters.take(24).toString())}…'
        : excerpt;
    return 'Quote · “$short”';
  }

  // Cut at the last whole word so the chip never ends mid-word ("w…").
  static String _beforeLastWord(String head) {
    final space = head.lastIndexOf(RegExp(r'\s'));
    return (space > 0 ? head.substring(0, space) : head).trimRight();
  }
}

/// Quotes expand into readable Markdown over the existing plain-text draft
/// and send calls. The same format restores chips from saved chat history.
class QuotedMessage {
  const QuotedMessage(this.text, this.quotes);

  final String text;
  final List<AnswerQuote> quotes;

  static const _heading = '> **Quote**';
  static final _block = RegExp(
    r'(?:^|\n\n)> \*\*Quote\*\*(?: — ([^\n]*))?\n(>[^\n]*(?:\n>[^\n]*)*)'
    r'(?=\n\n|$)',
  );

  factory QuotedMessage.parse(String message) {
    // Only recognize a suffix consisting of complete quote blocks.
    final matches = _block.allMatches(message).toList();
    var end = message.length;
    final quotes = <AnswerQuote>[];
    for (final match in matches.reversed) {
      if (match.end != end) break;
      final excerpt = match[2]!
          .split('\n')
          .map(
            (line) =>
                line.startsWith('> ') ? line.substring(2) : line.substring(1),
          )
          .join('\n');
      if (excerpt.trim().isEmpty) break;
      quotes.add(AnswerQuote(excerpt, note: match[1] ?? ''));
      end = match.start;
    }
    return QuotedMessage(message.substring(0, end), quotes.reversed.toList());
  }

  String toText() => [
    if (text.isNotEmpty) text,
    for (final quote in quotes)
      '$_heading${quote.note.isEmpty ? '' : ' — ${quote.note}'}\n'
          '${quote.text.split('\n').map((line) => '> $line').join('\n')}',
  ].join('\n\n');
}

Widget answerQuoteToolbar(
  BuildContext context,
  EditableTextState editable,
  ValueChanged<String> onQuote,
) {
  final value = editable.textEditingValue;
  final selection = value.selection;
  final picked = selection.isValid && !selection.isCollapsed
      ? selection.textInside(value.text).trim()
      : '';
  final toolbar = _selectionToolbar(context, editable);
  if (picked.isEmpty) return toolbar;

  final anchors = editable.contextMenuAnchors;
  final colors = KantoColors.of(context);
  final below = anchors.secondaryAnchor ?? anchors.primaryAnchor;
  final height =
      MediaQuery.sizeOf(context).height -
      MediaQuery.viewInsetsOf(context).bottom -
      MediaQuery.paddingOf(context).bottom;
  final offset = Offset(
    below.dx,
    // If the normal menu flips below the selection, leave room for it.
    math.max(
      0,
      math.min(
        below.dy + (anchors.primaryAnchor.dy < 56 ? 64 : 10),
        height - 48,
      ),
    ),
  );
  return Stack(
    children: [
      CustomSingleChildLayout(
        delegate: TextSelectionToolbarLayoutDelegate(
          anchorAbove: anchors.primaryAnchor,
          anchorBelow: offset,
          fitsAbove: false,
        ),
        child: Material(
          color: colors.raised,
          shape: StadiumBorder(side: BorderSide(color: colors.border)),
          child: InkWell(
            customBorder: const StadiumBorder(),
            mouseCursor: SystemMouseCursors.click,
            canRequestFocus: false,
            onTap: () {
              editable.userUpdateTextEditingValue(
                value.copyWith(
                  selection: TextSelection.collapsed(offset: selection.end),
                ),
                SelectionChangedCause.toolbar,
              );
              editable.hideToolbar();
              onQuote(picked);
            },
            child: Container(
              constraints: const BoxConstraints(minHeight: 44),
              padding: const EdgeInsets.symmetric(horizontal: 18),
              child: Center(
                widthFactor: 1,
                heightFactor: 1,
                child: Text(
                  'Quote',
                  style: TextStyle(
                    color: colors.textPrimary,
                    fontSize: 15,
                    fontWeight: FontWeight.w500,
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
      toolbar,
    ],
  );
}

Widget _selectionToolbar(BuildContext context, EditableTextState editable) {
  // Keep the platform's actions. On Android, render their labels in the
  // phone UI's font, as with the Quote button.
  if (Theme.of(context).platform != TargetPlatform.android) {
    return AdaptiveTextSelectionToolbar.editableText(
      editableTextState: editable,
    );
  }
  final items = editable.contextMenuButtonItems;
  return AdaptiveTextSelectionToolbar(
    anchors: editable.contextMenuAnchors,
    children: [
      for (var i = 0; i < items.length; i++)
        TextSelectionToolbarTextButton(
          padding: TextSelectionToolbarTextButton.getPadding(i, items.length),
          onPressed: items[i].onPressed,
          child: Text(
            AdaptiveTextSelectionToolbar.getButtonLabel(context, items[i]),
            style: const TextStyle(fontFamily: 'Phone Sans'),
          ),
        ),
    ],
  );
}

class QuoteChip extends StatelessWidget {
  const QuoteChip({super.key, required this.quote, this.onTap});

  final AnswerQuote quote;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final shape = StadiumBorder(
      side: BorderSide(color: colors.textPrimary.withValues(alpha: .09)),
    );
    final label = Padding(
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        spacing: 4,
        children: [
          Icon(Icons.format_quote, size: 13, color: colors.textSecondary),
          Flexible(
            child: Text(
              quote.label,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(color: colors.textPrimary, fontSize: 13),
            ),
          ),
        ],
      ),
    );
    return Material(
      color: Color.alphaBlend(
        colors.textPrimary.withValues(alpha: .09),
        colors.content,
      ),
      shape: shape,
      child: onTap == null
          ? Tooltip(message: quote.text, child: label)
          : InkWell(
              customBorder: shape,
              mouseCursor: SystemMouseCursors.click,
              onTap: onTap,
              child: label,
            ),
    );
  }
}

class QuoteNote extends StatefulWidget {
  const QuoteNote({
    super.key,
    required this.quote,
    required this.onChanged,
    required this.onRemove,
    required this.onDone,
  });

  final AnswerQuote quote;
  final ValueChanged<String> onChanged;
  final VoidCallback onRemove;
  final VoidCallback onDone;

  @override
  State<QuoteNote> createState() => _QuoteNoteState();
}

class _QuoteNoteState extends State<QuoteNote> {
  late final _field = TextEditingController(text: widget.quote.note);

  @override
  void dispose() {
    _field.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final border = OutlineInputBorder(
      borderRadius: BorderRadius.circular(12),
      borderSide: BorderSide(color: colors.border),
    );
    return Container(
      margin: const EdgeInsets.only(bottom: 8, right: 6),
      padding: const EdgeInsets.fromLTRB(10, 8, 10, 10),
      decoration: BoxDecoration(
        color: colors.input,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: colors.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(
                child: Text(
                  'Quote',
                  style: TextStyle(color: colors.textSecondary, fontSize: 13),
                ),
              ),
              _action('Remove', widget.onRemove, colors.textSecondary),
              _action('Done', widget.onDone, colors.textPrimary, strong: true),
            ],
          ),
          const SizedBox(height: 8),
          LayoutBuilder(
            builder: (context, constraints) {
              final style = TextStyle(
                color: colors.textPrimary,
                fontSize: 14,
                height: 20 / 14,
              );
              final excerpt = widget.quote.excerpt;
              return Text(
                _notePreview(context, excerpt, style, constraints.maxWidth),
                maxLines: 3,
                overflow: TextOverflow.ellipsis,
                style: style,
              );
            },
          ),
          const SizedBox(height: 8),
          Semantics(
            label: 'Note for this chip',
            child: TextField(
              controller: _field,
              autofocus: true,
              textInputAction: TextInputAction.done,
              onChanged: widget.onChanged,
              onSubmitted: (_) => widget.onDone(),
              style: TextStyle(color: colors.textPrimary, fontSize: 15),
              decoration: InputDecoration(
                hintText: 'Add a note',
                hintStyle: TextStyle(color: colors.textSecondary),
                isDense: true,
                filled: false,
                constraints: const BoxConstraints(minHeight: 44),
                contentPadding: const EdgeInsets.symmetric(
                  horizontal: 12,
                  vertical: 11,
                ),
                border: border,
                enabledBorder: border,
                focusedBorder: border,
              ),
            ),
          ),
        ],
      ),
    );
  }

  // Leave room for the ellipsis and stop at the preceding word boundary.
  String _notePreview(
    BuildContext context,
    String excerpt,
    TextStyle style,
    double width,
  ) {
    final effective = DefaultTextStyle.of(context).style.merge(style);
    final painter = TextPainter(
      text: TextSpan(text: excerpt, style: effective),
      textDirection: Directionality.of(context),
      textScaler: MediaQuery.textScalerOf(context),
      maxLines: 3,
      ellipsis: '…',
    )..layout(maxWidth: width);
    try {
      if (!painter.didExceedMaxLines) return excerpt;
      final lastLine = painter.computeLineMetrics().last;
      final end = painter
          .getPositionForOffset(Offset(width, lastLine.baseline - 1))
          .offset;
      final leading = excerpt.substring(0, end);
      for (final space in RegExp(
        r'\s+',
      ).allMatches(leading).toList().reversed) {
        final shortened = '${leading.substring(0, space.start)}…';
        painter.text = TextSpan(text: shortened, style: effective);
        painter.layout(maxWidth: width);
        if (!painter.didExceedMaxLines) return shortened;
      }
      return '…';
    } finally {
      painter.dispose();
    }
  }

  Widget _action(
    String label,
    VoidCallback onTap,
    Color color, {
    bool strong = false,
  }) {
    return TextButton(
      onPressed: onTap,
      style: TextButton.styleFrom(
        foregroundColor: color,
        enabledMouseCursor: SystemMouseCursors.click,
        minimumSize: const Size(0, 36),
        padding: const EdgeInsets.symmetric(horizontal: 8),
        tapTargetSize: MaterialTapTargetSize.shrinkWrap,
        textStyle: TextStyle(
          fontFamily: 'Phone Sans',
          fontSize: 13,
          fontWeight: strong ? FontWeight.w500 : FontWeight.w400,
        ),
      ),
      child: Text(label),
    );
  }
}
