import 'dart:async';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../chat/chat_screen.dart';
import '../chat/pending_sends.dart';
import '../color_tokens.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'schedule_editor.dart';
import 'schedule_row.dart';
import 'schedule_time.dart';
import 'scheduled_page.dart';
import 'settings_widgets.dart';

/// Each outcome's mark in a run row's icon slot.
const _outcomeIcons = {
  'Running': 'loader',
  'Queued': 'loader',
  'Starting': 'loader',
  'Waiting for approval': 'clock',
  'Done': 'check',
  'Nothing changed': 'minus',
  'Skipped': 'minus',
  'Blocked': 'shield',
  'Failed': 'error',
};

/// Delivery worth naming in a run's row: only when a report should have
/// reached you and didn't, or might not have.
String _deliveryNote(api.ScheduleRunRow run) => switch (run.delivery) {
  'Unknown' => 'Delivery unknown',
  'Not sent' when run.outcome == 'Done' => 'Not sent',
  _ => '',
};

String _deliveryWords(String delivery) =>
    delivery == 'Unknown' ? 'Delivery unknown' : delivery;

/// How a run ended, always as a chip: Done green, Failed red, Blocked in the
/// accent, quiet outcomes neutral.
class ScheduleOutcomeChip extends StatelessWidget {
  const ScheduleOutcomeChip(this.outcome, {super.key});

  final String outcome;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final tone = switch (outcome) {
      'Done' => colors.success,
      'Failed' => colors.danger,
      'Blocked' => colors.link,
      _ => null,
    };
    return Container(
      constraints: const BoxConstraints(minHeight: 20),
      padding: const EdgeInsets.symmetric(horizontal: 8),
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: tone?.withValues(alpha: .16) ?? colors.raised,
        borderRadius: BorderRadius.circular(999),
      ),
      child: Text(
        outcome == 'Running' ? 'Running…' : outcome,
        style: TextStyle(
          color: tone ?? colors.textSecondary,
          fontSize: 11.5,
          fontWeight: FontWeight.w500,
          height: 1,
        ),
      ),
    );
  }
}

/// A schedule's own page over Scheduled: its face or calendar, its name, when
/// and where it runs, and ⋯ for Run now, Pause and Delete. History lists its
/// runs; Settings is the form, saving as you go. Closing it answers a line
/// for Scheduled to show, such as "Deleted Morning summary."
class SchedulePage extends StatefulWidget {
  const SchedulePage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.schedule,
    required this.data,
    required this.pendingSends,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.ScheduleRow schedule;

  /// The bots and projects that name it.
  final ScheduledData data;
  final PendingSends pendingSends;

  @override
  State<SchedulePage> createState() => _SchedulePageState();
}

class _SchedulePageState extends State<SchedulePage>
    with SingleTickerProviderStateMixin {
  static const _tabs = ['History', 'Settings'];

  late api.ScheduleRow _row = widget.schedule;
  final _editor = GlobalKey<ScheduleEditorState>();
  final _history = SettingsRead<api.ScheduleHistoryPage>();
  final _feedback = PhoneSettingsFeedback();
  String _tab = _tabs.first;

  /// A tab change fades the new pane in; the hero and the tab row stay put.
  late final _fade = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 120),
    value: 1,
  );
  bool _savedShown = false;
  Timer? _savedFade;
  bool _busy = false;
  bool _leaving = false;

  /// A Run now the machine hasn't confirmed. A retry sends the same id, so it
  /// can't start a second run.
  String? _runOperation;

  @override
  void initState() {
    super.initState();
    _loadHistory();
  }

  @override
  void dispose() {
    _history.cancel();
    _feedback.clear();
    _savedFade?.cancel();
    _fade.dispose();
    super.dispose();
  }

  Future<void> _loadHistory([int? before]) {
    final previous = _history.value;
    return _history.load(() async {
      final page = await widget.bridge.scheduleHistory(
        widget.machineId,
        _row.id,
        before,
      );
      if (before == null || previous == null) return page;
      return api.ScheduleHistoryPage(
        runs: [...previous.runs, ...page.runs],
        nextBefore: page.nextBefore,
      );
    }, () => setState(() {}));
  }

  void _choose(String tab) {
    if (tab == _tab) return;
    setState(() => _tab = tab);
    if (phoneReducedMotion(context)) return;
    _fade.forward(from: 0);
  }

  void _onSaved(api.ScheduleRow row) {
    if (!mounted) return;
    setState(() {
      _row = row;
      _savedShown = true;
    });
    _savedFade?.cancel();
    _savedFade = Timer(const Duration(milliseconds: 1600), () {
      if (mounted) setState(() => _savedShown = false);
    });
  }

  /// The revision the next change expects: the form's, which follows its saves.
  int get _revision => _editor.currentState?.revision ?? _row.revision;

  Future<void> _runNow() async {
    if (_busy) return;
    // A schedule this machine can't run says why, as a timed run would.
    if (_row.supportReason case final reason?) {
      _feedback.begin(context)(reason);
      return;
    }
    final finish = _feedback.begin(context);
    setState(() => _busy = true);
    try {
      await _editor.currentState?.settle();
      final operation = _runOperation ??= await widget.bridge.newScheduleId(
        widget.machineId,
      );
      await widget.bridge.runScheduleNow(
        machineId: widget.machineId,
        id: _row.id,
        revision: _revision,
        operationId: operation,
      );
      _runOperation = null;
      if (mounted) {
        _choose('History');
        unawaited(_loadHistory());
      }
    } on Object {
      if (mounted) finish("Couldn't run the schedule.");
    }
    if (mounted) setState(() => _busy = false);
  }

  Future<void> _delete() async {
    if (_busy) return;
    _feedback.clear();
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Delete schedule?',
      message: 'Upcoming runs stop. Past runs are kept.',
      confirmLabel: 'Delete',
    );
    if (!confirmed || !mounted) return;
    final finish = _feedback.begin(context);
    setState(() => _busy = true);
    try {
      await _editor.currentState?.settle();
      await widget.bridge.removeSchedule(
        machineId: widget.machineId,
        id: _row.id,
        revision: _revision,
      );
      if (!mounted) return;
      _leaving = true;
      Navigator.of(context).pop('Deleted ${_row.name}.');
    } on Object {
      if (!mounted) return;
      finish("Couldn't delete the schedule.");
      setState(() => _busy = false);
    }
  }

  /// Leaving saves what was typed. A form that can't save asks first.
  Future<void> _leave() async {
    if (_leaving) return;
    _leaving = true;
    final editor = _editor.currentState;
    try {
      await editor?.settle();
    } on Object {
      // The form says what failed; leaving decides below.
    }
    if (!mounted) return;
    if (editor != null && editor.dirty) {
      final discard = await confirmPhoneAction(
        context: context,
        title: 'Discard changes?',
        message: '',
        confirmLabel: 'Discard',
      );
      if (!discard || !mounted) {
        _leaving = false;
        return;
      }
      editor.discard();
    }
    Navigator.of(context).pop();
  }

  void _openRun(api.ScheduleRunRow run) => Navigator.of(context).push<void>(
    MaterialPageRoute(
      builder: (_) => _RunPage(
        bridge: widget.bridge,
        machineId: widget.machineId,
        schedule: _row,
        run: run,
        pendingSends: widget.pendingSends,
      ),
    ),
  );

  Widget _historyCard() {
    final page = _history.value;
    if (page == null) return const SizedBox.shrink();
    return PhoneSettingsCard(
      iconRows: true,
      children: [
        if (page.runs.isEmpty) const PhoneEmptyLine('No runs yet'),
        for (final run in page.runs)
          PhoneSettingsTile(
            key: ValueKey('run-${run.id}'),
            referenceStyle: true,
            title: run.summary ?? run.outcome,
            subtitle: [
              dayAndTime(run.dueAt, DateTime.now()),
              if (run.manual) 'Test run',
              _deliveryNote(run),
            ].where((part) => part.isNotEmpty).join(' · '),
            iconWidget: MockIcon(_outcomeIcons[run.outcome] ?? 'minus', size: 16),
            trailing: ScheduleOutcomeChip(run.outcome),
            onTap: () => _openRun(run),
          ),
        if (page.nextBefore case final before?)
          PhoneSettingsTile(
            referenceStyle: true,
            title: 'Earlier runs',
            onTap: () => _loadHistory(before),
          ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final definition = scheduleDefinitionOf(_row);
    final title = _row.name.trim().isEmpty ? 'Untitled' : _row.name;
    final subtitle = [
      if (_row.paused) 'Paused',
      scheduleWhen(definition, _row.paused ? null : _row.nextAt),
      ?scheduleProject(widget.data, _row),
    ].join(' · ');
    Widget item(String icon, String label, {bool danger = false}) => Row(
          children: [
            MockIcon(icon, size: 15, color: danger ? colors.danger : null),
            const SizedBox(width: 10),
            Text(label, style: TextStyle(color: danger ? colors.danger : null)),
          ],
        );
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _leave();
      },
      child: PhoneSettingsDetail(
        backTooltip: 'Back',
        referenceStyle: true,
        title: title,
        onRefresh: _loadHistory,
        actions: [
          PhoneSavedMark(on: _savedShown),
          PopupMenuButton<String>(
            tooltip: 'Schedule actions',
            enabled: !_busy,
            icon: const MockIcon('more', size: 18),
            onSelected: (value) {
              switch (value) {
                case 'run':
                  _runNow();
                case 'pause':
                  _editor.currentState?.setOn(_row.paused);
                default:
                  _delete();
              }
            },
            itemBuilder: (_) => [
              PopupMenuItem(value: 'run', child: item('play', 'Run now')),
              PopupMenuItem(
                value: 'pause',
                child: _row.paused
                    ? item('play', 'Resume')
                    : item('pause', 'Pause'),
              ),
              PopupMenuItem(
                value: 'delete',
                child: item('trash', 'Delete schedule', danger: true),
              ),
            ],
          ),
        ],
        children: [
          PhoneDetailHero(
            lead: scheduleMark(scheduleBot(widget.data, _row), 28),
            title: title,
            subtitle: subtitle,
          ),
          const SizedBox(height: 16),
          _Tabs(tabs: _tabs, selected: _tab, onSelect: _choose),
          const SizedBox(height: 14),
          FadeTransition(
            opacity: CurvedAnimation(parent: _fade, curve: Curves.easeOut),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Visibility(
                  visible: _tab == 'History',
                  maintainState: true,
                  child: _historyCard(),
                ),
                Visibility(
                  visible: _tab == 'Settings',
                  maintainState: true,
                  child: ScheduleEditor(
                    key: _editor,
                    bridge: widget.bridge,
                    machineId: widget.machineId,
                    schedule: widget.schedule,
                    onSaved: _onSaved,
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

/// The detail page's tab row: plain labels, the chosen one underlined.
class _Tabs extends StatelessWidget {
  const _Tabs({
    required this.tabs,
    required this.selected,
    required this.onSelect,
  });

  final List<String> tabs;
  final String selected;
  final ValueChanged<String> onSelect;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 3),
      decoration: BoxDecoration(
        border: Border(bottom: BorderSide(color: colors.border)),
      ),
      child: Row(
        spacing: 2,
        children: [
          for (final tab in tabs)
            Semantics(
              selected: tab == selected,
              button: true,
              child: InkWell(
                onTap: () => onSelect(tab),
                child: AnimatedContainer(
                  duration: phoneMotionDuration(context, 150),
                  constraints: const BoxConstraints(minHeight: 44),
                  padding: const EdgeInsets.symmetric(horizontal: 10),
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    border: Border(
                      bottom: BorderSide(
                        width: 2,
                        color: tab == selected
                            ? colors.textPrimary
                            : Colors.transparent,
                      ),
                    ),
                  ),
                  child: Text(
                    tab,
                    style: TextStyle(
                      color: tab == selected
                          ? colors.textPrimary
                          : colors.textMuted,
                      fontSize: 13,
                    ),
                  ),
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// How long the run took, as the mock words it ("4 min"); null while it
/// runs or when either time is missing.
String? _took(api.ScheduleRunRow run) {
  final start = run.startedAt;
  final finish = run.finishedAt;
  if (start == null || finish == null || finish < start) return null;
  final seconds = (finish - start).toInt();
  if (seconds < 60) return '$seconds sec';
  final minutes = (seconds + 30) ~/ 60;
  if (minutes < 60) return '$minutes min';
  final rest = minutes % 60;
  return rest == 0 ? '${minutes ~/ 60} h' : '${minutes ~/ 60} h $rest min';
}

/// One run: when it was due, how it ended, the chat it ran in and its report.
class _RunPage extends StatelessWidget {
  const _RunPage({
    required this.bridge,
    required this.machineId,
    required this.schedule,
    required this.run,
    required this.pendingSends,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.ScheduleRow schedule;
  final api.ScheduleRunRow run;
  final PendingSends pendingSends;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final at = dayAndTime(run.dueAt, DateTime.now());
    final running = const {'Running', 'Queued', 'Starting'}.contains(run.outcome);
    final report = run.report ?? run.reason ?? (running ? 'Running now.' : null);
    final chatId = run.chatId;
    return PhoneSettingsDetail(
      backTooltip: 'Back',
      referenceStyle: true,
      title: at,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(4, 8, 4, 0),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                at,
                style: TextStyle(
                  color: colors.textPrimary,
                  fontSize: 20,
                  fontWeight: FontWeight.w600,
                  letterSpacing: -.3,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                [
                  ?_took(run),
                  _deliveryWords(run.delivery),
                  if (run.manual) 'Test run',
                ].where((part) => part.isNotEmpty).join(' · '),
                style: TextStyle(color: colors.textSecondary, fontSize: 14),
              ),
              const SizedBox(height: 12),
              Row(
                spacing: 8,
                children: [
                  ScheduleOutcomeChip(run.outcome),
                  if (chatId != null)
                    OutlinedButton(
                      onPressed: () => Navigator.of(context).push<void>(
                        MaterialPageRoute(
                          builder: (_) => ChatScreen(
                            bridge: bridge,
                            machineId: machineId,
                            chatId: chatId,
                            title: schedule.name,
                            pendingSends: pendingSends,
                          ),
                        ),
                      ),
                      child: const Text('Open run'),
                    ),
                ],
              ),
            ],
          ),
        ),
        const SizedBox(height: 24),
        if (report != null)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Report',
            child: PhoneSettingsCard(
              children: [
                Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 16,
                    vertical: 14,
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    spacing: 10,
                    children: [
                      for (final paragraph in report.split(RegExp(r'\n\s*\n')))
                        if (paragraph.trim().isNotEmpty)
                          SelectableText(
                            paragraph.trim(),
                            style: TextStyle(
                              color: colors.textSecondary,
                              fontSize: 13,
                              height: 1.6,
                            ),
                          ),
                    ],
                  ),
                ),
              ],
            ),
          ),
      ],
    );
  }
}
