import 'dart:async';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../composer/choice_page.dart';
import '../composer/model_choice_sheet.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../sidebar/relative_time.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'settings_widgets.dart';

/// Settings › Memory: how agents remember (bots always have both), the memory
/// agent (its model and how it searches), then what it knows, each match
/// forgettable. Memory folders are the agents' own and are never shown here.
/// Every change saves at once.
class MemoryPage extends StatefulWidget {
  const MemoryPage({super.key, required this.bridge, required this.machineId});

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<MemoryPage> createState() => _MemoryPageState();
}

class _MemoryPageState extends State<MemoryPage> {
  late String? _machineId = widget.machineId;
  final _settings = SettingsRead<api.MemorySettingsView>();
  final _knows = SettingsRead<int>();
  final _models = SettingsRead<List<api.ProviderModels>>();
  final _embedModels = SettingsRead<List<api.EmbeddingModelRow>>();
  final _bots = SettingsRead<List<api.BotInfo>>();

  /// The chat what it knows is searched from: the newest one of yours.
  final _chat = SettingsRead<int?>();
  final _feedback = PhoneSettingsFeedback();
  bool _saving = false;
  bool _saved = false;
  Timer? _savedFade;

  /// Embeddings are on but no model is picked; nothing saves until one is.
  bool _wantEmbeddings = false;
  api.EmbeddingSetupView? _setup;
  bool _setupFailed = false;
  Timer? _setupPoll;

  /// Embed them: once the saved local model is ready, what it knows is
  /// embedded again, and how far it is read every few seconds until done.
  bool _embedWanted = false;
  int? _embedShare;
  Timer? _sharePoll;

  final _query = TextEditingController();
  String? _how;
  final _queryFocus = FocusNode();
  List<api.MemoryFact>? _found;
  Timer? _searchWait;
  int _searchRun = 0;

  /// The memory agent's answer to the last question sent, with the notes it
  /// cited, and whether it is still thinking.
  api.MemoryAgentAnswerView? _answer;
  bool _asking = false;

  @override
  void initState() {
    super.initState();
    _queryFocus.addListener(_changed);
    _load();
  }

  @override
  void didUpdateWidget(MemoryPage oldWidget) {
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
    _savedFade?.cancel();
    _setupPoll?.cancel();
    _sharePoll?.cancel();
    _searchWait?.cancel();
    _query.dispose();
    _queryFocus.dispose();
    _settings.cancel();
    _knows.cancel();
    _models.cancel();
    _embedModels.cancel();
    _bots.cancel();
    _chat.cancel();
    super.dispose();
  }

  void _load() {
    _settings.cancel(clear: true);
    _knows.cancel(clear: true);
    _models.cancel(clear: true);
    _embedModels.cancel(clear: true);
    _bots.cancel(clear: true);
    _chat.cancel(clear: true);
    _setupPoll?.cancel();
    _sharePoll?.cancel();
    _searchWait?.cancel();
    _searchRun++;
    _saving = false;
    _saved = false;
    _wantEmbeddings = false;
    _setup = null;
    _setupFailed = false;
    _embedWanted = false;
    _embedShare = null;
    _found = null;
    _answer = null;
    _asking = false;
    _query.clear();
    final id = _machineId;
    if (id == null) return;
    final bridge = widget.bridge;
    _settings.load(() => bridge.memorySettings(id), _changed);
    _knows.load(() => bridge.memoryKnowledgeCount(id), _changed);
    _models.load(() async => (await bridge.modelMenu(id)).accounts, _changed);
    _embedModels.load(() => bridge.embeddingModels(id), _changed);
    _bots.load(() => bridge.listBots(id), _changed);
    _chat.load(() async {
      final chats = [
        for (final group in await bridge.listChats(id)) ...group.chats,
      ];
      // A chat of yours sees what it knows about you; a bot's sees the bot's.
      final yours = chats.where((chat) => chat.botIds.isEmpty).toList();
      final pick = (yours.isEmpty ? chats : yours).toList()
        ..sort((a, b) => (b.updatedAt ?? 0).compareTo(a.updatedAt ?? 0));
      return pick.firstOrNull?.id;
    }, _changed);
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  /// Saves one change at once, then shows Saved for a moment. A change made
  /// elsewhere reloads the page; any other failure is one banner.
  Future<bool> _save(api.MemorySettingsView next) async {
    final id = _machineId;
    final previous = _settings.value;
    if (id == null || previous == null || _saving) return false;
    final bridge = widget.bridge;
    final finish = _feedback.begin(context);
    setState(() {
      _saving = true;
      _settings.value = next;
    });
    String? failure;
    try {
      await bridge.saveMemorySettings(id, next);
    } on MemorySaveUnconfirmed {
      failure = "Couldn't confirm the save.";
    } catch (error) {
      failure = error == 'memory_settings_conflict'
          ? 'These settings changed elsewhere.'
          : "Couldn't save memory settings.";
    }
    if (!mounted || bridge != widget.bridge || id != _machineId) return false;
    setState(() {
      _saving = false;
      if (failure != null) _settings.value = previous;
    });
    if (failure != null) {
      finish(failure);
      _settings.load(() => bridge.memorySettings(id), _changed);
      return false;
    }
    _savedFade?.cancel();
    setState(() => _saved = true);
    _savedFade = Timer(const Duration(milliseconds: 1600), () {
      if (mounted) setState(() => _saved = false);
    });
    await _settings.load(() => bridge.memorySettings(id), _changed);
    return true;
  }

  static const _keep = Object();

  api.MemorySettingsView _with(
    api.MemorySettingsView value, {
    bool? file,
    bool? agent,
    api.PhoneModelSelection? agentModel,
    Object? embedding = _keep,
  }) => api.MemorySettingsView(
    revision: value.revision,
    file: file ?? value.file,
    agent: agent ?? value.agent,
    agentModel: agentModel ?? value.agentModel,
    defaultModel: value.defaultModel,
    embedding: identical(embedding, _keep)
        ? value.embedding
        : embedding as String?,
  );

  api.EmbeddingModelRow? _picked(api.MemorySettingsView settings) =>
      (_embedModels.value ?? const <api.EmbeddingModelRow>[])
          .where((model) => model.id == settings.embedding)
          .firstOrNull;

  bool get _settingUp =>
      _setup != null && {'accepted', 'running'}.contains(_setup!.state);

  /// Turning embeddings on asks what to do with what it knows first: embed
  /// it, or start over with nothing learned.
  Future<void> _setEmbeddings(api.MemorySettingsView settings, bool on) async {
    if (!on || (_knows.value ?? 0) == 0) return _turnOn(settings, on);
    final choice = await _askEmbed(_knows.value!);
    if (choice == null || !mounted) return;
    if (choice == _Embed.startOver && !await _forgetAll()) return;
    _embedWanted = choice == _Embed.embed;
    final latest = _settings.value;
    if (latest != null && mounted) await _turnOn(latest, true);
  }

  /// On picks a provider's model when one is offered; a local one is never
  /// downloaded unasked.
  Future<void> _turnOn(api.MemorySettingsView settings, bool on) async {
    if (!on) {
      _setupPoll?.cancel();
      _sharePoll?.cancel();
      setState(() {
        _wantEmbeddings = false;
        _setup = null;
        _setupFailed = false;
        _embedWanted = false;
        _embedShare = null;
        if (_how == 'meaning') _how = null;
      });
      if (settings.embedding != null) {
        await _save(_with(settings, embedding: null));
      }
      _research();
      return;
    }
    final provider = (_embedModels.value ?? const <api.EmbeddingModelRow>[])
        .where((model) => !model.local)
        .firstOrNull;
    if (provider == null) {
      setState(() => _wantEmbeddings = true);
      return;
    }
    await _pickEmbedding(settings, provider);
  }

  Future<_Embed?> _askEmbed(int count) => showPhoneSheet<_Embed>(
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
              'Embed what it knows?',
              style: Theme.of(sheet).textTheme.titleMedium,
            ),
            const SizedBox(height: 8),
            Text(
              '${count == 1 ? '1 memory' : '$count memories'}. Embed them to '
              'search by meaning, or start over with nothing learned.',
            ),
            const SizedBox(height: 16),
            FilledButton(
              onPressed: () => Navigator.of(sheet).pop(_Embed.embed),
              style: FilledButton.styleFrom(
                minimumSize: const Size.fromHeight(44),
              ),
              child: const Text('Embed them'),
            ),
            const SizedBox(height: 8),
            OutlinedButton(
              onPressed: () => Navigator.of(sheet).pop(_Embed.startOver),
              style: OutlinedButton.styleFrom(
                minimumSize: const Size.fromHeight(44),
                foregroundColor: KantoColors.of(sheet).danger,
              ),
              child: const Text('Start over'),
            ),
          ],
        ),
      ),
    ),
  );

  /// Forgets everything it knows. False when it couldn't.
  Future<bool> _forgetAll() async {
    final id = _machineId;
    final chat = _chat.value;
    if (id == null) return false;
    if (chat == null) return true;
    final bridge = widget.bridge;
    final finish = _feedback.begin(context);
    try {
      await bridge.forgetAllMemories(id, chat);
    } catch (_) {
      finish("Couldn't forget what it knows.");
      return false;
    }
    if (!mounted || id != _machineId) return false;
    setState(() => _found = null);
    _knows.load(() => bridge.memoryKnowledgeCount(id), _changed);
    return true;
  }

  Future<void> _chooseEmbedding(api.MemorySettingsView settings) async {
    final models = _embedModels.value;
    if (models == null || _saving) return;
    api.EmbeddingModelRow? chosen;
    await showChoiceSheet<String>(
      context: context,
      title: 'Embedding model',
      items: [
        for (final model in models)
          ChoiceItem(
            value: model.id,
            label: model.label,
            detail: model.local ? 'Runs on this machine' : model.source,
          ),
      ],
      selected: settings.embedding,
      onPick: (value) async {
        chosen = models.firstWhere((model) => model.id == value);
      },
    );
    final model = chosen;
    if (model != null && mounted) await _pickEmbedding(settings, model);
  }

  /// Saves the model, then a local one downloads and embeds what it knows
  /// again. A provider's model embeds on its side.
  Future<void> _pickEmbedding(
    api.MemorySettingsView settings,
    api.EmbeddingModelRow model,
  ) async {
    final same = model.id == settings.embedding;
    if (same && (model.ready || _settingUp)) return;
    if (!same && !await _save(_with(settings, embedding: model.id))) return;
    if (!mounted) return;
    final knows = (_knows.value ?? 0) > 0;
    setState(() {
      _wantEmbeddings = false;
      _setupFailed = false;
      _setup = null;
      _embedWanted = model.local && (_embedWanted || knows);
    });
    if (model.local && !model.ready) {
      await _startSetup(model.id);
    } else {
      await _reembed();
    }
  }

  /// Embeds what it knows again with the saved, ready local model. Nothing
  /// to embed, or a rebuild that couldn't start, stays quiet.
  Future<void> _reembed() async {
    final id = _machineId;
    final saved = _settings.value;
    if (!_embedWanted || id == null || saved == null) return;
    _embedWanted = false;
    final bridge = widget.bridge;
    final int queued;
    try {
      queued = await bridge.reembedMemory(
        id,
        saved.revision,
        _chat.value ?? 0,
      );
    } catch (_) {
      return;
    }
    if (queued == 0 || !mounted || id != _machineId) return;
    setState(() => _embedShare = 0);
    _pollShare();
  }

  void _pollShare() {
    _sharePoll?.cancel();
    _sharePoll = Timer(const Duration(seconds: 3), () async {
      final id = _machineId;
      if (id == null || !mounted || _embedShare == null) return;
      final bridge = widget.bridge;
      int? share;
      try {
        share = await bridge.memoryEmbeddedShare(id, _chat.value ?? 0);
      } catch (_) {
        // A failed read ends the line rather than show a stale share.
        share = null;
      }
      if (!mounted || id != _machineId || _embedShare == null) return;
      setState(() => _embedShare = share);
      if (share != null) _pollShare();
    });
  }

  Future<void> _startSetup(String model) async {
    final id = _machineId;
    final saved = _settings.value;
    if (id == null || saved == null) return;
    final bridge = widget.bridge;
    try {
      final setup = await bridge.startEmbedding(id, saved.revision, model);
      if (!mounted || id != _machineId) return;
      setState(() => _setup = setup);
      _pollSetup();
    } catch (_) {
      if (mounted) setState(() => _setupFailed = true);
    }
  }

  void _pollSetup() {
    _setupPoll?.cancel();
    _setupPoll = Timer(const Duration(milliseconds: 1500), () async {
      final id = _machineId;
      final setup = _setup;
      if (id == null || setup == null || !mounted) return;
      final bridge = widget.bridge;
      api.EmbeddingSetupView next;
      try {
        next = await bridge.embeddingSetup(id, setup.operationId);
      } catch (_) {
        if (mounted && id == _machineId) _pollSetup();
        return;
      }
      if (!mounted || id != _machineId) return;
      setState(() {
        _setup = next;
        _setupFailed = next.state == 'failed' || next.state == 'unknown';
      });
      if (_settingUp) {
        _pollSetup();
      } else if (next.state == 'completed') {
        _embedModels.load(() => bridge.embeddingModels(id), _changed);
        unawaited(_reembed());
      }
    });
  }

  String _embeddingsMeta(api.MemorySettingsView settings, bool on) {
    final picked = _picked(settings);
    if (!on) return 'Off: searches memories by their words';
    if (picked == null) return 'Needs an embedding model';
    if (_setupFailed) return "Couldn't get the model ready";
    if (picked.local && !picked.ready) {
      return 'Searches by words until the model is downloaded';
    }
    if (_embedShare != null) return 'Embedding what it knows $_embedShare%';
    return 'Searches memories by meaning';
  }

  /// Keywords and Meaning (embeddings on) search as you type; the memory
  /// agent answers when you send.
  List<(String, String)> _hows(api.MemorySettingsView? settings) => [
    ('words', 'Keywords'),
    if (settings?.embedding != null) ('meaning', 'Meaning'),
    ('agent', 'Memory agent'),
  ];

  /// Meaning while embeddings are on, Keywords when not, until one is picked.
  String _searchHow(api.MemorySettingsView? settings) {
    final hows = _hows(settings);
    if (_how != null && hows.any((how) => how.$1 == _how)) return _how!;
    return settings?.embedding != null ? 'meaning' : 'words';
  }

  void _research() {
    _searchWait?.cancel();
    final run = ++_searchRun;
    final id = _machineId;
    final chat = _chat.value;
    final query = _query.text.trim();
    // A new question, or another way to search, drops the agent's answer.
    _answer = null;
    _asking = false;
    if (id == null ||
        chat == null ||
        query.isEmpty ||
        _searchHow(_settings.value) == 'agent') {
      setState(() => _found = null);
      return;
    }
    final meaning = _searchHow(_settings.value) == 'meaning';
    final bridge = widget.bridge;
    _searchWait = Timer(const Duration(milliseconds: 250), () async {
      try {
        final result = await bridge.searchMemory(
          id,
          chat,
          query,
          meaning: meaning,
        );
        if (!mounted || run != _searchRun) return;
        setState(() => _found = result.facts);
      } catch (_) {
        if (!mounted || run != _searchRun) return;
        setState(() => _found = null);
        _feedback.begin(context)("Couldn't search what it knows.");
      }
    });
  }

  /// Sends the question to the memory agent; Keywords and Meaning already
  /// show their matches.
  Future<void> _ask() async {
    final id = _machineId;
    final chat = _chat.value;
    final question = _query.text.trim();
    if (id == null ||
        chat == null ||
        question.isEmpty ||
        _asking ||
        _searchHow(_settings.value) != 'agent') {
      return;
    }
    final run = ++_searchRun;
    final bridge = widget.bridge;
    final finish = _feedback.begin(context);
    setState(() {
      _asking = true;
      _answer = null;
    });
    try {
      final answer = await bridge.askMemoryAgent(id, chat, question);
      if (!mounted || run != _searchRun) return;
      setState(() {
        _asking = false;
        _answer = answer;
      });
    } catch (_) {
      if (!mounted || run != _searchRun) return;
      setState(() => _asking = false);
      finish("Couldn't ask the memory agent.");
    }
  }

  Future<void> _pickHow(api.MemorySettingsView? settings) =>
      showChoiceSheet<String>(
        context: context,
        title: 'How to search',
        items: [
          for (final (value, label) in _hows(settings))
            ChoiceItem(value: value, label: label),
        ],
        selected: _searchHow(settings),
        onPick: (value) async {
          setState(() => _how = value);
          _research();
        },
      );

  Future<void> _forget(api.MemoryFact fact) async {
    final found = _found;
    if (found == null) return;
    await _forgetNote(
      fact.id,
      fact.version,
      drop: () => _found = [...found.where((item) => item.id != fact.id)],
      restore: () => _found = found,
    );
  }

  /// Forgets a note the memory agent cited, at the version it saw.
  Future<void> _forgetCited(api.MemoryAgentMatchRow cited) async {
    final answer = _answer;
    if (answer == null) return;
    await _forgetNote(
      cited.id,
      cited.version,
      drop: () => _answer = api.MemoryAgentAnswerView(
        answer: answer.answer,
        matches: [...answer.matches.where((item) => item.id != cited.id)],
      ),
      restore: () => _answer = answer,
    );
  }

  /// Drops the note from what is shown at once; puts it back with one banner
  /// when forgetting fails, unless another search has replaced it since.
  Future<void> _forgetNote(
    String note,
    int version, {
    required VoidCallback drop,
    required VoidCallback restore,
  }) async {
    final id = _machineId;
    final chat = _chat.value;
    if (id == null || chat == null) return;
    final run = _searchRun;
    final bridge = widget.bridge;
    final finish = _feedback.begin(context);
    setState(drop);
    try {
      await bridge.forgetMemory(id, chat, note, version);
    } catch (_) {
      if (!mounted || id != _machineId) return;
      if (run == _searchRun) setState(restore);
      finish("Couldn't forget it.");
      return;
    }
    if (!mounted || id != _machineId) return;
    _knows.load(() => bridge.memoryKnowledgeCount(id), _changed);
  }

  /// "About you" or a bot's name, then the folders, then when.
  String _factMeta(api.MemoryFact fact) {
    final scope = fact.scope;
    final whose = switch (scope) {
      'you' => 'About you',
      'project' => 'This project',
      'chat' => 'One chat',
      _ when scope.startsWith('bot:') =>
        (_bots.value ?? const <api.BotInfo>[])
                .where((bot) => bot.id == scope.substring(4))
                .firstOrNull
                ?.name ??
            'A removed bot',
      _ => 'About you',
    };
    final at = DateTime.tryParse(fact.updatedAt);
    final when = at == null
        ? ''
        : relativeTime(
            at.millisecondsSinceEpoch ~/ 1000,
            DateTime.now().millisecondsSinceEpoch ~/ 1000,
            ago: true,
          );
    return [
      [whose, ...fact.folder.split('/').where((part) => part.isNotEmpty)]
          .join(' › '),
      when,
    ].where((part) => part.isNotEmpty).join(' · ');
  }

  Future<void> _pickModel(api.MemorySettingsView value) async {
    final models = _models.value;
    if (models == null || _saving) return;
    await showModelChoiceSheet(
      context: context,
      models: models,
      selected: value.agentModel,
      onPick: (choice) async {
        unawaited(_save(_with(value, agentModel: choice)));
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final settings = _settings.value;
    final knows = _knows.value;
    final embeddingsOn =
        settings != null && (settings.embedding != null || _wantEmbeddings);
    final picked = settings == null ? null : _picked(settings);
    final modelLabel = settings == null
        ? null
        : modelChoiceLabel(_models.value ?? const [], settings.agentModel) ??
              (settings.agentModel == null
                  ? settings.defaultModel
                  : 'Saved model');
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: 'Memory',
      machinePicker: PhoneSettingsMachinePicker(
        bridge: widget.bridge,
        value: _machineId,
        referenceStyle: true,
        onChanged: _saving
            ? null
            : (id) => setState(() {
                _machineId = id;
                _load();
              }),
      ),
      children: [
        if (_machineId == null) const SettingsNote('No machine is chosen.'),
        if (settings != null) ...[
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'How agents remember',
            action: PhoneSavedMark(on: _saved),
            bottomSpacing: 0,
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Memory folder',
                  subtitle:
                      'The agent keeps its own memory.md and notes. '
                      'memory.md is sent every session',
                  iconWidget: const MockIcon('folder', size: 16),
                  trailing: PhoneSettingsSwitch(
                    value: settings.file,
                    onChanged: _saving
                        ? null
                        : (on) => _save(_with(settings, file: on)),
                  ),
                ),
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Memory agent',
                  subtitle:
                      'A second agent that reads every chat, learns, updates '
                      'and deletes memories, and adds what matters when needed',
                  iconWidget: const MockIcon('brain', size: 16),
                  trailing: PhoneSettingsSwitch(
                    value: settings.agent,
                    onChanged: _saving
                        ? null
                        : (on) => _save(_with(settings, agent: on)),
                  ),
                ),
              ],
            ),
          ),
          const Padding(
            padding: EdgeInsets.fromLTRB(2, 8, 2, 26),
            child: SettingsNote('Bots always have both.'),
          ),
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Memory agent',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Model',
                  iconWidget: const MockIcon('brain', size: 16),
                  trailing: _value(modelLabel ?? '', colors),
                  onTap: _models.value == null || _saving
                      ? null
                      : () => _pickModel(settings),
                ),
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Embeddings',
                  subtitle: _embeddingsMeta(settings, embeddingsOn),
                  iconWidget: const MockIcon('search', size: 16),
                  trailing: PhoneSettingsSwitch(
                    value: embeddingsOn,
                    onChanged: _saving || _embedModels.value == null
                        ? null
                        : (on) => _setEmbeddings(settings, on),
                  ),
                ),
                if (embeddingsOn)
                  PhoneSettingsTile(
                    referenceStyle: true,
                    title: 'Embedding model',
                    subtitle: switch (picked) {
                      null => null,
                      final model when model.local =>
                        _settingUp && !model.ready
                            ? switch (_setup?.downloadPercent) {
                                null => 'Downloading…',
                                final percent => 'Downloading $percent%',
                              }
                            : 'Runs on this machine',
                      final model => model.source,
                    },
                    iconWidget: const MockIcon('layers', size: 16),
                    trailing: _value(picked?.label ?? 'Choose', colors),
                    onTap: _saving ? null : () => _chooseEmbedding(settings),
                  ),
              ],
            ),
          ),
        ],
        if (knows != null)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'What it knows',
            count: knows > 0 ? knows : null,
            child: knows > 0
                ? Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      if (_chat.value != null) ..._search(settings, colors),
                    ],
                  )
                : Text(
                    'Nothing learned yet',
                    style: TextStyle(color: colors.textMuted, fontSize: 13),
                  ),
          ),
      ],
    );
  }

  Widget _value(String text, KantoColors colors) => Row(
    mainAxisSize: MainAxisSize.min,
    children: [
      ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 180),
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

  /// The question, how to search and a send button, like a small composer,
  /// then the matches (or the memory agent's answer). The tree itself is
  /// never listed.
  List<Widget> _search(api.MemorySettingsView? settings, KantoColors colors) {
    final how = _searchHow(settings);
    final agent = how == 'agent';
    final label = _hows(settings).firstWhere((option) => option.$1 == how).$2;
    final found = _found;
    final answer = _answer;
    final asked = _query.text.trim().isNotEmpty;
    final prompt = agent ? 'Ask the memory agent' : 'Search what it knows';
    final canSend = asked && !_asking;
    return [
      AnimatedContainer(
        duration: const Duration(milliseconds: 120),
        constraints: const BoxConstraints(minHeight: 44),
        padding: const EdgeInsets.fromLTRB(14, 6, 6, 6),
        decoration: BoxDecoration(
          color: colors.input,
          borderRadius: BorderRadius.circular(12),
          border: Border.all(
            color: _queryFocus.hasFocus ? colors.textSecondary : colors.border,
          ),
        ),
        child: Row(
          children: [
            Expanded(
              child: TextField(
                controller: _query,
                focusNode: _queryFocus,
                onChanged: (_) => _research(),
                onSubmitted: (_) => _ask(),
                textInputAction: agent
                    ? TextInputAction.send
                    : TextInputAction.search,
                autocorrect: false,
                style: TextStyle(color: colors.textPrimary, fontSize: 16),
                decoration: InputDecoration(
                  hintText: prompt,
                  hintStyle: TextStyle(color: colors.textMuted, fontSize: 16),
                  isCollapsed: true,
                  filled: false,
                  border: InputBorder.none,
                  contentPadding: const EdgeInsets.symmetric(vertical: 6),
                ),
              ),
            ),
            const SizedBox(width: 8),
            Semantics(
              button: true,
              label: 'How to search: $label',
              excludeSemantics: true,
              child: TextButton(
                onPressed: () => _pickHow(settings),
                style: TextButton.styleFrom(
                  foregroundColor: colors.textSecondary,
                  padding: const EdgeInsets.symmetric(horizontal: 10),
                  minimumSize: const Size(0, 30),
                ),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(label, style: const TextStyle(fontSize: 13)),
                    const SizedBox(width: 4),
                    MockIcon('chevron', size: 11, color: colors.textMuted),
                  ],
                ),
              ),
            ),
            const SizedBox(width: 8),
            Semantics(
              button: true,
              enabled: canSend,
              label: agent ? 'Ask' : 'Search',
              excludeSemantics: true,
              child: Tooltip(
                message: agent ? 'Ask' : 'Search',
                child: GestureDetector(
                  onTap: canSend ? (agent ? _ask : _research) : null,
                  child: Opacity(
                    opacity: canSend ? 1 : .35,
                    child: Container(
                      width: 30,
                      height: 30,
                      alignment: Alignment.center,
                      decoration: BoxDecoration(
                        color: colors.textPrimary,
                        shape: BoxShape.circle,
                      ),
                      child: MockIcon(
                        agent ? 'up' : 'search',
                        size: 15,
                        color: colors.canvas,
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
      const SizedBox(height: 10),
      if (_asking)
        ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 48),
          child: Padding(
            padding: const EdgeInsets.fromLTRB(16, 12, 16, 12),
            child: Row(
              children: [
                _Turning(child: MockIcon('loader', size: 14, color: colors.textMuted)),
                const SizedBox(width: 8),
                Flexible(
                  child: Text(
                    'Asking the memory agent',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(color: colors.textMuted, fontSize: 15),
                  ),
                ),
              ],
            ),
          ),
        )
      else if (agent && answer != null) ...[
        PhoneSettingsCard(
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 12, 16, 12),
              child: SelectableText(
                answer.answer,
                style: TextStyle(
                  color: colors.textPrimary,
                  fontSize: 15,
                  height: 1.45,
                ),
              ),
            ),
          ],
        ),
        if (answer.matches.isNotEmpty) ...[
          const SizedBox(height: 10),
          PhoneSettingsCard(
            children: [
              for (final cited in answer.matches)
                PhoneSettingsTile(
                  key: ValueKey('memory-cited-${cited.id}'),
                  referenceStyle: true,
                  title: cited.text,
                  trailing: IconButton(
                    tooltip: 'Forget',
                    onPressed: () => _forgetCited(cited),
                    icon: MockIcon('x', size: 14, color: colors.textMuted),
                  ),
                ),
            ],
          ),
        ],
      ]
      else if (!agent && asked && found != null)
        if (found.isEmpty)
          const PhoneEmptyLine('No matches')
        else
          PhoneSettingsCard(
            children: [
              for (final fact in found)
                PhoneSettingsTile(
                  key: ValueKey('memory-fact-${fact.id}'),
                  referenceStyle: true,
                  title: fact.text,
                  subtitle: _factMeta(fact),
                  trailing: IconButton(
                    tooltip: 'Forget',
                    onPressed: () => _forget(fact),
                    icon: MockIcon('x', size: 14, color: colors.textMuted),
                  ),
                ),
            ],
          ),
    ];
  }
}

/// Turns its child once every 0.9 s; still under reduced motion.
class _Turning extends StatefulWidget {
  const _Turning({required this.child});

  final Widget child;

  @override
  State<_Turning> createState() => _TurningState();
}

class _TurningState extends State<_Turning>
    with SingleTickerProviderStateMixin {
  late final AnimationController _turn = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 900),
  );

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (phoneReducedMotion(context)) {
      _turn.stop();
    } else if (!_turn.isAnimating) {
      _turn.repeat();
    }
  }

  @override
  void dispose() {
    _turn.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) =>
      RotationTransition(turns: _turn, child: widget.child);
}

enum _Embed { embed, startOver }
