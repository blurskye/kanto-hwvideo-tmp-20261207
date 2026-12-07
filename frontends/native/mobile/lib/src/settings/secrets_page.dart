import 'dart:async';

import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../mock_icons.dart';
import '../rust/api.dart' as api;
import '../sidebar/bot_page.dart' show showBotPage;
import 'phone_settings_detail.dart';
import 'schedule_time.dart';
import 'secret_detail_page.dart';
import 'secret_kinds.dart';
import 'settings_widgets.dart';

/// Settings › Secrets: every secret belongs to one place, yours, a project's
/// or a bot's, and the list groups them that way with Yours first. A row opens
/// its page; the first card's last row adds one. Values never cross here.
class SecretsPage extends StatefulWidget {
  const SecretsPage({super.key, required this.bridge, required this.machineId});

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<SecretsPage> createState() => _SecretsPageState();
}

typedef _Group = ({SecretPlace place, String title, List<api.SecretRow> rows});

class _SecretsPageState extends State<SecretsPage> {
  late String? _machineId = widget.machineId;
  final _read = SettingsRead<
    ({
      List<api.SecretRow> secrets,
      List<api.ProjectChoice> projects,
      List<api.BotInfo> bots,
    })
  >();
  var _query = '';
  var _limit = 10;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(SecretsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _machineId = widget.machineId;
      _load(clear: true);
    }
  }

  @override
  void dispose() {
    _read.cancel();
    super.dispose();
  }

  void _load({bool clear = false}) {
    if (clear) _read.cancel(clear: true);
    final id = _machineId;
    if (id == null) return;
    final bridge = widget.bridge;
    _read.load(() async {
      final (yours, projects, bots) = await (
        bridge.secretsList(id),
        bridge.botProjects(id),
        bridge.listBots(id),
      ).wait;
      final places = await Future.wait([
        for (final project in projects)
          if (project.directoryId case final directory?)
            bridge.projectSecrets(id, directory),
        for (final bot in bots) bridge.botSecrets(id, bot.id),
      ]);
      return (
        secrets: [...yours, for (final rows in places) ...rows],
        projects: projects,
        bots: bots,
      );
    }, () => setState(() {}));
  }

  List<_Group> _groups(
    List<api.SecretRow> secrets,
    List<api.ProjectChoice> projects,
    List<api.BotInfo> bots,
  ) {
    final order = [
      const SecretPlace.yours(),
      for (final project in projects)
        if (project.directoryId case final id?) SecretPlace.project(id),
      for (final bot in bots) SecretPlace.bot(bot.id),
    ];
    final groups = <SecretPlace, List<api.SecretRow>>{};
    for (final secret in secrets) {
      groups.putIfAbsent(secretPlace(secret), () => []).add(secret);
    }
    int rank(SecretPlace place) {
      final at = order.indexOf(place);
      return at < 0 ? order.length : at;
    }

    return [
      for (final place in groups.keys.toList()
        ..sort((a, b) => rank(a) - rank(b)))
        (
          place: place,
          title: placeName(place, projects, bots),
          rows: groups[place]!,
        ),
    ];
  }

  String _usedBy(
    api.SecretRow secret,
    List<api.ProjectChoice> projects,
    List<api.BotInfo> bots,
  ) {
    final place = secretPlace(secret);
    if (place.botId != null || place.spaceId != null) return '';
    bool uses(api.BotInfo bot) => switch (place.projectId) {
      final id? =>
        bot.projects.rows.any((grant) => grant.projectId == id) ||
            bot.projects.anyProject,
      null => bot.secrets.any((grant) => grant.id == secret.id),
    };
    final names = [
      for (final bot in bots)
        if (uses(bot)) bot.name,
    ];
    if (names.isEmpty) return '';
    final list = names.length > 2
        ? '${names[0]}, ${names[1]} +${names.length - 2}'
        : names.join(', ');
    return 'Used by $list';
  }

  String _meta(
    api.SecretRow secret,
    List<api.SecretRow> all,
    List<api.ProjectChoice> projects,
    List<api.BotInfo> bots,
  ) {
    final definition = secretDefinition(secret);
    final uses = (definition['consumers'] as List? ?? const [])
        .where((consumer) => !isShellConsumer(consumer))
        .length;
    final expires = definition['expires_at'];
    return [
      secretLine(secret),
      _usedBy(secret, projects, bots),
      overrideHint(secret, all, projects),
      if (uses > 0) uses == 1 ? '1 use' : '$uses uses',
      if (expires is int && secret.state == 'Configured')
        'Expires ${dayAndTime(expires, DateTime.now())}',
    ].where((part) => part.isNotEmpty).join(' · ');
  }

  Future<void> _open(api.SecretRow secret) async {
    final id = _machineId;
    final value = _read.value;
    if (id == null || value == null) return;
    await showSecretDetail(
      context,
      bridge: widget.bridge,
      machineId: id,
      secret: secret,
      all: value.secrets,
      projects: value.projects,
      bots: value.bots,
      onOpenBot: (bot) =>
          showBotPage(context, bridge: widget.bridge, machineId: id, bot: bot),
    );
    if (mounted && id == _machineId) _load();
  }

  Future<void> _add() async {
    final id = _machineId;
    final value = _read.value;
    if (id == null || value == null) return;
    final saved = await showNewSecretSheet(
      context,
      bridge: widget.bridge,
      machineId: id,
      existing: value.secrets,
      projects: value.projects,
      bots: value.bots,
    );
    if (saved != null && mounted && id == _machineId) _load();
  }

  /// The group's face or icon before its title.
  Widget _groupLeading(SecretPlace place, List<api.BotInfo> bots) {
    final bot = place.botId == null
        ? null
        : bots.where((bot) => bot.id == place.botId).firstOrNull;
    if (bot != null) {
      return BotAvatar(seed: faceSeed(bot), picture: bot.icon, size: 16);
    }
    return MockIcon(
      place.isYours ? 'user' : 'folder',
      size: 14,
      color: KantoColors.of(context).textMuted,
    );
  }

  /// Two places with one name say which is which.
  String _groupTitle(_Group group, List<_Group> groups) {
    final clash = groups.any(
      (other) => other.place != group.place && other.title == group.title,
    );
    if (!clash) return group.title;
    final kind = group.place.isYours ? 'yours' : group.place.kind;
    return '${group.title} · $kind';
  }

  @override
  Widget build(BuildContext context) {
    final value = _read.value;
    final words = _query.trim().toLowerCase();
    final groups = value == null
        ? const <_Group>[]
        : [
            for (final group in _groups(
              value.secrets,
              value.projects,
              value.bots,
            ))
              (
                place: group.place,
                title: group.title,
                rows: [
                  for (final secret in group.rows)
                    if (words.isEmpty ||
                        [
                          secret.name,
                          secretKind(secret).username,
                          group.title,
                        ].join(' ').toLowerCase().contains(words))
                      secret,
                ],
              ),
          ].where((group) => group.rows.isNotEmpty).toList();
    // Show more counts rows across the groups, in their order.
    var left = words.isEmpty
        ? _limit
        : groups.fold(0, (count, group) => count + group.rows.length);
    final shown = <({_Group group, List<api.SecretRow> rows})>[];
    for (final group in groups) {
      if (left <= 0) break;
      final rows = group.rows.take(left).toList();
      left -= rows.length;
      shown.add((group: group, rows: rows));
    }
    final total = value?.secrets.length ?? 0;
    return PhoneSettingsDetail(
      title: 'Secrets',
      referenceStyle: true,
      machinePicker: PhoneSettingsMachinePicker(
        bridge: widget.bridge,
        referenceStyle: true,
        fontSize: 13,
        value: _machineId,
        onChanged: (id) {
          if (id == _machineId) return;
          setState(() {
            _machineId = id;
            _limit = 10;
          });
          _load(clear: true);
        },
      ),
      children: [
        if (_machineId == null)
          const SettingsNote('No machine is chosen.')
        else if (value != null) ...[
          if (total > 3) ...[
            PhoneSearchField(
              hint: 'Search secrets',
              onChanged: (text) => setState(() => _query = text),
            ),
            const SizedBox(height: 22),
          ],
          for (final (index, entry) in shown.indexed)
            PhoneSettingsSection(
              key: ValueKey('secret-group-${entry.group.place.key}'),
              referenceStyle: true,
              title: _groupTitle(entry.group, groups),
              leading: _groupLeading(entry.group.place, value.bots),
              count: entry.group.rows.length,
              child: PhoneSettingsCard(
                iconRows: true,
                children: [
                  for (final secret in entry.rows)
                    PhoneSettingsTile(
                      key: ValueKey('secret-${secret.id}'),
                      referenceStyle: true,
                      monoTitle: true,
                      title: secret.name,
                      subtitle: _meta(
                        secret,
                        value.secrets,
                        value.projects,
                        value.bots,
                      ),
                      iconWidget: MockIcon(secretIcon(secret), size: 16),
                      trailing: _mark(secret),
                      onTap: () => _open(secret),
                    ),
                  if (index == 0) PhoneAddRow(label: 'Add secret', onTap: _add),
                ],
              ),
            ),
          if (shown.isEmpty)
            PhoneSettingsCard(
              children: [
                PhoneEmptyLine(
                  words.isEmpty ? 'No secrets yet' : 'No secrets match',
                ),
                if (words.isEmpty)
                  PhoneAddRow(label: 'Add secret', onTap: _add),
              ],
            ),
          if (words.isEmpty && total > _limit)
            Align(
              alignment: Alignment.centerLeft,
              child: TextButton(
                onPressed: () => setState(() => _limit += 10),
                child: const Text('Show more'),
              ),
            ),
        ],
      ],
    );
  }

  /// Only exceptions get a mark: revoked, expired or missing.
  Widget? _mark(api.SecretRow secret) {
    final text = switch (secret.state) {
      'Revoked' => 'Revoked',
      'Expired' => 'Expired',
      'Unavailable' => 'Missing',
      _ => null,
    };
    if (text == null) return null;
    final colors = KantoColors.of(context);
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(text, style: TextStyle(color: colors.danger, fontSize: 12)),
        const SizedBox(width: 6),
        MockIcon('right', size: 14, color: colors.textMuted),
      ],
    );
  }
}
