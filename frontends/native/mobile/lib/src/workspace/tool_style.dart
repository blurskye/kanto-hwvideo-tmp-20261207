import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../color_tokens.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../settings/phone_preferences.dart';

/// Text preferences for real code widgets. The terminal still lays out cells.
String codeFontFamily(BuildContext context) =>
    PhonePreferencesScope.maybeOf(context)?.value?.codeFont ==
        api.PhoneCodeFont.system
    ? 'monospace'
    : 'Phone Mono';

TextStyle workspaceCodeStyle(BuildContext context) => TextStyle(
  fontFamily: codeFontFamily(context),
  fontSize: (PhonePreferencesScope.maybeOf(context)?.value?.codeSize ?? 12)
      .toDouble(),
  height: 16 / 12,
  letterSpacing: 0,
  fontWeight: FontWeight.w400,
);

double workspaceCodeLineHeight(TextStyle style, TextScaler scaler) =>
    scaler.scale(style.fontSize!) * style.height!;

bool codeWrap(BuildContext context) =>
    PhonePreferencesScope.maybeOf(context)?.value?.codeWrap ?? false;

Color toolCanvas(BuildContext context) =>
    KantoColors.of(context).workspaceCanvas;

ThemeData toolTheme(BuildContext context) {
  final colors = KantoColors.of(context);
  final theme = Theme.of(context);
  return theme.copyWith(
    textTheme: theme.textTheme.apply(
      fontFamily: 'Phone Sans',
      letterSpacingFactor: 0,
    ),
    iconButtonTheme: IconButtonThemeData(
      style: IconButton.styleFrom(
        minimumSize: const Size(44, 44),
        overlayColor: colors.hover,
        animationDuration: Duration.zero,
      ),
    ),
    textButtonTheme: TextButtonThemeData(
      style: TextButton.styleFrom(
        foregroundColor: colors.textPrimary,
        overlayColor: colors.hover,
        animationDuration: Duration.zero,
        minimumSize: const Size(44, 44),
        textStyle: Theme.of(context).textTheme.bodyMedium?.copyWith(
          fontFamily: 'Phone Sans',
          fontSize: 13,
          fontWeight: FontWeight.w400,
          letterSpacing: 0,
        ),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(8)),
      ),
    ),
  );
}

/// Flat web controls: no Material padding, ripple, elevation or pill shape.
class ToolButton extends StatelessWidget {
  const ToolButton({
    super.key,
    required this.onPressed,
    required this.child,
    this.style,
  });
  final VoidCallback? onPressed;
  final Widget child;
  final ButtonStyle? style;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final states = <WidgetState>{if (onPressed == null) WidgetState.disabled};
    final size = style?.minimumSize?.resolve(states) ?? const Size(44, 44);
    final color =
        style?.foregroundColor?.resolve(states) ?? colors.textSecondary;
    return Semantics(
      button: true,
      enabled: onPressed != null,
      child: InkWell(
        onTap: onPressed,
        splashFactory: NoSplash.splashFactory,
        hoverColor: colors.hover,
        highlightColor: colors.hover,
        focusColor: colors.selected,
        child: ConstrainedBox(
          constraints: BoxConstraints(
            minWidth: size.width,
            minHeight: size.height,
          ),
          child: Padding(
            padding:
                style?.padding?.resolve(states) ??
                const EdgeInsets.symmetric(horizontal: 8),
            child: Center(
              widthFactor: 1,
              heightFactor: 1,
              child: DefaultTextStyle.merge(
                style: TextStyle(
                  fontFamily: 'Phone Sans',
                  fontSize: 13,
                  fontWeight: FontWeight.w400,
                  letterSpacing: 0,
                  color: onPressed == null
                      ? color.withValues(alpha: .45)
                      : color,
                ),
                child: child,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class ToolRow extends StatelessWidget {
  const ToolRow({
    super.key,
    required this.title,
    this.leading,
    this.trailing,
    this.onTap,
    this.minTileHeight = 44,
  });
  final Widget title;
  final Widget? leading;
  final Widget? trailing;
  final VoidCallback? onTap;
  final double minTileHeight;

  @override
  Widget build(BuildContext context) => ToolButton(
    onPressed: onTap,
    style: TextButton.styleFrom(
      minimumSize: Size(0, minTileHeight),
      padding: const EdgeInsets.symmetric(horizontal: 12),
      foregroundColor: KantoColors.of(context).textPrimary,
    ),
    child: Row(
      children: [
        if (leading != null) ...[leading!, const SizedBox(width: 8)],
        Expanded(child: title),
        ?trailing,
      ],
    ),
  );
}

class ToolDialog extends StatelessWidget {
  const ToolDialog({
    super.key,
    required this.title,
    required this.content,
    required this.actions,
  });
  final Widget title;
  final Widget content;
  final List<Widget> actions;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    const textStyle = TextStyle(fontFamily: 'Phone Sans', fontSize: 13);
    return AlertDialog(
      scrollable: true,
      constraints: const BoxConstraints(maxWidth: 340),
      insetPadding: const EdgeInsets.all(16),
      backgroundColor: colors.panel,
      surfaceTintColor: Colors.transparent,
      elevation: 0,
      shape: RoundedRectangleBorder(
        side: BorderSide(color: colors.border),
        borderRadius: BorderRadius.circular(12),
      ),
      titlePadding: const EdgeInsets.fromLTRB(16, 16, 16, 0),
      contentPadding: const EdgeInsets.fromLTRB(16, 12, 16, 0),
      actionsPadding: const EdgeInsets.fromLTRB(16, 16, 16, 16),
      titleTextStyle: textStyle.copyWith(
        color: colors.textPrimary,
        fontSize: 16,
        fontWeight: FontWeight.w600,
      ),
      contentTextStyle: textStyle.copyWith(color: colors.textPrimary),
      title: title,
      content: content,
      actions: actions,
    );
  }
}

class ToolProblem extends StatelessWidget {
  const ToolProblem(this.message, {super.key, this.onRetry});
  final String message;
  final VoidCallback? onRetry;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.all(12),
    child: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          message,
          style: TextStyle(color: KantoColors.of(context).danger, fontSize: 13),
        ),
        if (onRetry != null)
          TextButton(onPressed: onRetry, child: const Text('Retry')),
      ],
    ),
  );
}

/// The tools frame's top and bottom bar height. The design mock draws the
/// phone at 90 %: its plain sizes appear here at 0.9x, and its zoom-divided
/// sizes (bars, touch targets) stay whole.
const double toolBar = 52;

/// The smallest touch target.
const double toolTouch = 44;

/// The tools frame's text: Inter at the mock's tight tracking.
TextStyle toolText(
  Color color, {
  double size = 13.5,
  FontWeight weight = FontWeight.w400,
  double? height,
}) => TextStyle(
  fontFamily: 'Phone Sans',
  color: color,
  fontSize: size,
  fontWeight: weight,
  height: height,
  letterSpacing: -.005 * size,
);

/// An address as the phone shows it: no `https://`, no trailing slash.
String shownUrl(String url) {
  final short = url.startsWith('https://') ? url.substring(8) : url;
  return short.endsWith('/') ? short.substring(0, short.length - 1) : short;
}

/// The tools frame's outline icons (Lucide, as the design mock draws them).
enum ToolGlyph {
  globe(
    '<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>',
  ),
  terminal('<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>'),
  code('<path d="m16 18 6-6-6-6"/><path d="m8 6-6 6 6 6"/>'),
  desktop(
    '<rect width="20" height="14" x="2" y="3" rx="2"/><path d="M8 21h8"/><path d="M12 17v4"/>',
  ),
  users(
    '<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M22 21v-2a4 4 0 0 0-3-3.87"/><path d="M16 3.13a4 4 0 0 1 0 7.75"/>',
  ),
  chat(
    '<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>',
  ),
  back('<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>'),
  forward('<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>'),
  more(
    '<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>',
  ),
  x('<path d="M18 6 6 18"/><path d="m6 6 12 12"/>'),
  search('<path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/>'),
  reload(
    '<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>',
  ),
  copy(
    '<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>',
  ),
  paste(
    '<path d="M8 4H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V6a2 2 0 0 0-2-2h-2"/><rect x="8" y="2" width="8" height="4" rx="1"/>',
  ),
  externalLink(
    '<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M21 14v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5"/>',
  ),
  shieldAlert(
    '<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="M12 8v4"/><path d="M12 16h.01"/>',
  ),
  check('<path d="M20 6 9 17l-5-5"/>'),
  grid(
    '<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>',
  ),
  plus('<path d="M5 12h14"/><path d="M12 5v14"/>'),
  loader('<path d="M21 12a9 9 0 1 1-6.219-8.56"/>'),
  square('<rect width="18" height="18" x="3" y="3" rx="2"/>'),
  arrowUp('<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>'),
  arrowDown('<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>'),
  panelRight(
    '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/>',
  );

  const ToolGlyph(this.body);
  final String body;
}

class ToolIcon extends StatelessWidget {
  const ToolIcon(
    this.glyph, {
    super.key,
    this.size = 16.2,
    this.stroke = 1.65,
    this.color,
  });

  final ToolGlyph glyph;
  final double size;
  final double stroke;

  /// The text colour by default.
  final Color? color;

  @override
  Widget build(BuildContext context) => SvgPicture.string(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" '
    'stroke="currentColor" stroke-width="$stroke" stroke-linecap="round" '
    'stroke-linejoin="round">${glyph.body}</svg>',
    width: size,
    height: size,
    theme: SvgTheme(
      currentColor:
          color ??
          DefaultTextStyle.of(context).style.color ??
          KantoColors.of(context).textPrimary,
    ),
  );
}

/// A square press target with the tools frame's quiet press colour and no
/// splash. [label] names it for screen readers and a long press.
class ToolPress extends StatelessWidget {
  const ToolPress({
    super.key,
    required this.label,
    required this.onTap,
    required this.child,
    this.size = toolTouch,
    this.radius = 10.8,
  });

  final String label;
  final VoidCallback? onTap;
  final Widget child;
  final double size;
  final double radius;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Tooltip(
      message: label,
      excludeFromSemantics: true,
      child: Semantics(
        button: true,
        enabled: onTap != null,
        label: label,
        onTap: onTap,
        excludeSemantics: true,
        child: InkWell(
          onTap: onTap,
          borderRadius: BorderRadius.circular(radius),
          splashFactory: NoSplash.splashFactory,
          highlightColor: colors.hover,
          hoverColor: Colors.transparent,
          focusColor: colors.hover,
          child: SizedBox.square(
            dimension: size,
            child: Center(child: child),
          ),
        ),
      ),
    );
  }
}

/// The phone bar on a tool without its own top (`.phone-tool-top`): back to
/// the chat, the tool's name centred, and an equal slot on the right so the
/// name stays centred.
class ToolTitle extends StatelessWidget {
  const ToolTitle(this.title, {super.key, required this.onBack});

  final String title;
  final VoidCallback? onBack;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return ToolTop(
      child: Row(
        children: [
          ToolPress(
            label: 'Back to chat',
            radius: 12.6,
            onTap: onBack,
            child: ToolIcon(
              ToolGlyph.back,
              size: 18,
              stroke: 1.7,
              color: colors.textPrimary,
            ),
          ),
          Expanded(
            child: Semantics(
              header: true,
              child: Text(
                title,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                textAlign: TextAlign.center,
                style: toolText(
                  colors.textPrimary,
                  size: 15,
                  weight: FontWeight.w600,
                  height: 20 / 15,
                ),
              ),
            ),
          ),
          const SizedBox(width: toolTouch),
        ],
      ),
    );
  }
}

/// The tools frame's top row, below the status bar: [toolBar] tall at least,
/// on the tool's canvas, with [inset] at the sides.
class ToolTop extends StatelessWidget {
  const ToolTop({super.key, required this.child, this.inset = 10.8, this.end});

  final Widget child;
  final double inset;

  /// The right side's inset when it differs from the left's.
  final double? end;

  @override
  Widget build(BuildContext context) {
    final top = MediaQuery.paddingOf(context).top;
    return Material(
      color: toolCanvas(context),
      child: ConstrainedBox(
        constraints: BoxConstraints(minHeight: toolBar + top),
        child: Padding(
          padding: EdgeInsets.fromLTRB(inset, 5.4 + top, end ?? inset, 5.4),
          child: Align(alignment: Alignment.centerLeft, child: child),
        ),
      ),
    );
  }
}

/// One chip in [ToolKeys]: its label, and the arrow drawn instead of it.
typedef ToolKey = ({String label, ToolGlyph? glyph});

/// The keys a phone keyboard lacks, in one row of flat chips. Each chip is
/// as wide as its label plus an equal share of the row's room.
class ToolKeys extends StatelessWidget {
  const ToolKeys({super.key, required this.keys, required this.onKey});

  final List<ToolKey> keys;

  /// The pressed key's index; null while the keys are off.
  final ValueChanged<int>? onKey;

  static const _arrow = 11.7;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final style = toolText(
      colors.textPrimary,
      size: 11.7,
      weight: FontWeight.w500,
    );
    final ink = onKey == null ? colors.textMuted : colors.textPrimary;
    const gap = 5.4;
    const pad = 10.8;
    return Container(
      color: toolCanvas(context),
      padding: const EdgeInsets.symmetric(horizontal: 7.2, vertical: 5.4),
      child: LayoutBuilder(
        builder: (context, constraints) {
          final scaler = MediaQuery.textScalerOf(context);
          final widths = [
            for (final key in keys)
              if (key.glyph != null)
                _arrow + pad * 2
              else
                () {
                  final painter = TextPainter(
                    text: TextSpan(text: key.label, style: style),
                    textScaler: scaler,
                    textDirection: TextDirection.ltr,
                  )..layout();
                  final width = painter.width + pad * 2;
                  painter.dispose();
                  return width;
                }(),
          ];
          final room =
              constraints.maxWidth -
              widths.fold<double>(0, (sum, width) => sum + width) -
              gap * (keys.length - 1);
          final share = room > 0 ? room / keys.length : 0.0;
          return SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            child: Row(
              children: [
                for (final (index, key) in keys.indexed) ...[
                  if (index > 0) const SizedBox(width: gap),
                  Material(
                    color: colors.raised,
                    borderRadius: BorderRadius.circular(9),
                    child: InkWell(
                      onTap: onKey == null
                          ? null
                          : () => onKey!(index),
                      borderRadius: BorderRadius.circular(9),
                      splashFactory: NoSplash.splashFactory,
                      highlightColor: colors.selected,
                      child: SizedBox(
                        width: math.max(toolTouch, widths[index] + share),
                        height: toolTouch,
                        child: Center(
                          child: key.glyph == null
                              ? Text(key.label, style: style.copyWith(color: ink))
                              : Semantics(
                                  label: key.label,
                                  child: ToolIcon(
                                    key.glyph!,
                                    size: _arrow,
                                    stroke: 1.8,
                                    color: ink,
                                  ),
                                ),
                        ),
                      ),
                    ),
                  ),
                ],
              ],
            ),
          );
        },
      ),
    );
  }
}

/// The dot before "… is using it": it fades in and out, and holds still
/// with reduced motion.
class ToolBusyDot extends StatefulWidget {
  const ToolBusyDot({super.key, required this.color});

  final Color color;

  @override
  State<ToolBusyDot> createState() => _ToolBusyDotState();
}

class _ToolBusyDotState extends State<ToolBusyDot>
    with SingleTickerProviderStateMixin {
  late final _pulse = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 800),
  );

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (phoneReducedMotion(context)) {
      _pulse.stop();
      _pulse.value = 0;
    } else if (!_pulse.isAnimating) {
      unawaited(_pulse.repeat(reverse: true));
    }
  }

  @override
  void dispose() {
    _pulse.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => FadeTransition(
    opacity: Tween<double>(begin: 1, end: .35).animate(_pulse),
    child: Container(
      width: 6,
      height: 6,
      decoration: BoxDecoration(color: widget.color, shape: BoxShape.circle),
    ),
  );
}
