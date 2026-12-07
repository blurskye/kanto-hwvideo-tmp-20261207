import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:flutter/material.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../dashboard/dashboard_style.dart' show PdButton, monoFamily;
import '../mock_icons.dart';
import '../phone_banner.dart';
import '../rust/api.dart' as api;
import '../sidebar/relative_time.dart';
import '../sidebar/sidebar_parts.dart' show RunningSpinner;
import 'message_views.dart' show answerStyleSheet;

enum AskedState { asking, done, failed }

/// The card's state from the call and, once it started a chat, how that chat
/// is doing. A chat that waits on you is still being asked.
AskedState askedState(api.ToolState tool, api.PhoneRowStatus? chat) =>
    switch ((tool, chat)) {
      (api.ToolState.running, _) => AskedState.asking,
      (api.ToolState.succeeded, api.PhoneRowStatus.failed) =>
        AskedState.failed,
      (
        api.ToolState.succeeded,
        api.PhoneRowStatus.done || api.PhoneRowStatus.idle,
      ) =>
        AskedState.done,
      (api.ToolState.succeeded, _) => AskedState.asking,
      _ => AskedState.failed,
    };

/// A bot messaged a project's agent. The conversation lives in the project;
/// the bot's chat keeps this one card. Its head is one line in every state:
/// Asking (a spinner), Done, or Didn't finish with Retry, and Open. Below it
/// only what there is: the answer, and Review when the bot's copy of the
/// project has changes, to Merge or Discard. Design: the mock's
/// `lib/botchat/AskedCard.svelte`.
class AskedCard extends StatefulWidget {
  const AskedCard({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.call,
    required this.toolState,
    this.botId,
    this.onOpenChat,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.AskedProjectCall call;
  final api.ToolState toolState;

  /// The bot that asked; its copy of the project is what Review shows.
  final String? botId;
  final ValueChanged<api.RememberedChatSummary>? onOpenChat;

  @override
  State<AskedCard> createState() => _AskedCardState();
}

class _AskedCardState extends State<AskedCard> {
  String? _projectName;
  api.AskedChatView? _chat;
  api.BotChangeInfo? _change;
  bool _changesRead = false;
  bool _reviewing = false;
  bool _busy = false;
  bool _retrying = false;

  /// Merged or Discarded, once settled here.
  String? _settled;
  Timer? _poll;

  @override
  void initState() {
    super.initState();
    unawaited(_readName());
    unawaited(_follow());
  }

  @override
  void didUpdateWidget(AskedCard oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.call != widget.call ||
        oldWidget.toolState != widget.toolState) {
      unawaited(_follow());
    }
  }

  @override
  void dispose() {
    _poll?.cancel();
    super.dispose();
  }

  AskedState get _state {
    if (_retrying) return AskedState.asking;
    // A call that started no chat has nothing more to follow.
    if (widget.toolState == api.ToolState.succeeded &&
        widget.call.chatId == null) {
      return AskedState.done;
    }
    return askedState(widget.toolState, _chat?.status);
  }

  Future<void> _readName() async {
    try {
      final names = await widget.bridge.projectNames(widget.machineId);
      final name = names
          .where((project) => project.id == widget.call.projectId)
          .firstOrNull
          ?.name;
      if (mounted && name != null) setState(() => _projectName = name);
    } catch (_) {
      // The project's id stands in for its name.
    }
  }

  /// Reads the project chat now, then every few seconds while it is asked.
  Future<void> _follow() async {
    _poll?.cancel();
    final chatId = widget.call.chatId;
    if (chatId == null || widget.toolState != api.ToolState.succeeded) {
      return;
    }
    api.AskedChatView? view;
    try {
      view = await widget.bridge.askedProjectChat(widget.machineId, chatId);
    } catch (_) {
      // Quiet: the next read tries again.
    }
    if (!mounted || chatId != widget.call.chatId) return;
    if (view != null) setState(() => _chat = view);
    switch (_state) {
      case AskedState.done:
        unawaited(_readChanges());
      case AskedState.asking:
        _poll = Timer(const Duration(seconds: 3), () => unawaited(_follow()));
      case AskedState.failed:
        break;
    }
  }

  bool _isThis(api.BotChangeInfo change) =>
      change.botId == widget.botId &&
      change.projectId == widget.call.projectId &&
      change.files > 0;

  Future<void> _readChanges() async {
    if (widget.botId == null || _changesRead) return;
    _changesRead = true;
    try {
      final changes = await widget.bridge.listBotChanges(widget.machineId);
      if (mounted) setState(() => _change = changes.where(_isThis).firstOrNull);
    } catch (_) {
      _changesRead = false;
    }
  }

  void _open() {
    final chat = _chat?.chat;
    if (chat != null) widget.onOpenChat?.call(chat);
  }

  Future<void> _retry() async {
    final run = widget.call.runId;
    final chat = widget.call.chatId;
    if (run == null || chat == null || _retrying) return;
    setState(() => _retrying = true);
    var accepted = false;
    try {
      final runtime = (await widget.bridge.machineDetails(
        widget.machineId,
      )).runtimeId;
      final request = jsonEncode({
        'runtime_id': runtime,
        'chat_id': chat,
        'source_run_id': run,
        'operation_id': _operationId(),
      });
      final result =
          jsonDecode(
                await widget.bridge.retryFailedTurn(
                  widget.machineId,
                  request,
                  readOnly: false,
                ),
              )
              as Map<String, dynamic>;
      accepted = result['status'] == 'accepted';
    } catch (_) {
      accepted = false;
    }
    if (!mounted) return;
    setState(() {
      _retrying = false;
      // The chat's new run turns the card back to asking.
      if (accepted) _chat = null;
    });
    if (accepted) {
      unawaited(_follow());
    } else if (mounted) {
      showPhoneBanner(context, "Couldn't retry. Open the chat to try again.");
    }
  }

  Future<void> _discard(api.BotChangeInfo change) async {
    if (_busy) return;
    setState(() => _busy = true);
    String? failure;
    try {
      // Only the copy you reviewed is discarded.
      final feed = await widget.bridge.attentionList(widget.machineId);
      final revision = feed.rows
          .map((row) => row.kind)
          .whereType<api.AttentionKind_Changes>()
          .where(
            (kind) =>
                kind.botId == change.botId &&
                kind.projectId == change.projectId,
          )
          .firstOrNull
          ?.revision;
      if (revision == null) {
        failure = 'The copy changed. Review it again before discarding.';
      } else {
        await widget.bridge.discardBotChanges(
          widget.machineId,
          change.botId,
          change.projectId,
          expectedRevision: revision,
        );
      }
    } catch (_) {
      failure = "Couldn't discard. Try again.";
    }
    if (!mounted) return;
    setState(() {
      _busy = false;
      if (failure == null) {
        _settled = 'Discarded';
        _reviewing = false;
      }
    });
    if (failure != null) showPhoneBanner(context, failure);
  }

  Future<void> _merge(api.BotChangeInfo change) async {
    if (_busy) return;
    setState(() => _busy = true);
    String message;
    var merged = false;
    try {
      message = await widget.bridge.mergeBotChanges(
        widget.machineId,
        change.botId,
        change.projectId,
      );
      // The machine's words say why a merge didn't happen; a copy with
      // nothing left to merge says it did.
      try {
        final left = await widget.bridge.listBotChanges(widget.machineId);
        merged = !left.any(_isThis);
      } catch (_) {
        merged = false;
      }
    } catch (_) {
      message = "Couldn't merge. Try again.";
    }
    if (!mounted) return;
    setState(() {
      _busy = false;
      if (merged) {
        _settled = 'Merged';
        _reviewing = false;
      }
    });
    if (!merged) showPhoneBanner(context, message);
  }

  static String _operationId() {
    final random = Random.secure();
    return List.generate(
      16,
      (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
    ).join();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final line = BorderSide(color: colors.border);
    final name = _projectName ?? widget.call.projectId;
    final state = _state;
    final done = state == AskedState.done;
    final answer = done ? _chat?.answer : null;
    final change = done && _settled == null ? _change : null;
    final settled = _settled;
    final body = answer != null || change != null || settled != null;
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    final when = relativeTime(_chat?.answeredAt, now);
    final canRetry =
        state == AskedState.failed &&
        widget.call.runId != null &&
        widget.call.chatId != null;
    final small = TextStyle(color: colors.textMuted, fontSize: 12);
    return Semantics(
      container: true,
      label: switch (state) {
        AskedState.asking => 'Asking $name',
        AskedState.done => 'Asked $name',
        AskedState.failed => "Didn't finish asking $name",
      },
      child: Container(
        clipBehavior: Clip.antiAlias,
        decoration: BoxDecoration(
          color: colors.content,
          border: Border.fromBorderSide(line),
          borderRadius: BorderRadius.circular(14),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(12, 2, 4, 2),
              child: Row(
                children: [
                  MockIcon('folder', size: 14, color: colors.textSecondary),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      state == AskedState.asking
                          ? 'Asking $name…'
                          : 'Asked $name',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        color: colors.textPrimary,
                        fontSize: 13,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  AnimatedSwitcher(
                    duration: const Duration(milliseconds: 140),
                    child: switch (state) {
                      AskedState.asking => const SizedBox.square(
                        key: ValueKey('asking'),
                        dimension: 14,
                        child: RunningSpinner(),
                      ),
                      AskedState.done => Text(
                        when.isEmpty ? 'Done' : 'Done · $when',
                        key: const ValueKey('done'),
                        style: small,
                      ),
                      AskedState.failed => Row(
                        key: const ValueKey('failed'),
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text("Didn't finish", style: small),
                          if (canRetry) ...[
                            const SizedBox(width: 4),
                            PdButton(
                              'Retry',
                              onPressed: () => unawaited(_retry()),
                            ),
                          ],
                        ],
                      ),
                    },
                  ),
                  if (_chat?.chat != null && widget.onOpenChat != null) ...[
                    const SizedBox(width: 4),
                    PdButton(
                      'Open',
                      semantics: 'Open the chat in $name',
                      onPressed: _open,
                    ),
                  ],
                ],
              ),
            ),
            AnimatedSize(
              duration: const Duration(milliseconds: 200),
              alignment: Alignment.topCenter,
              child: !body
                  ? const SizedBox(width: double.infinity)
                  : Container(
                      padding: const EdgeInsets.fromLTRB(12, 10, 12, 10),
                      decoration: BoxDecoration(border: Border(top: line)),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          if (answer != null)
                            MarkdownBody(
                              data: answer,
                              selectable: true,
                              styleSheet: answerStyleSheet(context),
                            ),
                          if (change != null)
                            Align(
                              alignment: AlignmentDirectional.centerStart,
                              child: PdButton(
                                'Review ${_files(change.files)}',
                                onPressed: () =>
                                    setState(() => _reviewing = !_reviewing),
                              ),
                            )
                          else if (settled != null)
                            Semantics(
                              liveRegion: true,
                              child: Padding(
                                padding: const EdgeInsets.only(top: 6),
                                child: Row(
                                  children: [
                                    if (settled == 'Merged') ...[
                                      MockIcon(
                                        'check',
                                        size: 14,
                                        color: colors.success,
                                      ),
                                      const SizedBox(width: 4),
                                    ],
                                    Text(
                                      settled,
                                      style: TextStyle(
                                        color: settled == 'Merged'
                                            ? colors.success
                                            : colors.textMuted,
                                        fontSize: 12,
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                            ),
                          if (change != null && _reviewing)
                            _Review(
                              change: change,
                              project: name,
                              busy: _busy,
                              onDiscard: () => unawaited(_discard(change)),
                              onMerge: () => unawaited(_merge(change)),
                            ),
                        ],
                      ),
                    ),
            ),
          ],
        ),
      ),
    );
  }
}

/// "3 files".
String _files(int count) => count == 1 ? '1 file' : '$count files';

/// The changed files of the bot's copy, its line counts, and what to do with
/// it. Only a worktree copy merges.
class _Review extends StatelessWidget {
  const _Review({
    required this.change,
    required this.project,
    required this.busy,
    required this.onDiscard,
    required this.onMerge,
  });

  final api.BotChangeInfo change;
  final String project;
  final bool busy;
  final VoidCallback onDiscard;
  final VoidCallback onMerge;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final more = change.files - change.paths.length;
    final mono = TextStyle(
      color: colors.textSecondary,
      fontSize: 12,
      fontFamily: monoFamily,
    );
    return Padding(
      padding: const EdgeInsets.only(top: 8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final path in change.paths)
            Padding(
              key: ValueKey('asked-file-$path'),
              padding: const EdgeInsets.symmetric(vertical: 2),
              child: Text(path, style: mono),
            ),
          if (more > 0)
            Text(
              'and $more more',
              style: TextStyle(color: colors.textMuted, fontSize: 12),
            ),
          const SizedBox(height: 4),
          Text(
            '+${change.added} −${change.removed}',
            style: TextStyle(color: colors.textMuted, fontSize: 12),
          ),
          Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: [
              PdButton('Discard', onPressed: busy ? null : onDiscard),
              if (change.branch != null) ...[
                const SizedBox(width: 8),
                Flexible(
                  child: PdButton(
                    'Merge into $project',
                    primary: true,
                    onPressed: busy ? null : onMerge,
                  ),
                ),
              ],
            ],
          ),
        ],
      ),
    );
  }
}
