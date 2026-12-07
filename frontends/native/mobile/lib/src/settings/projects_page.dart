import 'dart:async';

import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../composer/choice_page.dart' show ChoiceItem;
import '../composer/model_choice_sheet.dart' show showChoiceSheet;
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../sidebar/bot_page.dart';
import '../sidebar/name_dialog.dart';
import '../sidebar/relative_time.dart';
import '../sidebar/sidebar_parts.dart' show RunningSpinner;
import 'grants.dart';
import 'hooks_page.dart';
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_shell.dart' show PhoneSettingsRoute;
import 'secret_detail_page.dart';
import 'secret_kinds.dart';
import 'settings_widgets.dart';
import 'skills_page.dart';

/// Opens a chat from a settings page; settings closes first.
typedef OpenChat = void Function(api.ChatSummary chat);

/// Settings › Projects: this machine's saved projects, each with its folder.
/// Add project is the sidebar's Create project.
class ProjectsPage extends StatefulWidget {
  const ProjectsPage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.onOpenChat,
    required this.onOpenSchedules,
  });

  final KantoBridge bridge;
  final String? machineId;
  final OpenChat onOpenChat;
  final VoidCallback onOpenSchedules;

  @override
  State<ProjectsPage> createState() => _ProjectsPageState();
}

class _ProjectsPageState extends State<ProjectsPage> {
  late String? _machineId = widget.machineId;
  final _projects = SettingsRead<List<api.ProjectChoice>>();

  /// Bot names, for "Made by".
  final _bots = SettingsRead<List<api.BotInfo>>();
  final _feedback = PhoneSettingsFeedback();
  bool _adding = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(ProjectsPage oldWidget) {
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
    _projects.cancel();
    _bots.cancel();
    super.dispose();
  }

  void _load() {
    _projects.cancel(clear: true);
    _bots.cancel(clear: true);
    _adding = false;
    final id = _machineId;
    if (id == null) return;
    final bridge = widget.bridge;
    void changed() {
      if (mounted) setState(() {});
    }

    _projects.load(
      () async => savedProjects(await bridge.projects(id)),
      changed,
    );
    _bots.load(() => bridge.listBots(id), changed);
  }

  Future<void> _add() async {
    final id = _machineId;
    if (id == null || _adding) return;
    final bridge = widget.bridge;
    final finish = _feedback.begin(context);
    final title = await showDialog<String>(
      context: context,
      builder: (_) =>
          const NameDialog(title: 'Create project', action: 'Create'),
    );
    if (title == null || !mounted || id != _machineId) return;
    setState(() => _adding = true);
    String? failure;
    try {
      await bridge.createProject(id, title);
    } catch (_) {
      failure = "Couldn't save the project.";
    }
    if (!mounted || bridge != widget.bridge || id != _machineId) return;
    setState(() => _adding = false);
    finish(failure);
    _load();
  }

  Future<void> _openProject(api.ProjectChoice project) async {
    final id = _machineId;
    if (id == null) return;
    await Navigator.of(context).push<void>(
      PhoneSettingsRoute<void>(
        reducedMotion: phoneReducedMotion(context),
        builder: (_) => ProjectDetailPage(
          bridge: widget.bridge,
          machineId: id,
          project: project,
          onOpenChat: widget.onOpenChat,
          onOpenSchedules: widget.onOpenSchedules,
        ),
      ),
    );
    if (mounted && id == _machineId) _load();
  }

  @override
  Widget build(BuildContext context) {
    final projects = _projects.value;
    final botNames = {
      for (final bot in _bots.value ?? const <api.BotInfo>[]) bot.id: bot.name,
    };
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: 'Projects',
      machinePicker: PhoneSettingsMachinePicker(
        bridge: widget.bridge,
        value: _machineId,
        referenceStyle: true,
        onChanged: _adding
            ? null
            : (id) => setState(() {
                _machineId = id;
                _load();
              }),
      ),
      children: [
        if (_machineId == null) const SettingsNote('No machine is chosen.'),
        if (projects != null)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Projects',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                if (projects.isEmpty) const PhoneEmptyLine('No projects yet'),
                for (final project in projects)
                  PhoneSettingsTile(
                    key: ValueKey('project-${project.value}'),
                    referenceStyle: true,
                    title: project.label,
                    subtitle: [
                      if (project.madeBy case final bot?)
                        'Made by ${botNames[bot] ?? 'a bot'}',
                      ?project.path,
                    ].join(' · '),
                    iconWidget: const MockIcon('folder', size: 16),
                    onTap: () => _openProject(project),
                  ),
                PhoneAddRow(
                  label: 'Add project',
                  onTap: _adding ? null : _add,
                ),
              ],
            ),
          ),
      ],
    );
  }
}

/// The saved projects among the composer's project choices.
List<api.ProjectChoice> savedProjects(List<api.ProjectChoice> choices) => [
  for (final choice in choices)
    if (choice.projectId != null && choice.value.startsWith('p:')) choice,
];

/// Settings › Projects / `<name>`: its name and folder, its chats, its own
/// secrets and what else is set for it, and Remove. The name saves on its own.
class ProjectDetailPage extends StatefulWidget {
  const ProjectDetailPage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.project,
    required this.onOpenChat,
    required this.onOpenSchedules,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.ProjectChoice project;
  final OpenChat onOpenChat;
  final VoidCallback onOpenSchedules;

  @override
  State<ProjectDetailPage> createState() => _ProjectDetailPageState();
}

const _shownChats = 6;
const _nameSavePause = Duration(milliseconds: 600);

class _ProjectDetailPageState extends State<ProjectDetailPage> {
  late String _savedName = widget.project.label;
  late final _name = TextEditingController(text: widget.project.label);
  final _nameFocus = FocusNode();
  final _chats = SettingsRead<List<api.ChatSummary>>();
  final _secrets = SettingsRead<List<api.SecretRow>>();

  /// Your secrets, for Add secret.
  final _yours = SettingsRead<List<api.SecretRow>>();
  final _bots = SettingsRead<List<api.BotInfo>>();
  final _counts = SettingsRead<api.ProjectToolCountsView>();
  final _feedback = PhoneSettingsFeedback();
  late String _savedPath = widget.project.path ?? '';
  late final _path = TextEditingController(text: _savedPath);
  final _pathFocus = FocusNode();
  Timer? _namePause;
  Timer? _pathPause;
  bool _savingName = false;
  bool _savingPath = false;
  bool _removing = false;
  bool _allChats = false;

  int get _projectId => widget.project.projectId!;
  String? get _directoryId => widget.project.directoryId;

  @override
  void initState() {
    super.initState();
    _nameFocus.addListener(() {
      if (!_nameFocus.hasFocus) _saveName();
    });
    _pathFocus.addListener(() {
      if (!_pathFocus.hasFocus) _savePath();
    });
    _load();
  }

  @override
  void dispose() {
    _namePause?.cancel();
    _pathPause?.cancel();
    _saveName(leaving: true);
    _savePath(leaving: true);
    _name.dispose();
    _nameFocus.dispose();
    _path.dispose();
    _pathFocus.dispose();
    _feedback.clear();
    _chats.cancel();
    _secrets.cancel();
    _yours.cancel();
    _bots.cancel();
    _counts.cancel();
    super.dispose();
  }

  void _load() {
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    _chats.load(() async {
      final groups = await bridge.listChats(machineId);
      final chats = [
        for (final group in groups)
          if (group.projectId == _projectId) ...group.chats,
      ]..sort((a, b) => (b.updatedAt ?? 0).compareTo(a.updatedAt ?? 0));
      return chats;
    }, _changed);
    if (_directoryId case final directory?) {
      _secrets.load(
        () => bridge.projectSecrets(machineId, directory),
        _changed,
      );
      _yours.load(() async {
        return [
          for (final secret in await bridge.secretsList(machineId))
            if (secretPlace(secret).isYours && secret.state != 'Revoked')
              secret,
        ];
      }, _changed);
      _bots.load(() => bridge.listBots(machineId), _changed);
      _counts.load(
        () => bridge.projectToolCounts(
          machineId,
          projectId: _projectId,
          directoryId: directory,
        ),
        _changed,
      );
    }
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  void _nameEdited(String _) {
    _namePause?.cancel();
    _namePause = Timer(_nameSavePause, _saveName);
  }

  /// Saves the name after a pause, on leaving the field and on leaving the
  /// page. A blank name or a failed save puts the saved name back with one
  /// banner.
  Future<void> _saveName({bool leaving = false}) async {
    _namePause?.cancel();
    final title = _name.text.trim();
    final directory = _directoryId;
    if (_savingName || directory == null || title == _savedName) return;
    if (title.isEmpty) {
      if (!leaving) _name.text = _savedName;
      return;
    }
    final finish = leaving ? null : _feedback.begin(context);
    _savingName = true;
    String? failure;
    try {
      final saved = await widget.bridge.renameProject(
        widget.machineId,
        projectId: _projectId,
        directoryId: directory,
        expectedTitle: _savedName,
        title: title,
      );
      _savedName = saved.label;
    } catch (_) {
      failure = "Couldn't rename the project.";
    }
    _savingName = false;
    if (leaving || !mounted) return;
    setState(() {
      if (failure != null || !_nameFocus.hasFocus) _name.text = _savedName;
    });
    finish?.call(failure);
    if (failure == null && _name.text.trim() != _savedName) _saveName();
  }

  void _pathEdited(String _) {
    _pathPause?.cancel();
    _pathPause = Timer(_nameSavePause, _savePath);
  }

  /// Points the project at the folder it was moved to, after a pause, on
  /// leaving the field and on leaving the page. Files never move. A blank
  /// path or a failed save puts the saved path back with one banner.
  Future<void> _savePath({bool leaving = false}) async {
    _pathPause?.cancel();
    final path = _path.text.trim();
    final directory = _directoryId;
    if (_savingPath || directory == null || path == _savedPath) return;
    if (path.isEmpty) {
      if (!leaving) _path.text = _savedPath;
      return;
    }
    final finish = leaving ? null : _feedback.begin(context);
    _savingPath = true;
    String? failure;
    try {
      final moved = await widget.bridge.relocateProject(
        widget.machineId,
        projectId: _projectId,
        directoryId: directory,
        expectedPath: _savedPath,
        path: path,
      );
      _savedPath = moved.path ?? path;
    } catch (_) {
      failure = "Couldn't change the folder.";
    }
    _savingPath = false;
    if (leaving || !mounted) return;
    setState(() {
      if (failure != null || !_pathFocus.hasFocus) _path.text = _savedPath;
    });
    finish?.call(failure);
    if (failure == null && _path.text.trim() != _savedPath) _savePath();
  }

  bool get _busy =>
      _chats.value?.any((chat) => chat.runningRunId != null) ?? false;

  Future<void> _remove() async {
    final directory = _directoryId;
    if (directory == null || _busy || _removing) return;
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Remove $_savedName?',
      message: 'Its chats and files stay. It leaves this list.',
      confirmLabel: 'Remove',
    );
    if (!confirmed || !mounted) return;
    final finish = _feedback.begin(context);
    setState(() => _removing = true);
    try {
      await widget.bridge.forgetProject(
        widget.machineId,
        projectId: _projectId,
        directoryId: directory,
      );
    } catch (_) {
      if (!mounted) return;
      setState(() => _removing = false);
      finish("Couldn't remove the project.");
      return;
    }
    _namePause?.cancel();
    _name.text = _savedName;
    if (mounted) Navigator.of(context).pop();
  }

  void _push(WidgetBuilder builder) {
    _saveName();
    _savePath();
    Navigator.of(context).push<void>(
      PhoneSettingsRoute<void>(
        reducedMotion: phoneReducedMotion(context),
        builder: builder,
      ),
    );
  }

  /// Saves one bot's row for this project, or takes it away (null). A bot
  /// saved elsewhere meanwhile gets the row on top of its latest settings.
  Future<void> _setBotRow(api.BotInfo bot, api.BotGrant? row) async {
    final directory = _directoryId;
    if (directory == null) return;
    api.BotInfo withRow(api.BotInfo bot) => botWithProjects(
      bot,
      api.BotProjects(
        rows: [
          for (final grant in bot.projects.rows)
            if (grant.projectId != directory) grant,
          ?row,
        ],
        anyProject: bot.projects.anyProject,
      ),
    );
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    final finish = _feedback.begin(context);
    setState(() {
      _bots.value = [
        for (final entry in _bots.value ?? const <api.BotInfo>[])
          entry.id == bot.id ? withRow(entry) : entry,
      ];
    });
    String? failure;
    try {
      var saved = await bridge.saveBot(machineId, withRow(bot));
      if (!saved) {
        final latest = (await bridge.listBots(
          machineId,
        )).where((entry) => entry.id == bot.id).firstOrNull;
        saved =
            latest != null && await bridge.saveBot(machineId, withRow(latest));
        if (!saved) failure = 'These settings changed elsewhere.';
      }
    } catch (_) {
      failure = "Couldn't save the bot.";
    }
    if (!mounted) return;
    finish(failure);
    _bots.load(() => bridge.listBots(machineId), _changed);
  }

  Future<void> _addBot(List<api.BotInfo> addable) => showChoiceSheet<String>(
    context: context,
    title: 'Add bot',
    empty: 'Every bot is already here',
    items: [
      for (final bot in addable) ChoiceItem(value: bot.id, label: bot.name),
    ],
    selected: null,
    onPick: (id) async {
      final bot = addable.where((bot) => bot.id == id).firstOrNull;
      final directory = _directoryId;
      if (bot == null || directory == null) return;
      unawaited(
        _setBotRow(
          bot,
          api.BotGrant(projectId: directory),
        ),
      );
    },
  );

  Future<void> _openBot(api.BotInfo bot) async {
    _saveName();
    await showBotPage(
      context,
      bridge: widget.bridge,
      machineId: widget.machineId,
      bot: bot,
      onOpenChat: widget.onOpenChat,
      onOpenSchedules: widget.onOpenSchedules,
    );
    if (mounted) {
      _bots.load(() => widget.bridge.listBots(widget.machineId), _changed);
    }
  }

  Widget _botRow(api.BotInfo bot) {
    final own = bot.projects.rows.any((grant) => grant.projectId == _directoryId);
    return GrantRow(
      key: ValueKey('project-bot-${bot.id}'),
      title: bot.name,
      lead: BotAvatar(seed: faceSeed(bot), picture: bot.icon, size: 22),
      sub: bot.projects.anyProject ? 'Through Any project' : 'Works in its own copy',
      onOpen: () => _openBot(bot),
      openLabel: 'Open bot',
      removeLabel: 'Remove from $_savedName',
      onRemove: own ? () => _setBotRow(bot, null) : null,
    );
  }

  /// This project as a place a secret can belong to.
  List<api.ProjectChoice> get _asPlace => [
    api.ProjectChoice(
      value: _directoryId ?? '',
      label: _savedName,
      projectId: _projectId,
      directoryId: _directoryId,
    ),
  ];

  void _reloadSecrets() {
    final directory = _directoryId;
    if (directory == null || !mounted) return;
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    _secrets.load(() => bridge.projectSecrets(machineId, directory), _changed);
  }

  Future<void> _openSecret(api.SecretRow secret) async {
    await showSecretDetail(
      context,
      bridge: widget.bridge,
      machineId: widget.machineId,
      secret: secret,
      all: _secrets.value ?? const [],
      projects: _asPlace,
      bots: _bots.value ?? const [],
      onOpenBot: _openBot,
    );
    _reloadSecrets();
  }

  static const _newSecret = '';

  /// Your secrets to give it, then New secret… for one only it can use.
  Future<void> _addSecret(List<api.SecretRow> here) async {
    final directory = _directoryId;
    if (directory == null) return;
    final names = {for (final secret in here) secret.name};
    final yours = {
      for (final secret in _yours.value ?? const <api.SecretRow>[])
        if (!names.contains(secret.name)) secret.id: secret,
    };
    var create = false;
    await showChoiceSheet<String>(
      context: context,
      title: 'Add secret',
      empty: 'Every secret of yours is already here',
      items: [
        for (final secret in yours.values)
          ChoiceItem(
            value: secret.id,
            label: secret.name,
            detail: secretLine(secret),
          ),
        const ChoiceItem(
          value: _newSecret,
          label: 'New secret…',
          detail: 'Only this project can use it',
        ),
      ],
      selected: null,
      onPick: (id) async {
        if (id == _newSecret) {
          create = true;
          return;
        }
        // A refused grant keeps the sheet open with its one-line banner.
        if (yours[id] case final secret?) await _grant(secret, true);
      },
      failureText: "Couldn't add the secret.",
    );
    // The choice sheet closes first; the form opens in its place.
    if (create) await _newSecretHere();
  }

  /// Gives one of your secrets to this project or takes it back. The value
  /// never moves; it stays yours.
  Future<void> _give(api.SecretRow secret, bool granted) async {
    if (_directoryId == null) return;
    final finish = _feedback.begin(context);
    String? failure;
    try {
      await _grant(secret, granted);
    } catch (_) {
      failure = granted
          ? "Couldn't add the secret."
          : "Couldn't remove the secret.";
    }
    if (!mounted) return;
    finish(failure);
  }

  /// Sets the grant and rereads the list either way; throws when refused.
  Future<void> _grant(api.SecretRow secret, bool granted) async {
    final directory = _directoryId;
    if (directory == null) return;
    try {
      await widget.bridge.setProjectSecretGrant(
        widget.machineId,
        secret: secret,
        projectId: _projectId,
        directoryId: directory,
        granted: granted,
      );
    } finally {
      _reloadSecrets();
    }
  }

  Future<void> _newSecretHere() async {
    final directory = _directoryId;
    if (directory == null || !mounted) return;
    final saved = await showNewSecretSheet(
      context,
      bridge: widget.bridge,
      machineId: widget.machineId,
      existing: _secrets.value ?? const [],
      place: SecretPlace.project(directory),
      projects: _asPlace,
    );
    if (saved != null) _reloadSecrets();
  }

  /// "2 hooks" on the row's end; nothing while unread or none.
  Widget? _countValue(int? count, String one, {bool more = false}) {
    if (count == null || count == 0) return null;
    return Text(
      '$count${more ? '+' : ''} $one${count == 1 && !more ? '' : 's'}',
      style: TextStyle(color: KantoColors.of(context).textMuted, fontSize: 15),
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final chats = _chats.value;
    final secrets = _secrets.value;
    final directory = _directoryId;
    final allBots = _bots.value;
    bool hasRow(api.BotInfo bot) =>
        bot.projects.rows.any((grant) => grant.projectId == directory);
    final bots = allBots == null
        ? null
        : [
            ...allBots.where(hasRow),
            ...allBots.where(
              (bot) =>
                  !hasRow(bot) &&
                  bot.projects.anyProject,
            ),
          ];
    final busy = _busy;
    final counts = _counts.value;
    final madeBy = widget.project.madeBy;
    final maker = madeBy == null
        ? null
        : allBots?.where((bot) => bot.id == madeBy).firstOrNull;
    final now = nowSeconds();
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: _savedName,
      children: [
        _Hero(
          name: _name,
          focus: _nameFocus,
          maker: maker,
          onChanged: _nameEdited,
          onRemove: _directoryId == null || busy || _removing
              ? null
              : _remove,
        ),
        const SizedBox(height: 22),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Folder',
          child: _PathField(
            controller: _path,
            focus: _pathFocus,
            enabled: _directoryId != null,
            onChanged: _pathEdited,
          ),
        ),
        if (chats != null)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Chats',
            count: chats.isEmpty ? null : chats.length,
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                if (chats.isEmpty) const PhoneEmptyLine('No chats yet'),
                for (final chat in _allChats
                    ? chats
                    : chats.take(_shownChats))
                  PhoneSettingsTile(
                    key: ValueKey('project-chat-${chat.id}'),
                    referenceStyle: true,
                    title: chat.title,
                    subtitle: chat.runningRunId != null
                        ? 'Running'
                        : relativeTime(chat.updatedAt, now, ago: true),
                    iconWidget: const MockIcon('chat', size: 16),
                    trailing: chat.runningRunId != null
                        ? Semantics(
                            label: 'Running',
                            child: const RunningSpinner(),
                          )
                        : null,
                    onTap: () {
                      _saveName();
                      widget.onOpenChat(chat);
                    },
                  ),
                if (chats.length > _shownChats)
                  _MoreRow(
                    count: chats.length,
                    open: _allChats,
                    onTap: () => setState(() => _allChats = !_allChats),
                  ),
              ],
            ),
          ),
        if (bots != null) ...[
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Bots',
            bottomSpacing: 0,
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                for (final bot in bots) _botRow(bot),
                if (bots.isEmpty) const PhoneEmptyLine('No bots yet'),
                PhoneAddRow(
                  label: 'Add bot',
                  onTap: () => _addBot([
                    for (final bot in allBots!)
                      if (!bots.contains(bot)) bot,
                  ]),
                ),
              ],
            ),
          ),
          const GrantNote(),
          const SizedBox(height: 26),
        ],
        if (secrets != null)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Secrets',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                if (secrets.isEmpty) const PhoneEmptyLine('No secrets yet'),
                for (final secret in secrets)
                  if (secretPlace(secret).isYours)
                    GrantRow(
                      key: ValueKey('project-secret-${secret.id}'),
                      title: secret.name,
                      mono: true,
                      lead: MockIcon(secretIcon(secret), size: 16),
                      sub: '${secretLine(secret)} · Yours',
                      removeLabel: 'Remove from $_savedName',
                      onRemove: () => _give(secret, false),
                    )
                  else
                  PhoneSettingsTile(
                    key: ValueKey('project-secret-${secret.id}'),
                    referenceStyle: true,
                    title: secret.name,
                    monoTitle: true,
                    subtitle: [
                      secretLine(secret),
                      if (secret.state == 'Expired' ||
                          secret.state == 'Revoked')
                        secret.state,
                      'Only this project',
                    ].join(' · '),
                    iconWidget: MockIcon(secretIcon(secret), size: 16),
                    onTap: () => _openSecret(secret),
                  ),
                PhoneAddRow(
                  label: 'Add secret',
                  onTap: () => _addSecret(secrets),
                ),
              ],
            ),
          ),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Also for this project',
          bottomSpacing: busy ? 10 : 26,
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'Hooks',
                trailing: _countValue(counts?.hooks, 'hook'),
                iconWidget: const MockIcon('bolt', size: 16),
                onTap: () => _push(
                  (_) => HooksPage(
                    bridge: widget.bridge,
                    machineId: widget.machineId,
                  ),
                ),
              ),
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'Skills',
                trailing: _countValue(
                  counts?.skills,
                  'skill',
                  more: counts?.skillsTruncated ?? false,
                ),
                iconWidget: const MockIcon('book', size: 16),
                onTap: () => _push(
                  (_) => SkillsPage(
                    bridge: widget.bridge,
                    machineId: widget.machineId,
                    project: _directoryId == null
                        ? null
                        : api.ProjectChoice(
                            value: _directoryId!,
                            label: _savedName,
                            projectId: _projectId,
                            directoryId: _directoryId,
                            path: _savedPath,
                          ),
                  ),
                ),
              ),
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'Schedules',
                iconWidget: const MockIcon('calendar', size: 16),
                onTap: () {
                  _saveName();
                  widget.onOpenSchedules();
                },
              ),
            ],
          ),
        ),
        if (busy)
          Padding(
            padding: const EdgeInsets.fromLTRB(2, 0, 2, 26),
            child: Text(
              "This chat is busy, so the project can't be removed right now.",
              style: TextStyle(color: colors.textMuted, fontSize: 13),
            ),
          ),
      ],
    );
  }
}

/// The page's head: the folder tile, the name (edited in place), "Project",
/// and the ••• menu with Remove project.
class _Hero extends StatelessWidget {
  const _Hero({
    required this.name,
    required this.focus,
    required this.maker,
    required this.onChanged,
    required this.onRemove,
  });

  final TextEditingController name;
  final FocusNode focus;

  /// The bot that made it: its face badges the folder and the line under the
  /// name says so.
  final api.BotInfo? maker;
  final ValueChanged<String> onChanged;
  final VoidCallback? onRemove;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 56),
      child: Row(
        children: [
          Container(
            width: 40,
            height: 40,
            decoration: BoxDecoration(
              color: colors.raised,
              borderRadius: BorderRadius.circular(10),
            ),
            child: Center(
              child: Stack(
                clipBehavior: Clip.none,
                children: [
                  MockIcon('folder', size: 20, color: colors.textSecondary),
                  if (maker case final bot?)
                    Positioned(
                      right: -7,
                      bottom: -6,
                      child: Container(
                        decoration: BoxDecoration(
                          color: colors.raised,
                          shape: BoxShape.circle,
                          boxShadow: [
                            BoxShadow(color: colors.raised, spreadRadius: 2),
                          ],
                        ),
                        child: BotAvatar(
                          seed: faceSeed(bot),
                          picture: bot.icon,
                          size: 17,
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                TextField(
                  controller: name,
                  focusNode: focus,
                  onChanged: onChanged,
                  onSubmitted: (_) => focus.unfocus(),
                  textInputAction: TextInputAction.done,
                  style: TextStyle(
                    color: colors.textPrimary,
                    fontSize: 20,
                    height: 1.4,
                    fontWeight: FontWeight.w600,
                    letterSpacing: -.3,
                  ),
                  decoration: InputDecoration(
                    isDense: true,
                    hintText: 'Project name',
                    hintStyle: TextStyle(color: colors.textMuted),
                    filled: false,
                    border: InputBorder.none,
                    enabledBorder: InputBorder.none,
                    focusedBorder: InputBorder.none,
                    contentPadding: EdgeInsets.zero,
                  ),
                ),
                Text(
                  maker == null ? 'Project' : 'Made by ${maker!.name}',
                  style: TextStyle(
                    color: colors.textMuted,
                    fontSize: 13,
                    height: 20 / 13,
                  ),
                ),
              ],
            ),
          ),
          if (onRemove != null) ...[
            const SizedBox(width: 8),
            PopupMenuButton<void>(
              tooltip: 'More',
              icon: MockIcon('more', size: 18, color: colors.textSecondary),
              itemBuilder: (_) => [
                PopupMenuItem<void>(
                  onTap: onRemove,
                  child: Row(
                    children: [
                      MockIcon('trash', size: 16, color: colors.danger),
                      const SizedBox(width: 10),
                      Text(
                        'Remove project',
                        style: TextStyle(color: colors.danger, fontSize: 15),
                      ),
                    ],
                  ),
                ),
              ],
            ),
          ],
        ],
      ),
    );
  }
}

/// The Path field: label above, the folder in the mono face. After moving
/// the folder on the machine, type where it is now; it saves after a pause or
/// on leaving the field.
class _PathField extends StatelessWidget {
  const _PathField({
    required this.controller,
    required this.focus,
    required this.enabled,
    required this.onChanged,
  });

  final TextEditingController controller;
  final FocusNode focus;
  final bool enabled;
  final ValueChanged<String> onChanged;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    OutlineInputBorder border(Color color) => OutlineInputBorder(
      borderRadius: BorderRadius.circular(12),
      borderSide: BorderSide(color: color),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(2, 0, 2, 6),
          child: Text(
            'Path',
            style: TextStyle(color: colors.textMuted, fontSize: 13),
          ),
        ),
        TextField(
          controller: controller,
          focusNode: focus,
          enabled: enabled,
          onChanged: onChanged,
          onSubmitted: (_) => focus.unfocus(),
          textInputAction: TextInputAction.done,
          autocorrect: false,
          enableSuggestions: false,
          maxLines: 1,
          style: TextStyle(
            color: colors.textPrimary,
            fontFamily: 'Phone Mono',
            fontSize: 15,
          ),
          decoration: InputDecoration(
            isDense: true,
            filled: false,
            contentPadding: const EdgeInsets.symmetric(
              horizontal: 12,
              vertical: 13,
            ),
            border: border(colors.border),
            enabledBorder: border(colors.border),
            disabledBorder: border(colors.border),
            focusedBorder: border(colors.textSecondary),
          ),
        ),
      ],
    );
  }
}

/// "Show all N" as the card's last row; open, it reads "Show less".
class _MoreRow extends StatelessWidget {
  const _MoreRow({
    required this.count,
    required this.open,
    required this.onTap,
  });

  final int count;
  final bool open;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return InkWell(
      onTap: onTap,
      child: ConstrainedBox(
        constraints: const BoxConstraints(minHeight: 48),
        child: Padding(
          padding: const EdgeInsets.only(left: 52, right: 14),
          child: Row(
            children: [
              Text(
                open ? 'Show less' : 'Show all $count',
                style: TextStyle(color: colors.textMuted, fontSize: 15),
              ),
              const SizedBox(width: 4),
              AnimatedRotation(
                turns: open ? .5 : 0,
                duration: phoneMotionDuration(context, 160),
                curve: Curves.ease,
                child: MockIcon('chevron', size: 13, color: colors.textMuted),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
