import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'tool_style.dart';

/// A background command the chat started: its job and the command it runs.
typedef CommandJob = ({String id, String command});

/// A background command's output, drawn as the terminal it ran in: the
/// command, what it printed (a stop leaves its ^C in the output itself), then
/// the prompt again once it has ended. After the mock's ShellOutput. There is
/// no status bar; Ctrl+C on a keyboard stops it, as in a terminal. Leaving
/// the tab never stops the command.
class PhoneCommandOutput extends StatefulWidget {
  const PhoneCommandOutput({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.chatId,
    required this.job,
  });

  final KantoBridge bridge;
  final String machineId;
  final int chatId;
  final CommandJob job;

  @override
  State<PhoneCommandOutput> createState() => PhoneCommandOutputState();
}

class PhoneCommandOutputState extends State<PhoneCommandOutput> {
  /// The most output kept on screen; older lines leave from the top.
  static const kept = 200000;

  final _scroll = ScrollController();
  StreamSubscription<api.PhoneJobOutputUpdate>? _watch;
  Timer? _retry;
  String _output = '';
  int? _offset;
  bool _running = true;
  bool _gone = false;
  bool _following = true;
  bool _selected = false;
  int _failures = 0;
  bool _stopping = false;

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_scrolled);
    _read();
  }

  @override
  void didUpdateWidget(PhoneCommandOutput oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId ||
        oldWidget.chatId != widget.chatId ||
        oldWidget.job.id != widget.job.id) {
      _output = '';
      _offset = null;
      _running = true;
      _gone = false;
      _failures = 0;
      _read();
    }
  }

  @override
  void dispose() {
    _retry?.cancel();
    unawaited(_watch?.cancel());
    _scroll.dispose();
    super.dispose();
  }

  void _read() {
    _retry?.cancel();
    unawaited(_watch?.cancel());
    _watch = widget.bridge
        .phoneWatchJobOutput(
          widget.machineId,
          widget.chatId,
          widget.job.id,
          afterOffset: _offset,
        )
        .listen(
          _take,
          onError: (Object _) => _broke(),
          onDone: () {
            if (_running) _broke();
          },
        );
  }

  void _take(api.PhoneJobOutputUpdate update) {
    switch (update) {
      case api.PhoneJobOutputUpdate_Output(
        :final nextOffset,
        :final running,
        :final text,
      ):
        var output = _output + text;
        if (output.length > kept) {
          final cut = output.indexOf('\n', output.length - kept);
          output = output.substring(cut < 0 ? output.length - kept : cut + 1);
        }
        setState(() {
          _output = output;
          _offset = nextOffset;
          _running = running;
          _gone = false;
          _failures = 0;
        });
        if (_following) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (mounted && _scroll.hasClients) {
              _scroll.jumpTo(_scroll.position.maxScrollExtent);
            }
          });
        }
      case api.PhoneJobOutputUpdate_Error():
        _broke();
    }
  }

  /// A broken read tries again from where it stopped. A command never read
  /// says its output is gone until a read works.
  void _broke() {
    unawaited(_watch?.cancel());
    _watch = null;
    if (!mounted || !_running) return;
    if (_offset == null && !_gone) setState(() => _gone = true);
    final seconds = [2, 4, 8, 16][_failures.clamp(0, 3)];
    _failures++;
    _retry = Timer(Duration(seconds: seconds), _read);
  }

  void _scrolled() {
    final position = _scroll.position;
    _following = position.maxScrollExtent - position.pixels < 24;
  }

  KeyEventResult _key(FocusNode _, KeyEvent event) {
    final keys = HardwareKeyboard.instance;
    if (!_running ||
        _selected ||
        event is! KeyDownEvent ||
        event.logicalKey != LogicalKeyboardKey.keyC ||
        !keys.isControlPressed ||
        keys.isShiftPressed ||
        keys.isAltPressed) {
      return KeyEventResult.ignored;
    }
    unawaited(stop());
    return KeyEventResult.handled;
  }

  /// Stops the command, as Ctrl+C does; its ^C shows in the output.
  Future<void> stop() async {
    if (_stopping || !_running) return;
    _stopping = true;
    try {
      await widget.bridge.stopBackgroundJob(
        widget.machineId,
        widget.chatId,
        widget.job.id,
      );
    } catch (_) {
      if (mounted) showPhoneBanner(context, "Couldn't stop the command.");
    } finally {
      _stopping = false;
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final style = workspaceCodeStyle(
      context,
    ).copyWith(height: 1.45, color: colors.textPrimary);
    if (_gone) {
      return ColoredBox(
        color: toolCanvas(context),
        child: Center(
          child: Padding(
            padding: const EdgeInsets.all(24),
            child: Text(
              'The output of this command is no longer available.',
              textAlign: TextAlign.center,
              style: TextStyle(color: colors.textMuted, fontSize: 13),
            ),
          ),
        ),
      );
    }
    final prompt = TextSpan(
      text: r'$ ',
      style: TextStyle(color: colors.success, fontWeight: FontWeight.w600),
    );
    final lines = _output.endsWith('\n')
        ? _output.substring(0, _output.length - 1).split('\n')
        : _output.split('\n');
    return Semantics(
      container: true,
      label: 'Output of ${widget.job.command}',
      child: ColoredBox(
        color: toolCanvas(context),
        child: Focus(
          autofocus: true,
          onKeyEvent: _key,
          child: SelectionArea(
            onSelectionChanged: (content) => _selected =
                content != null && content.plainText.isNotEmpty,
            child: Semantics(
              container: true,
              liveRegion: _running,
              label: 'Command output',
              child: SingleChildScrollView(
                controller: _scroll,
                padding: const EdgeInsets.symmetric(
                  horizontal: 16,
                  vertical: 12,
                ),
                child: Text.rich(
                  TextSpan(
                    style: style,
                    children: [
                      prompt,
                      TextSpan(text: '${widget.job.command}\n'),
                      if (_output.isNotEmpty)
                        for (final line in lines)
                          TextSpan(
                            text: '$line\n',
                            style: switch (_tone(line)) {
                              _Tone.bad => TextStyle(color: colors.danger),
                              _Tone.good => TextStyle(color: colors.success),
                              _Tone.dim => TextStyle(color: colors.textMuted),
                              _Tone.plain => null,
                            },
                          ),
                      if (!_running) prompt,
                      WidgetSpan(
                        alignment: PlaceholderAlignment.middle,
                        child: _Cursor(live: _running, style: style),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

enum _Tone { plain, bad, good, dim }

/// The mock's line colours: failures red, passes green, a stop's ^C dim.
_Tone _tone(String line) {
  if (RegExp(r'^FAILED|\bfailed\b|Error').hasMatch(line)) return _Tone.bad;
  if (RegExp(r'\bpassed\b').hasMatch(line)) return _Tone.good;
  if (RegExp(r'^\^C$').hasMatch(line)) return _Tone.dim;
  return _Tone.plain;
}

/// A blinking block while the command runs, an empty box at the prompt
/// after. Reduced motion keeps it still.
class _Cursor extends StatefulWidget {
  const _Cursor({required this.live, required this.style});

  final bool live;
  final TextStyle style;

  @override
  State<_Cursor> createState() => _CursorState();
}

class _CursorState extends State<_Cursor> {
  Timer? _blink;
  bool _on = true;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _schedule();
  }

  @override
  void didUpdateWidget(_Cursor oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.live != widget.live) _schedule();
  }

  void _schedule() {
    _blink?.cancel();
    _blink = null;
    _on = true;
    if (!widget.live || phoneReducedMotion(context)) return;
    _blink = Timer.periodic(
      const Duration(milliseconds: 500),
      (_) => setState(() => _on = !_on),
    );
  }

  @override
  void dispose() {
    _blink?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final size = widget.style.fontSize ?? 12;
    return ExcludeSemantics(
      child: Container(
        width: size * .6,
        height: size * 1.1,
        decoration: BoxDecoration(
          color: widget.live && _on ? colors.textPrimary : Colors.transparent,
          border: widget.live ? null : Border.all(color: colors.textMuted),
        ),
      ),
    );
  }
}
