import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../action_feedback.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';

/// One row of a choice list.
class ChoiceItem<T> {
  const ChoiceItem({
    required this.value,
    required this.label,
    this.detail,
    this.modelDetail,
    this.provider,
    this.logoSvg,
  });

  final T value;
  final String label;
  final String? detail;
  final String? modelDetail;
  final String? provider;
  final String? logoSvg;
}

/// A sheet page that lists choices, as the web's runtime lists do: a back link,
/// an optional search field, one row per choice, and a check on the current one.
/// Picking a row runs [onPick] and returns to the sheet.
class ChoicePage<T> extends StatefulWidget {
  const ChoicePage({
    super.key,
    required this.title,
    required this.failureText,
    required this.items,
    required this.selected,
    required this.onPick,
    this.searchable = false,
    this.accessOptions = false,
    this.emptyText = 'No results found.',
    required this.onBack,
    this.backLink = true,
  });

  final String title;

  /// The one-line banner shown when saving a pick fails.
  final String failureText;
  final List<ChoiceItem<T>> items;
  final T? selected;
  final bool searchable;

  final bool accessOptions;

  /// The line shown when nothing is left to pick.
  final String emptyText;
  final Future<void> Function(T value) onPick;

  /// Returns to the sheet's main page.
  final VoidCallback onBack;

  /// The '‹ Back' link of a page inside the composer's sheet. A sheet of its
  /// own has a grabber and its title instead.
  final bool backLink;

  @override
  State<ChoicePage<T>> createState() => _ChoicePageState<T>();
}

class _ChoicePageState<T> extends State<ChoicePage<T>> {
  String _query = '';
  bool _busy = false;
  String? _provider;
  int? _keyboardIndex;

  Future<void> _pick(T value) async {
    if (_busy) return;
    setState(() => _busy = true);
    try {
      await widget.onPick(value);
    } catch (error) {
      if (!mounted) return;
      setState(() => _busy = false);
      if (ModalRoute.of(context)?.isCurrent != false) {
        showPhoneBanner(
          context,
          StaleAction.messageFor(error) ?? widget.failureText,
        );
      }
      return;
    }
    if (!mounted) return;
    if (ModalRoute.of(context)?.isCurrent != false) {
      widget.onBack();
    } else {
      setState(() => _busy = false);
    }
  }

  void _back() {
    if (!_busy) widget.onBack();
  }

  Widget _providerLogo(String provider, KantoColors colors) {
    final svg = widget.items
        .firstWhere((item) => item.provider == provider)
        .logoSvg;
    return svg == null
        ? Icon(Icons.dns_outlined, size: 18, color: colors.textSecondary)
        : SvgPicture.string(
            svg,
            width: 18,
            height: 18,
            theme: SvgTheme(currentColor: colors.textSecondary),
          );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final query = _query.trim().toLowerCase();
    final providers = widget.items
        .map((item) => item.provider)
        .nonNulls
        .toSet();
    final modelOptions = providers.isNotEmpty;
    final items = widget.items
        .where(
          (item) =>
              (_provider == null || item.provider == _provider) &&
              (query.isEmpty ||
                  '${item.label} ${item.modelDetail ?? item.detail ?? ''} '
                          '${item.provider ?? ''}'
                      .toLowerCase()
                      .contains(query)),
        )
        .toList();
    void move(int delta) => setState(() {
      if (items.isEmpty) return;
      final current = items.indexWhere((item) => item.value == widget.selected);
      final from = _keyboardIndex ?? (current >= 0 ? current : delta > 0 ? -1 : 0);
      _keyboardIndex = (from + delta) % items.length;
    });
    final list = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (!widget.backLink)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8),
            child: PhoneSheetTitle(widget.title),
          )
        else
          Align(
            alignment: Alignment.centerLeft,
            child: TextButton(
              key: const ValueKey('choice-back'),
              onPressed: _busy ? null : _back,
              style: TextButton.styleFrom(
                foregroundColor: colors.textMuted,
                padding: const EdgeInsets.symmetric(horizontal: 8),
              ),
              child: const Text(
                '‹ Back',
                style: TextStyle(fontSize: 13.6, fontWeight: FontWeight.w400),
              ),
            ),
          ),
        if (widget.searchable)
          Padding(
            padding: modelOptions
                ? const EdgeInsets.fromLTRB(4, 2, 4, 4)
                : const EdgeInsets.fromLTRB(12, 0, 12, 6),
            child: TextField(
              autofocus: true,
              onChanged: (value) {
                setState(() {
                  _query = value;
                  _keyboardIndex = null;
                });
              },
              onSubmitted: (_) {
                if (!_busy && items.isNotEmpty) {
                  final index = (_keyboardIndex ?? 0).clamp(0, items.length - 1);
                  _pick(items[index].value);
                }
              },
              style: TextStyle(
                color: colors.textPrimary,
                fontSize: modelOptions ? 16 : 14.4,
                height: modelOptions ? 1.25 : null,
              ),
              decoration: InputDecoration(
                isDense: true,
                filled: modelOptions ? false : null,
                constraints: modelOptions
                    ? const BoxConstraints(minHeight: 44)
                    : null,
                contentPadding: modelOptions
                    ? const EdgeInsets.symmetric(vertical: 12)
                    : null,
                prefixIconConstraints: modelOptions
                    ? const BoxConstraints(minWidth: 29, minHeight: 44)
                    : null,
                hintText: widget.title == 'Agent'
                    ? 'Search agents…'
                    : 'Search ${widget.title}…',
                hintStyle: TextStyle(
                  color: colors.textMuted,
                  fontSize: modelOptions ? 16 : 14.4,
                ),
                prefixIcon: Icon(
                  Icons.search_rounded,
                  size: modelOptions ? 15 : 16,
                  color: colors.textMuted,
                ),
                border: UnderlineInputBorder(
                  borderSide: BorderSide(color: colors.border),
                ),
                enabledBorder: UnderlineInputBorder(
                  borderSide: BorderSide(color: colors.border),
                ),
                focusedBorder: UnderlineInputBorder(
                  borderSide: BorderSide(
                    color: modelOptions
                        ? Theme.of(context).brightness == Brightness.dark
                              ? const Color(0xff2f80ed)
                              : colors.link
                        : colors.textMuted,
                  ),
                ),
              ),
            ),
          ),
        if (items.isEmpty)
          Padding(
            padding: const EdgeInsets.only(top: 28),
            child: Center(
              child: Text(
                query.isEmpty ? widget.emptyText : 'No results found.',
                style: TextStyle(color: colors.textMuted, fontSize: 13.6),
              ),
            ),
          ),
        for (var index = 0; index < items.length; index++)
          _ChoiceRow(
            label: items[index].label,
            detail: modelOptions
                ? items[index].modelDetail
                : items[index].detail,
            keyboardCursor: index == _keyboardIndex,
            current: items[index].value == widget.selected,
            enabled: !_busy,
            accessOptions: widget.accessOptions,
            modelOptions: modelOptions,
            onTap: () => _pick(items[index].value),
          ),
      ],
    );
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.arrowDown): () => move(1),
        const SingleActivator(LogicalKeyboardKey.arrowUp): () => move(-1),
        const SingleActivator(LogicalKeyboardKey.escape): _back,
      },
      child: providers.isEmpty
          ? list
          : IntrinsicHeight(
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Container(
                    width: 44,
                    decoration: BoxDecoration(
                      border: Border(right: BorderSide(color: colors.border)),
                    ),
                    child: Column(
                      children: [
                        for (final provider in <String?>[null, ...providers])
                          Padding(
                            padding: const EdgeInsets.symmetric(vertical: 2),
                            child: Semantics(
                              selected: _provider == provider,
                              child: IconButton(
                                tooltip: provider ?? 'All providers',
                                style: IconButton.styleFrom(
                                  backgroundColor: _provider == provider
                                      ? colors.selected
                                      : Colors.transparent,
                                  shape: RoundedRectangleBorder(
                                    borderRadius: BorderRadius.circular(8),
                                  ),
                                  minimumSize: const Size(40, 44),
                                ),
                                onPressed: () {
                                  setState(() {
                                    _provider = provider;
                                    _keyboardIndex = null;
                                  });
                                },
                                icon: provider == null
                                    ? const Icon(Icons.apps, size: 18)
                                    : _providerLogo(provider, colors),
                              ),
                            ),
                          ),
                      ],
                    ),
                  ),
                  Expanded(child: list),
                ],
              ),
            ),
    );
  }
}

class _ChoiceRow extends StatelessWidget {
  const _ChoiceRow({
    required this.label,
    required this.detail,
    required this.current,
    required this.keyboardCursor,
    required this.enabled,
    required this.accessOptions,
    required this.modelOptions,
    required this.onTap,
  });

  final String label;
  final String? detail;
  final bool current;
  final bool keyboardCursor;
  final bool enabled;
  final bool accessOptions;
  final bool modelOptions;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    if (modelOptions) {
      return TextButton(
        onPressed: enabled ? onTap : null,
        style: ButtonStyle(
          minimumSize: const WidgetStatePropertyAll(Size(0, 48)),
          padding: const WidgetStatePropertyAll(
            EdgeInsets.symmetric(horizontal: 12, vertical: 8),
          ),
          mouseCursor: WidgetStatePropertyAll(
            enabled ? SystemMouseCursors.click : SystemMouseCursors.forbidden,
          ),
          animationDuration: Duration.zero,
          splashFactory: NoSplash.splashFactory,
          overlayColor: const WidgetStatePropertyAll(Colors.transparent),
          backgroundColor: const WidgetStatePropertyAll(Colors.transparent),
          backgroundBuilder: (context, states, child) => AnimatedContainer(
            duration: phoneMotionDuration(context, 120),
            curve: const Cubic(.25, .1, .25, 1),
            decoration: BoxDecoration(
              color: states.contains(WidgetState.hovered)
                  ? colors.hover
                  : current
                  ? colors.selected
                  : Colors.transparent,
              borderRadius: BorderRadius.circular(14),
            ),
            child: child,
          ),
          side: WidgetStateProperty.resolveWith(
            (states) => keyboardCursor || states.contains(WidgetState.focused)
                ? BorderSide(
                    color: colors.textPrimary.withValues(alpha: .45),
                    width: 1.5,
                  )
                : BorderSide.none,
          ),
          shape: WidgetStatePropertyAll(
            RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
          ),
        ),
        child: Semantics(
          label: detail == null ? label : '$label, $detail',
          selected: current,
          excludeSemantics: true,
          child: Row(
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      label,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        color: colors.textPrimary,
                        fontSize: 15,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    if (detail != null)
                      Text(
                        detail!,
                        style: TextStyle(color: colors.textMuted, fontSize: 11),
                      ),
                  ],
                ),
              ),
              if (current)
                Icon(Icons.check_rounded, size: 15, color: colors.textPrimary),
            ],
          ),
        ),
      );
    }
    final content = Padding(
      padding: const EdgeInsets.fromLTRB(12, 7, 12, 7),
      child: ConstrainedBox(
        constraints: const BoxConstraints(minHeight: 34),
        child: Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    label,
                    style: TextStyle(
                      color: colors.textPrimary,
                      fontSize: accessOptions ? 13 : 15,
                      fontWeight: accessOptions
                          ? FontWeight.w400
                          : FontWeight.w600,
                    ),
                  ),
                  if (detail != null)
                    Text(
                      detail!,
                      style: TextStyle(color: colors.textMuted, fontSize: 11),
                    ),
                ],
              ),
            ),
            if (current)
              Icon(Icons.check_rounded, size: 14, color: colors.textMuted),
          ],
        ),
      ),
    );
    if (accessOptions) {
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 1),
        child: TextButton(
          onPressed: enabled ? onTap : null,
          style: ButtonStyle(
            padding: const WidgetStatePropertyAll(EdgeInsets.zero),
            mouseCursor: WidgetStatePropertyAll(
              enabled ? SystemMouseCursors.click : SystemMouseCursors.forbidden,
            ),
            animationDuration: Duration.zero,
            splashFactory: NoSplash.splashFactory,
            overlayColor: const WidgetStatePropertyAll(Colors.transparent),
            backgroundColor: const WidgetStatePropertyAll(Colors.transparent),
            backgroundBuilder: (context, states, child) => AnimatedContainer(
              duration: phoneMotionDuration(context, 120),
              curve: const Cubic(.25, .1, .25, 1),
              decoration: BoxDecoration(
                color: states.contains(WidgetState.hovered)
                    ? colors.hover
                    : current
                    ? colors.selected
                    : Colors.transparent,
                borderRadius: BorderRadius.circular(14),
              ),
              child: child,
            ),
            side: WidgetStateProperty.resolveWith(
              (states) => keyboardCursor || states.contains(WidgetState.focused)
                  ? BorderSide(color: colors.textPrimary, width: 2)
                  : BorderSide.none,
            ),
            shape: WidgetStatePropertyAll(
              RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
            ),
          ),
          child: content,
        ),
      );
    }
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 1),
      child: Material(
        color: current ? colors.selected : Colors.transparent,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(14),
          side: keyboardCursor
              ? BorderSide(color: colors.textPrimary.withValues(alpha: .45))
              : BorderSide.none,
        ),
        child: InkWell(
          borderRadius: BorderRadius.circular(14),
          onTap: enabled ? onTap : null,
          child: content,
        ),
      ),
    );
  }
}
