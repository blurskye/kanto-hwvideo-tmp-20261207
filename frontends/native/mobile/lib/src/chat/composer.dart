import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../color_tokens.dart';
import '../icons.dart';
import '../phone_motion.dart';
import 'attached_files.dart';

/// The phone composer (`components/desktop/composer`, phone branch): a 26px
/// pill with the message field, and under it one row with "+" on the left and
/// dictation and Send (or Stop while a run is active) on the right. The pill is
/// 104px tall with one line of text, as on the web.
class Composer extends StatefulWidget {
  const Composer({
    super.key,
    required this.text,
    required this.running,
    required this.stopping,
    required this.sending,
    required this.onChanged,
    required this.onSend,
    required this.onStop,
    required this.onOpenSheet,
    this.maxFieldHeight = 264,
    this.submissionReady = true,
    this.sendOnEnter = false,
    this.accessLabel,
    this.onAccess,
    this.attachments,
    this.onPasteFiles,
    this.pasteFiles = true,
    this.quoteChips,
    this.quoteNote,
    this.onBackspaceQuote,
    this.hasAttachments = false,
    this.dictation,
    this.question,
    this.answer,
    this.maxQuestionHeight = 460,
    this.focusNode,
  });

  static const _minimumCardHeight = 96.0;
  static const _outerPadding = EdgeInsets.fromLTRB(13, 8, 13, 7);
  static const _cardPadding = EdgeInsets.fromLTRB(16, 12, 10, 6);
  static const _toolbarHeight = 44.0;
  static const _toolbarGap = 6.0;

  /// Room for the toolbar and a short editor, including the bottom safe area.
  static double minimumHeight(BuildContext context) =>
      _minimumCardHeight +
      _outerPadding.vertical +
      MediaQuery.paddingOf(context).bottom;

  /// The field also shrinks with the space left above the toolbar.
  final double maxFieldHeight;
  final bool submissionReady;

  /// Whether the keyboard's Enter key sends the message. Otherwise it makes a new line.
  final bool sendOnEnter;
  final String? accessLabel;
  final VoidCallback? onAccess;
  final Widget? attachments;
  final Future<void> Function(Future<List<ClipboardFile>>)? onPasteFiles;
  final bool pasteFiles;
  final Widget? quoteChips;
  final Widget? quoteNote;
  final VoidCallback? onBackspaceQuote;
  final bool hasAttachments;
  final Widget? dictation;
  final Widget? question;

  /// The open question's Answer, which the field and button use while
  /// [question] shows.
  final ComposerAnswer? answer;
  final double maxQuestionHeight;

  /// Lets the chat put the cursor in the field, as an empty chat's starters do.
  final FocusNode? focusNode;

  final TextEditingController text;
  final bool running;
  final bool stopping;
  final bool sending;
  final ValueChanged<String> onChanged;
  final VoidCallback onSend;
  final VoidCallback onStop;

  /// Null until the message sheet exists; the "+" then shows as unavailable.
  final VoidCallback? onOpenSheet;

  @override
  State<Composer> createState() => _ComposerState();
}

/// What Answer does for the open question, and what the field's hint says.
/// The question card keeps it current; a null [send] greys Answer out.
class ComposerAnswer extends ChangeNotifier {
  String _hint = 'Type your own answer';
  VoidCallback? _send;

  String get hint => _hint;
  VoidCallback? get send => _send;

  void update(String hint, VoidCallback? send) {
    if (hint == _hint && send == _send) return;
    _hint = hint;
    _send = send;
    notifyListeners();
  }

  /// Forget a closed card's answer. The composer rebuilds as the card goes.
  void reset() {
    _hint = 'Type your own answer';
    _send = null;
  }
}

// Only the text field sees this slot. Drafts and clipboard actions use
// the body; real zero-width characters in it are ordinary text.
const _quoteBoundary = '\u2060';

TextEditingValue _withQuoteBoundary(TextEditingValue value) =>
    _shiftQuoteEdit(value, '$_quoteBoundary${value.text}', 1);

TextEditingValue _shiftQuoteEdit(
  TextEditingValue value,
  String text,
  int delta,
) {
  int shift(int offset) => offset < 0 ? offset : offset + delta;
  final selection = value.selection;
  final composing = value.composing;
  return value.copyWith(
    text: text,
    selection: selection.copyWith(
      baseOffset: shift(selection.baseOffset),
      extentOffset: shift(selection.extentOffset),
    ),
    composing: TextRange(
      start: shift(composing.start),
      end: shift(composing.end),
    ),
  );
}

class _QuoteEditor extends TextEditingController {
  @override
  set value(TextEditingValue next) {
    final selection = next.selection;
    if (selection.isValid && selection.start == 0) {
      next = next.copyWith(
        selection: selection.copyWith(
          baseOffset: selection.baseOffset == 0 ? 1 : selection.baseOffset,
          extentOffset: selection.extentOffset == 0 ? 1 : selection.extentOffset,
        ),
      );
      if (next == value) {
        // A selection-only IME update can move before the slot. Send the
        // corrected value back even if the controller's selection stayed put.
        notifyListeners();
        return;
      }
    }
    super.value = next;
  }
}

class _ComposerState extends State<Composer> {
  late final FocusNode _editorFocus = widget.focusNode ?? FocusNode();
  final _quoteEditor = _QuoteEditor();
  final _link = LayerLink();
  final _overlay = OverlayPortalController();
  bool _dismissed = false;
  bool _pasting = false;
  late String _draft;

  bool get _editingQuotes => widget.onBackspaceQuote != null;

  bool get _completions {
    final draft = widget.text.text.trimLeft().toLowerCase();
    return widget.question == null &&
        !_dismissed &&
        draft.startsWith('/') &&
        !RegExp(r'\s').hasMatch(draft) &&
        '/plan'.startsWith(draft);
  }

  bool get _composing =>
      widget.text.value.composing.isValid &&
      !widget.text.value.composing.isCollapsed;

  @override
  void initState() {
    super.initState();
    _draft = widget.text.text;
    _syncQuoteEditor();
    _quoteEditor.addListener(_quoteEditChanged);
    widget.text.addListener(_draftChanged);
    widget.answer?.addListener(_answerChanged);
    _overlay.show();
  }

  void _answerChanged() => setState(() {});

  @override
  void didUpdateWidget(Composer oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.text != widget.text) {
      oldWidget.text.removeListener(_draftChanged);
      widget.text.addListener(_draftChanged);
      _draft = widget.text.text;
      _dismissed = false;
    }
    if (oldWidget.answer != widget.answer) {
      oldWidget.answer?.removeListener(_answerChanged);
      widget.answer?.addListener(_answerChanged);
    }
    _syncQuoteEditor();
  }

  void _syncQuoteEditor() {
    if (_editingQuotes) {
      _quoteEditor.value = _withQuoteBoundary(widget.text.value);
    }
  }

  void _quoteEditChanged() {
    if (!_editingQuotes) return;
    final value = _quoteEditor.value;
    widget.text.value = _shiftQuoteEdit(value, value.text.substring(1), -1);
  }

  TextEditingValue _formatQuoteEdit(
    TextEditingValue oldValue,
    TextEditingValue newValue,
  ) {
    final before = oldValue.selection;
    final after = newValue.selection;
    final deletedToStart =
        after.isCollapsed &&
        after.extentOffset == 0 &&
        before.start > 0 &&
        newValue.text == oldValue.text.substring(before.end);
    if (deletedToStart &&
        before.isCollapsed &&
        before.extentOffset == 1 &&
        oldValue.composing.isCollapsed) {
      widget.onBackspaceQuote?.call();
      return oldValue;
    }
    // A keyboard can replace more than just the selected range. If its edit
    // reached across the boundary, restore the slot without dropping any text.
    if (!newValue.text.startsWith(_quoteBoundary) ||
        deletedToStart ||
        (!newValue.composing.isCollapsed && newValue.composing.start == 0)) {
      return _withQuoteBoundary(newValue);
    }
    return newValue;
  }

  void _draftChanged() {
    _syncQuoteEditor();
    setState(() {
      if (_draft != widget.text.text) _dismissed = false;
      _draft = widget.text.text;
    });
  }

  void _complete() {
    if (_composing) return;
    const text = '/plan ';
    widget.text.value = TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
    widget.onChanged(widget.text.text);
    _editorFocus.requestFocus();
  }

  void _send() {
    if (widget.question != null) {
      if (!_composing) widget.answer?.send?.call();
      return;
    }
    if (!_composing &&
        widget.submissionReady &&
        !widget.sending &&
        (widget.text.text.trim().isNotEmpty ||
            widget.hasAttachments ||
            widget.quoteChips != null)) {
      widget.onSend();
    }
  }

  bool get _filePaste =>
      widget.pasteFiles && defaultTargetPlatform == TargetPlatform.android &&
      widget.onPasteFiles != null && widget.question == null;

  Future<void> _paste(
    SelectionChangedCause cause, [
    EditableTextState? editable,
  ]) async {
    if (!_filePaste || _pasting || _composing) return;
    _pasting = true;
    final controller = widget.text;
    final value = controller.value;
    final acquisition = readClipboardFiles();
    // Capture the draft before acquisition, and keep this paste active through upload.
    final upload = widget.onPasteFiles!(
      acquisition.then((clip) {
        final error = clip?.fileError;
        if (error != null) throw PlatformException(code: error);
        return clip?.files ?? const [];
      }),
    );
    bool current() =>
        mounted && controller == widget.text && value == controller.value;
    try {
      final clip = await acquisition;
      if (!current()) return;
      if (clip == null && editable != null && editable.mounted) {
        await editable.pasteText(cause);
        return;
      }
      final text = clip == null
          ? (await Clipboard.getData(Clipboard.kTextPlain))?.text
          : clip.text;
      if (!current() || text == null) return;
      final selection = value.selection;
      final start = selection.isValid ? selection.start : value.text.length;
      final end = selection.isValid ? selection.end : start;
      controller.value = TextEditingValue(
        text: value.text.replaceRange(start, end, text),
        selection: TextSelection.collapsed(offset: start + text.length),
      );
      widget.onChanged(controller.text);
    } on PlatformException {
      // A clipboard channel error is shown by the chat. Do not coerce a URI.
    } on TimeoutException {
      // The chat reports a failed paste even if the platform never replies.
    } finally {
      try {
        await upload;
      } finally {
        _pasting = false;
      }
    }
  }

  Widget _pasteMenu(BuildContext context, EditableTextState editable) {
    final items = editable.contextMenuButtonItems
        .where((item) => item.type != ContextMenuButtonType.paste).toList();
    final pasteIndex = editable.contextMenuButtonItems.indexWhere((item) => item.type == ContextMenuButtonType.paste);
    items.insert(pasteIndex < 0 ? items.length : pasteIndex,
      ContextMenuButtonItem(
        type: ContextMenuButtonType.paste,
        onPressed: () {
          editable.hideToolbar();
          _paste(SelectionChangedCause.toolbar, editable);
        },
      ),
    );
    return AdaptiveTextSelectionToolbar.buttonItems(
      anchors: editable.contextMenuAnchors,
      buttonItems: items,
    );
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    if (widget.question != null) return KeyEventResult.ignored;
    if (_composing) return KeyEventResult.skipRemainingHandlers;
    if (event is KeyUpEvent) return KeyEventResult.ignored;
    final key = event.logicalKey;
    final keyboard = HardwareKeyboard.instance;
    if (keyboard.isAltPressed) return KeyEventResult.ignored;
    if (_filePaste && key == LogicalKeyboardKey.keyV &&
        keyboard.isControlPressed && !keyboard.isShiftPressed && !keyboard.isMetaPressed) {
      if (event is KeyDownEvent) _paste(SelectionChangedCause.keyboard);
      return KeyEventResult.handled;
    }
    if (_completions && !keyboard.isControlPressed && !keyboard.isMetaPressed) {
      if (key == LogicalKeyboardKey.arrowDown ||
          key == LogicalKeyboardKey.arrowUp) {
        return KeyEventResult.handled;
      }
      if (key == LogicalKeyboardKey.escape) {
        setState(() => _dismissed = true);
        return KeyEventResult.handled;
      }
      if (key == LogicalKeyboardKey.tab ||
          key == LogicalKeyboardKey.enter &&
              !keyboard.isShiftPressed &&
              widget.text.text.trim().toLowerCase() != '/plan') {
        if (event is KeyDownEvent) _complete();
        return KeyEventResult.handled;
      }
    }
    final sendKey = widget.sendOnEnter
        ? !keyboard.isControlPressed && !keyboard.isMetaPressed
        : keyboard.isControlPressed || keyboard.isMetaPressed;
    if (key == LogicalKeyboardKey.enter &&
        !keyboard.isShiftPressed &&
        sendKey) {
      if (event is KeyDownEvent) _send();
      return KeyEventResult.handled;
    }
    return KeyEventResult.ignored;
  }

  @override
  void dispose() {
    widget.text.removeListener(_draftChanged);
    widget.answer?.removeListener(_answerChanged);
    _quoteEditor.dispose();
    if (widget.focusNode == null) _editorFocus.dispose();
    super.dispose();
  }

  Widget _suggestion(BuildContext context, double width) {
    if (!_completions) return const SizedBox.shrink();
    final colors = KantoColors.of(context);
    return Positioned(
      width: width,
      child: CompositedTransformFollower(
        link: _link,
        showWhenUnlinked: false,
        targetAnchor: Alignment.topLeft,
        followerAnchor: Alignment.bottomLeft,
        offset: const Offset(0, -8),
        child: Semantics(
          label: 'Slash commands',
          child: Container(
            padding: const EdgeInsets.all(4),
            decoration: BoxDecoration(
              color: colors.panel,
              border: Border.all(color: colors.border),
              borderRadius: BorderRadius.circular(12),
              boxShadow: const [
                BoxShadow(
                  color: Color(0x3d000000),
                  offset: Offset(0, 16),
                  blurRadius: 38,
                ),
              ],
            ),
            child: Semantics(
              selected: true,
              button: true,
              child: Material(
                color: Colors.transparent,
                child: InkWell(
                  key: const ValueKey('slash-plan'),
                  onTap: _complete,
                  canRequestFocus: false,
                  mouseCursor: SystemMouseCursors.click,
                  borderRadius: BorderRadius.circular(8),
                  // The mock selects on pointer entry; press keeps that paint.
                  hoverColor: Colors.transparent,
                  highlightColor: Colors.transparent,
                  splashFactory: NoSplash.splashFactory,
                  child: AnimatedContainer(
                    duration: phoneMotionDuration(context, 120),
                    curve: Curves.ease,
                    constraints: const BoxConstraints(minHeight: 44),
                    padding: const EdgeInsets.symmetric(
                      horizontal: 10,
                      vertical: 8,
                    ),
                    decoration: BoxDecoration(
                      color: colors.selected,
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: Row(
                      children: [
                        Text(
                          '/plan',
                          style: TextStyle(
                            color: colors.textPrimary,
                            fontSize: 13,
                            fontWeight: FontWeight.w500,
                            height: 21 / 13,
                          ),
                        ),
                        const SizedBox(width: 8),
                        Text(
                          '<request>',
                          style: TextStyle(
                            color: colors.textMuted,
                            fontSize: 12,
                            height: 21 / 12,
                          ),
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: Text(
                            'Inspect the project and propose a plan without editing files.',
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            textAlign: TextAlign.right,
                            style: TextStyle(
                              color: colors.textMuted,
                              fontSize: 12,
                              height: 21 / 12,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _quoteDraft(Widget field) {
    final chips = widget.quoteChips;
    if (chips == null) return field;
    final inline = widget.text.text.isEmpty;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ?widget.quoteNote,
        if (inline)
          Row(
            children: [
              Flexible(flex: 4, child: chips),
              Flexible(child: field),
            ],
          )
        else ...[
          chips,
          field,
        ],
      ],
    );
  }

  Widget _resize(BuildContext context, {required Widget child}) =>
      phoneReducedMotion(context)
      ? child
      : AnimatedSize(
          duration: const Duration(milliseconds: 220),
          curve: phoneEaseOut,
          alignment: Alignment.bottomCenter,
          child: child,
        );

  @override
  Widget build(BuildContext context) => SafeArea(
    top: false,
    child: LayoutBuilder(builder: _buildCard),
  );

  Widget _buildCard(BuildContext context, BoxConstraints constraints) {
    final colors = KantoColors.of(context);
    const toolbar = Composer._toolbarHeight;
    const borderHeight = 2.0;
    const editorLine = 22.0;
    // Keep the controls and a line of text ahead of decorative spacing.
    final paddingRoom =
        constraints.maxHeight - toolbar - borderHeight - editorLine;
    final fullPadding =
        Composer._outerPadding.vertical +
        Composer._cardPadding.vertical +
        Composer._toolbarGap;
    final paddingScale = (paddingRoom / fullPadding).clamp(0.0, 1.0).toDouble();
    EdgeInsets compact(EdgeInsets padding) => padding.copyWith(
      top: padding.top * paddingScale,
      bottom: padding.bottom * paddingScale,
    );
    final outerPadding = compact(Composer._outerPadding);
    final cardPadding = compact(Composer._cardPadding);
    final toolbarRoom =
        constraints.maxHeight -
        borderHeight -
        outerPadding.vertical -
        cardPadding.vertical;
    final toolbarHeight = toolbarRoom.clamp(0.0, toolbar).toDouble();
    return Padding(
      padding: outerPadding,
      child: OverlayPortal(
        controller: _overlay,
        overlayChildBuilder: (context) => _suggestion(
          context,
          math.max(0.0, constraints.maxWidth - outerPadding.horizontal),
        ),
        child: CompositedTransformTarget(
          link: _link,
          child: Focus(
            onKeyEvent: _key,
            child: _resize(
              context,
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  // The card tucks behind the composer's top edge, inset
                  // from its sides, as the mock's ask-card does.
                  if (widget.question case final question?)
                    Flexible(
                      child: Transform.translate(
                        offset: const Offset(0, 14),
                        child: Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 21),
                          child: ConstrainedBox(
                            constraints: BoxConstraints(maxHeight: widget.maxQuestionHeight),
                            child: SingleChildScrollView(primary: false, child: question),
                          ),
                        ),
                      ),
                    ),
                  Flexible(
                    child: Container(
                constraints: const BoxConstraints(
                  minHeight: Composer._minimumCardHeight,
                ),
                padding: cardPadding,
                decoration: BoxDecoration(
                  color: colors.content,
                  border: Border.all(color: colors.border),
                  borderRadius: BorderRadius.circular(24),
                ),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Flexible(
                      child: LayoutBuilder(
                        builder: (context, draftRoom) {
                          // The editor scrolls independently once it fills
                          // its share of the body above the pinned toolbar.
                          final maxField = math.max(
                            22.0,
                            math.min(
                              widget.maxFieldHeight,
                              draftRoom.maxHeight * .7,
                            ),
                          );
                          return SingleChildScrollView(
                            primary: false,
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.stretch,
                              children: [
                                ?widget.attachments,
                                _quoteDraft(
                                  ConstrainedBox(
                                    constraints: BoxConstraints(
                                      minHeight: 22,
                                      maxHeight: maxField,
                                    ),
                                    child: TextField(
                                      key: const ValueKey('composer-field'),
                                      contextMenuBuilder: _filePaste
                                          ? _pasteMenu
                                          : (context, editable) =>
                                              AdaptiveTextSelectionToolbar.editableText(
                                                editableTextState: editable,
                                              ),
                                      controller: _editingQuotes
                                          ? _quoteEditor
                                          : widget.text,
                                      inputFormatters: _editingQuotes
                                          ? [
                                              TextInputFormatter.withFunction(
                                                _formatQuoteEdit,
                                              ),
                                            ]
                                          : null,
                                      focusNode: _editorFocus,
                                      minLines: 1,
                                      maxLines: null,
                                      keyboardType: TextInputType.multiline,
                                      textInputAction: widget.sendOnEnter
                                          ? TextInputAction.send
                                          : TextInputAction.newline,
                                      // Keep IME ownership until submission has checked it.
                                      onEditingComplete: () {},
                                      onSubmitted: widget.sendOnEnter
                                          ? (_) {
                                              if (_completions &&
                                                  widget.text.text.trim().toLowerCase() !=
                                                      '/plan') {
                                                _complete();
                                              } else {
                                                _send();
                                              }
                                            }
                                          : null,
                                      textCapitalization:
                                          TextCapitalization.sentences,
                                      onChanged: (_) =>
                                          widget.onChanged(widget.text.text),
                                      strutStyle: const StrutStyle(
                                        fontSize: 13,
                                        height: 22 / 13,
                                        forceStrutHeight: true,
                                      ),
                                      style: TextStyle(
                                        color: colors.textPrimary,
                                        fontSize: 13,
                                        height: 22 / 13,
                                      ),
                                      decoration: InputDecoration(
                                        hintText: widget.question != null
                                            ? widget.answer?.hint
                                            : widget.quoteChips == null
                                            ? (widget.running
                                                  ? 'Queue for after the run'
                                                  : 'Message')
                                            : null,
                                        hintMaxLines: 3,
                                        hintStyle: TextStyle(
                                          color: colors.textSecondary,
                                          fontSize: 13,
                                          height: 22 / 13,
                                        ),
                                        border: InputBorder.none,
                                        enabledBorder: InputBorder.none,
                                        focusedBorder: InputBorder.none,
                                        disabledBorder: InputBorder.none,
                                        filled: false,
                                        isDense: true,
                                        isCollapsed: true,
                                        contentPadding: EdgeInsets.zero,
                                      ),
                                    ),
                                  ),
                                ),
                              ],
                            ),
                          );
                        },
                      ),
                    ),
                    SizedBox(height: Composer._toolbarGap * paddingScale),
                    SizedBox(
                      height: toolbarHeight,
                      child: Row(
                        children: [
                          _CircleButton(
                            key: const ValueKey('composer-sheet-button'),
                            label: 'Message composer',
                            fill: colors.raised,
                            onPressed: widget.onOpenSheet,
                            child: const WebIcon.plus(size: 16),
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            // Until the chat's access is known there is no
                            // label, and a lone chevron would say nothing.
                            child: widget.accessLabel?.isNotEmpty != true
                                ? const SizedBox.shrink()
                                : InkWell(
                                    onTap: widget.onAccess,
                                    borderRadius: BorderRadius.circular(8),
                                    child: Padding(
                                      padding: const EdgeInsets.symmetric(
                                        horizontal: 6,
                                      ),
                                      child: SizedBox(
                                        height: 44,
                                        child: Row(
                                          children: [
                                            Flexible(
                                              child: Text(
                                                widget.accessLabel!,
                                                overflow:
                                                    TextOverflow.ellipsis,
                                                style: TextStyle(
                                                  color: colors.textSecondary,
                                                  fontSize: 11,
                                                ),
                                              ),
                                            ),
                                            const SizedBox(width: 4),
                                            Icon(
                                              Icons.expand_more,
                                              size: 12,
                                              color: colors.textSecondary,
                                            ),
                                          ],
                                        ),
                                      ),
                                    ),
                                  ),
                          ),
                          const SizedBox(width: 10),
                          if (widget.question == null) ?widget.dictation,
                          ValueListenableBuilder<TextEditingValue>(
                            valueListenable: widget.text,
                            builder: (context, value, _) {
                              if (widget.question != null) {
                                return Row(
                                  mainAxisSize: MainAxisSize.min,
                                  spacing: 8,
                                  children: [
                                    // A question waiting mid-run: Stop stays
                                    // beside Answer.
                                    if (widget.running)
                                      _CircleButton(
                                        key: const ValueKey('stop-button'),
                                        label: 'Stop generating',
                                        fill: colors.raised,
                                        iconColor: colors.textPrimary,
                                        onPressed: widget.stopping
                                            ? null
                                            : widget.onStop,
                                        child: const WebIcon.stop(size: 16),
                                      ),
                                    _AnswerButton(
                                      onPressed: _composing
                                          ? null
                                          : widget.answer?.send,
                                    ),
                                  ],
                                );
                              }
                              final hasDraft =
                                  widget.question == null &&
                                  (value.text.trim().isNotEmpty ||
                                      widget.hasAttachments ||
                                      widget.quoteChips != null);
                              final canSend =
                                  hasDraft &&
                                  widget.submissionReady &&
                                  !widget.sending &&
                                  !_composing;
                              final stop = _CircleButton(
                                key: const ValueKey('stop-button'),
                                label: 'Stop generating',
                                fill: hasDraft
                                    ? colors.raised
                                    : colors.textPrimary,
                                iconColor: hasDraft
                                    ? colors.textPrimary
                                    : colors.textInverse,
                                onPressed: widget.stopping
                                    ? null
                                    : widget.onStop,
                                child: WebIcon.stop(size: hasDraft ? 16 : 18),
                              );
                              if (widget.running && !hasDraft) return stop;
                              return Row(
                                mainAxisSize: MainAxisSize.min,
                                spacing: 8,
                                children: [
                                  if (widget.running) stop,
                                  _CircleButton(
                                    key: const ValueKey('send-button'),
                                    label: widget.running
                                        ? 'Queue for after the run'
                                        : 'Send message',
                                    fill: canSend
                                        ? colors.textPrimary
                                        : colors.raised,
                                    iconColor: canSend
                                        ? colors.textInverse
                                        : colors.textMuted,
                                    onPressed: canSend ? _send : null,
                                    child: const WebIcon.send(size: 16),
                                  ),
                                ],
                              );
                            },
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The composer's Answer while a question is open: a blue pill, grey while
/// there is nothing to send.
class _AnswerButton extends StatelessWidget {
  const _AnswerButton({required this.onPressed});

  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final enabled = onPressed != null;
    return Semantics(
      button: true,
      enabled: enabled,
      label: 'Answer the question',
      excludeSemantics: true,
      child: InkWell(
        onTap: onPressed,
        borderRadius: BorderRadius.circular(22),
        highlightColor: colors.hover,
        child: Container(
          height: 44,
          padding: const EdgeInsets.symmetric(horizontal: 16),
          alignment: Alignment.center,
          decoration: BoxDecoration(
            color: enabled ? colors.accent : colors.raised,
            borderRadius: BorderRadius.circular(22),
          ),
          child: Text(
            'Answer',
            style: TextStyle(
              color: enabled ? Colors.white : colors.textMuted,
              fontSize: 13.5,
              fontWeight: FontWeight.w500,
            ),
          ),
        ),
      ),
    );
  }
}

/// A 44px circle with a centred icon. A disabled control keeps its fill and
/// only mutes its icon, as the web's send button does.
class _CircleButton extends StatelessWidget {
  const _CircleButton({
    super.key,
    required this.label,
    required this.fill,
    required this.onPressed,
    required this.child,
    this.iconColor,
  });

  final String label;
  final Color fill;
  final VoidCallback? onPressed;
  final Widget child;
  final Color? iconColor;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final color =
        iconColor ??
        (onPressed == null ? colors.textMuted : colors.textPrimary);
    return Semantics(
      button: true,
      enabled: onPressed != null,
      label: label,
      child: InkWell(
        onTap: onPressed,
        customBorder: const CircleBorder(),
        highlightColor: colors.hover,
        child: DecoratedBox(
          decoration: BoxDecoration(color: fill, shape: BoxShape.circle),
          child: SizedBox.square(
            dimension: 44,
            child: IconTheme.merge(
              data: IconThemeData(color: color),
              child: DefaultTextStyle.merge(
                style: TextStyle(color: color),
                child: Center(child: child),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
