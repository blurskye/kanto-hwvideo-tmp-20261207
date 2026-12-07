import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';

import 'focus_settings_dialog.dart' show focusSettingsBackground;

import '../bridge.dart';
import '../color_tokens.dart';
import '../composer/choice_page.dart' show ChoiceItem;
import '../composer/model_choice_sheet.dart' show showChoiceSheet;
import '../phone_banner.dart';
import '../rust/api.dart' as api;
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'schedule_parts.dart';
import 'schedule_time.dart';
import 'settings_widgets.dart';

/// How often a schedule repeats, in the mock's words.
enum _Repeat {
  everyDay('Every day'),
  weekdays('Weekdays'),
  someDays('Some days'),
  once('Once');

  const _Repeat(this.label);
  final String label;
}

/// The limits' ladders: counts for model and tool calls, seconds for time.
const _counts = [
  ...[1, 2, 3, 4, 5, 6, 8, 10, 12, 16, 20, 24, 32, 40, 48, 64],
  ...[80, 100, 128, 200, 256],
];
const _seconds = [30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 14400];

/// The limits as the contract names them, with the mock's labels.
const _limitKeys = [
  ('model_attempts', 'Model calls'),
  ('tool_calls', 'Tool calls'),
  ('parallel_workers', 'Agents at once'),
  ('elapsed_seconds', 'Time limit'),
];

/// "30 s", "5 min", "1 h", "1 h 30 min".
String _duration(int seconds) => seconds < 60
    ? '$seconds s'
    : seconds < 3600
    ? '${(seconds / 60).round()} min'
    : seconds % 3600 != 0
    ? '${seconds ~/ 3600} h ${(seconds % 3600 / 60).round()} min'
    : '${seconds ~/ 3600} h';

const _accessIcons = {
  api.AccessChoice.readOnly: 'eye',
  api.AccessChoice.workspaceWrite: 'edit',
  api.AccessChoice.autoReview: 'shield-check',
  api.AccessChoice.fullAccess: 'bolt',
};

/// What the form chooses from: the schedule's id, the model form, pools,
/// bots, agents, projects, the chats a schedule can post in and the saved
/// workflows an After an event schedule runs.
typedef _ScheduleChoices = ({
  String id,
  Map<String, dynamic> form,
  List<api.PoolRow> pools,
  List<api.BotInfo> bots,
  List<api.AgentChoice> agents,
  List<api.ProjectChoice> projects,
  List<api.ChatSummary> chats,
  List<api.ScheduleWorkflowRow> workflows,
});

/// One model the form offers: what it saves, the row's words and the sheet's.
typedef _Model = ({
  Map<String, dynamic>? selection,
  String row,
  String name,
  String? detail,
});

/// A schedule's form, as the mock's cards: picker rows, segments, steppers
/// and the time sheet. A new one ([schedule] null) is its own page with
/// Create. A saved one sits in the schedule page's Settings tab and saves as
/// you go: choices at once, typing and the time wheels after a pause.
class ScheduleEditor extends StatefulWidget {
  const ScheduleEditor({
    super.key,
    required this.bridge,
    required this.machineId,
    this.schedule,
    this.botId,
    this.onSaved,
  });

  final KantoBridge bridge;
  final String machineId;

  /// The saved schedule this form edits, or null for a new one.
  final api.ScheduleRow? schedule;

  /// A new schedule's bot, when a bot's page asked for one.
  final String? botId;

  /// After each save, with the schedule as the machine saved it.
  final ValueChanged<api.ScheduleRow>? onSaved;

  @override
  State<ScheduleEditor> createState() => ScheduleEditorState();
}

class ScheduleEditorState extends State<ScheduleEditor> {
  static const _typingPause = Duration(milliseconds: 600);
  static const _poolPages = 32;

  final _taskSection = GlobalKey();
  final _runsSection = GlobalKey();
  final _whenSection = GlobalKey();
  final _name = TextEditingController();
  final _prompt = TextEditingController();
  final _choices = SettingsRead<_ScheduleChoices>();
  final _feedback = PhoneSettingsFeedback();
  late final api.ScheduleZones _zones = widget.bridge.scheduleTimeZones();

  /// A new schedule runs in this phone's own zone.
  late String _zone = _zones.local ?? 'UTC';
  int _hour = 9;
  int _minute = 0;

  /// A Once schedule's day, at local midnight.
  DateTime? _day;

  /// The mock's starting limits: model calls, tool calls, agents at once and
  /// the time limit in seconds.
  List<int> _limits = const [8, 16, 2, 300];
  int _resource = 0;
  String? _project;
  String? _bot;
  String? _agent;
  String? _model;

  /// The chat each run posts in, by id; null for a new chat each run.
  String? _target;
  _Repeat _repeat = _Repeat.everyDay;

  /// The event the schedule starts after; null on a clock.
  String? _event;

  /// The saved workflow an After an event schedule runs, as the contract
  /// pins it: {reference: {id, revision}, args}.
  Map<String, dynamic>? _workflow;

  /// Days of the week for Some days, 0 for Sunday as the mock counts them.
  Set<int> _days = {};
  String _overlap = 'skip_while_active';
  String _missed = 'skip';
  bool _askEachTime = true;
  late api.AccessOption _access = widget.bridge.accessOption(
    api.AccessChoice.workspaceWrite,
  );
  bool _paused = true;
  bool _saving = false;

  /// Create was tried, so what is missing shows.
  bool _tried = false;
  bool _skippedTime = false;

  /// The saved definition, kept whole so what the form doesn't show saves
  /// back unchanged.
  Map<String, dynamic>? _saved;

  /// The saved model's key, whose selection is kept while it isn't listed.
  String? _savedModel;

  /// A saved Once time stays as saved until its day, time or zone is edited.
  bool _onceTouched = false;

  /// What the machine last saved, as this form writes it.
  String? _baseline;
  late int _revision = widget.schedule?.revision ?? 0;
  Timer? _typing;
  Completer<void>? _inFlight;
  bool _saveAgain = false;

  bool get _editing => widget.schedule != null;

  /// The revision the next change of this schedule expects.
  int get revision => _revision;

  @override
  void initState() {
    super.initState();
    if (widget.schedule case final schedule?) {
      try {
        _fill(jsonDecode(schedule.definition) as Map<String, dynamic>);
      } on Object {
        _saved = null;
      }
      _baseline = _encoded();
    } else {
      _bot = widget.botId;
    }
    _load();
  }

  @override
  void didUpdateWidget(ScheduleEditor oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _resource++;
      _choices.cancel(clear: true);
      _saving = false;
      _tried = _skippedTime = false;
      _load();
    }
  }

  /// Puts a saved definition into the form.
  void _fill(Map<String, dynamic> definition) {
    _saved = definition;
    _name.text = '${definition['name'] ?? ''}';
    _prompt.text = '${definition['prompt'] ?? ''}';
    _project = definition['project_directory_id'] as String?;
    _bot = definition['bot_id'] as String?;
    _agent = definition['agent_id'] as String?;
    _target = definition['target_chat_id']?.toString();
    _workflow = (definition['workflow'] as Map?)?.cast<String, dynamic>();
    final selection = definition['selection'] as Map?;
    if (selection?['kind'] == 'pool') {
      _model = '${selection!['pool_id']}/${selection['alias_id']}';
    } else if (selection != null) {
      _model = '${selection['account_id']}\n${selection['model_id']}';
    }
    _savedModel = _model;
    final timing = (definition['timing'] as Map?) ?? const {};
    if (timing['timezone'] case final String zone) _zone = zone;
    if (timing['hour'] case final int hour) _hour = hour;
    if (timing['minute'] case final int minute) _minute = minute;
    switch (timing['kind']) {
      case 'after_project_work':
        _event = scheduleEventOf(definition);
      case 'once':
        _repeat = _Repeat.once;
        if (timing['at'] case final int at) {
          final local = DateTime.fromMillisecondsSinceEpoch(at * 1000);
          _day = DateTime(local.year, local.month, local.day);
          _hour = local.hour;
          _minute = local.minute;
        }
      case 'weekly':
        final days = ((timing['days'] as List?) ?? const []).cast<String>();
        _days = {
          for (final (index, (day, _)) in scheduleWeekdays.indexed)
            if (days.contains(day)) index,
        };
        _repeat = _days.length == 7
            ? _Repeat.everyDay
            : _days.length == 5 && {1, 2, 3, 4, 5}.containsAll(_days)
            ? _Repeat.weekdays
            : _Repeat.someDays;
      default:
        _repeat = _Repeat.everyDay;
    }
    _overlap = '${definition['overlap'] ?? 'skip_while_active'}';
    _missed = '${(definition['missed'] as Map?)?['kind'] ?? 'skip'}';
    _askEachTime = definition['approval'] != 'run_by_itself';
    _access =
        widget.bridge.accessOptions
            .where((option) => option.value == definition['access_scope'])
            .firstOrNull ??
        _access;
    _paused = definition['paused'] == true;
    final limits = (definition['limits'] as Map?) ?? const {};
    _limits = [
      for (final (index, (key, _)) in _limitKeys.indexed)
        limits[key] is int ? limits[key] as int : _limits[index],
    ];
  }

  Future<List<T>> _quiet<T>(Future<List<T>> Function() read) async {
    try {
      return await read();
    } on Object {
      return <T>[];
    }
  }

  /// Every pool page, so a pool alias is one more row in the model sheet.
  Future<List<api.PoolRow>> _allPools() async {
    final pools = <api.PoolRow>[];
    String? after;
    for (var page = 0; page < _poolPages; page++) {
      final next = await widget.bridge.poolRows(widget.machineId, after: after);
      pools.addAll(next.pools);
      if (next.nextAfter == null || next.nextAfter == after) break;
      after = next.nextAfter;
    }
    return pools;
  }

  void _load() {
    final bridge = widget.bridge;
    final machine = widget.machineId;
    final id = widget.schedule?.id;
    _choices.load(
      () async => (
        id: id ?? await bridge.newScheduleId(machine),
        form:
            jsonDecode(await bridge.poolForm(machine)) as Map<String, dynamic>,
        pools: await _quiet(_allPools),
        bots: await bridge.listBots(machine),
        agents: await bridge.agents(machine),
        projects: await bridge.projects(machine),
        chats: [
          for (final group in await _quiet(() => bridge.listChats(machine)))
            ...group.chats,
        ],
        workflows: await _quiet(() => bridge.scheduleWorkflows(machine)),
      ),
      () => setState(() {}),
    );
  }

  /// The models the form offers by key: pool aliases first, then each
  /// connected account's chat models, as the composer lists them.
  Map<String, _Model> _models() {
    final models = <String, _Model>{};
    final choices = _choices.value;
    for (final pool in choices?.pools ?? const <api.PoolRow>[]) {
      if (pool.retired) continue;
      for (final alias in pool.aliases) {
        models['${pool.id}/${alias.id}'] = (
          selection: {
            'kind': 'pool',
            'pool_id': pool.id,
            'alias_id': alias.id,
            'revision': pool.revision.toInt(),
          },
          row: '${pool.label} / ${alias.label}',
          name: '${pool.label} / ${alias.label}',
          detail: 'Pool',
        );
      }
    }
    for (final account in (choices?.form['accounts'] as List?) ?? const []) {
      final conversationModels = account['conversation_models'] as List;
      for (final model in account['models'] as List) {
        if (!conversationModels.contains(model['id'])) continue;
        models['${account['id']}\n${model['id']}'] = (
          selection: {
            'kind': 'direct',
            'provider_id': account['provider_id'],
            'account_id': account['id'],
            'model_id': model['id'],
          },
          row: '${model['label']} · ${account['label']}',
          name: '${model['label']}',
          detail: '${account['label']}',
        );
      }
    }
    return models;
  }

  /// The saved model while this machine doesn't list it: still the
  /// schedule's, marked Unavailable.
  _Model? _unlisted(Map<String, _Model> models) {
    final key = _savedModel;
    if (key == null || key != _model || models.containsKey(key)) return null;
    final saved = _saved?['selection'] as Map?;
    final name = '${saved?['model_id'] ?? saved?['alias_id'] ?? key}';
    return (
      selection: saved?.cast<String, dynamic>(),
      row: '$name · Unavailable',
      name: name,
      detail: 'Unavailable',
    );
  }

  /// What still stops the schedule from saving, by the part it belongs to.
  Map<String, String> _problems() => {
    if (!_editing && _name.text.trim().isEmpty) 'name': 'Enter a name.',
    if (!_editing && _prompt.text.trim().isEmpty) 'prompt': 'Enter a prompt.',
    if (_model == null) 'model': 'Choose a model.',
    if (_event != null && _workflow == null) 'workflow': 'Choose a workflow.',
    if (_event != null && _project == null) 'project': 'Choose a project.',
    if (_event == null && _repeat == _Repeat.once && _day == null)
      'date': 'Choose a day.'
    else if (_event == null && _skippedTime)
      'date': 'That time doesn’t exist in this time zone. Choose another.',
  };

  /// A new form shows what is missing once Create was tried; a saved one
  /// at once, since it saves as you go.
  bool get _showProblems => _tried || _editing;

  void _reveal(GlobalKey key) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final target = key.currentContext;
      if (target != null) Scrollable.ensureVisible(target);
    });
  }

  @override
  void dispose() {
    _typing?.cancel();
    // What was typed in the last moment still saves.
    if (_editing && _dirty && _inFlight == null) unawaited(_saveOnce());
    _choices.cancel();
    _feedback.clear();
    _name.dispose();
    _prompt.dispose();
    super.dispose();
  }

  /// A Once day and time as the machine reads it: 2026-11-03T09:00.
  String? get _onceLocal {
    final day = _day;
    if (day == null) return null;
    String two(int value) => value.toString().padLeft(2, '0');
    return '${dayKey(day)}T${two(_hour)}:${two(_minute)}';
  }

  /// The definition as the form writes it. Its timing is null while a Once
  /// time still has to be turned into an instant by the machine.
  Map<String, dynamic> _definition() {
    final saved = _saved;
    String kept(TextEditingController field, String key) =>
        field.text.trim().isEmpty && saved != null
        ? '${saved[key] ?? ''}'
        : field.text;
    final days = switch (_repeat) {
      _Repeat.weekdays => const {1, 2, 3, 4, 5},
      _Repeat.someDays => _days,
      _ => const <int>{},
    };
    final savedTiming = saved?['timing'] as Map?;
    final Object? timing;
    if (_event case final event?) {
      timing = {
        'kind': 'after_project_work',
        'outcomes': [
          scheduleEvents.firstWhere((entry) => entry.$1 == event).$2,
        ],
      };
    } else if (_repeat == _Repeat.once) {
      timing = !_onceTouched && savedTiming?['kind'] == 'once'
          ? savedTiming
          : null;
    } else {
      timing = {
        'kind': days.isEmpty ? 'daily' : 'weekly',
        if (days.isNotEmpty)
          'days': [
            for (var day = 0; day < 7; day++)
              if (days.contains(day)) scheduleWeekdays[day].$1,
          ],
        'timezone': _zone,
        'hour': _hour,
        'minute': _minute,
        'ambiguous': savedTiming?['ambiguous'] ?? 'earlier',
        'gap': savedTiming?['gap'] ?? 'skip',
      };
    }
    final models = _models();
    return {
      ...?saved,
      'name': kept(_name, 'name'),
      'prompt': kept(_prompt, 'prompt'),
      'project_directory_id': _project,
      // A workflow run never posts in an existing chat.
      'target_chat_id': _target == null || _event != null
          ? null
          : int.tryParse(_target!),
      'bot_id': _bot,
      'agent_id': _agent,
      // The saved model keeps its saved selection, so reading a page never
      // counts as a change.
      'selection': _model == null
          ? null
          : _model == _savedModel && saved?['selection'] != null
          ? saved!['selection']
          : models[_model]?.selection,
      'timing': timing,
      'workflow': _event == null ? null : _workflow,
      'approval': _askEachTime ? 'ask_each_time' : 'run_by_itself',
      'overlap': _overlap,
      'missed': {'kind': _missed},
      'access_scope': _access.value,
      'paused': _paused,
      'limits': {
        for (final (index, (key, _)) in _limitKeys.indexed)
          key: _limits[index],
      },
    };
  }

  String _encoded() => jsonEncode(_definition());
  bool get _dirty => _baseline != null && _encoded() != _baseline;

  /// Whether something typed or chosen hasn't saved yet.
  bool get dirty => _dirty;

  /// Drops what didn't save, so leaving doesn't try again.
  void discard() {
    _typing?.cancel();
    _baseline = _encoded();
  }

  /// Turns a Once day and time into the instant the machine runs it, or null
  /// when that time doesn't exist in the zone.
  Future<int?> _resolveOnce(String date, String zone) async {
    final resolved =
        jsonDecode(
              await widget.bridge.resolveScheduleTime(
                widget.machineId,
                jsonEncode({
                  'local_datetime': date,
                  'timezone': zone,
                  'ambiguous': 'earlier',
                  'gap': 'skip',
                }),
              ),
            )
            as Map<String, dynamic>;
    return resolved['at'] as int?;
  }

  Future<void> _create(String id) async {
    if (_saving) return;
    final problems = _problems();
    if (problems.isNotEmpty) {
      setState(() => _tried = true);
      _reveal(switch (problems.keys.first) {
        'name' || 'prompt' => _taskSection,
        'model' => _runsSection,
        _ => _whenSection,
      });
      return;
    }
    final resource = _resource;
    bool current() => mounted && resource == _resource;
    final definition = _definition();
    final zone = _zone;
    FocusScope.of(context).unfocus();
    setState(() => _saving = true);
    try {
      if (definition['timing'] == null) {
        final at = await _resolveOnce(_onceLocal!, zone);
        if (!current()) return;
        if (at == null) {
          setState(() {
            _saving = false;
            _tried = _skippedTime = true;
          });
          _reveal(_whenSection);
          return;
        }
        definition['timing'] = {'kind': 'once', 'at': at, 'timezone': zone};
      }
      await widget.bridge.saveSchedule(
        widget.machineId,
        jsonEncode({'id': id, 'expected_revision': 0, 'definition': definition}),
      );
      if (current()) {
        setState(() => _saving = false);
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (current()) Navigator.of(context).pop(true);
        });
      }
    } catch (_) {
      if (current() && mounted) {
        setState(() => _saving = false);
        showPhoneBanner(context, "Couldn't save the schedule.");
      }
    }
  }

  /// A choice saves at once.
  void _chose(VoidCallback change) {
    setState(change);
    if (_editing) _autosave();
  }

  /// Typing and the time wheels save after a pause, or when a field loses
  /// focus.
  void _typed() {
    setState(() {});
    if (!_editing) return;
    _typing?.cancel();
    _typing = Timer(_typingPause, _autosave);
  }

  void _flush() {
    if (!_editing || _typing?.isActive != true) return;
    _typing!.cancel();
    _autosave();
  }

  /// Saves what changed. A change made while a save is on its way saves next,
  /// against the revision that save returns.
  Future<void> _autosave() async {
    _typing?.cancel();
    if (_inFlight case final saving?) {
      _saveAgain = true;
      return saving.future;
    }
    final done = _inFlight = Completer<void>();
    try {
      do {
        _saveAgain = false;
        await _saveOnce();
      } while (_saveAgain);
    } finally {
      _inFlight = null;
      done.complete();
    }
  }

  /// Waits for a save on its way, so a change that follows uses its revision.
  Future<void> settle() async {
    _typing?.cancel();
    if (_dirty) return _autosave();
    await _inFlight?.future;
  }

  Future<void> _saveOnce() async {
    if (!_dirty) return;
    // A form that can't run yet waits; its rows say what is missing.
    if (_problems().isNotEmpty) return;
    final definition = _definition();
    if (definition['selection'] == null) return;
    final date = _onceLocal;
    final zone = _zone;
    final resource = _resource;
    try {
      final resolving = definition['timing'] == null;
      if (resolving) {
        final at = await _resolveOnce(date!, zone);
        if (at == null) {
          if (mounted && resource == _resource) {
            setState(() => _skippedTime = true);
          }
          return;
        }
        definition['timing'] = {'kind': 'once', 'at': at, 'timezone': zone};
      }
      // What the form writes once this save lands; edits made meanwhile
      // still differ from it and save next.
      final sent = jsonEncode(definition);
      final saved = await widget.bridge.saveSchedule(
        widget.machineId,
        jsonEncode({
          'id': widget.schedule!.id,
          'expected_revision': _revision,
          'definition': definition,
        }),
      );
      if (resource != _resource) return;
      _revision = saved.revision;
      if (resolving) {
        _saved = {...?_saved, 'timing': definition['timing']};
        if (_onceLocal == date && _zone == zone) {
          _onceTouched = false;
        }
      }
      _baseline = sent;
      widget.onSaved?.call(saved);
    } on Object {
      if (mounted && resource == _resource) {
        _feedback.begin(context)("Couldn't save the schedule.");
      }
    }
  }

  /// The page's Pause and Resume go through the form, so the switch and the
  /// saved schedule never disagree.
  void setOn(bool on) {
    if (widget.schedule?.supportReason case final reason? when on) {
      _feedback.begin(context)(reason);
      return;
    }
    _chose(() => _paused = !on);
  }

  void _chooseRepeat(_Repeat repeat) => _chose(() {
    if (repeat == _Repeat.once || _repeat == _Repeat.once) {
      _onceTouched = true;
      _skippedTime = false;
    }
    _repeat = repeat;
    if (repeat == _Repeat.someDays) _days = {DateTime.now().weekday % 7};
  });

  /// The last day stays on: Some days always runs on at least one.
  void _toggleDay(int day) {
    final next = {..._days};
    if (!next.remove(day)) next.add(day);
    if (next.isNotEmpty) _chose(() => _days = next);
  }

  void _chooseStart(bool event) => _chose(() {
    if (event) {
      _event ??= scheduleEvents.first.$1;
    } else {
      _event = null;
      _workflow = null;
    }
    _repeat = _Repeat.everyDay;
    _skippedTime = false;
  });

  void _openTime({bool zoneFirst = false}) => showScheduleTimeSheet(
    context: context,
    hour: _hour,
    minute: _minute,
    zone: _zone,
    zones: _zones,
    zoneFirst: zoneFirst,
    onTime: (hour, minute) {
      if (!mounted) return;
      _hour = hour;
      _minute = minute;
      _onceTouched = true;
      _skippedTime = false;
      // A Once time picked before its day runs today.
      if (_repeat == _Repeat.once && _day == null) {
        final now = DateTime.now();
        _day = DateTime(now.year, now.month, now.day);
      }
      _typed();
    },
    onZone: (zone) {
      if (!mounted) return;
      _chose(() {
        _zone = zone;
        _onceTouched = true;
        _skippedTime = false;
      });
    },
  );

  void _pick<T>(
    String title,
    List<ScheduleOption<T>> options,
    T? selected,
    ValueChanged<T> onPick, {
    bool searchable = false,
    String empty = 'No matches',
  }) {
    if (_saving) return;
    FocusScope.of(context).unfocus();
    _flush();
    showSchedulePicker<T>(
      context: context,
      title: title,
      options: options,
      selected: selected,
      searchable: searchable,
      empty: empty,
      onPick: (value) {
        if (mounted) onPick(value);
      },
    );
  }

  Future<void> _pickModel(Map<String, _Model> models, _Model? unlisted) async {
    if (_saving) return;
    FocusScope.of(context).unfocus();
    _flush();
    await showChoiceSheet<String>(
      context: context,
      title: 'Model',
      searchable: true,
      items: [
        if (unlisted != null && _model != null)
          ChoiceItem(
            value: _model!,
            label: unlisted.name,
            detail: unlisted.detail,
          ),
        for (final MapEntry(:key, :value) in models.entries)
          ChoiceItem(value: key, label: value.name, detail: value.detail),
      ],
      selected: _model,
      onPick: (key) async {
        if (mounted) _chose(() => _model = key);
      },
    );
  }

  /// A choice's label: the listed one, or the saved id marked Unavailable.
  String _named(String? value, Map<String, String> listed, String none) =>
      value == null ? none : listed[value] ?? '$value · Unavailable';

  Widget _section(String title, List<Widget> children, {Key? key}) => Padding(
    key: key,
    padding: const EdgeInsets.only(bottom: 16),
    child: PhoneSettingsSection(
      referenceStyle: true,
      title: title,
      bottomSpacing: 0,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 8,
        children: children,
      ),
    ),
  );

  Widget _card(List<Widget> children) => PhoneSettingsCard(
    dividerIndent: 0,
    dividerEndIndent: 0,
    children: children,
  );

  Widget _problem(String text) => Padding(
    padding: const EdgeInsets.only(left: 2),
    child: Semantics(
      liveRegion: true,
      child: Text(
        text,
        style: TextStyle(color: KantoColors.of(context).danger, fontSize: 12),
      ),
    ),
  );

  Widget _note(String text) => SettingsNote(text);

  /// A typed field that saves after a pause and when it loses focus.
  Widget _text({
    required String label,
    required TextEditingController controller,
    required String hint,
    required String? error,
    int minLines = 1,
    int maxLines = 1,
  }) => PhoneField(
    label: label,
    child: Focus(
      skipTraversal: true,
      canRequestFocus: false,
      onFocusChange: (focused) {
        if (!focused) _flush();
      },
      child: TextField(
        key: ValueKey('schedule-${label.toLowerCase()}'),
        controller: controller,
        minLines: minLines,
        maxLines: maxLines,
        onChanged: (_) => _typed(),
        decoration: InputDecoration(hintText: hint, errorText: error),
      ),
    ),
  );

  List<Widget> _fields(_ScheduleChoices choices) {
    final problems = _showProblems ? _problems() : const <String, String>{};
    final models = _models();
    final unlisted = _unlisted(models);
    final modelRow = _model == null
        ? null
        : models[_model]?.row ?? unlisted?.row ?? '$_model · Unavailable';
    final projects = {
      for (final project in choices.projects.where(
        (p) => p.value.startsWith('d:'),
      ))
        project.value.substring(2): project.label,
    };
    final chats = {
      for (final chat in choices.chats) '${chat.id}': chat.title,
    };
    final bots = {for (final bot in choices.bots) bot.id: bot.name};
    final agents = {
      for (final agent in choices.agents.where((a) => a.isMainAgent))
        agent.id: agent.name,
    };
    final workflowId =
        (_workflow?['reference'] as Map?)?['id'] as String?;
    final workflows = {
      for (final workflow in choices.workflows) workflow.id: workflow,
    };
    final unattended = !_askEachTime;
    final event = _event;
    return [
      _section('Task', key: _taskSection, [
        _text(
          label: 'Name',
          controller: _name,
          hint: 'Morning review',
          error: problems['name'],
        ),
        const SizedBox(height: 4),
        _text(
          label: 'Prompt',
          controller: _prompt,
          hint: 'What should it do each time?',
          error: problems['prompt'],
          minLines: 4,
          maxLines: 12,
        ),
      ]),
      _section('Runs as', key: _runsSection, [
        _card([
          // A workflow run starts its own chat each time.
          if (event == null)
            SchedulePickerRow(
              label: 'Chat',
              value: _named(_target, chats, 'New chat each run'),
              onTap: () => _pick<String>(
                'Chat',
                [
                  const ScheduleOption(value: '', label: 'New chat each run'),
                  for (final MapEntry(:key, :value) in chats.entries)
                    ScheduleOption(value: key, label: value),
                ],
                _target ?? '',
                (value) => _chose(() => _target = value.isEmpty ? null : value),
                searchable: chats.length > 8,
              ),
            ),
          SchedulePickerRow(
            label: 'Project',
            value: _named(_project, projects, 'No project'),
            invalid: problems.containsKey('project'),
            onTap: () => _pick<String>(
              'Project',
              [
                const ScheduleOption(value: '', label: 'No project'),
                for (final MapEntry(:key, :value) in projects.entries)
                  ScheduleOption(value: key, label: value),
              ],
              _project ?? '',
              (value) => _chose(() => _project = value.isEmpty ? null : value),
            ),
          ),
        ]),
        _card([
          SchedulePickerRow(
            label: 'Model',
            value: modelRow,
            placeholder: 'Choose a model',
            invalid: problems.containsKey('model'),
            onTap: () => _pickModel(models, unlisted),
          ),
          SchedulePickerRow(
            label: 'Bot',
            value: _named(_bot, bots, 'None'),
            onTap: () => _pick<String>(
              'Bot',
              [
                const ScheduleOption(value: '', label: 'None'),
                for (final MapEntry(:key, :value) in bots.entries)
                  ScheduleOption(value: key, label: value),
              ],
              _bot ?? '',
              (value) => _chose(() => _bot = value.isEmpty ? null : value),
            ),
          ),
          SchedulePickerRow(
            label: 'Agent',
            value: _named(_agent, agents, 'Default'),
            onTap: () => _pick<String>(
              'Agent',
              [
                const ScheduleOption(value: '', label: 'Default'),
                for (final MapEntry(:key, :value) in agents.entries)
                  ScheduleOption(value: key, label: value),
              ],
              _agent ?? '',
              (value) => _chose(() => _agent = value.isEmpty ? null : value),
            ),
          ),
        ]),
        if (problems['model'] case final problem?)
          _problem(problem)
        else if (models.isEmpty && unlisted == null)
          _note('Connect a provider to choose a model.')
        else if (unlisted != null)
          _note("This model isn't available. Choose another to run it."),
      ]),
      _section('When', key: _whenSection, [
        _card([
          ScheduleLine(
            label: 'Starts',
            wrap: true,
            child: ScheduleSegment<bool>(
              label: 'Starts',
              value: event != null,
              options: const [(false, 'On a schedule'), (true, 'After an event')],
              onChanged: _chooseStart,
            ),
          ),
          if (event == null) ...[
            ScheduleLine(
              label: 'Repeat',
              wrap: true,
              child: ScheduleSegment<_Repeat>(
                label: 'Repeat',
                value: _repeat,
                options: [
                  for (final repeat in _Repeat.values) (repeat, repeat.label),
                ],
                onChanged: _chooseRepeat,
              ),
            ),
            if (_repeat == _Repeat.someDays)
              ScheduleLine(
                label: 'Days',
                wrap: true,
                child: ScheduleSegment<int>(
                  label: 'Days',
                  value: null,
                  multiple: true,
                  chosen: _days,
                  options: const [
                    (0, 'S'),
                    (1, 'M'),
                    (2, 'T'),
                    (3, 'W'),
                    (4, 'T'),
                    (5, 'F'),
                    (6, 'S'),
                  ],
                  onChanged: _toggleDay,
                ),
              ),
            if (_repeat == _Repeat.once)
              SchedulePickerRow(
                label: 'Day',
                placeholder: 'Choose a day',
                value: _day == null ? null : dayLabel(_day!),
                invalid: problems.containsKey('date'),
                onTap: () => _pick<String>(
                  'Day',
                  dayOptions(_day),
                  _day == null ? null : dayKey(_day!),
                  (value) => _chose(() {
                    _day = DateTime.parse(value);
                    _onceTouched = true;
                    _skippedTime = false;
                  }),
                ),
              ),
            SchedulePickerRow(
              label: 'Time',
              value: clockLabel(_hour, _minute),
              onTap: _saving ? null : _openTime,
            ),
            if (_zone != _zones.local)
              SchedulePickerRow(
                label: 'Time zone',
                value: zoneLabel(_zone, _zones.local),
                onTap: _saving ? null : () => _openTime(zoneFirst: true),
              ),
          ],
          ScheduleLine(
            label: 'If the last run is still going',
            child: ScheduleSegment<String>(
              label: 'If the last run is still going',
              fill: false,
              value: _overlap,
              options: const [
                ('skip_while_active', 'Skip'),
                ('queue_one', 'Wait'),
              ],
              onChanged: (value) => _chose(() => _overlap = value),
            ),
          ),
          ScheduleLine(
            label: 'If the machine was off',
            child: ScheduleSegment<String>(
              label: 'If the machine was off',
              fill: false,
              value: _missed,
              options: const [('skip', 'Skip'), ('catch_up', 'Catch up')],
              onChanged: (value) => _chose(() => _missed = value),
            ),
          ),
          ScheduleLine(
            label: 'On',
            child: Semantics(
              label: 'Schedule on',
              child: PhoneSettingsSwitch(
                value: !_paused,
                onChanged: _saving
                    ? null
                    : (value) {
                        if (_editing) {
                          setOn(value);
                        } else {
                          setState(() => _paused = !value);
                        }
                      },
              ),
            ),
          ),
        ]),
        if (event != null) ...[
          _card([
            SchedulePickerRow(
              label: 'Workflow',
              placeholder: 'Choose a workflow',
              value: workflowId == null
                  ? null
                  : workflows[workflowId]?.title ?? '$workflowId · Unavailable',
              invalid: problems.containsKey('workflow'),
              onTap: () => _pick<String>(
                'Workflow',
                [
                  for (final workflow in choices.workflows)
                    ScheduleOption(
                      value: workflow.id,
                      label: workflow.title,
                      hint: workflow.description.isEmpty
                          ? null
                          : workflow.description,
                    ),
                ],
                workflowId,
                (id) => _chose(() {
                  final workflow = workflows[id]!;
                  _workflow = {
                    'reference': {'id': id, 'revision': workflow.revision},
                    // The same workflow keeps the arguments it was saved with.
                    'args': id == workflowId
                        ? (_workflow?['args'] ?? <String, dynamic>{})
                        : <String, dynamic>{},
                  };
                }),
                searchable: choices.workflows.length > 8,
                empty: 'No saved workflows',
              ),
            ),
          ]),
          Semantics(
            label: 'After an event',
            container: true,
            child: _card([
              for (final (name, _) in scheduleEvents)
                ScheduleChoiceRow(
                  title: name,
                  on: event == name,
                  onTap: () => _chose(() => _event = name),
                ),
            ]),
          ),
          for (final key in const ['workflow', 'project'])
            if (problems[key] case final problem?) _problem(problem),
        ] else if (problems['date'] case final problem?)
          _problem(problem),
      ]),
      _section('Before each run', [
        ScheduleSegment<bool>(
          label: 'Before each run',
          value: _askEachTime,
          options: const [(true, 'Ask each time'), (false, 'Run by itself')],
          onChanged: (ask) => _chose(() {
            _askEachTime = ask;
            // A run nobody approves always uses Auto-review.
            if (!ask) {
              _access = widget.bridge.accessOption(
                api.AccessChoice.autoReview,
              );
            }
          }),
        ),
      ]),
      _section('Access', [
        Semantics(
          label: 'Access',
          container: true,
          child: _card([
            for (final option in widget.bridge.accessOptions)
              ScheduleChoiceRow(
                icon: _accessIcons[option.choice],
                title: option.title,
                description:
                    unattended && option.choice == api.AccessChoice.autoReview
                    ? 'Always used when it runs by itself.'
                    : option.hint,
                on: _access.choice == option.choice,
                onTap:
                    _saving ||
                        (unattended &&
                            option.choice != api.AccessChoice.autoReview)
                    ? null
                    : () => _chose(() => _access = option),
              ),
          ]),
        ),
      ]),
      _section('Limits per run', [
        _card([
          for (final (index, (_, label)) in _limitKeys.indexed)
            ScheduleLine(
              label: label,
              child: ScheduleStepper(
                label: label,
                value: _limits[index],
                steps: switch (index) {
                  0 || 1 => _counts,
                  3 => _seconds,
                  _ => null,
                },
                min: index == 0 || index == 3 ? 1 : 0,
                max: index == 2 ? 64 : null,
                format: index == 3 ? _duration : null,
                onChanged: (value) => _chose(
                  () => _limits = [..._limits]..[index] = value,
                ),
              ),
            ),
        ]),
      ]),
      if (!_editing)
        Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            FilledButton(
              style: FilledButton.styleFrom(minimumSize: const Size(0, 44)),
              onPressed: _saving ? null : () => _create(choices.id),
              child: Text(_saving ? 'Saving…' : 'Create'),
            ),
          ],
        ),
    ];
  }

  Widget _formBody() {
    final choices = _choices.value;
    if (choices == null) return const SizedBox.shrink();
    return AbsorbPointer(
      absorbing: _saving,
      child: ExcludeFocus(
        excluding: _saving,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: _fields(choices),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    // A saved schedule's form is the Settings tab of its page.
    if (_editing) return _formBody();
    return PopScope(
      canPop: !_saving,
      child: PhoneSettingsDetail(
        surfaceColor: focusSettingsBackground(context),
        title: 'New schedule',
        children: [_formBody()],
      ),
    );
  }
}
