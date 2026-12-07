import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'settings_form_dialog.dart';
import 'settings_widgets.dart';

/// The Machines page's network settings for one machine: the default route,
/// proxies and per-service routes. Edits are a draft until Save.
class NetworkSection extends StatefulWidget {
  const NetworkSection({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;
  final String machineId;

  @override
  State<NetworkSection> createState() => _NetworkSectionState();
}

class _NetworkSectionState extends State<NetworkSection> {
  late String? _machineId = widget.machineId;
  Map<String, dynamic>? _saved;
  Map<String, dynamic>? _draft;
  List<dynamic> _targets = [];
  final _settingsRead = SettingsRead<Map<String, dynamic>>();
  final _targetsRead = SettingsRead<List<dynamic>>();
  final _secretRead = SettingsRead<List<api.SecretRow>?>();
  final _feedback = PhoneSettingsFeedback();
  final _targetLabels = <String, String>{};
  final _proxyConflicts = <String>{};
  final _routeConflicts = <String, String>{};
  bool _busy = false;
  bool _refreshing = false;
  bool _openingProxy = false;

  Map<String, dynamic> get _configuration => _draft!;
  List<dynamic> get _proxies => _configuration['proxies'] as List<dynamic>;
  List<dynamic> get _routes => _configuration['overrides'] as List<dynamic>;
  bool get _dirty =>
      _routeConflicts.isNotEmpty ||
      (_saved != null &&
          jsonEncode(_draft) != jsonEncode(_saved!['configuration']));
  bool get _canSave =>
      !_busy &&
      _dirty &&
      !_openingProxy &&
      !_refreshing &&
      _proxyConflicts.isEmpty &&
      _routeConflicts.isEmpty &&
      !_missingProxy(_configuration['default_egress']) &&
      !_routes.any((route) => _missingProxy(route['binding']));

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(NetworkSection oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId ||
        oldWidget.bridge != widget.bridge) {
      _reset(widget.machineId);
    }
  }

  @override
  void dispose() {
    _cancelReads();
    _feedback.clear();
    super.dispose();
  }

  void _cancelReads() {
    _settingsRead.cancel(clear: true);
    _targetsRead.cancel(clear: true);
    _secretRead.cancel(clear: true);
  }

  void _reset(String? machineId) {
    _cancelReads();
    _feedback.clear();
    _machineId = machineId;
    _saved = null;
    _draft = null;
    _targets = [];
    _targetLabels.clear();
    _proxyConflicts.clear();
    _routeConflicts.clear();
    _busy = false;
    _refreshing = false;
    _openingProxy = false;
    _load();
  }

  String _targetKey(dynamic target) {
    final scope = target['scope'];
    return jsonEncode([scope['kind'], scope['id']]);
  }

  String _routeLabel(dynamic route) {
    final scope = route['scope'];
    final kind = switch (scope['kind']) {
      'provider' => 'Provider',
      'account' => 'Account',
      'connector' => 'Connector',
      'mcp' => 'MCP',
      final String kind => kind,
      _ => 'Service',
    };
    return _targetLabels[_targetKey(route)] ?? "$kind · ${scope['id']}";
  }

  Future<void> _load() async {
    final id = _machineId;
    final bridge = widget.bridge;
    if (id == null) return;
    await Future.wait([
      if (!_busy && !_dirty && !_openingProxy && !_refreshing)
        _settingsRead.load(
          () async =>
              jsonDecode(await bridge.networkSettings(id))
                  as Map<String, dynamic>,
          () {
            if (_busy || _dirty || _openingProxy) return;
            setState(() => _applySaved(_settingsRead.value!));
          },
        ),
      _targetsRead.load(
        () async =>
            jsonDecode(await bridge.networkTargets(id)) as List<dynamic>,
        () => setState(() {
          _targets = _targetsRead.value!;
          for (final target in _targets) {
            _targetLabels[_targetKey(target)] = target['label'] as String;
          }
        }),
      ),
    ]);
  }

  void _applySaved(Map<String, dynamic> saved) {
    _saved = saved;
    _proxyConflicts.clear();
    _routeConflicts.clear();
    _draft =
        jsonDecode(jsonEncode(saved['configuration'])) as Map<String, dynamic>;
  }

  Future<void> _reload() {
    _feedback.clear();
    return _load();
  }

  void _edit(VoidCallback change) {
    _feedback.clear();
    setState(change);
  }

  Future<void> _save() async {
    if (!_canSave) return;
    final machineId = _machineId!;
    final bridge = widget.bridge;
    final finish = _feedback.begin(context);
    _settingsRead.cancel();
    setState(() => _busy = true);
    bool current() =>
        mounted && machineId == _machineId && bridge == widget.bridge;
    try {
      final saved =
          jsonDecode(
                await bridge.saveNetworkSettings(
                  machineId,
                  jsonEncode({
                    'expected_revision': _saved!['revision'],
                    'configuration': _configuration,
                  }),
                ),
              )
              as Map<String, dynamic>;
      if (current()) setState(() => _applySaved(saved));
    } catch (error) {
      if (current()) {
        if (error == 'network_settings_conflict') {
          setState(() => _refreshing = true);
          finish('Network settings changed. Review your edits before saving.');
          _settingsRead.load(
            () async =>
                jsonDecode(await bridge.networkSettings(machineId))
                    as Map<String, dynamic>,
            () => setState(() => _rebase(_settingsRead.value!)),
          );
          return;
        }
        final saved = _saved!['configuration'] as Map<String, dynamic>;
        final routesChanged = ['default_egress', 'overrides'].any(
          (key) => jsonEncode(_configuration[key]) != jsonEncode(saved[key]),
        );
        finish(
          routesChanged
              ? "Couldn't save the network settings."
              : "Couldn't save the proxy.",
        );
      }
    } finally {
      if (current()) setState(() => _busy = false);
    }
  }

  void _rebase(Map<String, dynamic> latest) {
    final before = _saved!['configuration'] as Map<String, dynamic>;
    final edited = _configuration;
    _applySaved(latest);

    bool changed(dynamic a, dynamic b) => jsonEncode(a) != jsonEncode(b);
    if (changed(before['default_egress'], edited['default_egress'])) {
      _configuration['default_egress'] = edited['default_egress'];
    }

    const endpointFields = ['url', 'username', 'password'];
    bool endpointChanged(dynamic a, dynamic b) =>
        endpointFields.any((field) => changed(a[field], b[field]));

    void mergeRows(String key, String Function(dynamic) id) {
      final previous = {for (final row in before[key] as List) id(row): row};
      final current = {for (final row in edited[key] as List) id(row): row};
      final merged = {
        for (final row in _configuration[key] as List)
          if (!previous.containsKey(id(row)) || current.containsKey(id(row)))
            id(row): row,
      };
      for (final entry in current.entries) {
        final old = previous[entry.key];
        final newRow = entry.value as Map<String, dynamic>;
        final saved = merged[entry.key];
        if (old == null) {
          if (key == 'overrides' && saved != null) {
            // Adding a route starts at Inherit. Only review an explicit edit.
            final binding = _bindingValue(newRow['binding']);
            if (binding != 'inherit' &&
                binding != _bindingValue(saved['binding'])) {
              _routeConflicts[entry.key] = binding;
            }
            continue;
          }
          merged[entry.key] = newRow;
        } else if (saved == null) {
          if (changed(old, newRow)) merged[entry.key] = newRow;
        } else {
          // Never mix credentials from one edit with the other's address.
          final editedEndpoint =
              key == 'proxies' && endpointChanged(old, newRow);
          if (editedEndpoint &&
              endpointChanged(old, saved) &&
              endpointChanged(saved, newRow)) {
            _proxyConflicts.add(entry.key);
          }
          merged[entry.key] = {
            ...(saved as Map),
            for (final field in newRow.entries)
              if (key == 'proxies' && endpointFields.contains(field.key)
                  ? editedEndpoint
                  : changed(old[field.key], field.value))
                field.key: field.value,
          };
        }
      }
      _configuration[key] = merged.values.toList();
    }

    mergeRows('proxies', (row) => row['id'] as String);
    mergeRows('overrides', _targetKey);
    _refreshing = false;
  }

  bool _missingProxy(dynamic binding) =>
      binding['kind'] == 'proxy' &&
      !_proxies.any((proxy) => proxy['id'] == binding['proxy_id']);

  String _bindingValue(dynamic binding) => binding['kind'] == 'proxy'
      ? 'proxy:${binding['proxy_id']}'
      : binding['kind'] as String;

  Map<String, dynamic> _binding(String value) => value.startsWith('proxy:')
      ? {'kind': 'proxy', 'proxy_id': value.substring(6)}
      : {'kind': value};

  static const _removeRoute = 'remove';

  /// A value row whose sheet picks the route. A service route's sheet also
  /// removes it.
  Widget _routeSelect(
    dynamic binding,
    ValueChanged<String> change,
    String label, {
    String? icon,
    VoidCallback? onRemove,
  }) {
    final value = _bindingValue(binding);
    return PhoneSettingsDropdown<String>(
      key: ValueKey('$label:$value:${_proxies.length}'),
      initialValue: value,
      title: label,
      row: true,
      icon: icon,
      items: [
        const DropdownMenuItem(value: 'inherit', child: Text('System default')),
        const DropdownMenuItem(value: 'direct', child: Text('Direct')),
        if (_missingProxy(binding))
          DropdownMenuItem(
            value: value,
            enabled: false,
            child: const Text('Proxy removed. Choose a route.'),
          ),
        for (final proxy in _proxies)
          DropdownMenuItem(
            value: 'proxy:${proxy['id']}',
            child: Text(proxy['label'] as String),
          ),
        if (onRemove != null)
          const DropdownMenuItem(
            value: _removeRoute,
            child: Text('Remove route'),
          ),
      ],
      onChanged: _busy
          ? null
          : (value) {
              if (value == _removeRoute) {
                onRemove?.call();
              } else if (value != null) {
                change(value);
              }
            },
    );
  }

  String _bindingLabel(String value) {
    if (value == 'inherit') return 'System default';
    if (value == 'direct') return 'Direct';
    final proxy = _proxies
        .where((proxy) => 'proxy:${proxy['id']}' == value)
        .firstOrNull;
    return proxy == null ? 'Proxy removed' : "Proxy: ${proxy['label']}";
  }

  Widget _reviewRoute(dynamic route, String edited) {
    final saved = _bindingValue(route['binding']);
    void choose({required bool keepEdit}) {
      _edit(() {
        if (keepEdit) route['binding'] = _binding(edited);
        _routeConflicts.remove(_targetKey(route));
      });
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        PhoneSettingsTile(
          title: _routeLabel(route),
          subtitle: 'Changed on another device',
        ),
        PhoneSettingsTile(
          title: 'Keep saved',
          value: _bindingLabel(saved),
          onTap: () => choose(keepEdit: false),
        ),
        PhoneSettingsTile(
          title: 'Keep edit',
          value: _bindingLabel(edited),
          onTap: () => choose(keepEdit: true),
        ),
      ],
    );
  }

  void _proxy([int? index]) {
    if (_openingProxy || _refreshing) return;
    final id = _machineId!;
    final bridge = widget.bridge;
    final finish = _feedback.begin(context);
    setState(() => _openingProxy = true);
    final proxy = index == null
        ? <String, dynamic>{
            'id': 'proxy-${DateTime.now().microsecondsSinceEpoch}',
            'label': '',
            'url': '',
            'username': null,
            'password': null,
            'bypass_hosts': <dynamic>[],
          }
        : Map<String, dynamic>.from(_proxies[index] as Map);
    var attempts = 0;
    _secretRead.load(
      () async {
        try {
          return await bridge.secretsList(id);
        } catch (_) {
          if (++attempts < 3) rethrow;
          return null;
        }
      },
      () async {
        final secrets = _secretRead.value;
        if (secrets == null) {
          setState(() => _openingProxy = false);
          finish("Couldn't open the proxy.");
          return;
        }
        try {
          await _editProxy(index, proxy, secrets);
        } finally {
          if (mounted && id == _machineId && bridge == widget.bridge) {
            setState(() => _openingProxy = false);
          }
        }
      },
    );
  }

  Future<void> _editProxy(
    int? index,
    Map<String, dynamic> proxy,
    List<api.SecretRow> secrets,
  ) async {
    final id = _machineId;
    final bridge = widget.bridge;
    bool currentProxy() =>
        mounted && id == _machineId && bridge == widget.bridge;
    final proxyId = proxy['id'] as String;
    final reviewEndpoint = _proxyConflicts.contains(proxyId);
    final savedProxy = reviewEndpoint
        ? (_saved!['configuration']['proxies'] as List)
              .firstWhere((row) => row['id'] == proxyId)
        : null;
    final savedSignIn = savedProxy == null || savedProxy['password'] == null
        ? 'None'
        : "Required (${savedProxy['username']})";
    final name = TextEditingController(text: proxy['label'] as String);
    final address = TextEditingController(text: proxy['url'] as String);
    final username = TextEditingController(
      text: proxy['username'] as String? ?? '',
    );
    final bypass = TextEditingController(
      text: (proxy['bypass_hosts'] as List<dynamic>).join('\n'),
    );
    var password = proxy['password'] as Map<String, dynamic>?;
    final eligible = secrets.where((secret) {
      final definition = jsonDecode(secret.definition) as Map<String, dynamic>;
      return secret.state == 'Configured' &&
          definition['owner'] is Map &&
          definition['owner']['kind'] == 'you' &&
          (definition['consumers'] as List<dynamic>).any(
            (consumer) =>
                consumer['kind'] == 'proxy_password' &&
                consumer['id'] == proxy['id'] &&
                consumer['slot'] == 'password',
          );
    }).toList();
    String passwordValue(Map<String, dynamic>? ref) =>
        ref == null ? '' : '${ref['id']}:${ref['revision']}';
    var current = passwordValue(password);
    final inUse =
        _bindingValue(_configuration['default_egress']) ==
            'proxy:${proxy['id']}' ||
        _routes.any(
          (route) => _bindingValue(route['binding']) == 'proxy:${proxy['id']}',
        );
    await showPhoneSheet<bool>(
      context: context,
      builder: (_) => StatefulBuilder(
        builder: (context, update) => SettingsFormDialog(
          title: index == null ? 'New proxy' : name.text,
          controllers: [name, address, username, bypass],
          saveLabel: reviewEndpoint ? 'Confirm' : 'Done',
          onRemove: index == null || inUse
              ? null
              : () async {
                  if (!currentProxy()) return;
                  _edit(() {
                    _proxies.removeAt(index);
                    _proxyConflicts.remove(proxyId);
                  });
                },
          fields: [
            if (savedProxy != null)
              PhoneSettingsCard(
                children: [
                  PhoneSettingsTile(
                    title: 'Use the saved address and sign-in',
                    subtitle: '${savedProxy['url']} · $savedSignIn',
                    onTap: () => update(() {
                      address.text = savedProxy['url'] as String;
                      username.text = savedProxy['username'] as String? ?? '';
                      password =
                          savedProxy['password'] as Map<String, dynamic>?;
                      current = passwordValue(password);
                    }),
                  ),
                ],
              ),
            PhoneField(
              label: 'Name',
              child: TextFormField(
                controller: name,
                autofocus: true,
                validator: (value) => value == null || value.trim().isEmpty
                    ? 'Enter a name.'
                    : null,
              ),
            ),
            PhoneField(
              label: 'Address',
              child: TextFormField(
              controller: address,
              decoration: const InputDecoration(
                hintText: 'https://proxy.example.com:8080',
              ),
              validator: (value) {
                final uri = Uri.tryParse(value ?? '');
                return uri == null ||
                        !['http', 'https'].contains(uri.scheme) ||
                        uri.host.isEmpty ||
                        uri.userInfo.isNotEmpty ||
                        uri.hasQuery ||
                        uri.hasFragment
                    ? 'Enter an HTTP(S) address without credentials.'
                    : null;
              },
              ),
            ),
            PhoneField(
              label: 'Username',
              child: TextFormField(
                controller: username,
                decoration: const InputDecoration(hintText: 'Optional'),
              ),
            ),
            PhoneSettingsDropdown<String>(
              key: ValueKey(current),
              initialValue: current,
              uncontrolled: true,
              title: 'Password from Secrets',
              validator: (value) {
                final hasPassword = value?.isNotEmpty ?? false;
                if (username.text.isNotEmpty && !hasPassword) {
                  return 'Add the password too.';
                }
                if (username.text.isEmpty && hasPassword) {
                  return 'Add the username too.';
                }
                return null;
              },
              items: [
                const DropdownMenuItem(value: '', child: Text('None')),
                if (current.isNotEmpty &&
                    !eligible.any(
                      (secret) => '${secret.id}:${secret.revision}' == current,
                    ))
                  DropdownMenuItem(
                    value: current,
                    enabled: false,
                    child: const Text(
                      'Saved secret not listed (check Secrets)',
                    ),
                  ),
                for (final secret in eligible)
                  DropdownMenuItem(
                    value: '${secret.id}:${secret.revision}',
                    child: Text(secret.name),
                  ),
              ],
              onChanged: (value) => update(() {
                current = value!;
                final parts = current.split(':');
                password = current.isEmpty
                    ? null
                    : {
                        'id': parts.take(parts.length - 1).join(':'),
                        'revision': int.parse(parts.last),
                      };
              }),
            ),
            PhoneAddRow(
              label: 'New secret',
              onTap: () async {
                final secret = await _passwordSecret(proxy['id'] as String);
                if (secret == null || !context.mounted) return;
                update(() {
                  eligible.add(secret);
                  current = '${secret.id}:${secret.revision}';
                  password = {'id': secret.id, 'revision': secret.revision};
                });
              },
            ),
            PhoneField(
              label: 'Skip the proxy for',
              hint: 'One host per line',
              child: TextFormField(
                controller: bypass,
                minLines: 3,
                maxLines: 6,
              ),
            ),
          ],
          onSave: () async {
            if (!currentProxy()) return;
            _edit(() {
              final next = {
                ...proxy,
                'label': name.text.trim(),
                'url': address.text.trim(),
                'username': username.text.isEmpty ? null : username.text,
                'password': password,
                'bypass_hosts': bypass.text
                    .split('\n')
                    .map((host) => host.trim())
                    .where((host) => host.isNotEmpty)
                    .toList(),
              };
              if (index == null) {
                _proxies.add(next);
              } else {
                _proxies[index] = next;
              }
              _proxyConflicts.remove(proxyId);
            });
          },
        ),
      ),
    );
  }

  Future<api.SecretRow?> _passwordSecret(String proxyId) async {
    final name = TextEditingController();
    final value = TextEditingController();
    final id = 'secret-${DateTime.now().microsecondsSinceEpoch}';
    api.SecretRow? created;
    await showPhoneSheet<bool>(
      context: context,
      builder: (_) => SettingsFormDialog(
        title: 'New secret',
        controllers: [name, value],
        fields: [
          PhoneField(
            label: 'Name',
            child: TextFormField(
              controller: name,
              autofocus: true,
              validator: (text) => text == null || text.trim().isEmpty
                  ? 'Add a name and a value.'
                  : null,
            ),
          ),
          PhoneField(
            label: 'Value',
            child: PhoneSecretInput(
              controller: value,
              validator: (text) => text == null || text.isEmpty
                  ? 'Add a name and a value.'
                  : null,
            ),
          ),
        ],
        onSave: () async {
          created = await widget.bridge.saveSecret(
            _machineId!,
            jsonEncode({
              'id': id,
              'expected_revision': null,
              'definition': {
                'name': name.text.trim(),
                'metadata': {'kind': 'token'},
                'owner': {'kind': 'you'},
                'expires_at': null,
                'consumers': [
                  {'kind': 'proxy_password', 'id': proxyId, 'slot': 'password'},
                ],
              },
              'replacement': value.text,
            }),
          );
        },
      ),
    );
    return created;
  }

  bool _hasRoute(dynamic target) =>
      _routes.any((route) => _targetKey(route) == _targetKey(target));

  Future<void> _addRoute() async {
    _feedback.clear();
    final id = _machineId;
    final bridge = widget.bridge;
    final available = _targets.where((target) => !_hasRoute(target)).toList();
    await showPhoneSheet<void>(
      context: context,
      builder: (context) => SettingsFormDialog(
        title: 'Add route',
        controllers: const [],
        fields: [
          Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              for (final target in available)
                PhoneSheetRow(
                  label: target['label'] as String,
                  onTap: target['unavailable'] != null
                      ? null
                      : () {
                          Navigator.of(context).pop();
                          if (!mounted ||
                              id != _machineId ||
                              bridge != widget.bridge ||
                              _draft == null ||
                              _hasRoute(target)) {
                            return;
                          }
                          setState(
                            () => _routes.add({
                              'scope': target['scope'],
                              'binding': {'kind': 'inherit'},
                            }),
                          );
                        },
                ),
            ],
          ),
        ],
      ),
    );
  }

  Future<void> _support() {
    _feedback.clear();
    var checking = false;
    return showPhoneSheet<void>(
      context: context,
      builder: (_) => StatefulBuilder(
        builder: (context, update) => SettingsFormDialog(
          title: 'Connection support',
          controllers: const [],
          fields: [
            Text(
              "Applies to new connections. SOCKS and custom certificates aren't supported. If the proxy fails, the request fails.",
              style: TextStyle(
                color: KantoColors.of(context).textMuted,
                fontSize: 12,
                height: 1.45,
              ),
            ),
            Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
            PhoneSheetRow(
              label: 'Reload saved settings',
              icon: 'refresh',
              onTap: _busy || _dirty || checking ? null : _reload,
            ),
            PhoneSheetRow(
              label: 'Check settings',
              icon: 'checks',
              onTap: _busy || _dirty || checking
                  ? null
                  : () async {
                      final id = _machineId;
                      final revision = _saved?['revision'] as int?;
                      if (id == null || revision == null) return;
                      final bridge = widget.bridge;
                      final finish = _feedback.begin(context);
                      update(() => checking = true);
                      var valid = false;
                      try {
                        final value =
                            jsonDecode(
                                  await bridge.checkNetworkSettings(
                                    id,
                                    revision,
                                  ),
                                )
                                as Map<String, dynamic>;
                        valid = value['valid'] == true;
                      } catch (_) {
                        // A check has no effect to replay.
                      }
                      if (!context.mounted) return;
                      update(() => checking = false);
                      if (id == _machineId &&
                          bridge == widget.bridge &&
                          revision == _saved?['revision']) {
                        finish(
                          valid
                              ? 'Settings are valid. Connection not tested.'
                              : "Couldn't check.",
                        );
                      }
                    },
            ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final draft = _draft;
    if (draft == null) return const SizedBox.shrink();
    final canAddRoute =
        !_busy &&
        !_openingProxy &&
        _targets.any(
          (target) => target['unavailable'] == null && !_hasRoute(target),
        );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        PhoneSettingsSection(
          title: 'Network',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              _routeSelect(
                _configuration['default_egress'],
                (value) => _edit(
                  () => _configuration['default_egress'] = _binding(value),
                ),
                'Default route',
                icon: 'network',
              ),
              PhoneSettingsTile(
                title: 'Connection support',
                iconWidget: const MockIcon('info', size: 14.4),
                onTap: _openingProxy ? null : _support,
              ),
            ],
          ),
        ),
        PhoneSettingsSection(
          title: 'Proxies',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              for (final entry in _proxies.indexed)
                PhoneSettingsTile(
                  title: entry.$2['label'] as String,
                  subtitle: _proxyConflicts.contains(entry.$2['id'])
                      ? 'Review address and sign-in'
                      : entry.$2['url'] as String,
                  iconWidget: const MockIcon('shield', size: 14.4),
                  onTap: _busy || _openingProxy || _refreshing
                      ? null
                      : () => _proxy(entry.$1),
                ),
              PhoneAddRow(
                label: 'Add proxy',
                onTap:
                    _busy ||
                        _openingProxy ||
                        _refreshing ||
                        _proxies.length >= 32
                    ? null
                    : () => _proxy(),
              ),
            ],
          ),
        ),
        PhoneSettingsSection(
          title: 'Per-service routes',
          bottomSpacing: _dirty ? 10.8 : 19.8,
          child: PhoneSettingsCard(
            children: [
              for (final entry in _routes.indexed)
                if (_routeConflicts[_targetKey(entry.$2)] case final edited?)
                  _reviewRoute(entry.$2, edited)
                else
                  _routeSelect(
                    entry.$2['binding'],
                    (value) =>
                        _edit(() => entry.$2['binding'] = _binding(value)),
                    _routeLabel(entry.$2),
                    onRemove: () => _edit(() => _routes.removeAt(entry.$1)),
                  ),
              PhoneAddRow(
                label: 'Add route',
                onTap: canAddRoute ? _addRoute : null,
              ),
            ],
          ),
        ),
        if (_dirty)
          Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: [
              TextButton(
                onPressed: _busy || _openingProxy
                    ? null
                    : () async {
                        _edit(() => _applySaved(_saved!));
                        await _load();
                      },
                child: const Text('Discard'),
              ),
              const SizedBox(width: 7.2),
              FilledButton(
                onPressed: _canSave ? _save : null,
                child: Text(_busy ? 'Saving…' : 'Save'),
              ),
            ],
          ),
      ],
    );
  }
}
