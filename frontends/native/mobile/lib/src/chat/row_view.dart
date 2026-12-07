import 'dart:async';

import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../color_tokens.dart';
import '../phone_banner.dart';
import '../rust/api.dart' as api;
import '../workspace/command_output.dart' show CommandJob;
import '../workspace/subagents.dart';
import 'activity.dart';
import 'asked_card.dart';
import 'attached_files.dart';
import 'chat_controller.dart';
import 'composer_choices.dart';
import 'message_views.dart';
import 'plan_card.dart';
import 'question_card.dart';
import 'script_card.dart';
import 'tool_views.dart';
import 'usage_limit_line.dart';

/// One row of the chat. It listens only to its own row, so a streamed token
/// rebuilds the message it belongs to and nothing else.
///
/// Rows of the transcript column are 18px apart, as on the web. [gapAbove] is
/// false for the top row, which the list's own top padding places. Calls inside
/// a group keep the tool widget's own margin, without a second transcript gap.
class ChatRowView extends StatelessWidget {
  const ChatRowView({
    super.key,
    required this.controller,
    required this.id,
    this.gapAbove = true,
    this.previousId,
    this.onFork,
    this.onQuote,
    this.onBotAsk,
    this.questionAgentName,
    this.startedBy,
    this.onOpenBot,
    this.onOpenOutput,
    this.machineLabel,
    this.askingBot,
    this.onOpenChat,
  });

  final ChatController controller;
  final String id;
  final bool gapAbove;
  final String? questionAgentName;

  /// The row above this one. A reply that follows a grouped call sits closer
  /// to it, as on the web.
  final String? previousId;
  final ValueChanged<api.ChatSummary>? onFork;
  final ValueChanged<String>? onQuote;
  final ValueChanged<String>? onBotAsk;

  /// The bot that started this project chat. What it sent shows where you
  /// would, with its name above and its face beside.
  final api.BotInfo? startedBy;
  final ValueChanged<api.BotInfo>? onOpenBot;

  /// Opens a background command's output in the panel.
  final ValueChanged<CommandJob>? onOpenOutput;

  /// The machine's name, for the Plan card while it is offline.
  final String? machineLabel;

  /// The bot that wrote this row in a bot's chat, whose copy an Asked card
  /// reviews.
  final String? askingBot;

  /// Opens another chat, such as the project chat an Asked card follows.
  final ValueChanged<api.RememberedChatSummary>? onOpenChat;

  @override
  Widget build(BuildContext context) {
    if (controller.activity(id) case final TurnActivity fold) {
      final open = controller.activityIsOpen(id);
      final ink = KantoColors.of(context).textMuted;
      return Padding(
        padding: EdgeInsets.only(top: gapAbove ? 12 : 0),
        child: Align(
          alignment: AlignmentDirectional.centerStart,
          child: TextButton.icon(
            onPressed: () => controller.toggleOverride(id),
            style: TextButton.styleFrom(foregroundColor: ink),
            iconAlignment: IconAlignment.end,
            icon: Icon(open ? Icons.expand_more : Icons.chevron_right, size: 16),
            label: Text(fold.label),
          ),
        ),
      );
    }
    final notifier = controller.rowNotifier(id);
    if (notifier == null) return const SizedBox.shrink();
    return ValueListenableBuilder<api.ChatRow>(
      valueListenable: notifier,
      builder: (context, row, _) {
        final inGroup = row is api.ChatRow_Tool && row.inGroup;
        final prior = previousId;
        final previous = prior == null
            ? null
            : controller.activity(prior) == null
                ? controller.rowNotifier(prior)?.value
                : null;
        final afterCall = previous is api.ChatRow_Tool && previous.inGroup;
        final replyAfterGroup =
            row is api.ChatRow_Assistant && previous is api.ChatRow_ToolGroup;
        final grouped =
            inGroup && controller.toolView == api.PhoneToolCallView.compressed;
        final top = gapAbove && !inGroup
            ? (controller.isActivityStep(id)
                ? 2.0
                : afterCall
                ? 10.0
                : replyAfterGroup
                ? 21.0
                : 18.0)
            : 0.0;
        return Padding(
          padding: EdgeInsets.only(top: top, left: grouped ? 12 : 0),
          child: switch (row) {
            api.ChatRow_User(
              :final text,
              :final attachments,
              :final steered,
              :final botId,
            ) =>
              Column(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  if (steered)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 4),
                      child: Text(
                        'Sent while it worked',
                        style: TextStyle(
                          color: KantoColors.of(context).textMuted,
                          fontSize: 11,
                        ),
                      ),
                    ),
                  if (attachments.isNotEmpty)
                    SentAttachments(
                      files: attachments,
                      bridge: controller.bridge,
                      machineId: controller.machineId,
                      chatId: controller.chatId,
                    ),
                  if (attachments.isNotEmpty && text.trim().isNotEmpty)
                    const SizedBox(height: 8),
                  if (text.trim().isNotEmpty)
                    if (startedBy case final bot? when bot.id == botId)
                      _BotSaid(bot: bot, text: text, onOpen: onOpenBot)
                    else
                      UserMessage(text: text),
                ],
              ),
            api.ChatRow_Assistant(:final text) => AssistantMessage(
              text: text,
              onQuote: onQuote,
              shift: replyAfterGroup ? 2 : 0,
              onFork: id.startsWith('m:') && onFork != null
                  ? () async {
                      final route = ModalRoute.of(context);
                      final api.ChatSummary chat;
                      try {
                        chat = await controller.bridge.forkChat(
                          controller.machineId,
                          controller.chatId,
                          int.parse(id.substring(2)),
                        );
                      } catch (_) {
                        if (context.mounted && (route?.isCurrent ?? true)) {
                          showPhoneBanner(context, "Couldn't fork the chat.");
                        }
                        return;
                      }
                      if (context.mounted && (route?.isCurrent ?? true)) {
                        onFork!(chat);
                      }
                    }
                  : null,
            ),
            api.ChatRow_Thinking(:final text, :final streaming) =>
              ThinkingBlock(text: text, streaming: streaming),
            api.ChatRow_ToolGroup(:final summary, :final failed) =>
              ToolGroupHeader(
                summary: summary,
                failed: failed,
                expanded: controller.isGroupOpen(id),
                onTap: () => controller.toggleOverride(id),
              ),
            api.ChatRow_Tool(:final script)
                when script != null &&
                    controller.preferences.value?.codemodeCalls ==
                        api.PhoneCodemodeCallView.script =>
              ScriptCard(
                script: script,
                // The code stays folded until asked for, in every view.
                expanded: controller.isGroupOpen(id),
                onToggle: () => controller.toggleOverride(id),
              ),
            api.ChatRow_Tool(:final plan?) => _planCard(plan),
            api.ChatRow_Tool(:final asked?, :final state) => AskedCard(
              key: ValueKey('asked-$id'),
              bridge: controller.bridge,
              machineId: controller.machineId,
              call: asked,
              toolState: state,
              botId: askingBot,
              onOpenChat: onOpenChat,
            ),
            api.ChatRow_Tool() => _toolLine(context, row),
            api.ChatRow_Notice(
              :final text,
              :final kind,
              :final failedRun,
              :final names,
            ) =>
              kind == api.NoticeKind.error &&
                      (failedRun != null || controller.canRetryRow(id))
                  ? FailedTurnRow(controller: controller, id: id)
                  : NoticeLine(text: text, kind: kind, names: names),
            api.ChatRow_UsageLimit(:final limit) =>
              UsageLimitLine(controller: controller, id: id, limit: limit),
            api.ChatRow_Retry(:final attempt, :final max) => _RetryLine(
              until: controller.retryDeadline(id),
              attempt: attempt,
              max: max,
            ),
            api.ChatRow_Question() => QuestionRow(
              question: row,
              agentName: questionAgentName,
            ),
          },
        );
      },
    );
  }

  Widget _planCard(String plan) => ListenableBuilder(
    listenable: Listenable.merge([controller.visibleIds, controller.status]),
    builder: (context, _) {
      final status = controller.status.value;
      return PlanCard(
        text: plan,
        stage: controller.planStage(id),
        offlineMachine: status.offline ? machineLabel ?? 'Your machine' : null,
        onExecute: status.sending || status.reconnecting
            ? null
            : () => unawaited(_executePlan(context)),
      );
    },
  );

  Future<void> _executePlan(BuildContext context) async {
    final route = ModalRoute.of(context);
    if (await controller.executePlan() != false) return;
    if (context.mounted && (route?.isCurrent ?? true)) {
      showPhoneBanner(context, "Couldn't execute the plan.");
    }
  }

  Widget _toolLine(BuildContext context, api.ChatRow_Tool row) {
    Widget line({
      api.PhoneWorker? worker,
      api.PhoneJobState? job,
    }) => ToolLine(
      title: row.title,
      target: row.target,
      state: row.state,
      details: row.details,
      output: row.output,
      presentation: row.presentation,
      files: row.files,
      durationMs: row.durationMs,
      shown: controller.isDetailsShown(id),
      minimal: !controller.isDetailsShown(id),
      onTap: () => controller.toggleOverride(id),
      onBotAsk: onBotAsk,
      worker: worker,
      onOpenOutput: onOpenOutput,
      jobState: job,
      onOpenWorker: (worker) => showPhoneSubagent(
        context,
        bridge: controller.bridge,
        machineId: controller.machineId,
        chatId: controller.chatId,
        worker: worker,
        pendingSends: controller.pendingSends,
      ),
    );

    final presentation = row.presentation;
    final jobId = presentation?.agent == null ? presentation?.jobId : null;
    if (jobId != null) {
      controller.watchJob(jobId);
      return ValueListenableBuilder(
        valueListenable: controller.jobStates,
        builder: (context, states, _) => line(job: states[jobId]),
      );
    }
    final runId = presentation?.workerRunId;
    if (runId == null) return line();
    controller.watchWorkerRows();
    return ValueListenableBuilder(
      valueListenable: controller.workerRows,
      builder: (context, workers, _) => line(worker: workers[runId]),
    );
  }
}

class _RetryLine extends StatefulWidget {
  const _RetryLine({
    required this.until,
    required this.attempt,
    required this.max,
  });

  final DateTime until;
  final int attempt;
  final int max;

  @override
  State<_RetryLine> createState() => _RetryLineState();
}

class _RetryLineState extends State<_RetryLine> {
  late int _seconds;
  Timer? _tick;

  @override
  void initState() {
    super.initState();
    final remaining = _remaining();
    _seconds = _roundedSeconds(remaining);
    _schedule(remaining);
  }

  int _remaining() => widget.until.difference(DateTime.now()).inMilliseconds;

  int _roundedSeconds(int remaining) =>
      remaining <= 0 ? 0 : (remaining + 999) ~/ 1000;

  void _schedule(int remaining) {
    if (remaining <= 0) return;
    final next = remaining - (_seconds - 1) * 1000;
    _tick = Timer(Duration(milliseconds: next), () {
      final remaining = _remaining();
      setState(() => _seconds = _roundedSeconds(remaining));
      _schedule(remaining);
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final ink = KantoColors.of(context).textMuted;
    return Row(
      children: [
        Icon(Icons.refresh, size: 14, color: ink),
        const SizedBox(width: 8),
        Flexible(
          child: Text(
            'Rate limited · retrying in ${_seconds}s (${widget.attempt}/${widget.max})',
            style: Theme.of(context).textTheme.bodySmall?.copyWith(color: ink),
          ),
        ),
      ],
    );
  }
}
/// The failure belongs to the transcript, immediately after the failed turn.
class FailedTurnRow extends StatefulWidget {
  const FailedTurnRow({super.key, required this.controller, required this.id});

  final ChatController controller;
  final String id;

  @override
  State<FailedTurnRow> createState() => _FailedTurnRowState();
}

class _FailedTurnRowState extends State<FailedTurnRow> {
  bool _failed = false;
  bool _retrying = false;

  Future<void> _retry() async {
    setState(() {
      _failed = false;
      _retrying = true;
    });
    final ok = await widget.controller.retryFailedTurn(widget.id);
    if (mounted) {
      setState(() {
        _retrying = false;
        _failed = !ok;
      });
    }
  }

  @override
  Widget build(BuildContext context) => ValueListenableBuilder<ChatStatus>(
    valueListenable: widget.controller.status,
    builder: (context, status, _) => ValueListenableBuilder<ComposerQueue>(
      valueListenable: widget.controller.queue,
      builder: (context, queue, _) => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (!_retrying && !widget.controller.retriedRow(widget.id))
            Wrap(
              spacing: 8,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Text("Couldn't finish.", style: Theme.of(context).textTheme.bodySmall),
                if (widget.controller.canRetryRow(widget.id))
                  OutlinedButton(
                    style: OutlinedButton.styleFrom(
                      minimumSize: const Size(0, 28),
                      padding: const EdgeInsets.symmetric(horizontal: 10),
                      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                      textStyle: Theme.of(context).textTheme.bodySmall,
                    ),
                    onPressed: status.running || status.sending || status.loading ||
                            queue.sending != null
                        ? null
                        : _retry,
                    child: const Text('Try again'),
                  ),
              ],
            ),
          if (_failed)
            Semantics(
              liveRegion: true,
              child: Text(
                "Couldn't retry.",
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
        ],
      ),
    ),
  );
}

/// A message the chat's starting bot sent where you would: its name above the
/// bubble and its face beside, which opens the bot's page.
class _BotSaid extends StatelessWidget {
  const _BotSaid({required this.bot, required this.text, required this.onOpen});

  final api.BotInfo bot;
  final String text;
  final ValueChanged<api.BotInfo>? onOpen;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.end,
            children: [
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 6),
                child: Text(
                  bot.name,
                  style: TextStyle(
                    color: colors.textSecondary,
                    fontSize: 12,
                    height: 16 / 12,
                    fontWeight: FontWeight.w500,
                  ),
                ),
              ),
              const SizedBox(height: 4),
              UserMessage(text: text),
            ],
          ),
        ),
        const SizedBox(width: 10),
        Padding(
          padding: const EdgeInsets.only(top: 18),
          child: Semantics(
            button: true,
            label: bot.name,
            excludeSemantics: true,
            child: InkResponse(
              onTap: onOpen == null ? null : () => onOpen!(bot),
              radius: 15,
              highlightColor: colors.hover,
              child: SizedBox.square(
                dimension: 30,
                child: Center(
                  child: BotAvatar(
                    seed: faceSeed(bot),
                    picture: bot.icon,
                    size: 26,
                  ),
                ),
              ),
            ),
          ),
        ),
      ],
    );
  }
}
