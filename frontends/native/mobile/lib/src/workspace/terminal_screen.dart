import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../rust/api.dart' as api;
import 'tool_style.dart';

double terminalCellWidth(TextStyle style, TextScaler scaler) {
  final painter = TextPainter(
    text: TextSpan(text: 'M', style: style),
    textScaler: scaler,
    textDirection: TextDirection.ltr,
  )..layout();
  final width = painter.width;
  painter.dispose();
  return width;
}

class TerminalScreen extends StatefulWidget {
  const TerminalScreen({
    super.key,
    required this.view,
    required this.running,
  });
  final api.PhoneTerminalView view;
  final bool running;

  @override
  State<TerminalScreen> createState() => _TerminalScreenState();
}

class _TerminalScreenState extends State<TerminalScreen> {
  late String _label = _screenText(widget.view);

  static String _screenText(api.PhoneTerminalView view) => view.rows
      .map(
        (row) => row
            .where((cell) => !cell.continuation)
            .map((cell) => cell.text)
            .join()
            .trimRight(),
      )
      .join('\n')
      .trimRight();

  @override
  void didUpdateWidget(TerminalScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.view != oldWidget.view &&
        (widget.view.sessionId != oldWidget.view.sessionId ||
            widget.view.revision != oldWidget.view.revision)) {
      _label = _screenText(widget.view);
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final style = workspaceCodeStyle(context);
    final scaler = MediaQuery.textScalerOf(context);
    return Semantics(
      label: _label,
      child: RepaintBoundary(
        child: CustomPaint(
          painter: _ScreenPainter(
            widget.view,
            widget.running,
            style,
            terminalCellWidth(style, scaler),
            workspaceCodeLineHeight(style, scaler),
            colors.textPrimary,
            colors.canvas,
            scaler,
          ),
          size: Size.infinite,
        ),
      ),
    );
  }
}

class _ScreenPainter extends CustomPainter {
  _ScreenPainter(
    this.view,
    this.running,
    this.style,
    this.cellWidth,
    this.lineHeight,
    this.foreground,
    this.background,
    this.scaler,
  );
  final api.PhoneTerminalView view;
  final bool running;
  final TextStyle style;
  final double cellWidth;
  final double lineHeight;
  final Color foreground;
  final Color background;
  final TextScaler scaler;

  @override
  void paint(Canvas canvas, Size size) {
    canvas.save();
    canvas.clipRect(Offset.zero & size);
    for (var row = 0; row < view.rows.length; row++) {
      final cells = view.rows[row];
      for (var col = 0; col < cells.length; col++) {
        final cell = cells[col];
        if (cell.continuation) continue;
        var fg = cell.foreground == null ? foreground : Color(cell.foreground!);
        var bg = cell.background == null ? background : Color(cell.background!);
        if (cell.inverse) {
          final swap = fg;
          fg = bg;
          bg = swap;
        }
        final offset = Offset(col * cellWidth, row * lineHeight);
        if (cell.background != null || cell.inverse) {
          canvas.drawRect(
            offset & Size(cellWidth * (cell.wide ? 2 : 1), lineHeight),
            Paint()..color = bg,
          );
        }
        if (!cell.underline && (cell.text.isEmpty || cell.text == ' ')) {
          continue;
        }
        final painter = TextPainter(
          text: TextSpan(
            text: cell.text,
            style: style.copyWith(
              color: cell.dim ? fg.withValues(alpha: .5) : fg,
              fontWeight: cell.bold ? FontWeight.w700 : FontWeight.w400,
              fontStyle: cell.italic ? FontStyle.italic : FontStyle.normal,
              decoration: cell.underline
                  ? TextDecoration.underline
                  : TextDecoration.none,
            ),
          ),
          textDirection: TextDirection.ltr,
          textScaler: scaler,
        )..layout();
        painter.paint(canvas, offset);
        painter.dispose();
      }
    }
    if (view.cursorVisible && running) {
      canvas.drawRect(
        Rect.fromLTWH(
          view.cursorCol * cellWidth,
          view.cursorRow * lineHeight,
          1,
          lineHeight,
        ),
        Paint()..color = foreground,
      );
    }
    canvas.restore();
  }

  @override
  bool shouldRepaint(_ScreenPainter old) =>
      old.view.sessionId != view.sessionId ||
      old.view.revision != view.revision ||
      old.running != running ||
      old.style != style ||
      old.cellWidth != cellWidth ||
      old.lineHeight != lineHeight ||
      old.foreground != foreground ||
      old.background != background ||
      old.scaler != scaler;
}
