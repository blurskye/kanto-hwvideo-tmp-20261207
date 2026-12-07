import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../mock_icons.dart';
import '../rust/api.dart' as api;
import 'browse_models_page.dart';
import 'machine_defaults_section.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'pool_create_page.dart';
import 'settings_widgets.dart';

/// Models: this machine's pools, the model browser and what new chats start
/// with. The mock's PoolsPanel on a phone is the spec.
class PoolsModelsPage extends StatefulWidget {
  const PoolsModelsPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });
  final KantoBridge bridge;
  final String? machineId;
  @override
  State<PoolsModelsPage> createState() => _PoolsModelsPageState();
}

class _PoolsModelsPageState extends State<PoolsModelsPage> {
  late String? _machineId = widget.machineId;
  final _pools = SettingsRead<api.PoolListPage>();
  bool _loadingPools = false;
  final _feedback = PhoneSettingsFeedback();
  bool _opening = false;
  int _selection = 0;
  String _query = '';

  @override
  void initState() {
    super.initState();
    _refresh();
  }

  @override
  void didUpdateWidget(PoolsModelsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId ||
        !identical(oldWidget.bridge, widget.bridge)) {
      _selectMachine(widget.machineId);
    }
  }

  @override
  void dispose() {
    _pools.cancel();
    super.dispose();
  }

  void _selectMachine(String? id) {
    _pools.cancel(clear: true);
    _feedback.clear();
    setState(() {
      _selection++;
      _machineId = id;
      _query = '';
      _opening = _loadingPools = false;
    });
    _refresh();
  }

  Future<void> _refresh() async {
    final machineId = _machineId;
    final bridge = widget.bridge;
    if (machineId == null) return;
    setState(() => _loadingPools = true);
    await _pools.load(
      () => bridge.poolRows(machineId),
      () => setState(() => _loadingPools = false),
    );
  }

  Future<void> _more(String after) async {
    final machineId = _machineId;
    final previous = _pools.value;
    final bridge = widget.bridge;
    if (machineId == null ||
        _loadingPools ||
        previous == null ||
        previous.nextAfter != after) {
      return;
    }
    final finish = _feedback.begin(context);
    setState(() => _loadingPools = true);
    await _pools.load(
      () async {
        final page = await bridge.poolRows(machineId, after: after);
        return api.PoolListPage(
          pools: [...previous.pools, ...page.pools],
          nextAfter: page.nextAfter,
        );
      },
      () => setState(() => _loadingPools = false),
      onFailure: () {
        setState(() => _loadingPools = false);
        finish("Couldn't load pools.");
      },
    );
  }

  Future<void> _create() async {
    final machineId = _machineId;
    if (machineId == null || _opening) return;
    final selection = _selection;
    bool current() => mounted && selection == _selection;
    final finish = _feedback.begin(context);
    setState(() => _opening = true);
    final bool? saved;
    try {
      saved = await createPool(context, widget.bridge, machineId, current);
    } catch (_) {
      if (!current()) return;
      setState(() => _opening = false);
      finish("Couldn't open the pool.");
      return;
    }
    if (!current()) return;
    setState(() => _opening = false);
    if (saved == true) await _refresh();
  }

  static String _accounts(int count) =>
      count == 1 ? '1 account' : '$count accounts';

  @override
  Widget build(BuildContext context) => PhoneSettingsDetail(
    title: 'Models',
    referenceStyle: true,
    onRefresh: _refresh,
    machinePicker: PhoneSettingsMachinePicker(
      bridge: widget.bridge,
      value: _machineId,
      referenceStyle: true,
      onChanged: _opening ? null : _selectMachine,
    ),
    children: [
      if (_machineId == null)
        const SettingsNote('No machine is chosen.')
      else ...[
        PhoneSettingsSection(
          title: 'Pools',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (_pools.value case final page?) ..._poolList(page),
            ],
          ),
        ),
        PhoneSettingsSection(
          title: 'Models',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              PhoneSettingsTile(
                title: 'Browse models',
                subtitle: 'See what each account offers',
                iconWidget: const MockIcon('search', size: 14.4),
                chevron: true,
                onTap: () => Navigator.of(context).push<void>(
                  MaterialPageRoute(
                    builder: (_) => BrowseModelsPage(
                      bridge: widget.bridge,
                      machineId: _machineId,
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
        MachineDefaultsSection(
          key: ValueKey(_machineId),
          bridge: widget.bridge,
          machineId: _machineId!,
        ),
      ],
    ],
  );

  /// The mock's Pools card: a row per pool, then Add pool. Search shows once
  /// the list is long.
  List<Widget> _poolList(api.PoolListPage page) {
    final colors = KantoColors.of(context);
    final pools = page.pools;
    final query = _query.toLowerCase();
    final rows = pools.where((pool) => pool.label.toLowerCase().contains(query));
    return [
      if (pools.length > 4 || page.nextAfter != null || _query.isNotEmpty) ...[
        TextField(
          onChanged: (value) {
            _feedback.clear();
            setState(() => _query = value);
          },
          style: TextStyle(color: colors.textPrimary, fontSize: 13.5),
          decoration: InputDecoration(
            hintText: 'Search pools',
            prefixIcon: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 10.8),
              child: MockIcon('search', size: 14.4, color: colors.textMuted),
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
            _EmptyLine(
              pools.isEmpty
                  ? 'No pools yet'
                  : page.nextAfter == null
                  ? 'No pools match'
                  : 'No matches in loaded pools',
            ),
          for (final pool in rows)
            PhoneSettingsTile(
              key: ValueKey(pool.id),
              title: pool.label,
              subtitle: _accounts(pool.members),
              iconWidget: const MockIcon('layers', size: 14.4),
              trailing: pool.retired
                  ? const PhoneChip('Retired')
                  : pool.paused
                  ? const PhoneChip('Paused')
                  : null,
            ),
          PhoneAddRow(label: 'Add pool', onTap: _opening ? null : _create),
        ],
      ),
      if (page.nextAfter case final after?)
        Padding(
          padding: const EdgeInsets.only(top: 7.2),
          child: Align(
            alignment: Alignment.centerLeft,
            child: PhoneRowButton(
              label: 'Show more',
              onPressed: _loadingPools ? null : () => _more(after),
            ),
          ),
        ),
    ];
  }
}

/// A card's quiet empty line (`.sk-empty-line`), set in from the icon column.
class _EmptyLine extends StatelessWidget {
  const _EmptyLine(this.text);

  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(46.8, 12.6, 10.8, 12.6),
    child: Text(
      text,
      style: TextStyle(color: KantoColors.of(context).textMuted, fontSize: 12.6),
    ),
  );
}
