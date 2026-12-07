import 'package:flutter/material.dart';

import '../bridge.dart';
import '../chat/pending_sends.dart';
import '../mock_icons.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_shell.dart';
import 'schedule_editor.dart';
import 'schedule_page.dart';
import 'schedule_row.dart';
import 'schedule_time.dart';
import 'settings_widgets.dart';

/// What the Scheduled list reads: every schedule, and the bots and projects
/// its rows name.
typedef ScheduledData = ({
  List<api.ScheduleRow> schedules,
  List<api.BotInfo> bots,
  List<api.ProjectChoice> projects,
});

/// Reads a machine's schedules with the bots and projects they name. A face or
/// a project name that can't be read leaves the row without it.
Future<ScheduledData> readScheduled(KantoBridge bridge, String machineId) async {
  final schedules = await allSchedules(bridge, machineId);
  Future<List<T>> quiet<T>(Future<List<T>> Function() read) async {
    try {
      return await read();
    } on Object {
      return <T>[];
    }
  }

  return (
    schedules: schedules,
    bots: await quiet(() => bridge.listBots(machineId)),
    projects: await quiet(() => bridge.projects(machineId)),
  );
}

/// The bot a schedule runs as, when it is one you have.
api.BotInfo? scheduleBot(ScheduledData data, api.ScheduleRow row) =>
    data.bots.where((bot) => bot.id == row.botId).firstOrNull;

/// The project's name, or null for none or one that is gone.
String? scheduleProject(ScheduledData data, api.ScheduleRow row) => data
    .projects
    .where((p) => p.projectId != null && p.projectId == row.projectId)
    .firstOrNull
    ?.label;

/// One machine's schedules, as Scheduled lists them.
typedef MachineSchedules = ({api.MachineSummary machine, ScheduledData data});

/// Every paired machine's schedules, the chosen machine's included even when
/// it isn't paired. A machine that can't be read is left out; when none can be
/// read the read fails, so it is tried again.
Future<List<MachineSchedules>> readAllScheduled(
  KantoBridge bridge,
  String? chosen,
) async {
  var machines = <api.MachineSummary>[];
  try {
    machines = [...await bridge.pairedMachines()];
  } on Object {
    // The chosen machine still lists.
  }
  if (chosen != null && !machines.any((machine) => machine.id == chosen)) {
    machines.insert(
      0,
      api.MachineSummary(id: chosen, label: chosen, isDefault: false),
    );
  }
  final reads = await Future.wait([
    for (final machine in machines)
      readScheduled(
        bridge,
        machine.id,
      ).then<ScheduledData?>((data) => data, onError: (Object _) => null),
  ]);
  if (machines.isNotEmpty && reads.every((data) => data == null)) {
    throw StateError("Couldn't read schedules.");
  }
  return [
    for (final (index, machine) in machines.indexed)
      if (reads[index] case final data?) (machine: machine, data: data),
  ];
}

/// Every machine's schedules in one card per day (Today, Tomorrow, Later,
/// then After an event and Off), soonest first, ending in Add schedule. With
/// several machines each card keeps one machine's rows, headed
/// "Today · Research VPS".
class ScheduledPage extends StatefulWidget {
  const ScheduledPage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.pendingSends,
    this.openId,
  });

  final KantoBridge bridge;
  final PendingSends pendingSends;

  /// The chosen machine: new schedules go to it, and [openId] is its. Null
  /// when none is chosen.
  final String? machineId;

  /// A schedule on the chosen machine to open on arrival, such as a
  /// Dashboard row's.
  final String? openId;

  @override
  State<ScheduledPage> createState() => _ScheduledPageState();
}

class _ScheduledPageState extends State<ScheduledPage> {
  final _data = SettingsRead<List<MachineSchedules>>();
  final _feedback = PhoneSettingsFeedback();
  int _resource = 0;

  /// Schedules whose switch change is saving, as machine/id.
  final _turning = <String>{};
  bool _linkOpened = false;

  @override
  void initState() {
    super.initState();
    _reload();
  }

  @override
  void didUpdateWidget(ScheduledPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _resource++;
      _turning.clear();
      _feedback.clear();
      _data.cancel(clear: true);
      _reload();
    }
  }

  @override
  void dispose() {
    _feedback.clear();
    _data.cancel();
    super.dispose();
  }

  Future<void> _reload() async {
    final bridge = widget.bridge;
    final chosen = widget.machineId;
    await _data.load(() => readAllScheduled(bridge, chosen), () {
      setState(() {});
      _openLink();
    });
  }

  /// A link opens its schedule's page once, when the list first has it.
  void _openLink() {
    final id = widget.openId;
    final entry = _data.value
        ?.where((entry) => entry.machine.id == widget.machineId)
        .firstOrNull;
    final row = entry?.data.schedules.where((row) => row.id == id).firstOrNull;
    if (_linkOpened || entry == null || row == null) return;
    _linkOpened = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _open(entry, row);
    });
  }

  Future<void> _turn(String machineId, api.ScheduleRow row, bool on) async {
    final key = '$machineId/${row.id}';
    if (_turning.contains(key)) return;
    // A schedule its machine can't run says why instead of turning on.
    if (row.supportReason case final reason? when on) {
      _feedback.begin(context)(reason);
      return;
    }
    final resource = _resource;
    final finish = _feedback.begin(context);
    setState(() => _turning.add(key));
    try {
      await widget.bridge.setSchedulePaused(
        machineId: machineId,
        id: row.id,
        revision: row.revision,
        paused: !on,
      );
    } on Object {
      if (mounted && resource == _resource) {
        finish(
          on ? "Couldn't resume the schedule." : "Couldn't pause the schedule.",
        );
      }
    }
    if (!mounted || resource != _resource) return;
    await _reload();
    if (mounted && resource == _resource) {
      setState(() => _turning.remove(key));
    }
  }

  Future<void> _open(MachineSchedules entry, api.ScheduleRow row) async {
    final resource = _resource;
    _feedback.clear();
    final note = await Navigator.of(context).push<String>(
      MaterialPageRoute(
        builder: (_) => SchedulePage(
          bridge: widget.bridge,
          machineId: entry.machine.id,
          schedule: row,
          data: entry.data,
          pendingSends: widget.pendingSends,
        ),
      ),
    );
    if (!mounted || resource != _resource) return;
    // Such as "Deleted Morning summary." after a delete.
    if (note != null) _feedback.begin(context)(note);
    await _reload();
  }

  Future<void> _add() async {
    final machineId = widget.machineId;
    if (machineId == null) return;
    final resource = _resource;
    _feedback.clear();
    final saved = await Navigator.of(context).push<bool>(
      MaterialPageRoute(
        builder: (_) =>
            ScheduleEditor(bridge: widget.bridge, machineId: machineId),
      ),
    );
    if (saved == true && mounted && resource == _resource) await _reload();
  }

  @override
  Widget build(BuildContext context) {
    final entries = _data.value;
    final now = DateTime.now();
    final groups =
        <(MachineSchedules, ScheduleGroup, List<api.ScheduleRow>)>[];
    for (final entry in entries ?? const <MachineSchedules>[]) {
      final schedules = entry.data.schedules;
      final definitions = {
        for (final row in schedules) row.id: scheduleDefinitionOf(row),
      };
      int? next(api.ScheduleRow row) =>
          row.paused || scheduleIsEvent(definitions[row.id]!)
          ? null
          : row.nextAt;
      // On first, then by next run; a schedule with no next run goes last.
      final sorted = [...schedules]
        ..sort((a, b) {
          if (a.paused != b.paused) return a.paused ? 1 : -1;
          final left = next(a), right = next(b);
          if (left == null || right == null) {
            return (left == null ? 1 : 0) - (right == null ? 1 : 0);
          }
          return left.compareTo(right);
        });
      for (final group in ScheduleGroup.values) {
        final rows = [
          for (final row in sorted)
            if (scheduleGroupOf(
                  row.paused,
                  definitions[row.id]!,
                  row.nextAt,
                  now,
                ) ==
                group)
              row,
        ];
        if (rows.isNotEmpty) groups.add((entry, group, rows));
      }
    }
    final machines = {for (final (entry, _, _) in groups) entry.machine.id};
    final machineId = widget.machineId;
    final add = PhoneAddRow(label: 'Add schedule', onTap: _add);
    return Scaffold(
      backgroundColor: focusSettingsBackground(context),
      appBar: PhoneSettingsHeader(
        title: 'Scheduled',
        backTooltip: 'Back to chat',
        referenceStyle: true,
        actions: [
          if (machineId != null)
            IconButton(
              tooltip: 'Add schedule',
              icon: const MockIcon('plus', size: 20),
              onPressed: _add,
            ),
        ],
      ),
      body: SafeArea(
        child: RefreshIndicator(
          onRefresh: _reload,
          child: ListView(
            physics: const AlwaysScrollableScrollPhysics(),
            padding: const EdgeInsets.fromLTRB(16, 16, 16, 32),
            children: [
              if (entries == null)
                const SizedBox.shrink()
              else if (groups.isEmpty && machineId == null)
                const SettingsNote('No machine is chosen.')
              else if (groups.isEmpty)
                PhoneSettingsCard(
                  iconRows: true,
                  children: [
                    const PhoneEmptyLine('Nothing scheduled yet'),
                    add,
                  ],
                )
              else
                for (final (index, (entry, group, rows)) in groups.indexed)
                  PhoneSettingsSection(
                    referenceStyle: true,
                    title: machines.length > 1
                        ? '${group.label} · ${entry.machine.label}'
                        : group.label,
                    count: rows.length,
                    bottomSpacing: 18,
                    child: PhoneSettingsCard(
                      iconRows: true,
                      children: [
                        for (final row in rows)
                          ScheduleListRow(
                            row: row,
                            bot: scheduleBot(entry.data, row),
                            project: scheduleProject(entry.data, row),
                            now: now,
                            onOpen: () => _open(entry, row),
                            onTurn:
                                _turning.contains(
                                  '${entry.machine.id}/${row.id}',
                                )
                                ? null
                                : (on) => _turn(entry.machine.id, row, on),
                          ),
                        if (index == groups.length - 1 && machineId != null)
                          add,
                      ],
                    ),
                  ),
            ],
          ),
        ),
      ),
    );
  }
}
