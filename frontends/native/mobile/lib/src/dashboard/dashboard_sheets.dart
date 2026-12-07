// The dashboard's two bottom sheets: a question's options, and a timeline
// bar's facts with Open chat and Stop. After the web's AnswerSheet and RunSheet.
import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../color_tokens.dart';
import '../rust/api.dart' as api;
import 'dashboard_board.dart';
import 'dashboard_style.dart';
import 'needs.dart' as needs;
import 'phone_timeline.dart';
import 'timeline.dart';

/// A run's face: a group chat's bots together, else its bot, else a dot in
/// the kind's colour.
class RunFace extends StatelessWidget {
  const RunFace({
    super.key,
    required this.machine,
    required this.run,
    required this.size,
    this.working = false,
  });

  final MachineBoard machine;
  final api.RunHistoryRow run;
  final double size;
  final bool working;

  @override
  Widget build(BuildContext context) {
    final group = machine.groups[run.chatId];
    if (group != null) {
      return BotCluster(
        seeds: [for (final id in group) machine.botSeed(id)],
        size: size,
      );
    }
    final bot = run.botId;
    if (bot != null) {
      return BotAvatar(
        seed: machine.botSeed(bot),
        picture: machine.botPicture(bot),
        size: size,
        working: working,
      );
    }
    return KindDot(kindColor(context, run.kind));
  }
}

/// A question's options; Other… opens the chat to type an answer.
class AnswerSheet extends StatelessWidget {
  const AnswerSheet({
    super.key,
    required this.question,
    required this.options,
    required this.optionDescriptions,
    required this.other,
  });

  final String question;
  final List<String> options;
  final List<String> optionDescriptions;
  final bool other;

  /// Pops with the chosen option's index, or -1 for Other….
  @override
  Widget build(BuildContext context) => Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      SheetHeading(title: question),
      Flexible(
        child: SingleChildScrollView(
          child: SheetOptions(
            children: [
              for (final (index, option) in options.indexed)
                SheetOption(
                  label: option,
                  description: optionDescriptions[index],
                  onPressed: () => Navigator.pop(context, index),
                ),
              if (other)
                SheetOption(
                  label: 'Other…',
                  glyph: DashGlyph.chat,
                  onPressed: () => Navigator.pop(context, -1),
                ),
            ],
          ),
        ),
      ),
    ],
  );
}

/// Review exactly the preview and scope sent for this request before allowing it.
class BotAskSheet extends StatelessWidget {
  const BotAskSheet({
    super.key,
    required this.machine,
    required this.need,
    required this.ask,
  });

  final MachineBoard machine;
  final needs.Need need;
  final needs.BotAskAct ask;

  String get _scope => switch (ask.scope.split(':')) {
    ['commands'] => 'Commands',
    ['messages'] => 'Messages',
    ['project', '*'] => 'All projects',
    ['project', final id] => machine.project(id) ?? id,
    ['secret', final name] => 'Secret: $name',
    _ => '',
  };

  @override
  Widget build(BuildContext context) {
    final scope = _scope;
    final colors = KantoColors.of(context);
    return SingleChildScrollView(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          SheetHeading(title: '${ask.bot} wants to ${ask.action}'),
          Padding(
            padding: const EdgeInsets.fromLTRB(gutter, 3.6, gutter, 10.8),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text('${machine.label} · $scope'),
                if (!ask.needsPreview || ask.isProjectFile)
                  for (final label in {
                    if (need.meta.isNotEmpty && need.meta != scope) need.meta,
                    if (need.chatId != null) ?machine.chatTitle(need.chatId!),
                  })
                    Text(label),
                const SizedBox(height: 7.2),
                if (ask.command case final String command
                    when command.trim().isNotEmpty)
                  SelectableText(
                    command,
                    style: pdText(colors.textPrimary, mono: true),
                  )
                else if (ask.needsPreview)
                  Text(
                    ask.isProjectFile
                        ? 'File preview unavailable.'
                        : 'Command preview unavailable.',
                  ),
                if (ask.hasRedactions) const Text('Secret values are hidden.'),
                if (ask.commandTruncated)
                  Text(
                    ask.isProjectFile
                        ? 'The file preview is incomplete.'
                        : 'The command preview is incomplete.',
                  ),
              ],
            ),
          ),
          SheetOptions(
            children: [
              if (ask.canAllow && scope.isNotEmpty)
                SheetOption(
                  label: 'Allow',
                  onPressed: () => Navigator.pop(context, true),
                ),
              SheetOption(
                label: 'Cancel',
                onPressed: () => Navigator.pop(context),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

/// What a run sheet was closed with.
enum RunChoice { open, stop }

/// A bar's facts: who ran it, when, and how it ended; Open chat, and Stop
/// while it runs. It shows the board's latest copy of the run.
class RunSheet extends StatelessWidget {
  const RunSheet({
    super.key,
    required this.board,
    required this.machine,
    required this.run,
  });

  final DashboardBoard board;
  final MachineBoard machine;
  final api.RunHistoryRow run;

  api.RunHistoryRow _latest() {
    for (final row in board.allRuns(machine)) {
      if (row.runId == run.runId) return row;
    }
    return run;
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: board,
    builder: (context, _) {
      final colors = KantoColors.of(context);
      final run = _latest();
      final offset = board.offsetMinutes;
      final agent = run.kind == api.RunHistoryKind.workflow
          ? ''
          : machine.runner(run);
      final who = [agent, run.model ?? ''].where((part) => part.isNotEmpty);
      final start = runStart(run);
      final end = runEnd(run);
      final until = machine.runUntil(run, board.clock());
      final live = machine.isLive(run);
      String clock(double at) => needs.clock((at / 1000).floor(), offset);
      final when =
          '${clock(start)}–${live ? 'now' : clock(until)} · '
          '${needs.duration((until - start) ~/ 1000)}';
      final told = end == null ? run.step : run.report;
      final result = outcome(machine, run);
      final face = RunFace(machine: machine, run: run, size: 25, working: live);
      final facts = [
        (kindLabel(run.kind), who.isEmpty ? '—' : who.join(' · '), false),
        ('Time', when, false),
        (
          result.word,
          told == null || told.isEmpty ? '—' : told,
          result == Outcome.failed,
        ),
      ];
      return Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Flexible(
            child: SingleChildScrollView(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  SheetHeading(
                    title: run.title,
                    leading: AvatarHost(
                      child: face is KindDot
                          ? Padding(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 7.2,
                              ),
                              child: face,
                            )
                          : face,
                    ),
                  ),
                  Padding(
                    padding: const EdgeInsets.fromLTRB(gutter, 3.6, gutter, 10.8),
                    child: Table(
                      columnWidths: const {
                        0: IntrinsicColumnWidth(),
                        1: FlexColumnWidth(),
                      },
                      children: [
                        for (final (index, (term, value, failed))
                            in facts.indexed)
                          TableRow(
                            children: [
                              Padding(
                                padding: EdgeInsets.only(
                                  right: 12.6,
                                  top: index == 0 ? 0 : 5.4,
                                ),
                                child: Text(
                                  term,
                                  style: pdText(colors.textMuted, size: 11.7),
                                ),
                              ),
                              Padding(
                                padding: EdgeInsets.only(
                                  top: index == 0 ? 0 : 5.4,
                                ),
                                child: Text(
                                  value,
                                  style: pdText(
                                    failed
                                        ? colors.danger
                                        : colors.textSecondary,
                                    size: 11.7,
                                  ),
                                ),
                              ),
                            ],
                          ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ),
          SheetOptions(
            children: [
              SheetOption(
                label: 'Open chat',
                glyph: DashGlyph.chat,
                onPressed: () => Navigator.pop(context, RunChoice.open),
              ),
              if (live)
                SheetOption(
                  label: 'Stop',
                  glyph: DashGlyph.square,
                  glyphSize: 13,
                  onPressed: run.state == api.RunHistoryState.cancelling
                      ? null
                      : () => Navigator.pop(context, RunChoice.stop),
                ),
            ],
          ),
        ],
      );
    },
  );
}
