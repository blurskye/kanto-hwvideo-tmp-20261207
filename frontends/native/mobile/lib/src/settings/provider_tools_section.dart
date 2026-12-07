import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../grabber_sheet.dart';
import '../phone_motion.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'provider_accounts_page.dart';
import 'provider_logo.dart';
import 'settings_widgets.dart';

/// Provider tools on Tools & permissions: the mock's ProviderTools card.
class ProviderToolsSection extends StatefulWidget {
  const ProviderToolsSection({
    super.key,
    required this.bridge,
    required this.machineId,
  });
  final KantoBridge bridge;
  final String machineId;
  @override
  State<ProviderToolsSection> createState() => _ProviderToolsSectionState();
}

class _ProviderToolsSectionState extends State<ProviderToolsSection> {
  final _tools = SettingsRead<List<dynamic>>();
  final _feedback = PhoneSettingsFeedback();
  bool _busy = false;
  bool _locked = false;
  int _resource = 0;
  int _selection = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(ProviderToolsSection oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _resource++;
      _feedback.clear();
      _tools.cancel(clear: true);
      _busy = false;
      _locked = false;
      _load();
    }
  }

  @override
  void dispose() {
    _tools.cancel();
    _feedback.clear();
    super.dispose();
  }

  void _load() {
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    _tools.load(
      () async => jsonDecode(await bridge.providerTools(machineId)) as List,
      () => setState(() => _locked = false),
    );
  }

  Future<void> _save(
    Map<String, dynamic> tool,
    String account,
    bool enabled,
  ) async {
    if (_busy || _locked) return;
    final resource = _resource;
    final finish = _feedback.begin(context);
    setState(() => _busy = true);
    try {
      await widget.bridge.updateProviderTool(
        widget.machineId,
        jsonEncode({
          'tool_name': tool['name'],
          'expected_account_id': tool['account_id'],
          'expected_enabled': tool['enabled'],
          'account_id': account,
          'enabled': enabled,
        }),
      );
    } catch (_) {
      if (!mounted || resource != _resource) return;
      _tools.cancel();
      setState(() {
        _selection++;
        _busy = false;
        _locked = true;
      });
      _load();
      finish(PhoneSettingsFeedback.saveFailure);
      return;
    }
    if (!mounted || resource != _resource) return;
    setState(() {
      _selection++;
      _busy = false;
      _locked = true;
    });
    _load();
  }

  Future<void> _connect() async {
    _feedback.clear();
    await Navigator.of(context).push(
      phonePanelRoute(
        context,
        builder: (_) => ProviderAccountsPage(
          bridge: widget.bridge,
          machineId: widget.machineId,
        ),
      ),
    );
    if (mounted) _load();
  }

  Future<void> _choose(
    Map<String, dynamic> tool,
    List accounts,
    String? current,
  ) async {
    _feedback.clear();
    final picked = await showPhoneChoiceSheet<String>(
      context,
      title: '${tool['provider_label']} ${(tool['label'] as String).toLowerCase()}',
      selected: current,
      choices: [
        for (final account in accounts)
          PhoneChoice(account['id'] as String, account['label'] as String),
      ],
    );
    if (picked == null || picked == current || !mounted) return;
    await _save(tool, picked, tool['enabled'] as bool);
  }

  @override
  Widget build(BuildContext context) {
    final tools = _tools.value;
    if (tools == null || tools.isEmpty) return const SizedBox.shrink();
    return PhoneSettingsSection(
      title: 'Provider tools',
      child: PhoneSettingsCard(
        iconRows: true,
        children: [
          for (final raw in tools) _row(raw as Map<String, dynamic>),
        ],
      ),
    );
  }

  /// The mock's row: "`<Provider> <tool>`", the one account (and on a phone
  /// "Experimental") underneath, a picker when there are several accounts
  /// and Connect when there are none.
  Widget _row(Map<String, dynamic> tool) {
    final accounts = tool['accounts'] as List;
    final pin = tool['account_id'] as String?;
    final String? eligible = pin == null
        ? (accounts.length == 1 ? accounts.single['id'] as String : null)
        : (accounts.any((a) => a['id'] == pin) ? pin : null);
    final enabled = tool['enabled'] as bool;
    final idle = !_busy && !_locked;
    String? label(String? id) => id == null
        ? null
        : accounts.firstWhere((a) => a['id'] == id)['label'] as String;
    final meta = [
      if (accounts.length == 1) label(accounts.single['id'] as String),
      if (tool['experimental'] == true) 'Experimental',
    ].whereType<String>().join(' · ');
    final picks = accounts.length > 1;
    return PhoneSettingsTile(
      key: ValueKey((tool['name'], _selection)),
      title:
          '${tool['provider_label']} ${(tool['label'] as String).toLowerCase()}',
      subtitle: meta.isEmpty ? null : meta,
      iconWidget: const ProviderLogo(null),
      value: picks ? (label(eligible) ?? 'Choose') : null,
      onTap: picks && idle ? () => _choose(tool, accounts, eligible) : null,
      trailing: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (pin != null && eligible == null) ...[
            const PhoneChip('Connection missing'),
            const SizedBox(width: 7.2),
          ],
          if (accounts.isEmpty) ...[
            PhoneRowButton(label: 'Connect', onPressed: _connect),
            const SizedBox(width: 7.2),
          ],
          PhoneSettingsSwitch(
            value: enabled,
            onChanged: !idle || (eligible == null && !enabled)
                ? null
                : (value) => _save(tool, eligible ?? pin!, value),
          ),
        ],
      ),
    );
  }
}
