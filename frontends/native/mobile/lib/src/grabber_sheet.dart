import 'package:flutter/material.dart';

import 'color_tokens.dart';
import 'mock_icons.dart';
import 'phone_motion.dart';

/// The phone's bottom sheet, after the web's `components/mobile/sheet.rs`: a
/// grabber, no title bar and no Cancel row. Tap outside, Back or a drag down
/// closes it. The drawer's held-row sheets and the tools panel's sheets share
/// it; [tools] sizes it as the tools panel's (`data-variant=tools`).
Future<T?> showGrabberSheet<T>(
  BuildContext context, {
  required WidgetBuilder builder,
  bool tools = false,
}) {
  final colors = KantoColors.of(context);
  return showModalBottomSheet<T>(
    context: context,
    isScrollControlled: true,
    useSafeArea: true,
    backgroundColor: tools ? colors.panel : colors.content,
    barrierColor: tools ? const Color(0x6B000000) : const Color(0x4D000000),
    elevation: 0,
    sheetAnimationStyle: phoneReducedMotion(context)
        ? AnimationStyle.noAnimation
        : null,
    constraints: BoxConstraints(
      maxHeight: MediaQuery.sizeOf(context).height * (tools ? .88 : .9),
    ),
    shape: tools
        ? const RoundedRectangleBorder(
            borderRadius: BorderRadius.vertical(top: Radius.circular(18)),
          )
        : RoundedRectangleBorder(
            borderRadius: const BorderRadius.vertical(
              top: Radius.circular(23.4),
            ),
            side: BorderSide(color: colors.border),
          ),
    builder: builder,
  );
}

/// A sheet's scrolling body: the grabber, then [children], and an optional
/// [footer] pinned under them (the sheet's one full-width action).
class GrabberSheetBody extends StatelessWidget {
  const GrabberSheetBody({
    super.key,
    required this.children,
    this.tools = false,
    this.footer,
  });

  final List<Widget> children;
  final Widget? footer;

  /// The tools panel's spacing (see [showGrabberSheet]).
  final bool tools;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final bottom = MediaQuery.paddingOf(context).bottom;
    // `.ps-grabber`: 28 high, a 40×4 bar 8 from the top (at the phone's .9).
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SizedBox(
          height: tools ? 22.5 : 25.2,
          child: Align(
            alignment: Alignment.topCenter,
            child: Container(
              width: tools ? 32.4 : 36,
              height: tools ? 4.5 : 3.6,
              margin: const EdgeInsets.only(top: 7.2),
              decoration: BoxDecoration(
                color: colors.textMuted.withValues(alpha: tools ? .5 : 1),
                borderRadius: BorderRadius.circular(999),
              ),
            ),
          ),
        ),
        Flexible(
          child: SingleChildScrollView(
            padding: EdgeInsets.fromLTRB(
              tools ? 10.8 : 16,
              0,
              tools ? 10.8 : 16,
              footer != null ? 0 : (tools ? 12.6 : 10.8) + bottom,
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: children,
            ),
          ),
        ),
        if (footer case final footer?)
          Padding(
            padding: EdgeInsets.fromLTRB(16, 10.8, 16, 10.8 + bottom),
            child: footer,
          ),
      ],
    );
  }
}

/// `.ps-title`: the sheet's left title, 16/600.
class PhoneSheetTitle extends StatelessWidget {
  const PhoneSheetTitle(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(0, 1.8, 0, 10.8),
    child: Semantics(
      header: true,
      child: Text(
        text,
        style: TextStyle(
          color: KantoColors.of(context).textPrimary,
          fontSize: 14.4,
          fontWeight: FontWeight.w600,
          height: 1.3,
        ),
      ),
    ),
  );
}

/// `.ps-row`: a 44 high sheet row, an optional line icon, the label with an
/// optional line under it, and a check on the picked one.
class PhoneSheetRow extends StatelessWidget {
  const PhoneSheetRow({
    super.key,
    required this.label,
    this.description,
    this.icon,
    this.selected = false,
    this.end,
    this.danger = false,
    this.onTap,
  });

  final String label;
  final String? description;

  /// A MockIcon name.
  final String? icon;
  final bool selected;

  /// A muted word at the row's end.
  final String? end;
  final bool danger;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final ink = onTap == null
        ? colors.textMuted
        : danger
        ? colors.danger
        : colors.textPrimary;
    return Semantics(
      button: true,
      selected: selected,
      enabled: onTap != null,
      child: Material(
        type: MaterialType.transparency,
        child: InkWell(
          onTap: onTap,
          borderRadius: BorderRadius.circular(12.6),
          splashFactory: NoSplash.splashFactory,
          highlightColor: colors.hover,
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 44),
            child: Padding(
              padding: EdgeInsets.symmetric(
                horizontal: 10.8,
                vertical: description == null ? 5.4 : 7.2,
              ),
              child: Row(
                children: [
                  if (icon case final icon?) ...[
                    MockIcon(
                      icon,
                      size: 16.2,
                      color: danger ? colors.danger : colors.textSecondary,
                    ),
                    const SizedBox(width: 10.8),
                  ],
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(
                          label,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(color: ink, fontSize: 13.5),
                        ),
                        if (description case final description?) ...[
                          const SizedBox(height: 1.8),
                          Text(
                            description,
                            style: TextStyle(
                              color: colors.textMuted,
                              fontSize: 12,
                              height: 1.3,
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                  if (end case final end?) ...[
                    const SizedBox(width: 10.8),
                    Text(
                      end,
                      style: TextStyle(color: colors.textMuted, fontSize: 12),
                    ),
                  ],
                  if (selected) ...[
                    const SizedBox(width: 10.8),
                    SizedBox(
                      width: 18,
                      child: MockIcon(
                        'check',
                        size: 14.4,
                        color: colors.textPrimary,
                      ),
                    ),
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

/// The sheet's one full-width action (`.ps-foot` / FormActions): 48 high,
/// filled in the text colour, or a soft red for a destructive one.
class PhoneSheetAction extends StatelessWidget {
  const PhoneSheetAction({
    super.key,
    required this.label,
    required this.onPressed,
    this.danger = false,
  });

  final String label;
  final VoidCallback? onPressed;
  final bool danger;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final background = danger
        ? colors.danger.withValues(alpha: .14)
        : colors.textPrimary;
    final foreground = danger ? colors.danger : colors.canvas;
    return SizedBox(
      width: double.infinity,
      child: FilledButton(
        onPressed: onPressed,
        style: FilledButton.styleFrom(
          minimumSize: const Size.fromHeight(43.2),
          backgroundColor: background,
          foregroundColor: foreground,
          disabledBackgroundColor: colors.raised,
          disabledForegroundColor: colors.textMuted,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(12.6),
          ),
          // The phone face, also where no app theme names it.
          textStyle: const TextStyle(
            fontFamily: 'Phone Sans',
            fontSize: 13.5,
            fontWeight: FontWeight.w600,
            letterSpacing: 0,
          ),
          splashFactory: NoSplash.splashFactory,
        ),
        child: Text(label),
      ),
    );
  }
}

/// A titled sheet of choices, the picked one checked. Returns the chosen
/// value, or null when the sheet is dismissed.
Future<T?> showPhoneChoiceSheet<T>(
  BuildContext context, {
  required String title,
  required List<PhoneChoice<T>> choices,
  T? selected,
}) => showGrabberSheet<T>(
  context,
  builder: (sheetContext) => Semantics(
    scopesRoute: true,
    namesRoute: true,
    explicitChildNodes: true,
    label: title,
    child: GrabberSheetBody(
      children: [
        PhoneSheetTitle(title),
        for (final choice in choices)
          PhoneSheetRow(
            label: choice.label,
            description: choice.description,
            icon: choice.icon,
            selected: choice.value == selected,
            onTap: choice.enabled
                ? () => Navigator.of(sheetContext).pop(choice.value)
                : null,
          ),
      ],
    ),
  ),
);

/// One row of [showPhoneChoiceSheet].
class PhoneChoice<T> {
  const PhoneChoice(
    this.value,
    this.label, {
    this.description,
    this.icon,
    this.enabled = true,
  });

  final T value;
  final String label;
  final String? description;
  final String? icon;
  final bool enabled;
}
