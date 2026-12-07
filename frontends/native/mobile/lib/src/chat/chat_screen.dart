import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../action_feedback.dart';
import '../bot_avatar.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../composer/composer_sheet.dart';
import '../device_shortcuts.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../phone_focus.dart';
import '../rust/api.dart' as api;
import '../settings/phone_preferences.dart';
import '../workspace/command_output.dart' show CommandJob;
import '../workspace/workspace_panel.dart';
import 'answer_quote.dart';
import 'attached_files.dart';
import 'chat_controller.dart';
import 'chat_times.dart';
import 'composer.dart';
import 'dictation.dart';
import 'greeting.dart';
import 'pending_sends.dart';
import 'row_view.dart';
import 'question_card.dart';
import 'queue_rows.dart';
import 'top_bar.dart';
import 'subagent_bar.dart';

/// One chat in the phone layout: the header, the transcript (or the greeting
/// for an empty chat), and the pinned composer, on the canvas colour the web's
/// chat layer uses.
class ChatScreen extends StatefulWidget {
  const ChatScreen({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.chatId,
    required this.title,
    required this.pendingSends,
    this.projectTitle,
    this.openingChat,
    this.botId,
    this.onBotAsk,
    this.ownerChatId,
    this.onFork,
    this.greetingHint,
    this.bots = const [],
    this.onOpenBot,
    this.onOpenChat,
    this.onProjectChanged,
    this.openBrowser = false,
    this.onBrowserOpened,
    this.onMenu,
    this.contentOpacity = 1,
    this.transcriptVisible = true,
    this.machineLabel,
  });

  /// The machine's name, where the chat says it is offline.
  final String? machineLabel;

  /// Opens the navigation drawer from the header; null leaves the menu unavailable.
  final VoidCallback? onMenu;
  final ValueChanged<String>? onBotAsk;
  final int? ownerChatId;

  /// The transcript's opacity: the drawer dims the chat layer while it is open.
  final double contentOpacity;

  /// Whether the shell exposes the transcript rather than the navigation drawer.
  final bool transcriptVisible;

  /// The machine's bots, to show the ones in this chat.
  final List<api.BotInfo> bots;

  /// Opens a bot's page from its face.
  final ValueChanged<api.BotInfo>? onOpenBot;

  /// Opens another chat on this machine, such as one a bot asked.
  final ValueChanged<api.RememberedChatSummary>? onOpenChat;

  /// Called after the chat moves to another project.
  final VoidCallback? onProjectChanged;

  /// Opens the chat's browser beside it, as a takeover's Open does.
  final bool openBrowser;

  /// Called once that browser has opened.
  final VoidCallback? onBrowserOpened;

  final KantoBridge bridge;
  final String machineId;
  final int chatId;
  final String title;
  final String? projectTitle;
  final api.ChatSummary? openingChat;
  final String? botId;
  final ValueChanged<api.ChatSummary>? onFork;
  final PendingSends pendingSends;

  /// The line under the greeting of an empty chat, when something is missing,
  /// such as a connected model provider.
  final String? greetingHint;

  @override
  State<ChatScreen> createState() => _ChatScreenState();
}

class _ChatScreenState extends State<ChatScreen> {
  late final ChatController _chat;
  bool _opened = false;
  ModalRoute<dynamic>? _route;
  int _seenThrough = 0;
  StreamSubscription<api.MachineUpdate>? _greetingWatch;
  Future<String?>? _greetingHintRead;
  String? _greetingHint;
  int? _openingLast;
  int? _unreadAfter;
  List<SingleActivator> _toolShortcuts = const [];
  late DeviceShortcuts _deviceShortcuts;
  final TextEditingController _composer = TextEditingController();
  final FocusNode _composerFocus = FocusNode();
  final _questionAnswer = ComposerAnswer();
  List<AnswerQuote> _quotes = const [];
  int? _openQuote;
  final ScrollController _scroll = ScrollController();
  api.ChatRuntime? _runtime;
  QuestionAsker? _questionFace;
  (String?, String?)? _faceSource;
  int _runtimeRead = 0;
  Timer? _runtimeRetry;
  int _editorEdits = 0;

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_loadEarlierNearTop);
    _rememberUnread();
    unawaited(_loadRuntime());
    _watchToolShortcuts();
    if (widget.openBrowser) _showBrowser();
  }

  void _showBrowser() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      widget.onBrowserOpened?.call();
      unawaited(_showWorkspace(tool: PhoneTool.browser));
    });
  }

  Future<void> _showWorkspace({PhoneTool? tool, CommandJob? job}) =>
      showWorkspace(
        context,
        bridge: widget.bridge,
        machineId: widget.machineId,
        chatId: widget.chatId,
        pendingSends: _chat.pendingSends,
        tool: tool,
        job: job,
      );

  void _openBarWorker(api.PhoneBarAgent worker) {
    if (worker.chatId == widget.chatId) return;
    final route = phonePanelRoute(
      context,
      builder: (_) => ChatScreen(
        bridge: widget.bridge,
        machineId: widget.machineId,
        chatId: worker.chatId,
        ownerChatId: widget.ownerChatId ?? widget.chatId,
        title: worker.name,
        pendingSends: widget.pendingSends,
        onBotAsk: widget.onBotAsk,
        machineLabel: widget.machineLabel,
      ),
    );
    if (widget.ownerChatId == null) {
      unawaited(Navigator.of(context).push(route));
    } else {
      unawaited(Navigator.of(context).pushReplacement(route));
    }
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _route = ModalRoute.of(context);
    if (_opened) {
      _historyChanged();
      return;
    }
    _opened = true;
    _chat = ChatController(
      bridge: widget.bridge,
      machineId: widget.machineId,
      chatId: widget.chatId,
      ownerChatId: widget.ownerChatId,
      pendingSends: widget.pendingSends,
      botId: widget.botId,
      preferences: PhonePreferencesScope.maybeOf(context),
    );
    _chat.visibleIds.addListener(_historyChanged);
    _chat.status.addListener(_loadGreetingHintIfEmpty);
    _chat.startedBy.addListener(_startedByChanged);
    if (widget.greetingHint == null) {
      _greetingWatch = _chat.bridge.watchMachine(_chat.machineId).listen(
        (update) {
          if (update case api.MachineUpdate_DataChanged(
            :final machineId,
            :final domain,
          ) when machineId == _chat.machineId &&
              (domain == api.PhoneChangeDomain.configuration ||
                  domain == api.PhoneChangeDomain.accounts ||
                  domain == api.PhoneChangeDomain.catalog ||
                  domain == api.PhoneChangeDomain.all)) {
            _loadGreetingHintIfEmpty(refresh: true);
          }
        },
        onError: (Object _) {},
      );
    }
    unawaited(_open());
  }

  void _watchToolShortcuts() {
    _deviceShortcuts = DeviceShortcuts.of(widget.bridge);
    _deviceShortcuts.addListener(_bindingsChanged);
    _toolShortcuts = _readToolShortcuts();
    if (_deviceShortcuts.value == null) {
      unawaited(_deviceShortcuts.load().catchError((Object _) {}));
    }
  }

  void _bindingsChanged() {
    setState(() => _toolShortcuts = _readToolShortcuts());
  }

  List<SingleActivator> _readToolShortcuts() {
    final page = _deviceShortcuts.value;
    if (page == null) return const [];
    final bindings = <SingleActivator>[];
    for (final row in page['rows'] as List) {
      if (row is! Map) return _toolShortcuts;
      if (row['id'] != toolExpansionShortcutId) continue;
      final chords = row['chords'];
      if (chords is! List) return _toolShortcuts;
      for (final chord in chords) {
        if (chord is! Map || chord['key'] is! String) return _toolShortcuts;
        final name = (chord['key'] as String).toLowerCase();
        final keys = LogicalKeyboardKey.knownLogicalKeys.where(
          (key) => key.keyLabel.toLowerCase().replaceAll(' ', '') == name,
        );
        if (keys.isEmpty) continue;
        bindings.add(
          SingleActivator(
            keys.first,
            control: chord['control'] == true,
            meta: chord['meta'] == true,
            alt: chord['alt'] == true,
            shift: chord['shift'] == true,
          ),
        );
      }
    }
    return bindings;
  }

  Future<void> _open() async {
    final edits = _editorEdits;
    final closingText = _chat.pendingSends.closingDraftText(
      widget.machineId,
      widget.chatId,
    );
    if (closingText != null) _showDraft(closingText);
    final draft = await _chat.open();
    if (!mounted) return;
    setState(() {});
    if (draft == null || edits != _editorEdits) return;
    if (closingText != null ||
        (_composer.text.isEmpty && draft.text.isNotEmpty)) {
      _showDraft(draft.text);
    }
  }

  void _showDraft(String text) {
    final message = QuotedMessage.parse(text);
    setState(() {
      _quotes = message.quotes;
      _openQuote = null;
    });
    _composer.text = message.text;
  }

  Future<void> _reviewDraft(api.DraftState other) async {
    final edits = _editorEdits;
    final keepMine = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Draft changed elsewhere'),
        content: SingleChildScrollView(
          child: SelectableText(other.text.isEmpty ? 'Empty draft' : other.text),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Use other draft'),
          ),
          TextButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Keep mine'),
          ),
        ],
      ),
    );
    if (!mounted || keepMine == null || edits != _editorEdits) return;
    if (_chat.resolveDraftConflict(other, keepMine: keepMine) && !keepMine) {
      _editorEdits++;
      _showDraft(other.text);
    }
  }

  @override
  void didUpdateWidget(ChatScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.bridge, widget.bridge)) {
      _deviceShortcuts.removeListener(_bindingsChanged);
      _watchToolShortcuts();
    }
    if (widget.openBrowser && !oldWidget.openBrowser) _showBrowser();
    _rememberUnread();
    if (!oldWidget.transcriptVisible && widget.transcriptVisible) {
      _historyChanged();
    }
    if (oldWidget.botId != widget.botId) {
      _chat.botId = widget.botId;
      unawaited(_readQuestionFace(_runtime?.agentId));
    }
  }

  void _rememberUnread() {
    if (_openingLast != null) return;
    final chat = widget.openingChat;
    final last = chat?.lastMessageId;
    if (last == null) return;
    _openingLast = last;
    final seen = chat!.seenThrough;
    if (seen != null && seen < last) _unreadAfter = seen;
  }

  void _historyChanged() {
    if (!widget.transcriptVisible || _route?.isCurrent == false) return;
    final through = _chat.historyLastMessageId;
    if (through == null ||
        through <= math.max(_seenThrough, widget.openingChat?.seenThrough ?? 0)) {
      return;
    }
    _seenThrough = through;
    unawaited(_markSeen(through));
  }

  void _loadGreetingHintIfEmpty({bool refresh = false}) {
    if ((!refresh && _greetingHintRead != null) ||
        widget.greetingHint != null ||
        _chat.status.value.loading ||
        _chat.visibleIds.value.isNotEmpty) {
      return;
    }
    unawaited(_loadGreetingHint());
  }

  Future<void> _loadGreetingHint() async {
    try {
      final read = _chat.bridge.greetingHint(_chat.machineId, _chat.chatId);
      _greetingHintRead = read;
      final hint = await read;
      if (mounted && identical(read, _greetingHintRead)) {
        setState(() => _greetingHint = hint);
      }
    } catch (_) {
      // A background readiness check must not replace the greeting.
    }
  }

  Future<void> _markSeen(int through) async {
    try {
      await _chat.bridge.markChatSeen(_chat.machineId, _chat.chatId, through);
    } catch (_) {
      // Retry on the next projection, not while the machine is unreachable.
      if (_seenThrough == through) _seenThrough = 0;
    }
  }

  /// "Today 9:05" between messages of different days, or after a long pause.
  Widget _dayLine(BuildContext context, String label) => Semantics(
    container: true,
    label: label,
    excludeSemantics: true,
    child: Padding(
      padding: const EdgeInsets.only(top: 22, bottom: 12),
      child: Center(
        child: Text(
          label,
          style: TextStyle(
            color: KantoColors.of(context).textMuted,
            fontSize: 12,
            height: 18 / 12,
            fontFeatures: const [FontFeature.tabularFigures()],
          ),
        ),
      ),
    ),
  );

  /// A run of the bot's starts with its face, which opens its page, and the
  /// time. In a group the name follows the face. A reply no bot is named for
  /// shows only the time.
  Widget _botHead(
    BuildContext context,
    api.BotInfo? bot,
    String? clock, {
    required bool spaced,
    bool named = false,
  }) {
    final colors = KantoColors.of(context);
    final open = widget.onOpenBot;
    return Padding(
      padding: EdgeInsets.only(top: spaced ? 18 : 0, bottom: 4),
      child: ConstrainedBox(
        constraints: const BoxConstraints(minHeight: 28),
        child: Row(
          children: [
            if (bot != null) ...[
              Semantics(
                button: true,
                label: "Open ${bot.name}'s page",
                excludeSemantics: true,
                // The face is 26 on the screen; the tap area reaches the
                // full touch height and on to the time.
                child: InkResponse(
                  onTap: open == null ? null : () => open(bot),
                  radius: 20,
                  highlightColor: colors.hover,
                  child: Padding(
                    padding: const EdgeInsets.fromLTRB(0, 7, 8, 7),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      spacing: 8,
                      children: [
                        BotAvatar(
                          seed: faceSeed(bot),
                          picture: bot.icon,
                          size: 26,
                        ),
                        if (named)
                          Text(
                            bot.name,
                            style: TextStyle(
                              color: colors.textPrimary,
                              fontSize: 14,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                      ],
                    ),
                  ),
                ),
              ),
            ],
            if (clock != null) _clock(context, clock),
          ],
        ),
      ),
    );
  }

  Widget _timeFoot(BuildContext context, String clock) => Padding(
    padding: const EdgeInsets.fromLTRB(4, 2, 4, 0),
    child: Align(
      alignment: AlignmentDirectional.centerEnd,
      child: _clock(context, clock),
    ),
  );

  Widget _clock(BuildContext context, String clock) => Text(
    clock,
    style: TextStyle(
      color: KantoColors.of(context).textMuted,
      fontSize: 12,
      fontFeatures: const [FontFeature.tabularFigures()],
    ),
  );

  Widget _newDivider(BuildContext context) {
    final accent = KantoColors.of(context).link;
    return Padding(
      padding: const EdgeInsets.only(top: 4, bottom: 16),
      child: Row(
        children: [
          Text('New', style: TextStyle(color: accent, fontSize: 12, fontWeight: FontWeight.w500)),
          const SizedBox(width: 10),
          Expanded(child: Divider(height: 1, color: accent.withValues(alpha: .4))),
        ],
      ),
    );
  }

  Future<void> _loadRuntime({int delay = 500}) async {
    _runtimeRetry?.cancel();
    final read = ++_runtimeRead;
    final machineId = widget.machineId;
    final chatId = widget.chatId;
    bool current() =>
        mounted &&
        read == _runtimeRead &&
        machineId == widget.machineId &&
        chatId == widget.chatId;
    try {
      final runtime = await widget.bridge.chatRuntime(machineId, chatId);
      if (current()) {
        setState(() => _runtime = runtime);
        unawaited(_readQuestionFace(runtime?.agentId));
      }
    } catch (_) {
      if (!current()) return;
      _runtimeRetry = Timer(Duration(milliseconds: delay), () {
        if (current()) {
          unawaited(_loadRuntime(delay: delay < 8000 ? delay * 2 : delay));
        }
      });
    }
  }

  Future<void> _readQuestionFace(String? agentId) async {
    final botId = widget.botId;
    final source = (botId, agentId);
    if (source == _faceSource) return;
    _faceSource = source;
    if (_questionFace != null) setState(() => _questionFace = null);
    void apply(QuestionAsker asker) {
      if (mounted && _faceSource == source) {
        setState(() => _questionFace = asker);
      }
    }

    try {
      final bridge = widget.bridge;
      final machineId = widget.machineId;
      if (botId != null) {
        for (final bot in await bridge.listBots(machineId)) {
          if (bot.id == botId) {
            apply((
              name: bot.name,
              bot: (seed: faceSeed(bot), picture: bot.icon),
            ));
            return;
          }
        }
      }
      if (agentId == null) return;
      for (final agent in await bridge.agentRows(machineId)) {
        if (agent.id == agentId) {
          apply((name: agent.name, bot: null));
          return;
        }
      }
    } catch (_) {
      if (_faceSource == source) _faceSource = null;
    }
  }

  Future<void> _pasteFiles(Future<List<ClipboardFile>> acquisition) async {
    final draft = _chat;
    final machine = widget.machineId;
    final chat = widget.chatId;
    final bridge = widget.bridge;
    bool current() =>
        mounted &&
        identical(draft, _chat) &&
        machine == widget.machineId &&
        chat == widget.chatId &&
        identical(bridge, widget.bridge) &&
        !draft.status.value.sending;
    try {
      for (final file in await acquisition) {
        if (!current()) return;
        final uploaded = await bridge.uploadAttachment(
          machine,
          chat,
          file.name,
          file.mime,
          file.bytes,
        );
        if (!current()) return;
        draft.addAttachment(uploaded);
      }
    } catch (error) {
      if (!current()) return;
      if (mounted && ModalRoute.of(context)?.isCurrent == true) {
        showPhoneBanner(
          context,
          error == attachmentProjectRequired
              ? attachmentProjectRequired
              : "Couldn't paste files.",
        );
      }
    }
  }

  Future<void> _showComposer({bool access = false}) async {
    final chat = _chat;
    await showComposerSheet(
      context,
      bridge: widget.bridge,
      machineId: widget.machineId,
      chatId: widget.chatId,
      onAttached: chat.addAttachment,
      onAttachSaved: chat.attachSavedFile,
      canRetireSaved: chat.canRetireSavedFile,
      onRetireSaved: chat.retireSavedFile,
      speed: _chat.speed.value,
      onSpeed: (value) => _chat.speed.value = value,
      initialAccess: access,
      botIds: widget.openingChat?.botIds ?? [?widget.botId],
      projectLabel: widget.projectTitle,
      isProjectLocked: () => chat.projectLocked,
      projectLockChanges: chat.projectLockChanges,
      onChangeProject: chat.changeProject,
    );
    if (mounted) {
      _loadGreetingHintIfEmpty(refresh: true);
      await _loadRuntime();
    }
  }

  void _loadEarlierNearTop() {
    if (!_scroll.hasClients) return;
    final position = _scroll.position;
    if (position.pixels >= position.maxScrollExtent - 240) {
      unawaited(_chat.loadEarlier());
    }
  }

  void _startedByChanged() {
    if (mounted) setState(() {});
  }

  api.BotInfo? _botNamed(String? id) =>
      id == null ? null : widget.bots.where((bot) => bot.id == id).firstOrNull;

  /// The bot that started this project chat.
  api.BotInfo? get _starter => _botNamed(_chat.startedBy.value);

  /// The bots added to this chat: one for a bot's own chat, more for a group.
  List<api.BotInfo> get _members => [
    for (final id in widget.openingChat?.botIds ?? [?widget.botId])
      ?_botNamed(id),
  ];

  /// The bot of a bot's own chat, not one a bot started in a project.
  api.BotInfo? get _ownBot {
    final members = _members;
    return _starter == null && members.length == 1 ? members.single : null;
  }

  void _start(String text) {
    _composer.value = TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
    _draftChanged();
    _composerFocus.requestFocus();
  }

  Future<void> _skipProject() async {
    try {
      await _chat.changeProject('');
    } on StaleAction {
      return;
    } catch (_) {
      if (mounted) showPhoneBanner(context, "Couldn't change the project.");
      return;
    }
    if (mounted) widget.onProjectChanged?.call();
  }

  void _draftChanged() {
    _editorEdits++;
    _chat.draftChanged(QuotedMessage(_composer.text, _quotes).toText());
  }

  void _addQuote(String text) {
    setState(() {
      _openQuote = _quotes.length;
      _quotes = [..._quotes, AnswerQuote(text)];
    });
    _draftChanged();
  }

  void _editQuote(int index, String note) {
    setState(
      () => _quotes = [
        for (var i = 0; i < _quotes.length; i++)
          if (i == index)
            AnswerQuote(_quotes[i].text, note: note)
          else
            _quotes[i],
      ],
    );
    _draftChanged();
  }

  void _removeLastQuote() {
    if (_quotes.isNotEmpty) _removeQuote(_quotes.length - 1);
  }

  void _removeQuote(int index) {
    setState(() {
      final opened = _openQuote;
      if (opened != null && opened >= index) _openQuote = null;
      _quotes = [..._quotes]..removeAt(index);
    });
    _draftChanged();
  }

  Future<void> _send() async {
    final text = QuotedMessage(_composer.text.trim(), _quotes).toText();
    if (!_chat.draftReady ||
        _chat.status.value.sending ||
        (!_chat.status.value.running && _chat.queue.value.sending != null) ||
        (text.isEmpty && _chat.attachments.value.isEmpty)) {
      return;
    }
    final edits = _editorEdits;
    final retry = _chat.hasUnconfirmedSend(text);
    final other = _chat.draftConflict.value;
    if (other != null && !retry) {
      await _reviewDraft(other);
      return;
    }
    final intent = widget.bridge.parseGoalCommand(text);
    if (intent != null) {
      final goal = await _chat.applyGoal(intent);
      if (!mounted) return;
      if (goal == null) {
        showPhoneBanner(context, "Couldn't open or change the goal.");
        return;
      }
      if (edits == _editorEdits) {
        _clearComposer();
        _chat.draftChanged('');
      }
      if (intent is api.GoalIntent_Show) {
        await showDialog<void>(
          context: context,
          builder: (context) => AlertDialog(
            title: const Text('Goal'),
            content: SingleChildScrollView(
              child: SelectableText(goal.value ?? 'No goal set'),
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context),
                child: const Text('Close'),
              ),
            ],
          ),
        );
      }
      return;
    }
    if (_chat.status.value.running && !retry) {
      if (_chat.enqueue(text)) {
        _clearComposer();
      } else {
        showPhoneBanner(context, 'Wait for the file removal to finish.');
      }
      return;
    }
    final chat = _chat;
    String? staleMessage;
    final outcome = await chat.send(
      text,
      onStale: (message) => staleMessage = message,
    );
    if (!mounted || !identical(chat, _chat)) return;
    if (outcome == null) {
      if (edits == _editorEdits) {
        showPhoneBanner(context, staleMessage ?? "Couldn't send.");
      }
    } else if (outcome.draftConsumed && edits == _editorEdits) {
      _clearComposer();
    }
  }

  void _clearComposer() {
    setState(() {
      _quotes = const [];
      _openQuote = null;
    });
    _composer.clear();
  }

  Future<void> _stop() async {
    if (_chat.status.value.stopping) return;
    final edits = _editorEdits;
    if (!await _chat.stop() && mounted && edits == _editorEdits) {
      showPhoneBanner(context, "Couldn't stop it.");
    }
  }

  @override
  void dispose() {
    _deviceShortcuts.removeListener(_bindingsChanged);
    _runtimeRetry?.cancel();
    unawaited(_greetingWatch?.cancel());
    _chat.status.removeListener(_loadGreetingHintIfEmpty);
    _chat.visibleIds.removeListener(_historyChanged);
    _chat.startedBy.removeListener(_startedByChanged);
    _chat.dispose();
    _composer.dispose();
    _composerFocus.dispose();
    _questionAnswer.dispose();
    _scroll.dispose();
    super.dispose();
  }

  Widget _transcript(double columnWidth) {
    return PhoneFocusRegion(
      reserved: _toolShortcuts,
      autofocus: true,
      scroll: _scroll,
      child: Opacity(
        opacity: widget.contentOpacity,
        child: ValueListenableBuilder<List<String>>(
          valueListenable: _chat.visibleIds,
          builder: (context, ids, _) {
            if (ids.isEmpty) {
              return ValueListenableBuilder<ChatStatus>(
                valueListenable: _chat.status,
                builder: (context, status, _) => status.loading
                    ? const Center(
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : Greeting(
                        hint: widget.greetingHint ?? _greetingHint,
                        bot: _ownBot,
                        project: widget.projectTitle,
                        onStart: _start,
                        onSkipProject: () => unawaited(_skipProject()),
                      ),
              );
            }
            final unread = _unreadAfter;
            final firstUnseen = unread == null
                ? -1
                : ids.indexWhere(
                    (id) =>
                        id.startsWith('m:') &&
                        (int.tryParse(id.substring(2)) ?? 0) > unread,
                  );
            final indices = {
              for (var i = 0; i < ids.length; i++) ids[i]: ids.length - 1 - i,
            };
            final compact =
                PhonePreferencesScope.maybeOf(context)?.value?.compact == true;
            // A chat with a bot reads like messaging: day lines, and times
            // on each run of messages. Other chats keep the transcript.
            final members = widget.openingChat?.botIds ?? [?widget.botId];
            final messaging = widget.ownerChatId == null &&
                _starter == null &&
                members.isNotEmpty;
            final group = members.length > 1;
            final own = group ? null : _ownBot;
            final times = messaging
                ? chatRowTimes(
                    ids,
                    you: (id) =>
                        _chat.activity(id) == null &&
                        _chat.rowNotifier(id)?.value is api.ChatRow_User,
                    timeOf: _chat.timeOf,
                    authorOf: group ? _chat.writerOf : null,
                    pauses: members.length == 1,
                    now: DateTime.now(),
                    newAt: firstUnseen,
                  )
                : null;
            // Short conversations start at the top; long ones follow the newest row.
            return Align(
              alignment: Alignment.topCenter,
              child: ConstrainedBox(
                constraints: BoxConstraints(maxWidth: columnWidth + 28),
                child: PhoneAppear(
                  milliseconds: 150,
                  offset: Offset.zero,
                  child: ListView.builder(
                    shrinkWrap: true,
                    reverse: true,
                    controller: _scroll,
                    padding: EdgeInsets.fromLTRB(14, compact ? 12 : 20, 14, 26),
                    itemCount: ids.length,
                    findChildIndexCallback: (key) =>
                        key is ValueKey<String> ? indices[key.value] : null,
                    itemBuilder: (context, index) {
                      final row = ids.length - 1 - index;
                      final id = ids[row];
                      final time = times?[row];
                      // A group's run shows the bot that wrote it.
                      final face = own ?? _botNamed(time?.author);
                      final head = time != null &&
                          time.head &&
                          (face != null || time.headClock != null);
                      final message = ChatRowView(
                        controller: _chat,
                        id: id,
                        onFork: widget.onFork,
                        onQuote: _addQuote,
                        onBotAsk: widget.onBotAsk,
                        questionAgentName: _questionFace?.name,
                        startedBy: _starter,
                        onOpenBot: widget.onOpenBot,
                        onOpenOutput: (job) =>
                            unawaited(_showWorkspace(job: job)),
                        machineLabel: widget.machineLabel,
                        askingBot: face?.id,
                        onOpenChat: widget.onOpenChat,
                        // A day line or a bot's head already spaces it.
                        gapAbove: row > 0 && time?.dayLine == null && !head,
                        previousId: row > 0 ? ids[row - 1] : null,
                      );
                      return PhoneAppear(
                        key: ValueKey(id),
                        animate: _chat.isLiveRow(id),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            if (time?.dayLine case final line?)
                              _dayLine(context, line),
                            if (row == firstUnseen) _newDivider(context),
                            if (head)
                              _botHead(
                                context,
                                face,
                                time.headClock,
                                spaced: row > 0 && time.dayLine == null,
                                named: group,
                              ),
                            message,
                            if (time?.foot case final foot?)
                              _timeFoot(context, foot),
                          ],
                        ),
                      );
                    },
                  ),
                ),
              ),
            );
          },
        ),
      ),
    );
  }

  Widget _draft() {
    return PhoneFocusRegion(
      reserved: _toolShortcuts,
      child: ListenableBuilder(
        listenable: Listenable.merge([
          _chat.queue,
          _chat.status,
          _chat.attachments,
          _chat.pendingQuestion,
        ]),
        builder: (context, _) {
          final queue = _chat.queue.value;
          final status = _chat.status.value;
          final files = _chat.attachments.value;
          final question = _chat.pendingQuestion.value;
          final preferences = PhonePreferencesScope.maybeOf(context)?.value;
          final opened = _openQuote;
          return Composer(
            text: _composer,
            focusNode: _composerFocus,
            onPasteFiles: _pasteFiles,
            pasteFiles: preferences?.pasteFiles ?? true,
            question: question == null || question.runId != status.runId
                ? null
                : QuestionCard(
                    key: ValueKey(question.id),
                    controller: _chat,
                    question: question,
                    answer: _questionAnswer,
                    draft: _composer,
                    onDraftChanged: _draftChanged,
                    composerFocus: _composerFocus,
                    face: _questionFace,
                  ),
            answer: _questionAnswer,
            hasAttachments: files.isNotEmpty,
            submissionReady: _chat.draftReady,
            quoteNote: opened == null
                ? null
                : QuoteNote(
                    key: ValueKey(opened),
                    quote: _quotes[opened],
                    onChanged: (note) => _editQuote(opened, note),
                    onDone: () => setState(() => _openQuote = null),
                    onRemove: () => _removeQuote(opened),
                  ),
            onBackspaceQuote: _quotes.isEmpty ? null : _removeLastQuote,
            quoteChips: _quotes.isEmpty
                ? null
                : SingleChildScrollView(
                    scrollDirection: Axis.horizontal,
                    child: Row(
                      spacing: 4,
                      children: [
                        for (var i = 0; i < _quotes.length; i++)
                          QuoteChip(
                            quote: _quotes[i],
                            onTap: () => setState(() => _openQuote = i),
                          ),
                      ],
                    ),
                  ),
            running: status.running,
            stopping: status.stopping,
            sending:
                status.sending || (!status.running && queue.sending != null),
            onChanged: (_) => _draftChanged(),
            onSend: () => unawaited(_send()),
            sendOnEnter:
                preferences?.sendShortcut == api.PhoneSendShortcut.enter,
            onStop: () => unawaited(_stop()),
            onOpenSheet: () => unawaited(_showComposer()),
            dictation: DictationButton(
              key: ValueKey('${widget.machineId}/${widget.chatId}'),
              bridge: widget.bridge,
              machineId: widget.machineId,
              chatId: widget.chatId,
              text: _composer,
              onChanged: (_) => _draftChanged(),
            ),
            accessLabel: switch (_runtime?.access) {
              final access? => widget.bridge.accessOption(access).title,
              null => '',
            },
            onAccess: () => unawaited(_showComposer(access: true)),
            attachments: files.isEmpty
                ? const SizedBox.shrink()
                : AttachedFiles(
                    files: files,
                    bridge: widget.bridge,
                    machineId: widget.machineId,
                    chatId: widget.chatId,
                    onRemove: (id) {
                      _chat.removeAttachment(id);
                    },
                  ),
          );
        },
      ),
    );
  }

  /// A project chat a bot started shows the bot's face, with where it is and
  /// the bot's name under the title; a bot's own chat is titled with its name;
  /// any other chat shows its project.
  ({String title, String? subtitle, List<api.BotInfo> bots}) _header() {
    if (_starter case final bot?) {
      final where = [
        ?widget.projectTitle,
        if (widget.title != bot.name) bot.name,
      ].join(' · ');
      return (title: widget.title, subtitle: where, bots: [bot]);
    }
    if (_ownBot case final bot?) {
      return (title: bot.name, subtitle: null, bots: [bot]);
    }
    final members = _members;
    return (
      title: widget.title,
      subtitle: members.length > 1 ? null : widget.projectTitle,
      bots: members.length > 1 ? members : const [],
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final preferences = PhonePreferencesScope.maybeOf(context)?.value;
    final columnWidth = preferences?.chatWidth == api.PhoneChatWidth.wide
        ? 1100.0
        : 840.0;
    final header = _header();
    return Scaffold(
      backgroundColor: colors.chatCanvas,
      body: CallbackShortcuts(
        bindings: {
          for (final shortcut in _toolShortcuts)
            shortcut: () => unawaited(_chat.cycleToolView()),
        },
        child: Focus(
          child: Column(
            children: [
              SafeArea(
                bottom: false,
                child: PhoneFocusRegion(
                  reserved: _toolShortcuts,
                  child: PhoneTopBar(
                    title: header.title,
                    subtitle: header.subtitle,
                    bots: header.bots,
                    onOpenBot: widget.onOpenBot,
                    onMenu: widget.onMenu,
                    onWorkspace: _showWorkspace,
                  ),
                ),
              ),
              Expanded(
                child: LayoutBuilder(
                  builder: (context, constraints) {
                    final maxQueue = math.max(
                      86.0,
                      constraints.maxHeight * .25,
                    );
                    final aboveDraft = math.max(
                      0.0,
                      constraints.maxHeight - Composer.minimumHeight(context),
                    );
                    return Column(
                      children: [
                        Expanded(child: _transcript(columnWidth)),
                        ConstrainedBox(
                          constraints: BoxConstraints(
                            maxWidth: columnWidth + 26,
                            maxHeight: constraints.maxHeight,
                          ),
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              ConstrainedBox(
                                constraints: BoxConstraints(
                                  maxHeight: aboveDraft,
                                ),
                                child: SingleChildScrollView(
                                  primary: false,
                                  child: Column(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      QueueRows(
                                        controller: _chat,
                                        maxHeight: maxQueue,
                                        onEditRefused: () => showPhoneBanner(
                                          context,
                                          "Couldn't change the queued message.",
                                        ),
                                      ),
                                      SubagentBar(
                                        key: ValueKey((
                                          widget.machineId,
                                          widget.chatId,
                                        )),
                                        bridge: widget.bridge,
                                        machineId: widget.machineId,
                                        ownerChatId:
                                            widget.ownerChatId ?? widget.chatId,
                                        viewingChatId: widget.ownerChatId == null
                                            ? null
                                            : widget.chatId,
                                        viewingName: widget.title,
                                        onMain: () =>
                                            Navigator.of(context).maybePop(),
                                        onPick: _openBarWorker,
                                      ),
                                    ],
                                  ),
                                ),
                              ),
                              ValueListenableBuilder<ChatStatus>(
                                valueListenable: _chat.status,
                                builder: (context, status, _) => status.reconnecting
                                    ? Text(
                                        'Reconnecting…',
                                        style: TextStyle(color: colors.textMuted),
                                      )
                                    : const SizedBox.shrink(),
                              ),
                              Flexible(child: _draft()),
                            ],
                          ),
                        ),
                      ],
                    );
                  },
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
