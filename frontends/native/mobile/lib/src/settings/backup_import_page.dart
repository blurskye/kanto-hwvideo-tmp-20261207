import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../device_shortcuts.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'settings_widgets.dart';

const _maxBackupBytes = 8 * 1024 * 1024;
const _chooseMachine = 'Choose a machine for agent or chat backups.';

class BackupImportPage extends StatefulWidget {
  const BackupImportPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<BackupImportPage> createState() => _BackupImportPageState();
}

class _BackupImportPageState extends State<BackupImportPage> {
  late String? _machineId = widget.machineId;
  late String _scope = _machineId == null ? 'shortcuts' : 'agents';
  String? _bot;
  final _bots = ValueNotifier<List<dynamic>>([]);
  Timer? _botRetry;
  int _botRead = 0;
  bool _busy = false;
  String? _status;

  @override
  void initState() {
    super.initState();
    _loadBots();
  }

  @override
  void didUpdateWidget(covariant BackupImportPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId ||
        oldWidget.bridge != widget.bridge) {
      _selectMachine(widget.machineId);
    }
  }

  @override
  void dispose() {
    _botRetry?.cancel();
    _bots.dispose();
    super.dispose();
  }

  void _selectMachine(String? machine) {
    _botRead++;
    setState(() {
      _machineId = machine;
      if (machine == null) _scope = 'shortcuts';
      _bot = null;
      _bots.value = [];
      _busy = false;
      _status = null;
    });
    _loadBots();
  }

  void _loadBots() {
    _botRetry?.cancel();
    final request = ++_botRead;
    final machine = _machineId;
    if (machine != null) unawaited(_readBots(machine, request, 1));
  }

  Future<void> _readBots(String machine, int request, int delay) async {
    bool current() => mounted && request == _botRead;
    try {
      final bots =
          jsonDecode(await widget.bridge.backupBots(machine)) as List<dynamic>;
      if (current()) setState(() => _bots.value = bots);
    } catch (_) {
      if (current()) {
        _botRetry = Timer(Duration(seconds: delay), () {
          unawaited(_readBots(machine, request, delay < 16 ? delay * 2 : 30));
        });
      }
    }
  }

  Future<void> _export() async {
    if (_busy) return;
    final request = _botRead;
    bool current() => mounted && request == _botRead;
    setState(() {
      _busy = true;
      _status = null;
    });
    try {
      final text = _scope == 'shortcuts'
          ? jsonEncode(
              (jsonDecode(await widget.bridge.shortcutSettings())
                  as Map<String, dynamic>)['overrides'],
            )
          : await widget.bridge.exportBackup(
              _machineId!,
              jsonEncode({
                'scope': _scope == 'agents'
                    ? 'agent_profiles'
                    : {
                        'bot_transcripts': {'bot_id': _bot},
                      },
              }),
            );
      if (!current()) return;
      final bytes = Uint8List.fromList(utf8.encode(text));
      if (bytes.length > _maxBackupBytes) {
        throw StateError('The export is over 8 MiB. Choose less to export.');
      }
      final path = await FilePicker.saveFile(
        dialogTitle: 'Export',
        fileName:
            'kanto-${_scope == 'agents'
                ? 'agents'
                : _scope == 'shortcuts'
                ? 'shortcuts'
                : 'chats'}.json',
        bytes: bytes,
      );
      if (current() && path != null) {
        setState(() => _status = 'Export downloaded.');
      }
    } catch (_) {
      if (mounted && request == _botRead) {
        showPhoneBanner(context, "Couldn't create the export.");
      }
    } finally {
      if (current()) setState(() => _busy = false);
    }
  }

  Future<void> _import() async {
    final request = _botRead;
    final bridge = widget.bridge;
    final machine = _machineId;
    final imported = await showPhoneSheet<bool>(
      context: context,
      builder: (_) => _ImportSheet(
        bridge: bridge,
        machineId: machine,
        bots: _bots,
        isCurrent: () => mounted && request == _botRead,
      ),
    );
    if (mounted && request == _botRead && imported == true) {
      setState(() => _status = 'Import finished.');
    }
  }

  @override
  Widget build(BuildContext context) => PhoneSettingsDetail(
    title: 'Import & export',
    surfaceColor: focusSettingsBackground(context),
    machinePicker: PhoneSettingsMachinePicker(
      bridge: widget.bridge,
      value: _machineId,
      onChanged: _busy ? null : _selectMachine,
    ),
    children: [
      if (_machineId == null) const SettingsNote(_chooseMachine),
      PhoneSettingsCard(
        iconRows: true,
        children: [
          PhoneSettingsDropdown<String>(
            key: ValueKey(('scope', _machineId)),
            row: true,
            title: 'Export',
            icon: 'layers',
            initialValue: _scope,
            items: [
              if (_machineId != null) ...[
                const DropdownMenuItem(
                  value: 'agents',
                  child: Text('Agent profiles'),
                ),
                const DropdownMenuItem(value: 'chats', child: Text('Bot chats')),
              ],
              const DropdownMenuItem(
                value: 'shortcuts',
                child: Text('Keyboard shortcuts'),
              ),
            ],
            onChanged: _busy
                ? null
                : (value) {
                    setState(() => _scope = value!);
                  },
          ),
          if (_scope == 'chats')
            PhoneSettingsDropdown<String>(
              key: ValueKey(('bot', _machineId)),
              row: true,
              title: 'Bot',
              icon: 'bot',
              initialValue: _bot,
              hint: const Text('Choose a bot'),
              items: [
                for (final bot in _bots.value)
                  DropdownMenuItem(
                    value: bot['id'] as String,
                    child: Text(bot['name'] as String),
                  ),
              ],
              onChanged: _busy
                  ? null
                  : (value) {
                      setState(() => _bot = value);
                    },
            ),
          PhoneAddRow(
            label: _busy ? 'Exporting…' : 'Export file',
            icon: 'download',
            onTap: _busy || (_scope == 'chats' && _bot == null)
                ? null
                : _export,
          ),
          PhoneSettingsTile(
            title: 'Import',
            subtitle: 'From a Kanto export file',
            iconWidget: const MockIcon('file', size: 14.4),
            chevron: true,
            onTap: _busy ? null : _import,
          ),
        ],
      ),
      if (_status case final status?) SettingsNote(status),
    ],
  );
}

class _ImportSheet extends StatefulWidget {
  const _ImportSheet({
    required this.bridge,
    required this.machineId,
    required this.bots,
    required this.isCurrent,
  });

  final KantoBridge bridge;
  final String? machineId;
  final ValueListenable<List<dynamic>> bots;
  final bool Function() isCurrent;

  @override
  State<_ImportSheet> createState() => _ImportSheetState();
}

class _ImportSheetState extends State<_ImportSheet> {
  String? _filename;
  Map<String, dynamic>? _backup;
  Map<String, dynamic>? _preview;
  final _decisions = <int, String>{};

  List<Map<String, dynamic>> get _collisions =>
      (_preview?['collisions'] as List<dynamic>? ?? const [])
          .cast<Map<String, dynamic>>();

  bool get _ready =>
      _preview?['can_apply'] == true &&
      _collisions.every((item) => _decisions.containsKey(item['key']['position']));
  Map<String, dynamic>? _shortcutBaseline;
  bool get _shortcuts =>
      _backup != null && !_backup!.containsKey('format_version');
  bool get _needsMachine =>
      _backup != null && !_shortcuts && widget.machineId == null;
  String? _bot;
  String? _error;
  bool _busy = false;
  bool _unknown = false;
  bool _sent = false;

  bool get _chats =>
      !_shortcuts &&
      _backup?['data'] is Map &&
      (_backup!['data'] as Map).containsKey('transcripts');

  Future<void> _choose() async {
    var failure = "Couldn't read the file.";
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final picked = await FilePicker.pickFiles();
      if (!mounted || picked.isEmpty) return;
      final file = picked.single;
      final length = await file.length();
      if (length == null) throw const FormatException();
      if (length > _maxBackupBytes) {
        failure = 'Choose a file smaller than 8 MiB.';
        throw const FormatException();
      }
      final bytes = await file.readAsBytes();
      if (bytes.length > _maxBackupBytes) {
        failure = 'Choose a file smaller than 8 MiB.';
        throw const FormatException();
      }
      failure = _reviewFailure;
      final backup = jsonDecode(utf8.decode(bytes));
      if (backup is! Map<String, dynamic>) throw const FormatException();
      if (!mounted) return;
      setState(() {
        _backup = backup;
        _filename = file.name;
        _preview = null;
        _shortcutBaseline = null;
      });
    } catch (_) {
      if (mounted) setState(() => _error = failure);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  static const _reviewFailure = "That file isn't a Kanto export.";

  Future<void> _review() async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      if (_shortcuts) {
        final page =
            jsonDecode(await widget.bridge.shortcutSettings())
                as Map<String, dynamic>;
        final Map<String, dynamic> projected;
        try {
          final preview = await widget.bridge.previewShortcutSettings(jsonEncode(_backup));
          projected = jsonDecode(preview)['overrides'] as Map<String, dynamic>;
        } catch (_) {
          if (mounted) setState(() => _error = 'Invalid keyboard shortcuts.');
          return;
        }
        if (mounted) {
          setState(() {
            _shortcutBaseline = Map<String, dynamic>.from(
              page['overrides'] as Map,
            );
            _preview = {
              'can_apply': true,
              'items': projected.length,
              'messages': 0,
            };
          });
        }
        return;
      }
      final machine = widget.machineId;
      if (machine == null) {
        if (mounted) {
          setState(() => _error = _chooseMachine);
        }
        return;
      }
      final preview =
          jsonDecode(
                await widget.bridge.previewBackupImport(
                  machine,
                  jsonEncode({
                    'backup': _backup,
                    'destination_bot_id': _chats ? _bot : null,
                  }),
                ),
              )
              as Map<String, dynamic>;
      if (mounted) {
        setState(() {
          _decisions.clear();
          _preview = preview;
        });
      }
    } catch (_) {
      if (mounted) setState(() => _error = _reviewFailure);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _apply() => _submitImport(observeOnly: false);

  Future<void> _checkImport() async {
    if (_busy || !_unknown || !widget.isCurrent()) return;
    setState(() => _busy = true);
    try {
      await _submitImport(observeOnly: true);
      if (!mounted) return;
      setState(() => _busy = false);
      if (widget.isCurrent() && ModalRoute.of(context)?.isCurrent == true) {
        Navigator.of(context).pop(true);
      }
    } catch (_) {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _submitImport({required bool observeOnly}) async {
    final preview = _preview!;
    _sent = false;
    if (!widget.isCurrent()) throw const FormatException();
    setState(() => _error = null);
    if (_shortcuts) {
      final current =
          jsonDecode(await widget.bridge.shortcutSettings())
              as Map<String, dynamic>;
      if (!mounted ||
          !widget.isCurrent() ||
          jsonEncode(current['overrides']) != jsonEncode(_shortcutBaseline)) {
        throw const FormatException();
      }
      _sent = true;
      final shortcuts = DeviceShortcuts.of(widget.bridge);
      if (!await shortcuts.save(jsonEncode(_backup))) {
        unawaited(shortcuts.load().catchError((Object _) {}));
      }
      return;
    }
    final collisions = _collisions.toList()
      ..sort((a, b) => (a['key']['position'] as int).compareTo(b['key']['position'] as int));
    final decisions = [
      for (final collision in collisions)
        {'key': collision['key'], 'choice': _decisions[collision['key']['position']]},
    ];
    final machine = widget.machineId;
    if (machine == null) throw const FormatException();
    _sent = true;
    final outcome = await widget.bridge.applyBackupImport(
      machine,
      jsonEncode({
        'preview_id': preview['id'],
        'expected_revision': preview['revision'],
        'decisions': decisions,
        'observe_only': observeOnly,
      }),
    );
    if (outcome == api.BackupImportOutcome.refused) {
      _sent = observeOnly;
      throw const FormatException();
    }
  }

  void _importFailed() {
    if (!widget.isCurrent()) return;
    final sent = _sent;
    setState(() {
      if (sent) {
        _unknown = true;
      } else {
        _preview = null;
        _decisions.clear();
      }
    });
    if (!sent) showPhoneBanner(context, "Couldn't import. Preview again.");
  }

  Future<void> _importNow() async {
    if (_busy || !_ready || _unknown) return;
    setState(() => _busy = true);
    try {
      await _apply();
      if (!mounted) return;
      setState(() => _busy = false);
      Navigator.of(context).pop(true);
    } catch (_) {
      if (!mounted) return;
      setState(() => _busy = false);
      _importFailed();
    }
  }

  /// The one footer action: Preview, then Import, then Check status after an
  /// import that wasn't confirmed.
  Widget _action() {
    if (_unknown) {
      return PhoneSheetAction(
        label: _busy ? 'Checking…' : 'Check status',
        onPressed: _busy || _shortcuts || !widget.isCurrent()
            ? null
            : _checkImport,
      );
    }
    if (_preview != null) {
      return PhoneSheetAction(
        label: _busy ? 'Importing…' : 'Import',
        onPressed: _busy || !_ready ? null : _importNow,
      );
    }
    return PhoneSheetAction(
      label: _busy ? 'Working…' : 'Preview',
      onPressed:
          _busy ||
              _backup == null ||
              _needsMachine ||
              (_chats && _bot == null)
          ? null
          : _review,
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final preview = _preview;
    return PopScope(
      canPop: !_busy,
      child: GrabberSheetBody(
        footer: _action(),
        children: [
          const PhoneSheetTitle('Import'),
          PhoneField(
            label: 'File',
            child: Row(
              children: [
                PhoneRowButton(
                  label: 'Choose file',
                  onPressed: _busy || _unknown ? null : _choose,
                ),
                const SizedBox(width: 10.8),
                Expanded(
                  child: Text(
                    _filename ?? 'No file chosen',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(color: colors.textMuted, fontSize: 12),
                  ),
                ),
              ],
            ),
          ),
          if (_needsMachine)
            const SettingsNote(_chooseMachine)
          else if (_chats) ...[
            const SizedBox(height: 14.4),
            ValueListenableBuilder<List<dynamic>>(
              valueListenable: widget.bots,
              builder: (context, bots, _) => PhoneSettingsDropdown<String>(
                initialValue: _bot,
                title: 'Add chats to',
                hint: const Text('Choose a bot'),
                items: [
                  for (final bot in widget.isCurrent() ? bots : <dynamic>[])
                    DropdownMenuItem(
                      value: bot['id'] as String,
                      child: Text(bot['name'] as String),
                    ),
                ],
                onChanged: _busy || _unknown || !widget.isCurrent()
                    ? null
                    : (value) => setState(() {
                        _bot = value;
                        _preview = null;
                        _error = null;
                      }),
              ),
            ),
          ],
          if (preview != null) ...[
            const SizedBox(height: 14.4),
            PhoneSettingsCard(
              children: [
                PhoneSettingsTile(
                  title: _shortcuts
                      ? '${preview['items']} custom shortcuts'
                      : '${preview['items']} items, '
                            '${preview['messages']} messages',
                  subtitle: _shortcuts ? 'Replaces your shortcuts' : null,
                ),
                for (final item in _collisions)
                  PhoneSettingsDropdown<String>(
                    key: ValueKey(
                      'import-${preview['id']}-${item['key']['position']}',
                    ),
                    row: true,
                    title: item['name'] as String,
                    initialValue: _decisions[item['key']['position']],
                    hint: const Text('Choose'),
                    items: [
                      const DropdownMenuItem(value: 'skip', child: Text('Skip')),
                      DropdownMenuItem(
                        value: 'keep_both',
                        child: Text('Keep both as ${item['copy_name']}'),
                      ),
                    ],
                    onChanged: _busy || _unknown
                        ? null
                        : (choice) {
                            if (choice != null) {
                              setState(
                                () => _decisions[item['key']['position']
                                        as int] =
                                    choice,
                              );
                            }
                          },
                  ),
              ],
            ),
          ],
          if (preview?['blocked_reason'] case final String reason)
            SettingsNote(reason),
          if (_unknown) const SettingsNote("Couldn't confirm the import."),
          if (_error case final error?) SettingsNote(error),
        ],
      ),
    );
  }
}
