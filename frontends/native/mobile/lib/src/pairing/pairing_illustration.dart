import 'dart:math' as math;

import 'package:flutter/material.dart';

class PairingIllustration extends StatelessWidget {
  const PairingIllustration({
    super.key,
    required this.line,
    required this.accent,
  });

  final Color line;
  final Color accent;

  @override
  Widget build(BuildContext context) => SizedBox(
    height: 150,
    child: CustomPaint(painter: _PairingPainter(line, accent)),
  );
}

class KantoMark extends StatelessWidget {
  const KantoMark({super.key, required this.color});

  final Color color;

  @override
  Widget build(BuildContext context) => SizedBox.square(
    dimension: 24,
    child: CustomPaint(painter: _MarkPainter(color)),
  );
}

class PairingScanIcon extends StatelessWidget {
  const PairingScanIcon({super.key});

  @override
  Widget build(BuildContext context) => SizedBox.square(
    dimension: 24,
    child: CustomPaint(painter: _ScanPainter(IconTheme.of(context).color!)),
  );
}

class _ScanPainter extends CustomPainter {
  const _ScanPainter(this.color);

  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    canvas.drawPath(
      Path()
        ..moveTo(2, 7)
        ..lineTo(2, 2)
        ..lineTo(7, 2)
        ..moveTo(17, 2)
        ..lineTo(22, 2)
        ..lineTo(22, 7)
        ..moveTo(22, 17)
        ..lineTo(22, 22)
        ..lineTo(17, 22)
        ..moveTo(7, 22)
        ..lineTo(2, 22)
        ..lineTo(2, 17)
        ..moveTo(6, 12)
        ..lineTo(18, 12),
      Paint()
        ..color = color
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.8
        ..strokeCap = StrokeCap.round
        ..strokeJoin = StrokeJoin.round,
    );
  }

  @override
  bool shouldRepaint(_ScanPainter oldDelegate) => color != oldDelegate.color;
}

class _PairingPainter extends CustomPainter {
  const _PairingPainter(this.line, this.accent);

  final Color line;
  final Color accent;

  @override
  void paint(Canvas canvas, Size size) {
    final scale = math.min(size.width / 270, size.height / 150);
    canvas.save();
    canvas.translate((size.width - 270 * scale) / 2, 0);
    canvas.scale(scale);

    final outline = Paint()
      ..color = line
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.5
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    final arc = Path()
      ..moveTo(93, 53)
      ..cubicTo(125, 10, 196, 7, 236, 53);
    final dots = Paint()..color = line;
    for (final curve in arc.computeMetrics()) {
      for (var distance = 6.0; distance < curve.length; distance += 8) {
        final point = curve.getTangentForOffset(distance)!.position;
        if ((point.dx - 165).abs() > 13) {
          canvas.drawCircle(point, 1.2, dots);
        }
      }
    }
    _drawMark(canvas, const Offset(158, 13), 15, accent);

    // Laptop screen and base.
    canvas.drawPath(
      Path()
        ..moveTo(8, 127)
        ..lineTo(8, 64)
        ..quadraticBezierTo(8, 56, 16, 56)
        ..lineTo(113, 56)
        ..quadraticBezierTo(121, 56, 121, 64)
        ..lineTo(121, 127),
      outline,
    );
    canvas.drawPath(
      Path()
        ..moveTo(1, 127)
        ..lineTo(128, 127)
        ..lineTo(128, 131)
        ..quadraticBezierTo(128, 138, 121, 138)
        ..lineTo(8, 138)
        ..quadraticBezierTo(1, 138, 1, 131)
        ..close()
        ..moveTo(53, 127)
        ..quadraticBezierTo(53, 131, 57, 131)
        ..lineTo(72, 131)
        ..quadraticBezierTo(76, 131, 76, 127),
      outline,
    );
    canvas.drawPath(
      Path()
        ..moveTo(53, 87)
        ..lineTo(63, 92)
        ..lineTo(53, 97),
      outline,
    );
    canvas.drawLine(
      const Offset(67, 99),
      const Offset(76, 99),
      Paint()
        ..color = accent
        ..strokeWidth = 2
        ..strokeCap = StrokeCap.round,
    );

    // Phone and earpiece.
    canvas.drawRRect(
      RRect.fromRectAndRadius(
        const Rect.fromLTWH(222, 56, 47, 82),
        const Radius.circular(10),
      ),
      outline,
    );
    canvas.drawLine(const Offset(239, 64), const Offset(252, 64), outline);
    _drawMark(canvas, const Offset(238, 89), 15, accent);

    canvas.restore();
  }

  @override
  bool shouldRepaint(_PairingPainter oldDelegate) =>
      line != oldDelegate.line || accent != oldDelegate.accent;
}

class _MarkPainter extends CustomPainter {
  const _MarkPainter(this.color);

  final Color color;

  @override
  void paint(Canvas canvas, Size size) =>
      _drawMark(canvas, Offset.zero, size.width, color);

  @override
  bool shouldRepaint(_MarkPainter oldDelegate) => color != oldDelegate.color;
}

// Kanto's folded mark from brand/kanto-bot/production/kanto-mark.svg.
final _mark = Path()
  ..moveTo(16, 14)
  ..cubicTo(16, 10, 20, 8, 24, 11)
  ..lineTo(43, 23)
  ..lineTo(43, 77)
  ..lineTo(24, 89)
  ..cubicTo(20, 92, 16, 90, 16, 86)
  ..close()
  ..moveTo(46, 45)
  ..lineTo(80, 15)
  ..cubicTo(85, 11, 89, 14, 89, 19)
  ..lineTo(89, 38)
  ..cubicTo(89, 42, 87, 44, 84, 46)
  ..lineTo(61, 59)
  ..close()
  ..moveTo(47, 56)
  ..lineTo(82, 84)
  ..cubicTo(87, 88, 88, 92, 85, 96)
  ..cubicTo(82, 99, 78, 97, 75, 95)
  ..lineTo(45, 68)
  ..cubicTo(41, 64, 42, 60, 47, 56)
  ..close();

void _drawMark(Canvas canvas, Offset origin, double size, Color color) {
  canvas.save();
  canvas.translate(origin.dx, origin.dy);
  canvas.scale(size / 88);
  canvas.translate(-9, -10);
  canvas.drawPath(_mark, Paint()..color = color);
  canvas.restore();
}
