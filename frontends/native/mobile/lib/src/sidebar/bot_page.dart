import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../avatar_picture.dart';
import '../bot_avatar.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../composer/choice_page.dart';
import '../composer/model_choice_sheet.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../settings/connectors_page.dart';
import '../settings/grants.dart';
import '../settings/hooks_page.dart';
import '../settings/phone_confirm_sheet.dart';
import '../settings/phone_preferences.dart';
import '../settings/phone_settings_detail.dart';
import '../settings/phone_settings_shell.dart'
    show PhoneSettingsChoices, PhoneSettingsRoute;
import '../settings/projects_page.dart';
import '../settings/prompt_stack.dart';
import '../settings/schedule_editor.dart';
import '../settings/schedule_row.dart';
import '../settings/schedule_time.dart';
import '../settings/secret_detail_page.dart';
import '../settings/secret_kinds.dart';
import '../settings/settings_widgets.dart';
import 'relative_time.dart';
import 'sidebar_parts.dart' show RunningSpinner;

/// Opens a bot's page full screen, or a new bot's when [bot] is null.
/// Resolves after the page closes.
Future<void> showBotPage(
  BuildContext context, {
  required KantoBridge bridge,
  required String machineId,
  api.BotInfo? bot,
  OpenChat? onOpenChat,
  VoidCallback? onOpenSchedules,
}) => Navigator.of(context).push<void>(
  PhoneSettingsRoute<void>(
    reducedMotion: phoneReducedMotion(context),
    builder: (_) => BotPage(
      bridge: bridge,
      machineId: machineId,
      bot: bot,
      onOpenChat: onOpenChat,
      onOpenSchedules: onOpenSchedules,
    ),
  ),
);

/// The delete confirm's line: its chats stay, and what goes with it.
String botRemovalText(api.BotBelongingsView goes) {
  String counted(int count, String word) =>
      count == 0 ? '' : '$count $word${count == 1 ? '' : 's'}';
  final parts = [
    counted(goes.schedules, 'schedule'),
    counted(goes.channels, 'channel link'),
    counted(goes.secrets, 'secret'),
  ].where((part) => part.isNotEmpty).toList();
  if (parts.isEmpty) return 'Its chats stay. It stops answering.';
  final list = parts.length == 1
      ? parts.single
      : '${parts.sublist(0, parts.length - 1).join(', ')} and ${parts.last}';
  return 'Its chats stay. Deleted with it: $list.';
}

/// Asks "Delete `<name>`?" with what goes with it, then deletes the bot. A bot
/// that made projects asks what happens to them instead: kept as yours, or
/// deleted with it. False when the person cancels; a failed read or delete
/// throws.
Future<bool> confirmDeleteBot(
  BuildContext context, {
  required KantoBridge bridge,
  required String machineId,
  required api.BotInfo bot,
}) async {
  final goes = await bridge.botBelongings(machineId, bot.id);
  if (!context.mounted) return false;
  if (goes.projects > 0) {
    final made = [
      for (final project in await bridge.botProjects(machineId))
        if (project.madeBy == bot.id) project.label,
    ];
    if (!context.mounted) return false;
    final deleteProjects = await _askMadeProjects(
      context,
      bot: bot,
      goes: goes,
      made: made.length == goes.projects ? made : const [],
    );
    if (deleteProjects == null) return false;
    await bridge.deleteBotWithProjects(
      machineId,
      bot.id,
      deleteProjects: deleteProjects,
    );
    return true;
  }
  final confirmed = await confirmPhoneAction(
    context: context,
    title: 'Delete ${bot.name}?',
    message: botRemovalText(goes),
    confirmLabel: 'Delete',
  );
  if (!confirmed) return false;
  await bridge.deleteBot(machineId, bot.id);
  return true;
}

/// Keep the projects a bot made (false), delete them too (true), or cancel
/// (null). Deleting takes them off your projects; their files and chats stay.
Future<bool?> _askMadeProjects(
  BuildContext context, {
  required api.BotInfo bot,
  required api.BotBelongingsView goes,
  required List<String> made,
}) {
  final one = goes.projects == 1;
  final name = one && made.length == 1 ? made.single : null;
  final madeName = name ?? (one ? '1 project' : '${goes.projects} projects');
  return showPhoneSheet<bool>(
    context: context,
    builder: (sheet) => SafeArea(
      top: false,
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(16),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              'Delete ${bot.name}?',
              style: Theme.of(sheet).textTheme.titleMedium,
            ),
            const SizedBox(height: 8),
            Text('${botRemovalText(goes)} It made $madeName.'),
            const SizedBox(height: 16),
            PhoneSettingsCard(
              iconRows: true,
              children: [
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: name != null
                      ? 'Keep $name'
                      : one
                      ? 'Keep its project'
                      : 'Keep its projects',
                  subtitle: one ? 'It becomes yours' : 'They become yours',
                  iconWidget: const MockIcon('folder', size: 16),
                  onTap: () => Navigator.of(sheet).pop(false),
                ),
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: name != null
                      ? 'Delete $name too'
                      : one
                      ? 'Delete its project too'
                      : 'Delete its projects too',
                  subtitle: one ? 'Its files stay' : 'Their files stay',
                  iconWidget: const MockIcon('trash', size: 16),
                  onTap: () => Navigator.of(sheet).pop(true),
                ),
              ],
            ),
          ],
        ),
      ),
    ),
  );
}

/// [bot] with other projects, as a project page saves its row.
api.BotInfo botWithProjects(api.BotInfo bot, api.BotProjects projects) =>
    api.BotInfo(
      id: bot.id,
      name: bot.name,
      icon: bot.icon,
      avatarSeed: bot.avatarSeed,
      instructions: bot.instructions,
      agentId: bot.agentId,
      modelSelection: bot.modelSelection,
      provider: bot.provider,
      model: bot.model,
      effort: bot.effort,
      tag: bot.tag,
      browser: bot.browser,
      engine: bot.engine,
      askFirst: bot.askFirst,
      notifications: bot.notifications,
      secrets: bot.secrets,
      projects: projects,
      revision: bot.revision,
    );

/// Where a bot's commands run, as the Runs on list names them.
String botEngineLabel(api.BotEngine engine) => switch (engine) {
  api.BotEngine_Host() => 'This computer',
  api.BotEngine_Sandbox() => 'Sandbox',
  api.BotEngine_Container() => 'Podman',
  api.BotEngine_VirtualMachine() => 'Virtual machine',
  api.BotEngine_Remote() => 'Remote computer',
};

/// What a bot is doing: the chat it runs in, else its next scheduled run.
String botStatus(
  api.BotInfo bot,
  List<api.ProjectGroup> groups,
  List<api.ScheduleRow> schedules,
  DateTime now,
) {
  for (final group in groups) {
    for (final chat in group.chats) {
      if (chat.runningRunId != null && chat.botIds.contains(bot.id)) {
        return 'Running · ${chat.title}';
      }
    }
  }
  final next =
      [
        for (final schedule in schedules)
          if (schedule.botId == bot.id && !schedule.paused) ?schedule.nextAt,
      ]..sort();
  if (next.isEmpty) return 'Idle';
  final when = dayAndTime(next.first, now).replaceFirstMapped(
    RegExp(r'^(Today|Tomorrow)\b'),
    (match) => match[0]!.toLowerCase(),
  );
  return 'Idle · next run $when';
}

const _risky =
    'Deleting outside its copy, pushing or publishing, spending money, '
    'sending messages as you';

const _engineKinds = <(String, String)>[
  ('host', 'This computer'),
  ('sandbox', 'Sandbox'),
  ('container', 'Podman'),
  ('virtual_machine', 'Virtual machine'),
  ('remote', 'Remote computer'),
];

String _engineKind(api.BotEngine engine) => switch (engine) {
  api.BotEngine_Host() => 'host',
  api.BotEngine_Sandbox() => 'sandbox',
  api.BotEngine_Container() => 'container',
  api.BotEngine_VirtualMachine() => 'virtual_machine',
  api.BotEngine_Remote() => 'remote',
};

/// A fresh engine of a kind, with the fields it needs.
api.BotEngine _newEngine(String kind) => switch (kind) {
  'sandbox' => const api.BotEngine.sandbox(network: false),
  'container' => const api.BotEngine.container(
    image: 'debian:stable',
    network: true,
    desktop: true,
  ),
  'virtual_machine' => const api.BotEngine.virtualMachine(
    image: api.BotVmImage.debian(),
    cpus: 2,
    memoryMb: 4096,
  ),
  'remote' => const api.BotEngine.remote(
    host: '',
    port: 22,
    user: '',
    keySecret: '',
  ),
  _ => const api.BotEngine.host(),
};

/// What stops an engine from saving, or null.
String? _engineProblem(api.BotEngine engine) => switch (engine) {
  api.BotEngine_Container(:final image) when image.trim().isEmpty =>
    'Choose a container image.',
  api.BotEngine_VirtualMachine(image: api.BotVmImage_File(:final path))
      when path.trim().isEmpty =>
    'Choose a disk image.',
  api.BotEngine_VirtualMachine(:final cpus) when cpus < 1 || cpus > 16 =>
    'Use 1 to 16 CPUs.',
  api.BotEngine_VirtualMachine(:final memoryMb)
      when memoryMb < 512 || memoryMb > 65536 =>
    'Use 512 to 65536 MB of memory.',
  api.BotEngine_Remote(:final host, :final user)
      when host.trim().isEmpty || user.trim().isEmpty =>
    'Add the host and user.',
  api.BotEngine_Remote(:final port) when port < 1 =>
    'Use a port from 1 to 65535.',
  api.BotEngine_Remote(:final keySecret) when keySecret.isEmpty =>
    'Choose the ssh key secret.',
  _ => null,
};

const _noProjects = api.BotProjects(rows: [], anyProject: false);

/// Pools give no model to read efforts from, so they offer the usual three.
const _poolEfforts = [
  api.EffortOption(key: 'low', label: 'Low'),
  api.EffortOption(key: 'medium', label: 'Medium'),
  api.EffortOption(key: 'high', label: 'High'),
];

/// Phone: a bot's page (Settings › Bots / `<name>`): who it is, its
/// instructions, its model, projects, secrets, channels, browser, where it
/// runs and its schedules. An existing bot saves as you go; a new bot keeps
/// Cancel and Add.
class BotPage extends StatefulWidget {
  const BotPage({
    super.key,
    required this.bridge,
    required this.machineId,
    this.bot,
    this.pickImage,
    this.onOpenChat,
    this.onOpenSchedules,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.BotInfo? bot;
  final AvatarImagePicker? pickImage;

  /// Project pages opened from here can open chats and schedules.
  final OpenChat? onOpenChat;
  final VoidCallback? onOpenSchedules;

  @override
  State<BotPage> createState() => _BotPageState();
}

class _BotPageState extends State<BotPage> {
  /// The last saved bot; null until a new bot is added.
  late api.BotInfo? _base = widget.bot;
  late api.BotInfo _draft = widget.bot ?? _newDraft();
  late final _instructions = TextEditingController(
    text: _draft.instructions,
  );
  final _instructionsFocus = FocusNode();
  final _agents = SettingsRead<List<api.AgentChoice>>();
  final _models = SettingsRead<List<api.ProviderModels>>();
  final _pools = SettingsRead<List<api.BotPoolChoice>>();
  final _bots = SettingsRead<List<api.BotInfo>>();
  final _directories = SettingsRead<List<api.ProjectChoice>>();
  final _secrets = SettingsRead<List<api.SecretRow>>();

  /// Its own secrets: private to it, and they win a name clash.
  final _own = SettingsRead<List<api.SecretRow>>();
  final _schedules = SettingsRead<List<api.ScheduleRow>>();
  final _channels = SettingsRead<List<api.ConnectorRow>>();
  final _chats = SettingsRead<List<api.ProjectGroup>>();

  /// The chats it started, newest first.
  final _started = SettingsRead<List<api.BotStartedChatRow>>();

  /// The projects it made: always Live, never removed.
  final _made = SettingsRead<List<String>>();

  /// Saved hooks scoped to it; the Hooks row shows only when there are some.
  final _hooks = SettingsRead<int>();
  final _feedback = PhoneSettingsFeedback();
  Timer? _textPause;
  Timer? _savedFade;
  bool _saving = false;
  bool _saveAgain = false;
  bool _saved = false;
  bool _adding = false;
  bool _pictureBusy = false;
  bool _closing = false;

  bool get _editing => _base != null;

  api.BotInfo _newDraft() => api.BotInfo(
    id: '',
    name: '',
    icon: '',
    avatarSeed: List.generate(
      16,
      (_) => Random.secure().nextInt(16).toRadixString(16),
    ).join(),
    instructions: '',
    agentId: '',
    provider: '',
    model: '',
    effort: '',
    tag: '',
    browser: false,
    engine: const api.BotEngine.host(),
    askFirst: const [],
    secrets: const [],
    projects: _noProjects,
    revision: 0,
  );

  @override
  void initState() {
    super.initState();
    _instructionsFocus.addListener(() {
      if (!_instructionsFocus.hasFocus) _flushText();
    });
    _load();
  }

  @override
  void dispose() {
    _flushText(leaving: true);
    _textPause?.cancel();
    _savedFade?.cancel();
    _feedback.clear();
    _instructions.dispose();
    _instructionsFocus.dispose();
    for (final read in [
      _agents,
      _models,
      _pools,
      _bots,
      _directories,
      _secrets,
      _own,
      _schedules,
      _channels,
      _chats,
      _started,
      _made,
      _hooks,
    ]) {
      read.cancel();
    }
    super.dispose();
  }

  void _load() {
    final bridge = widget.bridge;
    final id = widget.machineId;
    _agents.load(() => bridge.agents(id), _agentsRead);
    _models.load(
      () async => (await bridge.modelMenu(id)).accounts,
      _modelsRead,
    );
    _pools.load(() => bridge.botPoolChoices(id), _changed);
    _bots.load(() => bridge.listBots(id), _changed);
    _directories.load(() => bridge.botProjects(id), _changed);
    _secrets.load(() => bridge.secretsList(id), _changed);
    final botId = _draft.id;
    if (botId.isEmpty) return;
    _own.load(() => bridge.botSecrets(id, botId), _changed);
    _chats.load(() => bridge.listChats(id), _changed);
    _made.load(() => bridge.botMadeProjects(id, botId), _changed);
    _hooks.load(() => bridge.botHookCount(id, botId), _changed);
    _started.load(() async {
      final rows = <api.BotStartedChatRow>[];
      int? before;
      do {
        final page = await bridge.botStartedChats(id, botId, before: before);
        rows.addAll(page.chats);
        before = page.nextBefore;
      } while (before != null);
      return rows;
    }, _changed);
    _schedules.load(() async {
      final rows = <api.ScheduleRow>[];
      String? after;
      do {
        final page = await bridge.schedulesList(id, after: after);
        rows.addAll(page.schedules);
        after = page.nextAfter;
      } while (after != null);
      return [
        for (final row in rows)
          if (row.botId == botId) row,
      ];
    }, _changed);
    _channels.load(() async {
      final rows = await bridge.connectorsList(id);
      final details = await Future.wait([
        for (final row in rows) bridge.connectorDetail(id, row.id),
      ]);
      return [
        for (final (index, row) in rows.indexed)
          if (details[index].botId == botId) row,
      ];
    }, _changed);
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  /// A new bot starts on the first main agent.
  void _agentsRead() {
    final agents = _agents.value;
    if (!_editing && _draft.agentId.isEmpty && agents != null) {
      final main = agents.where((agent) => agent.isMainAgent).firstOrNull;
      if (main != null) _draft = _with(agentId: main.id);
    }
    _changed();
  }

  /// Effort is never empty: once the models are read, a bot without one gets
  /// its agent's level, else a level its model has.
  void _modelsRead() {
    if (_draft.effort.isEmpty) {
      final effort = _effortFor(_draft.modelSelection, '');
      if (effort.isNotEmpty) _draft = _with(effort: effort);
    }
    _changed();
  }

  api.BotInfo _with({
    String? name,
    String? tag,
    String? icon,
    String? avatarSeed,
    String? instructions,
    String? agentId,
    api.PhoneModelSelection? modelSelection,
    String? provider,
    String? model,
    String? effort,
    bool? browser,
    api.BotEngine? engine,
    List<String>? askFirst,
    List<api.BotSecretGrant>? secrets,
    api.BotProjects? projects,
    int? revision,
    api.BotInfo? from,
  }) {
    final bot = from ?? _draft;
    return api.BotInfo(
      id: bot.id,
      name: name ?? bot.name,
      icon: icon ?? bot.icon,
      avatarSeed: avatarSeed ?? bot.avatarSeed,
      instructions: instructions ?? bot.instructions,
      agentId: agentId ?? bot.agentId,
      modelSelection: modelSelection ?? bot.modelSelection,
      provider: provider ?? bot.provider,
      model: model ?? bot.model,
      effort: effort ?? bot.effort,
      tag: tag ?? bot.tag,
      browser: browser ?? bot.browser,
      engine: engine ?? bot.engine,
      askFirst: askFirst ?? bot.askFirst,
      notifications: bot.notifications,
      secrets: secrets ?? bot.secrets,
      projects: projects ?? bot.projects,
      revision: revision ?? bot.revision,
    );
  }

  /// The levels a bot can pick; never "Default", so effort is never empty.
  List<api.EffortOption> _effortsOf(api.PhoneModelSelection? selection) {
    if (selection is api.PhoneModelSelection_PoolAlias) return _poolEfforts;
    for (final entry in _models.value ?? const <api.ProviderModels>[]) {
      for (final model in entry.models) {
        if (entry.select(model) == selection) {
          return [
            for (final option in model.efforts)
              if (option.key != 'default') option,
          ];
        }
      }
    }
    return const [];
  }

  /// Keeps [current] when the model has it, else the agent's level, else
  /// Medium, else the model's first.
  String _effortFor(api.PhoneModelSelection? selection, String current) {
    final efforts = _effortsOf(selection).map((option) => option.key);
    if (efforts.isEmpty) return current;
    final agent = _agents.value
        ?.where((agent) => agent.id == _draft.agentId)
        .firstOrNull;
    for (final key in [current, agent?.defaultEffort, 'medium']) {
      if (key != null && efforts.contains(key)) return key;
    }
    return efforts.first;
  }

  // Saving.

  String? get _validation {
    final name = _draft.name.trim();
    if (name.isEmpty) return 'Give this bot a name.';
    final taken = _bots.value?.any(
      (bot) =>
          bot.id != _draft.id && bot.name.toLowerCase() == name.toLowerCase(),
    );
    if (taken ?? false) return 'That name is taken.';
    if (name.runes.length > 64) return 'Use 64 characters or fewer.';
    if (utf8.encode(_instructions.text).length > 16 * 1024) {
      return 'Instructions must be 16 KB or smaller.';
    }
    if (_draft.agentId.isEmpty) return 'Choose an agent.';
    return _engineProblem(_draft.engine);
  }

  /// Only what stops this bot from running. It can be saved first.
  String? get _problem {
    final agents = _agents.value;
    if (agents == null) return null;
    if (!agents.any((agent) => agent.isMainAgent)) {
      return 'Turn on a main agent under Agents first.';
    }
    if (!agents.any(
      (agent) => agent.id == _draft.agentId && agent.isMainAgent,
    )) {
      return 'This agent is off. Choose another.';
    }
    final selection = _draft.modelSelection;
    if (selection == null && _draft.model.isEmpty) return 'Choose a model.';
    if (selection case api.PhoneModelSelection_PoolAlias(:final poolId)) {
      final pools = _pools.value;
      if (pools == null) return null;
      final pool = pools.where(
        (choice) => switch (choice.selection) {
          api.PhoneModelSelection_PoolAlias(poolId: final id) => id == poolId,
          _ => false,
        },
      );
      if (!pool.any((choice) => choice.available)) {
        return 'This pool has no available route.';
      }
      return null;
    }
    if (_models.value != null &&
        selection != null &&
        modelChoiceLabel(_models.value!, selection) == null) {
      return 'This model is no longer available. Choose another.';
    }
    return null;
  }

  void _edit(api.BotInfo next) {
    _feedback.clear();
    setState(() => _draft = next);
    if (_editing) unawaited(_save());
  }

  /// Saves the page as it stands. A save that lands while another runs is
  /// saved right after it. A change saved elsewhere is merged field by field:
  /// what was edited here wins, the rest comes from the saved bot.
  Future<void> _save({bool leaving = false}) async {
    if (!_editing || _validation != null || _pictureBusy) return;
    if (_saving) {
      _saveAgain = true;
      return;
    }
    _saving = true;
    final finish = leaving ? null : _feedback.begin(context);
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    String? failure;
    try {
      var sent = _sendable();
      var saved = await bridge.saveBot(machineId, sent);
      if (!saved) {
        final merged = await _merge(sent);
        if (merged == null) {
          failure = 'This bot no longer exists.';
        } else {
          sent = merged;
          saved = await bridge.saveBot(machineId, sent);
          if (!saved) failure = 'These settings changed elsewhere.';
        }
      }
      if (saved) {
        // The new revision, so the next save is not a conflict. Edits made
        // while this one ran stay in the draft.
        final bots = await bridge.listBots(machineId);
        _bots.value = bots;
        final latest = bots.where((bot) => bot.id == sent.id).firstOrNull;
        _base = latest ?? _with(from: sent);
        if (latest != null) _draft = _with(revision: latest.revision);
      }
    } catch (_) {
      failure = "Couldn't save the bot.";
    }
    _saving = false;
    if (leaving || !mounted) return;
    finish?.call(failure);
    if (failure == null) {
      _savedFade?.cancel();
      setState(() => _saved = true);
      _savedFade = Timer(const Duration(milliseconds: 1600), () {
        if (mounted) setState(() => _saved = false);
      });
    }
    if (_saveAgain) {
      _saveAgain = false;
      unawaited(_save());
    }
  }

  api.BotInfo _sendable() => _with(
    name: _draft.name.trim(),
    tag: _draft.tag.trim(),
    instructions: _instructions.text,
  );

  Future<api.BotInfo?> _merge(api.BotInfo sent) async {
    final base = _base!;
    final latest = (await widget.bridge.listBots(
      widget.machineId,
    )).where((bot) => bot.id == base.id).firstOrNull;
    if (latest == null) return null;
    T pick<T>(T mine, T before, T theirs) => mine == before ? theirs : mine;
    final modelEdited =
        sent.modelSelection != base.modelSelection || sent.model != base.model;
    final merged = api.BotInfo(
      id: latest.id,
      name: pick(sent.name, base.name, latest.name),
      icon: pick(sent.icon, base.icon, latest.icon),
      avatarSeed: pick(sent.avatarSeed, base.avatarSeed, latest.avatarSeed),
      instructions: pick(
        sent.instructions,
        base.instructions,
        latest.instructions,
      ),
      agentId: pick(sent.agentId, base.agentId, latest.agentId),
      modelSelection: modelEdited
          ? sent.modelSelection
          : latest.modelSelection,
      provider: modelEdited ? sent.provider : latest.provider,
      model: modelEdited ? sent.model : latest.model,
      effort: pick(sent.effort, base.effort, latest.effort),
      tag: pick(sent.tag, base.tag, latest.tag),
      browser: pick(sent.browser, base.browser, latest.browser),
      engine: pick(sent.engine, base.engine, latest.engine),
      askFirst: _same(sent.askFirst, base.askFirst)
          ? latest.askFirst
          : sent.askFirst,
      notifications: latest.notifications,
      secrets: _same(sent.secrets, base.secrets)
          ? latest.secrets
          : sent.secrets,
      projects: _sameProjects(sent.projects, base.projects)
          ? latest.projects
          : sent.projects,
      revision: latest.revision,
    );
    _base = latest;
    if (mounted) {
      setState(() {
        _draft = merged;
        if (_instructions.text != merged.instructions) {
          _instructions.text = merged.instructions;
        }
      });
    }
    return merged;
  }

  static bool _same<T>(List<T> a, List<T> b) =>
      a.length == b.length && a.toSet().containsAll(b);

  static bool _sameProjects(api.BotProjects a, api.BotProjects b) =>
      a.anyProject == b.anyProject &&
      a.rows.length == b.rows.length &&
      a.rows.every(b.rows.contains);

  void _textEdited(String _) {
    _feedback.clear();
    setState(() {});
    _textPause?.cancel();
    if (_editing) _textPause = Timer(const Duration(milliseconds: 600), _save);
  }

  void _flushText({bool leaving = false}) {
    _textPause?.cancel();
    if (_editing && _instructions.text != _base!.instructions) {
      _draft = _with(instructions: _instructions.text);
      unawaited(_save(leaving: leaving));
    }
  }

  bool get _dirty =>
      !_editing &&
      (_draft.name.trim().isNotEmpty ||
          _draft.tag.trim().isNotEmpty ||
          _instructions.text.isNotEmpty ||
          _draft.icon.isNotEmpty ||
          _draft.engine != const api.BotEngine.host() ||
          !_sameProjects(_draft.projects, _noProjects) ||
          _draft.secrets.isNotEmpty ||
          _draft.browser);

  Future<void> _close() async {
    if (_adding || _closing) return;
    if (_editing) {
      _flushText();
      Navigator.of(context).pop();
      return;
    }
    if (_dirty) {
      final discard = await confirmPhoneAction(
        context: context,
        title: 'Discard this bot?',
        message: "It hasn't been added yet.",
        confirmLabel: 'Discard',
      );
      if (!discard || !mounted) return;
    }
    _closing = true;
    Navigator.of(context).pop();
  }

  Future<void> _add() async {
    if (_editing || _adding || _validation != null || _pictureBusy) return;
    final finish = _feedback.begin(context);
    setState(() => _adding = true);
    try {
      await widget.bridge.saveBot(widget.machineId, _sendable());
    } catch (_) {
      if (!mounted) return;
      setState(() => _adding = false);
      finish("Couldn't add the bot.");
      return;
    }
    if (!mounted) return;
    _closing = true;
    Navigator.of(context).pop();
  }

  Future<void> _delete() async {
    final base = _base;
    if (base == null) return;
    _flushText();
    final finish = _feedback.begin(context);
    try {
      final deleted = await confirmDeleteBot(
        context,
        bridge: widget.bridge,
        machineId: widget.machineId,
        bot: base,
      );
      if (!deleted || !mounted) return;
    } catch (_) {
      if (mounted) finish("Couldn't delete the bot.");
      return;
    }
    _closing = true;
    _base = null;
    Navigator.of(context).pop();
  }

  // Picture and name.

  bool get _hasPicture =>
      _draft.icon.length <= 16 * 1024 &&
      (_draft.icon.startsWith('data:image/jpeg;base64,') ||
          _draft.icon.startsWith('data:image/png;base64,'));

  String get _look => faceSeed(_draft);

  Future<void> _picture(String choice) async {
    switch (choice) {
      case 'shuffle':
        _edit(
          _with(
            avatarSeed: List.generate(
              16,
              (_) => Random.secure().nextInt(16).toRadixString(16),
            ).join(),
          ),
        );
      case 'remove':
        _edit(_with(icon: ''));
      case 'upload':
        final finish = _feedback.begin(context);
        setState(() => _pictureBusy = true);
        String? picture;
        String? failure;
        try {
          picture = await pickAvatarPicture(picker: widget.pickImage);
        } catch (_) {
          failure = 'Choose an image file.';
        }
        if (!mounted) return;
        setState(() => _pictureBusy = false);
        finish(failure);
        if (picture != null) _edit(_with(icon: picture));
    }
  }

  Future<void> _rename() async {
    final name = TextEditingController(text: _draft.name);
    final tag = TextEditingController(text: _draft.tag);
    void apply() {
      if (!mounted) return;
      if (name.text == _draft.name && tag.text == _draft.tag) return;
      setState(() => _draft = _with(name: name.text, tag: tag.text));
    }

    await showPhoneSheet<void>(
      context: context,
      backgroundColor: KantoColors.of(context).panel,
      builder: (sheet) => DisposeWhenGone(
        notifiers: [name, tag],
        child: SafeArea(
          top: false,
          child: SingleChildScrollView(
            padding: const EdgeInsets.fromLTRB(16, 16, 16, 16),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(
                  'Name and tag',
                  style: Theme.of(sheet).textTheme.titleMedium,
                ),
                const SizedBox(height: 14),
                PhoneField(
                  label: 'Name',
                  child: TextField(
                    controller: name,
                    autofocus: true,
                    textInputAction: TextInputAction.next,
                    onChanged: (_) => apply(),
                    decoration: const InputDecoration(
                      hintText: 'Name your bot',
                    ),
                  ),
                ),
                const SizedBox(height: 14),
                PhoneField(
                  label: 'Tag',
                  child: TextField(
                    controller: tag,
                    maxLength: 24,
                    onChanged: (_) => apply(),
                    onSubmitted: (_) => Navigator.of(sheet).pop(),
                    decoration: const InputDecoration(
                      hintText: 'Support, Research…',
                      counterText: '',
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
    if (mounted && _editing) unawaited(_save());
  }

  /// A text setting on the phone: a value row that opens a sheet with its
  /// field.
  Future<void> _editText({
    required String title,
    required String label,
    required String placeholder,
    required String value,
    required ValueChanged<String> onDone,
  }) async {
    final field = TextEditingController(text: value);
    await showPhoneSheet<void>(
      context: context,
      backgroundColor: KantoColors.of(context).panel,
      builder: (sheet) => DisposeWhenGone(
        notifiers: [field],
        child: SafeArea(
          top: false,
          child: Padding(
            padding: const EdgeInsets.all(16),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(title, style: Theme.of(sheet).textTheme.titleMedium),
                const SizedBox(height: 14),
                PhoneField(
                  label: label,
                  child: TextField(
                    controller: field,
                    autofocus: true,
                    style: const TextStyle(fontFamily: 'Phone Mono'),
                    onSubmitted: (_) => Navigator.of(sheet).pop(),
                    decoration: InputDecoration(hintText: placeholder),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
    final text = field.text;
    if (mounted && text != value) onDone(text);
  }

  // Choices.

  Future<void> _pickAgent() async {
    final agents = _agents.value;
    if (agents == null) return;
    await showChoiceSheet<String>(
      context: context,
      title: 'Agent',
      items: [
        for (final agent in agents)
          if (agent.isMainAgent) ChoiceItem(value: agent.id, label: agent.name),
      ],
      selected: _draft.agentId,
      onPick: (id) async => _edit(_with(agentId: id)),
    );
  }

  Future<void> _pickModel() async {
    final models = _models.value;
    if (models == null) return;
    await showChoiceSheet<api.PhoneModelSelection>(
      context: context,
      title: 'Model',
      searchable: true,
      items: [
        for (final pool in _pools.value ?? const <api.BotPoolChoice>[])
          if (pool.available || pool.selection == _draft.modelSelection)
            ChoiceItem(
              value: pool.selection,
              label: pool.label,
              detail: 'Pool',
            ),
        ...modelChoiceItems(models),
      ],
      selected: _draft.modelSelection,
      onPick: (selection) async {
        final (provider, model) = switch (selection) {
          api.PhoneModelSelection_Direct(:final providerId, :final modelId) =>
            (providerId, modelId),
          api.PhoneModelSelection_PoolAlias() => ('', ''),
        };
        _edit(
          _with(
            modelSelection: selection,
            provider: provider,
            model: model,
            effort: _effortFor(selection, _draft.effort),
          ),
        );
      },
    );
  }

  Future<void> _pickEffort(List<api.EffortOption> efforts) =>
      showChoiceSheet<String>(
        context: context,
        title: 'Effort',
        items: [
          for (final option in efforts)
            ChoiceItem(value: option.key, label: option.label),
        ],
        selected: _draft.effort,
        onPick: (effort) async => _edit(_with(effort: effort)),
      );

  Future<void> _pickEngine() => showChoiceSheet<String>(
    context: context,
    title: 'Runs on',
    items: [
      for (final (kind, label) in _engineKinds)
        ChoiceItem(value: kind, label: label),
    ],
    selected: _engineKind(_draft.engine),
    onPick: (kind) async {
      if (kind != _engineKind(_draft.engine)) {
        _edit(_with(engine: _newEngine(kind)));
      }
    },
  );

  // Grants.

  void _setProjects({List<api.BotGrant>? rows, bool? anyProject}) =>
      _edit(
        _with(
          projects: api.BotProjects(
            rows: rows ?? _draft.projects.rows,
            anyProject: anyProject ?? _draft.projects.anyProject,
          ),
        ),
      );

  void _setRow(api.BotGrant row, api.BotGrant? next) => _setProjects(
    rows: [
      for (final grant in _draft.projects.rows)
        if (grant.projectId != row.projectId)
          grant
        else
          ?next,
    ],
  );

  /// The ids of the projects this bot made, from the daemon and from what
  /// each project says made it.
  Set<String> _madeIds(List<api.ProjectChoice>? choices) => !_editing
      ? const {}
      : {
          ...?_made.value,
          for (final choice in choices ?? const <api.ProjectChoice>[])
            if (choice.madeBy == _draft.id) choice.value,
        };

  Future<void> _addProject(List<api.ProjectChoice> choices) async {
    final rows = _draft.projects.rows;
    final made = _madeIds(choices);
    final addable = [
      for (final choice in choices)
        if (!made.contains(choice.value) &&
            !rows.any((row) => row.projectId == choice.value))
          choice,
    ];
    await showChoiceSheet<String>(
      context: context,
      title: 'Add project',
      empty: 'Every project is already here',
      items: [
        for (final choice in addable)
          ChoiceItem(value: choice.value, label: choice.label),
      ],
      selected: null,
      onPick: (id) async => _setProjects(
        rows: [
          ...rows,
          api.BotGrant(projectId: id),
        ],
      ),
    );
  }

  void _setAsk(String key, bool ask) {
    final asks = {..._draft.askFirst};
    ask ? asks.add(key) : asks.remove(key);
    _edit(_with(askFirst: asks.toList()));
  }

  static const _newSecret = '';

  Future<void> _addSecret(List<api.SecretRow> secrets) async {
    final name = _draft.name.trim();
    var create = false;
    await showChoiceSheet<String>(
      context: context,
      title: 'Add secret',
      empty: 'Every secret of yours is already here',
      items: [
        for (final secret in secrets)
          if (!_draft.secrets.any((grant) => grant.id == secret.id))
            ChoiceItem(
              value: secret.id,
              label: secret.name,
              detail: secretLine(secret),
            ),
        if (_editing)
          ChoiceItem(
            value: _newSecret,
            label: 'New secret…',
            detail: 'Only ${name.isEmpty ? 'this bot' : name} can use it',
          ),
      ],
      selected: null,
      onPick: (id) async {
        if (id == _newSecret) {
          create = true;
          return;
        }
        _edit(_with(secrets: [..._draft.secrets, api.BotSecretGrant(id: id)]));
      },
    );
    // The choice sheet closes first; the form opens in its place.
    if (create) await _newOwnSecret();
  }

  /// Makes a secret only this bot can use, and lets its commands read it.
  Future<void> _newOwnSecret() async {
    final botId = _draft.id;
    if (!mounted || botId.isEmpty) return;
    final saved = await showNewSecretSheet(
      context,
      bridge: widget.bridge,
      machineId: widget.machineId,
      existing: _own.value ?? const [],
      place: SecretPlace.bot(botId),
      bots: [_draft],
    );
    if (saved == null || !mounted) return;
    _own.load(
      () => widget.bridge.botSecrets(widget.machineId, botId),
      _changed,
    );
  }

  Future<void> _openOwn(api.SecretRow secret, List<api.SecretRow> all) async {
    final botId = _draft.id;
    _flushText();
    await showSecretDetail(
      context,
      bridge: widget.bridge,
      machineId: widget.machineId,
      secret: secret,
      all: all,
      projects: _directories.value ?? const [],
      bots: [_draft],
    );
    if (!mounted) return;
    _own.load(
      () => widget.bridge.botSecrets(widget.machineId, botId),
      _changed,
    );
  }

  Future<void> _deleteOwn(api.SecretRow secret) async {
    final name = _draft.name.trim();
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Delete ${secret.name}?',
      message: '${name.isEmpty ? 'It' : name} stops using it right away.',
      confirmLabel: 'Delete',
    );
    if (!confirmed || !mounted) return;
    final finish = _feedback.begin(context);
    final botId = _draft.id;
    try {
      await widget.bridge.deleteSecret(
        widget.machineId,
        secret.id,
        secret.revision,
      );
    } catch (_) {
      finish("Couldn't delete the secret.");
      return;
    }
    if (!mounted) return;
    _own.load(
      () => widget.bridge.botSecrets(widget.machineId, botId),
      _changed,
    );
  }

  void _removeSecret(String id) => _edit(
    _with(secrets: [
      for (final grant in _draft.secrets)
        if (grant.id != id) grant,
    ]),
  );

  Future<void> _push(WidgetBuilder builder) {
    _flushText();
    return Navigator.of(context).push<void>(
      PhoneSettingsRoute<void>(
        reducedMotion: phoneReducedMotion(context),
        builder: builder,
      ),
    );
  }

  /// Hooks in Settings; the count is read again on the way back.
  Future<void> _openHooks() async {
    await _push(
      (_) => HooksPage(bridge: widget.bridge, machineId: widget.machineId),
    );
    final botId = _draft.id;
    if (!mounted || botId.isEmpty) return;
    _hooks.load(
      () => widget.bridge.botHookCount(widget.machineId, botId),
      _changed,
    );
  }

  VoidCallback? _openProject(api.ProjectChoice? choice) {
    final openChat = widget.onOpenChat;
    final openSchedules = widget.onOpenSchedules;
    if (choice == null ||
        choice.projectId == null ||
        openChat == null ||
        openSchedules == null) {
      return null;
    }
    return () => _push(
      (_) => ProjectDetailPage(
        bridge: widget.bridge,
        machineId: widget.machineId,
        project: choice,
        onOpenChat: openChat,
        onOpenSchedules: openSchedules,
      ),
    );
  }

  Future<void> _pauseSchedule(api.ScheduleRow row, bool on) async {
    // A schedule this machine can't run says why instead of turning on.
    if (row.supportReason case final reason? when on) {
      _feedback.begin(context)(reason);
      return;
    }
    final finish = _feedback.begin(context);
    try {
      await widget.bridge.setSchedulePaused(
        machineId: widget.machineId,
        id: row.id,
        revision: row.revision,
        paused: !on,
      );
      finish(null);
    } catch (_) {
      finish("Couldn't change the schedule.");
    }
    if (mounted) _load();
  }

  // Building.

  Widget _icon(String name) => MockIcon(name, size: 16);

  Widget _value(String text) {
    final colors = KantoColors.of(context);
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 170),
          child: Text(
            text,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(color: colors.textMuted, fontSize: 13),
          ),
        ),
        const SizedBox(width: 6),
        MockIcon('right', size: 14, color: colors.textMuted),
      ],
    );
  }

  Widget _switch(bool value, ValueChanged<bool>? onChanged) =>
      PhoneSettingsSwitch(value: value, onChanged: onChanged);

  Widget _number({
    required String label,
    required int value,
    required int max,
    required ValueChanged<int> onChanged,
  }) => _NumberField(
    key: ValueKey(label),
    label: label,
    value: value,
    max: max,
    onChanged: onChanged,
  );

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final draft = _draft;
    final validation = _validation;
    final problem = _problem;
    final agents = _agents.value;
    final agentName = agents
        ?.where((agent) => agent.id == draft.agentId)
        .firstOrNull
        ?.name;
    final models = _models.value;
    final pool = _pools.value
        ?.where((pool) => pool.selection == draft.modelSelection)
        .firstOrNull;
    final modelLabel =
        pool?.label ??
        (models == null
            ? null
            : modelChoiceLabel(models, draft.modelSelection)) ??
        (draft.model.isEmpty ? null : draft.model);
    final efforts = _effortsOf(draft.modelSelection);
    final effortLabel = efforts
        .where((option) => option.key == draft.effort)
        .firstOrNull
        ?.label;
    final directories = _directories.value;
    final secrets = _secrets.value;
    final yours = {
      for (final secret in secrets ?? const <api.SecretRow>[])
        if (secret.state != 'Revoked' && secretPlace(secret).isYours)
          secret.id: secret,
    };
    final own = [
      for (final secret in _own.value ?? const <api.SecretRow>[])
        if (secret.state != 'Revoked') secret,
    ];
    final ownNames = {for (final secret in own) secret.name};
    final reachable = [...own, ...yours.values];
    final keySecrets = [
      ...own,
      for (final secret in yours.values)
        if (!ownNames.contains(secret.name)) secret,
    ];
    final asks = draft.askFirst.toSet();
    final schedules = _schedules.value;
    final channels = _channels.value;
    final chats = _chats.value;
    final running = {
      for (final group in chats ?? const <api.ProjectGroup>[])
        for (final chat in group.chats)
          if (chat.runningRunId != null) chat.id,
    };
    final started = _editing ? _started.value : null;
    final projectNames = {
      for (final choice in directories ?? const <api.ProjectChoice>[])
        ?choice.projectId: choice.label,
    };
    final choiceOf = {
      for (final choice in directories ?? const <api.ProjectChoice>[])
        choice.value: choice,
    };
    final madeIds = _madeIds(directories);
    final projectRows = [
      for (final row in draft.projects.rows)
        if (!madeIds.contains(row.projectId)) row,
    ];
    final status = _editing && chats != null && schedules != null
        ? botStatus(draft, chats, schedules, DateTime.now())
        : null;
    final editingName = _base?.name ?? '';
    final busy = _adding || _pictureBusy;
    return PopScope(
      canPop: _closing || (_editing && !_adding) || (!_dirty && !_adding),
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _close();
      },
      child: PhoneSettingsDetail(
        referenceStyle: true,
        title: _editing ? editingName : 'New bot',
        leading: _editing
            ? null
            : TextButton(
                onPressed: _adding ? null : _close,
                child: const Text('Cancel'),
              ),
        actions: _editing
            ? [
                PhoneSavedMark(on: _saved),
                PopupMenuButton<String>(
                  tooltip: 'More actions',
                  icon: const MockIcon('more', size: 18),
                  onSelected: (_) => _delete(),
                  itemBuilder: (_) => [
                    PopupMenuItem(
                      value: 'delete',
                      child: Row(
                        children: [
                          MockIcon('trash', size: 15, color: colors.danger),
                          const SizedBox(width: 10),
                          // A long name ellipsizes inside the menu's width.
                          Flexible(
                            child: Text(
                              'Delete $editingName',
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: TextStyle(color: colors.danger),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              ]
            : [
                TextButton(
                  onPressed: validation != null || busy ? null : _add,
                  child: Text(_adding ? 'Adding…' : 'Add'),
                ),
              ],
        children: [
          _Hero(
            look: _look,
            picture: draft.icon,
            hasPicture: _hasPicture,
            busy: busy,
            name: draft.name.trim(),
            tag: draft.tag.trim(),
            status: status,
            onPicture: _picture,
            onRename: _rename,
          ),
          const SizedBox(height: 24),
          if (_base case final base?)
            PromptStackSection(
              bridge: widget.bridge,
              machineId: widget.machineId,
              owner: api.PhoneStackOwner.bot(id: base.id),
              ownerName: editingName,
              own: _instructions,
              onOwnChanged: () => _textEdited(''),
              onOwnDone: _flushText,
            )
          else
            PhoneSettingsSection(
              referenceStyle: true,
              title: 'Instructions',
              child: TextField(
                controller: _instructions,
                focusNode: _instructionsFocus,
                enabled: !_adding,
                minLines: 4,
                maxLines: 12,
                onChanged: _textEdited,
                decoration: const InputDecoration(
                  hintText: 'What this bot does and how it works.',
                ),
              ),
            ),
          if (started != null && started.isNotEmpty)
            PhoneSettingsSection(
              referenceStyle: true,
              title: 'Chats',
              count: started.length,
              child: PhoneSettingsCard(
                iconRows: true,
                children: [
                  for (final chat in started)
                    _startedRow(
                      chat,
                      projectNames[chat.projectId],
                      running.contains(chat.chatId),
                    ),
                ],
              ),
            ),
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Model',
            bottomSpacing: problem == null ? 26 : 0,
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Agent',
                  iconWidget: _icon('user'),
                  trailing: _value(agentName ?? draft.agentId),
                  onTap: agents == null ? null : _pickAgent,
                ),
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Model',
                  iconWidget: _icon('brain'),
                  trailing: _value(modelLabel ?? 'Choose a model'),
                  onTap: models == null ? null : _pickModel,
                ),
                if (efforts.isNotEmpty)
                  PhoneSettingsTile(
                    referenceStyle: true,
                    title: 'Effort',
                    iconWidget: _icon('bolt'),
                    trailing: _value(effortLabel ?? draft.effort),
                    onTap: () => _pickEffort(efforts),
                  ),
              ],
            ),
          ),
          if (problem != null)
            Padding(
              padding: const EdgeInsets.only(top: 4, bottom: 18),
              child: SettingsNote(problem),
            ),
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Projects',
            bottomSpacing: 0,
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                for (final id in madeIds)
                  _madeRow(id, choiceOf[id]),
                for (final row in projectRows)
                  _projectRow(row, choiceOf[row.projectId]),
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Any project',
                  subtitle: 'Copy other projects when needed',
                  iconWidget: _icon('layers'),
                  trailing: PhoneSettingsSwitch(
                    value: draft.projects.anyProject,
                    onChanged: (on) => _setProjects(anyProject: on),
                  ),
                ),
                PhoneAddRow(
                  label: 'Add project',
                  onTap: directories == null || _adding
                      ? null
                      : () => _addProject(directories),
                ),
              ],
            ),
          ),
          const GrantNote(),
          const SizedBox(height: 26),
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Secrets',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                for (final secret in own)
                  GrantRow(
                    key: ValueKey('bot-own-secret-${secret.id}'),
                    title: secret.name,
                    mono: true,
                    lead: _icon(secretIcon(secret)),
                    sub: [
                      secretLine(secret),
                      'Its own',
                      overrideHint(secret, reachable, directories ?? const []),
                    ].where((part) => part.isNotEmpty).join(' · '),
                    onOpen: () => _openOwn(secret, reachable),
                    openLabel: 'Edit secret',
                    removeLabel: 'Delete secret',
                    onRemove: () => _deleteOwn(secret),
                  ),
                for (final grant in draft.secrets)
                  GrantRow(
                    key: ValueKey('bot-secret-${grant.id}'),
                    title: yours[grant.id]?.name ?? grant.id,
                    mono: true,
                    lead: _icon(yours[grant.id] == null
                        ? 'key' : secretIcon(yours[grant.id]!)),
                    sub: [
                      if (yours[grant.id] case final secret?) secretLine(secret),
                      'Yours',
                    ].join(' · '),
                    removeLabel: draft.name.trim().isEmpty
                        ? 'Remove from this bot'
                        : 'Remove from ${draft.name.trim()}',
                    onRemove: () => _removeSecret(grant.id),
                  ),
                if (own.isEmpty && draft.secrets.isEmpty)
                  const PhoneEmptyLine('No secrets yet'),
                PhoneAddRow(
                  label: 'Add secret',
                  onTap: secrets == null || _adding
                      ? null
                      : () => _addSecret([...yours.values]),
                ),
              ],
            ),
          ),
          if (_editing && channels != null)
            PhoneSettingsSection(
              referenceStyle: true,
              title: 'Channels',
              child: PhoneSettingsCard(
                iconRows: true,
                children: [
                  for (final channel in channels)
                    PhoneSettingsTile(
                      key: ValueKey('bot-channel-${channel.id}'),
                      referenceStyle: true,
                      title: channel.label.contains(channel.service)
                          ? channel.label
                          : '${channel.service} · ${channel.label}',
                      subtitle: channel.explanation,
                      iconWidget: _icon('messages'),
                      onTap: _openChannels,
                    ),
                  if (channels.isEmpty) const PhoneEmptyLine('No channels yet'),
                  PhoneAddRow(label: 'Add channel', onTap: _openChannels),
                ],
              ),
            ),
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Browser',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                MergeSemantics(
                  child: PhoneSettingsTile(
                    referenceStyle: true,
                    title: 'Uses its browser',
                    subtitle: 'Opens sites, signs in and fills forms',
                    iconWidget: _icon('window'),
                    trailing: _switch(
                      draft.browser,
                      (on) => _edit(_with(browser: on)),
                    ),
                  ),
                ),
              ],
            ),
          ),
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Where it runs',
            bottomSpacing: _editing ? 26 : 10,
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Runs on',
                  iconWidget: _icon('laptop'),
                  trailing: _value(botEngineLabel(draft.engine)),
                  onTap: _adding ? null : _pickEngine,
                ),
                ..._engineRows(draft.engine, keySecrets),
                MergeSemantics(
                  child: PhoneSettingsTile(
                    referenceStyle: true,
                    title: 'Ask before risky commands',
                    subtitle: _risky,
                    iconWidget: _icon('shield'),
                    trailing: _switch(
                      asks.contains('commands'),
                      (on) => _setAsk('commands', on),
                    ),
                  ),
                ),
                if (_editing && (_hooks.value ?? 0) > 0)
                  PhoneSettingsTile(
                    referenceStyle: true,
                    title: 'Hooks',
                    subtitle: '${_hooks.value} for this bot',
                    iconWidget: _icon('bolt'),
                    onTap: () => _openHooks(),
                  ),
              ],
            ),
          ),
          if (_editing && schedules != null)
            PhoneSettingsSection(
              referenceStyle: true,
              title: 'Schedules',
              bottomSpacing: 10,
              child: PhoneSettingsCard(
                iconRows: true,
                children: [
                  for (final schedule in schedules)
                    _scheduleRow(schedule, directories),
                  if (schedules.isEmpty)
                    const PhoneEmptyLine('No schedules yet'),
                  PhoneAddRow(
                    label: 'Add schedule',
                    onTap: () => _push(
                      (_) => ScheduleEditor(
                        bridge: widget.bridge,
                        machineId: widget.machineId,
                        botId: _base?.id,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          if (validation != null && (_editing || draft.name.trim().isNotEmpty))
            Padding(
              padding: const EdgeInsets.fromLTRB(2, 6, 2, 0),
              child: Semantics(
                liveRegion: true,
                child: Text(
                  validation,
                  style: TextStyle(color: colors.danger, fontSize: 13),
                ),
              ),
            ),
        ],
      ),
    );
  }

  /// A chat it started: the project, then Running or when it last moved.
  Widget _startedRow(
    api.BotStartedChatRow chat,
    String? project,
    bool running,
  ) {
    final open = widget.onOpenChat;
    return PhoneSettingsTile(
      key: ValueKey('bot-chat-${chat.chatId}'),
      referenceStyle: true,
      title: chat.title,
      subtitle: [
        ?project,
        if (running) 'Running' else relativeTime(chat.updatedAt, nowSeconds()),
      ].where((part) => part.isNotEmpty).join(' · '),
      iconWidget: BotAvatar(
        seed: _look,
        picture: _draft.icon,
        size: 20,
        working: running,
      ),
      trailing: running
          ? Semantics(label: 'Running', child: const RunningSpinner())
          : null,
      onTap: open == null
          ? null
          : () {
              _flushText();
              open(
                api.ChatSummary(
                  id: chat.chatId,
                  title: chat.title,
                  botIds: [_draft.id],
                  updatedAt: chat.updatedAt,
                  unread: 0,
                ),
              );
            },
    );
  }

  Widget _madeRow(String id, api.ProjectChoice? choice) => GrantRow(
    key: ValueKey('bot-project-$id'),
    title: choice?.label ?? 'Project',
    sub: 'Lives in its home folder',
    lead: _icon('folder'),
    onOpen: _openProject(choice),
    openLabel: 'Open project',
  );

  Widget _projectRow(api.BotGrant row, api.ProjectChoice? choice) => GrantRow(
    key: ValueKey('bot-project-${row.projectId}'),
    title: choice?.label ?? 'Project',
    lead: _icon('folder'),
    sub: 'Works in its own copy',
    onOpen: _openProject(choice),
    openLabel: 'Open project',
    removeLabel: _draft.name.trim().isEmpty
        ? 'Remove from this bot'
        : 'Remove from ${_draft.name.trim()}',
    onRemove: () => _setRow(row, null),
  );

  void _openChannels() => _push(
    (_) => ConnectorsPage(bridge: widget.bridge, machineId: widget.machineId),
  );

  Widget _scheduleRow(
    api.ScheduleRow schedule,
    List<api.ProjectChoice>? directories,
  ) => ScheduleListRow(
    row: schedule,
    bot: _base,
    project: directories
        ?.where(
          (choice) =>
              schedule.projectId != null &&
              choice.projectId == schedule.projectId,
        )
        .firstOrNull
        ?.label,
    onOpen: widget.onOpenSchedules,
    onTurn: (on) => _pauseSchedule(schedule, on),
  );

  List<Widget> _engineRows(
    api.BotEngine engine,
    List<api.SecretRow>? secrets,
  ) => switch (engine) {
    api.BotEngine_Host() => const [],
    api.BotEngine_Sandbox(:final network) => [
      _networkRow(network, (on) => api.BotEngine.sandbox(network: on)),
    ],
    api.BotEngine_Container(:final image, :final network, :final desktop) => [
      PhoneSettingsTile(
        referenceStyle: true,
        title: 'Image',
        iconWidget: _icon('layers'),
        trailing: _value(image.isEmpty ? 'debian:stable' : image),
        onTap: () => _editText(
          title: 'Image',
          label: 'Container image',
          placeholder: 'debian:stable',
          value: image,
          onDone: (value) => _edit(
            _with(
              engine: api.BotEngine.container(
                image: value,
                network: network,
                desktop: desktop,
              ),
            ),
          ),
        ),
      ),
      _networkRow(
        network,
        (on) => api.BotEngine.container(
          image: image,
          network: on,
          desktop: desktop,
        ),
      ),
      MergeSemantics(
        child: PhoneSettingsTile(
          referenceStyle: true,
          title: 'Desktop',
          subtitle: 'Desktop starts when needed, stops when idle',
          iconWidget: _icon('monitor'),
          trailing: _switch(
            desktop,
            (on) => _edit(
              _with(
                engine: api.BotEngine.container(
                  image: image,
                  network: network,
                  desktop: on,
                ),
              ),
            ),
          ),
        ),
      ),
    ],
    api.BotEngine_VirtualMachine(:final image, :final cpus, :final memoryMb) =>
      [
        PhoneSettingsTile(
          referenceStyle: true,
          title: 'Disk image',
          iconWidget: _icon('database'),
          trailing: PhoneSettingsChoices<String>(
            referenceStyle: true,
            fontSize: 13,
            value: switch (image) {
              api.BotVmImage_Debian() => 'debian',
              api.BotVmImage_Arch() => 'arch',
              api.BotVmImage_File() => 'path',
            },
            options: const [
              ('debian', 'Debian'),
              ('arch', 'Arch'),
              ('path', 'Your own'),
            ],
            onChanged: (value) => _edit(
              _with(
                engine: api.BotEngine.virtualMachine(
                  image: switch (value) {
                    'debian' => const api.BotVmImage.debian(),
                    'arch' => const api.BotVmImage.arch(),
                    _ => api.BotVmImage.file(
                      path: image is api.BotVmImage_File ? image.path : '',
                    ),
                  },
                  cpus: cpus,
                  memoryMb: memoryMb,
                ),
              ),
            ),
          ),
        ),
        if (image case api.BotVmImage_File(:final path))
          PhoneSettingsTile(
            referenceStyle: true,
            title: 'Image file',
            iconWidget: _icon('file'),
            trailing: _value(path.isEmpty ? 'Not set' : path),
            onTap: () => _editText(
              title: 'Image file',
              label: 'Disk image path',
              placeholder: '~/vms/dev.qcow2',
              value: path,
              onDone: (value) => _edit(
                _with(
                  engine: api.BotEngine.virtualMachine(
                    image: api.BotVmImage.file(path: value),
                    cpus: cpus,
                    memoryMb: memoryMb,
                  ),
                ),
              ),
            ),
          ),
        PhoneSettingsTile(
          referenceStyle: true,
          title: 'CPUs',
          iconWidget: _icon('activity'),
          trailing: _number(
            label: 'CPUs',
            value: cpus,
            max: 255,
            onChanged: (value) => _edit(
              _with(
                engine: api.BotEngine.virtualMachine(
                  image: image,
                  cpus: value,
                  memoryMb: memoryMb,
                ),
              ),
            ),
          ),
        ),
        PhoneSettingsTile(
          referenceStyle: true,
          title: 'Memory',
          subtitle: 'In MB',
          iconWidget: _icon('database'),
          trailing: _number(
            label: 'Memory in MB',
            value: memoryMb,
            max: 4294967295,
            onChanged: (value) => _edit(
              _with(
                engine: api.BotEngine.virtualMachine(
                  image: image,
                  cpus: cpus,
                  memoryMb: value,
                ),
              ),
            ),
          ),
        ),
      ],
    api.BotEngine_Remote(
      :final host,
      :final port,
      :final user,
      :final keySecret,
    ) =>
      _remoteRows(host, port, user, keySecret, secrets),
  };

  List<Widget> _remoteRows(
    String host,
    int port,
    String user,
    String keySecret,
    List<api.SecretRow>? secrets,
  ) {
    api.BotEngine remote({String? h, int? p, String? u, String? k}) =>
        api.BotEngine.remote(
          host: h ?? host,
          port: p ?? port,
          user: u ?? user,
          keySecret: k ?? keySecret,
        );
    final keys = [
      for (final secret in secrets ?? const <api.SecretRow>[])
        if (secret.state != 'Revoked' &&
            secretKind(secret).kind == SecretKind.ssh)
          secret.name,
    ];
    return [
      PhoneSettingsTile(
        referenceStyle: true,
        title: 'Host',
        iconWidget: _icon('globe'),
        trailing: _value(host.isEmpty ? 'Not set' : host),
        onTap: () => _editText(
          title: 'Host',
          label: 'Remote host',
          placeholder: 'build.example.com',
          value: host,
          onDone: (value) => _edit(_with(engine: remote(h: value))),
        ),
      ),
      PhoneSettingsTile(
        referenceStyle: true,
        title: 'Port',
        iconWidget: _icon('plug'),
        trailing: _number(
          label: 'Remote port',
          value: port,
          max: 65535,
          onChanged: (value) => _edit(_with(engine: remote(p: value))),
        ),
      ),
      PhoneSettingsTile(
        referenceStyle: true,
        title: 'User',
        iconWidget: _icon('user'),
        trailing: _value(user.isEmpty ? 'Not set' : user),
        onTap: () => _editText(
          title: 'User',
          label: 'Remote user',
          placeholder: 'kanto',
          value: user,
          onDone: (value) => _edit(_with(engine: remote(u: value))),
        ),
      ),
      PhoneSettingsTile(
        referenceStyle: true,
        title: 'SSH key',
        subtitle: keys.isEmpty ? 'Add the key under Secrets first' : null,
        iconWidget: _icon('key'),
        trailing: keys.isEmpty
            ? null
            : _value(keySecret.isEmpty ? 'Choose a secret' : keySecret),
        onTap: keys.isEmpty
            ? null
            : () => showChoiceSheet<String>(
                context: context,
                title: 'SSH key',
                items: [
                  for (final name in keys) ChoiceItem(value: name, label: name),
                ],
                selected: keySecret,
                onPick: (name) async => _edit(_with(engine: remote(k: name))),
              ),
      ),
    ];
  }

  Widget _networkRow(bool network, api.BotEngine Function(bool on) engine) =>
      MergeSemantics(
        child: PhoneSettingsTile(
          referenceStyle: true,
          title: 'Network',
          iconWidget: _icon('network'),
          trailing: _switch(network, (on) => _edit(_with(engine: engine(on)))),
        ),
      );
}

/// The page's head: the face (a button with New look, Upload picture and
/// Remove picture), then the name, what it is doing and its tag, which open
/// the Name and tag sheet.
class _Hero extends StatelessWidget {
  const _Hero({
    required this.look,
    required this.picture,
    required this.hasPicture,
    required this.busy,
    required this.name,
    required this.tag,
    required this.status,
    required this.onPicture,
    required this.onRename,
  });

  final String look;
  final String picture;
  final bool hasPicture;
  final bool busy;
  final String name;
  final String tag;
  final String? status;
  final ValueChanged<String> onPicture;
  final VoidCallback onRename;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: const EdgeInsets.fromLTRB(4, 8, 4, 0),
      child: Row(
        children: [
          PopupMenuButton<String>(
            tooltip: 'Change picture',
            enabled: !busy,
            padding: EdgeInsets.zero,
            onSelected: onPicture,
            itemBuilder: (_) => [
              if (!hasPicture)
                const PopupMenuItem(value: 'shuffle', child: Text('New look')),
              const PopupMenuItem(
                value: 'upload',
                child: Text('Upload picture'),
              ),
              if (hasPicture)
                const PopupMenuItem(
                  value: 'remove',
                  child: Text('Remove picture'),
                ),
            ],
            child: SizedBox.square(
              dimension: 56,
              child: busy
                  ? Center(
                      child: SizedBox.square(
                        dimension: 18,
                        child: CircularProgressIndicator(
                          strokeWidth: 1.5,
                          color: colors.textMuted,
                        ),
                      ),
                    )
                  : BotAvatar(seed: look, picture: picture, size: 56),
            ),
          ),
          const SizedBox(width: 14),
          Expanded(
            child: Semantics(
              button: true,
              label: name.isEmpty ? 'Name your bot' : 'Rename $name',
              excludeSemantics: true,
              child: InkWell(
                onTap: busy ? null : onRename,
                borderRadius: BorderRadius.circular(8),
                child: ConstrainedBox(
                  constraints: const BoxConstraints(minHeight: 44),
                  child: Column(
                    mainAxisAlignment: MainAxisAlignment.center,
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        name.isEmpty ? 'Name your bot' : name,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          color: name.isEmpty
                              ? colors.textMuted
                              : colors.textPrimary,
                          fontSize: 20,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      if (status != null)
                        Text(
                          status!,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(
                            color: colors.textSecondary,
                            fontSize: 14,
                          ),
                        ),
                      if (tag.isNotEmpty)
                        Padding(
                          padding: const EdgeInsets.only(top: 4),
                          child: Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 8,
                              vertical: 2,
                            ),
                            decoration: ShapeDecoration(
                              color: colors.raised,
                              shape: const StadiumBorder(),
                            ),
                            child: Text(
                              tag,
                              style: TextStyle(
                                color: colors.textSecondary,
                                fontSize: 12,
                              ),
                            ),
                          ),
                        ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// A whole number typed at the end of a row. It saves when you press done or
/// leave the field; anything out of range goes back to the saved number.
class _NumberField extends StatefulWidget {
  const _NumberField({
    super.key,
    required this.label,
    required this.value,
    required this.max,
    required this.onChanged,
  });

  final String label;
  final int value;
  final int max;
  final ValueChanged<int> onChanged;

  @override
  State<_NumberField> createState() => _NumberFieldState();
}

class _NumberFieldState extends State<_NumberField> {
  late final _text = TextEditingController(text: '${widget.value}');
  final _focus = FocusNode();

  @override
  void initState() {
    super.initState();
    _focus.addListener(() {
      if (!_focus.hasFocus) _commit();
    });
  }

  @override
  void didUpdateWidget(_NumberField old) {
    super.didUpdateWidget(old);
    if (old.value != widget.value && !_focus.hasFocus) {
      _text.text = '${widget.value}';
    }
  }

  @override
  void dispose() {
    _text.dispose();
    _focus.dispose();
    super.dispose();
  }

  void _commit() {
    final number = int.tryParse(_text.text);
    if (number == null || number > widget.max) {
      _text.text = '${widget.value}';
    } else if (number != widget.value) {
      widget.onChanged(number);
    }
  }

  @override
  Widget build(BuildContext context) => SizedBox(
    width: 88,
    child: Semantics(
      label: widget.label,
      child: TextField(
        controller: _text,
        focusNode: _focus,
        keyboardType: TextInputType.number,
        inputFormatters: [FilteringTextInputFormatter.digitsOnly],
        textAlign: TextAlign.end,
        textInputAction: TextInputAction.done,
        onTapOutside: (_) => _focus.unfocus(),
      ),
    ),
  );
}
