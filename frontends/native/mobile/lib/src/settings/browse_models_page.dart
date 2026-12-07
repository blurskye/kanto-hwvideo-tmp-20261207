import 'dart:async';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_settings_detail.dart';
import 'settings_widgets.dart';

/// What each ready account offers, by account, with a search.
class BrowseModelsPage extends StatefulWidget {
  const BrowseModelsPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<BrowseModelsPage> createState() => _BrowseModelsPageState();
}

class _BrowseModelsPageState extends State<BrowseModelsPage> {
  late String? _machineId = widget.machineId;
  final _models = SettingsRead<List<api.ProviderModels>>();
  StreamSubscription<void>? _modelUpdates;
  String _query = '';

  @override
  void initState() {
    super.initState();
    _watchModels();
    _refresh();
  }

  @override
  void didUpdateWidget(BrowseModelsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _select(widget.machineId);
    }
  }

  @override
  void dispose() {
    _modelUpdates?.cancel();
    _models.cancel();
    super.dispose();
  }

  void _watchModels() {
    _modelUpdates?.cancel();
    final id = _machineId;
    if (id == null) return;
    final bridge = widget.bridge;
    var baseline = true;
    _modelUpdates = bridge
        .watchProviderAccountChanges(id, () async {
          // The initial read is shared with pull-to-refresh below.
          if (baseline) {
            baseline = false;
            return;
          }
          await _refresh();
        })
        .listen((_) {});
  }

  Future<void> _refresh() async {
    final id = _machineId;
    if (id == null) return;
    final bridge = widget.bridge;
    await _models.load(
      () async => (await bridge.modelMenu(id)).accounts,
      () => setState(() {}),
    );
  }

  void _select(String? id) {
    _models.cancel(clear: true);
    setState(() => _machineId = id);
    _watchModels();
    _refresh();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: 'Browse models',
      surfaceColor: focusSettingsBackground(context),
      onRefresh: _refresh,
      machinePicker: PhoneSettingsMachinePicker(
        bridge: widget.bridge,
        value: _machineId,
        referenceStyle: true,
        onChanged: _select,
      ),
      children: [
        PhoneSearchField(
          hint: 'Search models',
          onChanged: (value) =>
              setState(() => _query = value.trim().toLowerCase()),
        ),
        const SizedBox(height: 12),
        if (_machineId == null)
          const SettingsNote('No machine is chosen.')
        else
          Builder(
            builder: (context) {
              final providers = _models.value;
              if (providers == null) return const SizedBox.shrink();
              final filtered = [
                for (final provider in providers)
                  (
                    provider,
                    [
                      for (final model in provider.models)
                        if ('${model.label} ${model.id} ${provider.accountLabel}'
                            .toLowerCase()
                            .contains(_query))
                          model,
                    ],
                  ),
              ].where((group) => group.$2.isNotEmpty).toList();
              if (filtered.isEmpty) {
                return Text(
                  'No models found.',
                  style: TextStyle(
                    color: colors.textMuted,
                    fontSize: 11,
                    height: 1.5,
                  ),
                );
              }
              return Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  for (final (provider, models) in filtered)
                    PhoneSettingsSection(
                      title: provider.accountLabel,
                      child: PhoneSettingsCard(
                        iconRows: true,
                        children: [
                          for (final model in models)
                            SettingsRow(
                              label: model.label,
                              icon: Icons.layers_outlined,
                              onTap: null,
                            ),
                        ],
                      ),
                    ),
                ],
              );
            },
          ),
      ],
    );
  }
}
