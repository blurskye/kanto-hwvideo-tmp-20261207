import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../color_tokens.dart';
import '../dashboard/dashboard_style.dart' show monoFamily;
import '../grabber_sheet.dart';
import '../icons.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart';
import '../settings/phone_preferences.dart';
import '../sidebar/sidebar_parts.dart' show RunningSpinner, WorkEnd, WorkMark;
import 'code_highlight.dart';

// The phone mock renders its CSS coordinates at 90%.
const _zoom = .9;

/// The mock's Script card (ScriptMessage.svelte): a head row that opens the
/// code, one row per call with how it ended, then what the script returned.
class ScriptCard extends StatefulWidget {
  const ScriptCard({
    super.key,
    required this.script,
    required this.expanded,
    required this.onToggle,
  });
  final ToolScript script;

  /// Whether the code shows. The calls and the result always do.
  final bool expanded;
  final VoidCallback onToggle;

  @override
  State<ScriptCard> createState() => _ScriptCardState();
}

class _ScriptCardState extends State<ScriptCard> {
  bool _allOutput = false;
  (String, String, Color, Color, Color, Color, bool)? _detailKey;
  ({String output, List<String> lines, List<TextSpan> source})? _detail;

  ({String output, List<String> lines, List<TextSpan> source}) _details(
    ToolScript script,
    KantoColors colors,
  ) {
    final key = (
      script.code,
      script.result ?? script.output,
      colors.textPrimary,
      colors.textSecondary,
      colors.textMuted,
      colors.warning,
      colors == KantoColors.dark,
    );
    if (_detailKey == key) return _detail!;
    var output = (script.result ?? script.output).replaceFirst(RegExp(r'\n+$'), '');
    const prettyLimit = 16 * 1024;
    // Limit nesting work as well as input size before asking for indentation.
    if (output.length <= prettyLimit &&
        RegExp(r'[\[{]').allMatches(output).take(33).length <= 32) {
      try {
        final pretty = const JsonEncoder.withIndent('  ')
            .convert(jsonDecode(output));
        if (pretty.length <= prettyLimit) output = pretty;
      } on FormatException {
        // Plain recorded output is already displayable.
      }
    }
    final tokens = highlightCode(script.code, 'script.js', colors);
    final detail = (
      output: output,
      lines: output.split('\n'),
      source: [
        for (var i = 0; i < tokens.length; i++) ...[
          for (final token in tokens[i])
            TextSpan(
              text: token.text,
              style: TextStyle(
                color: token.style?.color == colors.textPrimary
                    ? colors.textSecondary
                    : token.style?.color,
              ),
            ),
          if (i < tokens.length - 1) const TextSpan(text: '\n'),
        ],
      ],
    );
    _detailKey = key;
    _detail = detail;
    return detail;
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final script = widget.script;
    final calls = script.calls.length;
    final count = '$calls ${calls == 1 ? 'call' : 'calls'}';
    final mono = TextStyle(
      fontFamily: monoFamily,
      fontSize: 12 * _zoom,
      height: 1.5,
      color: colors.textMuted,
      fontWeight: FontWeight.w400,
    );
    final (:output, :lines, :source) = _details(script, colors);
    final divider = Divider(height: 1, thickness: 1, color: colors.border);
    return Semantics(
      container: true,
      label: 'Script, $count',
      child: Container(
        margin: const EdgeInsets.symmetric(vertical: 10 * _zoom),
        clipBehavior: Clip.antiAlias,
        decoration: BoxDecoration(
          color: colors.panel,
          border: Border.all(color: colors.border),
          borderRadius: BorderRadius.circular(11 * _zoom),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Semantics(
              expanded: widget.expanded,
              button: true,
              child: _ScriptButton(
                onTap: widget.onToggle,
                backgroundHover: true,
                child: ConstrainedBox(
                  constraints: const BoxConstraints(minHeight: 40),
                  child: Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 12 * _zoom),
                    child: Row(
                      spacing: 9 * _zoom,
                      children: [
                        MockIcon('code', size: 14 * _zoom, color: colors.textMuted),
                        Expanded(
                          child: Text(
                            'Script',
                            style: TextStyle(
                              color: colors.textPrimary,
                              fontSize: 13 * _zoom,
                            ),
                          ),
                        ),
                        Text(
                          count,
                          style: TextStyle(
                            color: colors.textMuted,
                            fontSize: 12 * _zoom,
                            fontFeatures: const [FontFeature.tabularFigures()],
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
            if (widget.expanded) ...[
              divider,
              Semantics(
                container: true,
                label: 'Script code',
                child: Stack(
                  children: [
                    Padding(
                      key: const ValueKey('script-code-block'),
                      // The right side keeps clear of the copy button, so
                      // long lines wrap before it.
                      padding: const EdgeInsets.fromLTRB(
                        12 * _zoom,
                        10 * _zoom,
                        40,
                        10 * _zoom,
                      ),
                      child: SelectableText.rich(
                        TextSpan(children: source),
                        style: mono.copyWith(
                          color: colors.textSecondary,
                          height: 1.6,
                        ),
                      ),
                    ),
                    Positioned(
                      top: 4,
                      right: 4,
                      child: _ScriptCopy(text: script.code, label: 'Copy script'),
                    ),
                  ],
                ),
              ),
            ],
            if (script.calls.isNotEmpty) ...[
              divider,
              Padding(
                key: const ValueKey('script-calls'),
                padding: const EdgeInsets.all(4 * _zoom),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (final call in script.calls)
                      _callRow(context, call, mono),
                  ],
                ),
              ),
            ],
            if (output.isNotEmpty) ...[
              divider,
              Padding(
                padding: const EdgeInsets.fromLTRB(
                  12 * _zoom,
                  8 * _zoom,
                  12 * _zoom,
                  8 * _zoom,
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text('→ ', style: mono),
                        Expanded(
                          child: SelectableText(
                            _allOutput ? output : lines.take(8).join('\n'),
                            key: const ValueKey('script-output'),
                            style: mono,
                          ),
                        ),
                      ],
                    ),
                    if (lines.length > 8)
                      Align(
                        alignment: Alignment.centerLeft,
                        child: _ScriptButton(
                          onTap: () => setState(() => _allOutput = !_allOutput),
                          muted: true,
                          child: ConstrainedBox(
                            constraints: const BoxConstraints(minHeight: 36),
                            child: Align(
                              alignment: Alignment.centerLeft,
                              widthFactor: 1,
                              child: Text(
                                _allOutput
                                    ? 'Show less'
                                    : 'Show all ${lines.length} lines',
                                style: const TextStyle(fontSize: 12 * _zoom),
                              ),
                            ),
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }

  /// One call: how it ended, the tool and its target, then how long it took.
  /// A failed call opens its error.
  Widget _callRow(BuildContext context, ScriptCall call, TextStyle mono) {
    final colors = KantoColors.of(context);
    final error = call.error;
    final opens = call.failed && error != null && error.isNotEmpty;
    final duration = call.durationMs;
    final row = ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 32),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 8 * _zoom),
        child: Row(
          spacing: 9 * _zoom,
          children: [
            SizedBox.square(
              dimension: 16 * _zoom,
              child: Center(
                child: call.pending
                    ? const RunningSpinner()
                    : WorkMark(end: call.failed ? WorkEnd.failed : WorkEnd.done),
              ),
            ),
            Text(call.name, style: mono.copyWith(color: colors.textPrimary)),
            Expanded(
              child: Text(
                call.target,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: mono,
              ),
            ),
            if (duration != null)
              Text(
                duration < BigInt.from(1000)
                    ? '$duration ms'
                    : '${(duration.toDouble() / 1000).toStringAsFixed(1)} s',
                style: TextStyle(
                  color: colors.textMuted,
                  fontSize: 12 * _zoom,
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
          ],
        ),
      ),
    );
    if (!opens) return row;
    return InkWell(
      borderRadius: BorderRadius.circular(8 * _zoom),
      highlightColor: colors.hover,
      splashFactory: NoSplash.splashFactory,
      onTap: () => showGrabberSheet<void>(
        context,
        builder: (_) => GrabberSheetBody(
          children: [
            PhoneSheetTitle(call.name),
            SelectableText(
              error,
              style: mono.copyWith(color: colors.textSecondary),
            ),
          ],
        ),
      ),
      child: row,
    );
  }
}

class _ScriptCopy extends StatefulWidget {
  const _ScriptCopy({required this.text, required this.label});
  final String text;
  final String label;
  @override
  State<_ScriptCopy> createState() => _ScriptCopyState();
}

class _ScriptCopyState extends State<_ScriptCopy> {
  bool _copied = false;
  Timer? _timer;
  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final enabled =
        PhonePreferencesScope.maybeOf(context)?.value?.clipboardCopy ?? true;
    return Tooltip(
      message: _copied ? 'Copied' : widget.label,
      child: _ScriptButton(
        panel: true,
        backgroundHover: true,
        muted: true,
        onTap: !enabled
            ? null
            : () async {
                try {
                  await Clipboard.setData(ClipboardData(text: widget.text));
                  if (!mounted) return;
                  setState(() => _copied = true);
                  _timer?.cancel();
                  _timer = Timer(const Duration(milliseconds: 1600), () {
                    if (mounted) setState(() => _copied = false);
                  });
                } on PlatformException {
                  /* No extra transcript messages. */
                }
              },
        child: SizedBox.square(
          dimension: 32,
          child: Center(
            child: _copied
                ? const WebIcon.check(size: 14 * _zoom)
                : const WebIcon.copy(size: 14 * _zoom),
          ),
        ),
      ),
    );
  }
}

class _ScriptButton extends StatefulWidget {
  const _ScriptButton({
    required this.onTap,
    required this.child,
    this.panel = false,
    this.backgroundHover = false,
    this.muted = false,
  });
  final VoidCallback? onTap;
  final Widget child;
  final bool panel;
  final bool backgroundHover;
  final bool muted;
  @override
  State<_ScriptButton> createState() => _ScriptButtonState();
}

class _ScriptButtonState extends State<_ScriptButton> {
  bool _hover = false;
  bool _focus = false;
  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final hot = widget.onTap != null && (_hover || _focus);
    return InkWell(
      mouseCursor: widget.onTap == null
          ? SystemMouseCursors.basic
          : SystemMouseCursors.click,
      onTap: widget.onTap,
      onHover: (value) => setState(() => _hover = value),
      onFocusChange: (value) => setState(() => _focus = value),
      hoverColor: Colors.transparent,
      highlightColor: Colors.transparent,
      splashFactory: NoSplash.splashFactory,
      child: AnimatedContainer(
          duration: phoneMotionDuration(context, 120),
          curve: Curves.ease,
          decoration: BoxDecoration(
            color: hot && widget.backgroundHover
                ? colors.hover
                : widget.panel
                ? colors.panel
                : Colors.transparent,
            borderRadius: BorderRadius.circular((widget.panel ? 5 : 6) * _zoom),
          ),
          child: AnimatedDefaultTextStyle(
            duration: phoneMotionDuration(context, 120),
            curve: Curves.ease,
            style: DefaultTextStyle.of(context).style.copyWith(
              color: hot
                  ? colors.textPrimary
                  : widget.muted
                  ? colors.textMuted
                  : colors.textSecondary,
            ),
            child: widget.child,
          ),
        ),
    );
  }
}
