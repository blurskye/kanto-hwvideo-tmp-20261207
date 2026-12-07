import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../composer/choice_page.dart';
import '../composer/model_choice_sheet.dart';
import '../mock_icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../sidebar/relative_time.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'settings_widgets.dart';

/// A readable public name: "GPT-6.1 Sol" becomes gpt-6.1-sol.
String publicModelName(String name) => name
    .toLowerCase()
    .trim()
    .replaceAll(RegExp(r'[^a-z0-9.]+'), '-')
    .replaceAll(RegExp(r'^-+|-+$'), '');

/// The address other apps call: this machine only, or its name on the network.
String servingUrl(api.ServingSettings settings, String machine) =>
    'http://${settings.lan ? '${publicModelName(machine)}.local' : '127.0.0.1'}'
    ':${settings.port}/v1';

String exampleRequest(String url, String model) =>
    'curl $url/chat/completions \\\n'
    '  -H "Authorization: Bearer \$KANTO_API_KEY" \\\n'
    '  -H "Content-Type: application/json" \\\n'
    '  -d \'{"model": "$model", "messages": '
    '[{"role": "user", "content": "Hello"}]}\'';

int _now() => DateTime.now().millisecondsSinceEpoch ~/ 1000;

/// A key a request may use: one not past its expiry. Revoked keys are gone.
bool keyUsable(api.ServingKeyRow key, [int? now]) {
  final at = key.expiresAt;
  return at == null || at > (now ?? _now());
}

/// "expires in 18 days", "expires today", "Expired", or '' for Never.
String expiryText(api.ServingKeyRow key, [int? now]) {
  final at = key.expiresAt;
  if (at == null) return '';
  final left = at - (now ?? _now());
  if (left <= 0) return 'Expired';
  final days = left ~/ 86400;
  if (days < 1) return 'expires today';
  return 'expires in $days ${days == 1 ? 'day' : 'days'}';
}

/// One model the machine could serve: a connected account's model or a pool
/// alias.
typedef _Source = ({
  String title,
  String source,
  String name,
  api.PhoneModelSelection selection,
});

/// Two selections name the same model; a pool alias keeps its place when the
/// pool changes.
bool _same(api.PhoneModelSelection a, api.PhoneModelSelection b) =>
    switch ((a, b)) {
      (
        api.PhoneModelSelection_Direct(:final accountId, :final modelId),
        final api.PhoneModelSelection_Direct other,
      ) =>
        accountId == other.accountId && modelId == other.modelId,
      (
        api.PhoneModelSelection_PoolAlias(:final poolId, :final aliasId),
        final api.PhoneModelSelection_PoolAlias other,
      ) =>
        poolId == other.poolId && aliasId == other.aliasId,
      _ => false,
    };

bool _served(api.ServingSettings settings, _Source source) =>
    settings.models.any((model) => _same(model.selection, source.selection));

/// Settings › Model serving: the machine answers OpenAI-compatible requests
/// with its own accounts and pools, and API keys let other apps call it.
/// Every change saves at once.
class ModelServingPage extends StatefulWidget {
  const ModelServingPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<ModelServingPage> createState() => _ModelServingPageState();
}

class _ModelServingPageState extends State<ModelServingPage> {
  late String? _machineId = widget.machineId;
  final _serving = SettingsRead<api.ServingView>();
  final _sources = SettingsRead<List<_Source>>();
  final _machine = SettingsRead<String>();
  final _feedback = PhoneSettingsFeedback();
  final _port = TextEditingController();
  final _portFocus = FocusNode();
  bool _saving = false;

  @override
  void initState() {
    super.initState();
    _portFocus.addListener(() {
      if (!_portFocus.hasFocus) _savePort();
    });
    _load();
  }

  @override
  void didUpdateWidget(ModelServingPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId) _machineId = widget.machineId;
    if (oldWidget.machineId != widget.machineId ||
        oldWidget.bridge != widget.bridge) {
      _load();
    }
  }

  @override
  void dispose() {
    _feedback.clear();
    _serving.cancel();
    _sources.cancel();
    _machine.cancel();
    _port.dispose();
    _portFocus.dispose();
    super.dispose();
  }

  void _load() {
    _serving.cancel(clear: true);
    _sources.cancel(clear: true);
    _machine.cancel(clear: true);
    _saving = false;
    final id = _machineId;
    if (id == null) return;
    final bridge = widget.bridge;
    _loadServing();
    _machine.load(() async {
      final machines = await bridge.pairedMachines();
      return machines.where((machine) => machine.id == id).firstOrNull?.label ??
          id;
    }, _changed);
    _sources.load(() async {
      final (menu, pools) = await (
        bridge.modelMenu(id),
        bridge.poolRows(id),
      ).wait;
      return <_Source>[
        for (final account in menu.accounts)
          if (account.ready)
            for (final model in account.models)
              (
                title: model.label,
                source: account.accountLabel,
                name: publicModelName(model.id),
                selection: account.select(model),
              ),
        for (final pool in pools.pools)
          if (!pool.paused && !pool.retired)
            for (final alias in pool.aliases)
              (
                title: pool.aliases.length == 1
                    ? pool.label
                    : '${pool.label} / ${alias.label}',
                source: 'Pool',
                name: publicModelName(alias.label),
                selection: api.PhoneModelSelection.poolAlias(
                  poolId: pool.id,
                  aliasId: alias.id,
                  revision: pool.revision,
                ),
              ),
      ];
    }, _changed);
  }

  void _loadServing() {
    final id = _machineId;
    if (id == null) return;
    _serving.load(() => widget.bridge.modelServing(id), () {
      final port = _serving.value?.settings.port;
      if (port != null && !_portFocus.hasFocus) _port.text = '$port';
      _changed();
    });
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  api.ServingSettings _with(
    api.ServingSettings settings, {
    bool? enabled,
    bool? lan,
    int? port,
    List<api.ServedModelRow>? models,
  }) => api.ServingSettings(
    revision: settings.revision,
    enabled: enabled ?? settings.enabled,
    lan: lan ?? settings.lan,
    port: port ?? settings.port,
    models: models ?? settings.models,
  );

  /// Saves one change at once. A failure puts it back and is one banner.
  Future<bool> _save(api.ServingSettings next) async {
    final id = _machineId;
    final previous = _serving.value;
    if (id == null || previous == null || _saving) return false;
    final bridge = widget.bridge;
    final finish = _feedback.begin(context);
    setState(() {
      _saving = true;
      _serving.value = api.ServingView(settings: next, keys: previous.keys);
    });
    api.ServingSettings? saved;
    try {
      saved = await bridge.saveModelServing(id, next);
    } catch (_) {
      saved = null;
    }
    if (!mounted || bridge != widget.bridge || id != _machineId) return false;
    final current = _serving.value ?? previous;
    setState(() {
      _saving = false;
      _serving.value = api.ServingView(
        settings: saved ?? previous.settings,
        keys: current.keys,
      );
    });
    if (saved == null) {
      _port.text = '${previous.settings.port}';
      finish("Couldn't save model serving.");
      _loadServing();
      return false;
    }
    return true;
  }

  void _savePort() {
    final settings = _serving.value?.settings;
    if (!mounted || settings == null) return;
    final port = int.tryParse(_port.text.trim());
    if (port == null || port < 1024 || port > 65535) {
      _port.text = '${settings.port}';
      return;
    }
    if (port != settings.port) _save(_with(settings, port: port));
  }

  /// Other devices need a key that works, so turning them on without one
  /// makes a key first; they are allowed once it is made.
  Future<void> _setLan(api.ServingView view, bool on) async {
    if (on && !view.keys.any(keyUsable)) {
      await _addKey(view, allowAfter: true);
      return;
    }
    await _save(_with(view.settings, lan: on));
  }

  void _setModel(api.ServingSettings settings, _Source source, bool on) {
    final rest = [
      for (final model in settings.models)
        if (!_same(model.selection, source.selection)) model,
    ];
    if (!on) {
      _save(_with(settings, models: rest));
      return;
    }
    // Two sources can publish one name; the later one says where it is from.
    final clash = rest.any((model) => model.name == source.name);
    final name = clash
        ? '${source.name}-${publicModelName(source.source)}'
        : source.name;
    _save(
      _with(
        settings,
        models: [
          ...rest,
          api.ServedModelRow(name: name, selection: source.selection),
        ],
      ),
    );
  }

  Future<void> _addKey(api.ServingView view, {bool allowAfter = false}) async {
    final id = _machineId;
    if (id == null) return;
    final bridge = widget.bridge;
    final created = await showPhoneSheet<api.CreatedServingKeyRow>(
      context: context,
      backgroundColor: KantoColors.of(context).panel,
      builder: (_) => _KeyFormSheet(
        bridge: bridge,
        machineId: id,
        served: [for (final model in view.settings.models) model.name],
        allowAfter: allowAfter,
      ),
    );
    if (created == null || !mounted || id != _machineId) return;
    final current = _serving.value ?? view;
    setState(() {
      _serving.value = api.ServingView(
        settings: current.settings,
        keys: [...current.keys, created.key],
      );
    });
    if (allowAfter) await _save(_with(current.settings, lan: true));
    if (!mounted) return;
    await showPhoneSheet<void>(
      context: context,
      backgroundColor: KantoColors.of(context).panel,
      builder: (_) => _CopyKeySheet(bearer: created.bearer),
    );
    if (mounted && id == _machineId) _loadServing();
  }

  Future<void> _openKey(api.ServingKeyRow key) async {
    final id = _machineId;
    if (id == null) return;
    final bridge = widget.bridge;
    final revoke = await showPhoneSheet<bool>(
      context: context,
      backgroundColor: KantoColors.of(context).panel,
      builder: (_) => _KeySheet(serving: key),
    );
    if (revoke != true || !mounted || id != _machineId) return;
    final finish = _feedback.begin(context);
    try {
      await bridge.revokeServingKey(id, key.id);
    } catch (_) {
      finish("Couldn't revoke the key.");
    }
    if (mounted && id == _machineId) _loadServing();
  }

  Future<void> _showGuide(String url, String model) => showPhoneSheet<void>(
    context: context,
    backgroundColor: KantoColors.of(context).panel,
    builder: (_) => _GuideSheet(url: url, model: model),
  );

  String _keyMeta(api.ServingKeyRow key) {
    final used = key.lastUsed;
    final count = key.models.length;
    return [
      key.preview,
      used == null
          ? 'never used'
          : 'used ${relativeTime(used, _now(), ago: true)}',
      count == 0 ? 'all models' : '$count ${count == 1 ? 'model' : 'models'}',
      expiryText(key),
    ].where((part) => part.isNotEmpty).join(' · ');
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final view = _serving.value;
    final settings = view?.settings;
    final machine = _machine.value ?? _machineId ?? '';
    final sources = _sources.value;
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: 'Model serving',
      machinePicker: PhoneSettingsMachinePicker(
        bridge: widget.bridge,
        value: _machineId,
        referenceStyle: true,
        onChanged: _saving
            ? null
            : (id) => setState(() {
                _machineId = id;
                _load();
              }),
      ),
      children: [
        if (_machineId == null) const SettingsNote('No machine is chosen.'),
        if (view != null && settings != null) ...[
          PhoneSettingsCard(
            iconRows: true,
            children: [
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'Serve models from the machine',
                subtitle: settings.enabled
                    ? servingUrl(settings, machine)
                    : null,
                iconWidget: const MockIcon('send', size: 16),
                trailing: Semantics(
                  label: 'Serve models from the machine',
                  child: PhoneSettingsSwitch(
                    value: settings.enabled,
                    onChanged: _saving
                        ? null
                        : (on) => _save(_with(settings, enabled: on)),
                  ),
                ),
              ),
              if (settings.enabled) ...[
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Allow other devices on the network',
                  subtitle: settings.lan
                      ? 'Requests need an API key'
                      : 'Only $machine',
                  trailing: Semantics(
                    label: 'Allow other devices on the network',
                    child: PhoneSettingsSwitch(
                      value: settings.lan,
                      onChanged: _saving ? null : (on) => _setLan(view, on),
                    ),
                  ),
                ),
                if (settings.lan && !view.keys.any(keyUsable))
                  PhoneSettingsTile(
                    referenceStyle: true,
                    title: 'Other devices need an API key',
                    iconWidget: const MockIcon('key', size: 16),
                    trailing: OutlinedButton(
                      onPressed: () => _addKey(view),
                      child: const Text('Add key'),
                    ),
                  ),
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Port',
                  trailing: SizedBox(
                    width: 96,
                    child: TextField(
                      key: const ValueKey('serving-port'),
                      controller: _port,
                      focusNode: _portFocus,
                      enabled: !_saving,
                      keyboardType: TextInputType.number,
                      inputFormatters: [FilteringTextInputFormatter.digitsOnly],
                      textAlign: TextAlign.end,
                      onSubmitted: (_) => _savePort(),
                      decoration: const InputDecoration(isDense: true),
                    ),
                  ),
                ),
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'How to connect',
                  subtitle: 'OpenAI compatible, for any app or another Kanto',
                  onTap: () => _showGuide(
                    servingUrl(settings, machine),
                    settings.models.firstOrNull?.name ?? 'model-name',
                  ),
                ),
              ],
            ],
          ),
          const SizedBox(height: 26),
          if (settings.enabled && sources != null)
            PhoneSettingsSection(
              referenceStyle: true,
              title: 'Served models',
              action: Text(
                '${sources.where((source) => _served(settings, source)).length}'
                ' of ${sources.length}',
                style: TextStyle(color: colors.textMuted, fontSize: 12),
              ),
              child: PhoneSettingsCard(
                children: [
                  for (final source in sources)
                    PhoneSettingsTile(
                      referenceStyle: true,
                      title: source.title,
                      subtitle: source.source,
                      trailing: Semantics(
                        label: 'Serve ${source.title}',
                        child: PhoneSettingsSwitch(
                          value: _served(settings, source),
                          onChanged: _saving
                              ? null
                              : (on) => _setModel(settings, source, on),
                        ),
                      ),
                    ),
                  if (sources.isEmpty)
                    const PhoneEmptyLine('No models to serve yet'),
                ],
              ),
            ),
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'API keys',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                for (final key in view.keys)
                  PhoneSettingsTile(
                    key: ValueKey('serving-key-${key.id}'),
                    referenceStyle: true,
                    title: key.label,
                    subtitle: _keyMeta(key),
                    iconWidget: const MockIcon('key', size: 16),
                    onTap: () => _openKey(key),
                  ),
                if (view.keys.isEmpty) const PhoneEmptyLine('No keys yet'),
                PhoneAddRow(label: 'Add key', onTap: () => _addKey(view)),
              ],
            ),
          ),
        ],
      ],
    );
  }
}

/// New API key: a name, the models it may call and when it stops working.
class _KeyFormSheet extends StatefulWidget {
  const _KeyFormSheet({
    required this.bridge,
    required this.machineId,
    required this.served,
    required this.allowAfter,
  });

  final KantoBridge bridge;
  final String machineId;
  final List<String> served;

  /// Other devices were asked for first; they are allowed once it is made.
  final bool allowAfter;

  @override
  State<_KeyFormSheet> createState() => _KeyFormSheetState();
}

class _KeyFormSheetState extends State<_KeyFormSheet> {
  static const _expiries = {
    'Never': 0,
    '7 days': 7,
    '30 days': 30,
    '90 days': 90,
  };

  final _name = TextEditingController();
  String? _model;
  var _expires = 'Never';
  bool _saving = false;

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  Future<void> _create() async {
    final label = _name.text.trim();
    if (label.isEmpty || _saving) return;
    setState(() => _saving = true);
    final days = _expiries[_expires] ?? 0;
    try {
      final created = await widget.bridge.createServingKey(
        widget.machineId,
        label: label,
        expiresAt: days == 0 ? null : _now() + days * 86400,
        models: [?_model],
      );
      if (mounted) Navigator.of(context).pop(created);
    } catch (_) {
      if (mounted) {
        setState(() => _saving = false);
        showPhoneBanner(context, "Couldn't create the key.");
      }
    }
  }

  Widget _pickButton(String text, VoidCallback onPressed) {
    final colors = KantoColors.of(context);
    return OutlinedButton(
      onPressed: onPressed,
      style: OutlinedButton.styleFrom(
        minimumSize: const Size.fromHeight(44),
        alignment: Alignment.centerLeft,
      ),
      child: Row(
        children: [
          Expanded(
            child: Text(
              text,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(color: colors.textPrimary),
            ),
          ),
          MockIcon('down', size: 14, color: colors.textMuted),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) => SafeArea(
    top: false,
    child: SingleChildScrollView(
      padding: const EdgeInsets.all(16),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text('New API key', style: Theme.of(context).textTheme.titleMedium),
          if (widget.allowAfter) ...[
            const SizedBox(height: 10),
            const SettingsNote(
              'Other devices need an API key. Make one to allow them.',
            ),
          ],
          const SizedBox(height: 14),
          PhoneField(
            label: 'Name',
            child: TextField(
              controller: _name,
              autofocus: true,
              onChanged: (_) => setState(() {}),
              onSubmitted: (_) => _create(),
              decoration: const InputDecoration(
                hintText: 'Laptop, CI, my app',
              ),
            ),
          ),
          const SizedBox(height: 14),
          PhoneField(
            label: 'Models',
            child: _pickButton(
              _model ?? 'All served models',
              () => showChoiceSheet<String>(
                context: context,
                title: 'Models',
                items: [
                  const ChoiceItem(value: '', label: 'All served models'),
                  for (final name in widget.served)
                    ChoiceItem(value: name, label: name),
                ],
                selected: _model ?? '',
                onPick: (value) async =>
                    setState(() => _model = value.isEmpty ? null : value),
              ),
            ),
          ),
          const SizedBox(height: 14),
          PhoneField(
            label: 'Expires',
            child: _pickButton(
              _expires,
              () => showChoiceSheet<String>(
                context: context,
                title: 'Expires',
                items: [
                  for (final value in _expiries.keys)
                    ChoiceItem(value: value, label: value),
                ],
                selected: _expires,
                onPick: (value) async => setState(() => _expires = value),
              ),
            ),
          ),
          const SizedBox(height: 16),
          FilledButton(
            onPressed: _saving || _name.text.trim().isEmpty ? null : _create,
            style: FilledButton.styleFrom(
              minimumSize: const Size.fromHeight(44),
            ),
            child: const Text('Create key'),
          ),
        ],
      ),
    ),
  );
}

/// The new key, shown once.
class _CopyKeySheet extends StatelessWidget {
  const _CopyKeySheet({required this.bearer});

  final String bearer;

  @override
  Widget build(BuildContext context) => SafeArea(
    top: false,
    child: Padding(
      padding: const EdgeInsets.all(16),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text('Copy your key', style: Theme.of(context).textTheme.titleMedium),
          const SizedBox(height: 2),
          Text(
            "You won't see it again",
            style: TextStyle(
              color: KantoColors.of(context).textMuted,
              fontSize: 13,
            ),
          ),
          const SizedBox(height: 14),
          CopyField(text: bearer, label: 'Copy API key'),
          const SizedBox(height: 16),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(),
            style: FilledButton.styleFrom(
              minimumSize: const Size.fromHeight(44),
            ),
            child: const Text('Done'),
          ),
        ],
      ),
    ),
  );
}

/// One key's details; the red button revokes it. Pops true to revoke.
class _KeySheet extends StatelessWidget {
  const _KeySheet({required this.serving});

  final api.ServingKeyRow serving;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final used = serving.lastUsed;
    final expiry = expiryText(serving);
    Widget value(String text) => Text(
      text,
      overflow: TextOverflow.ellipsis,
      style: TextStyle(color: colors.textSecondary, fontSize: 13),
    );
    return SafeArea(
      top: false,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(serving.label, style: Theme.of(context).textTheme.titleMedium),
            const SizedBox(height: 14),
            PhoneSettingsCard(
              iconRows: true,
              children: [
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Key',
                  iconWidget: const MockIcon('key', size: 16),
                  trailing: value(serving.preview),
                ),
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Last used',
                  iconWidget: const MockIcon('clock', size: 16),
                  trailing: value(
                    used == null
                        ? 'Never'
                        : relativeTime(used, _now(), ago: true),
                  ),
                ),
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Models',
                  iconWidget: const MockIcon('layers', size: 16),
                  trailing: ConstrainedBox(
                    constraints: const BoxConstraints(maxWidth: 180),
                    child: value(
                      serving.models.isEmpty
                          ? 'All served models'
                          : serving.models.join(', '),
                    ),
                  ),
                ),
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Expires',
                  iconWidget: const MockIcon('calendar', size: 16),
                  trailing: value(switch (expiry) {
                    '' => 'Never',
                    'expires today' => 'Today',
                    _ => expiry.replaceFirst('expires in', 'In'),
                  }),
                ),
              ],
            ),
            const SizedBox(height: 10),
            const SettingsNote(
              'Anything using this key loses access right away.',
            ),
            const SizedBox(height: 16),
            FilledButton(
              onPressed: () => Navigator.of(context).pop(true),
              style: FilledButton.styleFrom(
                backgroundColor: colors.danger,
                minimumSize: const Size.fromHeight(44),
              ),
              child: const Text('Revoke key'),
            ),
          ],
        ),
      ),
    );
  }
}

/// How to connect: the base URL, an example request, and the other-Kanto
/// path.
class _GuideSheet extends StatelessWidget {
  const _GuideSheet({required this.url, required this.model});

  final String url;
  final String model;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return SafeArea(
      top: false,
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(16),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              'How to connect',
              style: Theme.of(context).textTheme.titleMedium,
            ),
            const SizedBox(height: 14),
            PhoneField(
              label: 'Base URL',
              child: CopyField(text: url, label: 'Copy base URL'),
            ),
            const SizedBox(height: 14),
            PhoneField(
              label: 'Example',
              child: Container(
                padding: const EdgeInsets.all(12),
                decoration: BoxDecoration(
                  color: colors.input,
                  border: Border.all(color: colors.border),
                  borderRadius: BorderRadius.circular(8),
                ),
                child: SingleChildScrollView(
                  scrollDirection: Axis.horizontal,
                  child: SelectableText(
                    exampleRequest(url, model),
                    style: const TextStyle(
                      fontFamily: 'Phone Mono',
                      fontSize: 12,
                    ),
                  ),
                ),
              ),
            ),
            const SizedBox(height: 14),
            const SettingsNote(
              'From another Kanto: Providers › Add connection › Custom '
              'Provider, with this URL and an API key.',
            ),
          ],
        ),
      ),
    );
  }
}
