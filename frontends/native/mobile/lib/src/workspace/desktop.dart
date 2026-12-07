import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../loading_spinner.dart';
import '../phone_banner.dart';
import '../rust/api.dart' as api;
import 'browser.dart' show decodeToolJpeg;
import 'tool_style.dart';

typedef _DesktopTarget = (KantoBridge, String, int);

/// The chat's own desktop, after the mock's DesktopView: the agent uses it
/// and you watch; take control and the agent waits until you give it back.
///
/// The phone can't play the live stream, so it asks for one picture at a
/// time while the desktop runs and is on screen.
class PhoneDesktop extends StatefulWidget {
  const PhoneDesktop({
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
  State<PhoneDesktop> createState() => PhoneDesktopState();
}

class PhoneDesktopState extends State<PhoneDesktop> {
  /// How long a picture stays before the next is asked for.
  static const frameGap = Duration(milliseconds: 500);

  /// Up to 256 bytes go in one Type: 64 characters of at most four bytes.
  static const _typeChunk = 64;

  final _text = TextEditingController();
  api.PhoneDesktopView? _view;
  ui.Image? _picture;
  bool _busy = false;
  bool _failed = false;
  Timer? _next;

  /// Bumped when the chat changes or the desktop leaves the screen, so a
  /// late reply is dropped.
  int _read = 0;

  _DesktopTarget get _target =>
      (widget.bridge, widget.machineId, widget.chatId);
  String? get _session => _view?.sessionId;
  bool get _running => _view?.state == 'running' && _session != null;
  String? get _lease => _view?.humanHolding == true ? _view?.lease : null;

  @override
  void initState() {
    super.initState();
    if (widget.visible) unawaited(_load());
  }

  @override
  void didUpdateWidget(PhoneDesktop oldWidget) {
    super.didUpdateWidget(oldWidget);
    final oldTarget = (oldWidget.bridge, oldWidget.machineId, oldWidget.chatId);
    if (oldTarget != _target) {
      _giveBackQuietly(oldTarget);
      _forget();
      if (widget.visible) unawaited(_load());
    } else if (!widget.visible && oldWidget.visible) {
      _next?.cancel();
      _read++;
      _giveBackQuietly(_target);
    } else if (widget.visible && !oldWidget.visible) {
      unawaited(_load());
    }
  }

  @override
  void dispose() {
    _next?.cancel();
    _giveBackQuietly(_target);
    _picture?.dispose();
    _text.dispose();
    super.dispose();
  }

  void _forget() {
    _next?.cancel();
    _read++;
    _view = null;
    _picture?.dispose();
    _picture = null;
    _busy = false;
    _failed = false;
    _text.clear();
  }

  /// Leaving the desktop gives it back, as leaving the browser does.
  void _giveBackQuietly(_DesktopTarget target) {
    final session = _session;
    final lease = _lease;
    if (session == null || lease == null) return;
    unawaited(
      target.$1
          .phoneDesktop(
            target.$2,
            target.$3,
            api.PhoneDesktopAction.release(sessionId: session, lease: lease),
          )
          .then<void>((_) {}, onError: (Object _) {}),
    );
  }

  Future<api.PhoneDesktopView> _call(api.PhoneDesktopAction action) =>
      widget.bridge.phoneDesktop(widget.machineId, widget.chatId, action);

  Future<void> _load() async {
    final read = ++_read;
    try {
      final view = await _call(const api.PhoneDesktopAction.view());
      if (mounted && read == _read) _show(view);
    } catch (_) {
      if (!mounted || read != _read) return;
      setState(() => _failed = true);
      // Quiet: one line, and another try a little later.
      _next?.cancel();
      _next = Timer(const Duration(seconds: 4), _load);
    }
  }

  void _show(api.PhoneDesktopView view) {
    if (view.sessionId != _session) {
      _picture?.dispose();
      _picture = null;
    }
    setState(() {
      _view = view;
      _failed = false;
    });
    _schedule();
  }

  void _schedule() {
    _next?.cancel();
    if (!widget.visible) return;
    final state = _view?.state;
    if (_running) {
      _next = Timer(frameGap, _frame);
    } else if (state == 'starting' || state == 'stopping') {
      _next = Timer(const Duration(seconds: 1), _load);
    }
  }

  Future<void> _frame() async {
    final session = _session;
    if (!mounted || !widget.visible || session == null) return;
    final read = _read;
    try {
      final reply = await _call(
        api.PhoneDesktopAction.frame(sessionId: session),
      );
      final data = reply.jpeg;
      final picture = data == null ? null : await decodeToolJpeg(data);
      if (!mounted || read != _read) {
        picture?.dispose();
        return;
      }
      if (picture != null && reply.sessionId == session) {
        _picture?.dispose();
        _picture = picture;
      } else {
        picture?.dispose();
      }
      _show(reply);
    } catch (_) {
      // A missed picture keeps the last one; the next try reads the state.
      if (mounted && read == _read) {
        _next = Timer(const Duration(seconds: 2), _load);
      }
    }
  }

  /// Runs one control call; a refusal leaves one line.
  Future<void> _run(
    api.PhoneDesktopAction action,
    String failure, {
    String? done,
  }) async {
    if (_busy) return;
    final read = _read;
    setState(() => _busy = true);
    try {
      final view = await _call(action);
      if (!mounted || read != _read) return;
      _show(view);
      if (done != null) showPhoneBanner(context, done);
    } catch (_) {
      if (mounted && read == _read) {
        showPhoneBanner(context, failure);
      }
    } finally {
      if (mounted && read == _read) setState(() => _busy = false);
    }
  }

  Future<void> _start() =>
      _run(const api.PhoneDesktopAction.start(), "Couldn't start the desktop.");

  Future<void> _take() async {
    final session = _session;
    if (session == null) return;
    await _run(
      api.PhoneDesktopAction.take(sessionId: session),
      "Couldn't take control.",
    );
  }

  Future<void> _giveBack() async {
    final session = _session;
    final lease = _lease;
    if (session == null || lease == null) return;
    await _run(
      api.PhoneDesktopAction.release(sessionId: session, lease: lease),
      "Couldn't give the desktop back.",
      done: 'Gave the desktop back to the agent.',
    );
  }

  Future<void> _click(Offset at, Size shown) async {
    final session = _session;
    final lease = _lease;
    final picture = _picture;
    if (session == null || lease == null || picture == null) return;
    int scaled(double value, double size, int pixels) =>
        (value / size * pixels).floor().clamp(0, pixels - 1);
    await _run(
      api.PhoneDesktopAction.click(
        sessionId: session,
        lease: lease,
        x: scaled(at.dx, shown.width, picture.width),
        y: scaled(at.dy, shown.height, picture.height),
      ),
      "Couldn't send that to the desktop.",
    );
  }

  Future<void> _press(api.PhoneDesktopKey key) async {
    final session = _session;
    final lease = _lease;
    if (session == null || lease == null) return;
    await _run(
      api.PhoneDesktopAction.press(sessionId: session, lease: lease, key: key),
      "Couldn't send that to the desktop.",
    );
  }

  /// Types the field's text, one line at a time with Enter between lines.
  Future<void> _type() async {
    final session = _session;
    final lease = _lease;
    final text = _text.text;
    if (session == null || lease == null || text.isEmpty || _busy) return;
    final read = _read;
    setState(() => _busy = true);
    try {
      final lines = text.split('\n');
      for (final (index, line) in lines.indexed) {
        final clean = line.replaceAll(RegExp(r'[\u0000-\u001f\u007f]'), '');
        final runes = clean.runes.toList();
        for (var at = 0; at < runes.length; at += _typeChunk) {
          final end = (at + _typeChunk).clamp(0, runes.length);
          await _call(
            api.PhoneDesktopAction.type(
              sessionId: session,
              lease: lease,
              text: String.fromCharCodes(runes.sublist(at, end)),
            ),
          );
          if (!mounted || read != _read) return;
        }
        if (index < lines.length - 1) {
          await _call(
            api.PhoneDesktopAction.press(
              sessionId: session,
              lease: lease,
              key: api.PhoneDesktopKey.enter,
            ),
          );
          if (!mounted || read != _read) return;
        }
      }
      _text.clear();
    } catch (_) {
      if (mounted && read == _read) {
        showPhoneBanner(context, "Couldn't send that to the desktop.");
      }
    } finally {
      if (mounted && read == _read) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final view = _view;
    if (view == null || !_running) {
      return _Empty(
        view: view,
        failed: _failed,
        busy: _busy,
        onStart: _start,
      );
    }
    final holding = _lease != null;
    final picture = _picture;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Container(
          constraints: const BoxConstraints(minHeight: 44),
          padding: const EdgeInsets.fromLTRB(14.4, 6, 10.8, 6),
          decoration: BoxDecoration(
            border: Border(bottom: BorderSide(color: colors.border)),
          ),
          child: Row(
            children: [
              if (!holding && view.agentBusy) ...[
                ToolBusyDot(color: colors.link),
                const SizedBox(width: 6),
              ],
              Expanded(
                child: Semantics(
                  liveRegion: true,
                  child: Text(
                    holding
                        ? 'You have control'
                        : view.humanHolding
                        ? 'Someone else has control'
                        : view.agentBusy
                        ? 'An agent is using it'
                        : '',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: toolText(colors.textSecondary, size: 12),
                  ),
                ),
              ),
              const SizedBox(width: 10),
              if (holding)
                OutlinedButton(
                  onPressed: _busy ? null : _giveBack,
                  style: OutlinedButton.styleFrom(
                    minimumSize: const Size(0, 44),
                  ),
                  child: const Text('Give back'),
                )
              else
                FilledButton(
                  onPressed: _busy || view.humanHolding ? null : _take,
                  style: FilledButton.styleFrom(minimumSize: const Size(0, 44)),
                  child: const Text('Take control'),
                ),
            ],
          ),
        ),
        Expanded(
          child: ColoredBox(
            color: colors.workspaceCanvas,
            child: picture == null
                ? const SizedBox.expand()
                : LayoutBuilder(
                    builder: (context, constraints) {
                      final size = applyBoxFit(
                        BoxFit.contain,
                        Size(
                          picture.width.toDouble(),
                          picture.height.toDouble(),
                        ),
                        constraints.biggest,
                      ).destination;
                      return Align(
                        alignment: Alignment.topCenter,
                        child: SizedBox.fromSize(
                          size: size,
                          child: Semantics(
                            image: true,
                            label: 'Desktop',
                            child: GestureDetector(
                              onTapUp: holding && !_busy
                                  ? (tap) => _click(tap.localPosition, size)
                                  : null,
                              child: RawImage(
                                image: picture,
                                fit: BoxFit.contain,
                              ),
                            ),
                          ),
                        ),
                      );
                    },
                  ),
          ),
        ),
        if (holding) ...[
          ToolKeys(
            keys: [for (final key in _keys) (label: key.$1, glyph: key.$3)],
            onKey: _busy ? null : (index) => _press(_keys[index].$2),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(10.8, 0, 10.8, 7.2),
            child: TextField(
              controller: _text,
              enabled: !_busy,
              minLines: 1,
              maxLines: 3,
              textInputAction: TextInputAction.send,
              onSubmitted: (_) => _type(),
              style: toolText(colors.textPrimary),
              decoration: InputDecoration(
                hintText: 'Type on the desktop',
                suffixIcon: IconButton(
                  tooltip: 'Send',
                  onPressed: _busy ? null : _type,
                  icon: ToolIcon(
                    ToolGlyph.arrowUp,
                    color: colors.textSecondary,
                  ),
                ),
              ),
            ),
          ),
        ],
      ],
    );
  }
}

/// Label, key, and the arrow drawn instead of the label.
const _keys = [
  ('Esc', api.PhoneDesktopKey.escape, null),
  ('Tab', api.PhoneDesktopKey.tab, null),
  ('Enter', api.PhoneDesktopKey.enter, null),
  ('Backspace', api.PhoneDesktopKey.backspace, null),
  ('Left', api.PhoneDesktopKey.left, ToolGlyph.back),
  ('Up', api.PhoneDesktopKey.up, ToolGlyph.arrowUp),
  ('Down', api.PhoneDesktopKey.down, ToolGlyph.arrowDown),
  ('Right', api.PhoneDesktopKey.right, ToolGlyph.forward),
];

/// A desktop that isn't running: why, and Start desktop when it can start.
class _Empty extends StatelessWidget {
  const _Empty({
    required this.view,
    required this.failed,
    required this.busy,
    required this.onStart,
  });

  final api.PhoneDesktopView? view;
  final bool failed;
  final bool busy;
  final VoidCallback onStart;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final state = view?.state;
    final waiting = state == 'starting' || state == 'stopping';
    final line = failed
        ? "Couldn't open the desktop."
        : switch (state) {
            'starting' => 'Starting…',
            'stopping' => 'Stopping…',
            'failed' => view?.warning ?? "Couldn't start the desktop.",
            'unavailable' =>
              view?.warning ?? "This machine can't run a desktop.",
            _ => view?.warning,
          };
    return Align(
      alignment: Alignment.topLeft,
      child: Padding(
        padding: const EdgeInsets.all(14.4),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (view == null && !failed)
              const LoadingSpinner('Loading', inline: true)
            else ...[
              if (line != null)
                Padding(
                  padding: const EdgeInsets.only(bottom: 10),
                  child: Text(
                    line,
                    style: toolText(colors.textSecondary, size: 13),
                  ),
                ),
              if (!failed && !waiting && state != 'unavailable')
                FilledButton(
                  onPressed: busy ? null : onStart,
                  child: Text(busy ? 'Starting…' : 'Start desktop'),
                ),
            ],
          ],
        ),
      ),
    );
  }
}
