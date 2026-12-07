// The phone dashboard's look, after the web's `components/mobile/sidebar/
// dashboard.css`: the crisp mock's PhoneDashboard at the phone's 90 %, so its
// plain px appear here at 0.9x. Touch targets stay a whole 44.
import 'package:flutter/material.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../color_tokens.dart';
import '../rust/api.dart' as api;

/// The smallest touch target.
const double touch = 44;

/// The page's side gutter.
const double gutter = 14.4;

/// The dashboard's own tokens beside [KantoColors].
extension DashboardColors on KantoColors {
  /// The phone shell's canvas, which the dashboard and its sheets sit on.
  Color get page => workspaceCanvas;

  /// `--border-default`: buttons and dashed outlines, a step above [border].
  Color get strongBorder => border == KantoColors.dark.border
      ? const Color(0xff484848)
      : border == KantoColors.light.border
      ? const Color(0xffc5c5bf)
      : border;
}

/// A run kind's colour (`--kanto-kind-*`).
Color kindColor(BuildContext context, api.RunHistoryKind kind) {
  final dark = Theme.of(context).brightness == Brightness.dark;
  return switch (kind) {
    api.RunHistoryKind.chat =>
      dark ? const Color(0xff3987e5) : const Color(0xff2a78d6),
    api.RunHistoryKind.subagent =>
      dark ? const Color(0xff008300) : const Color(0xff1f8f45),
    api.RunHistoryKind.bot =>
      dark ? const Color(0xff8e6bd8) : const Color(0xff7a56c9),
    api.RunHistoryKind.workflow =>
      dark ? const Color(0xffd55181) : const Color(0xffd8578c),
  };
}

const sansFamily = 'Phone Sans';
const monoFamily = 'Phone Mono';

/// Dashboard text: Inter at the mock's tight tracking.
TextStyle pdText(
  Color color, {
  double size = 12.6,
  FontWeight weight = FontWeight.w400,
  double? height,
  bool mono = false,
  FontStyle? style,
}) => TextStyle(
  color: color,
  fontSize: size,
  fontWeight: weight,
  height: height,
  fontStyle: style,
  fontFamily: mono ? monoFamily : sansFamily,
  fontFeatures: const [FontFeature.tabularFigures()],
  letterSpacing: mono ? 0 : -.005 * size,
);

/// The dashboard's outline icons (Lucide, as the mock draws them), stroke 2.
enum DashGlyph {
  chat(
    '<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>',
  ),
  error(
    '<circle cx="12" cy="12" r="10"/>'
    '<line x1="12" x2="12" y1="8" y2="12"/><line x1="12" x2="12.01" y1="16" y2="16"/>',
  ),
  shield(
    '<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>',
  ),
  globe(
    '<circle cx="12" cy="12" r="10"/>'
    '<path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>',
  ),
  chevron('<path d="m6 9 6 6 6-6"/>'),
  right('<path d="m9 18 6-6-6-6"/>'),
  left('<path d="m15 18-6-6 6-6"/>'),
  back('<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>'),
  square('<rect width="18" height="18" x="3" y="3" rx="2"/>'),
  calendar(
    '<path d="M8 2v4"/><path d="M16 2v4"/>'
    '<rect width="18" height="18" x="3" y="4" rx="2"/><path d="M3 10h18"/>',
  ),
  key(
    '<path d="M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z"/>'
    '<circle cx="16.5" cy="7.5" r=".5" fill="currentColor"/>',
  );

  const DashGlyph(this.body);
  final String body;
}

class Glyph extends StatelessWidget {
  const Glyph(this.glyph, {super.key, this.size = 14, required this.color});

  final DashGlyph glyph;
  final double size;
  final Color color;

  @override
  Widget build(BuildContext context) => SvgPicture.string(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" '
    'stroke="currentColor" stroke-width="2" stroke-linecap="round" '
    'stroke-linejoin="round">${glyph.body}</svg>',
    width: size,
    height: size,
    theme: SvgTheme(currentColor: color),
  );
}

/// `.pd-btn`: drawn 32.4 tall with a 1 px border, laid out a whole touch
/// target tall so the hit area is 44. [pill] is the phone Needs you row's
/// button (`.need-buttons .sk-btn`): a raised pill, or filled in the text
/// colour when [primary].
class PdButton extends StatelessWidget {
  const PdButton(
    this.label, {
    super.key,
    this.onPressed,
    this.semantics,
    this.primary = false,
    this.pill = false,
  });

  final String label;

  /// The row's main action: the accent, or the text colour on a [pill].
  final bool primary;
  final bool pill;

  /// Null greys the button out.
  final VoidCallback? onPressed;
  final String? semantics;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final fill = pill
        ? (primary ? colors.textPrimary : colors.raised)
        : (primary ? colors.accent : null);
    final ink = pill
        ? (primary ? colors.canvas : colors.textPrimary)
        : (primary ? Colors.white : colors.textPrimary);
    return Semantics(
      button: true,
      enabled: onPressed != null,
      label: semantics,
      onTap: semantics == null ? null : onPressed,
      excludeSemantics: semantics != null,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: onPressed,
        child: SizedBox(
          height: touch,
          child: Center(
            child: Opacity(
              opacity: onPressed == null ? .5 : 1,
              child: Container(
                height: pill ? 39.6 : 32.4,
                padding: EdgeInsets.symmetric(horizontal: pill ? 16.2 : 12.6),
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  color: fill,
                  border: pill
                      ? null
                      : Border.all(
                          color: primary ? colors.accent : colors.strongBorder,
                        ),
                  borderRadius: BorderRadius.circular(pill ? 19.8 : 9),
                ),
                child: Text(
                  label,
                  maxLines: 1,
                  style: pdText(ink),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// `.pd-card`: a bordered group of rows on the page gutters.
Widget pdCard(BuildContext context, List<Widget> children) {
  final colors = KantoColors.of(context);
  return Container(
    margin: const EdgeInsets.symmetric(horizontal: gutter),
    clipBehavior: Clip.antiAlias,
    decoration: BoxDecoration(
      color: colors.panel,
      border: Border.all(color: colors.border),
      borderRadius: BorderRadius.circular(10.8),
    ),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: children,
    ),
  );
}

/// `.pd-icon`: a 44 px square icon button.
class PdIconButton extends StatelessWidget {
  const PdIconButton({
    super.key,
    required this.glyph,
    required this.label,
    this.onPressed,
    this.size = 16,
    this.color,
    this.dimmed = .3,
  });

  final DashGlyph glyph;
  final String label;
  final VoidCallback? onPressed;
  final double size;
  final Color? color;

  /// The opacity while disabled.
  final double dimmed;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Semantics(
      button: true,
      enabled: onPressed != null,
      label: label,
      onTap: onPressed,
      excludeSemantics: true,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: onPressed,
        child: SizedBox.square(
          dimension: touch,
          child: Center(
            child: Opacity(
              opacity: onPressed == null ? dimmed : 1,
              child: Glyph(
                glyph,
                size: size,
                color: color ?? colors.textSecondary,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// `.dash-kind`: a run's kind as a dot with a soft ring.
class KindDot extends StatelessWidget {
  const KindDot(this.color, {super.key});
  final Color color;
  @override
  Widget build(BuildContext context) => Container(
    width: 7.2,
    height: 7.2,
    decoration: BoxDecoration(
      color: color,
      shape: BoxShape.circle,
      boxShadow: [
        BoxShadow(color: color.withValues(alpha: .25), spreadRadius: 1.8),
      ],
    ),
  );
}

/// The dashboard's bottom sheets: the canvas, a 21.6 px top radius and a
/// border, no grabber (`data-variant=dashboard`).
Future<T?> showDashboardSheet<T>(
  BuildContext context, {
  required String label,
  required WidgetBuilder builder,
}) {
  final colors = KantoColors.of(context);
  return showModalBottomSheet<T>(
    context: context,
    isScrollControlled: true,
    useSafeArea: true,
    backgroundColor: colors.page,
    barrierColor: const Color(0x66000000),
    elevation: 0,
    constraints: BoxConstraints(
      maxWidth: 468,
      maxHeight: MediaQuery.sizeOf(context).height * .9,
    ),
    shape: RoundedRectangleBorder(
      borderRadius: const BorderRadius.vertical(top: Radius.circular(21.6)),
      side: BorderSide(color: colors.border),
    ),
    builder: (context) => Semantics(
      scopesRoute: true,
      namesRoute: true,
      explicitChildNodes: true,
      label: label,
      child: SafeArea(top: false, child: builder(context)),
    ),
  );
}

/// `.pd-sheet-heading`: the sheet's title row.
class SheetHeading extends StatelessWidget {
  const SheetHeading({super.key, required this.title, this.leading});
  final String title;
  final Widget? leading;
  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: gutter, vertical: 10.8),
      child: Row(
        children: [
          if (leading != null) ...[leading!, const SizedBox(width: 10.8)],
          Expanded(
            child: Semantics(
              header: true,
              child: Text(
                title,
                style: pdText(
                  colors.textPrimary,
                  size: 13.5,
                  weight: FontWeight.w600,
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// `.pd-sheet-option`: a full-width choice with an optional trailing icon or
/// word. A [shown] row only tells something, so it never reads as off.
class SheetOption extends StatelessWidget {
  const SheetOption({
    super.key,
    required this.label,
    this.description = '',
    this.glyph,
    this.glyphSize = 14,
    this.end,
    this.shown = false,
    this.onPressed,
  });
  final String label;
  final String description;
  final DashGlyph? glyph;
  final double glyphSize;
  final String? end;
  final bool shown;
  final VoidCallback? onPressed;
  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Opacity(
      opacity: onPressed == null && !shown ? .5 : 1,
      child: Material(
        type: MaterialType.transparency,
        child: InkWell(
          onTap: onPressed,
          borderRadius: BorderRadius.circular(10.8),
          splashFactory: NoSplash.splashFactory,
          highlightColor: colors.hover,
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: touch),
            child: Padding(
              padding: const EdgeInsets.all(10.8),
              child: Row(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(label, style: pdText(colors.textPrimary)),
                        if (description.isNotEmpty)
                          Text(
                            description,
                            style: pdText(colors.textSecondary),
                          ),
                      ],
                    ),
                  ),
                  if (end case final end?) ...[
                    const SizedBox(width: 10.8),
                    Text(end, style: pdText(colors.textMuted, size: 11.7)),
                  ],
                  if (glyph != null) ...[
                    const SizedBox(width: 10.8),
                    Glyph(glyph!, size: glyphSize, color: colors.textPrimary),
                  ],
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// `.pd-sheet-options`.
class SheetOptions extends StatelessWidget {
  const SheetOptions({super.key, required this.children});
  final List<Widget> children;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(7.2, 0, 7.2, 10.8),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final (index, child) in children.indexed) ...[
          if (index > 0) const SizedBox(height: 1.8),
          child,
        ],
      ],
    ),
  );
}

/// A 1 px dashed rounded outline, as CSS draws `border: 1px dashed`.
class DashedOutline extends CustomPainter {
  const DashedOutline({required this.color, required this.radius});
  final Color color;
  final double radius;

  @override
  void paint(Canvas canvas, Size size) {
    final outline = RRect.fromRectAndRadius(
      (Offset.zero & size).deflate(.5),
      Radius.circular(radius),
    );
    final paint = Paint()
      ..color = color
      ..style = PaintingStyle.stroke;
    for (final metric in (Path()..addRRect(outline)).computeMetrics()) {
      for (var d = 0.0; d < metric.length; d += 6) {
        canvas.drawPath(metric.extractPath(d, d + 3), paint);
      }
    }
  }

  @override
  bool shouldRepaint(DashedOutline old) =>
      old.color != color || old.radius != radius;
}
