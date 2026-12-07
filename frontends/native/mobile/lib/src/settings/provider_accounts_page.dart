import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'provider_logo.dart';
import 'settings_widgets.dart';

/// Providers: the machine's accounts, each on or off, and Add provider. A new
/// connection is offered for providers that take an API key; browser sign-in
/// is not on the phone. The mock's ProvidersPanel on a phone is the spec.
class ProviderAccountsPage extends StatefulWidget {
  const ProviderAccountsPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;

  /// The machine whose accounts are shown, or null when none is chosen.
  final String? machineId;

  @override
  State<ProviderAccountsPage> createState() => _ProviderAccountsPageState();
}

class _ProviderAccountsPageState extends State<ProviderAccountsPage> {
  late String? _machineId = widget.machineId;
  final _accounts = SettingsRead<api.AccountsPage>();
  final _feedback = PhoneSettingsFeedback();
  bool _adding = false;
  bool _refreshingAfterConnect = false;
  bool _writing = false;
  bool _needsReadBack = false;
  bool get _changing => _writing || _needsReadBack;
  String _query = '';

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(ProviderAccountsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId ||
        !identical(oldWidget.bridge, widget.bridge)) {
      _selectMachine(widget.machineId);
    }
  }

  @override
  void dispose() {
    _feedback.clear();
    _accounts.cancel();
    super.dispose();
  }

  void _selectMachine(String? id) {
    _accounts.cancel(clear: true);
    _feedback.clear();
    setState(() {
      _machineId = id;
      _query = '';
      _refreshingAfterConnect = false;
      _writing = _needsReadBack = false;
    });
    _load();
  }

  Future<void> _load() async {
    final machineId = _machineId;
    final bridge = widget.bridge;
    if (machineId == null) return;
    try {
      await _accounts.load(
        () => bridge.providerAccountsPage(machineId),
        () => setState(() => _needsReadBack = false),
      );
    } finally {
      if (_shows((bridge, machineId)) && _refreshingAfterConnect) {
        setState(() => _refreshingAfterConnect = false);
      }
    }
  }

  Future<void> _change(Future<void> Function() action, String message) async {
    if (_changing) return;
    final finish = _feedback.begin(context);
    final machineId = _machineId;
    final bridge = widget.bridge;
    final target = (bridge, machineId);
    bool current() => _shows(target);
    _accounts.cancel();
    setState(() => _writing = true);
    try {
      await action();
    } catch (_) {
      if (current()) finish(message);
    }
    if (current()) await _readBack();
  }

  Future<void> _readBack() {
    setState(() {
      _writing = false;
      _needsReadBack = true;
    });
    return _load();
  }

  void _toggle(api.ProviderAccountRow row) {
    final machineId = _machineId;
    final revision = row.revision;
    if (machineId == null || revision == null) return;
    _change(
      () => widget.bridge.setProviderAccountEnabled(
        machineId: machineId,
        providerId: row.providerId,
        accountId: row.accountId,
        label: row.label,
        enabled: !row.enabled,
        revision: revision,
      ),
      PhoneSettingsFeedback.saveFailure,
    );
  }

  Future<void> _remove(api.ProviderAccountRow row) async {
    final machineId = _machineId;
    if (machineId == null) return;
    final bridge = widget.bridge;
    _feedback.clear();
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Remove ${row.label}?',
      message: 'Chats using it pick another account.',
      confirmLabel: 'Remove',
    );
    if (!confirmed ||
        !mounted ||
        machineId != _machineId ||
        !identical(bridge, widget.bridge)) {
      return;
    }
    await _change(
      () => bridge.deleteProviderAccount(
        machineId: machineId,
        providerId: row.providerId,
        accountId: row.accountId,
      ),
      "Couldn't remove the account.",
    );
  }

  Future<void> _open(api.ProviderAccountRow row) async {
    _feedback.clear();
    final remove = await Navigator.of(context).push<bool>(
      MaterialPageRoute(
        builder: (_) => _AccountPage(row: row, canChange: !_changing),
      ),
    );
    if (remove == true && mounted) await _remove(row);
  }

  bool _shows((KantoBridge, String?) target) =>
      mounted && identical(target.$1, widget.bridge) && target.$2 == _machineId;

  Future<void> _add() async {
    final machineId = _machineId;
    if (machineId == null || _adding || _refreshingAfterConnect) return;
    final bridge = widget.bridge;
    final target = (bridge, machineId);
    bool current() => _shows(target);
    _feedback.clear();
    _adding = true;
    try {
      await showPhoneSheet<void>(
        context: context,
        builder: (_) => _AddConnectionSheet(
          bridge: bridge,
          machineId: machineId,
          isCurrent: current,
          onConnected: () {
            if (current()) {
              setState(() => _refreshingAfterConnect = true);
              unawaited(_load());
            }
          },
        ),
      );
    } finally {
      _adding = false;
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final page = _accounts.value;
    final accounts = page?.accounts ?? const <api.ProviderAccountRow>[];
    final query = _query.trim().toLowerCase();
    final rows = [
      for (final row in accounts)
        if (query.isEmpty ||
            '${row.label} ${row.providerLabel}'.toLowerCase().contains(query))
          row,
    ];
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: 'Providers',
      surfaceColor: focusSettingsBackground(context),
      machinePicker: PhoneSettingsMachinePicker(
        referenceStyle: true,
        bridge: widget.bridge,
        value: _machineId,
        onChanged: _writing ? null : _selectMachine,
      ),
      children: [
        if (_machineId == null)
          const SettingsNote('No machine is chosen.')
        else if (page != null)
          PhoneSettingsSection(
            title: 'Accounts',
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                // The mock searches only a long list.
                if (accounts.length > 8 || _query.isNotEmpty) ...[
                  TextField(
                    onChanged: (value) {
                      _feedback.clear();
                      setState(() => _query = value);
                    },
                    style: TextStyle(color: colors.textPrimary, fontSize: 13.5),
                    decoration: InputDecoration(
                      hintText: 'Search accounts',
                      prefixIcon: Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 10.8),
                        child: MockIcon(
                          'search',
                          size: 14.4,
                          color: colors.textMuted,
                        ),
                      ),
                      prefixIconConstraints: const BoxConstraints(minWidth: 36),
                    ),
                  ),
                  const SizedBox(height: 10.8),
                ],
                PhoneSettingsCard(
                  iconRows: true,
                  children: [
                    if (rows.isEmpty)
                      Padding(
                        padding: const EdgeInsets.fromLTRB(
                          46.8,
                          12.6,
                          10.8,
                          12.6,
                        ),
                        child: Text(
                          query.isEmpty
                              ? 'No providers yet'
                              : 'No matching accounts',
                          style: TextStyle(
                            color: colors.textMuted,
                            fontSize: 12.6,
                          ),
                        ),
                      ),
                    for (final row in rows)
                      _AccountRow(
                        key: ValueKey((row.providerId, row.accountId)),
                        row: row,
                        enabled: !_changing && row.canChange,
                        onToggle: () => _toggle(row),
                        onOpen: () => _open(row),
                      ),
                    PhoneAddRow(
                      label: 'Add provider',
                      onTap: _changing || _refreshingAfterConnect ? null : _add,
                    ),
                  ],
                ),
              ],
            ),
          ),
      ],
    );
  }
}

/// A sign-in state the row names; a ready or paused account says nothing.
String? _attention(api.ProviderAccountRow row) {
  final status = row.statusLine.split(' · ').last;
  return status == 'Claim required' || status == 'Reconnect required'
      ? status
      : null;
}

/// One account: its provider's mark, its name over the provider, on or off,
/// and a chevron to its page.
class _AccountRow extends StatelessWidget {
  const _AccountRow({
    super.key,
    required this.row,
    required this.enabled,
    required this.onToggle,
    required this.onOpen,
  });

  final api.ProviderAccountRow row;
  final bool enabled;
  final VoidCallback onToggle;
  final VoidCallback onOpen;

  @override
  Widget build(BuildContext context) {
    final attention = _attention(row);
    return PhoneSettingsTile(
      title: row.label,
      subtitle: row.providerLabel,
      iconWidget: ProviderLogo(row.mark?.svg),
      trailing: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (attention != null) ...[
            PhoneChip(attention),
            const SizedBox(width: 7.2),
          ],
          PhoneSettingsSwitch(
            value: row.enabled,
            onChanged: enabled ? (_) => onToggle() : null,
          ),
        ],
      ),
      chevron: true,
      onTap: onOpen,
    );
  }
}

/// An account's page: who it is signed in as, and Remove in the menu. It
/// closes with true when the account should be removed.
class _AccountPage extends StatelessWidget {
  const _AccountPage({required this.row, required this.canChange});

  final api.ProviderAccountRow row;
  final bool canChange;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final attention = _attention(row);
    final facts = [
      if (row.plan case final plan? when plan.trim().isNotEmpty)
        ('Plan', 'gauge', plan),
      if (row.region case final region? when region.trim().isNotEmpty)
        ('Region', 'globe', region),
    ];
    return PhoneSettingsDetail(
      title: row.label,
      backTooltip: 'Back',
      surfaceColor: focusSettingsBackground(context),
      actions: [
        PopupMenuButton<bool>(
          tooltip: 'More actions',
          enabled: canChange && row.canChange,
          icon: MockIcon('more', size: 18, color: colors.textSecondary),
          onSelected: (remove) => Navigator.of(context).pop(remove),
          itemBuilder: (_) => [
            PopupMenuItem(
              value: true,
              child: Row(
                children: [
                  MockIcon('trash', size: 16, color: colors.danger),
                  const SizedBox(width: 10),
                  // Ellipsizes inside the menu's width with large text.
                  Flexible(
                    child: Text(
                      'Remove connection',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(color: colors.danger, fontSize: 15),
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
      ],
      children: [
        Padding(
          padding: const EdgeInsets.only(bottom: 19.8),
          child: PhoneDetailHero(
            lead: ProviderLogo(row.mark?.svg, size: 20),
            title: row.label,
            subtitle: row.providerLabel,
          ),
        ),
        PhoneSettingsSection(
          title: 'Connection',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              PhoneSettingsTile(
                title: 'Sign-in',
                iconWidget: const MockIcon('user', size: 14.4),
                subtitle: attention ?? (row.enabled ? 'Signed in' : 'Paused'),
                value: row.signedInAs,
              ),
              for (final (title, icon, value) in facts)
                PhoneSettingsTile(
                  title: title,
                  iconWidget: MockIcon(icon, size: 14.4),
                  value: value,
                ),
            ],
          ),
        ),
      ],
    );
  }
}

class _PendingConnection {
  _PendingConnection(this.provider, this.id);

  final api.ProviderChoice provider;
  final String id;
  Future<bool>? inFlight;
}

/// Starts an API-key connection. Keep the original request in memory across
/// modal and settings-page lifetimes, scoped to the bridge and machine.
class _AddConnectionSheet extends StatefulWidget {
  const _AddConnectionSheet({
    required this.bridge,
    required this.machineId,
    required this.isCurrent,
    required this.onConnected,
  });

  static final _pending = Expando<Map<String, _PendingConnection>>();

  final KantoBridge bridge;
  final String machineId;
  final bool Function() isCurrent;
  final VoidCallback onConnected;

  @override
  State<_AddConnectionSheet> createState() => _AddConnectionSheetState();
}

class _AddConnectionSheetState extends State<_AddConnectionSheet> {
  final _catalog = SettingsRead<List<api.ProviderChoice>>();
  final _feedback = PhoneSettingsFeedback();
  api.ProviderChoice? _provider;
  final _label = TextEditingController();
  final _credential = TextEditingController();
  bool _saving = false;
  bool _labelEdited = false;

  bool get _validLabel {
    final length = utf8.encode(_label.text.trim()).length;
    return length > 0 && length <= 512;
  }

  late final _pending = _AddConnectionSheet._pending[widget.bridge] ??= {};
  _PendingConnection? get _request => _pending[widget.machineId];

  @override
  void initState() {
    super.initState();
    final request = _request;
    if (request != null) {
      _provider = request.provider;
      final inFlight = request.inFlight;
      if (inFlight != null) {
        _saving = true;
        unawaited(_waitForConnection(inFlight));
      }
    }
    _loadProviders();
  }

  @override
  void dispose() {
    _feedback.clear();
    _catalog.cancel();
    _label.dispose();
    _credential.dispose();
    super.dispose();
  }

  Future<void> _waitForConnection(Future<bool> inFlight) async {
    try {
      if (await inFlight && mounted) {
        _credential.clear();
        widget.onConnected();
        if (ModalRoute.of(context)?.isCurrent == true) {
          Navigator.of(context).pop();
        }
      }
    } catch (_) {
      // Leave the original request ready to check.
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  Future<void> _loadProviders() => _catalog.load(
    widget.bridge.apiKeyProviders,
    () => setState(() {
      final providers = _catalog.value!;
      if (_provider == null && providers.isNotEmpty) {
        _provider = providers.first;
      }
    }),
  );

  void _chooseProvider(api.ProviderChoice choice) {
    _feedback.clear();
    setState(() {
      if (_provider != choice) _credential.clear();
      _provider = choice;
    });
  }

  Future<void> _save() async {
    final provider = _provider;
    if (provider == null || _saving) return;
    FocusScope.of(context).unfocus();
    final finish = _feedback.begin(context);
    final label = _label.text.trim();
    final credential = _credential.text;
    if (_request == null &&
        (label.isEmpty ||
            utf8.encode(label).length > 512 ||
            credential.trim().isEmpty ||
            utf8.encode(credential).length > 128 * 1024)) {
      finish('Check the name and API key.');
      return;
    }
    setState(() => _saving = true);
    final machineId = widget.machineId;
    final bridge = widget.bridge;
    final onConnected = widget.onConnected;
    try {
      final id = _request?.id ?? await bridge.newProviderOperationId();
      if (!mounted ||
          !widget.isCurrent() ||
          ModalRoute.of(context)?.isCurrent != true) {
        return;
      }
      final retry = _request != null;
      final request = _pending[machineId] ??= _PendingConnection(
        provider,
        id,
      );
      final connected = await (request.inFlight ??= bridge
          .connectApiKeyAccount(
            machineId: machineId,
            providerId: request.provider.id,
            method: request.provider.method,
            label: retry ? '' : label,
            credential: retry ? '' : credential,
            operationId: request.id,
            retry: retry,
          )
          .then((connected) {
            _pending.remove(machineId);
            return connected;
          })
          .whenComplete(() {
            request.inFlight = null;
          }));
      if (connected) onConnected();
      if (!mounted) return;
      if (connected) _credential.clear();
      if (ModalRoute.of(context)?.isCurrent != true) return;
      if (connected) {
        Navigator.of(context).pop();
      } else {
        finish("Couldn't sign in.");
      }
    } catch (_) {
      if (mounted && ModalRoute.of(context)?.isCurrent == true) {
        finish(
          _request == null
              ? "Couldn't sign in."
              : "Couldn't confirm the connection.",
        );
      }
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  String _choiceKey(api.ProviderChoice choice) => '${choice.id}:${choice.method}';

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final providers = _catalog.value;
    final unresolved = _request != null;
    final canEdit = !_saving && !unresolved;
    final canSave =
        !_saving &&
        _provider != null &&
        (unresolved || (_validLabel && _credential.text.trim().isNotEmpty));
    final tooLong =
        _labelEdited && utf8.encode(_label.text.trim()).length > 512;
    return PopScope<void>(
      canPop: !_saving,
      child: Padding(
        padding: EdgeInsets.only(
          bottom: MediaQuery.viewInsetsOf(context).bottom,
        ),
        child: Theme(
          data: Theme.of(context).copyWith(
            inputDecorationTheme: phoneFieldDecorationTheme(colors),
          ),
          child: GrabberSheetBody(
            footer: PhoneSheetAction(
              label: _saving
                  ? (unresolved ? 'Checking…' : 'Connecting…')
                  : (unresolved ? 'Check status' : 'Connect'),
              onPressed: canSave ? _save : null,
            ),
            children: [
              const PhoneSheetTitle('Add connection'),
              if (unresolved)
                const SettingsNote("The last connection wasn't confirmed."),
              // The dropdown labels itself.
              if (providers != null)
                PhoneSettingsDropdown<String>(
                  title: 'Provider',
                  searchable: providers.length > 8,
                  initialValue: providers.any((choice) => choice == _provider)
                      ? _choiceKey(_provider!)
                      : null,
                  items: [
                    for (final choice in providers)
                      DropdownMenuItem<String>(
                        value: _choiceKey(choice),
                        child: Text(choice.label),
                      ),
                  ],
                  onChanged: !canEdit
                      ? null
                      : (id) => _chooseProvider(
                          providers.firstWhere(
                            (choice) => _choiceKey(choice) == id,
                          ),
                        ),
                ),
              PhoneField(
                label: 'Name',
                child: TextField(
                  controller: _label,
                  enabled: canEdit,
                  style: TextStyle(color: colors.textPrimary, fontSize: 13.5),
                  decoration: const InputDecoration(hintText: 'Main'),
                  onChanged: (_) {
                    _feedback.clear();
                    setState(() => _labelEdited = true);
                  },
                ),
              ),
              if (tooLong)
                const SettingsNote('Use a shorter name.', isError: true),
              PhoneField(
                label: 'API key',
                child: PhoneSecretInput(
                  controller: _credential,
                  enabled: canEdit,
                  onChanged: (_) {
                    _feedback.clear();
                    setState(() {});
                  },
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
