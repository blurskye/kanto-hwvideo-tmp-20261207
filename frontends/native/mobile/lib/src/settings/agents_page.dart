import 'dart:async';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../phone_motion.dart';
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import '../color_tokens.dart';
import '../rust/api.dart' as api;
import 'settings_widgets.dart';
import 'phone_settings_shell.dart';
import 'agent_editor_page.dart';
import 'phone_settings_detail.dart' show PhoneSettingsDetail, SettingsRead;

/// Agent profiles on the connected machine, with independent chat and subagent roles.
class AgentsPage extends StatefulWidget {
  const AgentsPage({super.key, required this.bridge, required this.machineId});

  final KantoBridge bridge;

  /// The machine whose agents are shown, or null when none is chosen.
  final String? machineId;

  @override
  State<AgentsPage> createState() => _AgentsPageState();
}

class _AgentsPageState extends State<AgentsPage> {
  final _agents = SettingsRead<List<api.AgentRow>>();
  int _resource = 0;
  StreamSubscription<void>? _updates;

  @override
  void initState() {
    super.initState();
    _refresh();
  }

  @override
  void didUpdateWidget(AgentsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _resource++;
      _agents.cancel(clear: true);
      _refresh();
    }
  }

  @override
  void dispose() {
    _updates?.cancel();
    _agents.cancel();
    super.dispose();
  }

  void _refresh() {
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    _updates?.cancel();
    if (machineId == null) return;
    _updates = bridge
        .watchProviderAccountChanges(
          machineId,
          () => _agents.load(
            () => bridge.agentRows(machineId),
            () => setState(() {}),
          ),
          also: const {
            api.PhoneChangeDomain.configuration,
            api.PhoneChangeDomain.pools,
            api.PhoneChangeDomain.usage,
          },
        )
        .listen((_) {});
  }

  Future<void> _edit(String id) async {
    final resource = _resource;
    // An agent that exists saves as you go, so the list reads again however
    // the page closed.
    await Navigator.of(context).push<bool>(
      PhoneSettingsRoute(
        reducedMotion: phoneReducedMotion(context),
        builder: (_) => AgentEditorPage(
          bridge: widget.bridge,
          machineId: widget.machineId!,
          id: id,
        ),
      ),
    );
    if (mounted && resource == _resource) _refresh();
  }

  @override
  Widget build(BuildContext context) {
    final agents = _agents.value;
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: 'Agents',
      surfaceColor: focusSettingsBackground(context),
      children: [
        if (widget.machineId == null)
          const SettingsNote('No machine is chosen.')
        else ...[
          const SettingsSectionTitle('Agents'),
          if (agents != null)
            PhoneSettingsCard(
              children: [
                if (agents.isEmpty) const PhoneEmptyLine('No agents yet'),
                for (final agent in agents)
                  _AgentTile(agent: agent, onTap: () => _edit(agent.id)),
                PhoneAddRow(label: 'Add agent', onTap: () => _edit('')),
              ],
            ),
        ],
      ],
    );
  }
}

/// One agent: its name, then what it is for and what it runs on.
class _AgentTile extends StatelessWidget {
  const _AgentTile({required this.agent, required this.onTap});

  final api.AgentRow agent;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final meta = [
      if (agent.role.contains('Subagent')) agent.description,
      agent.modelLine,
    ].where((part) => part.isNotEmpty).join(' · ');
    return InkWell(
      onTap: onTap,
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 12, horizontal: 11),
        child: Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    agent.name,
                    style: TextStyle(
                      color: colors.textPrimary,
                      fontSize: 13,
                      fontWeight: FontWeight.w500,
                      letterSpacing: 0,
                    ),
                  ),
                  const SizedBox(height: 2),
                  Text(
                    meta.isEmpty ? agent.role : meta,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      color: colors.textMuted,
                      fontSize: 11,
                      letterSpacing: 0,
                    ),
                  ),
                ],
              ),
            ),
            Icon(Icons.chevron_right, size: 18, color: colors.textMuted),
          ],
        ),
      ),
    );
  }
}
