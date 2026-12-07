import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'color_tokens.dart';

/// A visible phone pane. Route scopes and ExcludeFocus own which panes can
/// participate; geometry, rather than a desktop pane order, chooses the next.
class PhoneFocusRegion extends StatefulWidget {
  const PhoneFocusRegion({
    super.key,
    required this.child,
    this.scroll,
    this.autofocus = false,
    this.reserved = const [],
  });

  final List<ShortcutActivator> reserved;
  final bool autofocus;
  final Widget child;
  final ScrollController? scroll;

  @override
  State<PhoneFocusRegion> createState() => _PhoneFocusRegionState();
}

class _PhoneFocusRegionState extends State<PhoneFocusRegion> {
  final _focus = FocusNode();
  FocusNode? _left;
  bool _keyboard = false;

  @override
  void initState() {
    super.initState();
    FocusManager.instance.addHighlightModeListener(_highlight);
    FocusManager.instance.addEarlyKeyEventHandler(_early);
  }

  void _highlight(FocusHighlightMode mode) {
    if (mounted) {
      setState(() => _keyboard = mode == FocusHighlightMode.traditional);
    }
  }

  @override
  void dispose() {
    FocusManager.instance.removeHighlightModeListener(_highlight);
    FocusManager.instance.removeEarlyKeyEventHandler(_early);
    _focus.dispose();
    super.dispose();
  }

  static _PhoneFocusRegionState? _region(FocusNode node) =>
      node.context?.findAncestorStateOfType<_PhoneFocusRegionState>();

  List<FocusNode> get _items {
    final items = _focus.traversalDescendants
        .where((node) => _region(node) == this)
        .toList();
    items.sort((a, b) {
      final row = a.rect.top.compareTo(b.rect.top);
      return row == 0 ? a.rect.left.compareTo(b.rect.left) : row;
    });
    return items;
  }

  void _enter() {
    setState(() => _keyboard = true);
    final items = _items;
    final target = widget.scroll != null
        ? _focus
        : items.contains(_left)
        ? _left!
        : items.firstOrNull ?? _focus;
    target.requestFocus();
    if (target != _focus && target.context != null) {
      Scrollable.ensureVisible(target.context!, duration: Duration.zero);
    }
  }

  bool _move(LogicalKeyboardKey key) {
    final from = _focus.rect;
    final active = FocusManager.instance.primaryFocus ?? _focus;
    final at = active.rect.center;
    final point = Offset(
      at.dx.clamp(from.left, from.right),
      at.dy.clamp(from.top, from.bottom),
    );
    final across =
        key == LogicalKeyboardKey.keyH || key == LogicalKeyboardKey.keyL;
    final viewport = Offset.zero & MediaQuery.sizeOf(context);
    final candidates = <(_PhoneFocusRegionState, double, double)>[];
    for (final node in _focus.enclosingScope!.traversalDescendants) {
      final pane = _region(node);
      if (pane == null || pane == this || pane._focus != node) continue;
      final box = node.rect;
      if (box.isEmpty || !box.overlaps(viewport)) continue;
      final gap = switch (key) {
        LogicalKeyboardKey.keyH => from.left - box.right,
        LogicalKeyboardKey.keyL => box.left - from.right,
        LogicalKeyboardKey.keyK => from.top - box.bottom,
        _ => box.top - from.bottom,
      };
      if (gap < -2) continue;
      final start = across ? box.top : box.left;
      final end = across ? box.bottom : box.right;
      final cursor = across ? point.dy : point.dx;
      final off = cursor < start
          ? start - cursor
          : cursor > end
          ? cursor - end
          : 0.0;
      candidates.add((pane, off, gap));
    }
    candidates.sort(
      (a, b) => a.$2.compareTo(b.$2) == 0
          ? a.$3.compareTo(b.$3)
          : a.$2.compareTo(b.$2),
    );
    final next = candidates.firstOrNull?.$1;
    if (next == null) return false;
    _left = active;
    next._enter();
    return true;
  }

  // Pane chords precede terminal/editor key handlers, but ordinary input stays
  // with the focused control. Only this route's active pane can use a chord.
  KeyEventResult _early(KeyEvent event) {
    if (event is KeyDownEvent &&
        event.logicalKey == LogicalKeyboardKey.tab &&
        ModalRoute.of(context)?.isCurrent != false) {
      setState(() => _keyboard = true);
    }
    return HardwareKeyboard.instance.isControlPressed
        ? _key(_focus, event)
        : KeyEventResult.ignored;
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    if (event is! KeyDownEvent && event is! KeyRepeatEvent) {
      return KeyEventResult.ignored;
    }
    if (widget.reserved.any(
      (binding) => binding.accepts(event, HardwareKeyboard.instance),
    )) {
      return KeyEventResult.ignored;
    }
    final primary = FocusManager.instance.primaryFocus;
    if (primary == null ||
        _region(primary) != this ||
        ModalRoute.of(context)?.isCurrent == false) {
      return KeyEventResult.ignored;
    }
    EditableText? editor;
    primary.context?.visitAncestorElements((element) {
      if (element.widget is EditableText) {
        editor = element.widget as EditableText;
        return false;
      }
      return true;
    });
    final value = editor?.controller.value;
    if (value != null &&
        ((!value.selection.isCollapsed && value.selection.isValid) ||
            (!value.composing.isCollapsed && value.composing.isValid))) {
      return KeyEventResult.ignored;
    }
    final keyboard = HardwareKeyboard.instance;
    if (keyboard.isAltPressed || keyboard.isMetaPressed) {
      return KeyEventResult.ignored;
    }
    final key = event.logicalKey;
    final arrow =
        key == LogicalKeyboardKey.keyH ||
        key == LogicalKeyboardKey.keyJ ||
        key == LogicalKeyboardKey.keyK ||
        key == LogicalKeyboardKey.keyL;
    if (keyboard.isControlPressed) {
      if (!arrow || keyboard.isShiftPressed) return KeyEventResult.ignored;
      return _move(key) ? KeyEventResult.handled : KeyEventResult.ignored;
    }
    if (editor != null && !editor!.readOnly) return KeyEventResult.ignored;
    if (key == LogicalKeyboardKey.tab) {
      setState(() => _keyboard = true);
      return KeyEventResult.ignored;
    }
    final scroll = widget.scroll;
    if (scroll != null && scroll.hasClients) {
      final position = scroll.position;
      final end = position.maxScrollExtent;
      final reverse = position.axisDirection == AxisDirection.up;
      final shifted = keyboard.isShiftPressed;
      final delta = switch (key) {
        LogicalKeyboardKey.keyJ when !shifted => 64.0,
        LogicalKeyboardKey.keyK when !shifted => -64.0,
        LogicalKeyboardKey.keyD when !shifted => position.viewportDimension / 2,
        LogicalKeyboardKey.keyU when !shifted =>
          -position.viewportDimension / 2,
        LogicalKeyboardKey.keyG =>
          shifted ? double.infinity : double.negativeInfinity,
        _ => null,
      };
      if (delta == null) return KeyEventResult.ignored;
      scroll.jumpTo(
        (position.pixels + (reverse ? -delta : delta)).clamp(
          position.minScrollExtent,
          end,
        ),
      );
    } else {
      if (!arrow || keyboard.isShiftPressed) return KeyEventResult.ignored;
      final items = _items;
      if (items.isEmpty) return KeyEventResult.ignored;
      final step =
          key == LogicalKeyboardKey.keyJ || key == LogicalKeyboardKey.keyL
          ? 1
          : -1;
      final index = (items.indexOf(primary) + step).clamp(0, items.length - 1);
      items[index].requestFocus();
      Scrollable.ensureVisible(items[index].context!, duration: Duration.zero);
    }
    setState(() => _keyboard = true);
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) => Focus(
    focusNode: _focus,
    autofocus: widget.autofocus,
    onKeyEvent: _key,
    onFocusChange: (_) => setState(() {}),
    child: Listener(
      onPointerDown: (_) => setState(() => _keyboard = false),
      child: DecoratedBox(
        position: DecorationPosition.foreground,
        decoration: BoxDecoration(
          border: _focus.hasFocus && _keyboard
              ? Border.all(color: KantoColors.of(context).textPrimary)
              : null,
        ),
        child: widget.child,
      ),
    ),
  );
}
