import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../mock_icons.dart';
import '../phone_motion.dart' show phoneReducedMotion, showPhoneDialog;
import '../rust/api.dart' as api;
import 'connector_setup_dialog.dart';
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'phone_settings_shell.dart' show PhoneSettingsRoute;
import 'settings_form_dialog.dart';
import 'settings_widgets.dart';

/// The configured connections on the selected machine.
class ConnectorsPage extends StatefulWidget {
  const ConnectorsPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<ConnectorsPage> createState() => _ConnectorsPageState();
}

class _ConnectorsPageState extends State<ConnectorsPage> {
  late String? _machineId = widget.machineId;
  final _connectors = SettingsRead<List<api.ConnectorRow>>();
  final _setupRead = SettingsRead<bool?>();
  final _feedback = PhoneSettingsFeedback();
  bool _opening = false;

  @override
  void initState() {
    super.initState();
    _reload();
  }

  @override
  void didUpdateWidget(ConnectorsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _select(widget.machineId);
    }
  }

  @override
  void dispose() {
    _connectors.cancel();
    _setupRead.cancel();
    _feedback.clear();
    super.dispose();
  }

  void _select(String? machineId) {
    _connectors.cancel(clear: true);
    _setupRead.cancel();
    _feedback.clear();
    setState(() {
      _machineId = machineId;
      _opening = false;
    });
    _reload();
  }

  void _setup(BuildContext anchor, String service) {
    final machineId = _machineId;
    if (machineId == null || _opening) return;
    final bridge = widget.bridge;
    final finish = _feedback.begin(anchor);
    _opening = true;
    var attempts = 0;
    var rejected = false;
    _setupRead.load(
      () async {
        if (!anchor.mounted || ModalRoute.of(anchor)?.isCurrent == false) {
          return null;
        }
        try {
          return await setupConnector(anchor, bridge, machineId, service);
        } catch (_) {
          if (++attempts < 3) rethrow;
          rejected = true;
          return null;
        }
      },
      () {
        _opening = false;
        if (rejected) finish("Couldn't open the connection.");
        if (_setupRead.value == true) _reload();
      },
    );
  }

  Future<void> _reload() async {
    final machineId = _machineId;
    if (machineId == null) return;
    final bridge = widget.bridge;
    await _connectors.load(
      () => bridge.connectorsList(machineId),
      () => setState(() {}),
    );
  }

  Future<void> _open(api.ConnectorRow connector) async {
    final machine = _machineId!;
    final bridge = widget.bridge;
    await Navigator.of(context).push<void>(
      PhoneSettingsRoute<void>(
        reducedMotion: phoneReducedMotion(context),
        builder: (_) => _ConnectionDetail(
          bridge: bridge,
          machine: machine,
          connector: connector,
        ),
      ),
    );
    if (mounted && _machineId == machine && widget.bridge == bridge) {
      await _reload();
    }
  }

  @override
  Widget build(BuildContext context) => PhoneSettingsDetail(
    title: 'Connectors',
    referenceStyle: true,
    surfaceColor: focusSettingsBackground(context),
    onRefresh: _reload,
    machinePicker: PhoneSettingsMachinePicker(
      bridge: widget.bridge,
      value: _machineId,
      referenceStyle: true,
      onChanged: _select,
    ),
    children: [
      if (_machineId == null)
        const SettingsNote('No machine is chosen.')
      else ...[
        if (_connectors.value case final rows? when rows.isNotEmpty)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Connected',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                for (final connector in rows)
                  PhoneSettingsTile(
                    title: connector.label,
                    iconWidget: ServiceMark(connector.service),
                    subtitle: connector.status == 'Connected'
                        ? connector.service
                        : '${connector.service} · ${connector.status}',
                    onTap: () => _open(connector),
                  ),
              ],
            ),
          ),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Add a connection',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              for (final (service, name, tagline) in const [
                ('telegram', 'Telegram', 'Chat with your bots from Telegram'),
                ('discord', 'Discord', 'Bring a bot into your server'),
                ('slack', 'Slack', 'Add a bot to your workspace'),
              ])
                Builder(
                  key: ValueKey((widget.bridge, _machineId, service)),
                  builder: (anchor) => PhoneSettingsTile(
                    title: name,
                    subtitle: tagline,
                    iconWidget: ServiceMark(name),
                    onTap: () => _setup(anchor, service),
                  ),
                ),
            ],
          ),
        ),
      ],
    ],
  );
}

/// A chat service's filled brand tile with its white line glyph, as the
/// mock's ServiceMark on a phone.
class ServiceMark extends StatelessWidget {
  const ServiceMark(this.service, {super.key});

  final String service;

  @override
  Widget build(BuildContext context) {
    final (color, icon) = switch (service.toLowerCase()) {
      'telegram' => (const Color(0xff2aabee), 'send'),
      'discord' => (const Color(0xff5865f2), 'gamepad'),
      'slack' => (const Color(0xff611f69), 'hash'),
      _ => (const Color(0xff5c6370), 'plug'),
    };
    return Container(
      width: 27,
      height: 27,
      decoration: BoxDecoration(
        color: color,
        borderRadius: BorderRadius.circular(7.2),
      ),
      alignment: Alignment.center,
      child: MockIcon(icon, size: 14.4, color: const Color(0xffffffff)),
    );
  }
}

class _ConnectionDetail extends StatefulWidget {
  const _ConnectionDetail({
    required this.bridge,
    required this.machine,
    required this.connector,
  });

  final KantoBridge bridge;
  final String machine;
  final api.ConnectorRow connector;

  @override
  State<_ConnectionDetail> createState() => _ConnectionDetailState();
}

class _ConnectionDetailState extends State<_ConnectionDetail> {
  final _detail = SettingsRead<api.PhoneConnectorDetail>();
  final _grants = SettingsRead<api.PhoneSenderGrantPage>();
  final _feedback = PhoneSettingsFeedback();
  bool _busy = false;
  String? _checkedIdentity;

  @override
  void initState() {
    super.initState();
    _reload();
  }

  @override
  void dispose() {
    _detail.cancel();
    _grants.cancel();
    _feedback.clear();
    super.dispose();
  }

  Future<void> _reload() async {
    final id = widget.connector.id;
    await Future.wait([
      _detail.load(
        () => widget.bridge.connectorDetail(widget.machine, id),
        () => setState(() {}),
      ),
      _grants.load(
        () => widget.bridge.connectorSenderGrants(widget.machine, id, null, 50),
        () => setState(() {}),
      ),
    ]);
  }

  void _moreGrants(api.PhoneSenderGrantPage page) {
    _grants.load(() async {
      final next = await widget.bridge.connectorSenderGrants(
        widget.machine,
        widget.connector.id,
        page.nextAfter,
        50,
      );
      return api.PhoneSenderGrantPage(
        items: [...page.items, ...next.items],
        nextAfter: next.nextAfter,
        hasMore: next.hasMore,
      );
    }, () => setState(() {}));
  }

  Map<String, dynamic> _reference(api.PhoneConnectorDetail detail) => {
    'id': detail.id,
    'expected_revision': detail.revision,
  };

  Future<void> _check(
    api.PhoneConnectorDetail detail, {
    bool activate = false,
  }) async {
    if (_busy) return;
    final previous = detail.activeConnectionId;
    final switching = activate && previous != null && previous != detail.id;
    if (switching) {
      final confirmed = await confirmPhoneAction(
        context: context,
        title: 'Switch connections?',
        message: 'This will disconnect the bot’s current connection.',
        confirmLabel: 'Switch',
        danger: false,
      );
      if (!confirmed || !mounted || _busy) return;
    }

    final finish = _feedback.begin(context);
    setState(() {
      _busy = true;
      _checkedIdentity = null;
    });
    try {
      final request = jsonEncode(
        switching
            ? {
                'bot_id': detail.botId,
                'expected_binding_revision': detail.bindingRevision,
                'expected_connection_id': previous,
                'connection_id': detail.id,
                'expected_connection_revision': detail.revision,
              }
            : _reference(detail),
      );
      if (activate) {
        await widget.bridge.activateConnector(widget.machine, request);
      } else {
        final identity = await widget.bridge.checkConnectorCredentials(
          widget.machine,
          request,
        );
        if (mounted) setState(() => _checkedIdentity = identity);
      }
    } catch (_) {
      if (mounted) {
        finish(
          activate
              ? "Couldn't activate the connection."
              : "Couldn't check credentials.",
        );
      }
    } finally {
      if (mounted) {
        setState(() => _busy = false);
        await _reload();
      }
    }
  }

  Future<void> _grant(
    api.PhoneConnectorDetail detail,
    Map<String, dynamic> access, [
    api.PhoneSenderGrant? grant,
  ]) async {
    final previous = grant == null
        ? null
        : jsonDecode(grant.restrictions) as Map<String, dynamic>;
    final senders = (access['sender_ids'] as List).cast<String>();
    final destinations = (access['destinations'] as List)
        .cast<Map<String, dynamic>>();
    String? sender = previous?['sender_id'] as String?;
    int? destination;
    final inference = previous?['inference'] as Map?;
    final limits = previous?['limits'] as Map?;
    final fields = {
      'Provider ID': TextEditingController(text: inference?['provider_id'] as String?),
      'Provider account ID': TextEditingController(text: inference?['account_id'] as String?),
      'Model ID': TextEditingController(text: inference?['model_id'] as String?),
      'Project ID (optional)': TextEditingController(text: previous?['project_directory_id'] as String?),
      'Model attempts': TextEditingController(text: limits?['model_attempts']?.toString()),
      'Tool calls': TextEditingController(text: limits?['tool_calls']?.toString() ?? '0'),
      'Seconds': TextEditingController(text: limits?['elapsed_seconds']?.toString()),
    };
    final tools = (previous?['tools'] as List? ?? []).cast<String>().toSet();
    final saved = await showPhoneDialog<bool>(
      context: context,
      builder: (_) => StatefulBuilder(
        builder: (sheet, update) => Align(
          alignment: Alignment.bottomCenter,
          child: SettingsFormDialog(
            title: grant == null ? 'Allow a sender' : 'Edit sender access',
            controllers: fields.values.toList(),
            saveLabel: 'Allow sender',
            fields: [
              if (previous != null)
                SettingsNote('$sender · ${_destinationLabel(previous['destination'] as Map)}')
              else ...[
                PhoneSettingsDropdown<String>(
                  title: 'Sender',
                  initialValue: sender,
                  items: [
                    for (final id in senders)
                      DropdownMenuItem(value: id, child: Text(id)),
                  ],
                  onChanged: (value) => update(() => sender = value),
                  validator: (value) => value == null ? 'Choose a sender.' : null,
                ),
                PhoneSettingsDropdown<int>(
                  title: 'Destination',
                  initialValue: destination,
                  items: [
                    for (final (index, item) in destinations.indexed)
                      DropdownMenuItem(
                        value: index,
                        child: Text(_destinationLabel(item)),
                      ),
                  ],
                  onChanged: (value) => update(() => destination = value),
                  validator: (value) =>
                      value == null ? 'Choose a destination.' : null,
                ),
              ],
              for (final (index, entry) in fields.entries.indexed)
                PhoneField(
                  label: entry.key,
                  child: TextFormField(
                    controller: entry.value,
                    keyboardType: index >= 4 ? TextInputType.number : null,
                    validator: (value) {
                      if (index == 3) return null;
                      if (index < 3) {
                        return value == null || value.trim().isEmpty ? 'Required.' : null;
                      }
                      final number = int.tryParse(value ?? '');
                      if (number == null || number < (index == 5 ? 0 : 1)) {
                        return 'Enter a valid limit.';
                      }
                      return null;
                    },
                  ),
                ),
              for (final (id, label) in const [
                ('glob', 'Find files'),
                ('grep', 'Search files'),
                ('file_read', 'Read files'),
                ('file_patch', 'Edit files'),
              ])
                SettingsSwitchRow(
                  title: label,
                  value: tools.contains(id),
                  onChanged: (value) => update(() {
                    if (value == true) {
                      tools.add(id);
                    } else {
                      tools.remove(id);
                    }
                  }),
                ),
            ],
            onSave: () async {
              String value(String label) => fields[label]!.text.trim();
              final project = value('Project ID (optional)');
              await widget.bridge.saveConnectorSenderGrant(
                widget.machine,
                jsonEncode({
                  'connection': _reference(detail),
                  'expected_revision': grant?.revision,
                  'restrictions': {
                    'destination': previous == null
                        ? destinations[destination!]
                        : previous['destination'],
                    'sender_id': sender,
                    'project_directory_id': project.isEmpty ? null : project,
                    'inference': {
                      'provider_id': value('Provider ID'),
                      'account_id': value('Provider account ID'),
                      'model_id': value('Model ID'),
                    },
                    'tools': tools.toList(),
                    'limits': {
                      'model_attempts': int.parse(value('Model attempts')),
                      'tool_calls': int.parse(value('Tool calls')),
                      'elapsed_seconds': int.parse(value('Seconds')),
                      'parallel_workers': 0,
                    },
                  },
                  'confirmed': true,
                }),
              );
            },
            onRemove: grant == null || !grant.enabled
                ? null
                : () => widget.bridge.revokeConnectorSenderGrant(
                      widget.machine,
                      grant.id,
                      grant.revision,
                      true,
                    ),
            confirmRemove: () => confirmPhoneAction(
              context: sheet,
              title: 'Remove sender access?',
              message: 'This sender can no longer message the bot.',
              confirmLabel: 'Remove',
            ),
          ),
        ),
      ),
    );
    if (saved == true && mounted) await _reload();
  }

  String _destinationLabel(Map target) => [
    target['source_id'],
    target['conversation_id'],
    target['thread_id'],
  ].nonNulls.join(' · ');

  @override
  Widget build(BuildContext context) {
    final detail = _detail.value;
    final grants = _grants.value;
    final access = detail == null
        ? null
        : jsonDecode(detail.draft)['access'] as Map<String, dynamic>;
    final switching =
        detail != null &&
        detail.activeConnectionId != null &&
        detail.activeConnectionId != detail.id;
    final canGrant = access != null &&
        (access['sender_ids'] as List).isNotEmpty &&
        (access['destinations'] as List).isNotEmpty &&
        (access['actions'] as List).contains('receive_text');
    return PopScope(
      canPop: !_busy,
      child: PhoneSettingsDetail(
        title: widget.connector.label,
        referenceStyle: true,
        surfaceColor: focusSettingsBackground(context),
        onRefresh: _reload,
        children: [
          PhoneSettingsTile(
            title: detail?.status ?? widget.connector.status,
            subtitle: detail?.explanation ?? widget.connector.explanation,
          ),
          if (_checkedIdentity case final identity?)
            SettingsNote('Signed in as $identity'),
          if (detail != null)
            Wrap(
              spacing: 7.2,
              children: [
                PhoneRowButton(
                  label: 'Check credentials',
                  onPressed: _busy || !detail.credentialConfigured
                      ? null
                      : () => _check(detail),
                ),
                if (detail.status != 'Connected' && detail.status != 'Starting')
                  PhoneRowButton(
                    label: switching ? 'Switch…' : 'Activate',
                    primary: true,
                    onPressed: _busy || !detail.credentialConfigured
                        ? null
                        : () => _check(detail, activate: true),
                  ),
              ],
            ),
          if (detail != null && access != null && grants != null)
            PhoneSettingsSection(
              title: 'Sender access',
              action: PhoneRowButton(
                label: 'Allow sender',
                onPressed: !_busy && canGrant
                    ? () => _grant(detail, access)
                    : null,
              ),
              child: PhoneSettingsCard(
                children: [
                  if (grants.items.isEmpty)
                    PhoneEmptyLine(canGrant
                        ? 'No senders allowed yet'
                        : 'No senders or destinations can receive messages'),
                  for (final grant in grants.items)
                    PhoneSettingsTile(
                      title: jsonDecode(grant.restrictions)['sender_id'] as String,
                      subtitle: grant.explanation,
                      onTap: _busy ? null : () => _grant(detail, access, grant),
                    ),
                  if (grants.hasMore && grants.nextAfter != null)
                    PhoneAddRow(
                      label: 'Show more',
                      icon: 'down',
                      onTap: () => _moreGrants(grants),
                    ),
                ],
              ),
            ),
        ],
      ),
    );
  }
}
