import 'dart:async';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../chat/chat_screen.dart';
import '../chat/pending_sends.dart';
import '../color_tokens.dart';
import '../icons.dart';
import '../loading_spinner.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../sidebar/sidebar_parts.dart' show WorkMark, workerEnd;
import 'tool_style.dart';

/// Opens the same recorded worker detail from the workspace or its tool row.
Future<void> showPhoneSubagent(
  BuildContext context, {
  required KantoBridge bridge,
  required String machineId,
  required int chatId,
  required api.PhoneWorker worker,
  required PendingSends pendingSends,
  int? rootChatId,
}) => Navigator.of(context).push<void>(
  phonePanelRoute(
    context,
    milliseconds: 0,
    builder: (_) => _WorkerDetail(
      bridge: bridge,
      machineId: machineId,
      chatId: chatId,
      worker: worker,
      pendingSends: pendingSends,
      rootChatId: rootChatId,
    ),
  ),
);

bool _workerUpdate(
  api.MachineUpdate update,
  String machineId,
  int chatId,
  int? rootChatId,
  bool Function(String) knowsRun,
) => switch (update) {
  api.MachineUpdate_WorkersChanged(chatId: final root) =>
    root == chatId || root == rootChatId,
  api.MachineUpdate_DataChanged(machineId: final source, :final domain) =>
    source == machineId && domain == api.PhoneChangeDomain.all,
  api.MachineUpdate_RunChanged(chatId: final changed, :final runId) =>
    changed == chatId ||
        changed == rootChatId ||
        (rootChatId == null && knowsRun(runId)),
  api.MachineUpdate_RunSettled(:final runId) =>
    rootChatId == null && knowsRun(runId),
  _ => false,
};

class PhoneSubagents extends StatefulWidget {
  const PhoneSubagents({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.chatId,
    required this.pendingSends,
  });
  final KantoBridge bridge;
  final String machineId;
  final int chatId;
  final PendingSends pendingSends;

  @override
  State<PhoneSubagents> createState() => _PhoneSubagentsState();
}

class _PhoneSubagentsState extends State<PhoneSubagents> {

  /// Runs whose stop is on its way.
  final _stopping = <String>{};
  api.PhoneWorkers? _result;
  bool _failed = false;
  Timer? _reload;
  Timer? _retry;
  StreamSubscription<api.MachineUpdate>? _watch;
  int _generation = 0;
  bool _loading = false;
  bool _refreshPending = false;

  @override
  void initState() {
    super.initState();
    _follow();
  }

  @override
  void didUpdateWidget(PhoneSubagents oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId ||
        oldWidget.chatId != widget.chatId ||
        oldWidget.bridge != widget.bridge) {
      _stopFollowing();
      _result = null;
      _failed = false;
      _follow();
    }
  }

  void _follow() {
    final generation = _generation;
    final machineId = widget.machineId;
    _watch = widget.bridge.watchMachine(machineId).listen((update) {
      if (generation != _generation) return;
      final result = _result;
      if (!_workerUpdate(
        update,
        machineId,
        widget.chatId,
        result?.rootChatId,
        (runId) =>
            result?.workers.any((worker) => worker.runId == runId) ?? false,
      )) {
        return;
      }
      _reload ??= Timer(const Duration(milliseconds: 300), () {
        _reload = null;
        unawaited(_load());
      });
    }, onError: (Object _) {});
    unawaited(_load());
  }

  void _stopFollowing() {
    _generation++;
    _reload?.cancel();
    _reload = null;
    _retry?.cancel();
    unawaited(_watch?.cancel());
    _loading = false;
    _refreshPending = false;
  }

  @override
  void dispose() {
    _stopFollowing();
    super.dispose();
  }

  Future<void> _stop(api.PhoneWorker worker) async {
    if (!_stopping.add(worker.runId)) return;
    setState(() {});
    try {
      await widget.bridge.stopRun(widget.machineId, worker.runId);
    } catch (_) {
      if (mounted) showPhoneBanner(context, "Couldn't stop it.");
    } finally {
      if (mounted) setState(() => _stopping.remove(worker.runId));
    }
  }

  Future<void> _load([int retry = 2]) async {
    if (_loading) {
      _refreshPending = true;
      return;
    }
    final generation = _generation;
    _retry?.cancel();
    _loading = true;
    try {
      final result = await widget.bridge.phoneSubagents(
        widget.machineId,
        widget.chatId,
      );
      if (!mounted || generation != _generation) return;
      if (result != null) {
        setState(() {
          _result = result;
          _failed = false;
        });
      } else {
        setState(() => _failed = true);
        if (!_refreshPending) {
          _retry = Timer(
            Duration(seconds: retry),
            () => unawaited(_load(retry < 16 ? retry * 2 : retry)),
          );
        }
      }
    } catch (_) {
      if (mounted && generation == _generation) {
        setState(() => _failed = true);
      }
    } finally {
      if (generation == _generation) {
        _loading = false;
        if (_refreshPending) {
          _refreshPending = false;
          unawaited(_load());
        }
      }
    }
  }

  void _retryNow() {
    setState(() => _failed = false);
    unawaited(_load());
  }

  Future<void> _detail(api.PhoneWorker worker) => showPhoneSubagent(
    context,
    bridge: widget.bridge,
    machineId: widget.machineId,
    chatId: widget.chatId,
    worker: worker,
    pendingSends: widget.pendingSends,
    rootChatId: _result?.rootChatId,
  );

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final result = _result;
    if (result == null) {
      if (_failed) {
        return ToolProblem("Couldn't load subagents.", onRetry: _retryNow);
      }
      return const LoadingSpinner('Loading subagents');
    }
    if (result.workers.isEmpty && !result.more) {
      return Padding(
        padding: const EdgeInsets.all(18),
        child: Text(
          'No subagents in this chat',
          style: toolText(colors.textMuted),
        ),
      );
    }
    final working = [
      for (final worker in result.workers)
        if (worker.status.live) worker,
    ];
    final previous = [
      for (final worker in result.workers)
        if (!worker.status.live) worker,
    ];
    Widget row(api.PhoneWorker worker) => _WorkRow(
      key: ValueKey(worker.runId),
      worker: worker,
      onTap: () => _detail(worker),
      onStop: worker.status.canStop && !_stopping.contains(worker.runId)
          ? () => unawaited(_stop(worker))
          : null,
    );
    return ListView(
      padding: const EdgeInsets.fromLTRB(7.2, 3.6, 7.2, 10.8),
      children: [
        if (working.isNotEmpty) ...[
          const _Label('Working'),
          for (final worker in working) row(worker),
        ],
        if (previous.isNotEmpty) ...[
          _Label('Previous', count: previous.length),
          for (final worker in previous) row(worker),
        ],
        if (result.more)
          Padding(
            padding: const EdgeInsets.fromLTRB(36, 10.8, 7.2, 3.6),
            child: Text(
              'Some runs are not shown.',
              style: toolText(colors.textMuted, size: 12),
            ),
          ),
      ],
    );
  }
}

extension on api.PhoneWorkerStatus {
  String get label => switch (this) {
    api.PhoneWorkerStatus.queued => 'Queued',
    api.PhoneWorkerStatus.running => 'Running',
    api.PhoneWorkerStatus.stopping => 'Stopping',
    api.PhoneWorkerStatus.done => 'Done',
    api.PhoneWorkerStatus.failed => 'Failed',
    api.PhoneWorkerStatus.stopped => 'Stopped',
    api.PhoneWorkerStatus.interrupted => 'Interrupted',
  };

  bool get canStop =>
      this == api.PhoneWorkerStatus.queued ||
      this == api.PhoneWorkerStatus.running;

  /// Still at work: listed under Working.
  bool get live => canStop || this == api.PhoneWorkerStatus.stopping;

  Color tone(KantoColors colors) => switch (this) {
    api.PhoneWorkerStatus.running => colors.link,
    api.PhoneWorkerStatus.done => colors.success,
    api.PhoneWorkerStatus.failed => colors.danger,
    _ => colors.textMuted,
  };
}

/// `.work-list > .label`: a quiet section name over the rows' text, and a
/// count at the end.
class _Label extends StatelessWidget {
  const _Label(this.text, {this.count});

  final String text;
  final int? count;

  // The phone's section head: on the rows' edge, semibold, its count
  // beside it.
  @override
  Widget build(BuildContext context) {
    final muted = KantoColors.of(context).textMuted;
    return Padding(
      padding: const EdgeInsets.fromLTRB(7.2, 14.4, 7.2, 5.4),
      child: Semantics(
        header: true,
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.baseline,
          textBaseline: TextBaseline.alphabetic,
          children: [
            Text(
              text,
              style: toolText(muted, size: 11.7, weight: FontWeight.w600),
            ),
            if (count case final count?) ...[
              const SizedBox(width: 7.2),
              Text(
                '$count',
                style: toolText(muted, size: 11.7).copyWith(
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

/// The composer picker's agent row (`.agent-rows .row`): how it is going,
/// the name, then the task, muted. A working one ends in a stop square in
/// a full-height target; a finished one in how long it ran.
class _WorkRow extends StatelessWidget {
  const _WorkRow({
    super.key,
    required this.worker,
    required this.onTap,
    this.onStop,
  });

  final api.PhoneWorker worker;
  final VoidCallback onTap;
  final VoidCallback? onStop;

  static String _elapsed(int seconds) => seconds < 60
      ? '${seconds}s'
      : seconds < 3600
      ? '${seconds ~/ 60}m'
      : '${seconds ~/ 3600}h';

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final live = worker.status.live;
    final start = worker.startedAt?.toInt();
    final end = worker.endedAt?.toInt();
    final seconds = start != null && end != null && end >= start
        ? end - start
        : null;
    final task = worker.assignment;
    return Stack(
      alignment: Alignment.centerRight,
      children: [
        Semantics(
          button: true,
          label: task.isEmpty
              ? '${worker.name}, ${worker.status.label}'
              : '${worker.name}, $task, ${worker.status.label}',
          excludeSemantics: true,
          child: InkWell(
            onTap: onTap,
            borderRadius: BorderRadius.circular(7.2),
            splashFactory: NoSplash.splashFactory,
            highlightColor: colors.hover,
            child: Container(
              height: 48,
              padding: EdgeInsets.only(left: 7.2, right: live ? 56 : 44),
              child: Row(
                children: [
                  // Agents are names only: the row leads with how it is going.
                  SizedBox(
                    width: 18,
                    child: Center(
                      child: WorkMark(end: workerEnd(worker.status)),
                    ),
                  ),
                  const SizedBox(width: 10.8),
                  Flexible(
                    child: Text(
                      worker.name,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: toolText(colors.textPrimary),
                    ),
                  ),
                  if (task.isNotEmpty) ...[
                    const SizedBox(width: 10.8),
                    Expanded(
                      child: Text(
                        task,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: toolText(colors.textMuted),
                      ),
                    ),
                  ] else
                    const Spacer(),
                ],
              ),
            ),
          ),
        ),
        if (live)
          Opacity(
            opacity: onStop == null ? .45 : 1,
            child: ToolPress(
              label: 'Stop ${worker.name}',
              size: 48,
              radius: 7.2,
              onTap: onStop,
              child: Container(
                width: 8.1,
                height: 8.1,
                decoration: BoxDecoration(
                  color: colors.textPrimary,
                  borderRadius: BorderRadius.circular(1.8),
                ),
              ),
            ),
          )
        else if (seconds != null)
          IgnorePointer(
            child: Padding(
              padding: const EdgeInsets.only(right: 7.2),
              child: Text(
                _elapsed(seconds),
                style: toolText(colors.textMuted, size: 12).copyWith(
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            ),
          ),
      ],
    );
  }
}

class _WorkerDetail extends StatefulWidget {
  const _WorkerDetail({
    required this.bridge,
    required this.machineId,
    required this.chatId,
    required this.worker,
    required this.pendingSends,
    required this.rootChatId,
  });
  final KantoBridge bridge;
  final String machineId;
  final int chatId;
  final api.PhoneWorker worker;
  final PendingSends pendingSends;
  final int? rootChatId;
  @override
  State<_WorkerDetail> createState() => _WorkerDetailState();
}

class _WorkerDetailState extends State<_WorkerDetail> {
  late api.PhoneWorker _worker = widget.worker;
  late int? _rootChatId = widget.rootChatId;
  bool _failed = false;
  StreamSubscription<api.MachineUpdate>? _watch;
  bool _stopping = false;
  bool _current = false;
  bool _loading = false;
  bool _refreshPending = false;

  @override
  void initState() {
    super.initState();
    _watch = widget.bridge.watchMachine(widget.machineId).listen((update) {
      if (_workerUpdate(
        update,
        widget.machineId,
        widget.chatId,
        _rootChatId,
        (runId) => _worker.runId == runId,
      )) {
        unawaited(_refresh());
      }
    }, onError: (Object _) {});
    unawaited(_refresh());
  }

  Future<void> _refresh() async {
    if (_loading) {
      _refreshPending = true;
      return;
    }
    _loading = true;
    try {
      final result = await widget.bridge.phoneSubagents(
        widget.machineId,
        widget.chatId,
      );
      if (!mounted) return;
      final worker = result?.workers
          .where((worker) => worker.runId == widget.worker.runId)
          .firstOrNull;
      setState(() {
        _failed = result == null;
        _current = worker != null;
        if (result != null) _rootChatId = result.rootChatId;
        if (worker != null) _worker = worker;
      });
    } catch (_) {
      if (mounted) {
        setState(() {
          _current = false;
          _failed = true;
        });
      }
    } finally {
      _loading = false;
      if (mounted && _refreshPending) {
        _refreshPending = false;
        unawaited(_refresh());
      }
    }
  }

  @override
  void dispose() {
    unawaited(_watch?.cancel());
    super.dispose();
  }

  Future<void> _stop() async {
    if (_stopping || !_current || !_worker.status.canStop) return;
    setState(() => _stopping = true);
    try {
      await widget.bridge.stopRun(widget.machineId, widget.worker.runId);
    } catch (_) {
      if (!mounted) return;
      setState(() => _stopping = false);
      if (ModalRoute.isCurrentOf(context) == true) {
        showPhoneBanner(context, "Couldn't stop it.");
      }
      return;
    }
    if (!mounted) return;
    if (ModalRoute.isCurrentOf(context) == true) {
      Navigator.pop(context);
    } else {
      setState(() => _stopping = false);
    }
  }

  Widget _action(
    KantoColors colors,
    String label,
    ToolGlyph glyph,
    VoidCallback? onPressed, {
    bool destructive = false,
  }) => OutlinedButton(
    onPressed: onPressed,
    style: OutlinedButton.styleFrom(
      foregroundColor: destructive ? colors.danger : colors.textPrimary,
      minimumSize: const Size.fromHeight(48),
      padding: const EdgeInsets.symmetric(horizontal: 12),
      side: BorderSide(color: colors.border),
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10.8)),
    ),
    child: Row(
      children: [
        ToolIcon(glyph),
        const SizedBox(width: 12.6),
        Expanded(child: Text(label)),
        if (!destructive) const WebIcon.chevronRight(size: 14),
      ],
    ),
  );

  @override
  Widget build(BuildContext context) {
    final worker = _worker;
    final colors = KantoColors.of(context);
    final status = worker.status;
    return Theme(
      data: toolTheme(context),
      child: Scaffold(
        backgroundColor: toolCanvas(context),
        appBar: AppBar(
          title: const Text('Subagents'),
          leading: IconButton(
            tooltip: 'Back',
            onPressed: () => Navigator.pop(context),
            icon: const WebIcon.back(size: 18),
          ),
        ),
        body: ListView(
          padding: const EdgeInsets.all(18),
          children: [
            SelectableText(
              worker.assignment.isEmpty ? worker.name : worker.assignment,
              style: toolText(colors.textPrimary, size: 16, weight: FontWeight.w600),
            ),
            const SizedBox(height: 4),
            Wrap(
              children: [
                Text('${worker.name} · ', style: toolText(colors.textMuted)),
                Text(status.label, style: toolText(status.tone(colors))),
              ],
            ),
            if (worker.model != null) Text(worker.model!),
            const SizedBox(height: 16),
            _action(colors, 'Open conversation', ToolGlyph.chat, () async {
              await Navigator.of(context).push<void>(
                phonePanelRoute(
                  context,
                  milliseconds: 0,
                  builder: (_) => ChatScreen(
                    bridge: widget.bridge,
                    machineId: widget.machineId,
                    chatId: worker.chatId,
                    title: worker.name,
                    pendingSends: widget.pendingSends,
                  ),
                ),
              );
              if (mounted) unawaited(_refresh());
            }),
            if (_failed)
              ToolProblem("Couldn't refresh subagent.", onRetry: _refresh),
            if (_current && status.canStop) ...[
              const SizedBox(height: 8),
              _action(
                colors,
                'Stop',
                ToolGlyph.square,
                _stopping ? null : _stop,
                destructive: true,
              ),
            ],
          ],
        ),
      ),
    );
  }
}
