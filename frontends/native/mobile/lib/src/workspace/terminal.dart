import 'dart:async';
import 'dart:collection';
import 'dart:convert';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'terminal_screen.dart';
import 'tool_style.dart';

class PhoneTerminal extends StatefulWidget {
  const PhoneTerminal({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.chatId,
    this.visible = true,
  });
  final KantoBridge bridge;
  final String machineId;
  final int chatId;
  final bool visible;

  @override
  State<PhoneTerminal> createState() => PhoneTerminalState();
}

typedef _TerminalTarget = (KantoBridge, String, int);
typedef _TerminalSize = (int, int);
typedef _InputBatch = (String, bool, int);

class PhoneTerminalState extends State<PhoneTerminal> {
  static const _sentinel = '\u200b';
  static const _emptyInput = TextEditingValue(
    text: _sentinel,
    selection: TextSelection.collapsed(offset: 1),
  );
  // Match MAX_INPUT_BYTES in the terminal contract.
  static const _maxInputBytes = 16 * 1024;

  final _input = TextEditingController.fromValue(_emptyInput);
  final _focus = FocusNode();
  final _pending = ListQueue<_InputBatch>();
  _InputBatch? _refusedBatch;
  int _pendingBytes = 0;
  bool _resettingInput = false;
  String? _refusedEdit;
  String? _hardwareText;
  String? _pasteDraft;
  bool _reviewingEdit = false;
  bool _writeBusy = false;
  bool _resizeRefused = false;
  _TerminalSize _size = (52, 40);
  _TerminalSize? _sentSize;
  (api.PhoneTerminalScope, String, _TerminalSize)? _startRequest;
  bool _startUncertain = false;
  (BigInt, _TerminalSize)? _pendingResize;
  api.PhoneTerminalView? _view;
  api.PhoneTerminalView? _screen;
  Timer? _poll;
  Future<void>? _work;
  /// A new Terminal tab opens its shell at once, as on the web.
  bool _opened = false;
  bool _starting = false;
  bool _closing = false;
  bool _uncertain = false;
  bool _missing = false;

  _TerminalTarget get _target => (widget.bridge, widget.machineId, widget.chatId);
  bool get _settled => _missing || _view?.cleanupConfirmed == true;
  bool get _workEnabled =>
      !_missing &&
      !_closing &&
      !_uncertain &&
      _refusedBatch == null &&
      _view?.running == true;
  bool get _inputEnabled => widget.visible && _workEnabled;
  bool get _draining => _workEnabled && _pending.isNotEmpty;

  bool get hasPendingStart => _starting || _startUncertain;

  @override
  void initState() {
    super.initState();
    _input.addListener(_committedEdit);
  }

  bool _sameSession(_TerminalTarget target, String session) =>
      target == _target && _view?.sessionId == session;

  void _accept(api.PhoneTerminalView next) {
    final previous = _view;
    final screenChanged =
        next.rows.isNotEmpty &&
        (_screen?.sessionId != next.sessionId ||
            _screen?.revision != next.revision);
    _view = next;
    if (screenChanged) _screen = next;
    final stateChanged =
        previous?.running != next.running ||
        previous?.cleanupConfirmed != next.cleanupConfirmed ||
        previous?.failed != next.failed;
    if (mounted && !_closing && (screenChanged || stateChanged)) {
      setState(() {});
    }
    if (!next.running && _pendingBytes > 0) {
      _clearPending();
      if (mounted && !_closing && widget.visible) {
        showPhoneBanner(context, "Terminal ended before sending queued input.");
      }
    }
  }

  void _markMissing() {
    _poll?.cancel();
    final hadInput = _pendingBytes > 0;
    _clearPending();
    _pendingResize = null;
    _resizeRefused = false;
    _missing = true;
    if (mounted && !_closing) {
      setState(() {});
      if (hadInput && widget.visible) {
        showPhoneBanner(context, "Terminal ended before sending queued input.");
      }
    }
  }

  Future<void> closeSession() async {
    final target = _target;
    final refresh = _uncertain || _pendingResize != null;
    setState(() => _closing = true);
    _poll?.cancel();
    try {
      await _work;
      // The closing tab still owns teardown if the route is disposed.
      if (target != _target) throw api.PhoneTerminalError.unknown;
      // Retrying Start here could open a new shell. Keep the request in
      // the tab so the user can retry it or explicitly abandon it.
      if (_startUncertain) throw api.PhoneTerminalError.unknown;
      final view = _view;
      if (view != null && !_settled) {
        await _close(
          target,
          view,
          refresh: refresh || _uncertain || _pendingResize != null,
        );
      }
      if (mounted && target == _target) {
        _clearPending();
        _view = null;
      }
    } catch (error) {
      if (mounted && target == _target) {
        setState(() {
          _closing = false;
          if (error != api.PhoneTerminalError.refused &&
              error != api.PhoneTerminalError.busy) {
            _uncertain = _view != null && !_settled;
          }
        });
        _kick();
      }
      rethrow;
    }
  }

  Future<void> _close(
    _TerminalTarget target,
    api.PhoneTerminalView view, {
    bool refresh = false,
  }) async {
    try {
      if (refresh) {
        view = await target.$1.phoneReadTerminal(
          target.$2,
          view.scope,
          view.sessionId,
          afterRevision: view.revision,
        );
        if (view.cleanupConfirmed) return;
      }
      final closed = await target.$1.phoneTerminalInput(
        target.$2,
        view.scope,
        view.sessionId,
        view.nextSequence,
        '',
        close: true,
      );
      if (!closed.cleanupConfirmed) throw api.PhoneTerminalError.unknown;
    } on api.PhoneTerminalError catch (error) {
      if (error != api.PhoneTerminalError.missing) rethrow;
    }
  }

  Future<void> _closeQuietly(
    _TerminalTarget target,
    api.PhoneTerminalView view, {
    bool refresh = false,
  }) async {
    try {
      await _close(target, view, refresh: refresh);
    } catch (_) {
      // Explicit close is the place to report failed teardown.
    }
  }

  @override
  void dispose() {
    final target = _target;
    final closing = _closing;
    _closing = true;
    _poll?.cancel();
    if (!closing) {
      unawaited(() async {
        await _work;
        final view = _view;
        if (view != null && !_settled) {
          await _closeQuietly(
            target,
            view,
            refresh: _uncertain || _pendingResize != null,
          );
        }
      }());
    }
    _input.dispose();
    _focus.dispose();
    super.dispose();
  }

  @override
  void didUpdateWidget(PhoneTerminal oldWidget) {
    super.didUpdateWidget(oldWidget);
    final oldTarget = (oldWidget.bridge, oldWidget.machineId, oldWidget.chatId);
    if (_target != oldTarget) {
      _poll?.cancel();
      final view = _view;
      final work = _work;
      if (view != null && !_settled && !_closing) {
        unawaited(() async {
          await work;
          await _closeQuietly(oldTarget, view, refresh: true);
        }());
      }
      _view = null;
      _screen = null;
      _startRequest = null;
      _startUncertain = false;
      _opened = false;
      _sentSize = null;
      _pendingResize = null;
      _resizeRefused = false;
      _starting = false;
      _closing = false;
      _uncertain = false;
      _missing = false;
      _refusedEdit = null;
      _pasteDraft = null;
      _clearPending();
      _resetInput();
    } else if (widget.visible != oldWidget.visible) {
      if (!widget.visible && !_draining) _poll?.cancel();
      _kick();
    }
  }

  void _start() {
    if (_work != null || _closing || (_view != null && !_settled)) return;
    final target = _target;
    final size = _size;
    setState(() => _starting = true);
    _runWork(() async {
      try {
        if (!mounted || target != _target || _closing) return;
        var request = _startRequest;
        if (request == null) {
          final scope = await target.$1.phoneTerminalScope(target.$2, target.$3);
          if (!mounted || target != _target || _closing) return;
          request = (
            scope,
            'phone-terminal-${DateTime.now().microsecondsSinceEpoch}',
            size,
          );
          _startRequest = request;
        }
        final (scope, operation, dimensions) = request;
        final next = await target.$1.phoneStartTerminal(
          target.$2,
          scope,
          operation,
          dimensions.$1,
          dimensions.$2,
          fullHostAccess: true,
        );
        if (!mounted || target != _target) {
          await _closeQuietly(target, next);
          return;
        }
        _sentSize = dimensions;
        _startRequest = null;
        _startUncertain = false;
        _pendingResize = null;
        _resizeRefused = false;
        _uncertain = false;
        _missing = false;
        _refusedEdit = null;
        _resetInput();
        _accept(next);
        if (_inputEnabled && _pasteDraft == null) _focus.requestFocus();
      } catch (error) {
        if (!mounted || target != _target) return;
        // A refusal on a retry does not settle an earlier lost reply.
        if (_startRequest != null &&
            error != api.PhoneTerminalError.refused &&
            error != api.PhoneTerminalError.busy) {
          _startUncertain = true;
        }
        if (!_startUncertain) _startRequest = null;
        if (!_closing) {
          showPhoneBanner(context, "Couldn't open Terminal.");
        }
      } finally {
        if (mounted && target == _target) {
          setState(() => _starting = false);
        }
      }
    });
  }

  Future<void> _forgetStart() async {
    if (_starting || _closing || !_startUncertain) return;
    final request = _startRequest;
    final forget = await showPhoneDialog<bool>(
      context: context,
      builder: (dialog) => ToolDialog(
        title: const Text('Forget this attempt?'),
        content: const Text('Terminal may still be open on the machine.'),
        actions: [
          ToolButton(
            onPressed: () => Navigator.pop(dialog, false),
            child: const Text('Cancel'),
          ),
          ToolButton(
            onPressed: () => Navigator.pop(dialog, true),
            child: const Text('Forget'),
          ),
        ],
      ),
    );
    if (forget != true ||
        !mounted ||
        _starting ||
        _closing ||
        _startRequest != request) {
      return;
    }
    setState(() {
      _startRequest = null;
      _startUncertain = false;
    });
  }

  void _runWork(Future<void> Function() run, {int Function()? readDelay}) {
    _work = Future<void>.microtask(run).whenComplete(() {
      _work = null;
      _kick(delay: readDelay?.call() ?? 500);
    });
  }

  void _kick({bool read = false, int delay = 500}) {
    if (_work != null ||
        !mounted ||
        _closing ||
        _settled ||
        _view == null ||
        (!widget.visible && !_draining)) {
      return;
    }
    if (!read &&
        (!_workEnabled ||
            _pendingResize != null ||
            _resizeRefused ||
            _writeBusy ||
            (_pending.isEmpty && _size == _sentSize))) {
      if (_poll?.isActive != true) {
        _poll = Timer(Duration(milliseconds: delay), () {
          _kick(read: true, delay: delay);
        });
      }
      return;
    }
    final target = _target;
    final view = _view!;
    final session = view.sessionId;
    _poll?.cancel();
    var nextDelay = 500;
    _runWork(() async {
      if (!_sameSession(target, session)) return;
      if (read) {
        try {
          final next = await target.$1.phoneReadTerminal(
            target.$2,
            view.scope,
            session,
            afterRevision: view.revision,
          );
          if (!_sameSession(target, session)) return;
          _accept(next);
          _writeBusy = false;
          _resizeRefused = false;
        } catch (error) {
          if (_sameSession(target, session) &&
              error == api.PhoneTerminalError.missing) {
            _markMissing();
          }
          nextDelay = math.min(delay * 2, 4000);
          return;
        }
      }
      if (!mounted ||
          !_workEnabled ||
          (!widget.visible && !_draining) ||
          !_sameSession(target, session)) {
        return;
      }
      await _resize(target, session);
      if (!mounted || !_workEnabled || !_sameSession(target, session)) return;
      if (_pendingResize != null || _resizeRefused) {
        nextDelay = math.min(delay * 2, 4000);
      } else if (_size == _sentSize && _pending.isNotEmpty) {
        await _write(target, session);
      }
    }, readDelay: () => nextDelay);
  }

  void _clearPending() {
    _pending.clear();
    _refusedBatch = null;
    _pendingBytes = 0;
    _writeBusy = false;
  }

  void _retryInput() {
    final batch = _refusedBatch;
    if (batch == null || _closing) return;
    setState(() {
      _pending.addFirst(batch);
      _refusedBatch = null;
    });
    _kick();
  }

  void _discardInput() {
    if (_closing) return;
    setState(_clearPending);
    _kick();
  }

  bool _send(String text, {bool paste = false}) {
    if (!_inputEnabled || text.isEmpty) return false;
    final length = text.length > _maxInputBytes
        ? _maxInputBytes + 1
        : utf8.encode(text).length;
    if (length > _maxInputBytes || (paste && text.contains('\x1b'))) {
      showPhoneBanner(
        context,
        paste ? "Can't paste this text." : 'Input is too long.',
      );
      return false;
    }
    if (_pendingBytes + length > _maxInputBytes) {
      showPhoneBanner(context, 'Terminal input is full.');
      return false;
    }
    _pendingBytes += length;
    if (!paste && _pending.isNotEmpty && !_pending.last.$2) {
      final (before, _, size) = _pending.removeLast();
      _pending.addLast((before + text, false, size + length));
    } else {
      _pending.addLast((text, paste, length));
    }
    _kick();
    return true;
  }

  Future<void> _write(_TerminalTarget target, String session) async {
    final batch = _pending.removeFirst();
    final (text, paste, length) = batch;
    final view = _view!;
    try {
      final next = await target.$1.phoneTerminalInput(
        target.$2,
        view.scope,
        session,
        view.nextSequence,
        text,
        paste: paste,
      );
      if (!_sameSession(target, session)) return;
      _pendingBytes -= length;
      _accept(next);
    } catch (error) {
      if (!_sameSession(target, session)) return;
      if (error == api.PhoneTerminalError.busy) {
        // Busy means no bytes were sent. Keep this batch ahead of later keys.
        _pending.addFirst(batch);
        _writeBusy = true;
      } else if (error == api.PhoneTerminalError.missing) {
        _markMissing();
      } else if (error == api.PhoneTerminalError.refused) {
        // Keep later keys behind the refused batch, especially a queued Enter.
        _refusedBatch = batch;
        if (mounted && !_closing) setState(() {});
      } else {
        final hadQueuedInput = _pending.isNotEmpty;
        _clearPending();
        // The shell may have received some bytes. Never replay them.
        _uncertain = true;
        if (mounted && !_closing) {
          setState(() {});
          showPhoneBanner(
            context,
            hadQueuedInput
                ? "Queued input wasn't sent. Close and reopen Terminal."
                : 'Close and reopen Terminal before sending more input.',
          );
        }
      }
    }
  }

  Future<void> _resize(_TerminalTarget target, String session) async {
    final view = _view!;
    final pending = _pendingResize;
    if (pending != null && view.nextSequence > pending.$1) {
      _sentSize = pending.$2;
      _pendingResize = null;
    }
    if (_pendingResize == null && _sentSize == _size) return;
    // A lost reply can only be retried with the same size and sequence.
    final (sequence, size) = _pendingResize ?? (view.nextSequence, _size);
    try {
      final next = await target.$1.phoneResizeTerminal(
        target.$2,
        view.scope,
        session,
        sequence,
        size.$1,
        size.$2,
      );
      if (!_sameSession(target, session)) return;
      _pendingResize = null;
      _sentSize = size;
      _accept(next);
    } catch (error) {
      if (!_sameSession(target, session)) return;
      if (error == api.PhoneTerminalError.missing) {
        _markMissing();
      } else if (error == api.PhoneTerminalError.refused &&
          _pendingResize == null) {
        // No resize was enqueued. Retry the current layout after a good read.
        _resizeRefused = true;
      } else {
        _pendingResize = (sequence, size);
      }
    }
  }

  void _resetInput() {
    _hardwareText = null;
    _resettingInput = true;
    _input.value = _emptyInput;
    _resettingInput = false;
  }

  void _committedEdit() {
    if (_resettingInput || _pasteDraft != null || !_inputEnabled) return;
    final keyText = _hardwareText;
    _hardwareText = null;
    final value = _input.value;
    if (value.composing.isValid && !value.composing.isCollapsed) return;
    final edit = value.text;
    if (edit == _sentinel) {
      _refusedEdit = null;
      return;
    }
    if (edit == _refusedEdit) return;
    final text = edit.replaceAll(_sentinel, '');
    if (text.contains('\n') || text.contains('\r')) {
      // Without bracketed paste, line breaks can run commands. Review first.
      setState(() => _pasteDraft = text);
      _refusedEdit = null;
      _resetInput();
      unawaited(_reviewEdit());
      return;
    }
    // An IME may commit clipboard text without a paste event, regardless of
    // length. Only a matching hardware key gives us evidence of typing.
    final isKey = text == keyText && edit.startsWith(_sentinel);
    if (text.isEmpty ? _send('\x7f') : _send(text, paste: !isKey)) {
      _refusedEdit = null;
      _resetInput();
    } else {
      _refusedEdit = edit;
    }
  }

  Future<void> _reviewEdit() async {
    final text = _pasteDraft;
    final session = _view?.sessionId;
    if (text == null || session == null || _reviewingEdit) return;
    final target = _target;
    var draft = text;
    var clearDraft = false;
    _reviewingEdit = true;
    try {
      await showPhoneDialog<void>(
        context: context,
        builder: (dialog) => ToolDialog(
          title: const Text('Paste into Terminal?'),
          content: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text('Line breaks may run commands.'),
              const SizedBox(height: 8),
              TextFormField(
                initialValue: text,
                keyboardType: TextInputType.multiline,
                maxLines: 6,
                style: workspaceCodeStyle(dialog),
                onChanged: (value) => draft = value,
              ),
            ],
          ),
          actions: [
            ToolButton(
              onPressed: () {
                clearDraft = true;
                Navigator.pop(dialog);
              },
              child: const Text('Discard'),
            ),
            ToolButton(
              onPressed: () {
                if (!mounted || !_sameSession(target, session)) return;
                // Leave the dialog so blocked input can be resolved first.
                clearDraft = _send(draft, paste: true);
                if (clearDraft || !_inputEnabled) Navigator.pop(dialog);
              },
              child: const Text('Paste'),
            ),
          ],
        ),
      );
    } finally {
      _reviewingEdit = false;
      if (mounted && _sameSession(target, session)) {
        setState(() => _pasteDraft = clearDraft ? null : draft);
        if (clearDraft) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (mounted &&
                _sameSession(target, session) &&
                _inputEnabled &&
                _pasteDraft == null) {
              _focus.requestFocus();
            }
          });
        }
      }
    }
  }

  bool get canPaste => _inputEnabled;

  Future<void> pasteClipboard() async {
    if (!_inputEnabled) return;
    final target = _target;
    final session = _view?.sessionId;
    try {
      final data = await Clipboard.getData(Clipboard.kTextPlain);
      if (!mounted ||
          session == null ||
          !_sameSession(target, session) ||
          !_inputEnabled) {
        return;
      }
      final text = data?.text;
      if (text != null && text.isNotEmpty) _send(text, paste: true);
    } catch (_) {
      if (mounted && session != null && _sameSession(target, session)) {
        showPhoneBanner(context, "Couldn't read the clipboard.");
      }
    }
  }

  bool _sendKey(
    String key, {
    bool ctrl = false,
    bool alt = false,
    bool shift = false,
    bool keypad = false,
  }) {
    if (!_inputEnabled) return false;
    final screen = _screen;
    final text = widget.bridge.phoneEncodeTerminalKey(
      key,
      ctrl: ctrl,
      alt: alt,
      shift: shift,
      keypad: keypad,
      applicationCursor: screen?.applicationCursor ?? false,
      applicationKeypad: screen?.applicationKeypad ?? false,
    );
    if (text == null) return false;
    _send(text);
    return true;
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    _hardwareText = null;
    if (!_inputEnabled ||
        (event is! KeyDownEvent && event is! KeyRepeatEvent)) {
      return KeyEventResult.ignored;
    }
    final keyboard = HardwareKeyboard.instance;
    final logical = event.logicalKey;
    final ctrl = keyboard.isControlPressed;
    final alt = keyboard.isAltPressed;
    final shift = keyboard.isShiftPressed;
    if ((logical == LogicalKeyboardKey.keyV &&
            (keyboard.isMetaPressed || (ctrl && shift && !alt))) ||
        (logical == LogicalKeyboardKey.insert && shift && !ctrl && !alt)) {
      unawaited(pasteClipboard());
      return KeyEventResult.handled;
    }
    final keypad = switch (logical) {
      LogicalKeyboardKey.numpad0 => '0',
      LogicalKeyboardKey.numpad1 => '1',
      LogicalKeyboardKey.numpad2 => '2',
      LogicalKeyboardKey.numpad3 => '3',
      LogicalKeyboardKey.numpad4 => '4',
      LogicalKeyboardKey.numpad5 => '5',
      LogicalKeyboardKey.numpad6 => '6',
      LogicalKeyboardKey.numpad7 => '7',
      LogicalKeyboardKey.numpad8 => '8',
      LogicalKeyboardKey.numpad9 => '9',
      LogicalKeyboardKey.numpadAdd => '+',
      LogicalKeyboardKey.numpadSubtract => '-',
      LogicalKeyboardKey.numpadMultiply => '*',
      LogicalKeyboardKey.numpadDivide => '/',
      LogicalKeyboardKey.numpadDecimal => '.',
      LogicalKeyboardKey.numpadEnter => 'Enter',
      _ => null,
    };
    final named = switch (logical) {
      LogicalKeyboardKey.enter => 'Enter',
      LogicalKeyboardKey.escape => 'Escape',
      LogicalKeyboardKey.tab => 'Tab',
      LogicalKeyboardKey.arrowUp => 'Up',
      LogicalKeyboardKey.arrowDown => 'Down',
      LogicalKeyboardKey.arrowRight => 'Right',
      LogicalKeyboardKey.arrowLeft => 'Left',
      LogicalKeyboardKey.backspace => 'Backspace',
      LogicalKeyboardKey.home => 'Home',
      LogicalKeyboardKey.end => 'End',
      LogicalKeyboardKey.pageUp => 'PageUp',
      LogicalKeyboardKey.pageDown => 'PageDown',
      LogicalKeyboardKey.insert => 'Insert',
      LogicalKeyboardKey.delete => 'Delete',
      _ => null,
    };
    final label = logical.keyLabel;
    final functionKey = label.length > 1 && label.startsWith('F');
    var key = keypad ?? named ?? (functionKey ? label : null);
    if (key == null) {
      if (keyboard.logicalKeysPressed.contains(LogicalKeyboardKey.altGraph)) {
        return KeyEventResult.ignored;
      }
      final character = event.character;
      final first = character == null || character.isEmpty
          ? 0
          : character.runes.first;
      final printable = first >= 0x20 && (first < 0x7f || first >= 0xa0)
          ? character
          : null;
      // AltGr can also arrive as Right Alt or Ctrl+Alt. Preserve actual
      // layout text without treating every Right Alt chord as AltGr.
      if (alt &&
          printable != null &&
          (ctrl ||
              (printable.toLowerCase() != label.toLowerCase() &&
                  (!shift || first > 0x7f)))) {
        return KeyEventResult.ignored;
      }
      if (ctrl) {
        key = label;
      } else if (alt) {
        key = printable ?? (shift ? label : label.toLowerCase());
      } else {
        // Let the IME process plain keys, including keys used to compose text.
        if (!keyboard.isMetaPressed) _hardwareText = printable;
        return KeyEventResult.ignored;
      }
      if (key.runes.length != 1) return KeyEventResult.ignored;
    }
    if (key == 'Enter' && (_pasteDraft != null || _refusedEdit != null)) {
      return KeyEventResult.handled;
    }
    return _sendKey(
          key,
          ctrl: ctrl,
          alt: alt,
          shift: shift,
          keypad: keypad != null,
        )
        ? KeyEventResult.handled
        : KeyEventResult.ignored;
  }

  void _measure(BuildContext context, double width, double height) {
    final style = workspaceCodeStyle(context);
    final scaler = MediaQuery.textScalerOf(context);
    _size = (
      (width / terminalCellWidth(style, scaler)).floor().clamp(2, 200),
      (height / workspaceCodeLineHeight(style, scaler)).floor().clamp(2, 80),
    );
    if (widget.visible && _size != _sentSize) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _kick();
      });
    }
  }

  Widget _startButton({bool restart = false}) => TextButton.icon(
    onPressed: _closing || _starting ? null : _start,
    icon: const WebIcon.phoneTerminal(size: 16),
    label: Text(
      _startUncertain
          ? 'Retry opening Terminal (full host access)'
          : restart
          ? 'Restart Terminal (full host access)'
          : 'Open Terminal (full host access)',
    ),
  );

  Widget _startActions({bool restart = false}) => Wrap(
    children: [
      _startButton(restart: restart),
      if (_startUncertain)
        TextButton(
          onPressed: _closing || _starting ? null : _forgetStart,
          child: const Text('Forget attempt'),
        ),
    ],
  );

  @override
  Widget build(BuildContext context) =>
      PopScope(canPop: !hasPendingStart, child: _body(context));

  Widget _body(BuildContext context) {
    final view = _view;
    if (view == null) {
      return LayoutBuilder(
        builder: (context, constraints) {
          _measure(
            context,
            constraints.maxWidth - 18,
            constraints.maxHeight - 70,
          );
          if (!_opened && widget.visible) {
            _opened = true;
            WidgetsBinding.instance.addPostFrameCallback((_) {
              if (mounted && widget.visible && _view == null) _start();
            });
          }
          return Align(
            alignment: Alignment.topLeft,
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: _starting
                  ? const CircularProgressIndicator(strokeWidth: 2)
                  : _startActions(),
            ),
          );
        },
      );
    }
    final running = view.running && !_missing;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Expanded(
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: _inputEnabled && _pasteDraft == null
                ? _focus.requestFocus
                : null,
            child: Stack(
              children: [
                Positioned.fill(
                  child: Padding(
                    padding: const EdgeInsets.fromLTRB(12, 10, 6, 4),
                    child: LayoutBuilder(
                      builder: (context, constraints) {
                        _measure(
                          context,
                          constraints.maxWidth,
                          constraints.maxHeight,
                        );
                        final screen = _screen;
                        return screen == null
                            ? const SizedBox.shrink()
                            : TerminalScreen(view: screen, running: running);
                      },
                    ),
                  ),
                ),
                Positioned(
                  left: 12,
                  top: 8,
                  width: 1,
                  height: 17,
                  child: Opacity(
                    opacity: 0,
                    child: Focus(
                      onKeyEvent: _key,
                      child: Actions(
                        actions: {
                          PasteTextIntent: CallbackAction<PasteTextIntent>(
                            onInvoke: (_) {
                              unawaited(pasteClipboard());
                              return null;
                            },
                          ),
                        },
                        child: TextField(
                          focusNode: _focus,
                          controller: _input,
                          enabled: _inputEnabled && _pasteDraft == null,
                          autocorrect: false,
                          enableSuggestions: false,
                          smartDashesType: SmartDashesType.disabled,
                          smartQuotesType: SmartQuotesType.disabled,
                          contextMenuBuilder: (_, _) => const SizedBox.shrink(),
                          keyboardType: TextInputType.text,
                          maxLines: null,
                          textInputAction: TextInputAction.send,
                          onSubmitted: (_) {
                            if (_pasteDraft != null) return;
                            if (_refusedEdit == null) _sendKey('Enter');
                            if (_inputEnabled) _focus.requestFocus();
                          },
                          decoration: const InputDecoration(
                            border: InputBorder.none,
                            contentPadding: EdgeInsets.zero,
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
        if (!running)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  _missing
                      ? 'Terminal is no longer available.'
                      : view.failed
                      ? 'Terminal failed.'
                      : _settled
                      ? 'Terminal stopped.'
                      : 'Terminal stopping…',
                ),
                if (_settled) _startActions(restart: true),
              ],
            ),
          )
        else if (_refusedBatch != null)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                const Text("Terminal didn't accept the input."),
                Wrap(
                  children: [
                    TextButton(
                      onPressed: _closing ? null : _retryInput,
                      child: const Text('Retry input'),
                    ),
                    TextButton(
                      onPressed: _closing ? null : _discardInput,
                      child: const Text('Discard queued input'),
                    ),
                  ],
                ),
              ],
            ),
          )
        else
          ToolKeys(
            keys: [for (final key in _keys) (label: key.$1, glyph: key.$4)],
            onKey: _inputEnabled
                ? (index) => _sendKey(_keys[index].$2, ctrl: _keys[index].$3)
                : null,
          ),
        if (_pasteDraft != null)
          TextButton(
            onPressed: _closing ? null : _reviewEdit,
            child: const Text('Review paste'),
          ),
      ],
    );
  }
}

/// Label, key, Control, and the arrow drawn instead of the label.
const _keys = [
  ('Esc', 'Escape', false, null),
  ('Tab', 'Tab', false, null),
  ('Ctrl C', 'c', true, null),
  ('Ctrl D', 'd', true, null),
  ('↑', 'Up', false, ToolGlyph.arrowUp),
  ('↓', 'Down', false, ToolGlyph.arrowDown),
];
