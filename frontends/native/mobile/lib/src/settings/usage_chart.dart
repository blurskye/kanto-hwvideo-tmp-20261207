import 'dart:math' as math;

import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../rust/api.dart' as api;

typedef UsageCostSeries = (String, api.UsageCostBasis);

String costSeriesLabel(UsageCostSeries series) {
  final (currency, basis) = series;
  final label = switch (basis) {
    api.UsageCostBasis.providerBilled => 'Billed',
    api.UsageCostBasis.estimatedApi => 'Estimated',
    api.UsageCostBasis.subscriptionApiEquivalent => 'API-equivalent',
  };
  return '$currency · $label';
}

api.UsageCost? costFor(api.UsageBucket bucket, UsageCostSeries? series) {
  for (final cost in bucket.costs) {
    if ((cost.currency, cost.basis) == series) return cost;
  }
  return null;
}

/// Missing measurements stay gaps. Each cost line has one currency and basis.
class UsageChart extends StatelessWidget {
  const UsageChart({
    super.key,
    required this.buckets,
    required this.tokens,
    required this.from,
    required this.until,
    required this.granularity,
    this.costSeries,
  });

  final List<api.UsageBucket> buckets;
  final bool tokens;
  final int from;
  final int until;
  final api.UsageGranularity granularity;
  final UsageCostSeries? costSeries;

  double? value(api.UsageBucket bucket) {
    if (tokens) return bucket.totalTokens?.toDouble();
    final cost = costFor(bucket, costSeries);
    return cost == null ? null : cost.millionths / 1000000;
  }

  @override
  Widget build(BuildContext context) {
    final points = [for (final bucket in buckets) value(bucket)];
    final colors = KantoColors.of(context);
    final scaler = MediaQuery.textScalerOf(context);
    final series = costSeries;
    return Semantics(
      label: tokens
          ? 'Tokens over time. See the numbers below.'
          : series == null
          ? 'Cost over time. See the numbers below.'
          : '${costSeriesLabel(series)} cost over time. See the numbers below.',
      child: SizedBox(
        height: 230 + math.max(0.0, scaler.scale(10) - 10) * 2,
        width: double.infinity,
        child: Stack(
          children: [
            Positioned.fill(
              child: CustomPaint(
                painter: _UsageChartPainter(
                  timestamps: [for (final bucket in buckets) bucket.startsAt],
                  points: points,
                  colors: colors,
                  tokens: tokens,
                  currency: series?.$1,
                  from: from,
                  until: until,
                  interval: switch (granularity) {
                    api.UsageGranularity.hour => 3600,
                    api.UsageGranularity.day => 86400,
                  },
                  scaler: scaler,
                ),
              ),
            ),
            if (!points.any((point) => point != null))
              Positioned(
                top: 72,
                left: 0,
                right: 0,
                child: Text(
                  'No data in this range',
                  textAlign: TextAlign.center,
                  style: TextStyle(color: colors.textMuted, fontSize: 11),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

class _UsageChartPainter extends CustomPainter {
  _UsageChartPainter({
    required this.timestamps,
    required this.points,
    required this.colors,
    required this.tokens,
    required this.currency,
    required this.from,
    required this.until,
    required this.interval,
    required this.scaler,
  });

  final List<int> timestamps;
  final List<double?> points;
  final KantoColors colors;
  final bool tokens;
  final String? currency;
  final int from;
  final int until;
  final int interval;
  final TextScaler scaler;

  String number(double value) {
    if (tokens) {
      if (value >= 1000000) return '${(value / 1000000).toStringAsFixed(1)}M';
      if (value >= 1000) return '${(value / 1000).toStringAsFixed(1)}k';
      return value.toStringAsFixed(0);
    }
    return '${currency == 'USD' ? '\$' : '${currency ?? ''} '}${value.toStringAsFixed(value < 1 ? 2 : 0)}';
  }

  TextPainter label(String text, double maxWidth) => TextPainter(
    text: TextSpan(
      text: text,
      style: TextStyle(
        color: colors.textMuted,
        fontSize: 10,
        fontFamily: 'Phone Sans',
      ),
    ),
    textDirection: TextDirection.ltr,
    textScaler: scaler,
    maxLines: 1,
    ellipsis: '…',
  )..layout(maxWidth: maxWidth);

  @override
  void paint(Canvas canvas, Size size) {
    if (size.width < 32) return;
    final measurements = points.whereType<double>();
    final maximum = measurements.fold<double>(0, math.max);
    final ceiling = maximum == 0 ? 1.0 : maximum * 1.1;
    final ticks = [
      for (var i = 0; i <= 2; i++)
        label(
          i == 0 ? '0' : (measurements.isEmpty ? '—' : number(ceiling * i / 2)),
          size.width / 3,
        ),
    ];
    final tickWidth = ticks.map((tick) => tick.width).reduce(math.max);
    final tickHeight = ticks.first.height;
    final plot = Rect.fromLTRB(
      tickWidth + 8,
      tickHeight / 2 + 8,
      size.width - 8,
      size.height - tickHeight - 17,
    );
    final grid = Paint()
      ..color = colors.border
      ..strokeWidth = 1;
    for (var i = 0; i < ticks.length; i++) {
      final y = plot.bottom - plot.height * i / 2;
      canvas.drawLine(Offset(plot.left, y), Offset(plot.right, y), grid);
      final tick = ticks[i];
      tick.paint(
        canvas,
        Offset(plot.left - 6 - tick.width, y - tick.height / 2),
      );
      tick.dispose();
    }

    final duration = math.max(1, until - from);
    final path = Path();
    final pointPaint = Paint()..color = colors.link;
    int? previous;
    for (var i = 0; i < points.length; i++) {
      final value = points[i];
      if (value == null) {
        previous = null;
        continue;
      }
      final start = timestamps[i];
      // The first bucket can start before the query if it is only partly covered.
      final x =
          plot.left + (math.max(start, from) - from) / duration * plot.width;
      final y = plot.bottom - value / ceiling * plot.height;
      if (previous != null && start - previous == interval) {
        path.lineTo(x, y);
      } else {
        path.moveTo(x, y);
      }
      previous = start;
      canvas.drawCircle(Offset(x, y), 1.5, pointPaint);
    }
    canvas.drawPath(
      path,
      Paint()
        ..color = colors.link
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.5,
    );
    for (final (time, right) in [(from, false), (until, true)]) {
      final date = DateTime.fromMillisecondsSinceEpoch(time * 1000, isUtc: true);
      const months = [
        'JAN',
        'FEB',
        'MAR',
        'APR',
        'MAY',
        'JUN',
        'JUL',
        'AUG',
        'SEP',
        'OCT',
        'NOV',
        'DEC',
      ];
      final tick = label('${months[date.month - 1]} ${date.day}', plot.width / 2);
      tick.paint(
        canvas,
        Offset(right ? plot.right - tick.width : plot.left, plot.bottom + 9),
      );
      tick.dispose();
    }
  }

  @override
  bool shouldRepaint(_UsageChartPainter oldDelegate) =>
      !listEquals(oldDelegate.timestamps, timestamps) ||
      !listEquals(oldDelegate.points, points) ||
      oldDelegate.tokens != tokens ||
      oldDelegate.currency != currency ||
      oldDelegate.from != from ||
      oldDelegate.until != until ||
      oldDelegate.interval != interval ||
      oldDelegate.scaler != scaler ||
      oldDelegate.colors != colors;
}
