import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../mock_icons.dart';
import '../rust/api.dart' as api;
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';

/// New chats start with: the machine's default agent, model and effort, as
/// the mock's value rows.
class MachineDefaultsSection extends StatefulWidget {
  const MachineDefaultsSection({
    super.key,
    required this.bridge,
    required this.machineId,
  });
  final KantoBridge bridge;
  final String machineId;
  @override
  State<MachineDefaultsSection> createState() => _MachineDefaultsSectionState();
}

class _MachineDefaultsSectionState extends State<MachineDefaultsSection> {
  final _agents = SettingsRead<List<api.AgentChoice>>();
  final _models = SettingsRead<List<api.ProviderModels>>();
  final _defaults = SettingsRead<Map<String, dynamic>>();
  final _feedback = PhoneSettingsFeedback();
  Map<String, dynamic>? _draft;
  bool _saving = false;
  bool _awaitingDefaults = false;
  int _resource = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(MachineDefaultsSection oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _resource++;
      _agents.cancel(clear: true);
      _models.cancel(clear: true);
      _defaults.cancel(clear: true);
      _feedback.clear();
      _draft = null;
      _saving = false;
      _awaitingDefaults = false;
      _load();
    }
  }

  @override
  void dispose() {
    _agents.cancel();
    _models.cancel();
    _defaults.cancel();
    _feedback.clear();
    super.dispose();
  }

  void _load() {
    final bridge = widget.bridge;
    final id = widget.machineId;
    _agents.load(() => bridge.agents(id), () => setState(() {}));
    _models.load(
      () async => (await bridge.modelMenu(id)).accounts,
      () => setState(() {}),
    );
    _loadDefaults();
  }

  void _loadDefaults() {
    final bridge = widget.bridge;
    final id = widget.machineId;
    _defaults.load(
      () async {
        final source = await bridge.machineDefaults(id);
        return jsonDecode(source) as Map<String, dynamic>;
      },
      () => setState(() => _awaitingDefaults = false),
    );
  }

  Future<void> _save(Map<String, dynamic> changes) async {
    final view = _defaults.value;
    if (view == null || _saving || _awaitingDefaults) return;
    final selection = {..._selection(view), ...changes};
    final resource = _resource;
    final finish = _feedback.begin(context);
    setState(() {
      _saving = true;
      _draft = changes;
    });
    var saved = false;
    try {
      await widget.bridge.saveMachineDefaults(
        widget.machineId,
        jsonEncode({'revision': view['revision'], 'selection': selection}),
      );
      saved = true;
    } catch (_) {
      if (!mounted || resource != _resource) return;
      finish(PhoneSettingsFeedback.saveFailure);
    }
    if (!mounted || resource != _resource) return;
    setState(() {
      _saving = false;
      _awaitingDefaults = true;
      if (saved) _draft = null;
    });
    _loadDefaults();
  }

  Map<String, dynamic> _selection(Map<String, dynamic> view) =>
      Map<String, dynamic>.from(
        view['selection'] as Map? ??
            {
              'agent_id': '',
              'provider_id': '',
              'model_id': '',
              'thinking_variant': 'Default',
            },
      );

  String _directKey(Map pin) => jsonEncode([
    pin['provider_id'],
    pin['account_id'],
    pin['model_id'],
    pin['protocol'],
  ]);

  @override
  Widget build(BuildContext context) {
    final view = _defaults.value;
    if (view == null) return const SizedBox(height: 44);
    final agents = _agents.value ?? const <api.AgentChoice>[];
    final providers = _models.value ?? const <api.ProviderModels>[];
    final canSave = !_saving && !_awaitingDefaults;
    final saved = _selection(view);
    final selection = {...saved, ...?_draft};
    final agent = selection['agent_id'] as String;
    final pin = selection['model_selection'] as Map?;
    final model = pin?['kind'] == 'direct' ? _directKey(pin!) : '';
    final savedPin = saved['model_selection'] as Map?;
    final savedModel = savedPin?['kind'] == 'direct' ? _directKey(savedPin!) : '';
    final hasModelDraft = _draft?.containsKey('model_selection') ?? false;
    String? pairLabel;
    final thinking = selection['thinking_variant'] as String;
    final modelOptions = <String, String>{};
    final modelPins = <String, Map<String, String>>{};
    final efforts = <String, String>{};
    for (final provider in providers) {
      for (final item in provider.models) {
        final direct = provider.select(item);
        final protocol = direct.protocol.name;
        final choice = {
          'kind': 'direct',
          'provider_id': direct.providerId,
          'account_id': direct.accountId,
          'model_id': direct.modelId,
          'protocol': '${protocol[0].toUpperCase()}${protocol.substring(1)}',
        };
        final key = _directKey(choice);
        modelPins[key] = choice;
        modelOptions[key] = '${item.label} · ${provider.accountLabel}';
        final matchesSavedPair =
            savedPin == null &&
            direct.providerId == saved['provider_id'] &&
            direct.modelId == saved['model_id'];
        if (matchesSavedPair) pairLabel ??= item.label;
        if (key == savedModel || matchesSavedPair) {
          for (final effort in item.efforts) {
            efforts[effort.label] = effort.label;
          }
        }
      }
    }
    final agentOptions = {
      for (final agent in agents.where((a) => a.isMainAgent)) agent.id: agent.name,
    };
    bool hasModel(Map<String, dynamic> value) =>
        value['model_selection'] != null ||
        ((value['provider_id'] as String).isNotEmpty &&
            (value['model_id'] as String).isNotEmpty);
    final canEditFields = canSave && hasModel(saved);
    final modelLabel = !hasModel(selection)
        ? (modelOptions.isEmpty ? 'Not set' : 'Choose a model')
        : pin == null
        ? (pairLabel ?? selection['model_id'] as String)
        : 'Saved model';

    void discardModelDraft() {
      _feedback.clear();
      setState(() => _draft = null);
    }

    void change(String key, String value) {
      if (saved[key] == value) return;
      _save({key: value});
    }

    return PhoneSettingsSection(
      title: 'New chats start with',
      child: PhoneSettingsCard(
        iconRows: true,
        children: [
          _select(
            'Agent',
            'user',
            agent,
            agentOptions,
            agent.isEmpty ? 'Not set' : agent,
            canEditFields ? (value) => change('agent_id', value) : null,
          ),
          _select(
            'Model',
            'brain',
            model,
            modelOptions,
            modelLabel,
            canSave
                ? (value) {
                    final choice = modelPins[value]!;
                    if (savedModel == value) {
                      if (hasModelDraft) discardModelDraft();
                      return;
                    }
                    _save({
                      'provider_id': choice['provider_id'],
                      'model_id': choice['model_id'],
                      'model_selection': choice,
                    });
                  }
                : null,
          ),
          if (hasModelDraft && canSave)
            PhoneSettingsTile(
              title: 'Discard model change',
              iconWidget: const MockIcon('x', size: 14.4),
              onTap: discardModelDraft,
            ),
          _select(
            'Effort',
            'bolt',
            thinking,
            efforts,
            !hasModel(saved) && modelOptions.isNotEmpty
                ? 'Choose a model first'
                : (thinking.isEmpty ? 'Default' : thinking),
            canEditFields && !hasModelDraft
                ? (value) {
                    if (identical(view, _defaults.value) &&
                        !(_draft?.containsKey('model_selection') ?? false) &&
                        efforts.containsKey(value)) {
                      change('thinking_variant', value);
                    }
                  }
                : null,
          ),
        ],
      ),
    );
  }

  Widget _select(
    String label,
    String icon,
    String value,
    Map<String, String> options,
    String savedLabel,
    ValueChanged<String>? onChanged,
  ) => PhoneSettingsDropdown<String>(
    key: ValueKey('$label/$value'),
    row: true,
    title: label,
    icon: icon,
    searchable: options.length > 8,
    initialValue: value,
    items: [
      for (final option in options.entries)
        DropdownMenuItem(value: option.key, child: Text(option.value)),
      if (!options.containsKey(value))
        DropdownMenuItem(value: value, enabled: false, child: Text(savedLabel)),
    ],
    onChanged: options.isEmpty || onChanged == null
        ? null
        : (next) => onChanged(next!),
  );
}
