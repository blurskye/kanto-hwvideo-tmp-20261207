import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../mock_icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import 'focus_settings_dialog.dart';
import 'hook_activity_page.dart';
import 'phone_confirm_sheet.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'phone_settings_shell.dart' show PhoneSettingsRoute;
import 'settings_widgets.dart';

const hookEvents = {
  'before_run': 'Before run',
  'before_tool': 'Before tool',
  'after_tool': 'After tool',
  'after_file_edit': 'After file edit',
  'before_success': 'Before finishing',
  'finished': 'Run finished',
  'failed': 'Run failed',
  'needs_you': 'Needs you',
};
String hookEventLabel(Object? event) => hookEvents[event] ?? '';
String hookActionLabel(Map action) => switch (action['kind']) {
  'command' => 'Command',
  'check' => 'Check',
  'managed_formatter' => 'Format files',
  'connector_notification' => 'Send a message',
  _ => '',
};

Map<String, dynamic> newHookDraft(int? template) => {
  'schema_version': 1,
  'name': switch (template) {
    0 => 'Lint after edits',
    1 => 'Run tests before finishing',
    2 => 'Message me when a run ends',
    _ => 'New hook',
  },
  'event': switch (template) {
    0 => 'after_file_edit',
    1 => 'before_success',
    2 => 'finished',
    _ => 'before_run',
  },
  'scope': {'kind': 'machine'},
  'filter': {
    'tool_kinds': <String>[],
    'file_globs': <String>[],
    'outcomes': <String>[],
  },
  'action': switch (template) {
    0 => {
      'kind': 'command',
      'command': {
        'executable': 'bun',
        'arguments': ['run', 'lint'],
        'cwd': '.',
        'secrets': [],
      },
    },
    1 => {
      'kind': 'check',
      'check': {
        'kind': 'command',
        'command': {
          'executable': 'bun',
          'arguments': ['test'],
          'cwd': '.',
          'secrets': [],
        },
      },
    },
    2 => {
      'kind': 'connector_notification',
      'bot_id': '',
      'destination': {
        'source_id': '',
        'conversation_id': '',
        'thread_id': null,
        'direct': false,
      },
    },
    _ => {
      'kind': 'check',
      'check': {'kind': 'file_exists', 'directory_id': '', 'path': ''},
    },
  },
  'timeout_seconds': template == 1 ? 300 : 30,
  'failure_policy': template == 0 || template == 2 ? 'warn' : 'required',
  'order': 0,
};

class HookEditorPage extends StatefulWidget {
  const HookEditorPage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.id,
    this.row,
    this.template,
    this.index,
    this.count = 0,
  });
  final KantoBridge bridge;
  final String machineId;
  final String id;
  final Map<String, dynamic>? row;
  final int? template;

  /// The hook's place among [count] hooks, for Move up and Move down.
  final int? index;
  final int count;
  @override
  State<HookEditorPage> createState() => _HookEditorPageState();
}

class _HookEditorPageState extends State<HookEditorPage> {
  late Map<String, dynamic> _baseline =
      widget.row?['draft'] as Map<String, dynamic>? ??
      newHookDraft(widget.template);
  late int _revision = widget.row?['revision'] as int? ?? 0;
  late int? _index = widget.index;
  late int _count = widget.count;
  final _fields = <String, TextEditingController>{};
  String _event = 'before_run';
  String _scope = 'machine';
  String _action = 'exists';
  bool _required = true;
  bool _busy = false;
  bool _leaving = false;
  bool _uncertain = false;
  bool _checkFields = false;
  Map<String, String> _projects = const {};
  Map<String, String> _bots = const {};
  Timer? _choiceRetry;

  Future<void> _loadChoices([int delay = 1]) async {
    final bridge = widget.bridge;
    final machine = widget.machineId;
    final id = widget.id;
    try {
      final (projects, bots) = await (
        bridge.botProjects(machine),
        bridge.listBots(machine),
      ).wait;
      if (mounted &&
          widget.bridge == bridge &&
          widget.machineId == machine &&
          widget.id == id) {
        setState(() {
          _projects = {
            for (final project in projects) project.value: project.label,
          };
          _bots = {for (final bot in bots) bot.id: bot.name};
        });
      }
    } catch (_) {
      if (mounted &&
          widget.bridge == bridge &&
          widget.machineId == machine &&
          widget.id == id) {
        _choiceRetry = Timer(
          Duration(seconds: delay),
          () => _loadChoices(delay < 16 ? delay * 2 : 30),
        );
      }
    }
  }

  bool get _gate =>
      ['before_run', 'before_tool', 'before_success'].contains(_event);
  bool get _needsYou => _event == 'needs_you';
  String _text(String name) => _fields[name]!.text;

  @override
  void initState() {
    super.initState();
    _reset();
    _loadChoices();
  }

  @override
  void dispose() {
    _choiceRetry?.cancel();
    for (final field in _fields.values) {
      field.dispose();
    }
    super.dispose();
  }

  void _reset() {
    final draft = _baseline;
    _event = draft['event'] as String;
    final scope = draft['scope'] as Map;
    _scope = scope['kind'] as String;
    final action = draft['action'] as Map;
    final check = action['check'] as Map?;
    _action = switch (action['kind']) {
      'command' => 'command',
      'managed_formatter' => 'formatter',
      'connector_notification' => 'notify',
      'check' => switch (check?['kind']) {
        'command' => 'check',
        'file_revision_unchanged' => 'revision',
        'file_exists' => 'exists',
        _ => '',
      },
      _ => '',
    };
    final command =
        action['command'] as Map? ?? check?['command'] as Map? ?? {};
    _required = draft['failure_policy'] == 'required';
    final values = <String, String>{
      'Name': draft['name'] as String,
      'scopeProject': scope['directory_id'] as String? ?? '',
      'scopeBot': scope['bot_id'] as String? ?? '',
      'Project': (check?['directory_id'] ?? '') as String,
      'Project-relative file path': (check?['path'] ?? '') as String,
      'Program': (command['executable'] ?? '') as String,
      'Folder': (command['cwd'] ?? '.') as String,
      'Arguments': jsonEncode(command['arguments'] ?? []),
      'Secrets': jsonEncode(command['secrets'] ?? []),
      'Bot': (action['bot_id'] ?? '') as String,
      'Send to': jsonEncode(action['destination'] ?? {}),
      'Tools': jsonEncode(draft['filter']['tool_kinds']),
      'File patterns in the project (JSON array)': jsonEncode(
        draft['filter']['file_globs'],
      ),
      'Run result': jsonEncode(draft['filter']['outcomes']),
      'Timeout in seconds (1–30, checks up to 300)': draft['timeout_seconds']
          .toString(),
      'Order': draft['order'].toString(),
    };
    for (final entry in values.entries) {
      if (_fields.containsKey(entry.key)) {
        _fields[entry.key]!.text = entry.value;
      } else {
        _fields[entry.key] = TextEditingController(text: entry.value);
      }
    }
    _checkFields = false;
  }

  bool get _toolEvent =>
      ['before_tool', 'after_tool', 'after_file_edit'].contains(_event);

  String get _scopeField => _scope == 'project' ? 'scopeProject' : 'scopeBot';

  Map<String, dynamic> _draft() {
    Map<String, dynamic> command() => {
      'executable': _text('Program'),
      'arguments': jsonDecode(_text('Arguments')),
      'cwd': _text('Folder'),
      'secrets': jsonDecode(_text('Secrets')),
    };
    return {
      'schema_version': 1,
      'name': _text('Name'),
      'event': _event,
      'scope': {
        'kind': _scope,
        if (_scope != 'machine')
          (_scope == 'project' ? 'directory_id' : 'bot_id'): _text(_scopeField),
      },
      'filter': {
        'tool_kinds': _toolEvent ? jsonDecode(_text('Tools')) : <String>[],
        'file_globs': _toolEvent
            ? jsonDecode(_text('File patterns in the project (JSON array)'))
            : <String>[],
        'outcomes': _event == 'after_tool'
            ? jsonDecode(_text('Run result'))
            : <String>[],
      },
      'action': switch (_action) {
        'command' => {'kind': 'command', 'command': command()},
        'check' => {
          'kind': 'check',
          'check': {'kind': 'command', 'command': command()},
        },
        'formatter' => {'kind': 'managed_formatter', 'command': command()},
        'revision' => {
          'kind': 'check',
          'check': {'kind': 'file_revision_unchanged'},
        },
        'notify' => {
          'kind': 'connector_notification',
          'bot_id': _text('Bot'),
          'destination': jsonDecode(_text('Send to')),
        },
        'exists' => {
          'kind': 'check',
          'check': {
            'kind': 'file_exists',
            'directory_id': _text('Project'),
            'path': _text('Project-relative file path'),
          },
        },
        _ => _baseline['action'],
      },
      'timeout_seconds': int.parse(
        _text('Timeout in seconds (1–30, checks up to 300)'),
      ),
      'failure_policy': _gate && _required ? 'required' : 'warn',
      'order': int.parse(_text('Order')),
    };
  }

  bool get _dirty {
    try {
      return _revision == 0 || jsonEncode(_draft()) != jsonEncode(_baseline);
    } catch (_) {
      return true;
    }
  }

  Future<void> _back() async {
    if (_busy || _leaving) return;
    final discard =
        !_dirty ||
        await confirmPhoneAction(
          context: context,
          title: 'Discard hook edits?',
          message: 'Discard your changes to this hook?',
          confirmLabel: 'Discard and return',
        );
    if (discard && mounted) {
      setState(() => _leaving = true);
      Navigator.pop(context);
    }
  }

  void _clearFeedback() {
    _checkFields = false;
  }

  void _saveRejected() => showPhoneBanner(context, "Couldn't save the hook.");

  Map<String, dynamic>? _checkedDraft({bool saving = false}) {
    _clearFeedback();
    try {
      if (saving &&
          _action == 'exists' &&
          _text('Project-relative file path').isEmpty) {
        throw const FormatException('Missing project-relative file path');
      }
      return _draft();
    } on FormatException {
      setState(() => _checkFields = true);
      return null;
    }
  }

  Future<void> _save() async {
    final draft = _checkedDraft(saving: true);
    if (draft == null) return;
    setState(() => _busy = true);
    try {
      final mutation = await widget.bridge.hookIdentity(widget.machineId);
      if (!mounted) return;
      // The bridge doesn't distinguish a rejection from a lost reply.
      _uncertain = true;
      final row =
          jsonDecode(
                await widget.bridge.saveHook(
                  widget.machineId,
                  jsonEncode({
                    'id': widget.id,
                    'expected_revision': _revision,
                    'mutation_id': mutation,
                    'draft': draft,
                  }),
                ),
              )
              as Map<String, dynamic>;
      if (mounted) {
        setState(() {
          _revision = row['revision'] as int;
          _baseline = row['draft'] as Map<String, dynamic>;
          _uncertain = false;
        });
      }
    } catch (_) {
      if (mounted && !_uncertain) _saveRejected();
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _compare() async {
    if (_checkedDraft() == null) return;
    setState(() => _busy = true);
    try {
      final rows =
          jsonDecode(await widget.bridge.hooksList(widget.machineId)) as List;
      if (!mounted) return;
      final matches = rows.where((r) => r['id'] == widget.id);
      if (matches.isEmpty) {
        setState(() => _uncertain = false);
        _saveRejected();
        return;
      }
      final row = matches.first as Map<String, dynamic>;
      final accept = await showPhoneSheet<bool>(
        context: context,
        builder: (sheet) => SafeArea(
          top: false,
          child: SizedBox(
            width: double.infinity,
            child: Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Changed on the machine',
                    style: Theme.of(sheet).textTheme.titleMedium,
                  ),
                  const SizedBox(height: 8),
                  const Text('Keep yours or load theirs?'),
                  const SizedBox(height: 16),
                  Align(
                    alignment: Alignment.centerRight,
                    child: Wrap(
                      spacing: 8,
                      children: [
                        OutlinedButton(
                          onPressed: () => Navigator.pop(sheet, false),
                          child: const Text('Load theirs'),
                        ),
                        FilledButton(
                          onPressed: () => Navigator.pop(sheet, true),
                          child: const Text('Keep yours'),
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      if (accept != null && mounted) {
        setState(() {
          _revision = row['revision'] as int;
          _baseline = row['draft'] as Map<String, dynamic>;
          _uncertain = false;
          if (!accept) _reset();
        });
      }
    } catch (_) {
      if (mounted) _saveRejected();
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _activity() => Navigator.of(context).push<void>(
    PhoneSettingsRoute(
      reducedMotion: phoneReducedMotion(context),
      builder: (_) => HookActivityPage(
        bridge: widget.bridge,
        machineId: widget.machineId,
        row: {...?widget.row, 'revision': _revision, 'draft': _baseline},
      ),
    ),
  );

  // Swaps places with the hook above (-1) or below (1), read fresh from the
  // machine so the order is never computed from a stale list.
  Future<void> _shift(int by) async {
    _clearFeedback();
    setState(() => _busy = true);
    try {
      final rows =
          (jsonDecode(await widget.bridge.hooksList(widget.machineId)) as List)
              .cast<Map<String, dynamic>>();
      final at = rows.indexWhere((row) => row['id'] == widget.id);
      final next = at + by;
      if (at < 0 || next < 0 || next >= rows.length) {
        throw StateError('No hook to swap with');
      }
      final mutation = await widget.bridge.hookIdentity(widget.machineId);
      final row =
          jsonDecode(
                await widget.bridge.saveHook(
                  widget.machineId,
                  jsonEncode({
                    'id': widget.id,
                    'expected_revision': rows[at]['revision'],
                    'mutation_id': mutation,
                    'draft': {
                      ...rows[at]['draft'] as Map,
                      'order': (rows[next]['draft']['order'] as int) + by,
                    },
                  }),
                ),
              )
              as Map<String, dynamic>;
      if (!mounted) return;
      setState(() {
        _revision = row['revision'] as int;
        _baseline = row['draft'] as Map<String, dynamic>;
        _fields['Order']!.text = '${_baseline['order']}';
        _index = next;
        _count = rows.length;
      });
    } catch (_) {
      if (mounted) showPhoneBanner(context, "Couldn't move the hook.");
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _delete() async {
    final name = _baseline['name'] as String? ?? 'This hook';
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Delete hook?',
      message: '$name stops running.',
      confirmLabel: 'Delete',
    );
    if (!confirmed || !mounted) return;
    _clearFeedback();
    setState(() => _busy = true);
    try {
      await widget.bridge.deleteHook(
        widget.machineId,
        jsonEncode({
          'id': widget.id,
          'expected_revision': _revision,
          'mutation_id': await widget.bridge.hookIdentity(widget.machineId),
          'confirmed': true,
        }),
      );
      if (!mounted) return;
      setState(() {
        _busy = false;
        _leaving = true;
      });
      Navigator.pop(context);
    } catch (_) {
      if (mounted) {
        setState(() => _busy = false);
        showPhoneBanner(context, "Couldn't delete the hook.");
      }
    }
  }

  // A saved hook's other actions sit in the ⋯ menu, as in the mock.
  Widget _menu() {
    final colors = KantoColors.of(context);
    final index = _index;
    PopupMenuItem<VoidCallback> item(
      String label,
      String icon,
      VoidCallback run, {
      bool danger = false,
    }) => PopupMenuItem(
      value: run,
      child: Row(
        children: [
          MockIcon(
            icon,
            size: 16,
            color: danger ? colors.danger : colors.textSecondary,
          ),
          const SizedBox(width: 10),
          Text(
            label,
            style: TextStyle(
              color: danger ? colors.danger : colors.textPrimary,
              fontSize: 15,
            ),
          ),
        ],
      ),
    );
    return PopupMenuButton<VoidCallback>(
      tooltip: 'More actions',
      enabled: !_busy,
      icon: MockIcon('more', size: 18, color: colors.textSecondary),
      onSelected: (run) => run(),
      itemBuilder: (_) => [
        item('Activity', 'activity', _activity),
        if (index != null && index > 0)
          item('Move up', 'up', () => _shift(-1)),
        if (index != null && index < _count - 1)
          item('Move down', 'down', () => _shift(1)),
        item('Delete hook', 'trash', _delete, danger: true),
      ],
    );
  }

  Widget _field(String label, {bool json = false}) => Padding(
    padding: const EdgeInsets.only(bottom: 10.8),
    child: PhoneField(
      label: label,
      child: TextField(
        key: ValueKey(label),
        controller: _fields[label],
        enabled: !_busy,
        minLines: json ? 3 : 1,
        maxLines: json ? 6 : 1,
        onChanged: (_) => setState(_clearFeedback),
        style: TextStyle(
          fontSize: 13,
          fontFamily: json ? 'Phone Mono' : 'Phone Sans',
        ),
      ),
    ),
  );

  Widget _select(
    String label,
    String value,
    Map<String, String> choices,
    ValueChanged<String> onChanged, {
    String? field,
  }) => Padding(
    padding: const EdgeInsets.only(bottom: 10.8),
    child: PhoneSettingsDropdown<String>(
      key: ValueKey((field ?? label, value, choices.containsKey(value))),
      title: label,
      initialValue: choices.containsKey(value) ? value : null,
      items: choices.entries
          .map((e) => DropdownMenuItem(value: e.key, child: Text(e.value)))
          .toList(),
      onChanged: _busy || choices.isEmpty
          ? null
          : (next) {
              if (next != null) {
                setState(() {
                  _clearFeedback();
                  onChanged(next);
                });
              }
            },
    ),
  );

  @override
  Widget build(BuildContext context) => PopScope(
    canPop: _leaving,
    onPopInvokedWithResult: (didPop, result) {
      if (!didPop) _back();
    },
    child: PhoneSettingsDetail(
      title: 'Hooks',
      surfaceColor: focusSettingsBackground(context),
      actions: [if (_revision > 0) _menu()],
      children: [
        Row(
          children: [
            TextButton(
              onPressed: _busy ? null : _back,
              child: const Text('Back'),
            ),
            const Text('Edit hook', style: TextStyle(fontSize: 18)),
          ],
        ),
        const SizedBox(height: 12),
        _field('Name'),
        _select('When', _event, hookEvents, (value) {
          _event = value;
          if (!_gate) _required = false;
          if (_needsYou) _action = 'command';
        }),
        _select('Where', _scope, const {
          'machine': 'This machine',
          'project': 'One project',
          'bot': 'One bot',
        }, (value) => _scope = value),
        if (_scope == 'project' || _scope == 'bot')
          _select(
            _scope == 'project' ? 'Project' : 'Bot',
            _text(_scopeField),
            _scope == 'project' ? _projects : _bots,
            (value) => _fields[_scopeField]!.text = value,
            field: _scopeField,
          ),
        _select('Do', _action, {
          if (!_needsYou) ...{
            'exists': 'Check: project file exists',
            'revision': 'Check: file on disk is unchanged',
          },
          'command': 'Run a program',
          if (!_needsYou) ...{
            'check': 'Run checks',
            'formatter': 'Format files',
            'notify': 'Send a message',
          },
        }, (value) => _action = value),
        if (_action == 'exists')
          _select(
            'Project',
            _text('Project'),
            _projects,
            (value) => _fields['Project']!.text = value,
          ),
        if (_action == 'exists') _field('Project-relative file path'),
        if (['command', 'check', 'formatter'].contains(_action)) ...[
          _field('Program'),
          _field('Folder'),
          _field('Arguments', json: true),
          _field('Secrets', json: true),
          Text(
            _scope == 'project'
                ? "Commands aren't sandboxed. They run with the machine's permissions."
                : "Runs in each run's project, with that run's access. A run without a project skips it, or doesn't start if it's required.",
            style: const TextStyle(fontSize: 12),
          ),
        ],
        if (_action == 'notify')
          _select(
            'Bot',
            _text('Bot'),
            _bots,
            (value) => _fields['Bot']!.text = value,
          ),
        if (_action == 'formatter')
          const Text(
            'The first formatter that changes the file wins. Skips files changed again; never replaces your unsaved edits.',
            style: TextStyle(fontSize: 12),
          ),
        ExpansionTile(
          title: const Text('More settings', style: TextStyle(fontSize: 12)),
          children: [
            if (_action == 'notify') _field('Send to', json: true),
            if (_toolEvent) _field('Tools', json: true),
            if (_toolEvent)
              _field('File patterns in the project (JSON array)', json: true),
            if (_event == 'after_tool') _field('Run result', json: true),
            _field('Timeout in seconds (1–30, checks up to 300)'),
            _field('Order'),
            if (!_needsYou)
              CheckboxListTile(
                value: _required,
                onChanged: _busy || !_gate
                    ? null
                    : (value) => setState(() {
                        _clearFeedback();
                        _required = value!;
                      }),
                title: const Text(
                  'Required check — stops the action if it fails',
                  style: TextStyle(fontSize: 12),
                ),
              ),
            if (!_needsYou)
              const Text(
                'Hooks that run after an action can only warn.',
                style: TextStyle(fontSize: 12),
              ),
          ],
        ),
        if (_checkFields)
          const SettingsNote('Check the fields and try again.', isError: true),
        Wrap(
          alignment: WrapAlignment.end,
          spacing: 8,
          children: [
            TextButton(
              onPressed: _busy
                  ? null
                  : () => setState(() {
                      _clearFeedback();
                      _reset();
                    }),
              child: const Text('Discard changes'),
            ),
            FilledButton(
              onPressed: _busy || !_dirty || _uncertain ? null : _save,
              child: Text(_busy ? 'Saving…' : 'Save hook'),
            ),
          ],
        ),
        if (_uncertain && !_busy)
          const SettingsNote("Couldn't confirm the save."),
        if (_revision > 0 || _uncertain)
          TextButton(
            onPressed: _busy ? null : _compare,
            child: const Text('Read and compare saved hook'),
          ),
      ],
    ),
  );
}
