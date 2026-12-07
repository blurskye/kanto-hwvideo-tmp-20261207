import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import 'focus_settings_dialog.dart';
import 'machine_details.dart' show machinePlatformLabel;
import 'phone_settings_detail.dart';
import 'settings_form_dialog.dart';
import 'settings_widgets.dart';

/// About: the server's version and updates, an on-request health check, the
/// installation details and the licences. The mock's AboutPanel and
/// DiagnosticsPanel on a phone are the spec.
class AboutUpdatesPage extends StatefulWidget {
  const AboutUpdatesPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<AboutUpdatesPage> createState() => _AboutUpdatesPageState();
}

class _AboutUpdatesPageState extends State<AboutUpdatesPage> {
  Map<String, dynamic>? _metadata;
  Map<String, dynamic>? _check;
  Timer? _metadataRetry;
  Timer? _copiedTimer;
  String? _appVersion;
  int _resource = 0;
  int _metadataRead = 0;
  String? _operationId;
  String? _status;
  bool _busy = false;

  /// The last health check, read only when asked for.
  PhoneDiagnostics? _bundle;

  /// The connection address the check reached, when it could be read.
  String? _address;
  bool _checking = false;
  bool _copied = false;

  @override
  void initState() {
    super.initState();
    _load();
    unawaited(_readAppVersion());
  }

  @override
  void didUpdateWidget(covariant AboutUpdatesPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _resource++;
      _copiedTimer?.cancel();
      _metadata = null;
      _check = null;
      _operationId = null;
      _status = null;
      _busy = false;
      _bundle = null;
      _address = null;
      _checking = false;
      _copied = false;
      _load();
    }
  }

  @override
  void dispose() {
    _metadataRetry?.cancel();
    _copiedTimer?.cancel();
    super.dispose();
  }

  Future<void> _readAppVersion() async {
    try {
      const channel = MethodChannel('bot.kanto.flutter/app');
      final version = await channel.invokeMethod<String>('version');
      if (mounted) setState(() => _appVersion = version);
    } on MissingPluginException {
      // Package metadata is available on Android.
    } on PlatformException {
      // Do not substitute another installation's version.
    }
  }

  bool _current(int resource) => mounted && _resource == resource;

  Future<void> _load({bool explicit = false}) async {
    _metadataRetry?.cancel();
    final request = ++_metadataRead;
    final machine = widget.machineId;
    if (machine == null) return;
    await _readMetadata(machine, request, 1, explicit: explicit);
  }

  Future<void> _readMetadata(
    String machine,
    int request,
    int delay, {
    bool explicit = false,
  }) async {
    bool current() => mounted && _metadataRead == request;
    try {
      final value =
          jsonDecode(await widget.bridge.updateSettings(machine))
              as Map<String, dynamic>;
      if (current()) {
        setState(() => _metadata = value);
      }
    } catch (_) {
      if (!current()) return;
      if (mounted && explicit) showPhoneBanner(context, "Couldn't check.");
      _metadataRetry = Timer(Duration(seconds: delay), () {
        unawaited(_readMetadata(machine, request, delay < 16 ? delay * 2 : 30));
      });
    }
  }

  Future<void> _run(Future<void> Function(int resource) action) async {
    if (_busy) return;
    final resource = _resource;
    setState(() => _busy = true);
    try {
      await action(resource);
    } catch (_) {
      if (mounted && _resource == resource) {
        showPhoneBanner(context, "Couldn't check.");
      }
    } finally {
      if (_current(resource)) setState(() => _busy = false);
    }
  }

  Future<void> _checkUpdate() => _run((resource) async {
    final value =
        jsonDecode(
              await widget.bridge.checkServerUpdate(
                widget.machineId!,
                _metadata!['revision'] as int,
              ),
            )
            as Map<String, dynamic>;
    if (_current(resource)) setState(() => _check = value);
  });

  void _updateBlocked() => showPhoneBanner(context, "Couldn't update.");

  void _outcome(Map<String, dynamic> outcome) {
    if (!mounted) return;
    setState(() {
      switch (outcome['state']) {
        case 'applied':
          _status = 'Updated to ${outcome['installed']['version']}.';
          _metadata = null;
          _check = null;
          _operationId = null;
        case 'blocked':
          _status = null;
          _check = null;
          _operationId = null;
        default:
          _status = null;
      }
    });
    if (outcome['state'] == 'applied') unawaited(_load());
  }

  Future<void> _review() => _run((resource) async {
    final machine = widget.machineId!;
    final bridge = widget.bridge;
    final candidate = _check!;
    final preview =
        jsonDecode(
              await bridge.previewServerUpdate(
                machine,
                _metadata!['revision'] as int,
                candidate['candidate_id'] as String,
              ),
            )
            as Map<String, dynamic>;
    if (!mounted || _resource != resource) return;
    final impact = preview['impact'] as Map<String, dynamic>;
    var blocked = false;
    await showPhoneSheet<bool>(
      context: context,
      builder: (_) => SettingsFormDialog(
        title: 'Update server to ${candidate['candidate']['version']}',
        subtitle: impact['explanation'] as String?,
        controllers: const [],
        saveLabel: 'Update server',
        onFailure: () {
          if (mounted) setState(() => _status = null);
          return true;
        },
        fields: [
          PhoneSettingsCard(
            children: [
              PhoneSettingsTile(
                title: 'Version',
                value: candidate['candidate']['version'] as String,
              ),
              if (impact['daemon_restart'] == true)
                const PhoneSettingsTile(title: 'The server will restart.'),
              if (impact['frontend_reconnect'] == true)
                const PhoneSettingsTile(title: 'The app will reconnect.'),
            ],
          ),
          if (preview['blocked_reason'] case final String reason)
            SettingsNote(reason, isError: true),
        ],
        onSave: preview['can_apply'] != true
            ? null
            : () async {
                if (!_current(resource) || _operationId != null) return;
                // Remember an uncertain operation; only Check can look it up.
                final operation =
                    'phone-update-${DateTime.now().microsecondsSinceEpoch}';
                setState(() {
                  _operationId = operation;
                  _status = null;
                });
                final result =
                    jsonDecode(
                          await bridge.applyServerUpdate(
                            machine,
                            jsonEncode({
                              'operation_id': operation,
                              'expected_revision':
                                  preview['expected_revision'],
                              'preview_id': preview['preview_id'],
                              'candidate_id': preview['candidate_id'],
                            }),
                          ),
                        )
                        as Map<String, dynamic>;
                if (!_current(resource)) return;
                if (!const [
                  'accepted',
                  'applied',
                  'blocked',
                ].contains(result['state'])) {
                  throw const FormatException();
                }
                blocked = result['state'] == 'blocked';
                _outcome(result);
              },
      ),
    );
    if (mounted && _resource == resource && blocked) {
      _updateBlocked();
    }
  });

  Future<void> _confirmLast() => _run((resource) async {
    final result =
        jsonDecode(
              await widget.bridge.serverUpdateStatus(
                widget.machineId!,
                _operationId!,
              ),
            )
            as Map<String, dynamic>;
    if (!_current(resource)) return;
    _outcome(result);
    if (_current(resource) && result['state'] == 'blocked') _updateBlocked();
  });

  /// Reads the safe report and, beside it, the address the phone reached.
  Future<void> _healthCheck() async {
    final machine = widget.machineId;
    if (machine == null || _checking) return;
    final resource = _resource;
    setState(() {
      _checking = true;
      _copied = false;
    });
    try {
      final bundle = PhoneDiagnostics.decode(
        await widget.bridge.diagnosticsBundle(machine),
      );
      String? address;
      try {
        address = (await widget.bridge.diagnostics(machine)).address.trim();
      } catch (_) {
        // The report stands on its own.
      }
      if (_current(resource)) {
        setState(() {
          _bundle = bundle;
          _address = address == null || address.isEmpty ? null : address;
        });
      }
    } catch (_) {
      if (mounted && _current(resource)) {
        showPhoneBanner(context, "Couldn't reach the machine.");
      }
    } finally {
      if (_current(resource)) setState(() => _checking = false);
    }
  }

  Future<void> _copyReport(PhoneDiagnostics bundle) async {
    final resource = _resource;
    try {
      await Clipboard.setData(
        ClipboardData(
          text: const JsonEncoder.withIndent('  ').convert(bundle.report),
        ),
      );
    } catch (_) {
      if (mounted && _current(resource)) {
        showPhoneBanner(context, "Couldn't copy the report.");
      }
      return;
    }
    if (!_current(resource)) return;
    setState(() => _copied = true);
    _copiedTimer?.cancel();
    _copiedTimer = Timer(const Duration(milliseconds: 1500), () {
      if (mounted) setState(() => _copied = false);
    });
  }

  String? _when(DateTime? time) {
    if (time == null) return null;
    final local = time.toLocal();
    final strings = MaterialLocalizations.of(context);
    final clock = strings.formatTimeOfDay(
      TimeOfDay.fromDateTime(local),
      alwaysUse24HourFormat: MediaQuery.alwaysUse24HourFormatOf(context),
    );
    return '${strings.formatShortDate(local)}, $clock';
  }

  static String _eventName(Object? operation) => switch (operation) {
    'retention' => 'Storage limits',
    'cleanup' => 'Cleanup',
    'export' => 'Export',
    'import' => 'Import',
    'infrastructure' => 'Storage settings',
    _ => 'Activity',
  };

  Future<void> _installation() {
    final daemon = _metadata?['daemon'];
    String? field(String key) => daemon is Map && daemon[key] is String
        ? (daemon[key] as String).trim()
        : null;
    final installed = daemon is Map ? daemon['installed_at'] : null;
    final target = field('target');
    final server = <(String, String?)>[
      ('Version', field('version')),
      ('Build', field('build_id')),
      ('Runs on', target == null ? null : machinePlatformLabel(target)),
      (
        'Installed',
        installed is int
            ? MaterialLocalizations.of(context).formatMediumDate(
                DateTime.fromMillisecondsSinceEpoch(installed * 1000),
              )
            : null,
      ),
    ].where((row) => row.$2 != null && row.$2!.isNotEmpty).toList();
    return showPhoneSheet<void>(
      context: context,
      builder: (_) => GrabberSheetBody(
        children: [
          const PhoneSheetTitle('Installation details'),
          PhoneSettingsSection(
            title: 'Kanto app',
            child: PhoneSettingsCard(
              children: [
                PhoneSettingsTile(
                  title: 'Version',
                  value: _appVersion ?? 'Unknown',
                ),
              ],
            ),
          ),
          PhoneSettingsSection(
            title: 'Kanto server',
            bottomSpacing: 0,
            child: server.isEmpty
                ? const SettingsNote("Couldn't read the server's details.")
                : PhoneSettingsCard(
                    children: [
                      for (final (title, value) in server)
                        PhoneSettingsTile(title: title, value: value),
                    ],
                  ),
          ),
        ],
      ),
    );
  }

  Future<void> _licences() => showPhoneSheet<void>(
    context: context,
    builder: (_) => _LicencesSheet(
      bridge: widget.bridge,
      machineId: widget.machineId,
      appVersion: _appVersion,
    ),
  );

  Widget _updateCard() {
    final metadata = _metadata;
    final support = metadata?['update_support'];
    final manual = support is Map && support['state'] == 'manual';
    final reason = support is Map ? support['reason'] as String? : null;
    final state = _check?['state'];
    final version = metadata?['daemon']?['version'] as String?;
    final idle =
        _busy || _operationId != null || widget.machineId == null;
    final String title;
    String? meta = version == null ? null : 'Version $version';
    var icon = 'download';
    Widget? button;
    if (manual) {
      title = 'Update server';
      meta = reason ?? 'Managed by whoever installed Kanto';
    } else if (state == 'unavailable') {
      title = 'No update for this install';
      meta = _check?['reason'] as String?;
      button = PhoneRowButton(
        label: _busy ? 'Checking…' : 'Check again',
        onPressed: idle ? null : _checkUpdate,
      );
    } else if (state == 'current') {
      title = "You're up to date";
      icon = 'check';
      button = PhoneRowButton(
        label: _busy ? 'Checking…' : 'Check again',
        onPressed: idle ? null : _checkUpdate,
      );
    } else if (state == 'available') {
      title = 'Version ${_check!['candidate']['version']} is available';
      meta = version == null ? null : 'You have $version';
      button = PhoneRowButton(
        label: 'Review',
        primary: true,
        onPressed: idle ? null : _review,
      );
    } else {
      title = 'Kanto server';
      button = PhoneRowButton(
        label: _busy ? 'Checking…' : 'Check for updates',
        onPressed: idle
            ? null
            : metadata == null
            ? () => _load(explicit: true)
            : _checkUpdate,
      );
    }
    return PhoneSettingsCard(
      iconRows: true,
      children: [
        PhoneSettingsTile(
          title: title,
          subtitle: meta,
          iconWidget: MockIcon(icon, size: 14.4),
          trailing: button,
        ),
        if (_operationId != null)
          PhoneSettingsTile(
            title: "The last update wasn't confirmed",
            subtitle: "It won't run again by itself",
            iconWidget: const MockIcon('info', size: 14.4),
            trailing: PhoneRowButton(
              label: 'Check',
              onPressed: _busy ? null : _confirmLast,
            ),
          ),
      ],
    );
  }

  Widget _diagnostics() {
    final bundle = _bundle;
    final checked = _when(bundle?.observedAt);
    final machine = widget.machineId;
    final check = PhoneRowButton(
      label: _checking
          ? 'Checking…'
          : bundle == null
          ? 'Run check'
          : 'Check again',
      onPressed: machine == null || _checking ? null : _healthCheck,
    );
    return PhoneSettingsCard(
      iconRows: true,
      children: [
        // As in the mock, a checked server's actions sit on their own line
        // under the time, so neither is squeezed.
        if (bundle == null)
          PhoneSettingsTile(
            title: 'Server health',
            iconWidget: const MockIcon('activity', size: 14.4),
            trailing: check,
          )
        else
          Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              PhoneSettingsTile(
                title: 'Server health',
                subtitle: checked == null ? 'Checked' : 'Checked $checked',
                iconWidget: const MockIcon('activity', size: 14.4),
              ),
              Padding(
                padding: const EdgeInsets.fromLTRB(46.8, 0, 10.8, 9),
                child: Wrap(
                  alignment: WrapAlignment.end,
                  spacing: 7.2,
                  runSpacing: 7.2,
                  children: [
                    PhoneRowButton(
                      label: _copied ? 'Copied' : 'Copy report',
                      onPressed: () => _copyReport(bundle),
                    ),
                    check,
                  ],
                ),
              ),
            ],
          ),
        if (bundle != null) ...[
          PhoneSettingsTile(
            title: 'Server connection',
            subtitle: _address == null ? 'Connected' : 'Connected to $_address',
            iconWidget: const MockIcon('monitor', size: 14.4),
          ),
          // Only problems get a row; what works stays quiet.
          for (final (name, state) in bundle.checks)
            if (state == 'Unavailable')
              PhoneSettingsTile(
                title: name,
                iconWidget: const MockIcon('error', size: 14.4),
                value: state,
              ),
          for (final (at, operation, outcome) in bundle.events)
            if (outcome == 'failed' || outcome == 'failure')
              PhoneSettingsTile(
                title: _eventName(operation),
                subtitle: _when(at),
                iconWidget: const MockIcon('error', size: 14.4),
                value: 'Failed',
              ),
        ],
        PhoneSettingsTile(
          title: 'Installation details',
          iconWidget: const MockIcon('info', size: 14.4),
          chevron: true,
          onTap: _installation,
        ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    return PhoneSettingsDetail(
      title: 'About',
      surfaceColor: focusSettingsBackground(context),
      onRefresh: _busy ? null : () => _load(explicit: true),
      children: [
        if (widget.machineId == null)
          const SettingsNote('No machine is chosen.'),
        PhoneSettingsSection(
          title: 'Update server',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _updateCard(),
              if (_status case final status?) SettingsNote(status),
            ],
          ),
        ),
        PhoneSettingsSection(title: 'Diagnostics', child: _diagnostics()),
        PhoneSettingsCard(
          iconRows: true,
          children: [
            PhoneSettingsTile(
              title: 'Licences',
              subtitle: 'Open-source software in Kanto',
              iconWidget: const MockIcon('file', size: 14.4),
              chevron: true,
              onTap: _licences,
            ),
          ],
        ),
      ],
    );
  }
}

/// The mock's Licences sheet: this app's packages, then the server's notices,
/// each opening to its text and a Copy button.
class _LicencesSheet extends StatefulWidget {
  const _LicencesSheet({
    required this.bridge,
    required this.machineId,
    required this.appVersion,
  });

  final KantoBridge bridge;
  final String? machineId;
  final String? appVersion;

  @override
  State<_LicencesSheet> createState() => _LicencesSheetState();
}

class _LicencesSheetState extends State<_LicencesSheet> {
  Map<String, dynamic>? _server;
  String? _open;
  bool _loading = false;
  bool _failed = false;

  @override
  void initState() {
    super.initState();
    if (widget.machineId != null) unawaited(_load());
  }

  Future<void> _load({bool explicit = false}) async {
    if (_loading) return;
    setState(() {
      _loading = true;
      _failed = false;
    });
    try {
      final value =
          jsonDecode(await widget.bridge.serverLicences(widget.machineId!))
              as Map<String, dynamic>;
      if (mounted) setState(() => _server = value);
    } catch (_) {
      if (mounted && explicit) setState(() => _failed = true);
    } finally {
      if (mounted) setState(() => _loading = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final server = _server;
    return GrabberSheetBody(
      children: [
        const PhoneSheetTitle('Licences'),
        PhoneSheetRow(
          label: 'This app',
          description: 'Open-source software in the phone app',
          icon: 'file',
          onTap: () => showLicensePage(
            context: context,
            applicationName: 'Kanto',
            applicationVersion: widget.appVersion,
          ),
        ),
        if (widget.machineId != null && server == null && !_loading) ...[
          if (_failed) const SettingsNote("Couldn't check server licences."),
          PhoneSheetRow(
            label: 'Try again',
            description: 'Server licences',
            icon: 'refresh',
            onTap: () => _load(explicit: true),
          ),
        ],
        if (server != null) ...[
          if (server['complete'] != true)
            const SettingsNote('List may be incomplete'),
          for (final (index, notice) in (server['notices'] as List).indexed)
            _LicenceNotice(
              key: ValueKey((server['build_id'], index)),
              label:
                  '${notice['package']} ${notice['version']} · ${notice['expression']}',
              text: notice['notice'] as String,
              open: _open == '$index',
              onToggle: () =>
                  setState(() => _open = _open == '$index' ? null : '$index'),
            ),
        ],
      ],
    );
  }
}

/// `.sk-disclosure` with its `.sk-code` notice.
class _LicenceNotice extends StatelessWidget {
  const _LicenceNotice({
    super.key,
    required this.label,
    required this.text,
    required this.open,
    required this.onToggle,
  });

  final String label;
  final String text;
  final bool open;
  final VoidCallback onToggle;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Semantics(
          button: true,
          expanded: open,
          child: InkWell(
            onTap: onToggle,
            splashFactory: NoSplash.splashFactory,
            borderRadius: BorderRadius.circular(7.2),
            child: ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 44),
              child: Row(
                children: [
                  AnimatedRotation(
                    turns: open ? .25 : 0,
                    duration: const Duration(milliseconds: 150),
                    child: MockIcon(
                      'chevron',
                      size: 12.6,
                      color: colors.textMuted,
                    ),
                  ),
                  const SizedBox(width: 7.2),
                  Expanded(
                    child: Text(
                      label,
                      style: TextStyle(
                        color: colors.textPrimary,
                        fontSize: 12.6,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
        if (open) ...[
          Container(
            constraints: const BoxConstraints(maxHeight: 234),
            padding: const EdgeInsets.all(10.8),
            decoration: BoxDecoration(
              color: colors.canvas,
              border: Border.all(color: colors.border),
              borderRadius: BorderRadius.circular(7.2),
            ),
            child: SingleChildScrollView(
              child: SelectableText(
                text,
                style: TextStyle(
                  color: colors.textPrimary,
                  fontFamily: 'Phone Mono',
                  fontSize: 10.8,
                  height: 1.55,
                ),
              ),
            ),
          ),
          Padding(
            padding: const EdgeInsets.only(top: 5.4, bottom: 7.2),
            child: Align(
              alignment: Alignment.centerLeft,
              child: PhoneRowButton(
                label: 'Copy',
                onPressed: () =>
                    Clipboard.setData(ClipboardData(text: text)),
              ),
            ),
          ),
        ],
      ],
    );
  }
}
