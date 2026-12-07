import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'phone_settings_detail.dart' show SettingsRead;
import 'phone_settings_dropdown.dart';
import 'phone_settings_shell.dart' show PhoneSettingsChoices;
import 'settings_disclosure.dart';
import 'settings_form_dialog.dart';
import 'settings_widgets.dart';

/// The mock's "Add extension" row: an instruction bundle typed here, or an
/// extension file's JSON pasted in.
Future<bool?> addExtension(
  BuildContext context,
  KantoBridge bridge,
  String machineId,
) async {
  final kind = await showPhoneChoiceSheet<String>(
    context,
    title: 'Add extension',
    choices: const [
      PhoneChoice('instructions', 'Instruction bundle', icon: 'file'),
      PhoneChoice('import', 'Extension file', icon: 'download'),
    ],
  );
  if (kind == null || !context.mounted) return null;
  final name = TextEditingController();
  final version = TextEditingController(text: '1.0.0');
  final text = TextEditingController();
  final id = 'extension-${DateTime.now().microsecondsSinceEpoch}';
  return showPhoneDialog<bool>(
    context: context,
    builder: (_) => Align(
      alignment: Alignment.bottomCenter,
      child: SettingsFormDialog(
        title: kind == 'import' ? 'Import extension' : 'Add instruction bundle',
        subtitle: 'Starts off',
        controllers: [name, version, text],
        saveLabel: 'Install',
        failureMessage: kind == 'instructions'
            ? "Couldn't save the instructions."
            : null,
        fields: [
          if (kind == 'import')
            PhoneField(
              label: 'Extension JSON',
              child: TextFormField(
                controller: text,
                minLines: 8,
                maxLines: 16,
                validator: (value) => value == null || value.trim().isEmpty
                    ? 'Paste a Kanto extension JSON file.'
                    : null,
              ),
            )
          else ...[
            PhoneField(
              label: 'Name',
              child: TextFormField(
                controller: name,
                validator: (v) =>
                    v == null || v.trim().isEmpty ? 'Enter a name.' : null,
              ),
            ),
            PhoneField(
              label: 'Version',
              child: TextFormField(controller: version),
            ),
            PhoneField(
              label: 'Instructions',
              child: TextFormField(
                controller: text,
                minLines: 6,
                maxLines: 16,
              ),
            ),
          ],
        ],
        onSave: () => bridge.installExtension(
          machineId,
          jsonEncode({
            'expected_revision': null,
            'bundle': kind == 'import'
                ? jsonDecode(text.text)
                : {
                    'kind': 'instructions',
                    'id': id,
                    'name': name.text,
                    'version': version.text,
                    'text': text.text,
                  },
          }),
        ),
      ),
    ),
  );
}

/// The mock's "Add server" row: a new server's form, or a pasted MCP config.
Future<bool?> addMcpServer(
  BuildContext context,
  KantoBridge bridge,
  String machineId,
) async {
  final how = await showPhoneChoiceSheet<bool>(
    context,
    title: 'Add server',
    choices: const [
      PhoneChoice(false, 'New server', icon: 'plug'),
      PhoneChoice(true, 'Import JSON…', icon: 'download'),
    ],
  );
  if (how == null || !context.mounted) return null;
  final importing = how;
  final name = TextEditingController();
  final address = TextEditingController();
  final command = TextEditingController();
  final arguments = TextEditingController(text: '[]');
  final environment = TextEditingController(text: '[]');
  var project = '';
  final json = TextEditingController();
  var local = false;
  final id = 'mcp-${DateTime.now().microsecondsSinceEpoch}';
  final mono = TextStyle(
    fontFamily: 'Phone Mono',
    fontSize: 13,
    color: KantoColors.of(context).textPrimary,
  );
  return showPhoneDialog<bool>(
    context: context,
    builder: (_) => StatefulBuilder(
      builder: (context, setState) => Align(
        alignment: Alignment.bottomCenter,
        child: SettingsFormDialog(
          title: importing ? 'Import server' : 'Add server',
          subtitle: 'Starts off',
          controllers: [
            name,
            address,
            command,
            arguments,
            environment,
            json,
          ],
          fields: [
            if (importing)
              PhoneField(
                label: 'Server JSON',
                child: TextFormField(
                  controller: json,
                  minLines: 8,
                  maxLines: 16,
                  style: mono,
                ),
              )
            else ...[
              PhoneField(
                label: 'Name',
                child: TextFormField(
                  controller: name,
                  validator: (v) =>
                      v == null || v.trim().isEmpty ? 'Enter a name.' : null,
                ),
              ),
              PhoneField(
                label: 'Runs',
                child: Semantics(
                  label: 'Where it runs',
                  container: true,
                  child: PhoneSettingsChoices<bool>(
                    value: local,
                    expand: true,
                    options: const [(false, 'Remote'), (true, 'Local command')],
                    onChanged: (v) => setState(() => local = v),
                  ),
                ),
              ),
              if (!local) ...[
                PhoneField(
                  label: 'Address',
                  child: TextFormField(
                    controller: address,
                    style: mono,
                    decoration: const InputDecoration(
                      hintText: 'https://example.com/mcp',
                    ),
                  ),
                ),
                const SettingsNote(
                  'Save first, then choose this server under Secrets.',
                ),
              ] else ...[
                PhoneField(
                  label: 'Command',
                  child: TextFormField(
                    controller: command,
                    style: mono,
                    decoration: const InputDecoration(hintText: 'npx'),
                  ),
                ),
                PhoneField(
                  label: 'Arguments',
                  hint: 'A JSON list of strings.',
                  child: TextFormField(controller: arguments, style: mono),
                ),
                SettingsDisclosure(
                  title: 'Advanced',
                  indent: 0,
                  children: [
                    _McpProjectField(
                      bridge: bridge,
                      machineId: machineId,
                      value: project,
                      onChanged: (value) => project = value,
                    ),
                    const SizedBox(height: 14.4),
                    PhoneField(
                      label: 'Secrets',
                      child: TextFormField(
                        controller: environment,
                        style: mono,
                      ),
                    ),
                  ],
                ),
              ],
              const SettingsNote(
                'Use secret names for credentials, never arguments. Servers '
                'aren’t sandboxed.',
              ),
            ],
          ],
          onSave: () async {
            final pasted = importing ? _serverJson(json.text) : null;
            // A standard MCP config goes to the machine as pasted: it moves
            // each env value into Secrets and keeps only the secret's name.
            if (pasted != null && pasted.containsKey('mcpServers')) {
              await bridge.importMcpServers(machineId, json.text);
              return;
            }
            await bridge.saveMcpServer(
              machineId,
              jsonEncode({
                'expected_revision': null,
                'definition':
                    pasted ??
                    {
                      'id': id,
                      'label': name.text,
                      'transport': local
                          ? {
                              'kind': 'stdio',
                              'executable': command.text,
                              'arguments': jsonDecode(arguments.text),
                              'project_id': project,
                              'environment': jsonDecode(environment.text),
                            }
                          : {
                              'kind': 'streamable_http',
                              'endpoint': address.text,
                              'bearer': null,
                            },
                    },
              }),
            );
          },
        ),
      ),
    ),
  );
}

class _McpProjectField extends StatefulWidget {
  const _McpProjectField({
    required this.bridge,
    required this.machineId,
    required this.value,
    required this.onChanged,
  });

  final KantoBridge bridge;
  final String machineId;
  final String value;
  final ValueChanged<String> onChanged;

  @override
  State<_McpProjectField> createState() => _McpProjectFieldState();
}

class _McpProjectFieldState extends State<_McpProjectField> {
  final _projects = SettingsRead<List<api.ProjectChoice>>();

  @override
  void initState() {
    super.initState();
    _projects.load(
      () => widget.bridge.botProjects(widget.machineId),
      () => setState(() {}),
    );
  }

  @override
  void dispose() {
    _projects.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final projects = _projects.value;
    // The dropdown labels itself.
    return PhoneSettingsDropdown<String>(
      key: ValueKey(projects),
      title: 'Project',
      initialValue: projects == null
          ? null
          : projects.any((choice) => choice.value == widget.value)
          ? widget.value
          : '',
      items: [
        const DropdownMenuItem(value: '', child: Text('None')),
        for (final project in projects ?? const <api.ProjectChoice>[])
          DropdownMenuItem(value: project.value, child: Text(project.label)),
      ],
      onChanged: projects == null
          ? null
          : (value) => widget.onChanged(value!),
    );
  }
}

/// The pasted JSON as an object; anything else can't be saved.
Map<String, dynamic> _serverJson(String text) {
  try {
    if (jsonDecode(text) case final Map<String, dynamic> value) return value;
  } on FormatException {
    // Read below.
  }
  throw const SettingsFormMessage("Couldn't read the JSON.");
}
