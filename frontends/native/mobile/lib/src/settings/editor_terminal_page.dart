import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../grabber_sheet.dart';
import '../loading_spinner.dart';
import '../phone_motion.dart';
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'settings_disclosure.dart';
import 'phone_settings_detail.dart';
import 'phone_preferences.dart';
import 'settings_form_dialog.dart';
import 'settings_widgets.dart';

class EditorTerminalPage extends StatefulWidget {
  const EditorTerminalPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });
  final KantoBridge bridge;
  final String? machineId;

  @override
  State<EditorTerminalPage> createState() => _EditorTerminalPageState();
}

class _EditorTerminalPageState extends State<EditorTerminalPage> {
  late String? _machineId = widget.machineId;
  Map<String, dynamic>? _configuration;
  final _read = SettingsRead<Map<String, dynamic>>();
  final _feedback = PhoneSettingsFeedback();
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(EditorTerminalPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId ||
        oldWidget.bridge != widget.bridge) {
      _reset(widget.machineId);
    }
  }

  @override
  void dispose() {
    _read.cancel();
    _feedback.clear();
    super.dispose();
  }

  void _reset(String? machineId) {
    _read.cancel(clear: true);
    _feedback.clear();
    _machineId = machineId;
    _configuration = null;
    _busy = false;
    _load();
  }

  Future<void> _load() async {
    final id = _machineId;
    final bridge = widget.bridge;
    if (id == null || _busy) return;
    await _read.load(
      () async =>
          jsonDecode(await bridge.editorSettings(id)) as Map<String, dynamic>,
      () => setState(() => _configuration = _read.value),
    );
  }

  Map<String, dynamic> get _editor => _editorOf(_configuration!);

  Map<String, dynamic> _editorOf(Map<String, dynamic> configuration) =>
      configuration['preferences']['editor'] as Map<String, dynamic>;

  Future<void> _save(
    void Function(Map<String, dynamic>) change, {
    Map<String, dynamic>? baseline,
    String? machine,
    KantoBridge? source,
  }) async {
    final id = machine ?? _machineId!;
    final bridge = source ?? widget.bridge;
    if (!mounted || id != _machineId || bridge != widget.bridge) {
      throw StateError('Machine changed');
    }
    _read.cancel();
    final next =
        jsonDecode(jsonEncode(baseline ?? _configuration))
            as Map<String, dynamic>;
    change(next['preferences']['editor'] as Map<String, dynamic>);
    final saved =
        jsonDecode(await bridge.saveEditorSettings(id, jsonEncode(next)))
            as Map<String, dynamic>;
    if (mounted && id == _machineId && bridge == widget.bridge) {
      setState(() => _configuration = saved);
    }
  }

  Future<Map<String, dynamic>> _reviewBaseline(
    String machine,
    KantoBridge bridge,
  ) async {
    final next =
        jsonDecode(await bridge.editorSettings(machine)) as Map<String, dynamic>;
    if (!mounted || machine != _machineId || widget.bridge != bridge) {
      throw StateError('Machine changed');
    }
    setState(() => _configuration = next);
    return next;
  }

  Future<void> _program(String key, String title) async {
    _feedback.clear();
    final machine = _machineId!;
    final bridge = widget.bridge;
    var baseline = _configuration!;
    Map<String, dynamic>? command() =>
        _editorOf(baseline)[key] as Map<String, dynamic>?;
    String executable() => command()?['executable'] as String? ?? '';
    String encodedArguments() => jsonEncode(command()?['arguments'] ?? []);
    final program = TextEditingController(text: executable());
    final arguments = TextEditingController(text: encodedArguments());
    var commandRemoved = false;
    List<String> parseArguments() {
      final value = jsonDecode(arguments.text);
      if (value is! List || value.any((item) => item is! String)) {
        throw const FormatException();
      }
      return value.cast<String>();
    }

    await showPhoneDialog<bool>(
      context: context,
      builder: (sheet) => Align(
        alignment: Alignment.bottomCenter,
        child: SettingsFormDialog(
        title: title,
        subtitle: key == 'shell' ? 'New terminals use this' : null,
        controllers: [program, arguments],
        fields: [
          PhoneField(
            label: 'Program',
            child: TextFormField(
              controller: program,
              autofocus: true,
              decoration: InputDecoration(
                hintText: key == 'shell' ? '/bin/zsh' : 'code',
              ),
            ),
          ),
          PhoneField(
            label: 'Arguments',
            hint: 'A JSON list of strings.',
            child: TextFormField(
              controller: arguments,
              minLines: 3,
              maxLines: 6,
              decoration: const InputDecoration(hintText: '["--wait"]'),
            ),
          ),
          if (key == 'external_editor')
            const SettingsNote(
              'Graphical editors need a wait option, like code --wait.',
            ),
        ],
        onSave: () async {
          final path = program.text.trim();
          if (commandRemoved) {
            final restore = await showPhoneChoiceSheet<bool>(
              sheet,
              title: 'This command was removed elsewhere',
              choices: [
                PhoneChoice(true, 'Restore command', enabled: path.isNotEmpty),
                const PhoneChoice(false, 'Discard edits'),
              ],
            );
            if (!sheet.mounted) return;
            if (restore == false) return;
            if (restore != true) {
              throw const SettingsFormMessage(
                'Restore the command or discard your edits.',
              );
            }
          }
          List<String> args;
          try {
            args = path.isEmpty ? const [] : parseArguments();
          } on FormatException {
            throw const SettingsFormMessage('Enter a JSON list of arguments.');
          }
          final changedProgram = path != executable();
          final changedArguments = jsonEncode(args) != encodedArguments();
          try {
            await _save(
              (editor) => editor[key] = path.isEmpty
                  ? null
                  : {'executable': path, 'arguments': args},
              baseline: baseline,
              machine: machine,
              source: bridge,
            );
          } on SettingsSaveRefusal catch (error) {
            if (error != SettingsSaveRefusal.conflict) rethrow;
            final hadCommand = command() != null;
            baseline = await _reviewBaseline(machine, bridge);
            if (!sheet.mounted) return;
            if (hadCommand &&
                command() == null &&
                (changedProgram || changedArguments)) {
              commandRemoved = true;
              throw const SettingsFormMessage(
                'This command was removed elsewhere. Review and save again.',
              );
            }
            commandRemoved = false;
            if (!changedProgram) program.text = executable();
            if (!changedArguments) arguments.text = encodedArguments();
            throw const SettingsFormMessage(
              'Settings changed elsewhere. Review and save again.',
            );
          }
        },
      ),
      ),
    );
  }

  Future<void> _language([String? identity]) async {
    _feedback.clear();
    final machine = _machineId!;
    final bridge = widget.bridge;
    var baseline = _configuration!;
    List<dynamic> rows() => _editorOf(baseline)['language_servers'] as List;
    Map<String, dynamic>? savedRow() {
      for (final row in rows()) {
        if (row['language'] == identity) return row as Map<String, dynamic>;
      }
      return null;
    }

    final row = savedRow();
    final language = TextEditingController(text: identity ?? '');
    final server = TextEditingController(
      text: row?['server_id'] as String? ?? '',
    );
    var formatting = row?['formatting'] as bool? ?? true;
    var diagnostics = row?['diagnostics'] as bool? ?? true;
    await showPhoneDialog<bool>(
      context: context,
      builder: (_) => StatefulBuilder(
        builder: (context, update) {
          Future<void> submit({bool remove = false}) async {
            final previous = savedRow();
            if (identity != null && previous == null) {
              if (remove) return;
              throw const SettingsFormMessage('This language was removed.');
            }
            final editedLanguage = language.text.trim();
            final editedServer = server.text.trim();
            final changedLanguage = editedLanguage != identity;
            final changedServer = editedServer != (previous?['server_id'] ?? '');
            final changedFormatting = formatting != previous?['formatting'];
            final changedDiagnostics = diagnostics != previous?['diagnostics'];
            try {
              await _save((editor) {
                final languages = editor['language_servers'] as List<dynamic>;
                final index = languages.indexWhere(
                  (row) => row['language'] == identity,
                );
                if (remove) {
                  languages.removeAt(index);
                  return;
                }
                final next = {
                  'language': editedLanguage,
                  'server_id': editedServer.isEmpty ? null : editedServer,
                  'formatting': formatting,
                  'diagnostics': diagnostics,
                };
                if (identity == null) {
                  languages.add(next);
                } else {
                  languages[index] = next;
                }
              }, baseline: baseline, machine: machine, source: bridge);
            } on SettingsSaveRefusal catch (error) {
              if (error != SettingsSaveRefusal.conflict) rethrow;
              baseline = await _reviewBaseline(machine, bridge);
              if (!context.mounted) return;
              final latest = savedRow();
              if (identity != null && latest == null) {
                if (remove) return;
                throw const SettingsFormMessage('This language was removed.');
              }
              if (latest != null) {
                if (!changedLanguage) {
                  language.text = latest['language'] as String;
                }
                if (!changedServer) {
                  server.text = latest['server_id'] as String? ?? '';
                }
                update(() {
                  if (!changedFormatting) {
                    formatting = latest['formatting'] as bool;
                  }
                  if (!changedDiagnostics) {
                    diagnostics = latest['diagnostics'] as bool;
                  }
                });
              }
              throw SettingsFormMessage(
                remove
                    ? 'Settings changed elsewhere. Review before removing.'
                    : 'Settings changed elsewhere. Review and save again.',
              );
            }
          }

          return Align(
            alignment: Alignment.bottomCenter,
            child: SettingsFormDialog(
            title: identity ?? 'Add language',
            controllers: [language, server],
            fields: [
              PhoneField(
                label: 'Language',
                child: TextFormField(
                controller: language,
                autofocus: true,
                decoration: const InputDecoration(hintText: 'rust'),
                validator: (value) {
                  if (value == null || value.trim().isEmpty) {
                    return 'Enter a language.';
                  }
                  if (rows().any(
                    (row) =>
                        row['language'] != identity &&
                        (row['language'] as String).toLowerCase() ==
                            value.trim().toLowerCase(),
                  )) {
                    return 'That language is already set up.';
                  }
                  return null;
                },
                ),
              ),
              PhoneField(
                label: 'Server',
                hint: 'Leave empty to turn this language off.',
                child: TextFormField(
                  controller: server,
                  decoration: const InputDecoration(hintText: 'rust-analyzer'),
                ),
              ),
              PhoneSettingsCard(
                children: [
                  PhoneSettingsTile(
                    title: 'Formatting',
                    trailing: PhoneSettingsSwitch(
                      value: formatting,
                      onChanged: (value) => update(() => formatting = value),
                    ),
                  ),
                  PhoneSettingsTile(
                    title: 'Diagnostics',
                    trailing: PhoneSettingsSwitch(
                      value: diagnostics,
                      onChanged: (value) => update(() => diagnostics = value),
                    ),
                  ),
                ],
              ),
            ],
            onRemove: identity == null ? null : () => submit(remove: true),
            onSave: () => submit(),
            ),
          );
        },
      ),
    );
  }

  Future<void> _vim(bool value) async {
    final finish = _feedback.begin(context);
    final id = _machineId;
    final bridge = widget.bridge;
    setState(() => _busy = true);
    try {
      await _save((editor) => editor['vim_mode'] = value);
    } catch (_) {
      finish("Couldn't save the Vim setting.");
    } finally {
      if (mounted && id == _machineId && bridge == widget.bridge) {
        setState(() => _busy = false);
        _load();
      }
    }
  }

  @override
  Widget build(BuildContext context) => PhoneSettingsDetail(
    referenceStyle: true,
    title: 'Editor & terminal',
    surfaceColor: focusSettingsBackground(context),
    machinePicker: PhoneSettingsMachinePicker(
      referenceStyle: true,
      bridge: widget.bridge,
      value: _machineId,
      onChanged: _busy ? null : (id) => setState(() => _reset(id)),
    ),
    onRefresh: () {
      _feedback.clear();
      return _load();
    },
    children: [
      if (_machineId == null)
        const SettingsNote('No machine is chosen.')
      else if (_configuration == null)
        const LoadingSpinner('Loading'),
      if (_configuration != null) ...[
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Editor',
          child: PhoneSettingsCard(
            children: [
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'External editor',
                subtitle:
                    _editor['external_editor']?['executable'] as String? ??
                    'Built-in editor',
                onTap: _busy
                    ? null
                    : () => _program('external_editor', 'External editor'),
              ),
              PhoneSettingsTile(
                title: 'Vim keys',
                subtitle: 'In the terminal editor',
                trailing: PhoneSettingsSwitch(
                  value: _editor['vim_mode'] as bool,
                  onChanged: _busy ? null : _vim,
                ),
              ),
            ],
          ),
        ),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Terminal',
          child: PhoneSettingsCard(
            children: [
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'Shell',
                subtitle:
                    _editor['shell']?['executable'] as String? ??
                    'System default',
                onTap: _busy ? null : () => _program('shell', 'Shell'),
              ),
            ],
          ),
        ),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Language servers',
          child: PhoneSettingsCard(
            children: [
              if ((_editor['language_servers'] as List<dynamic>).isEmpty)
                const PhoneEmptyLine('Using the default for each language'),
              for (final row in _editor['language_servers'] as List<dynamic>)
                PhoneSettingsTile(
                  title: row['language'] as String,
                  subtitle: row['server_id'] as String? ?? 'Off',
                  onTap: _busy
                      ? null
                      : () => _language(row['language'] as String),
                ),
              PhoneAddRow(
                label: 'Add language',
                onTap: _busy ? null : () => _language(),
              ),
            ],
          ),
        ),
        SettingsDisclosure(
          title: 'More settings',
          children: [
            PhoneSettingsCard(
              children: [
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Language server access',
                  onTap: _busy ? null : _access,
                ),
              ],
            ),
          ],
        ),
      ],
    ],
  );

  Future<void> _access() async {
    _feedback.clear();
    var codeTools = _editor['code_tools'] as bool? ?? false;
    var format = _editor['format_after_edits'] as bool? ?? false;
    await showPhoneDialog<bool>(
      context: context,
      builder: (_) => StatefulBuilder(
        builder: (context, update) => Align(
          alignment: Alignment.bottomCenter,
          child: SettingsFormDialog(
          title: 'Language server access',
          controllers: const [],
          fields: [
            PhoneSettingsTile(
              title: 'Code tools for the agent',
              trailing: PhoneSettingsSwitch(
                value: codeTools,
                onChanged: (value) => update(() => codeTools = value),
              ),
            ),
            PhoneSettingsTile(
              title: 'Format files after agent edits',
              trailing: PhoneSettingsSwitch(
                value: format,
                onChanged: (value) => update(() => format = value),
              ),
            ),
          ],
          onSave: () => _save((editor) {
            editor['code_tools'] = codeTools;
            editor['format_after_edits'] = format;
          }),
          ),
        ),
      ),
    );
  }
}
