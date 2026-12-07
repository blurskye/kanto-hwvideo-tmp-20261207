import 'dart:async';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../chat/chat_screen.dart';
import '../chat/pending_sends.dart';
import '../chat/top_bar.dart';
import '../color_tokens.dart';
import '../dashboard/dashboard_screen.dart';
import '../pairing/pairing_screen.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../settings/machine_details.dart';
import '../settings/settings_form_dialog.dart';
import '../settings/notification_delivery.dart';
import '../settings/phone_preferences.dart';
import '../settings/phone_settings_shell.dart' show PhoneSettingsRoute;
import '../settings/projects_page.dart' show ProjectDetailPage;
import '../settings/quota_usage_page.dart' show QuotaUsagePage;
import '../settings/settings_screen.dart';
import '../settings/scheduled_page.dart';
import '../sidebar/drawer_shell.dart';
import '../sidebar/sidebar.dart';
import '../sidebar/bot_page.dart';
import '../sidebar/chat_options.dart';
import '../sidebar/name_dialog.dart';

/// The phone's home: the chat card with the navigation drawer over it. The
/// drawer lists the runtime's chats; opening one, or starting a new chat, moves
/// the card to it. The runtime picker and pairing sit behind the drawer's
/// account circle, and the header's menu always opens the drawer.
class ChatsScreen extends StatefulWidget {
  const ChatsScreen({
    super.key,
    required this.bridge,
    required this.pendingSends,
    this.initialMachines,
  });

  final KantoBridge bridge;
  final PendingSends pendingSends;
  final List<api.MachineSummary>? initialMachines;

  @override
  State<ChatsScreen> createState() => _ChatsScreenState();
}

/// The chat on the card, with the runtime it belongs to.
typedef _Current = ({String machineId, int id, String title});

enum _Read { machines, chats, remembered, bots, previews, attention }

class _ChatsScreenState extends State<ChatsScreen> {
  List<api.MachineSummary> _machines = const [];
  final _activeMachine = ValueNotifier<String?>(null);
  String? get _machineId => _activeMachine.value;
  List<api.ProjectGroup> _groups = const [];
  String? _nextChats;
  int? _chatsRevision;
  Object? _loadingMore;
  Object? _choosingStartChat;
  List<api.BotInfo> _bots = const [];
  List<api.LatestWords> _latest = const [];
  api.AttentionFeed? _attention;

  /// Chat id to the run going in it, from the list and then the machine's pushes.
  final Map<int, String> _running = {};

  /// One live subscription per paired machine.
  final Map<String, StreamSubscription<api.MachineUpdate>> _watches = {};

  final _readTokens = <_Read, Object>{};
  final _readRetries = <_Read, Timer>{};
  Timer? _reload;
  int _machineEpoch = 0;
  final _creatingChats = <String>{};
  bool _openCreatedChat = false;

  /// The chat whose browser opens with it, from a takeover's Open.
  ({String machineId, int chatId})? _openBrowser;
  final _projectDrafts = <String, String>{};
  bool _drawerOpen = false;
  bool _drawerHasPage = false;
  var _sidebarKey = GlobalKey<SidebarState>();
  _Current? _current;
  api.RememberedChatSummary? _remembered;

  /// Never repeat an automatic create whose result may have been lost.
  final _startedFor = <String>{};
  bool _started = false;
  bool _machinesLoaded = false;
  bool _startupRouteOpen = true;
  bool _restoreLastChat = true;

  void _rememberSelection() {
    final chat = _current;
    if (chat != null) {
      PhonePreferencesScope.maybeOf(context)?.rememberChat(
        chat.machineId,
        chat.id,
      );
    }
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) return;
    _started = true;
    _start();
  }

  @override
  void dispose() {
    _reload?.cancel();
    _activeMachine.dispose();
    for (final retry in _readRetries.values) {
      retry.cancel();
    }
    for (final watch in _watches.values) {
      unawaited(watch.cancel());
    }
    super.dispose();
  }

  /// Follows every paired machine's pushes: counts, runs starting and settling,
  /// and the link dropping. Nothing polls.
  void _watchMachines() {
    context.getInheritedWidgetOfExactType<NotificationDeliveryScope>()
        ?.notifier?.updateMachines(_machines);
    final ids = {for (final machine in _machines) machine.id};
    for (final id in [..._watches.keys]) {
      if (!ids.contains(id)) unawaited(_watches.remove(id)!.cancel());
    }
    for (final id in ids) {
      _watches[id] ??= widget.bridge
          .watchMachine(id)
          .listen((update) => _pushed(id, update), onError: (_) {});
    }
  }

  void _pushed(String machineId, api.MachineUpdate update) {
    if (!mounted) return;
    final current = machineId == _machineId;
    switch (update) {
      case api.MachineUpdate_AttentionChanged(:final count):
        if (!current) break;
        // The count shows at once; the rows behind the faces follow.
        setState(() {
          final rows = _attention?.rows ?? const <api.AttentionRow>[];
          _attention = api.AttentionFeed(
            rows: rows,
            count: count,
          );
        });
        _reloadSoon();
      case api.MachineUpdate_RunChanged(
        :final runId,
        :final chatId,
        :final status,
      ):
        if (!current) break;
        final going = const {
          'queued',
          'running',
          'cancelling',
        }.contains(status);
        final changed = going != (_running[chatId] == runId);
        if (changed) {
          setState(() {
            if (going) {
              _running[chatId] = runId;
            } else {
              _running.remove(chatId);
            }
          });
        }
        final readingChats = _invalidateChatRead();
        if (changed || !going || readingChats) _reloadSoon();
      case api.MachineUpdate_RunSettled(:final runId):
        if (!current) break;
        setState(() => _running.removeWhere((_, run) => run == runId));
        _invalidateChatRead();
        _reloadSoon();
      case api.MachineUpdate_DataChanged(
        machineId: final source,
        :final domain,
      ):
        if (current &&
            source == machineId &&
            (domain == api.PhoneChangeDomain.all ||
                domain == api.PhoneChangeDomain.sidebar)) {
          _refreshRemembered(machineId);
          _reloadSoon();
        }
      case api.MachineUpdate_WorkersChanged():
      case api.MachineUpdate_Reconnecting():
        if (current) _reloadSoon();
      case api.MachineUpdate_Ended():
        unawaited(_watches.remove(machineId)?.cancel());
    }
  }

  bool _invalidateChatRead() {
    _readRetries.remove(_Read.chats)?.cancel();
    final continuation = _loadingMore;
    _loadingMore = null;
    return _readTokens.remove(_Read.chats) != null || continuation != null;
  }

  /// A burst of pushes loads the lists once.
  void _reloadSoon() {
    _reload?.cancel();
    _reload = Timer(const Duration(milliseconds: 300), _load);
  }

  void _start({String? select}) {
    final epoch = _machineEpoch;
    void apply(List<api.MachineSummary> machines) {
      if (!mounted) return;
      final firstLoad = !_machinesLoaded;
      setState(() {
        _machines = machines;
        _machinesLoaded = true;
      });
      _watchMachines();
      bool paired(String? id) => machines.any((machine) => machine.id == id);
      if (select != null && epoch == _machineEpoch && paired(select)) {
        _startupRouteOpen = false;
        _selectMachine(select);
      } else if (firstLoad) {
        unawaited(_openStartup());
      } else if (_machineId != null && !paired(_machineId)) {
        _startupRouteOpen = false;
        _selectMachine(null);
      }
    }

    final initialMachines = widget.initialMachines;
    if (select == null && initialMachines != null) {
      scheduleMicrotask(() => apply(initialMachines));
    } else {
      _read(_Read.machines, (_) => widget.bridge.pairedMachines(), apply);
    }
  }

  Future<void> _openStartup() async {
    final preferences = PhonePreferencesScope.read(context);
    if (preferences != null && !preferences.loaded) await preferences.load();
    if (!mounted || !_startupRouteOpen) return;
    final id = _defaultMachine(_machines)?.id;
    final destination =
        preferences?.value?.startupDestination ??
        api.PhoneStartupDestination.lastChat;
    if (id != null && _machineId == null) {
      setState(() => _activeMachine.value = id);
      switch (destination) {
        case api.PhoneStartupDestination.lastChat:
          break;
        case api.PhoneStartupDestination.newChat:
          _restoreLastChat = false;
          if (_startedFor.add(id)) await _newChat(null, startup: true);
        case api.PhoneStartupDestination.dashboard:
          _restoreLastChat = false;
          await _openDashboard();
      }
    }
    if (!mounted) return;
    _startupRouteOpen = false;
    _load();
  }

  void _read<T>(
    _Read kind,
    Future<T> Function(bool Function() current) load,
    void Function(T) apply,
  ) {
    final token = Object();
    final epoch = _machineEpoch;
    _readTokens[kind] = token;
    _readRetries.remove(kind)?.cancel();
    bool current() =>
        mounted &&
        _readTokens[kind] == token &&
        (kind == _Read.machines || epoch == _machineEpoch);
    Future<void> attempt(int delay) async {
      if (!current()) return;
      late final T value;
      try {
        value = await load(current);
      } catch (_) {
        if (current()) {
          _readRetries[kind] = Timer(Duration(milliseconds: delay), () {
            _readRetries.remove(kind);
            unawaited(attempt(delay < 8000 ? delay * 2 : delay));
          });
        }
        return;
      }
      if (current()) {
        _readTokens.remove(kind);
        apply(value);
      }
    }

    unawaited(attempt(500));
  }

  static api.MachineSummary? _defaultMachine(
    List<api.MachineSummary> machines,
  ) {
    if (machines.isEmpty) return null;
    for (final machine in machines) {
      if (machine.isDefault) return machine;
    }
    return machines.first;
  }

  api.MachineSummary? get _machine {
    for (final machine in _machines) {
      if (machine.id == _machineId) return machine;
    }
    return null;
  }

  void _load() {
    final machineId = _machineId;
    if (machineId == null) return;
    _loadingMore = null;
    final count = _chatCount(_groups);
    _read(_Read.chats, (current) => _refreshChats(machineId, current, count), (page) {
      setState(() {
        _groups = page.groups;
        _nextChats = page.next;
        _chatsRevision = page.revision;
        _running.clear();
        _recordRunning(page.groups);
      });
      _readPreviews(machineId);
      _openListedChat(machineId);
    });
    _read(_Read.bots, (_) => widget.bridge.listBots(machineId), (bots) {
      setState(() => _bots = bots);
    });
    _read(_Read.attention, (_) => widget.bridge.attentionList(machineId), (feed) {
      setState(() => _attention = feed);
    });
  }

  static int _chatCount(List<api.ProjectGroup> groups) =>
      groups.fold(0, (total, group) => total + group.chats.length);

  Future<api.ChatSidebar> _refreshChats(
    String machineId,
    bool Function() current,
    int count,
  ) async {
    var page = await widget.bridge.chatSidebar(machineId);
    var groups = page.groups;
    // A refresh reloads only the extent already visible to the user.
    while (current() && _chatCount(groups) < count && page.next != null) {
      final next = await widget.bridge.chatSidebar(machineId, after: page.next);
      if (!current()) break;
      if (next.revision != page.revision || next.next == page.next ||
          (_chatCount(next.groups) == 0 && next.next != null)) {
        throw StateError('Chat list changed.');
      }
      groups = _appendChats(groups, next.groups);
      page = next;
    }
    return api.ChatSidebar(revision: page.revision, groups: groups, next: page.next);
  }

  static List<api.ProjectGroup> _appendChats(
    List<api.ProjectGroup> previous,
    List<api.ProjectGroup> next,
  ) {
    final seen = {
      for (final group in previous)
        for (final chat in group.chats) chat.id,
    };
    final groups = {for (final group in previous) group.projectId: group};
    for (final group in next) {
      if (group.chats.any((chat) => !seen.add(chat.id))) {
        throw StateError('Chat list contains duplicate rows.');
      }
      groups[group.projectId] = api.ProjectGroup(
        projectId: group.projectId,
        title: group.title,
        chats: [...?groups[group.projectId]?.chats, ...group.chats],
      );
    }
    return groups.values.toList();
  }

  void _recordRunning(List<api.ProjectGroup> groups) {
    for (final group in groups) {
      for (final chat in group.chats) {
        final run = chat.runningRunId;
        if (run != null) _running[chat.id] = run;
      }
    }
  }

  void _readPreviews(String machineId) {
    final groupChats = [
      for (final group in _groups)
        for (final chat in group.chats)
          if (chat.botIds.length > 1) chat.id,
    ];
    _read(_Read.previews, (_) => widget.bridge.latestWords(machineId, groupChats), (latest) {
      setState(() => _latest = latest);
    });
  }

  Future<void> _loadMore() async {
    final machineId = _machineId;
    final after = _nextChats;
    if (machineId == null || after == null || _loadingMore != null ||
        _readTokens.containsKey(_Read.chats)) {
      return;
    }
    final token = Object();
    _loadingMore = token;
    bool current() => mounted && _loadingMore == token && _machineId == machineId;
    try {
      final page = await widget.bridge.chatSidebar(machineId, after: after);
      if (!current()) return;
      if (page.revision != _chatsRevision || page.next == after ||
          (_chatCount(page.groups) == 0 && page.next != null)) {
        throw StateError('Chat list changed.');
      }
      final groups = _appendChats(_groups, page.groups);
      setState(() {
        _groups = groups;
        _nextChats = page.next;
        _recordRunning(page.groups);
      });
      _readPreviews(machineId);
    } catch (_) {
      if (current()) _load();
    } finally {
      if (_loadingMore == token) _loadingMore = null;
    }
  }

  void _openListedChat(String machineId) {
    if (_current != null || _startupRouteOpen ||
        _creatingChats.contains(machineId) || _choosingStartChat != null) {
      return;
    }
    final remembered = _restoreLastChat
        ? PhonePreferencesScope.maybeOf(context)?.value?.lastChats
        : null;
    _restoreLastChat = false;
    final token = Object();
    _choosingStartChat = token;
    unawaited(_chooseListedChat(machineId, remembered, token).whenComplete(() {
      if (_choosingStartChat == token) _choosingStartChat = null;
    }));
  }

  Future<void> _chooseListedChat(
    String machineId, List<api.RememberedChat>? remembered, Object token,
  ) async {
    bool current() => mounted && _choosingStartChat == token &&
        _machineId == machineId && _current == null &&
        !_startupRouteOpen && !_creatingChats.contains(machineId);
    for (final reference in remembered ?? const <api.RememberedChat>[]) {
      if (reference.machineId != machineId) continue;
      for (final group in _groups) {
        for (final chat in group.chats) {
          if (chat.id == reference.chatId) {
            _open(chat);
            return;
          }
        }
      }
      // Resolve one authorized chat by ID without scanning the remaining pages.
      try {
        final remembered = await widget.bridge.rememberedChat(machineId, reference.chatId);
        if (!current()) return;
        if (remembered != null) {
          _open(remembered.chat, remembered: remembered);
          return;
        }
      } catch (_) {
        if (!current()) return;
      }
    }
    if (!current()) return;
    final chats = _groups.expand((group) => group.chats);
    if (chats.isEmpty) {
      if (_startedFor.add(machineId)) unawaited(_newChat(null, startup: true));
      return;
    }
    final newest = chats.reduce((a, b) => a.id > b.id ? a : b);
    setState(() {
      _current = (machineId: machineId, id: newest.id, title: newest.title);
    });
    _rememberSelection();
  }

  void _refreshRemembered(String machineId) {
    final previous = _remembered;
    final selection = _current;
    if (previous == null || selection == null ||
        selection.machineId != machineId || selection.id != previous.chat.id) {
      return;
    }
    bool sameSelection() => identical(_remembered, previous) &&
        _current?.machineId == machineId && _current?.id == selection.id;
    _read(_Read.remembered, (_) async {
      if (!sameSelection()) return null;
      return widget.bridge.rememberedChat(machineId, selection.id);
    }, (updated) {
      if (!sameSelection()) return;
      setState(() {
        _remembered = updated;
        if (updated != null) {
          _current = (machineId: machineId, id: selection.id, title: updated.chat.title);
        }
      });
    });
  }

  void _selectMachine(String? machineId, {_Current? chat}) {
    if (_machineId == machineId) return;
    _machineEpoch++;
    _choosingStartChat = null;
    _loadingMore = null;
    _nextChats = null;
    _chatsRevision = null;
    _openCreatedChat = false;
    _restoreLastChat = false;
    _reload?.cancel();
    setState(() {
      _activeMachine.value = machineId;
      _drawerHasPage = false;
      _sidebarKey = GlobalKey<SidebarState>();
      _groups = const [];
      _bots = const [];
      _latest = const [];
      _attention = null;
      _running.clear();
      _current = chat;
      _remembered = null;
    });
    _rememberSelection();
    _load();
  }

  void _open(api.ChatSummary chat, {api.RememberedChatSummary? remembered}) {
    final machineId = _machineId;
    if (machineId == null) return;
    _restoreLastChat = false;
    _openCreatedChat = false;
    setState(() {
      _current = (machineId: machineId, id: chat.id, title: chat.title);
      _remembered = remembered;
      _drawerOpen = false;
    });
    _rememberSelection();
  }

  Future<void> _newChat(int? projectId, {bool startup = false}) async {
    final machineId = _machineId;
    if (machineId == null || _creatingChats.contains(machineId)) return;
    final epoch = _machineEpoch;
    setState(() {
      _creatingChats.add(machineId);
      _openCreatedChat = true;
    });
    bool canOpen() => mounted && epoch == _machineEpoch && _openCreatedChat;
    var failed = false;
    try {
      if (!startup &&
          projectId == null &&
          _current == null &&
          _startedFor.contains(machineId)) {
        // A lost create reply may still have left a chat on the machine.
        final page = await widget.bridge.chatSidebar(machineId);
        if (!canOpen()) return;
        final chats = page.groups.expand((group) => group.chats);
        if (chats.isNotEmpty) {
          _open(chats.reduce((a, b) => a.id > b.id ? a : b));
          _load();
          return;
        }
      }
      final id = await widget.bridge.createChat(machineId, projectId);
      _startedFor.remove(machineId);
      if (!mounted || machineId != _machineId) return;
      if (canOpen()) {
        _open(
          api.ChatSummary(
            id: id,
            title: 'New chat',
            botIds: const [],
            unread: 0,
          ),
        );
      }
      if (!_startupRouteOpen) _load();
    } catch (_) {
      failed = true;
      if (!startup && canOpen()) {
        showPhoneBanner(context, "Couldn't create the chat.");
      }
    } finally {
      _creatingChats.remove(machineId);
      if (mounted && machineId == _machineId) {
        setState(() {});
        if (failed && startup && _current == null && !_startupRouteOpen) {
          if (_groups.any((group) => group.chats.isNotEmpty)) {
            _openListedChat(machineId);
          } else if (!_readTokens.containsKey(_Read.chats)) {
            _load();
          }
        }
      }
    }
  }

  Future<void> _pairAnother() async {
    final machine = await Navigator.of(context).push<api.MachineSummary>(
      MaterialPageRoute<api.MachineSummary>(
        builder: (pairing) => PairingScreen(
          bridge: widget.bridge,
          onPaired: (machine) => Navigator.of(pairing).pop(machine),
        ),
      ),
    );
    if (machine == null || !mounted) return;
    _start(select: machine.id);
  }

  /// The runtime picker: each runtime, then pairing another one.
  Future<void> _showRuntimes() async {
    final route = ModalBottomSheetRoute<({String? machineId, bool details})>(
      capturedThemes: InheritedTheme.capture(
        from: context,
        to: Navigator.of(context).context,
      ),
      isScrollControlled: false,
      builder: (sheet) {
        final colors = KantoColors.of(sheet);
        return SafeArea(
          child: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                for (final machine in _machines)
                  ListTile(
                    leading: const Icon(Icons.computer_outlined),
                    title: Text(
                      machine.label,
                      style: TextStyle(
                        color: colors.textPrimary,
                        fontWeight: machine.id == _machineId
                            ? FontWeight.w600
                            : FontWeight.w400,
                      ),
                    ),
                    trailing: machine.id == _machineId
                        ? const Icon(Icons.check, size: 18)
                        : null,
                    selected: machine.id == _machineId,
                    onTap: () => Navigator.of(sheet).pop((machineId: machine.id, details: false)),
                  ),
                if (_machine case final machine?)
                  ListTile(
                    leading: const Icon(Icons.info_outline),
                    title: const Text('Machine details'),
                    onTap: () => Navigator.of(sheet).pop(
                      (machineId: machine.id, details: true),
                    ),
                  ),
                const Divider(),
                ListTile(
                  leading: const Icon(Icons.add),
                  title: Text(
                    'Add machine',
                    style: TextStyle(color: colors.textPrimary),
                  ),
                  onTap: () => Navigator.of(sheet).pop((machineId: null, details: false)),
                ),
              ],
            ),
          ),
        );
      },
    );
    final choice = await Navigator.of(context).push(route);
    await route.completed;
    if (choice == null || !mounted) return;
    final machineId = choice.machineId;
    if (machineId == null) {
      unawaited(_pairAnother());
    } else if (choice.details) {
      final machine = _machines.where((item) => item.id == machineId).firstOrNull;
      if (machine == null) return;
      await showModalBottomSheet<void>(
        context: context,
        isScrollControlled: true,
        builder: (_) => SettingsFormDialog(
          title: machine.label,
          controllers: const [],
          fields: [
            MachineDetailsView(bridge: widget.bridge, machineId: machine.id),
          ],
        ),
      );
    } else {
      _selectMachine(machineId);
    }
  }

  void _openDrawer() {
    setState(() => _drawerOpen = true);
    _load();
  }

  void _closeDrawer() {
    setState(() => _drawerOpen = false);
  }

  Future<void> _openDashboard({DashboardAsk? markAsk}) async {
    _closeDrawer();
    final chat = await showDashboard(
      context,
      bridge: widget.bridge,
      machines: _machines,
      pendingSends: widget.pendingSends,
      markAsk: markAsk,
    );
    if (chat == null || !mounted) return;
    _openBrowser = chat.browser
        ? (machineId: chat.machineId, chatId: chat.chatId)
        : null;
    final current = (
      machineId: chat.machineId,
      id: chat.chatId,
      title: chat.title,
    );
    if (chat.machineId == _machineId) {
      _openCreatedChat = false;
      setState(() {
        _current = current;
        _remembered = null;
      });
      _rememberSelection();
      _load();
    } else {
      _selectMachine(chat.machineId, chat: current);
    }
  }

  Future<void> _createProject() async {
    final machineId = _machineId;
    if (machineId == null) return;
    final epoch = _machineEpoch;
    final draft = _projectDrafts[machineId];
    final title = await showDialog<String>(
      context: context,
      builder: (_) => NameDialog(
        title: 'Create project',
        action: 'Create',
        initial: draft ?? '',
      ),
    );
    if (title == null || !mounted || epoch != _machineEpoch) return;
    _projectDrafts[machineId] = title;
    hidePhoneBanner(context);
    try {
      await widget.bridge.createProject(machineId, title);
    } catch (_) {
      if (mounted && epoch == _machineEpoch) {
        showPhoneBanner(context, "Couldn't save the project.");
      }
      return;
    }
    if (_projectDrafts[machineId] == title) _projectDrafts.remove(machineId);
    if (mounted && epoch == _machineEpoch) _load();
  }

  Future<void> _botPage([api.BotInfo? bot]) async {
    final machineId = _machineId;
    if (machineId == null) return;
    await showBotPage(
      context,
      bridge: widget.bridge,
      machineId: machineId,
      bot: bot,
      onOpenChat: (chat) => _leaveSettings(() => _open(chat)),
      onOpenSchedules: () => _leaveSettings(_openScheduled),
    );
    if (mounted && machineId == _machineId) _load();
  }

  Future<void> _newBotChat(api.BotInfo bot) async {
    final machineId = _machineId;
    if (machineId == null) return;
    final epoch = _machineEpoch;
    final int chatId;
    try {
      chatId = await widget.bridge.createChatWithBot(machineId, bot.id);
    } catch (_) {
      if (mounted && epoch == _machineEpoch) {
        showPhoneBanner(context, "Couldn't open the chat.");
      }
      return;
    }
    if (!mounted || epoch != _machineEpoch) return;
    _open(
      api.ChatSummary(
        id: chatId,
        title: 'New chat',
        botIds: [bot.id],
        unread: 0,
      ),
    );
    _load();
  }

  Future<void> _botChoice(api.BotInfo bot, BotChoice choice) async {
    final machineId = _machineId;
    if (machineId == null) return;
    if (choice == BotChoice.edit) {
      await _botPage(bot);
      return;
    }
    final epoch = _machineEpoch;
    try {
      final deleted = await confirmDeleteBot(
        context,
        bridge: widget.bridge,
        machineId: machineId,
        bot: bot,
      );
      if (!deleted) return;
    } catch (_) {
      if (mounted && epoch == _machineEpoch) {
        showPhoneBanner(context, "Couldn't delete the bot.");
      }
      return;
    }
    if (mounted && epoch == _machineEpoch) _load();
  }

  Future<void> _chatChoice(
    api.ChatSummary chat,
    int? projectId,
    ChatChoice choice,
    int epoch,
  ) async {
    final machineId = _machineId;
    if (machineId == null || epoch != _machineEpoch) return;
    final title = await applyChatChoice(
      context,
      choice: choice,
      bridge: widget.bridge,
      machineId: machineId,
      chat: chat,
      projectId: projectId,
    );
    if (!mounted || epoch != _machineEpoch || title == null) return;
    if (choice is! MoveChat && _current?.id == chat.id) {
      setState(
        () => _current = title.isEmpty
            ? null
            : (machineId: machineId, id: chat.id, title: title),
      );
    }
    _load();
  }

  void _openScheduled() {
    _closeDrawer();
    unawaited(
      Navigator.of(context).push<void>(
        MaterialPageRoute<void>(
          builder: (_) => ScheduledPage(
            bridge: widget.bridge,
            machineId: _machineId,
            pendingSends: widget.pendingSends,
          ),
        ),
      ),
    );
  }

  String? _projectTitle(int chatId) {
    for (final group in _groups) {
      if (group.chats.any((chat) => chat.id == chatId)) {
        return group.projectId == null ? null : group.title;
      }
    }
    final remembered = _remembered;
    final projectId = remembered?.projectId;
    if (remembered?.chat.id != chatId || projectId == null) return null;
    return _groups.where((group) => group.projectId == projectId).firstOrNull?.title;
  }

  Future<void> _openSettings() async {
    _closeDrawer();
    unawaited(
      Navigator.of(context).push<void>(
        MaterialPageRoute<void>(
          builder: (_) => ValueListenableBuilder<String?>(
            valueListenable: _activeMachine,
            builder: (_, machineId, _) => SettingsScreen(
              bridge: widget.bridge,
              machineId: machineId,
              onMachinesChanged: _refreshMachines,
              onOpenChat: (chat) => _leaveSettings(() => _open(chat)),
              onOpenSchedules: () => _leaveSettings(_openScheduled),
            ),
          ),
        ),
      ),
    );
    if (!mounted) return;
    _read(_Read.machines, (_) => widget.bridge.pairedMachines(), (machines) {
      setState(() => _machines = machines);
      _watchMachines();
    });
  }

  /// Usage for the machine in use, from the drawer's footer.
  void _openUsage() {
    _closeDrawer();
    unawaited(
      Navigator.of(context).push<void>(
        PhoneSettingsRoute<void>(
          reducedMotion: phoneReducedMotion(context),
          builder: (_) => ValueListenableBuilder<String?>(
            valueListenable: _activeMachine,
            builder: (_, machineId, _) =>
                QuotaUsagePage(bridge: widget.bridge, machineId: machineId),
          ),
        ),
      ),
    );
  }

  /// A project's settings, from its sidebar page's Edit project.
  Future<void> _editProject(int projectId) async {
    final machineId = _machineId;
    if (machineId == null) return;
    final epoch = _machineEpoch;
    _closeDrawer();
    final api.ProjectChoice? project;
    try {
      final projects = await widget.bridge.projects(machineId);
      project = projects
          .where((choice) => choice.projectId == projectId)
          .firstOrNull;
    } catch (_) {
      if (mounted && epoch == _machineEpoch) {
        showPhoneBanner(context, "Couldn't open the project.");
      }
      return;
    }
    if (project == null || !mounted || epoch != _machineEpoch) return;
    final choice = project;
    await Navigator.of(context).push<void>(
      PhoneSettingsRoute<void>(
        reducedMotion: phoneReducedMotion(context),
        builder: (_) => ProjectDetailPage(
          bridge: widget.bridge,
          machineId: machineId,
          project: choice,
          onOpenChat: (chat) => _leaveSettings(() => _open(chat)),
          onOpenSchedules: () => _leaveSettings(_openScheduled),
        ),
      ),
    );
    if (mounted && epoch == _machineEpoch) _load();
  }

  /// Closes settings, then opens what a settings page asked for.
  void _leaveSettings(VoidCallback then) {
    final own = ModalRoute.of(context);
    if (!mounted || own == null) return;
    Navigator.of(context).popUntil((route) => route == own);
    then();
  }

  void _refreshMachines() {
    if (mounted) _start();
  }

  @override
  Widget build(BuildContext context) {
    if (_machinesLoaded && _machines.isEmpty) {
      return PairingScreen(
        bridge: widget.bridge,
        onPaired: (machine) => _start(select: machine.id),
      );
    }
    return _buildDrawer();
  }

  Widget _buildDrawer() {
    final machine = _machine;
    final current = _current;
    final remembered = _remembered?.chat;
    final summary = _groups
        .expand((group) => group.chats)
        .where((chat) => chat.id == current?.id)
        .firstOrNull ?? (remembered?.id == current?.id ? remembered : null);
    final botIds = summary?.botIds;
    final botId = botIds?.length == 1 ? botIds!.single : null;
    final canCreate = machine != null && !_creatingChats.contains(machine.id);
    final VoidCallback? newChat = canCreate
        ? () => unawaited(_newChat(null))
        : null;
    final epoch = _machineEpoch;
    return DrawerShell(
      open: _drawerOpen,
      fullWidth: _drawerHasPage,
      onBack: () => _sidebarKey.currentState?.back() ?? false,
      onClose: _closeDrawer,
      onSettled: (open) {
        setState(() => _drawerOpen = open);
        if (open) _load();
      },
      drawer: Sidebar(
        key: _sidebarKey,
        onPageChanged: (hasPage) => setState(() => _drawerHasPage = hasPage),
        groups: _groups,
        onMoreChats: _nextChats == null ? null : () => unawaited(_loadMore()),
        bots: _bots,
        latest: _latest,
        attention: _attention,
        running: _running.keys.toSet(),
        currentChatId: current?.id,
        currentBotId: botId,
        machineLabel: machine?.label,
        onScheduled: _openScheduled,
        onNewBotChat: (bot) => unawaited(_newBotChat(bot)),
        onNewBot: () => unawaited(_botPage()),
        onBotChoice: (bot, choice) => unawaited(_botChoice(bot, choice)),
        onChatChoice: (chat, projectId, choice) =>
            unawaited(_chatChoice(chat, projectId, choice, epoch)),
        onCreateProject: () => unawaited(_createProject()),
        onEditProject: (projectId) => unawaited(_editProject(projectId)),
        onOpenChat: _open,
        onNewChat: newChat,
        onNewProjectChat: canCreate ? (projectId) => unawaited(_newChat(projectId)) : null,
        onMachine: () => unawaited(_showRuntimes()),
        onSettings: _openSettings,
        onDashboard: () => unawaited(_openDashboard()),
        onUsage: _openUsage,
      ),
      card: (progress) => _card(progress, current, summary, botId, newChat),
    );
  }

  Widget _card(
    double progress,
    _Current? current,
    api.ChatSummary? summary,
    String? botId,
    VoidCallback? newChat,
  ) {
    if (current == null) {
      // The drawer still opens while no chat is selected.
      return Scaffold(
        backgroundColor: KantoColors.of(context).chatCanvas,
        body: Column(
          children: [
            SafeArea(
              bottom: false,
              child: PhoneTopBar(
                title: 'Kanto',
                onMenu: _openDrawer,
                onWorkspace: null,
              ),
            ),
            if (newChat != null && _startedFor.contains(_machineId))
              Expanded(
                child: Center(
                  child: TextButton(
                    onPressed: newChat,
                    child: const Text('New chat'),
                  ),
                ),
              ),
          ],
        ),
      );
    }
    return ChatScreen(
      key: ValueKey('chat-${current.machineId}-${current.id}'),
      bridge: widget.bridge,
      machineId: current.machineId,
      chatId: current.id,
      title: current.title,
      openingChat: summary,
      machineLabel: _machines
          .where((machine) => machine.id == current.machineId)
          .firstOrNull
          ?.label,
      projectTitle: _projectTitle(current.id),
      botId: botId,
      onBotAsk: (id) => unawaited(
        _openDashboard(markAsk: (machineId: current.machineId, askId: id)),
      ),
      onFork: (chat) {
        _open(chat);
        _load();
      },
      pendingSends: widget.pendingSends,
      bots: _bots,
      onOpenBot: (bot) => unawaited(_botPage(bot)),
      onOpenChat: (chat) => _open(chat.chat, remembered: chat),
      onProjectChanged: _load,
      openBrowser:
          _openBrowser == (machineId: current.machineId, chatId: current.id),
      onBrowserOpened: () => _openBrowser = null,
      onMenu: _openDrawer,
      contentOpacity: 1 - 0.5 * progress,
      transcriptVisible: !_drawerOpen && progress == 0,
    );
  }
}
