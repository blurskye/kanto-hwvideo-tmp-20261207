import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';

Color phoneSettingsBackground(BuildContext context) =>
    KantoColors.of(context).canvas;

const phoneSettingsEase = Cubic(.22, 1, .36, 1);

/// Matches the web's phone detail translateX timeline.
class PhoneSettingsRoute<T> extends PageRouteBuilder<T> {
  PhoneSettingsRoute({
    required WidgetBuilder builder,
    required bool reducedMotion,
  }) : super(
         transitionDuration: Duration(milliseconds: reducedMotion ? 0 : 150),
         reverseTransitionDuration: Duration(
           milliseconds: reducedMotion ? 0 : 150,
         ),
         pageBuilder: (context, animation, secondaryAnimation) =>
             builder(context),
         transitionsBuilder: (context, animation, secondaryAnimation, child) =>
             SlideTransition(
               position: Tween(begin: const Offset(1, 0), end: Offset.zero)
                   .animate(
                     CurvedAnimation(
                       parent: animation,
                       curve: phoneSettingsEase,
                     ),
                   ),
               child: SlideTransition(
                 position: Tween(begin: Offset.zero, end: const Offset(-.24, 0))
                     .animate(
                       CurvedAnimation(
                         parent: secondaryAnimation,
                         curve: phoneSettingsEase,
                       ),
                     ),
                 child: child,
               ),
             ),
       );
}

/// The phone settings header, shared by the index and detail pages: back, the
/// centred title and, on a page that is one machine's, that machine under the
/// title ([subtitle], the machine picker).
class PhoneSettingsHeader extends StatelessWidget
    implements PreferredSizeWidget {
  const PhoneSettingsHeader({
    super.key,
    this.title,
    this.subtitle,
    this.search,
    this.backTooltip = 'Back',
    this.backgroundColor,
    this.showBorder = true,
    this.referenceStyle = false,
    this.leading,
    this.actions,
  });

  final String? title;

  /// A line under the title, such as the machine picker.
  final Widget? subtitle;
  final Widget? search;

  /// Takes the back button's place, such as a new item's Cancel.
  final Widget? leading;

  /// The bar's end, such as Saved and the ••• menu.
  final List<Widget>? actions;
  final String backTooltip;
  final Color? backgroundColor;
  final bool showBorder;
  final bool referenceStyle;

  // The mock's bar: 4 + a 44 touch row + 4, then its hairline.
  @override
  Size get preferredSize => const Size.fromHeight(53);

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final heading = Text(
      title ?? '',
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: const TextStyle(
        fontSize: 13.5,
        fontWeight: FontWeight.w600,
        letterSpacing: 0,
        height: 1.3,
      ),
    );
    return AppBar(
      backgroundColor: backgroundColor ?? phoneSettingsBackground(context),
      foregroundColor: colors.textPrimary,
      surfaceTintColor: Colors.transparent,
      elevation: 0,
      scrolledUnderElevation: 0,
      toolbarHeight: 52,
      leadingWidth: leading != null ? 90 : 53,
      leading: Padding(
        padding: const EdgeInsets.only(left: 9),
        child:
            leading ??
            IconButton(
              tooltip: backTooltip,
              padding: EdgeInsets.zero,
              constraints: const BoxConstraints.tightFor(width: 44, height: 44),
              style: IconButton.styleFrom(
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(12.6),
                ),
              ),
              icon: const MockIcon('back', size: 18),
              onPressed: () => Navigator.of(context).maybePop(),
            ),
      ),
      titleSpacing: 0,
      // The mock's phone bar centres its title between the side buttons.
      centerTitle: search == null,
      actions: actions != null
          ? [...actions!, const SizedBox(width: 9)]
          : search == null
          ? null
          : const [SizedBox(width: 11)],
      title:
          search ??
          (subtitle == null
              ? heading
              : Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [heading, subtitle!],
                )),
      bottom: showBorder
          ? PreferredSize(
              preferredSize: Size.zero,
              child: Divider(height: 1, thickness: 1, color: colors.border),
            )
          : null,
      shape: showBorder ? null : const Border(),
    );
  }
}

/// A bordered group of full-width settings rows. Rows are split by hairlines
/// on the rows' text column (after the icon when the rows have icons).
class PhoneSettingsCard extends StatelessWidget {
  const PhoneSettingsCard({
    super.key,
    required this.children,
    this.dividerIndent = 10.8,
    this.dividerEndIndent = 10.8,
    this.iconRows = false,
  });

  final List<Widget> children;
  final double dividerIndent;
  final double dividerEndIndent;
  final bool iconRows;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Container(
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: colors.panel,
        border: Border.all(color: colors.border),
        borderRadius: BorderRadius.circular(12.6),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (var index = 0; index < children.length; index++) ...[
            if (index > 0)
              Divider(
                height: 1,
                thickness: 1,
                indent: iconRows ? 46.8 : dividerIndent,
                endIndent: dividerEndIndent,
                color: colors.border,
              ),
            children[index],
          ],
        ],
      ),
    );
  }
}

/// The raised segmented choices used in phone settings. [expand] fills the
/// row, the way the mock's phone segments sit under their row's label.
class PhoneSettingsChoices<T> extends StatelessWidget {
  const PhoneSettingsChoices({
    super.key,
    required this.value,
    required this.options,
    required this.onChanged,
    this.fontSize = 12,
    this.referenceStyle = false,
    this.segmentSpacing = 1.8,
    this.groupPadding = 1.8,
    this.letterSpacing,
    this.expand = false,
  });

  final T value;
  final List<(T, String)> options;
  final ValueChanged<T>? onChanged;
  final double fontSize;
  final bool referenceStyle;
  final double segmentSpacing;
  final double groupPadding;
  final double? letterSpacing;
  final bool expand;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    Widget segment(T option, String label) => Semantics(
      selected: value == option,
      button: true,
      child: TextButton(
        style: TextButton.styleFrom(
          foregroundColor: value == option ? colors.textPrimary : colors.textMuted,
          backgroundColor: value == option ? colors.selected : Colors.transparent,
          minimumSize: const Size(44, 44),
          padding: const EdgeInsets.symmetric(horizontal: 9),
          tapTargetSize: MaterialTapTargetSize.shrinkWrap,
          visualDensity: VisualDensity.standard,
          animationDuration: phoneMotionDuration(context, 150),
          textStyle: Theme.of(context).textTheme.labelLarge?.copyWith(
            fontSize: fontSize,
            fontWeight: FontWeight.w400,
            letterSpacing: letterSpacing ?? 0,
          ),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(5.4),
          ),
        ),
        onPressed: onChanged == null ? null : () => onChanged!(option),
        child: Text(label, maxLines: 1, softWrap: false),
      ),
    );
    final group = Container(
      padding: EdgeInsets.all(groupPadding),
      decoration: BoxDecoration(
        color: colors.raised,
        borderRadius: BorderRadius.circular(7.2),
      ),
      child: Row(
        mainAxisSize: expand ? MainAxisSize.max : MainAxisSize.min,
        spacing: segmentSpacing,
        children: [
          for (final (option, label) in options)
            expand ? Expanded(child: segment(option, label)) : segment(option, label),
        ],
      ),
    );
    if (expand) return group;
    return Align(
      alignment: Alignment.centerLeft,
      child: SingleChildScrollView(
        scrollDirection: Axis.horizontal,
        child: group,
      ),
    );
  }
}

/// A section head (13/600 muted on the page gutter) over its card, with the
/// mock's phone spacing: 6 under the head, 22 between sections.
class PhoneSettingsSection extends StatelessWidget {
  const PhoneSettingsSection({
    super.key,
    required this.title,
    required this.child,
    this.action,
    this.count,
    this.leading,
    this.referenceStyle = false,
    this.titleSize = 11.7,
    this.bottomSpacing = 19.8,
  });

  final String title;
  final Widget child;
  final Widget? action;

  /// A small icon or face before the title, such as a group's owner.
  final Widget? leading;

  /// How many items the section holds, shown after the title.
  final int? count;
  final bool referenceStyle;
  final double titleSize;
  final double bottomSpacing;

  @override
  Widget build(BuildContext context) => Padding(
    padding: EdgeInsets.only(bottom: bottomSpacing),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ConstrainedBox(
          constraints: BoxConstraints(minHeight: action == null ? 0 : 25),
          child: Padding(
            padding: const EdgeInsets.only(bottom: 5.4),
            child: Row(
              children: [
                if (leading case final leading?) ...[
                  leading,
                  const SizedBox(width: 6),
                ],
                Expanded(
                  child: Text.rich(
                    TextSpan(
                      text: title,
                      children: [
                        if (count case final count?)
                          TextSpan(text: '  $count'),
                      ],
                    ),
                    style: TextStyle(
                      color: KantoColors.of(context).textMuted,
                      fontSize: titleSize,
                      fontWeight: FontWeight.w600,
                      height: 1.3,
                    ),
                  ),
                ),
                ?action,
              ],
            ),
          ),
        ),
        child,
      ],
    ),
  );
}
