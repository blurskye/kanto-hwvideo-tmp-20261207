import 'dart:async';

import 'package:flutter/foundation.dart' show setEquals;
import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../color_tokens.dart';
import '../phone_focus.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'chat_options.dart';
import 'relative_time.dart';
import 'sidebar_icons.dart';
import 'sidebar_parts.dart';

/// The phone's navigation drawer, after the design mock's phone sidebar: Search
/// on top; New chat and Scheduled; the Bots | Projects | Chats switcher; one
/// footer row with the machine, Dashboard and Settings. Search, All chats and
/// a project's or bot's page open over the lists, which stay mounted
/// underneath. Hold a row for its sheet.
class Sidebar extends StatefulWidget {
  const Sidebar({
    super.key,
    required this.groups,
    required this.bots,
    required this.latest,
    required this.attention,
    required this.running,
    required this.machineLabel,
    required this.onOpenChat,
    required this.onNewChat,
    required this.onNewProjectChat,
    required this.onScheduled,
    required this.onDashboard,
    required this.onUsage,
    required this.onSettings,
    required this.onMachine,
    required this.onNewBotChat,
    required this.onNewBot,
    required this.onBotChoice,
    required this.onChatChoice,
    required this.onCreateProject,
    this.onEditProject,
    this.onMoreChats,
    this.currentChatId,
    this.currentBotId,
    this.onPageChanged,
  });

  final List<api.ProjectGroup> groups;
  final VoidCallback? onMoreChats;
  final List<api.BotInfo> bots;

  /// The last words in each bot's own chat and each group chat.
  final List<api.LatestWords> latest;

  /// What needs the person; null until it loads.
  final api.AttentionFeed? attention;

  /// Chats with a run going.
  final Set<int> running;
  final String? machineLabel;

  final int? currentChatId;
  final String? currentBotId;
  final ValueChanged<api.ChatSummary> onOpenChat;
  final VoidCallback? onNewChat;
  final ValueChanged<int>? onNewProjectChat;
  final VoidCallback onScheduled;
  final VoidCallback onDashboard;
  final VoidCallback onUsage;
  final VoidCallback onSettings;
  final VoidCallback onMachine;
  final ValueChanged<api.BotInfo> onNewBotChat;
  final VoidCallback onNewBot;
  final void Function(api.BotInfo bot, BotChoice choice) onBotChoice;
  final void Function(
    api.ChatSummary chat,
    int? projectId,
    ChatChoice choice,
  ) onChatChoice;
  final VoidCallback onCreateProject;

  /// Opens a project's settings, from its page's Edit project.
  final ValueChanged<int>? onEditProject;
  final ValueChanged<bool>? onPageChanged;

  @override
  SidebarState createState() => SidebarState();
}

enum _View { bots, projects, chats }

enum _PageKind { search, chats, project, bot }

/// A page over the lists. [query] and [limit] are kept while a page on top of
/// it is open, so Back returns to them.
class _Page {
  _Page(this.kind, [this.projectId, this.botId]);
  final _PageKind kind;
  final int? projectId;
  final String? botId;
  String query = '';
  int limit = _pageSize;
}

const _pageSize = 10;

/// Search shows this many recent chats until two characters are typed.
const _recent = 8;

/// An open project shows this many of its chats, then Show all.
const _preview = 3;
const _labels = ['Bots', 'Projects', 'Chats'];

class SidebarState extends State<Sidebar> {
  _View _view = _View.projects;
  final List<_Page> _pages = [];
  final _query = TextEditingController();
  final _field = FocusNode();
  final _clock = Stopwatch()..start();
  final _shown = <(int, bool), api.PhoneRowStatus>{};
  final _pending = <(int, bool), (api.PhoneRowStatus, int)>{};
  Timer? _settle;
  late Widget _retainedLists;
  late List<api.ProjectGroup> _projects;
  late List<api.ChatSummary> _chats;
  late List<api.ChatSummary> _groupChats;

  /// Your chats with no project and no bot: the Chats tab and All chats.
  late List<api.ChatSummary> _loose;

  /// Projects opened or closed by hand; the rest follow the default (the
  /// first two, and the one you are in).
  final _opened = <int, bool>{};
  final _chatProject = <int, int?>{};
  final _chatById = <int, api.ChatSummary>{};
  final _projectChats = <int, List<api.ChatSummary>>{};
  final _botChats = <String, List<api.ChatSummary>>{};
  late Map<int, String> _words;
  late Map<String, int> _threads;

  @override
  void initState() {
    super.initState();
    _indexChats();
    _indexPreviews();
    _syncStatuses();
    _query.addListener(() {
      final page = _page;
      if (page == null || page.query == _query.text) return;
      setState(() {
        page.query = _query.text;
        page.limit = _pageSize;
      });
    });
  }

  @override
  void didUpdateWidget(Sidebar oldWidget) {
    super.didUpdateWidget(oldWidget);
    final page = _page;
    if (page != null && page.botId != null && _botFor(page) == null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _page == page && _botFor(page) == null) back();
      });
    }
    final chatsChanged = !identical(widget.groups, oldWidget.groups);
    if (chatsChanged) _indexChats();
    if (!identical(widget.latest, oldWidget.latest)) _indexPreviews();
    if (chatsChanged || !setEquals(widget.running, oldWidget.running)) {
      _syncStatuses();
    }
  }

  void _syncStatuses({int? deadline}) {
    _settle?.cancel();
    final now = deadline ?? _clock.elapsedMilliseconds;
    int? next;
    final keys = <(int, bool)>{};
    for (final group in widget.groups) {
      for (final chat in group.chats) {
        for (final bot in [false, true]) {
          final key = (chat.id, bot);
          keys.add(key);
          var raw =
              (bot ? chat.botStatus : chat.status) ?? api.PhoneRowStatus.idle;
          if (widget.running.contains(chat.id) && _rank(raw) == 2) {
            raw = api.PhoneRowStatus.working;
          }
          if (_shown[key] == api.PhoneRowStatus.working &&
              (raw == api.PhoneRowStatus.idle ||
               raw == api.PhoneRowStatus.done ||
               raw == api.PhoneRowStatus.failed)) {
            final pending = _pending[key];
            final due = pending != null && pending.$1 == raw ? pending.$2 : now + 5000;
            if (due > now) {
              _pending[key] = (raw, due);
              if (next == null || due < next) next = due;
              continue;
            }
          }
          _pending.remove(key);
          _shown[key] = raw;
        }
      }
    }
    _shown.removeWhere((key, _) => !keys.contains(key));
    _pending.removeWhere((key, _) => !keys.contains(key));
    if (next case final int due) {
      _settle = Timer(Duration(milliseconds: due - now), () {
        if (mounted) setState(() => _syncStatuses(deadline: due));
      });
    }
  }

  api.PhoneRowStatus _status(int? chatId, {bool bot = false}) =>
      _shown[(chatId, bot)] ??
      (widget.running.contains(chatId) ? api.PhoneRowStatus.working : api.PhoneRowStatus.idle);

  int _rank(api.PhoneRowStatus status) => switch (status) {
    api.PhoneRowStatus.ask => 0,
    api.PhoneRowStatus.question => 1,
    _ => 2,
  };

  @override
  void dispose() {
    _settle?.cancel();
    _query.dispose();
    _field.dispose();
    super.dispose();
  }

  _Page? get _page => _pages.isEmpty ? null : _pages.last;

  void _indexChats() {
    _projects = [
      for (final group in widget.groups)
        if (group.projectId != null) group,
    ];
    _chats = [for (final group in widget.groups) ...group.chats]
      ..sort(_newestFirst);
    _chatProject.clear();
    _chatById.clear();
    _projectChats.clear();
    _botChats.clear();
    _groupChats = [];
    _loose = [];
    for (final group in widget.groups) {
      for (final chat in group.chats) {
        _chatProject[chat.id] = group.projectId;
      }
    }
    for (final chat in _chats) {
      _chatById[chat.id] = chat;
      // A bot's own chat (1:1 or group) is a Bots row, never a project or
      // Chats row.
      if (chat.botIds.isEmpty) {
        if (_chatProject[chat.id] case final projectId?) {
          (_projectChats[projectId] ??= []).add(chat);
        } else {
          _loose.add(chat);
        }
      }
      if (chat.botIds.length == 1) {
        (_botChats[chat.botIds.single] ??= []).add(chat);
      } else if (chat.botIds.length > 1) {
        _groupChats.add(chat);
      }
    }
  }

  void _indexPreviews() {
    _words = {for (final row in widget.latest) row.chatId: row.preview};
    _threads = {
      for (final row in widget.latest)
        if (row.botId != null) row.botId!: row.chatId,
    };
  }

  static int _newestFirst(api.ChatSummary a, api.ChatSummary b) {
    final at = (b.updatedAt ?? 0).compareTo(a.updatedAt ?? 0);
    return at != 0 ? at : b.id.compareTo(a.id);
  }

  void _open(_PageKind kind, [int? projectId, String? botId]) {
    final page = _page;
    if (page != null) page.query = _query.text;
    setState(() => _pages.add(_Page(kind, projectId, botId)));
    if (page == null) widget.onPageChanged?.call(true);
    _query.text = '';
    if (kind == _PageKind.search) {
      _field.requestFocus();
    } else {
      _field.unfocus();
    }
  }

  bool back() {
    if (_pages.isEmpty) return false;
    setState(() => _pages.removeLast());
    if (_pages.isEmpty) widget.onPageChanged?.call(false);
    _query.text = _page?.query ?? '';
    _field.unfocus();
    return true;
  }

  /// Leaves every page: a chat was chosen.
  void _done() {
    if (_pages.isEmpty) return;
    setState(_pages.clear);
    widget.onPageChanged?.call(false);
    _query.text = '';
    _field.unfocus();
  }

  void _openChat(api.ChatSummary chat) {
    _done();
    widget.onOpenChat(chat);
  }

  Future<void> _holdChat(api.ChatSummary chat) async {
    final projectId = _chatProject[chat.id];
    final onChoice = widget.onChatChoice;
    final choice = await showChatSheet(
      context,
      chat: chat,
      projects: _projects,
      projectId: projectId,
    );
    if (mounted && choice != null) onChoice(chat, projectId, choice);
  }

  Future<void> _holdBot(api.BotInfo bot) async {
    final choice = await showBotSheet(context, bot);
    if (choice != null) widget.onBotChoice(bot, choice);
  }

  @override
  Widget build(BuildContext context) {
    final page = _page;
    final searching = page != null;
    if (!searching) _retainedLists = _lists();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (page != null && page.kind != _PageKind.search) _heading(page),
        PhoneFocusRegion(child: _searchHeader(page)),
        if (!searching) PhoneFocusRegion(child: _nav()),
        Expanded(
          child: PhoneFocusRegion(
            child: Stack(
              children: [
                Positioned.fill(
                  child: Offstage(
                    offstage: searching,
                    child: TickerMode(
                      enabled: !searching,
                      child: ExcludeFocus(
                        excluding: searching,
                        child: _retainedLists,
                      ),
                    ),
                  ),
                ),
                if (page != null) Positioned.fill(child: _pageBody(page)),
              ],
            ),
          ),
        ),
        if (!searching)
          PhoneFocusRegion(
            child: DrawerFooter(
              machine: widget.machineLabel ?? 'No machine',
              needs: widget.attention?.count ?? 0,
              onMachine: widget.onMachine,
              onDashboard: widget.onDashboard,
              onUsage: widget.onUsage,
              onSettings: widget.onSettings,
            ),
          ),
      ],
    );
  }

  Widget _heading(_Page page) {
    final colors = KantoColors.of(context);
    final title = switch (page.kind) {
      _PageKind.project => _projectTitle(page.projectId),
      _PageKind.bot => _botFor(page)?.name ?? '',
      _ => 'All chats',
    };
    return SizedBox(
      height: 56,
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 12),
        child: Row(
          children: [
            _IconButton(
              glyph: SidebarGlyph.back,
              label: 'Back to navigation',
              onTap: back,
            ),
            const SizedBox(width: 7.2),
            Expanded(
              child: Text(
                title,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: drawerStyle(
                  colors.textPrimary,
                  size: 20,
                  weight: FontWeight.w600,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  api.BotInfo? _botFor(_Page page) =>
      widget.bots.where((bot) => bot.id == page.botId).firstOrNull;

  String _projectTitle(int? projectId) {
    for (final group in _projects) {
      if (group.projectId == projectId) return group.title;
    }
    return 'Project';
  }

  Widget _searchHeader(_Page? page) {
    final colors = KantoColors.of(context);
    final searching = page != null;
    final list = searching && page.kind != _PageKind.search;
    final hint = switch (page?.kind) {
      _PageKind.project => 'Search project chats...',
      _PageKind.bot => 'Search bot chats...',
      _PageKind.chats => 'Search chats...',
      _ => 'Search all chats...',
    };
    return Padding(
      padding: const EdgeInsets.symmetric(
        vertical: 7.2,
        horizontal: drawerGutter,
      ),
      child: AnimatedContainer(
        duration: const Duration(milliseconds: 200),
        height: 48,
        padding: const EdgeInsets.all(1.8),
        decoration: BoxDecoration(
          color: searching ? colors.raised : colors.panel,
          borderRadius: BorderRadius.circular(24),
        ),
        child: Row(
          children: [
            if (!list)
              _IconButton(
                glyph: searching ? SidebarGlyph.back : SidebarGlyph.search,
                label: searching ? 'Close search' : 'Open search',
                onTap: searching ? back : () => _open(_PageKind.search),
              ),
            Expanded(
              child: searching
                  ? Padding(
                      padding: EdgeInsets.symmetric(
                        horizontal: list ? 14.4 : 7.2,
                      ),
                      child: TextField(
                        controller: _query,
                        focusNode: _field,
                        autocorrect: false,
                        enableSuggestions: false,
                        textInputAction: TextInputAction.search,
                        cursorColor: colors.textPrimary,
                        style: drawerStyle(colors.textPrimary),
                        // The pill is the field; the theme's outline
                        // borders would draw a second box inside it.
                        decoration: InputDecoration.collapsed(
                          hintText: hint,
                          hintStyle: drawerStyle(colors.textMuted),
                        ).copyWith(
                          enabledBorder: InputBorder.none,
                          focusedBorder: InputBorder.none,
                        ),
                      ),
                    )
                  : DrawerTap(
                      onTap: () => _open(_PageKind.search),
                      radius: 24,
                      pressed: Colors.transparent,
                      label: 'Search',
                      child: SizedBox.expand(
                        child: Align(
                          alignment: Alignment.centerLeft,
                          child: Padding(
                            padding: const EdgeInsets.only(left: 3.6),
                            child: Text(
                              'Search',
                              style: drawerStyle(colors.textSecondary),
                            ),
                          ),
                        ),
                      ),
                    ),
            ),
            if (searching && _query.text.isNotEmpty)
              _IconButton(
                glyph: SidebarGlyph.x,
                label: 'Clear search',
                onTap: () {
                  _query.clear();
                  _field.requestFocus();
                },
              ),
          ],
        ),
      ),
    );
  }

  Widget _nav() => Padding(
    padding: const EdgeInsets.fromLTRB(drawerGutter, 1.8, drawerGutter, 9),
    child: Column(
      children: [
        DrawerNavRow(
          glyph: SidebarGlyph.edit,
          label: 'New chat',
          strong: true,
          onTap: widget.onNewChat,
        ),
        const SizedBox(height: .9),
        DrawerNavRow(
          glyph: SidebarGlyph.calendar,
          label: 'Scheduled',
          onTap: widget.onScheduled,
        ),
      ],
    ),
  );

  Widget _lists() => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      DrawerSegments(
        labels: _labels,
        index: _view.index,
        onSelect: (index) => setState(() => _view = _View.values[index]),
      ),
      Expanded(
        child: DrawerTrack(
          index: _view.index,
          children: [_botsPane(), _projectsPane(), _chatsPane()],
        ),
      ),
    ],
  );

  Widget _pane(String key, List<Widget> children) => ListView(
    key: PageStorageKey(key),
    padding: const EdgeInsets.fromLTRB(drawerGutter, 0, drawerGutter, 10.8),
    children: children,
  );

  Widget _empty(String text) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 9, horizontal: drawerPad),
    child: Text(text, style: drawerStyle(KantoColors.of(context).textMuted)),
  );

  Widget _chatRow(
    api.ChatSummary chat, {
    bool nested = false,
    bool last = false,
    bool botPage = false,
  }) => DrawerChatRow(
    key: ValueKey('chat-${chat.id}'),
    title: chat.title,
    nested: nested,
    last: last,
    selected: chat.id == widget.currentChatId,
    status: botPage && _botAsks(chat.id)
        ? api.PhoneRowStatus.ask
        : _status(chat.id),
    time: relativeTime(chat.updatedAt, nowSeconds()),
    onTap: () => _openChat(chat),
    onLongPress: () => unawaited(_holdChat(chat)),
  );

  /// A bot in this chat asks for your OK and you haven't seen it.
  bool _botAsks(int chatId) =>
      widget.attention?.rows.any(
        (row) =>
            row.chatId == chatId &&
            !row.seen &&
            row.kind is api.AttentionKind_BotAsk,
      ) ??
      false;

  bool _needsYou(int? chatId) => _rank(_status(chatId)) < 2;

  /// Chats that need you lead; the rest keep their order.
  List<api.ChatSummary> _needsFirst(List<api.ChatSummary> chats) => [
    for (final chat in chats)
      if (_needsYou(chat.id)) chat,
    for (final chat in chats)
      if (!_needsYou(chat.id)) chat,
  ];

  /// A row's second line: working, else the last thing said, else nothing yet.
  static String _detail(bool hasChats, String? preview, bool working) {
    if (working) return 'Working…';
    return hasChats ? preview ?? '' : 'No chats yet';
  }

  Widget _botsPane() {
    final now = nowSeconds();
    final seeds = {for (final bot in widget.bots) bot.id: faceSeed(bot)};
    final ranked = [<Object>[], <Object>[], <Object>[]];
    for (final bot in widget.bots) {
      ranked[_rank(_status(_threads[bot.id], bot: true))].add(bot);
    }
    for (final chat in _groupChats) {
      ranked[_rank(_status(chat.id, bot: true))].add(chat);
    }
    final rows = [for (final bucket in ranked) ...bucket];
    final newBotIndex = rows.length + (widget.bots.isEmpty ? 1 : 0);
    return ListView.builder(
      key: const PageStorageKey('bots'),
      padding: const EdgeInsets.fromLTRB(drawerGutter, 0, drawerGutter, 10.8),
      itemCount: newBotIndex + 1,
      itemBuilder: (context, index) {
        if (index < rows.length) {
          final row = rows[index];
          if (row is api.BotInfo) return _botRow(row, now);
          final chat = row as api.ChatSummary;
          final status = _status(chat.id, bot: true);
          return DrawerBotRow(
            key: ValueKey('group-${chat.id}'),
            face: BotCluster(
              seeds: [for (final id in chat.botIds) seeds[id] ?? id],
              size: 40,
            ),
            name: chat.title,
            time: relativeTime(chat.updatedAt, now),
            status: status,
            detail: _detail(
              true,
              _words[chat.id],
              status == api.PhoneRowStatus.working,
            ),
            selected: chat.id == widget.currentChatId,
            unread: _unread(chat),
            onTap: () => _openChat(chat),
            onLongPress: () => unawaited(_holdChat(chat)),
          );
        }
        if (index == rows.length && widget.bots.isEmpty) {
          return _empty('No bots yet.');
        }
        return Padding(
          padding: const EdgeInsets.only(top: 3.6),
          child: DrawerNavRow(
            glyph: SidebarGlyph.plus,
            label: 'New bot',
            semanticLabel: 'Create bot',
            quiet: true,
            onTap: widget.onNewBot,
          ),
        );
      },
    );
  }

  /// Replies you haven't read; none for the open chat.
  int _unread(api.ChatSummary? chat) =>
      chat == null || chat.id == widget.currentChatId ? 0 : chat.unread;

  Widget _botRow(api.BotInfo bot, int now) {
    final threadId = _threads[bot.id];
    final status = _status(threadId, bot: true);
    final working = status == api.PhoneRowStatus.working;
    return DrawerBotRow(
      key: ValueKey('bot-${bot.id}'),
      face: BotAvatar(
        seed: faceSeed(bot),
        picture: bot.icon,
        size: 40,
        working: working,
      ),
      status: status,
      name: bot.name,
      time: relativeTime(_chatById[threadId]?.updatedAt, now),
      detail: _detail(
        threadId != null || _botChats.containsKey(bot.id),
        _words[threadId],
        working,
      ),
      selected:
          widget.currentBotId == bot.id ||
          (threadId != null && threadId == widget.currentChatId),
      unread: _unread(_chatById[threadId]),
      onTap: () => _open(_PageKind.bot, null, bot.id),
      onLongPress: () => unawaited(_holdBot(bot)),
    );
  }

  Widget _projectsPane() {
    // Projects with a chat that needs you lead.
    final projects = [
      for (final project in _projects)
        if (_hasNeeds(project)) project,
      for (final project in _projects)
        if (!_hasNeeds(project)) project,
    ];
    return _pane('projects', [
      for (final (index, project) in projects.indexed) _branch(project, index),
      DrawerNavRow(
        glyph: SidebarGlyph.plus,
        label: 'New project',
        semanticLabel: 'Create project',
        quiet: true,
        onTap: widget.onCreateProject,
      ),
    ]);
  }

  bool _hasNeeds(api.ProjectGroup project) =>
      (_projectChats[project.projectId] ?? const <api.ChatSummary>[]).any(
        (chat) => _needsYou(chat.id),
      );

  bool _isOpen(api.ProjectGroup project, int index) =>
      _opened[project.projectId] ??
      (index < 2 ||
          (widget.currentChatId != null &&
              _chatProject[widget.currentChatId] == project.projectId));

  /// A project: its name (with its chat count while closed), New chat in it,
  /// and while open its newest chats, then Show all.
  Widget _branch(api.ProjectGroup project, int index) {
    final colors = KantoColors.of(context);
    final id = project.projectId!;
    final open = _isOpen(project, index);
    final chats = _needsFirst(_projectChats[id] ?? const []);
    final shown = chats.take(_preview).toList();
    // The chat you are in stays in view.
    final current = chats
        .skip(_preview)
        .where((chat) => chat.id == widget.currentChatId)
        .firstOrNull;
    if (current != null) shown.add(current);
    final create = widget.onNewProjectChat;
    return Padding(
      key: ValueKey('project-$id'),
      padding: const EdgeInsets.only(bottom: 1.8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Stack(
            children: [
              DrawerTap(
                onTap: () => setState(() => _opened[id] = !open),
                label: project.title,
                semanticValue: open
                    ? 'Open'
                    : chats.isEmpty
                    ? 'Closed'
                    : 'Closed, ${chats.length} chats',
                child: SizedBox(
                  height: drawerRow,
                  child: Padding(
                    padding: const EdgeInsets.only(
                      left: 7.2,
                      right: drawerRow,
                    ),
                    child: Row(
                      children: [
                        SidebarIcon(
                          SidebarGlyph.folder,
                          size: 18,
                          color: colors.textSecondary,
                        ),
                        const SizedBox(width: drawerPad),
                        Expanded(
                          child: Text(
                            project.title,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: drawerStyle(
                              colors.textPrimary,
                              weight: FontWeight.w600,
                            ),
                          ),
                        ),
                        if (!open && chats.isNotEmpty) ...[
                          const SizedBox(width: 8),
                          Text(
                            '${chats.length}',
                            style: drawerStyle(colors.textMuted, size: 13)
                                .copyWith(
                                  fontFeatures: const [
                                    FontFeature.tabularFigures(),
                                  ],
                                ),
                          ),
                        ],
                        const SizedBox(width: 8),
                        SidebarIcon(
                          open ? SidebarGlyph.chevron : SidebarGlyph.right,
                          size: 16,
                          color: colors.textMuted,
                        ),
                      ],
                    ),
                  ),
                ),
              ),
              Positioned(
                top: 0,
                right: 0,
                child: _IconButton(
                  glyph: SidebarGlyph.plus,
                  label: 'New chat in ${project.title}',
                  onTap: create == null
                      ? null
                      : () {
                          _done();
                          create(id);
                        },
                ),
              ),
            ],
          ),
          if (open && shown.isNotEmpty) ...[
            for (final chat in shown)
              _chatRow(chat, nested: true, last: chat == shown.last),
            if (chats.length > _preview)
              DrawerEndRow(
                label: 'Show all ${chats.length}',
                nested: true,
                onTap: () => _open(_PageKind.project, id),
              ),
          ],
        ],
      ),
    );
  }

  Widget _chatsPane() {
    final chats = _needsFirst(_loose);
    final end = DrawerEndRow(
      label: 'Show all',
      onTap: () => _open(_PageKind.chats),
    );
    if (chats.isEmpty) return _pane('chats', [_empty('No chats yet.'), end]);
    return ListView.builder(
      key: const PageStorageKey('chats'),
      padding: const EdgeInsets.fromLTRB(drawerGutter, 0, drawerGutter, 10.8),
      itemCount: chats.length + 1,
      itemBuilder: (context, index) =>
          index < chats.length ? _chatRow(chats[index]) : end,
    );
  }

  Widget _pageBody(_Page page) {
    final colors = KantoColors.of(context);
    final needle = page.query.trim().toLowerCase();
    final search = page.kind == _PageKind.search;
    // Search opens on your recent chats until two characters are typed.
    final recent = search && needle.runes.length < 2;
    final List<api.ChatSummary> source = switch (page.kind) {
      _PageKind.chats => _loose,
      _PageKind.project => _projectChats[page.projectId] ?? const [],
      _PageKind.search => _chats,
      _PageKind.bot => _botChats[page.botId] ?? const [],
    };
    final chats = recent
        ? source.take(_recent).toList()
        : source
              .where((chat) => chat.title.toLowerCase().contains(needle))
              .toList();
    final projects = !search || recent
        ? const <api.ProjectGroup>[]
        : _projects
              .where((group) => group.title.toLowerCase().contains(needle))
              .toList();
    final total = chats.length + projects.length;
    final shownChats = chats.take(page.limit).toList();
    final shownProjects = projects
        .take(page.limit - shownChats.length)
        .toList();
    final project = page.kind == _PageKind.project
        ? _projectTitle(page.projectId)
        : null;
    // The machine has older chats than the list holds.
    final older = recent ? null : widget.onMoreChats;

    Widget status(String text) => ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 86.4),
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 36, horizontal: 18),
        child: Center(
          child: Text(
            text,
            textAlign: TextAlign.center,
            style: drawerStyle(colors.textMuted, size: 13.5),
          ),
        ),
      ),
    );
    Widget section(String text) => Padding(
      padding: const EdgeInsets.fromLTRB(3.6, 12.6, 3.6, 7.2),
      child: Text(
        text,
        style: drawerStyle(
          colors.textMuted,
          size: 10.8,
          weight: FontWeight.w600,
        ).copyWith(letterSpacing: .02 * 10.8),
      ),
    );

    final bot = _botFor(page);
    final edit = widget.onEditProject;
    final rows = <Widget>[
      if (bot != null)
        Row(
          mainAxisAlignment: MainAxisAlignment.end,
          children: [
            TextButton(
              onPressed: () => widget.onNewBotChat(bot),
              child: Text(
                'New chat',
                semanticsLabel: 'New chat with ${bot.name}',
              ),
            ),
            TextButton(
              onPressed: () => widget.onBotChoice(bot, BotChoice.edit),
              child: Text('Edit bot', semanticsLabel: 'Edit ${bot.name}'),
            ),
          ],
        ),
      if (project != null)
        Align(
          alignment: Alignment.centerRight,
          child: TextButton(
            onPressed: edit == null
                ? null
                : () {
                    _done();
                    edit(page.projectId!);
                  },
            child: Text('Edit project', semanticsLabel: 'Edit $project'),
          ),
        ),
      if (needle.isNotEmpty && !recent)
        section(total == 1 ? '1 match' : '$total matches'),
      if (total == 0) ...[
        if (needle.isEmpty && project != null) ...[
          status('No chats yet'),
          _newChatIn(page.projectId!, project),
        ] else if (needle.isEmpty && page.kind == _PageKind.chats) ...[
          status('No chats yet'),
          _newChatAction('New chat', _newChat),
        ] else if (needle.isEmpty && bot != null) ...[
          status('No chats yet'),
          _newChatAction(
            'New chat with ${bot.name}',
            () => widget.onNewBotChat(bot),
          ),
        ] else
          status('No results'),
      ] else ...[
        if (shownChats.isNotEmpty) ...[
          if (search) section(recent ? 'Recent chats' : 'Chats'),
          for (final chat in shownChats) _chatRow(chat, botPage: bot != null),
        ],
        if (shownProjects.isNotEmpty) ...[
          section('Projects'),
          for (final group in shownProjects) _projectResult(group),
        ],
      ],
      if (!recent && total > page.limit)
        _moreButton(() => setState(() => page.limit += _pageSize))
      else if (older != null)
        _moreButton(older),
    ];
    return ColoredBox(
      color: colors.navigationCanvas,
      child: ListView(
        key: ValueKey('page-${page.kind.name}-${page.projectId ?? page.botId}'),
        padding: const EdgeInsets.fromLTRB(drawerGutter, 0, drawerGutter, 10.8),
        children: rows,
      ),
    );
  }

  /// New chat from the All chats page.
  VoidCallback? get _newChat {
    final create = widget.onNewChat;
    if (create == null) return null;
    return () {
      _done();
      create();
    };
  }

  Widget _moreButton(VoidCallback tap) => DrawerTap(
    onTap: tap,
    radius: 10.8,
    label: 'Load more',
    child: SizedBox(
      height: drawerRow,
      child: Center(
        child: Text(
          'Load more',
          style: drawerStyle(
            KantoColors.of(context).textMuted,
            size: 10.8,
            weight: FontWeight.w600,
          ),
        ),
      ),
    ),
  );

  Widget _newChatIn(int projectId, String name) {
    final create = widget.onNewProjectChat;
    return _newChatAction(
      'New chat in $name',
      create == null
          ? null
          : () {
              _done();
              create(projectId);
            },
    );
  }

  Widget _newChatAction(String label, VoidCallback? onTap) {
    final colors = KantoColors.of(context);
    return DrawerTap(
      onTap: onTap,
      label: label,
      child: Ink(
        decoration: BoxDecoration(
          color: colors.panel,
          border: Border.all(color: colors.border),
          borderRadius: BorderRadius.circular(7.2),
        ),
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 48),
          child: Padding(
            padding: const EdgeInsets.symmetric(
              vertical: 7.2,
              horizontal: 10.8,
            ),
            child: Center(
              child: Text(
                label,
                textAlign: TextAlign.center,
                style: drawerStyle(colors.textPrimary, size: 11.7),
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _projectResult(api.ProjectGroup project) {
    final colors = KantoColors.of(context);
    return DrawerTap(
      key: ValueKey('result-${project.projectId}'),
      onTap: () => _open(_PageKind.project, project.projectId),
      radius: 12.6,
      label: project.title,
      child: ConstrainedBox(
        constraints: const BoxConstraints(minHeight: drawerRow),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 10.8),
          child: Row(
            children: [
              SidebarIcon(
                SidebarGlyph.folder,
                size: 16.2,
                color: colors.textMuted,
              ),
              const SizedBox(width: 9),
              Expanded(
                child: Text(
                  project.title,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: drawerStyle(
                    colors.textSecondary,
                    size: 12.6,
                    weight: FontWeight.w600,
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// A round 44px icon button in the search bar and page heading.
class _IconButton extends StatelessWidget {
  const _IconButton({
    required this.glyph,
    required this.label,
    required this.onTap,
  });

  final SidebarGlyph glyph;
  final String label;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return SizedBox.square(
      dimension: drawerRow,
      child: DrawerTap(
        onTap: onTap,
        radius: 22,
        pressed: colors.selected,
        label: label,
        child: Center(
          // The magnifier turns away while the back arrow turns in.
          child: AnimatedSwitcher(
            duration: phoneReducedMotion(context)
                ? Duration.zero
                : const Duration(milliseconds: 250),
            transitionBuilder: (child, animation) => RotationTransition(
              turns: Tween(begin: -.25, end: 0.0).animate(animation),
              child: ScaleTransition(
                scale: Tween(begin: .7, end: 1.0).animate(animation),
                child: FadeTransition(opacity: animation, child: child),
              ),
            ),
            child: SidebarIcon(
              glyph,
              key: ValueKey(glyph),
              color: colors.textSecondary,
            ),
          ),
        ),
      ),
    );
  }
}
