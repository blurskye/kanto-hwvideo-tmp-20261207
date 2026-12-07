// The phone dashboard: what needs you across paired machines, the day on a
// timeline, what runs now and what finished. After the web's
// `components/mobile/sidebar/dashboard.rs`.
import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../bot_avatar.dart';
import '../bridge.dart';
import '../chat/pending_sends.dart';
import '../color_tokens.dart';
import '../loading_spinner.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../saved_resets.dart';
import '../settings/provider_accounts_page.dart';
import '../settings/quota_usage_page.dart';
import '../settings/scheduled_page.dart';
import '../settings/secrets_page.dart';
import 'dashboard_board.dart';
import 'dashboard_sheets.dart';
import 'dashboard_style.dart';
import 'needs.dart' as needs;
import 'phone_timeline.dart';
import 'timeline.dart';
import 'usage_section.dart';

typedef DashboardAsk = ({String machineId, String askId});
/// A chat to open; `browser` opens its browser beside it as well.
typedef DashboardChat = ({
  String machineId,
  int chatId,
  String title,
  bool browser,
});

Future<DashboardChat?> showDashboard(
  BuildContext context, {
  required KantoBridge bridge,
  required List<api.MachineSummary> machines,
  required PendingSends pendingSends,
  DashboardAsk? markAsk,
}) => Navigator.of(context).push<DashboardChat>(
  PageRouteBuilder<DashboardChat>(
    transitionDuration: Duration.zero,
    reverseTransitionDuration: Duration.zero,
    pageBuilder: (_, animation, secondaryAnimation) => DashboardScreen(
      bridge: bridge,
      machines: machines,
      pendingSends: pendingSends,
      markAsk: markAsk,
    ),
  ),
);

typedef _RunRow = ({MachineBoard machine, api.RunHistoryRow run});
typedef _DayRows = ({
  List<_RunRow> running,
  List<needs.Group<_RunRow>> done,
  int finished,
  int stopped,
  int failed,
  bool loaded,
});

class DashboardScreen extends StatefulWidget {
  const DashboardScreen({
    super.key,
    required this.bridge,
    required this.machines,
    required this.pendingSends,
    this.clock,
    this.offsetMinutes,
    this.markAsk,
  });

  final KantoBridge bridge;
  final PendingSends pendingSends;

  /// Every paired machine.
  final List<api.MachineSummary> machines;

  /// The time now, and the local offset from UTC; the device's by default.
  final DateTime Function()? clock;
  final int? offsetMinutes;
  final DashboardAsk? markAsk;

  @override
  State<DashboardScreen> createState() => _DashboardScreenState();
}

class _DashboardScreenState extends State<DashboardScreen>
    with TickerProviderStateMixin {
  late final DashboardBoard _board = DashboardBoard(
    bridge: widget.bridge,
    machines: widget.machines,
    clock: () => (widget.clock?.call() ?? DateTime.now()).millisecondsSinceEpoch
        .toDouble(),
    offsetMinutes: widget.offsetMinutes,
  );
  late final TimelineView _view = TimelineView(
    _board.clock(),
    _board.offsetMinutes,
  );
  late final AnimationController _glide = AnimationController(
    vsync: this,
    duration: glide,
  );
  double _glideFrom = 0;
  Target? _glideTarget;
  int _glideMotion = 0;
  (double, int)? _fitDay;
  Ticker? _fling;
  Timer? _second;
  late final _timeline = ValueNotifier((
    _view.start,
    _view.span,
    _view.now,
  ));
  late final _seconds = ValueNotifier(_board.nowSeconds);
  double? _shownDay;
  bool? _following;
  double? _today;
  List<Strip>? _strips;
  List<needs.Need>? _attentionRows;
  int? _attentionMinute;
  _DayRows? _dayRows;
  (double, bool)? _projectedDay;

  bool _showAll = false;
  final _markedAsk = GlobalKey();
  bool _scrolledToAsk = false;

  bool _marked(needs.Need need) {
    final act = need.act;
    return act is needs.BotAskAct &&
        widget.markAsk == (machineId: need.machineId, askId: act.askId);
  }

  final Set<(String, String)> _busy = {};
  String? _stopping;

  @override
  void initState() {
    super.initState();
    _board.addListener(_boardChanged);
    _board.start();
    _board.loadDays(_view.earlierDays());
    _glide.addListener(_glideFrame);
    // The clock, the now line and the running times move each second.
    _second = Timer.periodic(const Duration(seconds: 1), (_) {
      _view.tick(_board.clock());
      _seconds.value = _view.now ~/ 1000;
      _board.checkDay();
      _moved();
      if (_attentionMinute != _seconds.value ~/ 60 ||
          _today != _view.dayStart(_view.now)) {
        _changed();
      }
    });
  }

  @override
  void dispose() {
    _second?.cancel();
    _fling?.dispose();
    _glide.dispose();
    _board.removeListener(_boardChanged);
    _board.dispose();
    _timeline.dispose();
    _seconds.dispose();
    super.dispose();
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  void _boardChanged() {
    _strips = null;
    _dayRows = null;
    _attentionRows = null;
    _fitLoadedDay();
    _changed();
  }

  /// The window moved: redraw the track and read the earlier days it reaches.
  void _moved() {
    _timeline.value = (_view.start, _view.span, _view.now);
    if (_shownDay != _view.shownDay || _following != _view.following) {
      _changed();
    }
    _board.loadDays(_view.earlierDays());
  }

  void _go(Target target) {
    _fitDay = null;
    if (phoneReducedMotion(context)) {
      _glide.stop();
      _glideTarget = null;
      _view.land(target);
      _moved();
      return;
    }
    _glideFrom = _view.start;
    _glideTarget = target;
    _glideMotion = _view.motion;
    unawaited(_glide.forward(from: 0));
  }

  void _glideFrame() {
    final target = _glideTarget;
    if (target == null) return;
    if (_view.motion != _glideMotion) {
      _glideTarget = null;
      _glide.stop();
      return;
    }
    if (_glide.value >= 1) {
      _view.land(target);
      _glideTarget = null;
    } else {
      _view.glideFrame(_glideFrom, target, easeOut(_glide.value));
    }
    _moved();
  }

  void _flingAt(double speed) {
    _view.fling();
    _fling?.dispose();
    _fling = null;
    if (phoneReducedMotion(context)) {
      _view.stop();
      _moved();
      return;
    }
    final motion = _view.motion;
    var last = Duration.zero;
    var current = speed;
    final ticker = createTicker((elapsed) {
      if (_view.motion != motion) {
        _fling?.stop();
        return;
      }
      final dt = (elapsed - last).inMicroseconds / 1000;
      last = elapsed;
      if (dt <= 0) return;
      final next = _view.flingFrame(current, dt);
      _moved();
      if (next == null) {
        _fling?.stop();
      } else {
        current = next;
      }
    });
    _fling = ticker;
    unawaited(ticker.start());
  }

  (double, double)? _dayExtent(double day) => dayExtent(
    _view,
    [for (final machine in _board.machines) ...?machine.history[day ~/ 1000]],
    day,
  );

  void _fitLoadedDay() {
    final pending = _fitDay;
    if (pending == null) return;
    final (day, motion) = pending;
    if (_view.motion != motion) {
      _fitDay = null;
      return;
    }
    final extent = _dayExtent(day);
    if (extent != null) _go(_view.stepDay(day, extent));
  }

  /// Steps right away, then fits the first available history if still there.
  void _step(int steps) {
    final target = _view.stepTarget(steps);
    final day = target ~/ 1000;
    final extent = _dayExtent(target);
    _go(_view.stepDay(target, extent));
    if (target < _view.dayStart(_view.now)) {
      if (extent == null) _fitDay = (target, _view.motion);
      _board.loadDays([day]);
    }
  }

  void _openChat(
    String machineId,
    int? chatId,
    String title, {
    bool browser = false,
  }) {
    if (chatId == null || chatId <= 0) return;
    final known = _board.machine(machineId).chatTitle(chatId);
    Navigator.pop(context, (
      machineId: machineId,
      chatId: chatId,
      title: known ?? title,
      browser: browser,
    ));
  }

  void _push(Widget Function() page) => unawaited(
    Navigator.of(context).push<void>(
      PageRouteBuilder<void>(
        transitionDuration: Duration.zero,
        reverseTransitionDuration: Duration.zero,
        pageBuilder: (_, animation, secondaryAnimation) => page(),
      ),
    ),
  );

  /// Scheduled, or one schedule's page on it when [scheduleId] is given.
  void _scheduled(String machineId, {String? scheduleId}) => _push(
    () => ScheduledPage(
      bridge: widget.bridge,
      machineId: machineId,
      pendingSends: widget.pendingSends,
      openId: scheduleId,
    ),
  );

  void _usage(String machineId) => _push(
    () => QuotaUsagePage(bridge: widget.bridge, machineId: machineId),
  );

  /// An account with limits opens them in a sheet; any other opens Usage.
  Future<void> _account(
    MachineBoard machine,
    api.DashboardAccount account,
  ) async {
    if (account.limits.isEmpty) {
      _usage(machine.summary.id);
      return;
    }
    final name = _board.machines.length > 1
        ? '${account.name} · ${machine.label}'
        : account.name;
    final open = await showDashboardSheet<bool>(
      context,
      label: '$name limits',
      builder: (_) => AccountSheet(
        name: name,
        account: account,
        now: _board.nowSeconds,
        offset: _board.offsetMinutes,
        onUseReset: (reset) => unawaited(_useReset(machine, account, reset)),
      ),
    );
    if (mounted && open == true) _usage(machine.summary.id);
  }

  Future<void> _useReset(
    MachineBoard machine,
    api.DashboardAccount account,
    api.PhoneSavedReset reset,
  ) async {
    final line = await useSavedReset(
      context: context,
      bridge: widget.bridge,
      machineId: machine.summary.id,
      providerId: account.providerId,
      accountId: account.accountId,
      accountName: '${account.name} · ${account.label}',
      reset: reset,
    );
    if (line == null || !mounted) return;
    if (ModalRoute.of(context)?.isCurrent != false) {
      showPhoneBanner(context, line);
    }
    unawaited(_board.reloadUsage(machine));
  }

  void _actionFailed(String message) {
    if (mounted && ModalRoute.of(context)?.isCurrent != false) {
      showPhoneBanner(context, message);
    }
  }

  bool _actionCurrent(needs.Need need) {
    final machine = _board.machine(need.machineId);
    return need.act is needs.ChangesAct
        ? machine.changesCurrent
        : machine.feedCurrent;
  }

  Future<void> _act(
    needs.Need need,
    Future<void> Function() call, {
    required String failure,
  }) async {
    final key = (need.machineId, need.id);
    if (!_actionCurrent(need) || _busy.contains(key)) {
      return;
    }
    setState(() => _busy.add(key));
    try {
      await call();
    } catch (_) {
      _actionFailed(failure);
      return;
    } finally {
      if (mounted) setState(() => _busy.remove(key));
    }
    if (mounted) {
      unawaited(_board.reloadAttention(_board.machine(need.machineId)));
    }
  }

  Future<void> _decide(
    String machineId,
    needs.ConfirmAct act, {
    required bool run,
  }) => widget.bridge.decideScheduleOccurrence(
    machineId: machineId,
    id: act.scheduleId,
    revision: act.revision,
    occurrenceId: act.occurrenceId,
    run: run,
  );

  Future<void> _answer(needs.Need need, String questionId, int option) => _act(
    need,
    () =>
        widget.bridge.answerQuestion(need.machineId, need.chatId!, questionId, [
          [option],
        ], const []),
    failure: "Couldn't send your answer.",
  );

  Future<void> _ask(needs.Need need, needs.ChoiceAct act) async {
    final picked = await showDashboardSheet<int>(
      context,
      label: '${need.headline} asked',
      builder: (_) => AnswerSheet(
        question: need.detail,
        options: act.options,
        optionDescriptions: act.optionDescriptions,
        other: act.other,
      ),
    );
    if (picked == null || !mounted) return;
    if (picked < 0) {
      _openChat(need.machineId, need.chatId, need.headline);
    } else {
      await _answer(need, act.questionId, picked);
    }
  }

  Future<void> _reviewAsk(needs.Need need, needs.BotAskAct ask) async {
    final machine = _board.machine(need.machineId);
    final allowed = await showDashboardSheet<bool>(
      context,
      label: need.headline,
      builder: (_) => BotAskSheet(machine: machine, need: need, ask: ask),
    );
    if (allowed != true || !mounted) return;
    final current = machine.feed?.rows.any((row) {
      final kind = row.kind;
      return kind is api.AttentionKind_BotAsk &&
          kind.askId == ask.askId &&
          kind.command == ask.command &&
          kind.commandTruncated == ask.commandTruncated &&
          kind.action == ask.action &&
          kind.scope == ask.scope;
    });
    if (current != true) return;
    await _act(
      need,
      () => widget.bridge.answerBotAsk(need.machineId, ask.askId, true),
      failure: "Couldn't send.",
    );
  }

  Future<void> _discard(needs.Need need, needs.ChangesAct act) async {
    final revision = act.revision;
    if (revision == null) return;
    final project = need.meta.isEmpty ? act.projectId : need.meta;
    final title = 'Discard changes from ${need.headline} in $project?';
    final confirmed = await showDashboardSheet<bool>(
      context,
      label: title,
      builder: (context) => Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          SheetHeading(title: title),
          SheetOptions(
            children: [
              SheetOption(
                label: 'Cancel',
                onPressed: () => Navigator.pop(context),
              ),
              SheetOption(
                label: 'Discard changes',
                onPressed: () => Navigator.pop(context, true),
              ),
            ],
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    final latest = _board.machine(need.machineId).feed?.rows.any((row) {
      final change = row.kind;
      return change is api.AttentionKind_Changes &&
          change.botId == act.botId &&
          change.projectId == act.projectId &&
          change.revision == revision;
    });
    if (latest != true) {
      _actionFailed('The copy changed. Review it again before discarding.');
      return;
    }
    final machine = _board.machine(need.machineId);
    await _act(
      need,
      () async {
        try {
          await widget.bridge.discardBotChanges(
            need.machineId,
            act.botId,
            act.projectId,
            expectedRevision: revision,
          );
        } catch (_) {
          if (mounted) unawaited(_board.reloadAttention(machine));
          rethrow;
        }
      },
      failure: "Couldn't discard the changes. Review them and try again.",
    );
  }

  Future<void> _stop(MachineBoard machine, api.RunHistoryRow run) async {
    if (_stopping != null) return;
    final latest = _board.allRuns(machine)
        .where((row) => row.runId == run.runId)
        .firstOrNull;
    if (latest == null ||
        !machine.isLive(latest) ||
        latest.state == api.RunHistoryState.cancelling) {
      return;
    }
    setState(() => _stopping = run.runId);
    try {
      await widget.bridge.stopRun(machine.summary.id, run.runId);
    } catch (_) {
      _actionFailed("Couldn't stop the run.");
    } finally {
      if (mounted) setState(() => _stopping = null);
    }
  }

  Future<void> _peek(MachineBoard machine, api.RunHistoryRow run) async {
    final choice = await showDashboardSheet<RunChoice>(
      context,
      label: run.title,
      builder: (_) => RunSheet(board: _board, machine: machine, run: run),
    );
    if (!mounted) return;
    switch (choice) {
      case RunChoice.open:
        _openChat(machine.summary.id, run.chatId, run.title);
      case RunChoice.stop:
        await _stop(machine, run);
      case null:
        break;
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final padding = MediaQuery.paddingOf(context);
    return Semantics(
      scopesRoute: true,
      namesRoute: true,
      explicitChildNodes: true,
      label: 'Dashboard',
      child: Material(
        color: colors.page,
        child: DefaultTextStyle(
          style: pdText(colors.textPrimary),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Container(
                constraints: BoxConstraints(minHeight: 46.8 + padding.top),
                padding: EdgeInsets.fromLTRB(5.4, 3.6 + padding.top, 5.4, 3.6),
                decoration: BoxDecoration(
                  border: Border(bottom: BorderSide(color: colors.border)),
                ),
                child: Row(
                  children: [
                    PdIconButton(
                      glyph: DashGlyph.back,
                      size: 18,
                      label: 'Back from dashboard',
                      onPressed: () => Navigator.pop(context),
                    ),
                    // The title centres on the screen: the back button's
                    // width balances it on the right.
                    Expanded(
                      child: Semantics(
                        header: true,
                        child: Text(
                          'Dashboard',
                          textAlign: TextAlign.center,
                          style: pdText(
                            colors.textPrimary,
                            size: 14.4,
                            weight: FontWeight.w600,
                          ),
                        ),
                      ),
                    ),
                    const SizedBox(width: touch),
                  ],
                ),
              ),
              Expanded(
                child: ListView(
                  padding: EdgeInsets.only(bottom: 21.6 + padding.bottom),
                  children: _page(context),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  _DayRows _projectDay(List<Strip> strips, double day, bool today) {
    final from = day ~/ 1000;
    final to = _view.dayAt(day, 1) ~/ 1000;
    final all = <_RunRow>[
      for (final strip in strips)
        for (final run in strip.runs)
          if (run.createdAt < to &&
              (run.settledAt == null || run.settledAt! >= from))
            (machine: strip.machine, run: run),
    ];
    api.RunHistoryRow of(_RunRow row) => row.run;
    final finished = needs.finished(all, from, to, of);
    return (
      running: today
          ? needs.running(
              all.where((row) => row.machine.isLive(row.run)).toList(),
              of,
            )
          : const <_RunRow>[],
      done: needs.groups(
        finished,
        of,
        (row) => row.machine.summary.id,
        (row) => row.machine.project(row.run.projectId),
        (row, id) => row.machine.botName(id),
      ),
      finished: finished.length,
      stopped: finished.where((row) => needs.stopped(row.run)).length,
      failed: needs.failed(all, from, to, of),
      loaded: _board.machines.every(
        (machine) => today
            ? machine.runsCurrent && machine.todayFrom == from
            : machine.history.containsKey(from),
      ),
    );
  }

  List<Widget> _page(BuildContext context) {
    final colors = KantoColors.of(context);
    final now = _board.nowSeconds;
    final v = _view;
    final shownDay = v.shownDay;
    final today = v.isToday;
    final dayName = dayLabel(v, shownDay);
    final strips = _strips ??= [
      for (final machine in _board.machines)
        (machine: machine, runs: _board.allRuns(machine)),
    ];
    if (_projectedDay != (shownDay, today)) {
      _dayRows = null;
      _projectedDay = (shownDay, today);
    }
    _shownDay = shownDay;
    _following = v.following;
    final day = _dayRows ??= _projectDay(strips, shownDay, today);
    // What runs now, whichever day the timeline shows.
    final running = needs.running(
      [
        for (final strip in strips)
          for (final run in strip.runs)
            if (strip.machine.isLive(run)) (machine: strip.machine, run: run),
      ],
      (row) => row.run,
    );
    final summary = needs.summary(
      day.running.length,
      day.finished - day.stopped,
      day.stopped,
      day.failed,
    );
    final yesterday = v.dayAt(v.now, -1) == shownDay;
    final none = today
        ? 'Nothing finished yet today'
        : yesterday
        ? 'Nothing finished yesterday'
        : 'Nothing finished on $dayName';
    _today = v.dayStart(v.now);
    final minute = now ~/ 60;
    if (_attentionMinute != minute) {
      _attentionRows = null;
      _attentionMinute = minute;
    }
    final rows = _attentionRows ??= _board.rows();
    final bodyNone = pdText(colors.textMuted, size: 11.7);
    return [
      for (final machine in _board.machines)
        if (!machine.attentionCurrent || !machine.runsCurrent)
          Padding(
            padding: const EdgeInsets.fromLTRB(gutter, 9, gutter, 0),
            child: machine.unavailable
                ? Text('${machine.label} unavailable', style: bodyNone)
                : Align(
                    alignment: Alignment.centerLeft,
                    child: LoadingSpinner(
                      'Checking ${machine.label}',
                      inline: true,
                    ),
                  ),
          ),
      if (rows.isNotEmpty) ..._needs(context, rows),
      if (running.isNotEmpty) ...[
        _Title('Running', count: '${running.length}'),
        pdCard(context, [
          for (final (index, row) in running.indexed)
            _bordered(index > 0, _running(context, row.machine, row.run)),
        ]),
      ],
      // The mock's order: Needs you, Running, then Usage above the day.
      ...usageSection(
        context,
        machines: _board.machines,
        now: now,
        today: _board.today,
        offset: _board.offsetMinutes,
        onAccount: (machine, account) => unawaited(_account(machine, account)),
        onConnect: (machine) => _push(
          () => ProviderAccountsPage(
            bridge: widget.bridge,
            machineId: machine.summary.id,
          ),
        ),
        onUsed: () => _usage(_board.machines.first.summary.id),
      ),
      Semantics(
        container: true,
        label: dayName,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: gutter),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 9),
                child: Row(
                  children: [
                    Transform.translate(
                      offset: const Offset(-9, 0),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          PdIconButton(
                            glyph: DashGlyph.left,
                            label: 'Earlier day',
                            color: colors.textMuted,
                            onPressed: v.canStepBack
                                ? () => _step(-1)
                                : null,
                          ),
                          ConstrainedBox(
                            constraints: const BoxConstraints(minWidth: 82.8),
                            child: Padding(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 1.8,
                              ),
                              child: Text(
                                dayName,
                                textAlign: TextAlign.center,
                                style: pdText(
                                  colors.textPrimary,
                                  size: 13.5,
                                  weight: FontWeight.w600,
                                ),
                              ),
                            ),
                          ),
                          PdIconButton(
                            glyph: DashGlyph.right,
                            label: 'Later day',
                            color: colors.textMuted,
                            onPressed: v.canStepForward ? () => _step(1) : null,
                          ),
                        ],
                      ),
                    ),
                    const Spacer(),
                    if (!v.following) _NowChip(onPressed: () => _go(v.goNow())),
                  ],
                ),
              ),
              if (summary.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(bottom: 3.6),
                  child: Text(
                    summary,
                    style: pdText(colors.textMuted, size: 10.8),
                  ),
                ),
              ListenableBuilder(
                listenable: _timeline,
                builder: (_, _) => PhoneTimeline(
                  view: v,
                  strips: strips,
                  onMoved: _moved,
                  onFling: _flingAt,
                  onRun: (machine, run) => unawaited(_peek(machine, run)),
                  onScheduled: (machine) {
                    if (machine.schedulesCurrent) _scheduled(machine.summary.id);
                  },
                ),
              ),
            ],
          ),
        ),
      ),
      _Title(
        today ? 'Done' : 'Done · $dayName',
        count: day.finished == 0 ? null : '${day.finished - day.stopped}',
      ),
      if (day.done.isNotEmpty)
        ..._done(context, day.done)
      else if (day.loaded)
        Padding(
          padding: const EdgeInsets.symmetric(
            horizontal: gutter,
            vertical: 3.6,
          ),
          child: Text(none, style: bodyNone),
        ),
    ];
  }

  Widget _bordered(bool border, Widget child) => border
      ? DecoratedBox(
          decoration: BoxDecoration(
            border: Border(
              top: BorderSide(color: KantoColors.of(context).border),
            ),
          ),
          child: child,
        )
      : child;

  List<Widget> _needs(BuildContext context, List<needs.Need> rows) {
    final colors = KantoColors.of(context);
    final total = rows.length;
    final markedIndex = rows.indexWhere(_marked);
    if (markedIndex >= 0 && !_scrolledToAsk) {
      if (markedIndex >= needs.fold) _showAll = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        final marked = _markedAsk.currentContext;
        if (!mounted || marked == null || _scrolledToAsk) return;
        _scrolledToAsk = true;
        unawaited(Scrollable.ensureVisible(marked, alignment: .3));
      });
    }
    final folded = !_showAll && needs.folds(total);
    final shown = folded ? rows.sublist(0, needs.fold) : rows;
    final bands = <(needs.Band, List<needs.Need>)>[];
    for (final row in shown) {
      if (bands.isNotEmpty && bands.last.$1 == row.band) {
        bands.last.$2.add(row);
      } else {
        bands.add((row.band, [row]));
      }
    }
    final headers = bands.length > 1;
    return [
      _Title('Needs you', count: '${_board.count() ?? total}'),
      Semantics(
        container: true,
        label: 'Needs you',
        child: pdCard(context, [
          for (final (band, group) in bands) ...[
            if (headers) _Band(_bandLabel(band)),
            for (final (index, need) in group.indexed)
              KeyedSubtree(
                key: ValueKey((need.machineId, need.id)),
                child: _bordered(
                  index > 0,
                  _marked(need)
                      ? ColoredBox(
                          key: _markedAsk,
                          color: colors.selected,
                          child: _row(context, need),
                        )
                      : _row(context, need),
                ),
              ),
          ],
          if (needs.folds(total))
            Semantics(
              button: true,
              expanded: _showAll,
              child: GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTap: () => setState(() => _showAll = !_showAll),
                // `.sk-more-row`: muted, on the rows' title column, the
                // chevron after the label.
                child: Container(
                  constraints: const BoxConstraints(minHeight: touch),
                  padding: const EdgeInsets.only(left: 50.4, right: gutter),
                  decoration: BoxDecoration(
                    border: Border(top: BorderSide(color: colors.border)),
                  ),
                  child: Row(
                    children: [
                      Text(
                        _showAll ? 'Show less' : 'Show all $total',
                        style: pdText(colors.textMuted, size: 13.5),
                      ),
                      const SizedBox(width: 3.6),
                      Transform.rotate(
                        angle: _showAll ? math.pi : 0,
                        child: Glyph(
                          DashGlyph.chevron,
                          size: 11.7,
                          color: colors.textMuted,
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
        ]),
      ),
    ];
  }

  String _bandLabel(needs.Band band) => switch (band) {
    needs.Band.waiting => 'Waiting',
    needs.Band.broken => 'Broken',
    needs.Band.changes => 'Changes',
    needs.Band.upkeep => 'Upkeep',
  };

  Widget _row(BuildContext context, needs.Need need) {
    final colors = KantoColors.of(context);
    final machine = _board.machine(need.machineId);
    final id = need.machineId;
    final bridge = widget.bridge;
    final busy = _busy.contains((need.machineId, need.id));
    final current = _actionCurrent(need);
    final expanded = _marked(need);
    VoidCallback? run(Future<void> Function() call, String failure) =>
        busy || !current
        ? null
        : () => unawaited(_act(need, call, failure: failure));
    void open() => _openChat(id, need.chatId, need.headline);
    final actions = <Widget>[
      ...switch (need.act) {
        final needs.BotAskAct ask => [
          PdButton(
            'Deny',
            onPressed: run(
              () => bridge.answerBotAsk(id, ask.askId, false),
              "Couldn't send.",
            ),
          ),
          PdButton(
            'Review',
            onPressed: busy || !current
                ? null
                : () => unawaited(_reviewAsk(need, ask)),
          ),
        ],
        final needs.ChoiceAct act => [
          PdButton(
            'Answer',
            onPressed: busy || !current
                ? null
                : () => unawaited(_ask(need, act)),
          ),
        ],
        needs.AnswerAct() => [PdButton('Answer', onPressed: open)],
        needs.TakeoverAct() => [
          PdButton(
            'Open',
            onPressed: need.chatId == null
                ? null
                : () => _openChat(
                    id,
                    need.chatId,
                    need.headline,
                    browser: true,
                  ),
          ),
        ],
        needs.FailedAct(:final eventId) => [
          PdButton(
            'Dismiss',
            onPressed: run(
              () => bridge.attentionDismiss(id, eventId),
              "Couldn't dismiss it.",
            ),
          ),
          PdButton('Open', onPressed: open),
        ],
        needs.ConnectorAct(:final connectionId) => [
          PdButton(
            'Reconnect',
            onPressed: run(
              () => bridge.connectorReconnect(id, connectionId),
              "Couldn't reconnect.",
            ),
          ),
        ],
        needs.BlockedAct(:final scheduleId, :final revision) => [
          PdButton(
            'Pause',
            onPressed: run(
              () => bridge.setSchedulePaused(
                machineId: id,
                id: scheduleId,
                revision: revision,
                paused: true,
              ),
              "Couldn't pause it.",
            ),
          ),
          PdButton(
            'Fix',
            onPressed: () => _scheduled(id, scheduleId: scheduleId),
          ),
        ],
        final needs.ConfirmAct act => [
          PdButton(
            'Skip',
            onPressed: run(
              () => _decide(id, act, run: false),
              "Couldn't skip it.",
            ),
          ),
          PdButton(
            'Run',
            primary: true,
            onPressed: run(
              () => _decide(id, act, run: true),
              "Couldn't run it.",
            ),
          ),
        ],
        final needs.ChangesAct act => [
          PdButton(
            'Discard',
            onPressed: busy || !current || act.revision == null
                ? null
                : () => unawaited(_discard(need, act)),
          ),
          if (need.chatId != null) PdButton('Review', onPressed: open),
          // Only a clean worktree copy merges; the machine says why when it won't.
          if (act.merge)
            PdButton(
              'Merge',
              onPressed: run(
                () async {
                  final message = await bridge.mergeBotChanges(
                    id,
                    act.botId,
                    act.projectId,
                  );
                  if (mounted &&
                      ModalRoute.of(this.context)?.isCurrent != false) {
                    showPhoneBanner(this.context, message);
                  }
                },
                "Couldn't merge the changes.",
              ),
            ),
        ],
        needs.CopyFaultAct() => [
          if (need.chatId != null) PdButton('Review', onPressed: open),
        ],
        needs.SecretAct() => [
          PdButton(
            'Replace',
            onPressed: () =>
                _push(() => SecretsPage(bridge: bridge, machineId: id)),
          ),
        ],
        needs.SignInAct() => const [],
        needs.QuotaAct() => [
          PdButton(
            'Usage',
            onPressed: () => _usage(id),
          ),
        ],
        needs.ResetAct(:final eventId) => [
          PdButton(
            'Ignore',
            onPressed: run(
              () => bridge.attentionDismiss(id, eventId),
              "Couldn't dismiss it.",
            ),
          ),
        ],
      },
    ];
    // `.need-lead`: a plain line glyph in the lead slot, red for a fault.
    Widget box(Widget child) => Center(child: child);
    final face = switch (need.actor) {
      needs.BotActor(:final id) => BotAvatar(
        seed: machine.botSeed(id),
        picture: machine.botPicture(id),
        size: 25,
        attention: need.attention,
      ),
      needs.GroupActor(:final ids) => BotCluster(
        seeds: [for (final id in ids) machine.botSeed(id)],
        size: 25,
      ),
      needs.AskActor() => box(
        Glyph(DashGlyph.chat, size: 16.2, color: colors.textSecondary),
      ),
      needs.ApprovalActor() => box(
        Glyph(DashGlyph.shield, size: 16.2, color: colors.textSecondary),
      ),
      needs.BrowserActor() => box(
        Glyph(DashGlyph.globe, size: 16.2, color: colors.textSecondary),
      ),
      needs.ErrorActor() => box(
        Glyph(DashGlyph.error, size: 16.2, color: colors.danger),
      ),
      needs.KeyActor() => box(
        Glyph(DashGlyph.key, size: 16.2, color: colors.textSecondary),
      ),
      needs.CalendarActor() => box(
        Glyph(DashGlyph.calendar, size: 16.2, color: colors.textSecondary),
      ),
      needs.ProviderActor(:final svg) => box(
        SvgPicture.string(
          svg,
          width: 18,
          height: 18,
          theme: SvgTheme(currentColor: colors.textSecondary),
        ),
      ),
    };
    final act = need.act;
    final ask = act is needs.BotAskAct ? act : null;
    final diff = need.diff;
    final line = pdText(colors.textSecondary, height: 18 / 12.6);
    // The phone row's buttons are pills on the right; with a choice the last
    // one is the main action.
    final buttons = [
      for (final (index, action) in actions.indexed)
        action is PdButton
            ? PdButton(
                action.label,
                onPressed: action.onPressed,
                semantics: action.semantics,
                pill: true,
                primary: actions.length > 1 && index == actions.length - 1,
              )
            : action,
    ];
    final where = need.meta;
    return AvatarHost(
      child: Padding(
        // The buttons are a whole touch target tall, so the padding under
        // them is less.
        padding: EdgeInsets.fromLTRB(
          gutter,
          10.8,
          gutter,
          buttons.isEmpty ? 10.8 : 8.6,
        ),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            ExcludeSemantics(
              child: SizedBox.square(dimension: 25.2, child: face),
            ),
            const SizedBox(width: 10.8),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  // `.need-head`: who, where in muted beside it, and how long
                  // it has waited at the end.
                  Row(
                    children: [
                      // Who keeps at most 70%; where takes what is left.
                      Expanded(
                        child: LayoutBuilder(
                          builder: (context, box) => Row(
                            crossAxisAlignment: CrossAxisAlignment.baseline,
                            textBaseline: TextBaseline.alphabetic,
                            children: [
                              ConstrainedBox(
                                constraints: BoxConstraints(
                                  maxWidth: where.isEmpty
                                      ? box.maxWidth
                                      : box.maxWidth * .7,
                                ),
                                child: _oneLine(
                                  ask?.bot ?? need.headline,
                                  pdText(
                                    colors.textPrimary,
                                    size: 13.5,
                                    weight: FontWeight.w500,
                                    height: 18 / 13.5,
                                  ),
                                ),
                              ),
                              if (where.isNotEmpty) ...[
                                const SizedBox(width: 7.2),
                                Flexible(
                                  child: _oneLine(
                                    where,
                                    pdText(colors.textMuted, size: 11.7),
                                  ),
                                ),
                              ],
                            ],
                          ),
                        ),
                      ),
                      if (need.showsAge) ...[
                        const SizedBox(width: 7.2),
                        ListenableBuilder(
                          listenable: _seconds,
                          builder: (_, _) => Text(
                            needs.age(need.since, _seconds.value),
                            style: pdText(colors.textMuted, size: 11.7),
                          ),
                        ),
                      ],
                    ],
                  ),
                  const SizedBox(height: 1.8),
                  if (ask != null) ...[
                    _oneLine('Wants to ${ask.action}', line),
                    if (ask.command case final String command
                        when command.isNotEmpty)
                      Container(
                        margin: const EdgeInsets.only(top: 3.6),
                        padding: const EdgeInsets.symmetric(
                          horizontal: 7.2,
                          vertical: 4.5,
                        ),
                        decoration: BoxDecoration(
                          color: colors.raised,
                          borderRadius: BorderRadius.circular(4.5),
                        ),
                        child: Text(
                          command,
                          maxLines: expanded ? null : 1,
                          overflow: expanded
                              ? TextOverflow.visible
                              : TextOverflow.ellipsis,
                          style: pdText(
                            colors.textPrimary,
                            size: 10.8,
                            mono: true,
                          ),
                        ),
                      ),
                  ] else
                    Row(
                      children: [
                        if (need.errorGlyph && need.detail.isNotEmpty) ...[
                          Glyph(DashGlyph.error, size: 12, color: colors.danger),
                          const SizedBox(width: 5.4),
                        ],
                        if (diff != null) ...[
                          Text.rich(
                            TextSpan(
                              children: [
                                TextSpan(
                                  text: '+${diff.$1}',
                                  style: TextStyle(color: colors.success),
                                ),
                                const TextSpan(text: ' '),
                                TextSpan(
                                  text: '−${diff.$2}',
                                  style: TextStyle(color: colors.danger),
                                ),
                              ],
                            ),
                            style: pdText(
                              colors.textSecondary,
                              size: 10.8,
                              weight: FontWeight.w500,
                              mono: true,
                            ),
                          ),
                          const SizedBox(width: 5.4),
                        ],
                        if (need.detail.isNotEmpty)
                          Expanded(
                            child: Text(
                              need.detail,
                              maxLines: expanded ? null : 1,
                              overflow: expanded
                                  ? TextOverflow.visible
                                  : TextOverflow.ellipsis,
                              softWrap: expanded,
                              style: line,
                            ),
                          ),
                      ],
                    ),
                  if (buttons.isNotEmpty)
                    Padding(
                      padding: const EdgeInsets.only(top: 3.2),
                      child: Row(
                        mainAxisAlignment: MainAxisAlignment.end,
                        spacing: 7.2,
                        children: buttons,
                      ),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  // The mock's Running row: the face in the tile slot, the title over one
  // meta line, then the elapsed time, a round stop button and a chevron.
  Widget _running(
    BuildContext context,
    MachineBoard machine,
    api.RunHistoryRow run,
  ) {
    final colors = KantoColors.of(context);
    final agent = run.agentId == null ? '' : machine.agentName(run.agentId!);
    final face = RunFace(machine: machine, run: run, size: 25.2, working: true);
    final meta = needs.runMeta(run, agent);
    final stopping =
        _stopping != null || run.state == api.RunHistoryState.cancelling;
    return AvatarHost(
      child: Padding(
        padding: const EdgeInsets.only(left: 10.8),
        child: Row(
          children: [
            SizedBox.square(dimension: 27, child: Center(child: face)),
            const SizedBox(width: 10.8),
            Expanded(
              child: Semantics(
                button: true,
                child: GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onTap: () =>
                      _openChat(machine.summary.id, run.chatId, run.title),
                  child: Container(
                    constraints: const BoxConstraints(minHeight: touch + 9),
                    padding: const EdgeInsets.symmetric(vertical: 9),
                    alignment: Alignment.centerLeft,
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        _oneLine(
                          run.title,
                          pdText(colors.textPrimary, weight: FontWeight.w500),
                        ),
                        if (meta.isNotEmpty) ...[
                          const SizedBox(height: .9),
                          _oneLine(meta, pdText(colors.textMuted, size: 11.7)),
                        ],
                      ],
                    ),
                  ),
                ),
              ),
            ),
            const SizedBox(width: 7.2),
            ListenableBuilder(
              listenable: _seconds,
              builder: (_, _) => Text(
                needs.shortElapsed(_seconds.value - run.createdAt),
                style: pdText(colors.textMuted, size: 11.7),
              ),
            ),
            Semantics(
              button: true,
              enabled: !stopping,
              label: 'Stop ${run.title}',
              onTap: stopping ? null : () => unawaited(_stop(machine, run)),
              excludeSemantics: true,
              child: GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTap: stopping ? null : () => unawaited(_stop(machine, run)),
                child: SizedBox.square(
                  dimension: touch,
                  child: Center(
                    child: Opacity(
                      opacity: stopping ? .5 : 1,
                      child: Container(
                        width: 28.8,
                        height: 28.8,
                        alignment: Alignment.center,
                        decoration: BoxDecoration(
                          color: colors.raised,
                          shape: BoxShape.circle,
                        ),
                        child: Container(
                          width: 9,
                          height: 9,
                          decoration: BoxDecoration(
                            color: colors.textSecondary,
                            borderRadius: BorderRadius.circular(1.8),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.only(right: 10.8),
              child: Glyph(
                DashGlyph.right,
                size: 13.5,
                color: colors.textMuted,
              ),
            ),
          ],
        ),
      ),
    );
  }

  // Done: each machine's runs as a card of rows under its own band.
  List<Widget> _done(BuildContext context, List<needs.Group<_RunRow>> cards) {
    final colors = KantoColors.of(context);
    return [
      for (final (index, group) in cards.indexed) ...[
        _Band(
          '${group.name} · ${needs.groupCounts(group)}',
          top: index == 0 ? 0 : 12.6,
          bottom: 5.4,
        ),
        pdCard(context, [
          for (final (index, row) in group.rows.indexed)
            _bordered(
              index > 0,
              KeyedSubtree(
                key: ValueKey(('done', row.machine.summary.id, row.run.runId)),
                child: _doneRow(context, colors, row.machine, row.run),
              ),
            ),
        ]),
      ],
    ];
  }

  // `.pd-row`: the run's face, its title over the report, then when it
  // settled and a chevron.
  Widget _doneRow(
    BuildContext context,
    KantoColors colors,
    MachineBoard machine,
    api.RunHistoryRow run,
  ) {
    final stopped = needs.stopped(run);
    final report = needs.report(run);
    return AvatarHost(
      child: Semantics(
        button: true,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: () => _openChat(machine.summary.id, run.chatId, run.title),
          child: Container(
            constraints: const BoxConstraints(minHeight: touch + 6.4),
            padding: const EdgeInsets.symmetric(horizontal: 10.8, vertical: 7.2),
            child: Row(
              children: [
                SizedBox.square(
                  dimension: 27,
                  child: Center(
                    child: RunFace(machine: machine, run: run, size: 25.2),
                  ),
                ),
                const SizedBox(width: 10.8),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      _oneLine(
                        run.title,
                        pdText(
                          stopped ? colors.textSecondary : colors.textPrimary,
                          weight: FontWeight.w500,
                          height: 18 / 12.6,
                        ),
                      ),
                      if (report.isNotEmpty)
                        _oneLine(
                          report,
                          pdText(
                            colors.textSecondary,
                            size: 11.7,
                            height: 16.2 / 11.7,
                          ),
                        ),
                    ],
                  ),
                ),
                const SizedBox(width: 7.2),
                Text(
                  needs.clock(
                    run.settledAt ?? run.createdAt,
                    _board.offsetMinutes,
                  ),
                  style: pdText(colors.textMuted, size: 11.7),
                ),
                const SizedBox(width: 7.2),
                Glyph(DashGlyph.right, size: 13.5, color: colors.textMuted),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

Widget _oneLine(String text, TextStyle style) => Text(
  text,
  maxLines: 1,
  softWrap: false,
  overflow: TextOverflow.ellipsis,
  style: style,
);

/// `.pd-title`: a section's title with its count beside it.
class _Title extends StatelessWidget {
  const _Title(this.title, {this.count});
  final String title;
  final String? count;
  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: const EdgeInsets.fromLTRB(gutter, 18, gutter, 7.2),
      child: Semantics(
        header: true,
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.baseline,
          textBaseline: TextBaseline.alphabetic,
          children: [
            // `.pd-title`: muted 13 px semibold, its count beside it.
            Text(
              title,
              style: pdText(
                colors.textMuted,
                size: 11.7,
                weight: FontWeight.w600,
              ),
            ),
            if (count != null) ...[
              const SizedBox(width: 7.2),
              Text(
                count!,
                style: pdText(
                  colors.textMuted,
                  size: 11.7,
                  weight: FontWeight.w500,
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

/// `.pd-band`: a small muted header over a group of rows.
class _Band extends StatelessWidget {
  const _Band(this.label, {this.top = 12.6, this.bottom = 1.8});
  final String label;
  final double top;
  final double bottom;
  @override
  Widget build(BuildContext context) => Padding(
    padding: EdgeInsets.fromLTRB(gutter, top, gutter, bottom),
    child: Semantics(
      header: true,
      child: Text(
        label,
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
        style: pdText(
          KantoColors.of(context).textMuted,
          size: 10.8,
          weight: FontWeight.w500,
        ),
      ),
    ),
  );
}

/// `.pd-now`: back to the clock, with a pulsing dot.
class _NowChip extends StatefulWidget {
  const _NowChip({required this.onPressed});
  final VoidCallback onPressed;
  @override
  State<_NowChip> createState() => _NowChipState();
}

class _NowChipState extends State<_NowChip>
    with SingleTickerProviderStateMixin {
  late final AnimationController _pulse = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 1800),
  );

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (phoneReducedMotion(context)) {
      _pulse.stop();
    } else if (!_pulse.isAnimating) {
      unawaited(_pulse.repeat());
    }
  }

  @override
  void dispose() {
    _pulse.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final accent = colors.accent;
    return Semantics(
      button: true,
      label: 'Now',
      onTap: widget.onPressed,
      excludeSemantics: true,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: widget.onPressed,
        child: SizedBox(
          height: touch,
          child: Center(
            child: Container(
              height: 27,
              padding: const EdgeInsets.fromLTRB(9, 0, 10.8, 0),
              decoration: BoxDecoration(
                color: accent.withValues(alpha: .12),
                border: Border.all(color: accent.withValues(alpha: .45)),
                borderRadius: BorderRadius.circular(13.5),
              ),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  AnimatedBuilder(
                    animation: _pulse,
                    builder: (context, _) {
                      // The ring grows to 4.5 px and fades by 70 %.
                      final t = (_pulse.value / .7).clamp(0.0, 1.0);
                      return Container(
                        width: 5.4,
                        height: 5.4,
                        decoration: BoxDecoration(
                          color: accent,
                          shape: BoxShape.circle,
                          boxShadow: [
                            BoxShadow(
                              color: accent.withValues(alpha: .5 * (1 - t)),
                              spreadRadius: 4.5 * t,
                            ),
                          ],
                        ),
                      );
                    },
                  ),
                  const SizedBox(width: 6.3),
                  Text(
                    'Now',
                    style: pdText(accent, size: 11.7, weight: FontWeight.w600),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
