import 'package:flutter/material.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:flutter/rendering.dart' show OverflowBoxFit;
import 'package:flutter/services.dart';
import 'package:url_launcher/url_launcher.dart';

import '../color_tokens.dart';
import '../dashboard/dashboard_style.dart' show monoFamily;
import '../icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart';
import '../settings/phone_preferences.dart';
import '../sidebar/sidebar_parts.dart'
    show RunningSpinner, WorkEnd, WorkMark, workerEnd;
import '../workspace/command_output.dart' show CommandJob;
import 'diff_view.dart';

// mock-crisp workspace.svelte.ts::zoom: phone Appearance 100% draws at 90%.
const _phoneToolZoom = .9;

enum _CodeAction { toggleFull, details }

/// A foldable group of consecutive tool calls.
class ToolGroupHeader extends StatelessWidget {
  const ToolGroupHeader({
    super.key,
    required this.summary,
    required this.failed,
    required this.expanded,
    required this.onTap,
  });

  final String summary;
  final int failed;
  final bool expanded;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final text = summary.replaceFirst(RegExp(r'\s*·\s*\d+ failed$'), '');
    return Semantics(
      expanded: expanded,
      child: _ToolButton(
        key: ValueKey('tool-group-$summary'),
        onTap: onTap,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: Row(
            children: [
              DefaultTextStyle.merge(
                style: TextStyle(color: colors.textMuted),
                child: const WebIcon.checks(size: 15 * _phoneToolZoom),
              ),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  text,
                  style: TextStyle(
                    color: colors.textSecondary,
                    fontSize: 12,
                    height: 1.6,
                  ),
                ),
              ),
              // One quiet word for trouble; success needs none.
              if (failed > 0) ...[
                const SizedBox(width: 8),
                Text(
                  '$failed failed',
                  style: TextStyle(color: colors.textMuted, fontSize: 11),
                ),
              ],
              const SizedBox(width: 8),
              DefaultTextStyle.merge(
                style: TextStyle(color: colors.textMuted),
                child: expanded
                    ? const WebIcon.chevronDown(size: 12)
                    : const WebIcon.chevronRight(size: 12),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// A tool's real status and captured output. File operations use a code card;
/// other tools stay compact. Expanding always shows the entire output.
class ToolLine extends StatefulWidget {
  const ToolLine({
    super.key,
    required this.title,
    required this.target,
    required this.state,
    required this.details,
    required this.durationMs,
    required this.shown,
    required this.onTap,
    this.files = const [],
    this.output,
    this.presentation,
    this.minimal = false,
    this.worker,
    this.onOpenWorker,
    this.onOpenOutput,
    this.onBotAsk,
    this.jobState,
  });

  final List<DiffFile> files;
  final PhoneToolPresentation? presentation;
  final String title;
  final String? target;
  final ToolState state;
  final String details;
  final String? output;
  final BigInt? durationMs;
  final bool shown;
  final bool minimal;
  final VoidCallback onTap;
  final PhoneWorker? worker;
  final ValueChanged<PhoneWorker>? onOpenWorker;

  /// Opens a background command's output in the panel.
  final ValueChanged<CommandJob>? onOpenOutput;
  final ValueChanged<String>? onBotAsk;

  /// Where the background command this call started is, once read.
  final PhoneJobState? jobState;

  @override
  State<ToolLine> createState() => _ToolLineState();
}

class _ToolLineState extends State<ToolLine> {
  bool _full = false;
  bool _rawOpen = false;

  Future<void> _actions() async {
    final copyAllowed =
        PhonePreferencesScope.maybeOf(context)?.value?.clipboardCopy ?? true;
    final files = widget.files;
    final details = widget.details;
    final full = _full;
    final action = await showPhoneSheet<_CodeAction>(
      context: context,
      milliseconds: 0,
      reverseMilliseconds: 0,
      backgroundColor: KantoColors.of(context).content,
      builder: (sheetContext) => SafeArea(
        top: false,
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(12),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Padding(
                padding: const EdgeInsets.only(left: 4, bottom: 16),
                child: Row(
                  children: [
                    const Expanded(
                      child: Text(
                        'Code actions',
                        style: TextStyle(
                          fontSize: 15,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ),
                    IconButton(
                      tooltip: 'Close',
                      onPressed: () => Navigator.pop(sheetContext),
                      icon: const WebIcon.close(size: 14),
                    ),
                  ],
                ),
              ),
              if (files.any(
                (file) => file.lines.any((line) => line.kind == 'context'),
              ))
                ListTile(
                  title: Text(full ? 'Changes only' : 'Full file'),
                  onTap: () =>
                      Navigator.pop(sheetContext, _CodeAction.toggleFull),
                ),
              if (copyAllowed)
                for (final file in files)
                  if (file.after case final String text)
                    ListTile(
                      title: const Text('Copy code'),
                      subtitle: widget.files.length > 1
                          ? Text(file.path)
                          : null,
                      onTap: () {
                        Clipboard.setData(ClipboardData(text: text));
                        Navigator.pop(sheetContext);
                      },
                    ),
              if (widget.details.isNotEmpty)
                ListTile(
                  title: const Text('Details'),
                  onTap: () => Navigator.pop(sheetContext, _CodeAction.details),
                ),
            ],
          ),
        ),
      ),
    );
    if (!mounted || action == null) return;
    switch (action) {
      case _CodeAction.toggleFull:
        setState(() => _full = !full);
      case _CodeAction.details:
        await showPhoneDialog<void>(
          context: context,
          builder: (context) => AlertDialog(
            title: const Text('Details'),
            content: SingleChildScrollView(child: SelectableText(details)),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context),
                child: const Text('Close'),
              ),
            ],
          ),
        );
    }
  }

  @override
  Widget build(BuildContext context) {
    final title = widget.title;
    final target = widget.target;
    final state = widget.state;
    final details = widget.details;
    final files = widget.files;
    final shown = widget.shown;
    final onTap = widget.onTap;
    final colors = KantoColors.of(context);
    final failed = _failed(state);
    final codeCard = shown && files.isNotEmpty;
    final presentation = widget.presentation;
    final document = presentation?.document;
    Widget? answeredAsk;
    if (presentation?.askId case final String id) {
      final ask = presentation!;
      final answer = ask.askAnswer;
      final pending = answer == null;
      final open = pending && widget.onBotAsk != null
          ? () => widget.onBotAsk!(id)
          : null;
      final lead = switch (answer) {
        null => 'Waiting for your OK',
        'allowed' => 'You allowed',
        'denied_by_you' => 'You denied',
        _ => 'Not answered, the run stopped',
      };
      final style = TextStyle(color: colors.textSecondary, fontSize: 12);
      final askRow = Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _ToolButton(
            onTap: open,
            child: ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 44),
              child: Row(
                children: [
                  Icon(
                    pending
                        ? Icons.timelapse
                        : answer == 'allowed'
                        ? Icons.check
                        : Icons.close,
                    size: 13,
                    color: pending ? colors.accent : colors.textMuted,
                  ),
                  const SizedBox(width: 7),
                  Flexible(child: Text(lead, style: style)),
                  if (ask.askCommand case final String command)
                    Expanded(
                      child: Padding(
                        padding: const EdgeInsets.only(left: 6),
                        child: Text(
                          command,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: style,
                        ),
                      ),
                    ),
                  if (open != null) const WebIcon.chevronRight(size: 12),
                ],
              ),
            ),
          ),
          if (ask.askHasCall && answer == 'denied_by_you')
            Text('Denied by you', style: style),
        ],
      );
      if (answer != 'allowed' || !ask.askHasCall) return askRow;
      answeredAsk = askRow;
    }
    if (presentation?.reviewerReason case final String reason) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 6),
        child: Text.rich(
          TextSpan(
            style: TextStyle(color: colors.textMuted, fontSize: 12),
            children: [
              const TextSpan(text: 'Reviewer blocked '),
              TextSpan(
                text: target ?? '',
                style: const TextStyle(fontFamily: 'monospace'),
              ),
              TextSpan(text: ' — $reason'),
            ],
          ),
        ),
      );
    }
    final sources = presentation?.sources ?? const <PhoneToolSource>[];
    final search = presentation?.kind == 'search';
    if (presentation?.agent case final String agent) {
      final worker = widget.worker;
      final open = widget.onOpenWorker;
      final card = SpawnCard(
        agent: worker?.name ?? agent,
        task: worker?.assignment ?? presentation?.task ?? '',
        end: worker == null ? _toolEnd(state) : workerEnd(worker.status),
        onOpen: worker == null || open == null ? null : () => open(worker),
      );
      return _withAsk(answeredAsk, _readingWidth(card));
    }
    final job = presentation?.jobId;
    final jobState = job == null ? null : widget.jobState;
    final named = target?.isNotEmpty ?? false ? target! : title;
    final label = job != null
        ? '${switch (jobState) {
            null => 'Started',
            PhoneJobState.running => 'Running',
            PhoneJobState.done => 'Ran',
            PhoneJobState.failed || PhoneJobState.stopped => 'Run',
          }} $named in background'
        : target?.isNotEmpty ?? false
        ? '${_heading(presentation?.kind, state, title, files)} $target'
        // Without a separate target the title already names the call,
        // such as "Edited src/lib.rs"; the bare verb would lose the file.
        : title;
    // A command that failed or was stopped says so even in the short view.
    final jobEnded =
        jobState == PhoneJobState.failed || jobState == PhoneJobState.stopped;
    final opens = job != null && widget.onOpenOutput != null
        ? () => widget.onOpenOutput!((id: job, command: named))
        : null;
    final output = document != null ? widget.output ?? '' : details;
    final tint = colors.textMuted;
    // Working shows as the spinner and success needs no word; only a call
    // that failed or stopped says so.
    final problem = jobState != null
        ? (jobEnded ? _jobLabel(jobState) : null)
        : failed
        ? _problemLabel(state)
        : null;
    final row = Container(
      margin: const EdgeInsets.symmetric(vertical: 5 * _phoneToolZoom),
      clipBehavior: codeCard ? Clip.antiAlias : Clip.none,
      decoration: BoxDecoration(
        color: codeCard ? colors.panel : Colors.transparent,
        border: codeCard ? Border.all(color: colors.border) : null,
        borderRadius: BorderRadius.circular(11),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Semantics(
            expanded: opens == null ? shown : null,
            child: _ToolButton(
              onTap: opens ?? onTap,
              child: ConstrainedBox(
                constraints: const BoxConstraints(minHeight: 44),
                child: Padding(
                  padding: EdgeInsets.symmetric(
                    horizontal: (codeCard ? 12 : 4) * _phoneToolZoom,
                    vertical: 6 * _phoneToolZoom,
                  ),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      SizedBox(
                        height: 12 * 1.6,
                        child: Center(
                          child: state == ToolState.running && job == null
                              ? const RunningSpinner()
                              : DefaultTextStyle.merge(
                                  style: TextStyle(color: tint),
                                  child: _kindIcon(presentation?.kind),
                                ),
                        ),
                      ),
                      const SizedBox(width: 8 * _phoneToolZoom),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              label,
                              maxLines: widget.minimal ? 1 : null,
                              overflow: widget.minimal
                                  ? TextOverflow.ellipsis
                                  : TextOverflow.clip,
                              style: TextStyle(
                                color: colors.textSecondary,
                                fontSize: 12,
                                height: 1.6,
                                fontWeight: FontWeight.w400,
                              ),
                            ),
                          ],
                        ),
                      ),
                      if (problem != null) ...[
                        const SizedBox(width: 8),
                        Text(
                          problem,
                          style: TextStyle(
                            color: tint,
                            fontSize: 11,
                            height: 12 * 1.6 / 11,
                          ),
                        ),
                      ],
                      if (opens != null) ...[
                        const SizedBox(width: 8 * _phoneToolZoom),
                        const WebIcon.sidebarRight(size: 13 * _phoneToolZoom),
                      ],
                      if (codeCard && shown)
                        IconButton(
                          tooltip: 'Code actions',
                          onPressed: _actions,
                          icon: Icon(
                            Icons.more_horiz,
                            size: 20,
                            color: colors.textPrimary,
                          ),
                        ),
                    ],
                  ),
                ),
              ),
            ),
          ),
          if (shown && opens == null)
            Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (search && sources.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(left: 28 * _phoneToolZoom),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        for (final source in sources)
                          _ReturnedSource(source: source),
                      ],
                    ),
                  ),
                if (search)
                  _ToolButton(
                    onTap: () => setState(() => _rawOpen = !_rawOpen),
                    child: ConstrainedBox(
                      constraints: const BoxConstraints(
                        minHeight: 44 * _phoneToolZoom,
                      ),
                      child: Row(
                        children: [
                          Icon(
                            _rawOpen
                                ? Icons.arrow_drop_down
                                : Icons.arrow_right,
                            size: 10 * _phoneToolZoom,
                            color: colors.textMuted,
                          ),
                          Text(
                            'Raw output',
                            style: TextStyle(
                              color: colors.textMuted,
                              fontSize: 12 * _phoneToolZoom,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                if (files.isNotEmpty) ...[
                  Divider(height: 1, color: colors.border),
                  for (final file in files)
                    DiffView(
                      file: file,
                      full: _full,
                      showPath: files.length > 1,
                    ),
                ] else if (document is String) ...[
                  Padding(
                    padding: const EdgeInsets.all(12),
                    child: MarkdownBody(data: document, selectable: true),
                  ),
                ],
                if (files.isEmpty && output.isNotEmpty && (!search || _rawOpen)) ...[
                  if (codeCard) Divider(height: 1, color: colors.border),
                  Padding(
                    padding: const EdgeInsets.all(12),
                    child: SingleChildScrollView(
                      scrollDirection: Axis.horizontal,
                      child: SelectableText(
                        output,
                        style: TextStyle(
                          fontFamily: monoFamily,
                          fontSize: 12,
                          height: 1.75,
                          color: colors.textSecondary,
                        ),
                      ),
                    ),
                  ),
                ],
              ],
            ),
        ],
      ),
    );
    return _withAsk(answeredAsk, row);
  }
}

Widget _withAsk(Widget? answeredAsk, Widget row) => answeredAsk == null
    ? row
    : Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [answeredAsk, row],
      );

/// phone.css's 28px reading-column gutter is inside the mock's 0.9 zoom. The
/// transcript list already reserves 28 physical pixels; give just the work
/// card the missing width, without changing neighbouring widgets.
Widget _readingWidth(Widget card) => LayoutBuilder(
  builder: (context, constraints) => OverflowBox(
    fit: OverflowBoxFit.deferToChild,
    minWidth: constraints.maxWidth + 28 * (1 - _phoneToolZoom),
    maxWidth: constraints.maxWidth + 28 * (1 - _phoneToolZoom),
    child: card,
  ),
);

WorkEnd? _toolEnd(ToolState state) => switch (state) {
  ToolState.running => null,
  ToolState.succeeded => WorkEnd.done,
  ToolState.interrupted || ToolState.cancelled => WorkEnd.stopped,
  ToolState.failed || ToolState.unknown => WorkEnd.failed,
};

/// The tool call that started an agent, as the mock's work card: its mark,
/// then the agent's name and its task muted. It opens the agent's
/// conversation once there is one. An agent that never started says so in
/// one quiet line.
class SpawnCard extends StatelessWidget {
  const SpawnCard({
    super.key,
    required this.agent,
    required this.task,
    required this.end,
    this.onOpen,
  });

  final String agent;
  final String task;

  /// Null while the agent runs.
  final WorkEnd? end;
  final VoidCallback? onOpen;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final firstLine =
        task
            .split('\n')
            .map((line) => line.trim())
            .where((line) => line.isNotEmpty)
            .firstOrNull ??
        '';
    // A task the machine only kept the size of reads as no task.
    final shownTask = RegExp(r'^<\d+ bytes>$').hasMatch(firstLine)
        ? ''
        : firstLine;
    final failed = end == WorkEnd.failed;
    final open = onOpen;
    final style = TextStyle(
      fontSize: 12,
      height: 1.6,
      fontWeight: FontWeight.w400,
      color: colors.textMuted,
    );
    final head = ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 44),
      child: Padding(
        padding: const EdgeInsets.symmetric(
          horizontal: 4 * _phoneToolZoom,
          vertical: 6 * _phoneToolZoom,
        ),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SizedBox.square(
              dimension: 12 * 1.6,
              child: Center(child: WorkMark(end: end)),
            ),
            const SizedBox(width: 8 * _phoneToolZoom),
            // The mock's agent row: the name, then the task muted.
            Text(
              agent,
              maxLines: 1,
              style: style.copyWith(
                color: end == null ? colors.textPrimary : colors.textSecondary,
              ),
            ),
            if (shownTask.isNotEmpty) ...[
              const SizedBox(width: 9 * _phoneToolZoom),
              Expanded(
                child: Text(
                  shownTask,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: style,
                ),
              ),
            ] else
              const Spacer(),
            if (failed)
              Padding(
                padding: const EdgeInsets.only(left: 8, right: 4),
                child: Text(
                  'Failed',
                  style: TextStyle(
                    color: colors.textMuted,
                    fontSize: 11,
                    height: 12 * 1.6 / 11,
                  ),
                ),
              ),
            if (open != null) ...[
              const SizedBox(width: 8 * _phoneToolZoom),
              DefaultTextStyle.merge(
                style: TextStyle(color: colors.textMuted),
                child: const WebIcon.sidebarRight(size: 13 * _phoneToolZoom),
              ),
            ],
          ],
        ),
      ),
    );
    final note = failed && open == null ? "This agent didn't start." : null;
    // One summary for the reader: "Atlas, Check the sources, Failed".
    return Semantics(
      container: true,
      button: open != null,
      onTap: open,
      excludeSemantics: true,
      label: [
        agent,
        if (shownTask.isNotEmpty) shownTask,
        switch (end) {
          null => 'Running',
          WorkEnd.done => 'Done',
          WorkEnd.failed => 'Failed',
          WorkEnd.stopped => 'Stopped',
        },
        ?note,
      ].join(', '),
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 5 * _phoneToolZoom),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (open == null) head else _ToolButton(onTap: open, child: head),
            if (note != null)
              Padding(
                padding: const EdgeInsets.only(
                  left: 28 * _phoneToolZoom,
                  bottom: 6 * _phoneToolZoom,
                ),
                child: Text(
                  note,
                  style: TextStyle(
                    color: colors.textMuted,
                    fontSize: 12 * _phoneToolZoom,
                    height: 1.5,
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

bool _failed(ToolState state) =>
    state == ToolState.failed ||
    state == ToolState.interrupted ||
    state == ToolState.cancelled ||
    state == ToolState.unknown;

String _jobLabel(PhoneJobState state) => switch (state) {
  PhoneJobState.running => 'Running',
  PhoneJobState.done => 'Done',
  PhoneJobState.failed => 'Failed',
  PhoneJobState.stopped => 'Stopped',
};

/// The one word a call that didn't finish gets.
String _problemLabel(ToolState state) => switch (state) {
  ToolState.interrupted || ToolState.cancelled => 'Stopped',
  _ => 'Failed',
};

/// The mock's tool heading: what happened, in the past tense once done.
String _heading(
  String? kind,
  ToolState state,
  String title,
  List<DiffFile> files,
) {
  final done = state == ToolState.succeeded;
  final running = state == ToolState.running;
  return switch (kind) {
    'command' => done ? 'Ran' : running ? 'Running' : 'Run',
    'read' => running ? 'Reading' : 'Read',
    'edit' => done ? 'Edited' : running ? 'Editing' : 'Edit',
    'write' =>
      running
          ? 'Writing'
          : !done
          ? 'Write'
          : files.isNotEmpty && files.every((file) => file.lines.every((line) => line.kind == 'add'))
          ? 'Created'
          : 'Edited',
    'fetch' => running ? 'Fetching' : 'Fetched',
    'search' => 'Search',
    _ => title,
  };
}

Widget _kindIcon(String? kind) {
  if (kind == 'edit' || kind == 'write') {
    return const WebIcon.toolEdit(size: 14 * _phoneToolZoom);
  }
  if (kind == 'command') {
    return const WebIcon.toolCommand(size: 14 * _phoneToolZoom);
  }
  if (kind == 'search') {
    return const WebIcon.toolSearch(size: 14 * _phoneToolZoom);
  }
  return const WebIcon.toolRead(size: 14 * _phoneToolZoom);
}

/// The mock's tool-head hover, pointer and 120ms ease colour transition.
/// There is no separate :active rule or disclosure transition in ToolMessage/ToolRun.
class _ToolButton extends StatefulWidget {
  const _ToolButton({super.key, required this.onTap, required this.child});
  final VoidCallback? onTap;
  final Widget child;
  @override
  State<_ToolButton> createState() => _ToolButtonState();
}

class _ToolButtonState extends State<_ToolButton> {
  bool _hovered = false;
  bool _focused = false;
  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return AnimatedContainer(
      duration: phoneMotionDuration(context, 120),
      curve: Curves.ease,
      decoration: BoxDecoration(
        color: widget.onTap != null && (_hovered || _focused)
            ? colors.hover
            : Colors.transparent,
        borderRadius: BorderRadius.circular(6),
      ),
      child: InkWell(
        mouseCursor: widget.onTap == null
            ? SystemMouseCursors.basic
            : SystemMouseCursors.click,
        borderRadius: BorderRadius.circular(6),
        hoverColor: Colors.transparent,
        highlightColor: Colors.transparent,
        splashFactory: NoSplash.splashFactory,
        onHover: (value) => setState(() => _hovered = value),
        onFocusChange: (value) => setState(() => _focused = value),
        onTap: widget.onTap,
        child: AnimatedDefaultTextStyle(
          duration: phoneMotionDuration(context, 120),
          curve: Curves.ease,
          style: DefaultTextStyle.of(context).style.copyWith(
            color: _hovered || _focused
                ? colors.textPrimary
                : colors.textSecondary,
          ),
          child: widget.child,
        ),
      ),
    );
  }
}

/// The mock rejects credentials, ambiguous authority and non-web schemes.
Uri? safeSourceUrl(String value) {
  if (RegExp(r'[\s\\\x00-\x1f]').hasMatch(value)) return null;
  final uri = Uri.tryParse(value);
  if (uri == null ||
      !['http', 'https'].contains(uri.scheme) ||
      uri.host.isEmpty ||
      uri.userInfo.isNotEmpty) {
    return null;
  }
  try {
    if (uri.port > 65535) return null;
  } on FormatException {
    return null;
  }
  return uri;
}

class _ReturnedSource extends StatelessWidget {
  const _ReturnedSource({required this.source});
  final PhoneToolSource source;

  Future<void> _open(BuildContext context, Uri uri) async {
    final route = ModalRoute.of(context);
    try {
      if (await launchUrl(uri, mode: LaunchMode.externalApplication)) return;
    } on PlatformException {
      // The launcher can decline by returning false or throwing.
    }
    if (!context.mounted || route?.isCurrent == false) return;
    await showPhoneDialog<void>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text("Couldn't open the link"),
        content: SelectableText(source.url),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final url = source.url;
    final uri = safeSourceUrl(url);
    final style = TextStyle(
      color: colors.textSecondary,
      fontSize: 13 * _phoneToolZoom,
      letterSpacing: -.005 * 13 * _phoneToolZoom,
      fontWeight: FontWeight.w400,
      height: 1.8,
      decoration: uri == null ? TextDecoration.none : TextDecoration.underline,
      decorationColor: colors.border,
    );
    final face = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(source.title, style: style),
        Text(
          url,
          style: style.copyWith(
            fontSize: 12 * _phoneToolZoom,
            letterSpacing: -.005 * 12 * _phoneToolZoom,
          ),
        ),
      ],
    );
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 4 * _phoneToolZoom),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (uri == null)
            face
          else
            Semantics(
              link: true,
              child: InkWell(
                mouseCursor: SystemMouseCursors.click,
                hoverColor: Colors.transparent,
                highlightColor: Colors.transparent,
                splashFactory: NoSplash.splashFactory,
                onTap: () => _open(context, uri),
                child: ConstrainedBox(
                  constraints: const BoxConstraints(
                    minHeight: 44 * _phoneToolZoom,
                  ),
                  child: face,
                ),
              ),
            ),
          if (source.excerpt case final String excerpt)
            Padding(
              padding: const EdgeInsets.only(
                top: 3 * _phoneToolZoom,
                bottom: 12 * _phoneToolZoom,
              ),
              child: SelectableText(
                excerpt,
                style: TextStyle(
                  color: colors.textSecondary,
                  fontSize: 12 * _phoneToolZoom,
                  letterSpacing: -.005 * 12 * _phoneToolZoom,
                  fontWeight: FontWeight.w400,
                  height: 1.55,
                ),
              ),
            ),
        ],
      ),
    );
  }
}
