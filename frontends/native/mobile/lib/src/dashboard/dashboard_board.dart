// The dashboard's data for every paired machine: what needs the person, the
// day's runs and the schedules due, earlier days as the timeline reaches them,
// and the names rows refer to. Each machine's event stream says when to read
// again; nothing polls.
import 'dart:async';

import 'package:flutter/foundation.dart';

import '../bot_avatar.dart' show faceSeed;
import '../bridge.dart';
import '../rust/api.dart' as api;
import 'needs.dart' as needs;
import 'timeline.dart';

/// Runs per page of the run history (`MAX_PAGE`); a busy day takes a few pages.
const _page = 200;
const _lookahead = 24 * 60 * 60 * 1000;

/// One machine's share of the dashboard.
class MachineBoard {
  MachineBoard(this.summary);
  final api.MachineSummary summary;

  /// Null until the first successful read.
  api.AttentionFeed? feed;
  bool connected = false;
  bool unavailable = false;
  bool _feedCurrent = false;
  bool _changesCurrent = false;
  bool get attentionCurrent => _feedCurrent && _changesCurrent;
  bool get feedCurrent => _feedCurrent;
  bool get changesCurrent => _changesCurrent;
  bool get runsCurrent => _runsCurrent;
  final _observedActiveAt = <String, int>{};
  bool _runsCurrent = false;
  final _settledPending = <String>{};
  Set<String> _activeRuns = const {};

  bool isLive(api.RunHistoryRow run) =>
      _runsCurrent && runEnd(run) == null && _activeRuns.contains(run.runId);

  double runUntil(api.RunHistoryRow run, double now) =>
      runEnd(run) ??
      (isLive(run) ? now : (_observedActiveAt[run.runId] ?? run.createdAt) * 1000.0);
  List<api.BotInfo> bots = const [];
  List<api.ProjectGroup> chats = const [];
  List<api.ProjectName> projects = const [];
  List<api.AgentChoice> agents = const [];

  /// The local midnight today's runs were read for, in unix seconds.
  int? todayFrom;
  List<api.RunHistoryRow> today = const [];
  int? _todayRequested;

  /// Earlier days' successfully read runs, by local midnight.
  final Map<int, List<api.RunHistoryRow>> history = {};

  /// Rolled-over snapshots stay visible but do not count as loaded history.
  final Map<int, List<api.RunHistoryRow>> _provisionalDays = {};
  final Set<int> _wantedDays = {};

  /// Settlements heard since each in-flight history read began.
  final _loadingDays = <int, Set<String>>{};
  List<api.RunHistoryRow>? _mergedRuns;
  List<Ghost> _schedules = const [];
  bool _schedulesCurrent = false;

  bool get schedulesCurrent => _schedulesCurrent;

  /// The accounts the Usage section shows; null until the first read.
  api.DashboardAccounts? usage;

  /// The last seven days' use, today last, and the midnight it was read for.
  List<api.UsedDay>? week;
  int? weekFor;

  Iterable<Ghost> upcoming(double now) => _schedules.where(
    (ghost) => ghost.at > now && ghost.at <= now + _lookahead,
  );

  String get label =>
      summary.label.trim().isEmpty ? 'This machine' : summary.label;

  String botName(String id) {
    for (final bot in bots) {
      if (bot.id == id) return bot.name;
    }
    return id;
  }

  String botSeed(String id) {
    for (final bot in bots) {
      if (bot.id == id) return faceSeed(bot);
    }
    return id;
  }

  String botPicture(String id) {
    for (final bot in bots) {
      if (bot.id == id) return bot.icon;
    }
    return '';
  }

  String agentName(String id) {
    for (final agent in agents) {
      if (agent.id == id) return agent.name;
    }
    return id;
  }

  /// Who ran a run: its bot, else its agent.
  String runner(api.RunHistoryRow run) => run.botId != null
      ? botName(run.botId!)
      : run.agentId == null
      ? ''
      : agentName(run.agentId!);

  /// A project's name under a directory id or a saved project id.
  String? project(String? id) {
    if (id == null) return null;
    for (final name in projects) {
      if (name.id == id) return name.name;
    }
    for (final group in chats) {
      if (group.projectId?.toString() == id) return group.title;
    }
    return null;
  }

  /// The bots in each group chat (more than one bot), by chat id.
  Map<int, List<String>> get groups => {
    for (final group in chats)
      for (final chat in group.chats)
        if (chat.botIds.length > 1) chat.id: chat.botIds,
  };

  String? chatTitle(int id) {
    for (final group in chats) {
      for (final chat in group.chats) {
        if (chat.id == id) return chat.title;
      }
    }
    return null;
  }

  needs.Names names(int now, int? offsetMinutes) {
    // The agent working in each chat, from the run it reports as active.
    final agents = <int, String>{};
    for (final group in chats) {
      for (final chat in group.chats) {
        final run = chat.runningRunId;
        if (run == null) continue;
        for (final row in today) {
          if (row.runId == run && row.agentId != null) {
            agents[chat.id] = agentName(row.agentId!);
          }
        }
      }
    }
    return needs.Names(
      bots: {for (final bot in bots) bot.id: bot.name},
      projects: {
        for (final group in chats)
          if (group.projectId != null) '${group.projectId}': group.title,
        for (final name in projects) name.id: name.name,
      },
      agents: agents,
      chats: {
        for (final group in chats)
          for (final chat in group.chats) chat.id: chat.title,
      },
      groups: groups,
      now: now,
      offsetMinutes: offsetMinutes,
    );
  }
}

enum _ReadKind {
  attention,
  chats,
  bots,
  projects,
  agents,
  today,
  schedules,
  usage,
  week,
}

class _ReadAttempt {
  Timer? retry;
}

class DashboardBoard extends ChangeNotifier {
  DashboardBoard({
    required this.bridge,
    required List<api.MachineSummary> machines,
    required this.clock,
    required this.offsetMinutes,
  }) : machines = [for (final machine in machines) MachineBoard(machine)];

  final KantoBridge bridge;
  final List<MachineBoard> machines;

  /// Milliseconds since the epoch.
  final double Function() clock;
  final int? offsetMinutes;

  final List<StreamSubscription<api.MachineUpdate>> _watches = [];
  final Map<String, Timer> _attention = {};
  final Map<String, Timer> _runs = {};
  final Map<(MachineBoard, Object), _ReadAttempt> _reads = {};
  final Map<String, Timer> _labels = {};
  final Map<String, Timer> _usage = {};
  bool _disposed = false;

  int get nowSeconds => clock() ~/ 1000;

  void start() {
    for (final machine in machines) {
      // Read even if opening the watch fails. Only its baseline makes reads live.
      if (bridge is! RustKantoBridge) {
        _baseline(machine);
      } else {
        _load(machine);
      }
      // A burst of events reads once it settles: the list after 300 ms, runs after 700 ms.
      _watches.add(
        bridge.watchMachineWithLink(machine.summary.id).listen(
          (update) {
            switch (update) {
              case api.MachineUpdate_AttentionChanged():
                _later(_attention, machine, 300, reloadAttention);
                _later(_usage, machine, 700, reloadUsage);
              case api.MachineUpdate_RunChanged():
                _later(_runs, machine, 700, _reloadAfterRunChange);
              // A bot run that ended may have left changes in its copy.
              case api.MachineUpdate_RunSettled(:final runId):
                machine._settledPending.add(runId);
                for (final settled in machine._loadingDays.values) {
                  settled.add(runId);
                }
                _later(_runs, machine, 700, _reloadAfterRunChange);
                _later(_attention, machine, 300, reloadAttention);
                _later(_usage, machine, 700, reloadUsage);
              case api.MachineUpdate_DataChanged(:final machineId, :final domain):
                if (machineId != machine.summary.id) break;
                if (domain == api.PhoneChangeDomain.all) {
                  _baseline(machine);
                } else if (domain == api.PhoneChangeDomain.sidebar) {
                  _later(_labels, machine, 300, _names);
                  _later(_attention, machine, 300, reloadAttention);
                }
              case api.MachineUpdate_Reconnecting() || api.MachineUpdate_Ended():
                _disconnected(machine);
              case api.MachineUpdate_WorkersChanged():
                break;
            }
          },
          onError: (Object _) => _disconnected(machine),
          onDone: () => _disconnected(machine),
        ),
      );
    }
  }

  void _baseline(MachineBoard machine) {
    machine.connected = true;
    machine.unavailable = false;
    machine._settledPending.clear();
    _load(machine);
  }

  void _load(MachineBoard machine) {
    unawaited(_names(machine));
    unawaited(reloadAttention(machine));
    unawaited(_refreshRuns(machine));
    unawaited(reloadUsage(machine));
  }

  void _disconnected(MachineBoard machine) {
    if (_disposed || machine.unavailable) return;
    final wasConnected = machine.connected;
    machine.connected = false;
    machine.unavailable = true;
    machine._feedCurrent = false;
    machine._changesCurrent = false;
    machine._runsCurrent = false;
    machine._schedulesCurrent = false;
    for (final timers in [_attention, _runs, _labels, _usage]) {
      timers.remove(machine.summary.id)?.cancel();
    }
    // Initial snapshot reads do not depend on the watch and may still succeed.
    if (wasConnected) {
      for (final key in _reads.keys.where((key) => key.$1 == machine).toList()) {
        _reads.remove(key)?.retry?.cancel();
      }
      machine._loadingDays.clear();
    }
    _changed();
  }

  void _later(
    Map<String, Timer> timers,
    MachineBoard machine,
    int ms,
    Future<void> Function(MachineBoard) load,
  ) {
    if (!machine.connected) return;
    final id = machine.summary.id;
    timers.remove(id)?.cancel();
    timers[id] = Timer(Duration(milliseconds: ms), () {
      timers.remove(id);
      unawaited(load(machine));
    });
  }

  @override
  void dispose() {
    _disposed = true;
    for (final watch in _watches) {
      unawaited(watch.cancel());
    }
    for (final timer in [
      ..._attention.values,
      ..._runs.values,
      ..._labels.values,
      ..._usage.values,
    ]) {
      timer.cancel();
    }
    for (final read in _reads.values) {
      read.retry?.cancel();
    }
    _reads.clear();
    super.dispose();
  }

  void _changed() {
    if (!_disposed) notifyListeners();
  }

  /// Retry only after a failed read. A newer request for the same resource
  /// cancels the retry and owns its result, even if the old call is in flight.
  Future<void> _read<T>(
    (MachineBoard, Object) key,
    Future<T> Function() load,
    void Function(T) apply, {
    bool Function()? stillWanted,
  }) {
    if (_disposed) return Future.value();
    _reads[key]?.retry?.cancel();
    final read = _reads[key] = _ReadAttempt();
    bool current() => _reads[key] == read && (stillWanted?.call() ?? true);

    Future<void> attempt(int seconds) async {
      if (!current()) return;
      final T result;
      try {
        result = await load();
      } catch (_) {
        if (current()) {
          read.retry = Timer(
            Duration(seconds: seconds),
            () => unawaited(attempt(seconds >= 15 ? 30 : seconds * 2)),
          );
        }
        return;
      }
      if (!current()) return;
      _reads.remove(key);
      apply(result);
      _changed();
    }

    return attempt(1);
  }

  /// Bots, projects and agents: what rows name.
  Future<void> _names(MachineBoard machine) async {
    final id = machine.summary.id;
    await Future.wait<void>([
      _read(
        (machine, _ReadKind.bots),
        () => bridge.listBots(id),
        (bots) => machine.bots = bots,
      ),
      _read(
        (machine, _ReadKind.projects),
        () => bridge.projectNames(id),
        (projects) => machine.projects = projects,
      ),
      _read(
        (machine, _ReadKind.agents),
        () => bridge.agents(id),
        (agents) => machine.agents = agents,
      ),
    ]);
  }

  /// Read again after acting on a row; each resource retries independently.
  Future<void> reloadAttention(MachineBoard machine) async {
    final id = machine.summary.id;
    await Future.wait<void>([
      _read((machine, _ReadKind.attention), () => bridge.attentionList(id), (
        feed,
      ) {
        machine.feed = feed;
        machine._feedCurrent = machine.connected;
        machine._changesCurrent = machine.connected;
      }),
      _read(
        (machine, _ReadKind.chats),
        () => bridge.listChats(id),
        (chats) => machine.chats = chats,
      ),
    ]);
  }

  Future<void> _reloadSchedules(MachineBoard machine) => _read(
    (machine, _ReadKind.schedules),
    () async {
      final schedules = <api.ScheduleRow>[];
      String? after;
      do {
        final page = await bridge.schedulesList(machine.summary.id, after: after);
        final next = page.nextAfter;
        if (next != null && after != null && next.compareTo(after) <= 0) {
          throw StateError('The schedule list did not advance.');
        }
        schedules.addAll(page.schedules);
        after = next;
      } while (after != null);
      return schedules;
    },
    (schedules) {
      machine._schedulesCurrent = machine.connected;
      machine._schedules = [
        for (final schedule in schedules)
          if (!schedule.paused && schedule.nextAt != null)
            Ghost(
              id: schedule.id,
              title: schedule.name,
              bot: schedule.botId,
              at: schedule.nextAt! * 1000.0,
            ),
      ]..sort((a, b) => a.at.compareTo(b.at));
    },
  );

  /// The accounts, and the week ending today. A failed read keeps what shows.
  Future<void> reloadUsage(MachineBoard machine) {
    final today = _today;
    final starts = [
      for (var day = -6; day <= 0; day++) localDay(today, day, offsetMinutes),
    ];
    final offset =
        offsetMinutes ??
        DateTime.fromMillisecondsSinceEpoch(
          clock().toInt(),
        ).timeZoneOffset.inMinutes;
    return Future.wait([
      _read(
        (machine, _ReadKind.usage),
        () => bridge.dashboardAccounts(machine.summary.id),
        (usage) => machine.usage = usage,
      ),
      _read(
        (machine, _ReadKind.week),
        () => bridge.usedDays(
          machineId: machine.summary.id,
          starts: starts,
          now: nowSeconds,
          utcOffsetMinutes: offset,
        ),
        (days) {
          machine.week = days;
          machine.weekFor = today;
        },
        stillWanted: () => today == _today,
      ),
    ]);
  }

  Future<void> _reloadAfterRunChange(MachineBoard machine) {
    final settled = machine._settledPending.toSet();
    machine._settledPending.clear();
    return _refreshRuns(machine, settled: settled);
  }

  Future<void> _refreshRuns(MachineBoard machine, {Set<String>? settled}) async {
    final today = _today;
    final days = [
      for (final day in machine._wantedDays)
        if (day != today && _needsDayRefresh(machine, day, settled)) day,
    ];
    await Future.wait<void>([
      reloadRuns(machine),
      _reloadSchedules(machine),
      for (final day in days)
        if (day != machine.todayFrom || !_reads.containsKey((machine, day)))
          _loadDay(machine, day),
    ]);
  }

  bool _needsDayRefresh(MachineBoard machine, int day, Set<String>? settled) {
    final runs = machine.history[day] ?? machine._provisionalDays[day];
    if (settled == null && !machine.history.containsKey(day)) return true;
    return runs?.any(
          (run) =>
              runEnd(run) == null && (settled?.contains(run.runId) ?? true),
        ) ??
        false;
  }

  int get _today => needs.dayStart(nowSeconds, offsetMinutes);

  /// Local midnight today, in unix seconds.
  int get today => _today;

  Future<void> reloadRuns(MachineBoard machine) {
    final from = _today;
    final previous = machine.todayFrom;
    if (machine.connected && previous != null && previous != from) {
      if (!machine.history.containsKey(previous)) {
        machine._provisionalDays.putIfAbsent(previous, () => machine.today);
      }
      machine._wantedDays.add(previous);
      if (!machine.history.containsKey(previous) &&
          !_reads.containsKey((machine, previous))) {
        unawaited(_loadDay(machine, previous));
      }
    }
    machine._todayRequested = from;
    return _read(
      (machine, _ReadKind.today),
      () => _dayRuns(machine.summary.id, from),
      (runs) {
        final finished = _knownFinished(machine);
        machine.today = [
          for (final run in runs)
            if (runEnd(run) == null) finished[run.runId] ?? run else run,
        ];
        machine.todayFrom = from;
        machine._runsCurrent = machine.connected;
        machine._activeRuns = {
          for (final run in machine.today)
            if (runEnd(run) == null) run.runId,
        };
        _observeRuns(machine, machine.today);
      },
      stillWanted: () => from == _today,
    );
  }

  Map<String, api.RunHistoryRow> _knownFinished(MachineBoard machine) => {
    for (final run in allRuns(machine))
      if (runEnd(run) != null) run.runId: run,
  };

  void _observeRuns(MachineBoard machine, List<api.RunHistoryRow> runs) {
    final now = nowSeconds;
    final finished = <String, api.RunHistoryRow>{};
    for (final run in runs) {
      if (runEnd(run) == null) {
        machine._observedActiveAt[run.runId] = now;
      } else {
        machine._observedActiveAt.remove(run.runId);
        finished[run.runId] = run;
      }
    }
    if (finished.isNotEmpty) {
      List<api.RunHistoryRow> updated(List<api.RunHistoryRow> rows) =>
          rows.any((run) => runEnd(run) == null && finished.containsKey(run.runId))
          ? [for (final run in rows) finished[run.runId] ?? run]
          : rows;
      machine.today = updated(machine.today);
      for (final days in [machine.history, machine._provisionalDays]) {
        days.updateAll((_, rows) => updated(rows));
      }
    }
    machine._mergedRuns = null;
  }

  Future<List<api.RunHistoryRow>> _dayRuns(String machineId, int from) async {
    final runs = <api.RunHistoryRow>[];
    int? before;
    final to = localDay(from, 1, offsetMinutes);
    do {
      final page = await bridge.runsList(
        machineId,
        from: from,
        to: to,
        before: before,
        limit: _page,
      );
      runs.addAll(page.runs);
      before = page.nextBefore;
    } while (before != null);
    return runs;
  }

  Future<void> _loadDay(MachineBoard machine, int day) => _read(
    (machine, day),
    () {
      machine._loadingDays[day] = {};
      return _dayRuns(machine.summary.id, day);
    },
    (runs) {
      final settled = machine._loadingDays.remove(day)!;
      final finished = _knownFinished(machine);
      if (runs.any(
        (run) =>
            runEnd(run) == null &&
            settled.contains(run.runId) &&
            !finished.containsKey(run.runId),
      )) {
        // This request could have captured an active run before it settled.
        unawaited(_loadDay(machine, day));
        return;
      }
      machine.history[day] = [
        for (final run in runs)
          runEnd(run) == null ? finished[run.runId] ?? run : run,
      ];
      machine._provisionalDays.remove(day);
      _observeRuns(machine, machine.history[day]!);
    },
  );

  /// Reads the earlier local days reached by the timeline.
  void loadDays(List<int> days) {
    for (final machine in machines) {
      for (final day in days) {
        machine._wantedDays.add(day);
        if (!machine.history.containsKey(day) &&
            !_reads.containsKey((machine, day))) {
          unawaited(_loadDay(machine, day));
        }
      }
    }
  }

  /// When today's runs were read for an earlier midnight, the day turned: read again.
  void checkDay() {
    final from = _today;
    for (final machine in machines) {
      if (machine.connected && machine._todayRequested != from) {
        unawaited(reloadRuns(machine));
        unawaited(_reloadSchedules(machine));
      }
      if (machine.connected && machine.weekFor != from) {
        unawaited(reloadUsage(machine));
      }
    }
  }

  MachineBoard machine(String id) =>
      machines.firstWhere((machine) => machine.summary.id == id);

  /// Every row in list order across machines.
  List<needs.Need> rows() {
    final now = nowSeconds;
    final rows = [
      for (final machine in machines)
        if (machine.feed != null)
          ...needs.needs(
            machine.summary.id,
            machine.feed!,
            machine.names(now, offsetMinutes),
          ),
    ]..sort(needs.compareNeeds);
    return rows;
  }

  /// Counts only current lists, including their waiting copies.
  int? count() {
    var known = false;
    var count = 0;
    for (final machine in machines) {
      final feed = machine.feed;
      if (feed == null || !machine.feedCurrent) continue;
      known = true;
      count += feed.count;
    }
    return known ? count : null;
  }

  /// A machine's runs as the timeline knows them: today's, then earlier days'.
  List<api.RunHistoryRow> allRuns(MachineBoard machine) =>
      machine._mergedRuns ??= merged(
        machine.history.containsKey(machine.todayFrom) ? const [] : machine.today,
        {...machine._provisionalDays, ...machine.history},
      );
}
