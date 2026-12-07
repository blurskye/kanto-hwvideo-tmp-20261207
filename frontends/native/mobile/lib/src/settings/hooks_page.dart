import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import 'focus_settings_dialog.dart';
import 'hook_editor_page.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_shell.dart'
    show PhoneSettingsRoute;
import 'settings_widgets.dart';

/// Name, detail and icon of each [newHookDraft] template.
const hookTemplates = [
  ('Lint after edits', 'Check changed files', 'edit'),
  ('Run tests before finishing', 'Stop if tests fail', 'check'),
  ('Message me when a run ends', 'To a connected chat', 'send'),
];

class HooksPage extends StatefulWidget {
  const HooksPage({super.key, required this.bridge, this.machineId});
  final KantoBridge bridge;
  final String? machineId;
  @override
  State<HooksPage> createState() => _HooksPageState();
}

class _HooksPageState extends State<HooksPage> {
  late String? _machine = widget.machineId;
  List<Map<String, dynamic>>? _rows;
  String _query = '';
  bool _busy = false;
  Timer? _readRetry;
  int _readGeneration = 0;
  final _importText = <String, String>{};
  final _importRequests = <String, List<Map<String, dynamic>>>{};

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(HooksPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId ||
        oldWidget.bridge != widget.bridge) {
      _selectMachine(widget.machineId);
    }
  }

  @override
  void dispose() {
    _readRetry?.cancel();
    super.dispose();
  }

  void _selectMachine(String? machine) {
    setState(() {
      _machine = machine;
      _rows = null;
      _busy = false;
    });
    _load();
  }

  Future<void> _load() {
    _readRetry?.cancel();
    return _read(++_readGeneration, _machine, 1);
  }

  Future<void> _read(int generation, String? machine, int delay) async {
    if (machine == null) return;
    bool current() => mounted && generation == _readGeneration;
    try {
      final rows = (jsonDecode(await widget.bridge.hooksList(machine)) as List)
          .cast<Map<String, dynamic>>();
      if (!current()) return;
      final request = _importRequests[machine];
      if (request != null &&
          request.every((item) => rows.any((row) => row['id'] == item['id']))) {
        _importRequests.remove(machine);
      }
      setState(() => _rows = rows);
    } catch (_) {
      if (current()) {
        _readRetry = Timer(
          Duration(seconds: delay),
          () => _read(generation, machine, delay < 16 ? delay * 2 : 30),
        );
      }
    }
  }

  Future<void> _change(
    Future<String> Function(String machine) action, {
    required String failure,
  }) async {
    if (_busy || _machine == null) return;
    final machine = _machine!;
    final bridge = widget.bridge;
    bool current() => mounted && _machine == machine && widget.bridge == bridge;
    setState(() => _busy = true);
    try {
      await action(machine);
    } catch (_) {
      if (mounted && current()) showPhoneBanner(context, failure);
    } finally {
      if (current()) {
        setState(() => _busy = false);
        await _load();
      }
    }
  }

  Future<void> _edit({
    Map<String, dynamic>? row,
    int? index,
    int? template,
  }) async {
    if (_machine == null || _busy) return;
    final machine = _machine!;
    final bridge = widget.bridge;
    bool current() => mounted && _machine == machine && widget.bridge == bridge;
    setState(() => _busy = true);
    try {
      final id = row?['id'] as String? ?? await bridge.hookIdentity(machine);
      if (!mounted || _machine != machine || widget.bridge != bridge) return;
      await Navigator.of(context).push<void>(
        PhoneSettingsRoute(
          reducedMotion: phoneReducedMotion(context),
          builder: (_) => HookEditorPage(
            bridge: widget.bridge,
            machineId: machine,
            id: id,
            row: row,
            template: template,
            index: index,
            count: _rows?.length ?? 0,
          ),
        ),
      );
      if (current()) await _load();
    } catch (_) {
      if (mounted && current()) {
        showPhoneBanner(context, "Couldn't open the hook.");
      }
    } finally {
      if (current()) setState(() => _busy = false);
    }
  }

  Future<void> _enable(Map<String, dynamic> row) => _change(
    (machine) async => widget.bridge.enableHook(
      machine,
      jsonEncode({
        'id': row['id'],
        'expected_revision': row['revision'],
        'mutation_id': await widget.bridge.hookIdentity(machine),
        'enabled': row['enabled'] != true,
      }),
    ),
    failure: row['enabled'] == true
        ? "Couldn't turn the hook off."
        : "Couldn't turn the hook on.",
  );

  Future<void> _import() async {
    final machine = _machine;
    if (machine == null) return;
    final bridge = widget.bridge;
    final text = TextEditingController(text: _importText[machine]);
    final pending = _importRequests[machine];
    bool uncertain = pending != null;
    List<dynamic>? preview = pending?.map((item) => item['draft']).toList();
    String? error;
    bool busy = false;
    await showFocusSettingsDialog<void>(
      context,
      builder: (context) => DisposeWhenGone(
        notifiers: [text],
        child: StatefulBuilder(
          builder: (context, update) => PopScope(
            canPop: !busy,
            child: AlertDialog(
              title: const Text('Import hooks'),
              content: SizedBox(
                width: 360,
                child: SingleChildScrollView(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Text(
                        'Imported hooks start off',
                        style: TextStyle(
                          fontSize: 12,
                          color: KantoColors.of(context).textMuted,
                        ),
                      ),
                      const SizedBox(height: 12),
                      PhoneField(
                        label: 'Hooks as JSON',
                        child: TextField(
                          controller: text,
                          enabled: !busy && !uncertain,
                          minLines: 5,
                          maxLines: 10,
                          style: const TextStyle(
                            fontFamily: 'Phone Mono',
                            fontSize: 12,
                          ),
                          onChanged: (_) => update(() {
                            preview = null;
                            error = null;
                          }),
                        ),
                      ),
                      if (error != null || uncertain)
                        Padding(
                          padding: const EdgeInsets.only(top: 8),
                          child: Text(
                            uncertain ? "Couldn't confirm the import." : error!,
                            style: TextStyle(
                              color: KantoColors.of(context).danger,
                            ),
                          ),
                        ),
                      if (preview != null) ...[
                        const SizedBox(height: 12),
                        PhoneSettingsCard(
                          children: [
                            for (final draft in preview!)
                              PhoneSettingsTile(
                                title: '${draft['name'] ?? ''}',
                                subtitle: [
                                  hookEventLabel(draft['event']),
                                  if (draft['action'] is Map)
                                    hookActionLabel(draft['action'] as Map),
                                  'disabled after import',
                                ].where((part) => part.isNotEmpty).join(' · '),
                              ),
                          ],
                        ),
                      ],
                    ],
                  ),
                ),
              ),
              actions: [
                TextButton(
                  onPressed: busy ? null : () => Navigator.pop(context),
                  child: const Text('Cancel'),
                ),
                if (preview == null)
                  FilledButton(
                    onPressed: busy || uncertain || text.text.trim().isEmpty
                        ? null
                        : () async {
                            update(() {
                              busy = true;
                              error = null;
                            });
                            try {
                              final parsed = await bridge.previewHookImport(
                                text.text,
                              );
                              if (context.mounted) {
                                update(
                                  () => preview = jsonDecode(parsed) as List,
                                );
                              }
                            } catch (_) {
                              if (context.mounted) {
                                update(() => error = 'That JSON is not valid.');
                              }
                            } finally {
                              if (context.mounted) update(() => busy = false);
                            }
                          },
                    child: const Text('Preview'),
                  ),
                if (preview != null)
                  FilledButton(
                    onPressed: busy || uncertain
                        ? null
                        : () async {
                            update(() {
                              busy = true;
                              error = null;
                            });
                            try {
                              final requests = <Map<String, dynamic>>[];
                              for (final draft in preview!) {
                                final id = await bridge.hookIdentity(machine);
                                requests.add({
                                  'id': id,
                                  'expected_revision': 0,
                                  'mutation_id': id,
                                  'draft': draft,
                                });
                              }
                              if (!context.mounted ||
                                  !mounted ||
                                  _machine != machine ||
                                  widget.bridge != bridge) {
                                if (context.mounted) Navigator.pop(context);
                                return;
                              }
                              _importRequests[machine] = requests;
                              await bridge.importHooks(
                                machine,
                                jsonEncode({'definitions': requests}),
                              );
                              _importRequests.remove(machine);
                              if (context.mounted) Navigator.pop(context);
                            } catch (failure) {
                              if (failure == SettingsSaveRefusal.hookRefused) {
                                _importRequests.remove(machine);
                              }
                              if (context.mounted) {
                                update(() {
                                  uncertain = _importRequests.containsKey(
                                    machine,
                                  );
                                  busy = false;
                                });
                                if (!uncertain) {
                                  showPhoneBanner(context, "Couldn't import.");
                                }
                              }
                            }
                          },
                    child: Text(
                      busy ? 'Importing…' : 'Import ${preview!.length}',
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
    _importText[machine] = text.text;
    if (mounted && _machine == machine) await _load();
  }

  String? _hookDetails(Map draft) {
    final text = [
      hookEventLabel(draft['event']),
      hookActionLabel(draft['action']),
    ].where((label) => label.isNotEmpty).join(' · ');
    return text.isEmpty ? null : text;
  }

  // A template counts as added once a hook has its event and action kind.
  bool _templateAdded(int template, List<Map<String, dynamic>> rows) {
    final draft = newHookDraft(template);
    return rows.any(
      (row) =>
          row['draft']['event'] == draft['event'] &&
          row['draft']['action']['kind'] == draft['action']['kind'],
    );
  }

  // Add hook: the templates not added yet, then a blank hook and Import JSON.
  Future<void> _add() async {
    final rows = _rows ?? const <Map<String, dynamic>>[];
    final picked = await showPhoneChoiceSheet<String>(
      context,
      title: 'Add hook',
      choices: [
        for (var i = 0; i < hookTemplates.length; i++)
          if (!_templateAdded(i, rows))
            PhoneChoice(
              'template:$i',
              hookTemplates[i].$1,
              description: hookTemplates[i].$2,
              icon: hookTemplates[i].$3,
            ),
        const PhoneChoice('blank', 'Blank hook', icon: 'bolt'),
        const PhoneChoice('import', 'Import JSON…', icon: 'download'),
      ],
    );
    if (!mounted || picked == null) return;
    if (picked == 'import') return _import();
    await _edit(
      template: picked == 'blank' ? null : int.parse(picked.substring(9)),
    );
  }

  // Order is changed from the hook's own page (⋯ › Move up / Move down), so
  // a row keeps only its switch.
  Widget _row(Map<String, dynamic> row, int index) {
    final draft = row['draft'] as Map;
    final name = draft['name'] as String;
    final colors = KantoColors.of(context);
    return PhoneSettingsTile(
      key: ValueKey('hook-${row['id']}'),
      title: name,
      subtitle: _hookDetails(draft),
      iconWidget: MockIcon('bolt', size: 16, color: colors.textPrimary),
      onTap: _busy ? null : () => _edit(row: row, index: index),
      chevron: true,
      trailing: Semantics(
        label: 'Turn $name on or off',
        child: PhoneSettingsSwitch(
          value: row['enabled'] == true,
          onChanged: _busy ? null : (_) => _enable(row),
        ),
      ),
    );
  }

  bool _matches(Map<String, dynamic> row) {
    final draft = row['draft'] as Map;
    return '${draft['name']} ${hookEventLabel(draft['event'])} ${hookActionLabel(draft['action'] as Map)}'
        .toLowerCase()
        .contains(_query.toLowerCase());
  }

  @override
  Widget build(BuildContext context) {
    final rows = _rows;
    final searching = rows != null && rows.length > 5;
    return PhoneSettingsDetail(
      title: 'Hooks',
      surfaceColor: focusSettingsBackground(context),
      onRefresh: _load,
      machinePicker: PhoneSettingsMachinePicker(
        referenceStyle: true,
        bridge: widget.bridge,
        value: _machine,
        onChanged: _busy ? null : _selectMachine,
      ),
      children: [
        if (_machine == null)
          const SettingsNote('No machine is chosen.')
        else if (rows != null) ...[
          if (searching) ...[
            PhoneSearchField(
              hint: 'Search hooks',
              onChanged: (value) => setState(() => _query = value),
            ),
            const SizedBox(height: 10.8),
          ],
          PhoneSettingsCard(
            iconRows: true,
            children: [
              for (var i = 0; i < rows.length; i++)
                if (!searching || _matches(rows[i])) _row(rows[i], i),
              if (rows.isEmpty)
                const PhoneEmptyLine('No hooks yet')
              else if (searching && !rows.any(_matches))
                const PhoneEmptyLine('No hooks match'),
              PhoneAddRow(label: 'Add hook', onTap: _busy ? null : _add),
            ],
          ),
        ],
      ],
    );
  }
}
