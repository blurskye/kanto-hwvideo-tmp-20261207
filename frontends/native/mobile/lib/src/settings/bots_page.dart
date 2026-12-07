import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../bridge.dart';
import '../rust/api.dart' as api;
import '../sidebar/bot_page.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'projects_page.dart' show OpenChat;
import 'settings_widgets.dart';

/// Settings › Bots: how a bot's own copy of a project is made, then every bot
/// on this machine. A row opens the bot's page; Add bot opens a new one.
class BotsPage extends StatefulWidget {
  const BotsPage({
    super.key,
    required this.bridge,
    required this.machineId,
    this.onOpenChat,
    this.onOpenSchedules,
  });

  final KantoBridge bridge;
  final String? machineId;

  /// Bot pages opened from here can open their projects.
  final OpenChat? onOpenChat;
  final VoidCallback? onOpenSchedules;

  @override
  State<BotsPage> createState() => _BotsPageState();
}

class _BotsPageState extends State<BotsPage> {
  late String? _machineId = widget.machineId;
  final _bots = SettingsRead<List<api.BotInfo>>();
  final _chats = SettingsRead<List<api.ProjectGroup>>();
  final _feedback = PhoneSettingsFeedback();

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(BotsPage oldWidget) {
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
    _bots.cancel();
    _chats.cancel();
    super.dispose();
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  void _load() {
    _bots.cancel(clear: true);
    _chats.cancel(clear: true);
    final id = _machineId;
    if (id == null) return;
    final bridge = widget.bridge;
    _bots.load(() => bridge.listBots(id), _changed);
    _chats.load(() => bridge.listChats(id), _changed);
  }


  Future<void> _open([api.BotInfo? bot]) async {
    final id = _machineId;
    if (id == null) return;
    await showBotPage(
      context,
      bridge: widget.bridge,
      machineId: id,
      bot: bot,
      onOpenChat: widget.onOpenChat,
      onOpenSchedules: widget.onOpenSchedules,
    );
    if (!mounted || id != _machineId) return;
    _bots.load(() => widget.bridge.listBots(id), _changed);
    _chats.load(() => widget.bridge.listChats(id), _changed);
  }

  String? _runningChat(api.BotInfo bot) {
    for (final group in _chats.value ?? const <api.ProjectGroup>[]) {
      for (final chat in group.chats) {
        if (chat.runningRunId != null && chat.botIds.contains(bot.id)) {
          return chat.title;
        }
      }
    }
    return null;
  }

  @override
  Widget build(BuildContext context) {
    final bots = _bots.value;
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: 'Bots',
      machinePicker: PhoneSettingsMachinePicker(
        bridge: widget.bridge,
        value: _machineId,
        referenceStyle: true,
        onChanged: (id) => setState(() {
          _machineId = id;
          _load();
        }),
      ),
      children: [
        if (_machineId == null) const SettingsNote('No machine is chosen.'),
        if (bots != null)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Bots',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                for (final bot in bots)
                  _botRow(bot, _runningChat(bot)),
                if (bots.isEmpty) const PhoneEmptyLine('No bots yet'),
                PhoneAddRow(label: 'Add bot', onTap: _open),
              ],
            ),
          ),
      ],
    );
  }

  Widget _botRow(api.BotInfo bot, String? running) => PhoneSettingsTile(
    key: ValueKey('settings-bot-${bot.id}'),
    referenceStyle: true,
    title: bot.name,
    subtitle: running == null
        ? botEngineLabel(bot.engine)
        : 'Running · $running',
    iconWidget: BotAvatar(
      seed: faceSeed(bot),
      picture: bot.icon,
      size: 27,
      working: running != null,
    ),
    onTap: () => _open(bot),
  );
}
