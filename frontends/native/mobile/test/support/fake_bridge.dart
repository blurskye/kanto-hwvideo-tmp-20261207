import 'dart:typed_data';
import 'dart:convert';

import 'dart:async';

import 'package:kanto/src/bridge.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/model_overrides_page.dart'
    show modelRulesWith;

/// A bridge the test drives. Runs are fed through [runs]. Drafts follow the
/// runtime's rule: a save must name the current revision, or it is rejected.
class FakeBridge implements KantoBridge {
  FakeBridge({this.history, this.machines = const [], this.groups = const []});

  api.ChatHistory? history;
  final List<api.MachineSummary> machines;
  final List<api.ProjectGroup> groups;

  StreamController<api.RunUpdate> _runs = StreamController<api.RunUpdate>();

  /// The stream the latest watch reads. Tests add updates to it.
  StreamController<api.RunUpdate> get runs => _runs;

  final List<String> stoppedRuns = [];
  final List<({String askId, bool allow})> botAskAnswers = [];

  @override
  Future<void> answerBotAsk(String machineId, String askId, bool allow) async {
    botAskAnswers.add((askId: askId, allow: allow));
  }

  final List<
    ({String questionId, List<List<int>> selected, List<String> other})
  >
  answers = [];
  final List<({String text, int draftRevision})> sends = [];
  final List<int> watchAfter = [];
  final List<({String text, int expectedRevision})> saves = [];

  /// The next sends fail; each attempt is still recorded.
  int failSends = 0;

  /// Whether the runtime reports a send as one it already had.
  bool sendReconciles = false;

  /// The draft as the runtime holds it.
  int draftRevision = 0;
  String draftText = '';

  /// The next saves fail, whatever their revision.
  int failSaves = 0;

  int failInitializations = 0;
  int failPairedReads = 0;
  int pairedReads = 0;
  int failPairs = 0;
  api.MachineSummary? pairResult;
  final List<String> pairTickets = [];

  @override
  Future<void> initialize() async {
    if (failInitializations > 0) {
      failInitializations--;
      throw StateError('startup read detail');
    }
  }

  @override
  Future<List<api.MachineSummary>> pairedMachines() async {
    pairedReads++;
    if (failPairedReads > 0) {
      failPairedReads--;
      throw StateError('paired read detail');
    }
    return machines;
  }

  @override
  bool isPairingTicket(String ticket) => ticket == 'saved-ticket';

  @override
  Future<api.MachineSummary?> pairMachine(String ticket) async {
    pairTickets.add(ticket);
    if (failPairs > 0) {
      failPairs--;
      throw StateError('private pairing detail');
    }
    return pairResult ??
        (throw StateError('pairing is not used in these tests'));
  }

  @override
  Future<List<api.ProjectGroup>> listChats(String machineId) async => groups;

  @override
  Future<api.ChatSidebar> chatSidebar(
    String machineId, {
    String? after,
  }) async => api.ChatSidebar(revision: 0, groups: await listChats(machineId));

  @override
  Future<api.RememberedChatSummary?> rememberedChat(
    String machineId,
    int chatId,
  ) async {
    for (final group in groups) {
      for (final chat in group.chats) {
        if (chat.id == chatId) {
          return api.RememberedChatSummary(
            chat: chat,
            projectId: group.projectId,
          );
        }
      }
    }
    return null;
  }

  /// Each project chat's reads in turn; the last one repeats.
  final askedChats = <int, List<api.AskedChatView>>{};
  final askedChatReads = <int>[];

  @override
  Future<api.AskedChatView> askedProjectChat(
    String machineId,
    int chatId,
  ) async {
    askedChatReads.add(chatId);
    final views = askedChats[chatId];
    if (views == null || views.isEmpty) throw 'no chat';
    return views.length == 1 ? views.single : views.removeAt(0);
  }

  @override
  Future<int> placeChat(
    String machineId,
    int chatId,
    int anchorId,
    bool after,
    int revision,
  ) async => throw UnsupportedError('Chat placement not set up for this test');

  @override
  Future<int> createChat(String machineId, int? projectId) async => 2;

  /// The bot of each chat made with one.
  final List<String> createdBotChats = [];
  @override
  Future<int> createChatWithBot(String machineId, String botId) async {
    createdBotChats.add(botId);
    return 2;
  }

  final List<String> createdProjects = [];
  Object? createProjectError;
  @override
  Future<int> createProject(String machineId, String title) async {
    if (createProjectError case final error?) throw error;
    createdProjects.add(title);
    return 3;
  }

  List<api.BotInfo> bots = [];
  final List<String> deletedBots = [];
  final List<({int id, String? title, int lastMessageId})> chatEdits = [];
  final List<({int id, int? projectId, int? expectedProjectId})> chatMoves = [];
  final List<String?> sentBotIds = [];
  Uint8List? previewBytes;
  List<int> videoBytes = [1, 2, 3, 4];
  final List<BigInt> videoOffsets = [];

  @override
  Future<String> attachmentDirectory(String machineId, String id) async =>
      'video-directory';

  @override
  Future<List<api.BotInfo>> listBots(String machineId) async => bots;
  @override
  Future<bool> saveBot(String machineId, api.BotInfo bot) async {
    if (saveBotError case final error?) throw error;
    if (botSaveConflicts > 0) {
      botSaveConflicts--;
      return false;
    }
    final problem = _botEngineProblem(bot.engine);
    if (problem != null) throw problem;
    bots = [bot, ...bots.where((item) => item.id != bot.id)];
    savedBots.add(bot);
    return true;
  }

  final List<api.BotInfo> savedBots = [];

  /// Bot saves answer "changed elsewhere" this many times first.
  int botSaveConflicts = 0;
  Object? saveBotError;

  String? _botEngineProblem(api.BotEngine engine) => switch (engine) {
    api.BotEngine_Container(:final image) when image.trim().isEmpty =>
      'A container needs an image name.',
    api.BotEngine_VirtualMachine(:final cpus) when cpus < 1 || cpus > 16 =>
      'Use 1 to 16 CPUs.',
    api.BotEngine_VirtualMachine(:final memoryMb)
        when memoryMb < 512 || memoryMb > 65536 =>
      'Use 512 to 65536 MB of memory.',
    api.BotEngine_VirtualMachine(:final image)
        when image is api.BotVmImage_File && image.path.trim().isEmpty =>
      "Choose the virtual machine's disk image file.",
    api.BotEngine_Remote(:final host) when host.trim().isEmpty =>
      'A remote computer needs a host name.',
    api.BotEngine_Remote(port: 0) => 'A remote computer needs a port.',
    api.BotEngine_Remote(:final user) when user.trim().isEmpty =>
      'A remote computer needs a user name.',
    api.BotEngine_Remote(:final keySecret) when keySecret.trim().isEmpty =>
      'Choose the saved key for the remote computer.',
    _ => null,
  };

  List<api.ProjectChoice> botProjectsValue = const [];
  @override
  Future<List<api.ProjectChoice>> botProjects(String machineId) async =>
      botProjectsValue;

  Object? deleteBotError;
  @override
  Future<void> deleteBot(String machineId, String id) async {
    if (deleteBotError case final error?) throw error;
    deletedBots.add(id);
    bots = bots.where((bot) => bot.id != id).toList();
  }

  /// Deleted bots with whether the projects they made went too.
  final deletedBotProjects = <(String, bool)>[];
  @override
  Future<void> deleteBotWithProjects(
    String machineId,
    String id, {
    required bool deleteProjects,
  }) async {
    if (deleteBotError case final error?) throw error;
    deletedBotProjects.add((id, deleteProjects));
    deletedBots.add(id);
    bots = bots.where((bot) => bot.id != id).toList();
  }

  /// Chats each bot started, newest first; pages of [botStartedPageSize].
  Map<String, List<api.BotStartedChatRow>> botStartedChatsValue = const {};
  int botStartedPageSize = 30;
  final botStartedReads = <(String, int?)>[];
  @override
  Future<api.BotStartedChatsPage> botStartedChats(
    String machineId,
    String id, {
    int? before,
  }) async {
    botStartedReads.add((id, before));
    final all = <api.BotStartedChatRow>[
      for (final chat
          in botStartedChatsValue[id] ?? const <api.BotStartedChatRow>[])
        if (before == null || chat.chatId < before) chat,
    ];
    final page = all.take(botStartedPageSize).toList();
    return api.BotStartedChatsPage(
      chats: page,
      nextBefore: all.length > page.length ? page.last.chatId : null,
    );
  }

  api.BotBelongingsView botBelongingsValue = const api.BotBelongingsView(
    schedules: 0,
    channels: 0,
    secrets: 0,
    projects: 0,
  );
  @override
  Future<api.BotBelongingsView> botBelongings(
    String machineId,
    String id,
  ) async => botBelongingsValue;

  /// Hooks scoped to each bot, by bot id.
  Map<String, int> botHookCountValue = const {};
  @override
  Future<int> botHookCount(String machineId, String id) async =>
      botHookCountValue[id] ?? 0;

  /// The projects each bot made, by bot id.
  Map<String, List<String>> botMadeValue = const {};
  @override
  Future<List<String>> botMadeProjects(String machineId, String id) async =>
      botMadeValue[id] ?? const [];

  @override
  Future<List<String>> addChatBot(
    String machineId,
    int chatId,
    String botId,
  ) async => [botId];

  /// What the bot and group rows show under their names.
  List<api.LatestWords> latest = [];
  @override
  Future<List<api.LatestWords>> latestWords(
    String machineId,
    List<int> groupChats,
  ) async => latest;

  api.AttentionFeed attention = const api.AttentionFeed(rows: [], count: 0);
  @override
  Future<api.AttentionFeed> attentionList(String machineId) async => attention;

  /// Details by machine; a machine without any fails to load.
  final machineDetailsValue = <String, api.MachineDetails>{};

  @override
  Future<api.MachineDetails> machineDetails(String machineId) async =>
      machineDetailsValue[machineId] ??
      (throw StateError('No details for $machineId'));

  /// The machine's event stream. Tests add updates to it.
  final machineUpdates = StreamController<api.MachineUpdate>.broadcast();
  @override
  Stream<api.MachineUpdate> watchMachine(String machineId) =>
      machineUpdates.stream;

  final seenChats = <(String, int, int)>[];
  String? greetingHintValue;
  @override
  Future<String?> greetingHint(String machineId, int chatId) async =>
      greetingHintValue;

  @override
  Future<void> markChatSeen(String machineId, int chatId, int through) async {
    seenChats.add((machineId, chatId, through));
  }

  @override
  Future<api.ChatEditSnapshot> chatEditSnapshot(
    String machineId,
    int chatId,
  ) async {
    for (final group in groups) {
      for (final chat in group.chats) {
        if (chat.id == chatId) {
          return api.ChatEditSnapshot(
            title: chat.title,
            projectId: group.projectId,
            projectTitle: group.projectId == null ? null : group.title,
            lastMessageId: chat.lastMessageId ?? 0,
          );
        }
      }
    }
    throw StateError('No chat $chatId');
  }

  @override
  Future<bool> editChat(
    String machineId,
    int chatId,
    String expectedTitle,
    int? projectId,
    String? title,
    int lastMessageId,
  ) async {
    chatEdits.add((id: chatId, title: title, lastMessageId: lastMessageId));
    return true;
  }

  @override
  Future<void> moveChat(
    String machineId,
    int chatId,
    int? projectId,
    int? expectedProjectId,
  ) async {
    chatMoves.add((
      id: chatId,
      projectId: projectId,
      expectedProjectId: expectedProjectId,
    ));
  }

  @override
  Future<api.ChatSummary> forkChat(
    String machineId,
    int chatId,
    int messageId,
  ) async =>
      const api.ChatSummary(id: 22, title: 'Fork', botIds: [], unread: 0);
  @override
  Future<Uint8List?> attachmentPreview(
    String machineId,
    String id,
    bool expanded,
  ) async => previewBytes;

  @override
  api.GoalIntent? parseGoalCommand(String text) => null;

  @override
  Future<api.ChatGoal> applyChatGoal(
    String machineId,
    int chatId,
    api.GoalIntent intent, {
    int? expectedRevision,
  }) async => throw UnsupportedError('Chat goal not set up for this test');

  @override
  Future<api.ChatHistory> openChat(String machineId, int chatId) async =>
      history ??
      const api.ChatHistory(
        writers: [],
        times: [],
        rows: [],
        nextBefore: null,
        activeRun: null,
      );

  List<api.PhoneUsageAccount> resumeAccounts = [];
  api.PhoneUsageLimit? usageRead;
  api.PhoneUsageLimit? usageWrite;
  api.PhoneUsageLimit? usageResume;
  final resetRequests = <(String, int, String, bool)>[];
  final resumeRequests = <(String, int, String, String)>[];

  @override
  Future<api.PhoneUsageLimit> readChatUsageLimit(
    String machineId,
    int chatId,
    String runId,
  ) async => usageRead ?? (throw StateError('No usage limit'));

  @override
  Future<api.PhoneUsageLimit> setChatResumeAtReset(
    String machineId,
    int chatId,
    String runId,
    bool on,
  ) async {
    resetRequests.add((machineId, chatId, runId, on));
    return usageWrite ?? (throw StateError('Resume at reset rejected'));
  }

  @override
  Future<List<api.PhoneUsageAccount>> chatUsageAccounts(
    String machineId,
    int chatId,
    String runId,
  ) async => resumeAccounts;

  @override
  Future<api.PhoneUsageLimit> resumeChatOnAccount(
    String machineId,
    int chatId,
    String runId,
    String accountId,
  ) async {
    resumeRequests.add((machineId, chatId, runId, accountId));
    return usageResume ?? (throw StateError('Resume rejected'));
  }

  @override
  Future<api.EarlierRows> earlierRows(
    String machineId,
    int chatId,
    int before,
  ) async =>
      const api.EarlierRows(writers: [], times: [], rows: [], nextBefore: null);

  @override
  Future<api.DraftState> loadDraft(String machineId, int chatId) async =>
      api.DraftState(text: draftText, revision: draftRevision);

  @override
  Future<api.DraftState> saveDraft(
    String machineId,
    int chatId,
    int expectedRevision,
    String text,
  ) async {
    saves.add((text: text, expectedRevision: expectedRevision));
    if (failSaves > 0) {
      failSaves--;
      throw StateError('the draft revision moved');
    }
    if (expectedRevision != draftRevision) {
      throw StateError('the draft revision moved');
    }
    draftRevision++;
    draftText = text;
    return api.DraftState(text: text, revision: draftRevision);
  }

  /// The attachment ids each send carried, in send order.
  final List<List<String>> sentAttachments = [];
  final List<String> sentSpeeds = [];
  Completer<void>? sendGate;

  @override
  Future<api.SendOutcome> sendMessage(
    String machineId,
    int chatId,
    String text,
    int draftRevision,
    List<String> attachmentIds,
    String speed, {
    String? botId,
    bool readOnly = false,
  }) async {
    if (readOnly) throw api.ChatSendFailure.notObserved;
    sentBotIds.add(botId);
    sends.add((text: text, draftRevision: draftRevision));
    sentAttachments.add(attachmentIds);
    sentSpeeds.add(speed);
    await sendGate?.future;
    if (failSends > 0) {
      failSends--;
      throw StateError('the runtime did not confirm the message');
    }
    // Taking the text out of the draft is the submission's effect.
    this.draftRevision++;
    draftText = '';
    return api.SendOutcome(
      runId: 'run-sent',
      userMessageId: sends.length,
      draftRevision: this.draftRevision,
      draftConsumed: true,
      reconciled: sendReconciles,
    );
  }

  final queuedSends = <String>[];
  final steers = <String>[];
  final steerTargets = <({String runId, String clientId})>[];
  bool steerReplies = true;

  @override
  Future<api.SendOutcome> sendQueuedMessage(
    String machineId,
    int chatId,
    String text,
    List<String> attachmentIds,
    String speed,
    String clientId, {
    String? botId,
  }) async {
    queuedSends.add(text);
    return api.SendOutcome(
      runId: 'queued-$clientId',
      userMessageId: sends.length + queuedSends.length,
      draftRevision: draftRevision,
      draftConsumed: false,
      reconciled: false,
    );
  }

  @override
  Future<String> retryFailedTurn(
    String machineId,
    String request, {
    required bool readOnly,
  }) async => throw UnsupportedError('Retry not set up for this test');

  @override
  Future<void> steerChat(
    String machineId,
    int chatId,
    String runId,
    String text,
    List<String> attachmentIds,
    String clientId,
  ) async {
    steers.add(text);
    steerTargets.add((runId: runId, clientId: clientId));
    if (!steerReplies) throw StateError('The steering reply was lost');
  }

  @override
  Future<void> answerQuestion(
    String machineId,
    int chatId,
    String questionId,
    List<List<int>> selected,
    List<String> other,
  ) async {
    answers.add((questionId: questionId, selected: selected, other: other));
  }

  final dismissedQuestions = <(String, String, String)>[];

  @override
  Future<bool> dismissQuestion(
    String machineId,
    String runId,
    String questionId,
  ) async {
    dismissedQuestions.add((machineId, runId, questionId));
    return true;
  }

  @override
  Future<void> stopRun(String machineId, String runId) async {
    stoppedRuns.add(runId);
  }

  @override
  Stream<api.RunUpdate> watchRun(
    String machineId,
    int chatId,
    String runId,
    int afterSequence,
  ) {
    watchAfter.add(afterSequence);
    _runs = StreamController<api.RunUpdate>();
    return _runs.stream;
  }

  /// The composer's choices and the chat's runtime, as the runtime reports them.
  List<api.AgentChoice> agentChoices = const [];
  List<api.ProviderModels> modelChoices = const [];
  List<api.ProjectChoice> projectChoices = const [];
  api.ChatRuntime? runtime;
  final List<
    ({String agentId, String modelId, String effort, bool modelChanged})
  >
  runtimeSaves = [];
  @override
  final List<api.AccessOption> accessOptions = const [
    api.AccessOption(
      choice: api.AccessChoice.readOnly,
      value: 'read_only',
      title: 'Read only',
      hint: 'Reads the project. Can’t change anything.',
      short: 'Read only',
    ),
    api.AccessOption(
      choice: api.AccessChoice.workspaceWrite,
      value: 'workspace_write',
      title: 'Workspace write',
      hint: 'Edits project files. Approved network access is separate.',
      short: 'Project edits',
    ),
    api.AccessOption(
      choice: api.AccessChoice.autoReview,
      value: 'auto_review',
      title: 'Auto-review',
      hint:
          'Works anywhere on this computer. A reviewer agent blocks risky commands.',
      short: 'Reviewed',
    ),
    api.AccessOption(
      choice: api.AccessChoice.fullAccess,
      value: 'full_access',
      title: 'Full access',
      hint: 'Works anywhere on this computer. Nothing is checked.',
      short: 'Anywhere',
    ),
  ];
  final List<api.AccessChoice> accessSaves = [];

  api.PhoneSubagentBar subagentBar = const api.PhoneSubagentBar(
    label: '',
    agents: [],
  );
  @override
  Future<api.PhoneSubagentBar> phoneSubagentBar(
    String machineId,
    int chatId,
    int? viewingWorkerChat,
  ) async => subagentBar;
  final List<String> projectOpens = [];

  @override
  Future<List<api.AgentChoice>> agents(String machineId) async => agentChoices;

  @override
  Future<api.ModelMenu> modelMenu(String machineId) async =>
      api.ModelMenu(accounts: modelChoices, unavailableProviders: const []);

  @override
  Future<api.ChatRuntime?> chatRuntime(String machineId, int chatId) async =>
      runtime;

  /// The page a settings load returns. Tests set it before opening the page.

  @override
  Future<void> saveChatRuntime(
    String machineId,
    int chatId, {
    required String agentId,
    required String providerId,
    required String modelId,
    required String effort,
    api.PhoneModelSelection? modelSelection,
  }) async {
    runtimeSaves.add((
      agentId: agentId,
      modelId: modelId,
      effort: effort,
      modelChanged: modelSelection != null,
    ));
    runtime = api.ChatRuntime(
      agentId: agentId,
      providerId: providerId,
      modelId: modelId,
      effort: effort,
      modelSelection: modelSelection ?? runtime?.modelSelection,
      access: runtime?.access ?? api.AccessChoice.workspaceWrite,
      project: runtime?.project,
    );
  }

  @override
  Future<void> saveChatAccess(
    String machineId,
    int chatId,
    api.AccessChoice access,
  ) async {
    accessSaves.add(access);
    final current = runtime;
    if (current != null) {
      runtime = api.ChatRuntime(
        agentId: current.agentId,
        providerId: current.providerId,
        modelId: current.modelId,
        modelSelection: current.modelSelection,
        effort: current.effort,
        access: access,
        project: current.project,
      );
    }
  }

  @override
  Future<List<api.ProjectChoice>> projects(String machineId) async =>
      projectChoices;

  final List<({int projectId, String expectedTitle, String title})>
  projectRenames = [];
  Object? projectRenameError;
  @override
  Future<api.ProjectChoice> renameProject(
    String machineId, {
    required int projectId,
    required String directoryId,
    required String expectedTitle,
    required String title,
  }) async {
    if (projectRenameError case final error?) throw error;
    projectRenames.add((
      projectId: projectId,
      expectedTitle: expectedTitle,
      title: title,
    ));
    final index = projectChoices.indexWhere(
      (item) => item.projectId == projectId,
    );
    final old = projectChoices[index];
    final renamed = api.ProjectChoice(
      value: old.value,
      label: title,
      projectId: old.projectId,
      directoryId: old.directoryId,
      path: old.path,
      madeBy: old.madeBy,
    );
    projectChoices = [...projectChoices]..[index] = renamed;
    return renamed;
  }

  final projectMoves = <({int projectId, String expectedPath, String path})>[];
  Object? projectMoveError;
  @override
  Future<api.ProjectChoice> relocateProject(
    String machineId, {
    required int projectId,
    required String directoryId,
    required String expectedPath,
    required String path,
  }) async {
    if (projectMoveError case final error?) throw error;
    projectMoves.add((
      projectId: projectId,
      expectedPath: expectedPath,
      path: path,
    ));
    final index = projectChoices.indexWhere(
      (item) => item.projectId == projectId,
    );
    final old = index < 0 ? null : projectChoices[index];
    final moved = api.ProjectChoice(
      value: old?.value ?? directoryId,
      label: old?.label ?? '',
      projectId: projectId,
      directoryId: directoryId,
      path: path,
      madeBy: old?.madeBy,
    );
    if (index >= 0) projectChoices = [...projectChoices]..[index] = moved;
    return moved;
  }

  api.ProjectToolCountsView projectToolCountsValue =
      const api.ProjectToolCountsView(
        hooks: 0,
        skills: 0,
        skillsTruncated: false,
      );
  @override
  Future<api.ProjectToolCountsView> projectToolCounts(
    String machineId, {
    required int projectId,
    required String directoryId,
  }) async => projectToolCountsValue;

  /// Your secrets given to each project directory, by secret id.
  Map<String, Set<String>> projectSecretGrants = {};
  final secretGrantChanges = <(String, String, bool)>[];
  Object? secretGrantError;
  @override
  Future<void> setProjectSecretGrant(
    String machineId, {
    required api.SecretRow secret,
    required int projectId,
    required String directoryId,
    required bool granted,
  }) async {
    if (secretGrantError case final error?) throw error;
    secretGrantChanges.add((secret.id, directoryId, granted));
    final given = {...?projectSecretGrants[directoryId]};
    granted ? given.add(secret.id) : given.remove(secret.id);
    projectSecretGrants = {...projectSecretGrants, directoryId: given};
  }

  final List<int> forgottenProjects = [];
  Object? forgetProjectError;
  @override
  Future<void> forgetProject(
    String machineId, {
    required int projectId,
    required String directoryId,
  }) async {
    if (forgetProjectError case final error?) throw error;
    forgottenProjects.add(projectId);
    projectChoices = [
      for (final item in projectChoices)
        if (item.projectId != projectId) item,
    ];
  }

  @override
  Future<api.ProjectChoice?> openProject(
    String machineId,
    int chatId,
    String value,
  ) async {
    projectOpens.add(value);
    final project = value.isEmpty
        ? null
        : projectChoices.firstWhere((item) => item.value == value);
    if (runtime case final current?) {
      runtime = api.ChatRuntime(
        agentId: current.agentId,
        providerId: current.providerId,
        modelId: current.modelId,
        modelSelection: current.modelSelection,
        effort: current.effort,
        access: current.access,
        project: project,
      );
    }
    return project;
  }

  /// What the sheet footer and the workspace panel read.
  api.ContextUsage? contextUsageValue;
  bool? workspaceReadyValue;
  api.ProjectChoice? chatProjectValue;
  api.DeviceProfileInfo? deviceProfileValue;
  api.AccountStatus? accountValue;
  String? accountError;
  final List<({String machineId, String? currentPassword, String password})>
  ownerPasswordSaves = [];
  String? ownerPasswordError;
  api.AccountsPage? accountsPageValue;
  List<api.UsageRangeChoice> usageRangesValue = [
    api.UsageRangeChoice(days: 1, label: 'Last 24 hours'),
    api.UsageRangeChoice(days: 7, label: 'Last 7 days'),
    api.UsageRangeChoice(days: 30, label: 'Last 30 days'),
  ];
  api.UsageSummary? usageSummaryValue;
  final List<int> usageSummaryDays = [];
  List<api.UsageAccountRow> usageAccountsValue = [];
  api.DashboardAccounts dashboardAccountsValue = const api.DashboardAccounts(
    connected: false,
    accounts: [],
  );
  List<api.UsedDay> usedDaysValue = [];
  List<api.PhoneUsedReset> resetHistoryValue = [];
  final resetHistoryReads = <String>[];
  api.PhoneResetOutcome resetOutcome = api.PhoneResetOutcome.used;
  bool useResetFails = false;
  final resetUses =
      <({String machineId, String accountId, String operationId})>[];
  final List<({String machineId, List<int> starts, int now, int offset})>
  usedDaysCalls = [];
  final List<({String id, int revision, String occurrenceId, bool run})>
  occurrenceDecisions = [];
  api.MemorySettingsView? memorySettingsValue;
  int memoryKnowledgeCountValue = 0;
  List<api.DeviceRow> pairedDevicesValue = [];
  api.PairingOfferView? pairingOfferValue;
  final List<String> defaultChanges = [];
  final List<String> forgotten = [];
  final List<String> revokedDevices = [];
  api.DiagnosticsView? diagnosticsValue;
  List<api.PhoneExtensionView> extensionsValue = [];
  List<api.PhoneMcpServer> mcpValue = [];
  List<api.ConnectorRow> connectorsValue = [];
  List<api.SecretRow> secretsValue = [];
  List<api.SavedFileRow> savedFilesValue = [];
  @override
  Future<api.SavedFilePage> savedFiles(
    String machineId,
    String directoryId,
    String? after,
  ) async => api.SavedFilePage(directoryId: directoryId, rows: savedFilesValue);

  @override
  Future<api.AttachmentInfo> attachSavedFile(
    String machineId,
    int chatId,
    int expectedRevision,
    String directoryId,
    String id, {
    required bool copyToChat,
  }) async => throw UnsupportedError('Saved attach not set up for this test');

  @override
  Future<String> retireSavedFile(
    String machineId,
    String directoryId,
    String id,
  ) async =>
      throw UnsupportedError('Saved retirement not set up for this test');

  @override
  Future<Uint8List?> savedFilePreview(
    String machineId,
    String directoryId,
    String id,
    bool expanded,
  ) async => throw UnsupportedError('Saved preview not set up for this test');

  @override
  Future<api.AttachmentChunk> savedFileChunk(
    String machineId,
    String directoryId,
    String id,
    BigInt offset,
  ) async {
    if (directoryId == 'video-directory') {
      videoOffsets.add(offset);
      final start = offset.toInt();
      return api.AttachmentChunk(
        bytes: Uint8List.fromList(videoBytes.skip(start).take(2).toList()),
        total: BigInt.from(videoBytes.length),
      );
    }
    throw UnsupportedError('Saved read not set up for this test');
  }

  List<api.ScheduleRow> schedulesValue = [];
  List<api.PhoneSkillCopy> skillsValue = [];
  final List<({String id, int revision, bool paused})> pauseChanges = [];
  final List<String> removedSchedules = [];
  final List<({String name, bool enabled})> skillChanges = [];
  int diagnosticsCalls = 0;
  List<api.PoolRow> poolsValue = [];
  List<api.AgentRow> agentsValue = [];

  /// The machine's built-in tools; each mock row is named by its first.
  List<String> toolsValue = [
    'command_run',
    'file_patch',
    'web_search',
    'browser',
    'subagent_start',
    'todo_write',
  ];
  late List<api.ToolRuleRow> toolRulesValue = [
    for (final tool in toolsValue) _defaultToolRow(tool),
  ];
  List<api.ToolRuleChoice> toolRuleChoicesValue = [];
  Future<void> Function()? onSaveToolRule;
  String? toolRuleError;

  /// Why the machine refuses the next limit list, if it does.
  String? toolRuleInvalid;
  int toolPolicyRevision = 0;
  final List<({String tool, api.PhoneToolRuleChange change})> toolRuleChanges =
      [];
  api.ModelRulesPage modelRulesValue = _defaultModelRules();
  Future<void> Function()? onSaveModelRule;
  String? modelRuleError;
  final modelRuleSaves =
      <({api.ModelRuleScope scope, api.PhoneModelRule rule})>[];
  List<api.ProviderChoice> apiKeyProvidersValue = [];
  String? accountActionError;
  int _providerOperationIds = 0;
  final List<
    ({
      String machineId,
      String providerId,
      String accountId,
      String label,
      bool enabled,
      int revision,
    })
  >
  accountChanges = [];
  final List<
    ({String machineId, String providerId, String label, String credential})
  >
  connections = [];
  final List<({String machineId, String providerId, String accountId})>
  removals = [];
  api.DevicePreferences devicePreferencesValue = api.DevicePreferences(
    showStats: false,
    showContextInjection: false,
    theme: api.PhoneTheme.system,
    scale: 100,
    codeSize: 12,
    motion: api.PhoneMotion.system,
    toolCalls: api.PhoneToolCallView.minimal,
    thinking: api.PhoneThinkingView.full,
    expandReasoning: false,
    confirmDelete: true,
    chatWidth: api.PhoneChatWidth.reading,
    codemodeCalls: api.PhoneCodemodeCallView.tools,
    sendShortcut: api.PhoneSendShortcut.controlEnter,
    clipboardCopy: true,
    startupDestination: api.PhoneStartupDestination.lastChat,
  );
  final List<({String name, String? avatar})> deviceProfileSaves = [];
  final List<api.DevicePreferences> devicePreferencesSaves = [];

  /// What a profile save throws, if anything.
  Object? deviceProfileSaveError;
  bool devicePreferencesSaveFails = false;

  @override
  Future<api.ContextUsage?> contextUsage(String machineId, int chatId) async =>
      contextUsageValue;

  @override
  Future<String?> savedFilesDirectory(String machineId, int chatId) async {
    if (projectOpens.isEmpty) {
      return (chatProjectValue ?? runtime?.project)?.directoryId;
    }
    for (final project in projectChoices) {
      if (project.value == projectOpens.last) return project.directoryId;
    }
    return null;
  }

  @override
  Future<bool> workspaceReady(String machineId, int chatId) async =>
      workspaceReadyValue ??
      (runtime?.project?.directoryId != null ||
          groups.any(
            (group) =>
                group.projectId != null &&
                group.chats.any((chat) => chat.id == chatId),
          ));

  @override
  Future<api.ProjectChoice?> chatProject(String machineId, int chatId) async =>
      chatProjectValue ?? runtime?.project;

  @override
  Future<api.DeviceProfileInfo?> deviceProfile() async => deviceProfileValue;

  @override
  Future<api.DeviceProfileInfo> saveDeviceProfile({
    required String name,
    String? avatar,
  }) async {
    if (deviceProfileSaveError case final error?) throw error;
    deviceProfileSaves.add((name: name, avatar: avatar));
    return deviceProfileValue = api.DeviceProfileInfo(
      name: name,
      pending: 0,
      avatar: avatar,
    );
  }

  @override
  Future<api.AccountStatus> accountStatus(String machineId) async {
    final error = accountError;
    if (error != null) throw StateError(error);
    return accountValue ??
        api.AccountStatus(username: null, hasPassword: false);
  }

  @override
  Future<void> saveOwnerPassword({
    required String machineId,
    String? currentPassword,
    required String password,
    required String repeat,
  }) async {
    final error = ownerPasswordError;
    if (error != null) throw StateError(error);
    ownerPasswordSaves.add((
      machineId: machineId,
      currentPassword: currentPassword,
      password: password,
    ));
  }

  @override
  Future<String> notificationPage(String machineId, BigInt? after) async =>
      jsonEncode({
        'runtime_id': machineId,
        'baseline': 0,
        'next': after?.toInt() ?? 0,
        'more': false,
        'events': [],
      });

  @override
  Future<String> shortcutSettings() async =>
      jsonEncode({'overrides': shortcutOverrides, 'rows': shortcutRows});

  Map<String, dynamic> shortcutOverrides = {};
  final List<Map<String, dynamic>> shortcutRows = [
    for (final spec in [
      ('app.commands.open', 'Open commands', 'Ctrl+Shift+P'),
      ('app.chat.new', 'New chat', 'Ctrl+Shift+O'),
      ('app.sidebar.toggle', 'Toggle sidebar', 'Ctrl+B'),
      ('app.settings.open', 'Settings', 'Ctrl+,'),
      ('app.shortcuts.show', 'Show shortcuts', 'Ctrl+/'),
      ('app.surface.close', 'Close top surface', 'Esc'),
      ('app.chat.search', 'Search chats', 'Ctrl+F'),
      ('app.project.search', 'Search projects', 'Ctrl+Shift+F'),
      ('app.run.stop', 'Stop generating', 'Esc'),
      ('app.composer.focus', 'Focus composer', 'Ctrl+Shift+L'),
      ('app.runtime.model.select', 'Select model', 'Ctrl+Shift+M'),
      ('app.runtime.mainAgent.select', 'Select main agent', 'Ctrl+Shift+A'),
      ('app.runtime.thinking.select', 'Select thinking', 'Ctrl+Shift+T'),
      ('app.tools.expand', 'Expand tool results', 'Ctrl+O'),
      ('app.reasoning.toggle', 'Toggle reasoning', 'Ctrl+T'),
      ('app.message.copyLastFinal', 'Copy last response', 'Ctrl+Shift+C'),
    ])
      {
        'id': spec.$1,
        'title': spec.$2,
        'description': spec.$2,
        'labels': [spec.$3],
        'chords': [
          {
            'key': spec.$3.split('+').last.toLowerCase(),
            'control': spec.$3.contains('Ctrl'),
            'shift': spec.$3.contains('Shift'),
            'alt': false,
            'meta': false,
          },
        ],
        'editable': !['app.surface.close', 'app.run.stop'].contains(spec.$1),
        'custom': false,
        'always': [
          'app.commands.open',
          'app.chat.new',
          'app.sidebar.toggle',
          'app.settings.open',
        ].contains(spec.$1),
      },
  ];

  @override
  Future<String> previewShortcutSettings(String overrides) async =>
      jsonEncode({'overrides': jsonDecode(overrides)});

  @override
  Future<String> saveShortcutSettings(String overrides) async {
    shortcutOverrides = jsonDecode(overrides) as Map<String, dynamic>;
    for (final row in shortcutRows) {
      final chords = shortcutOverrides[row['id']] as List?;
      row['custom'] = chords != null;
      if (chords != null) {
        row['chords'] = chords;
        row['labels'] = [
          for (final chord in chords)
            [
              if (chord['control'] == true) 'Ctrl',
              if (chord['alt'] == true) 'Alt',
              if (chord['shift'] == true) 'Shift',
              if (chord['meta'] == true) 'Command',
              (chord['key'] as String).toUpperCase(),
            ].join('+'),
        ];
      }
    }
    return shortcutSettings();
  }

  List<Map<String, dynamic>> hooks = [];
  final List<Map<String, dynamic>> hookSaves = [];
  int _hookId = 0;
  @override
  Future<String> hooksList(String machineId) async => jsonEncode(hooks);
  @override
  Future<String> hookIdentity(String machineId) async => 'hook-${++_hookId}';
  @override
  Future<String> saveHook(String machineId, String request) async {
    final value = jsonDecode(request) as Map<String, dynamic>;
    hookSaves.add(value);
    final row = <String, dynamic>{
      'id': value['id'],
      'revision': (value['expected_revision'] as int) + 1,
      'enabled': hooks.any(
        (r) => r['id'] == value['id'] && r['enabled'] == true,
      ),
      'draft': value['draft'],
    };
    hooks.removeWhere((r) => r['id'] == row['id']);
    hooks.add(row);
    return jsonEncode(row);
  }

  @override
  Future<String> enableHook(String machineId, String request) async {
    final value = jsonDecode(request) as Map<String, dynamic>;
    final row = hooks.firstWhere((r) => r['id'] == value['id']);
    row['enabled'] = value['enabled'];
    row['revision'] = (row['revision'] as int) + 1;
    return jsonEncode(row);
  }

  @override
  Future<String> deleteHook(String machineId, String request) async {
    final value = jsonDecode(request);
    hooks.removeWhere((r) => r['id'] == value['id']);
    return 'null';
  }

  @override
  Future<String> duplicateHook(String machineId, String request) async {
    final value = jsonDecode(request);
    final source = hooks.firstWhere((r) => r['id'] == value['source_id']);
    final row = <String, dynamic>{
      ...source,
      'id': value['new_id'],
      'revision': 1,
      'enabled': false,
    };
    hooks.add(row);
    return jsonEncode(row);
  }

  @override
  Future<String> previewHookImport(String request) async {
    final drafts = jsonDecode(request);
    if (drafts is! List ||
        drafts.isEmpty ||
        drafts.length > 32 ||
        drafts.any((draft) => draft is! Map || draft['event'] is! String)) {
      throw const FormatException();
    }
    return jsonEncode(drafts);
  }

  @override
  Future<String> importHooks(String machineId, String request) async {
    final value = jsonDecode(request);
    final rows = <dynamic>[];
    for (final definition in value['definitions'] as List) {
      rows.add(jsonDecode(await saveHook(machineId, jsonEncode(definition))));
    }
    return jsonEncode(rows);
  }

  @override
  Future<String> hookActivity(String machineId, String request) async =>
      '{"invocations":[],"next_before":null}';
  @override
  Future<String> previewHookTest(
    String machineId,
    String id,
    int revision,
  ) async => jsonEncode({
    'definition': hooks.firstWhere((r) => r['id'] == id),
    'support': {'available': true, 'reason': 'Available'},
    'consequence': 'Run the saved action on this machine.',
  });
  @override
  Future<String> testHook(String machineId, String request) async =>
      '{"allowed":true,"invocations":[],"explanation":"Test completed"}';

  @override
  Future<api.DevicePreferences> devicePreferences({bool reset = false}) async =>
      devicePreferencesValue;

  @override
  Future<api.AccountsPage> providerAccountsPage(String machineId) async =>
      accountsPageValue ?? api.AccountsPage(accounts: []);

  @override
  Future<List<api.ProviderChoice>> apiKeyProviders() async =>
      apiKeyProvidersValue;

  @override
  Future<String> newProviderOperationId() async =>
      'op-${++_providerOperationIds}';

  @override
  Future<String> providerAccountUsage({
    required String machineId,
    required String providerId,
    required String accountId,
  }) async => throw UnimplementedError();

  @override
  Future<api.ProviderAccountRow> renameProviderAccount({
    required String machineId,
    required api.ProviderAccountTarget target,
    required String operationId,
    required String label,
    required bool enabled,
  }) async => throw UnimplementedError();

  @override
  Future<api.ProviderAccountRow> replaceProviderKey({
    required String machineId,
    required api.ProviderAccountTarget target,
    required String operationId,
    required String label,
    required String credential,
  }) async => throw UnimplementedError();

  @override
  Future<api.ProviderRefresh> refreshProviderAccount({
    required String machineId,
    required api.ProviderAccountTarget target,
    required String operationId,
  }) async => throw UnimplementedError();

  @override
  Future<api.ProviderOperations> pendingProviderOperations(
    String machineId,
  ) async => throw UnimplementedError();

  @override
  Future<api.ProviderOperation> providerOperationStatus({
    required String machineId,
    required String providerId,
    required String? accountId,
    required api.ProviderOperationKind kind,
    required String operationId,
  }) async => api.ProviderOperation(
    id: operationId,
    providerId: providerId,
    accountId: accountId ?? 'created-account',
    kind: kind,
    status: 'failed',
  );

  @override
  Future<List<api.ProviderSignInMethod>> providerSignInMethods() async =>
      throw UnimplementedError();

  @override
  Future<api.ProviderSignInAttempt> startProviderSignIn({
    required String machineId,
    required api.ProviderSignInIntent intent,
  }) async => throw UnimplementedError();

  @override
  Future<api.ProviderSignInAttempt> providerSignInStatus({
    required String machineId,
    required api.ProviderSignInIntent intent,
  }) async => throw UnimplementedError();

  @override
  Future<void> submitProviderSignInRedirect({
    required String machineId,
    required api.ProviderSignInIntent intent,
    required String redirectUrl,
  }) async => throw UnimplementedError();

  @override
  Future<void> setProviderAccountEnabled({
    required String machineId,
    required String providerId,
    required String accountId,
    required String label,
    required bool enabled,
    required int revision,
  }) async {
    final error = accountActionError;
    if (error != null) throw StateError(error);
    accountChanges.add((
      machineId: machineId,
      providerId: providerId,
      accountId: accountId,
      label: label,
      enabled: enabled,
      revision: revision,
    ));
  }

  @override
  Future<bool> connectApiKeyAccount({
    required String machineId,
    required String providerId,
    required String method,
    required String label,
    required String credential,
    required String operationId,
    required bool retry,
  }) async {
    if (accountActionError != null) return false;
    connections.add((
      machineId: machineId,
      providerId: providerId,
      label: label,
      credential: credential,
    ));
    return true;
  }

  @override
  Future<void> deleteProviderAccount({
    required String machineId,
    required String providerId,
    required String accountId,
  }) async {
    final error = accountActionError;
    if (error != null) throw StateError(error);
    removals.add((
      machineId: machineId,
      providerId: providerId,
      accountId: accountId,
    ));
  }

  @override
  Future<api.PoolListPage> poolRows(String machineId, {String? after}) async =>
      api.PoolListPage(pools: poolsValue);

  @override
  Future<List<api.BotPoolChoice>> botPoolChoices(String machineId) async => [];

  @override
  Future<List<api.AgentRow>> agentRows(String machineId) async => agentsValue;

  @override
  Future<api.ToolPolicySnapshot> toolRules(String machineId) async =>
      _toolSnapshot();

  api.ToolPolicySnapshot _toolSnapshot() => api.ToolPolicySnapshot(
    revision: toolPolicyRevision,
    tools: toolsValue,
    rows: toolRulesValue,
  );

  @override
  Future<List<api.ToolRuleChoice>> toolRuleChoices(String machineId) async =>
      toolRuleChoicesValue;

  @override
  Future<api.PhoneRuleSave> saveToolRule({
    required String machineId,
    required String tool,
    required int revision,
    required api.PhoneToolRuleChange change,
  }) async {
    await onSaveToolRule?.call();
    if (revision != toolPolicyRevision) {
      return const api.PhoneRuleSave.changed();
    }
    if (toolRuleError case final error?) throw StateError(error);
    if (change is api.PhoneToolRuleChange_Limit) {
      if (toolRuleInvalid case final message?) {
        return api.PhoneRuleSave.invalid(message: message);
      }
    }
    toolRuleChanges.add((tool: tool, change: change));
    final blank = _defaultToolRow(tool);
    final at = toolRulesValue.indexWhere((row) => row.tool == tool);
    final row = at < 0 ? blank : toolRulesValue[at];
    var approval = row.approval;
    var (projects, paths, programs, hosts) = (
      row.projects,
      row.paths,
      row.programs,
      row.hosts,
    );
    switch (change) {
      case api.PhoneToolRuleChange_Turn(on_: final on):
        approval = !on
            ? api.PhoneApproval.off
            : approval == api.PhoneApproval.off
            ? api.PhoneApproval.ask
            : approval;
      case api.PhoneToolRuleChange_Approval(approval: final picked):
        approval = picked;
      case api.PhoneToolRuleChange_Project(:final project):
        projects = project == null ? null : [project];
      case api.PhoneToolRuleChange_Limit(:final limit, :final text):
        final list = [
          for (final line in text?.split('\n') ?? const <String>[])
            if (line.trim().isNotEmpty) line.trim(),
        ];
        final value = text == null ? null : list;
        switch (limit) {
          case api.PhoneToolLimit.paths:
            paths = value;
          case api.PhoneToolLimit.programs:
            programs = value;
          case api.PhoneToolLimit.hosts:
            hosts = value;
        }
      case api.PhoneToolRuleChange_Reset():
        approval = blank.approval;
        (projects, paths, programs, hosts) = (null, null, null, null);
    }
    final lists = [projects, paths, programs, hosts];
    final next = api.ToolRuleRow(
      tool: tool,
      approval: approval,
      builtIn: row.builtIn,
      saved: approval != blank.approval || lists.any((list) => list != null),
      projects: projects,
      paths: paths,
      programs: programs,
      hosts: hosts,
    );
    toolRulesValue = [...toolRulesValue];
    if (at < 0) {
      if (next.saved) toolRulesValue.add(next);
    } else if (next.saved || next.builtIn) {
      toolRulesValue[at] = next;
    } else {
      toolRulesValue.removeAt(at);
    }
    toolPolicyRevision++;
    return api.PhoneRuleSave.saved(snapshot: _toolSnapshot());
  }

  @override
  Future<api.ModelRulesPage> modelRules(String machineId) async =>
      modelRulesValue;

  @override
  Future<api.PhoneModelRuleSave> saveModelRule({
    required String machineId,
    required int revision,
    required api.ModelRuleScope scope,
    required api.PhoneModelRule rule,
  }) async {
    await onSaveModelRule?.call();
    if (revision != modelRulesValue.revision) {
      return const api.PhoneModelRuleSave.changed();
    }
    if (modelRuleError case final error?) throw StateError(error);
    modelRuleSaves.add((scope: scope, rule: rule));
    final next = revision + 1;
    modelRulesValue = modelRulesWith(modelRulesValue, scope, rule, next);
    return api.PhoneModelRuleSave.saved(revision: next);
  }

  /// The prompt library and every stack share one settings revision, as on
  /// a machine: each save moves it on.
  int promptRevision = 1;
  List<api.LibraryPromptRow> libraryPrompts = [..._defaultModelRules().prompts];
  List<api.PhonePromptUse> promptUses = [];
  final promptStacks = <api.PhoneStackOwner, api.PhonePromptStack>{};
  final librarySaves = <api.LibraryPromptRow>[];
  final libraryDeletes = <String>[];
  final stackSaves = <(api.PhoneStackOwner, api.PhonePromptStack)>[];

  /// Stack saves refused as changed elsewhere before one is taken.
  int stackConflicts = 0;
  api.PhonePromptPreview promptPreviewValue = const api.PhonePromptPreview(
    system: '',
    reminder: '',
    remindEvery: 1,
  );

  api.PhonePromptLibrary _promptLibrary() => api.PhonePromptLibrary(
    revision: promptRevision,
    prompts: [...libraryPrompts],
    uses: [...promptUses],
  );

  @override
  Future<api.PhonePromptLibrary> promptLibrary(String machineId) async =>
      _promptLibrary();

  @override
  Future<api.PhoneLibrarySave> saveLibraryPrompt({
    required String machineId,
    required int revision,
    required api.LibraryPromptRow prompt,
  }) async {
    if (revision != promptRevision) return const api.PhoneLibrarySave.changed();
    librarySaves.add(prompt);
    final at = libraryPrompts.indexWhere((each) => each.id == prompt.id);
    if (at < 0) {
      libraryPrompts.add(prompt);
    } else {
      libraryPrompts[at] = prompt;
    }
    promptRevision++;
    return api.PhoneLibrarySave.saved(library_: _promptLibrary());
  }

  @override
  Future<api.PhoneLibrarySave> deleteLibraryPrompt({
    required String machineId,
    required int revision,
    required String id,
  }) async {
    if (revision != promptRevision) return const api.PhoneLibrarySave.changed();
    libraryDeletes.add(id);
    libraryPrompts.removeWhere((each) => each.id == id);
    promptRevision++;
    return api.PhoneLibrarySave.saved(library_: _promptLibrary());
  }

  @override
  Future<api.PhonePromptStack> promptStack(
    String machineId,
    api.PhoneStackOwner owner,
  ) async {
    final stored = promptStacks[owner];
    return api.PhonePromptStack(
      revision: promptRevision,
      ownerText: stored?.ownerText ?? '',
      blocks:
          stored?.blocks ??
          const [
            api.PhonePromptBlock(
              id: 'own',
              part_: api.PhonePromptPart.system,
              on_: true,
              content: api.PhoneBlockContent.own(),
            ),
          ],
      remindEvery: stored?.remindEvery ?? 1,
    );
  }

  @override
  Future<api.PhoneStackSave> savePromptStack({
    required String machineId,
    required int revision,
    required api.PhoneStackOwner owner,
    required List<api.PhonePromptBlock> blocks,
    required int remindEvery,
  }) async {
    if (stackConflicts > 0) {
      stackConflicts--;
      promptRevision++;
      return const api.PhoneStackSave.changed();
    }
    if (revision != promptRevision) return const api.PhoneStackSave.changed();
    promptRevision++;
    final saved = api.PhonePromptStack(
      revision: promptRevision,
      ownerText: promptStacks[owner]?.ownerText ?? '',
      blocks: blocks,
      remindEvery: remindEvery,
    );
    stackSaves.add((owner, saved));
    promptStacks[owner] = saved;
    return api.PhoneStackSave.saved(stack: saved);
  }

  @override
  Future<api.PhonePromptPreview> previewPromptStack(
    String machineId,
    api.PhoneStackOwner owner,
  ) async => promptPreviewValue;

  @override
  Future<List<api.UsageRangeChoice>> usageRanges() async => usageRangesValue;

  final usageQueries =
      <({String machineId, int days, String? providerId, String search})>[];

  @override
  Future<api.PhoneUsageRequestPage> usageRequests(
    String machineId,
    api.PhoneUsageQuery query,
  ) async => throw UnimplementedError();

  @override
  Future<api.PhoneUsageRequest> usageRequest(
    String machineId,
    api.PhoneUsageQuery query,
    api.UsageCursor selected,
  ) async => throw UnimplementedError();

  @override
  Future<api.PhoneUsageExport> exportUsageReport(
    String machineId,
    api.PhoneUsageQuery query,
    api.UsageExportFormat format,
  ) async => throw UnimplementedError();

  @override
  Future<api.PhoneUsageReport> usageReport(
    String machineId,
    api.PhoneUsageQuery query,
  ) async => throw UnimplementedError();

  @override
  Future<api.UsageSummary> usageSummary({
    required String machineId,
    required int days,
    String? providerId,
    String search = '',
  }) async {
    usageSummaryDays.add(days);
    usageQueries.add((
      machineId: machineId,
      days: days,
      providerId: providerId,
      search: search,
    ));
    return usageSummaryValue ??
        api.UsageSummary(
          from: 1793664000 - days * 86400,
          until: 1793664000,
          granularity: days == 1
              ? api.UsageGranularity.hour
              : api.UsageGranularity.day,
          totalTokensPartial: false,
          requests: 0,
          succeeded: 0,
          failed: 0,
          inputTokens: null,
          outputTokens: null,
          costs: [],
          buckets: [],
          providers: [],
          truncated: false,
        );
  }

  @override
  Future<List<api.UsageAccountRow>> usageAccounts(String machineId) async =>
      usageAccountsValue;

  @override
  Future<api.DashboardAccounts> dashboardAccounts(String machineId) async =>
      dashboardAccountsValue;

  @override
  Future<List<api.PhoneUsedReset>> resetHistory({
    required String machineId,
    required String providerId,
    required String accountId,
  }) async {
    resetHistoryReads.add(accountId);
    return resetHistoryValue;
  }

  @override
  Future<api.PhoneResetOutcome> useSavedReset({
    required String machineId,
    required String providerId,
    required String accountId,
    required String operationId,
  }) async {
    resetUses.add((
      machineId: machineId,
      accountId: accountId,
      operationId: operationId,
    ));
    if (useResetFails) throw StateError('private reset failure');
    return resetOutcome;
  }

  @override
  Future<List<api.UsedDay>> usedDays({
    required String machineId,
    required List<int> starts,
    required int now,
    required int utcOffsetMinutes,
  }) async {
    usedDaysCalls.add((
      machineId: machineId,
      starts: starts,
      now: now,
      offset: utcOffsetMinutes,
    ));
    return usedDaysValue;
  }

  bool failMemoryRead = false;

  @override
  Future<api.MemorySettingsView> memorySettings(String machineId) async {
    if (failMemoryRead) throw StateError('Read failed.');
    return memorySettingsValue ??
        const api.MemorySettingsView(
          revision: 1,
          file: true,
          agent: true,
          defaultModel: 'DeepSeek V4.1 Flash',
        );
  }

  @override
  Future<int> memoryKnowledgeCount(String machineId) async =>
      memoryKnowledgeCountValue;

  final memorySaves = <api.MemorySettingsView>[];
  Object? memorySaveError;

  @override
  Future<void> saveMemorySettings(
    String machineId,
    api.MemorySettingsView request,
  ) async {
    if (memorySaveError case final error?) throw error;
    memorySaves.add(request);
    memorySettingsValue = api.MemorySettingsView(
      revision: request.revision + 1,
      file: request.file,
      agent: request.agent,
      agentModel: request.agentModel,
      defaultModel: request.defaultModel,
      embedding: request.embedding,
    );
  }

  List<api.EmbeddingModelRow> embeddingModelsValue = const [
    api.EmbeddingModelRow(
      id: 'local-all-minilm-l6-v2',
      label: 'all-MiniLM-L6-v2',
      source: 'This machine',
      local: true,
      ready: false,
    ),
    api.EmbeddingModelRow(
      id: 'provider-small',
      label: 'text-embedding-3-small / Work',
      source: 'OpenAI · provider request',
      local: false,
      ready: true,
    ),
  ];

  @override
  Future<List<api.EmbeddingModelRow>> embeddingModels(String machineId) async =>
      embeddingModelsValue;

  final embeddingStarts = <(int, String)>[];

  /// Each read of a setup moves it along: running, then this.
  String embeddingSetupEnd = 'completed';

  /// The download share each running read reports.
  int? embeddingDownloadPercent;
  final _setupReads = <String, int>{};

  @override
  Future<api.EmbeddingSetupView> startEmbedding(
    String machineId,
    int revision,
    String modelId,
  ) async {
    embeddingStarts.add((revision, modelId));
    return api.EmbeddingSetupView(
      operationId: 'setup-${embeddingStarts.length}',
      modelId: modelId,
      state: 'accepted',
    );
  }

  @override
  Future<api.EmbeddingSetupView> embeddingSetup(
    String machineId,
    String operationId,
  ) async {
    final reads = (_setupReads[operationId] ?? 0) + 1;
    _setupReads[operationId] = reads;
    final done = reads > 1;
    if (done && embeddingSetupEnd == 'completed') {
      embeddingModelsValue = [
        for (final model in embeddingModelsValue)
          api.EmbeddingModelRow(
            id: model.id,
            label: model.label,
            source: model.source,
            local: model.local,
            ready: true,
          ),
      ];
    }
    return api.EmbeddingSetupView(
      operationId: operationId,
      modelId: embeddingStarts.last.$2,
      state: done ? embeddingSetupEnd : 'running',
      downloadPercent: done ? null : embeddingDownloadPercent,
    );
  }

  final reembeds = <(int, int)>[];

  /// What a re-embed queues, then the shares each index read returns.
  int reembedQueued = 0;
  final embeddedShares = <int?>[];

  @override
  Future<int> reembedMemory(String machineId, int revision, int chatId) async {
    reembeds.add((revision, chatId));
    return reembedQueued;
  }

  @override
  Future<int?> memoryEmbeddedShare(String machineId, int chatId) async =>
      embeddedShares.isEmpty ? null : embeddedShares.removeAt(0);

  List<api.MemoryFact> memoryFacts = [];
  final memorySearches = <(int, String, bool)>[];

  @override
  Future<api.MemorySearchView> searchMemory(
    String machineId,
    int chatId,
    String query, {
    required bool meaning,
  }) async {
    memorySearches.add((chatId, query, meaning));
    final words = query.toLowerCase();
    return api.MemorySearchView(
      facts: [
        for (final fact in memoryFacts)
          if (fact.text.toLowerCase().contains(words)) fact,
      ],
      byMeaning: meaning,
    );
  }

  final memoryQuestions = <(int, String)>[];
  api.MemoryAgentAnswerView memoryAnswer = const api.MemoryAgentAnswerView(
    answer: 'You like green tea.',
    matches: [],
  );
  Object? memoryAskError;

  /// Completes the next answer by hand when set.
  Completer<api.MemoryAgentAnswerView>? memoryAskWait;

  @override
  Future<api.MemoryAgentAnswerView> askMemoryAgent(
    String machineId,
    int chatId,
    String question,
  ) async {
    memoryQuestions.add((chatId, question));
    if (memoryAskWait case final wait?) return wait.future;
    if (memoryAskError case final error?) throw error;
    return memoryAnswer;
  }

  /// Each forgotten note's id and the version it was forgotten at.
  final memoryForgets = <(String, int)>[];
  bool memoryForgetFails = false;

  @override
  Future<void> forgetMemory(
    String machineId,
    int chatId,
    String id,
    int version,
  ) async {
    if (memoryForgetFails) throw StateError('Forget failed.');
    memoryForgets.add((id, version));
    memoryFacts = memoryFacts.where((item) => item.id != id).toList();
    memoryKnowledgeCountValue -= 1;
  }

  int memoryForgetAll = 0;

  @override
  Future<int> forgetAllMemories(String machineId, int chatId) async {
    memoryForgetAll += 1;
    final count = memoryFacts.length;
    memoryFacts = [];
    memoryKnowledgeCountValue = 0;
    return count;
  }

  api.ServingView servingValue = const api.ServingView(
    settings: api.ServingSettings(
      revision: 1,
      enabled: false,
      lan: false,
      port: 8721,
      models: [],
    ),
    keys: [],
  );
  final servingSaves = <api.ServingSettings>[];
  bool servingSaveFails = false;
  final servingKeysMade =
      <({String label, int? expiresAt, List<String> models})>[];
  final servingRevokes = <String>[];

  @override
  Future<api.ServingView> modelServing(String machineId) async => servingValue;

  @override
  Future<api.ServingSettings> saveModelServing(
    String machineId,
    api.ServingSettings settings,
  ) async {
    if (servingSaveFails) throw StateError('Save failed.');
    servingSaves.add(settings);
    final saved = api.ServingSettings(
      revision: settings.revision + 1,
      enabled: settings.enabled,
      lan: settings.lan,
      port: settings.port,
      models: settings.models,
    );
    servingValue = api.ServingView(settings: saved, keys: servingValue.keys);
    return saved;
  }

  @override
  Future<api.CreatedServingKeyRow> createServingKey(
    String machineId, {
    required String label,
    int? expiresAt,
    List<String> models = const [],
  }) async {
    servingKeysMade.add((label: label, expiresAt: expiresAt, models: models));
    final key = api.ServingKeyRow(
      id: 'key-${servingKeysMade.length}',
      label: label,
      preview: 'kanto_…beef',
      expiresAt: expiresAt,
      models: models,
      createdAt: DateTime.now().millisecondsSinceEpoch ~/ 1000,
    );
    servingValue = api.ServingView(
      settings: servingValue.settings,
      keys: [...servingValue.keys, key],
    );
    return api.CreatedServingKeyRow(key: key, bearer: 'kanto_secretbeef');
  }

  @override
  Future<void> revokeServingKey(String machineId, String id) async {
    servingRevokes.add(id);
    servingValue = api.ServingView(
      settings: servingValue.settings,
      keys: [
        for (final key in servingValue.keys)
          if (key.id != id) key,
      ],
    );
  }

  api.AgentEditor agentEditor = const api.AgentEditor(
    revision: 1,
    id: '',
    name: '',
    main: false,
    subagent: true,
    description: '',
    provider: '',
    model: '',
    thinking: '',
    instructions: '',
    icon: 'agent',
  );
  final agentEdits = <api.AgentEditor>[];
  bool failAgentSave = false;

  @override
  Future<api.AgentEditor> loadAgentEditor(String machineId, String id) async =>
      agentEditor;

  /// Holds each agent save until it is completed, when set.
  Completer<void>? agentSaveWait;

  @override
  Future<api.AgentSaved> saveAgentEditor(
    String machineId,
    api.AgentEditor request, {
    bool delete = false,
  }) async {
    if (agentSaveWait case final wait?) await wait.future;
    if (failAgentSave) throw StateError('These settings changed.');
    agentEdits.add(request);
    return api.AgentSaved(
      id: delete ? '' : (request.id.isEmpty ? 'agent-new' : request.id),
      revision: request.revision + 1,
    );
  }

  final duplicatedAgents = <(String, String, int)>[];

  @override
  Future<void> duplicateAgent(String machineId, String id, int revision) async {
    if (failAgentSave) throw StateError('These settings changed.');
    duplicatedAgents.add((machineId, id, revision));
  }

  api.MediaPreferences mediaPreferences = const api.MediaPreferences(
    revision: 1,
    selections: ['', '', '', '', ''],
    choices: [],
    partial: false,
    allowProviderUpload: false,
    allowMicrophone: false,
    captureLimitSeconds: 60,
    autoplaySpeech: false,
  );
  final mediaSaves = <api.MediaPreferences>[];
  bool failMediaSave = false;

  @override
  Future<String> uploadRecording(
    String machineId,
    int chatId,
    String operationId,
    Uint8List bytes,
  ) async => 'recording-attachment';

  @override
  Future<String> transcribeRecording(
    String machineId,
    int chatId,
    String operationId,
    String attachment,
    bool resume,
  ) async => 'Dictated text';

  @override
  Future<api.MediaPreferences> loadMediaPreferences(
    String machineId, {
    bool includeChoices = true,
  }) async => mediaPreferences;

  @override
  Future<int> saveMediaPreferences(
    String machineId,
    api.MediaPreferences request,
  ) async {
    if (failMediaSave) throw StateError('These settings changed.');
    mediaSaves.add(request);
    mediaPreferences = request;
    return request.revision + 1;
  }

  @override
  Future<void> setDefaultMachine(String machineId) async {
    defaultChanges.add(machineId);
    for (var i = 0; i < machines.length; i++) {
      final machine = machines[i];
      machines[i] = api.MachineSummary(
        id: machine.id,
        label: machine.label,
        isDefault: machine.id == machineId,
      );
    }
  }

  @override
  Future<void> clearDefaultMachine() async {
    for (var i = 0; i < machines.length; i++) {
      final machine = machines[i];
      machines[i] = api.MachineSummary(
        id: machine.id,
        label: machine.label,
        isDefault: false,
      );
    }
  }

  @override
  Future<void> forgetMachine(String machineId) async {
    forgotten.add(machineId);
    machines.removeWhere((machine) => machine.id == machineId);
  }

  @override
  Future<List<api.DeviceRow>> pairedDevices(String machineId) async =>
      pairedDevicesValue;

  @override
  Future<bool> revokeDevice({
    required String machineId,
    required String deviceId,
  }) async {
    revokedDevices.add(deviceId);
    pairedDevicesValue = pairedDevicesValue
        .where((device) => device.id != deviceId)
        .toList();
    return true;
  }

  @override
  Future<api.PairingOfferView> createPairingOffer(String machineId) async =>
      pairingOfferValue ??
      api.PairingOfferView(ticket: 'ticket-for-tests', expiresAt: 0);

  @override
  Future<api.DiagnosticsView> diagnostics(String machineId) async {
    diagnosticsCalls++;
    return diagnosticsValue ??
        api.DiagnosticsView(
          signedInAs: null,
          runtimeId: '',
          endpointId: '',
          address: '',
          protocolVersion: 0,
        );
  }

  @override
  Future<api.ScheduleListPage> schedulesList(
    String machineId, {
    String? after,
  }) async => api.ScheduleListPage(schedules: schedulesValue);

  api.ScheduleHistoryPage scheduleHistoryValue = const api.ScheduleHistoryPage(
    runs: [],
  );

  @override
  Future<api.ScheduleHistoryPage> scheduleHistory(
    String machineId,
    String id,
    int? before,
  ) async => scheduleHistoryValue;

  @override
  Future<void> decideScheduleOccurrence({
    required String machineId,
    required String id,
    required int revision,
    required String occurrenceId,
    required bool run,
  }) async {
    occurrenceDecisions.add((
      id: id,
      revision: revision,
      occurrenceId: occurrenceId,
      run: run,
    ));
  }

  @override
  Future<void> setSchedulePaused({
    required String machineId,
    required String id,
    required int revision,
    required bool paused,
  }) async {
    pauseChanges.add((id: id, revision: revision, paused: paused));
    schedulesValue = [
      for (final row in schedulesValue)
        if (row.id == id)
          api.ScheduleRow(
            id: row.id,
            revision: row.revision + 1,
            name: row.name,
            paused: paused,
            projectId: row.projectId,
            nextAt: paused ? null : row.nextAt,
            supportReason: row.supportReason,
            botId: row.botId,
            definition: jsonEncode({
              ...jsonDecode(row.definition) as Map<String, dynamic>,
              'paused': paused,
            }),
            needsApproval: row.needsApproval,
          )
        else
          row,
    ];
  }

  @override
  Future<void> removeSchedule({
    required String machineId,
    required String id,
    required int revision,
  }) async {
    removedSchedules.add(id);
  }

  final schedulesRunNow = <({String id, int revision, String operationId})>[];
  int failRunsNow = 0;

  @override
  Future<void> runScheduleNow({
    required String machineId,
    required String id,
    required int revision,
    required String operationId,
  }) async {
    schedulesRunNow.add((id: id, revision: revision, operationId: operationId));
    if (failRunsNow > 0) {
      failRunsNow--;
      throw StateError('the machine did not confirm the run');
    }
  }

  String skillPreviews = '[]';
  String? previewSource;
  final List<String> installedSkills = [];
  final List<String> installedExtensions = [];
  final List<String> savedMcpServers = [];
  final List<String> importedMcpConfigs = [];
  final List<String> savedConnectors = [];
  final List<String> savedPools = [];
  final List<String> savedSchedules = [];
  final List<String> savedDefaults = [];
  final List<String> providerToolChanges = [];
  bool settingsSaveFails = false;
  String providerToolsValue = '[]';
  String defaultsValue = '{"revision":1,"selection":null}';
  String poolFormValue =
      '{"draft":{"slug":"","label":"","description":"","paused":false,"members":[],"aliases":[],"strategy":"quota_aware","max_alternates":1,"limits":{"concurrent_operations":4,"physical_attempts":null,"reserved_tokens":null},"reset_policy":"manual_only"},"accounts":[],"routing_strategies":{"quota_aware":"Most quota left"}}';
  Future<void> _settingsSave(List<String> saved, String request) async {
    if (settingsSaveFails) throw StateError('Save failed');
    saved.add(request);
  }

  @override
  Future<String> previewSkills(String machineId, String source) async {
    previewSource = source;
    return skillPreviews;
  }

  @override
  Future<void> installSkill(String machineId, String request) =>
      _settingsSave(installedSkills, request);
  @override
  Future<void> installExtension(String machineId, String request) =>
      _settingsSave(installedExtensions, request);
  @override
  Future<api.PhoneMcpServer> saveMcpServer(
    String machineId,
    String request,
  ) async {
    await _settingsSave(savedMcpServers, request);
    final definition = (jsonDecode(request) as Map)['definition'] as Map;
    return api.PhoneMcpServer(
      reference: api.PhoneMcpRef(id: definition['id'] as String, revision: 1),
      name: definition['label'] as String,
      definition: jsonEncode(definition),
      enabled: false,
      tools: const [],
      grantedTools: const [],
      discovery: '',
    );
  }

  @override
  Future<List<api.PhoneMcpServer>> importMcpServers(
    String machineId,
    String json,
  ) async {
    await _settingsSave(importedMcpConfigs, json);
    final servers = (jsonDecode(json) as Map)['mcpServers'] as Map;
    return [
      for (final id in servers.keys.cast<String>())
        api.PhoneMcpServer(
          reference: api.PhoneMcpRef(id: id, revision: 1),
          name: id,
          definition: '{}',
          enabled: false,
          tools: const [],
          grantedTools: const [],
          discovery: '',
        ),
    ];
  }

  @override
  Future<api.PhoneConnectorDetail> saveConnector(
    String machineId,
    String request,
  ) async {
    await _settingsSave(savedConnectors, request);
    final body = jsonDecode(request) as Map<String, dynamic>;
    final draft = body['draft'] as Map<String, dynamic>;
    return api.PhoneConnectorDetail(
      id: (body['id'] as String?) ?? 'connector-test',
      revision: ((body['expected_revision'] as int?) ?? 0) + 1,
      draft: jsonEncode(draft),
      botId: draft['bot_id'] as String,
      bindingRevision: 0,
      credentialConfigured: true,
      status: 'Saved',
      explanation: '',
    );
  }

  @override
  Future<api.PhoneConnectorDetail> connectorDetail(
    String machineId,
    String connectionId,
  ) async => throw UnimplementedError();

  @override
  Future<String> checkConnectorCredentials(
    String machineId,
    String request,
  ) async {
    connectorChecks.add(request);
    final error = connectorCheckError;
    if (error != null) throw error;
    return 'kanto_desk_bot';
  }

  @override
  Future<void> activateConnector(String machineId, String request) async =>
      connectorActivations.add(request);

  final connectorChecks = <String>[];
  String? connectorCheckError;
  final connectorActivations = <String>[];
  final connectorPairCodes = <(String, int)>[];
  int connectorPairExpiresIn = 300;
  List<api.PhoneConnectorPairCandidate> connectorPairCandidatesValue = [];
  final connectorRemovals = <(String, int)>[];

  @override
  Future<api.ConnectorPairCodeView> connectorPairCode(
    String machineId,
    String connectionId,
    int revision,
  ) async {
    connectorPairCodes.add((connectionId, revision));
    return api.ConnectorPairCodeView(
      code: '0123456789abcdef',
      expiresAt:
          DateTime.now().millisecondsSinceEpoch ~/ 1000 +
          connectorPairExpiresIn,
    );
  }

  @override
  Future<List<api.PhoneConnectorPairCandidate>> connectorPairCandidates(
    String machineId,
    String connectionId,
    int revision,
  ) async => connectorPairCandidatesValue;

  @override
  Future<void> removeConnector(
    String machineId,
    String connectionId,
    int revision,
  ) async => connectorRemovals.add((connectionId, revision));

  @override
  Future<api.PhoneConnectorDelivery> testConnectorMessage(
    String machineId,
    api.PhoneConnectorTest request,
  ) async => throw UnimplementedError();

  @override
  Future<api.PhoneConnectorActivityPage> connectorActivity(
    String machineId,
    String connectionId,
    int after,
    int limit,
  ) async => throw UnimplementedError();

  @override
  Future<api.PhoneSenderGrantPage> connectorSenderGrants(
    String machineId,
    String connectionId,
    String? after,
    int limit,
  ) async => throw UnimplementedError();

  @override
  Future<api.PhoneSenderGrantReceipt> saveConnectorSenderGrant(
    String machineId,
    String request,
  ) async => throw UnimplementedError();

  @override
  Future<void> revokeConnectorSenderGrant(
    String machineId,
    String grantId,
    int expectedRevision,
    bool confirmed,
  ) async => throw UnimplementedError();
  @override
  Future<String> providerTools(String machineId) async => providerToolsValue;
  @override
  Future<void> updateProviderTool(String machineId, String request) =>
      _settingsSave(providerToolChanges, request);
  @override
  Future<String> poolForm(String machineId) async => poolFormValue;
  @override
  Future<void> savePool(String machineId, String request) =>
      _settingsSave(savedPools, request);
  @override
  Future<String> machineDefaults(String machineId) async => defaultsValue;
  @override
  Future<void> saveMachineDefaults(String machineId, String request) =>
      _settingsSave(savedDefaults, request);
  @override
  Future<String> newScheduleId(String machineId) async =>
      '11111111-1111-4111-8111-11111111111${scheduleIdsIssued++}';
  int scheduleIdsIssued = 0;

  /// Holds the next schedule save until it completes.
  Completer<void>? scheduleSaveWait;

  /// Saves the schedule into [schedulesValue] at the next revision, as the
  /// machine would.
  @override
  Future<api.ScheduleRow> saveSchedule(String machineId, String request) async {
    await _settingsSave(savedSchedules, request);
    await scheduleSaveWait?.future;
    final body = jsonDecode(request) as Map<String, dynamic>;
    final definition = body['definition'] as Map<String, dynamic>;
    final id = body['id'] as String;
    final before = schedulesValue.where((row) => row.id == id).firstOrNull;
    final saved = api.ScheduleRow(
      id: id,
      revision: (body['expected_revision'] as int) + 1,
      name: definition['name'] as String,
      paused: definition['paused'] as bool,
      projectId: before?.projectId,
      nextAt: before?.nextAt,
      supportReason: before?.supportReason,
      botId: definition['bot_id'] as String?,
      definition: jsonEncode(definition),
      needsApproval: false,
    );
    schedulesValue = before == null
        ? [...schedulesValue, saved]
        : [for (final row in schedulesValue) row.id == id ? saved : row];
    return saved;
  }

  @override
  Future<String> resolveScheduleTime(String machineId, String request) async =>
      '{"at":2000000000}';

  api.ScheduleZones scheduleZonesValue = const api.ScheduleZones(
    local: 'Europe/Berlin',
    zones: ['America/New_York', 'Asia/Tokyo', 'Europe/Berlin', 'Europe/London'],
  );
  @override
  api.ScheduleZones scheduleTimeZones() => scheduleZonesValue;

  List<api.ScheduleWorkflowRow> scheduleWorkflowsValue = const [];
  @override
  Future<List<api.ScheduleWorkflowRow>> scheduleWorkflows(
    String machineId,
  ) async => scheduleWorkflowsValue;

  @override
  Future<api.PhoneSkillPage> skillsList(
    String machineId, {
    api.PhoneSkillListingScope scope =
        const api.PhoneSkillListingScope.personal(),
    int limit = 100,
    String? cursor,
  }) async => api.PhoneSkillPage(entries: skillsValue);

  @override
  Future<void> updateSkill(
    String machineId,
    api.PhoneSkillTarget target,
  ) async => throw UnimplementedError();

  @override
  Future<void> removeSkill(
    String machineId,
    api.PhoneSkillTarget target,
  ) async => throw UnimplementedError();

  @override
  Future<void> transferSkill(
    String machineId,
    api.PhoneSkillTarget source,
    api.PhoneSkillTarget destination, {
    required bool removeOriginal,
  }) async => throw UnimplementedError();

  @override
  Future<void> setSkillEnabled({
    required String machineId,
    required String name,
    required bool enabled,
  }) async {
    skillChanges.add((name: name, enabled: enabled));
  }

  @override
  Future<api.PhoneExtensionPage> extensionsList(
    String machineId, {
    String? after,
  }) async => api.PhoneExtensionPage(items: extensionsValue);

  @override
  Future<api.PhoneExtensionView> configureExtension(
    String machineId,
    api.PhoneExtensionRef reference, {
    required bool enabled,
    required List<String> grantedTools,
    required bool instructionsGranted,
  }) async => throw UnimplementedError();

  @override
  Future<api.PhoneExtensionVersionPage> extensionVersions(
    String machineId,
    api.PhoneExtensionRef reference, {
    int? before,
  }) async => throw UnimplementedError();

  @override
  Future<api.PhoneExtensionView> rollbackExtension(
    String machineId,
    api.PhoneExtensionRef reference,
    int versionRevision,
  ) async => throw UnimplementedError();

  @override
  Future<void> uninstallExtension(
    String machineId,
    api.PhoneExtensionRef reference,
  ) async => throw UnimplementedError();

  @override
  Future<api.PhoneMcpPage> mcpList(String machineId, {String? after}) async =>
      api.PhoneMcpPage(items: mcpValue);

  @override
  Future<api.PhoneMcpServer> configureMcpServer(
    String machineId,
    api.PhoneMcpRef reference, {
    required bool enabled,
    required List<String> grantedTools,
  }) async => throw UnimplementedError();

  @override
  Future<api.PhoneMcpServer> discoverMcpTools(
    String machineId,
    api.PhoneMcpRef reference,
    String operationId,
  ) async => throw UnimplementedError();

  @override
  Future<api.PhoneMcpDiscovery> inspectMcpDiscovery(
    String machineId,
    api.PhoneMcpRef reference,
    String operationId,
  ) async => throw UnimplementedError();

  @override
  Future<void> removeMcpServer(
    String machineId,
    api.PhoneMcpRef reference,
  ) async => throw UnimplementedError();

  String secretAuditValue = '{"entries":[],"next_before":null}';
  @override
  Future<String> secretAudit(
    String machineId,
    String id, {
    int? before,
  }) async => secretAuditValue;

  @override
  Future<String> secretConsumerCandidates(
    String machineId, {
    String? projectDirectoryId,
    String? after,
  }) async => jsonEncode({
    'items': [
      if (projectDirectoryId == null ||
          botProjectsValue.any(
            (project) => project.directoryId == projectDirectoryId,
          ))
        {
          'consumer': {
            'kind': 'mcp_environment',
            'id': 'mcp',
            'slot': 'APP_TOKEN',
          },
          'label': 'MCP server',
          'project_directory_id': projectDirectoryId,
          'machine_only': false,
        },
    ],
    'next_after': null,
  });

  @override
  Future<List<api.ConnectorRow>> connectorsList(String machineId) async =>
      connectorsValue;

  /// Each row's place is read from its definition, as the service lists it.
  static ({String kind, String? id}) _secretOwner(api.SecretRow secret) {
    final definition = jsonDecode(secret.definition);
    final owner = definition is Map ? definition['owner'] : null;
    return owner is Map
        ? (kind: owner['kind'] as String, id: owner['id'] as String?)
        : (kind: 'you', id: null);
  }

  @override
  Future<List<api.SecretRow>> secretsList(String machineId) async => [
    for (final secret in secretsValue)
      if (_secretOwner(secret).kind == 'you') secret,
  ];

  final List<String> projectSecretReads = [];
  @override
  Future<List<api.SecretRow>> projectSecrets(
    String machineId,
    String projectDirectoryId,
  ) async {
    projectSecretReads.add(projectDirectoryId);
    final given = projectSecretGrants[projectDirectoryId] ?? const {};
    return [
      for (final secret in secretsValue)
        if (_secretOwner(secret) == (kind: 'project', id: projectDirectoryId) ||
            given.contains(secret.id))
          secret,
    ];
  }

  @override
  Future<List<api.SecretRow>> botSecrets(
    String machineId,
    String botId,
  ) async => [
    for (final secret in secretsValue)
      if (_secretOwner(secret) == (kind: 'bot', id: botId)) secret,
  ];

  String diagnosticsBundleValue =
      '{"runtime_version":"0.1.0","observed_at":1793664000,"checks":[{"name":"Canonical SQLite","state":"available","explanation":"SQLite is available"}],"events":[],"exclusions":["Messages are left out"],"protected_backup_support":"Protected backups are not available"}';
  int diagnosticsBundleCalls = 0;
  @override
  Future<String> diagnosticsBundle(String machineId) async {
    diagnosticsBundleCalls++;
    return diagnosticsBundleValue;
  }

  final List<int> networkChecks = [];
  @override
  Future<String> checkNetworkSettings(String machineId, int revision) async {
    networkChecks.add(revision);
    return '{"revision":$revision,"explanation":"Configuration checked"}';
  }

  String editorSettingsValue =
      '{"revision":1,"preferences":{"editor":{"vim_mode":false,"external_editor":null,"shell":null,"language_servers":[],"code_tools":false,"format_after_edits":false}}}';
  final List<String> editorSaves = [];
  bool editorSaveFails = false;
  @override
  Future<String> editorSettings(String machineId) async => editorSettingsValue;
  @override
  Future<String> saveEditorSettings(
    String machineId,
    String configuration,
  ) async {
    if (editorSaveFails) throw StateError('Settings changed elsewhere.');
    editorSaves.add(configuration);
    return editorSettingsValue = configuration;
  }

  String networkSettingsValue =
      '{"revision":3,"configuration":{"default_egress":{"kind":"inherit"},"proxies":[],"overrides":[]},"applicability":[]}';
  String networkTargetsValue = '[]';
  final List<String> networkSaves = [];
  bool networkSaveFails = false;
  @override
  Future<String> networkSettings(String machineId) async =>
      networkSettingsValue;
  @override
  Future<String> networkTargets(String machineId) async => networkTargetsValue;
  @override
  Future<String> saveNetworkSettings(String machineId, String request) async {
    if (networkSaveFails) {
      throw StateError('Network settings changed elsewhere.');
    }
    networkSaves.add(request);
    final value = jsonDecode(request);
    return networkSettingsValue = jsonEncode({
      'revision': (value['expected_revision'] as int) + 1,
      'configuration': value['configuration'],
      'applicability': <dynamic>[],
    });
  }

  String backupBotsValue = '[{"id":"bot-one","name":"My bot"}]';
  String backupExportValue =
      '{"format_version":1,"data":{"agent_profiles":[]}}';
  final List<String> backupExports = [];
  final List<String> backupPreviews = [];
  final List<String> backupImports = [];
  bool backupImportFails = false;
  @override
  Future<String> backupBots(String machineId) async => backupBotsValue;
  @override
  Future<String> exportBackup(String machineId, String request) async {
    backupExports.add(request);
    return backupExportValue;
  }

  @override
  Future<String> previewBackupImport(String machineId, String request) async {
    backupPreviews.add(request);
    return '{"id":"preview-one","revision":7,"items":2,"messages":0,"collisions":[],"can_apply":true,"preservation":["Existing drafts are kept."]}';
  }

  @override
  Future<api.BackupImportOutcome> applyBackupImport(
    String machineId,
    String request,
  ) async {
    backupImports.add(request);
    if (backupImportFails) throw StateError('Connection lost.');
    return api.BackupImportOutcome.applied;
  }

  String updateSettingsValue =
      '{"runtime_id":"server-one","revision":7,"daemon":{"version":"0.1.0","build_id":"build-one","source_revision":"source-one","target":"linux","installed_at":null},"update_support":{"state":"manual","reason":"Managed by whoever installed Kanto"}}';
  String updateCheckValue = '{"state":"current","checked_at":"2026-11-03"}';
  String updatePreviewValue =
      '{"expected_revision":7,"candidate_id":"candidate-one","preview_id":"preview-one","impact":{"explanation":"Server restarts; the Kanto app reconnects"},"can_apply":true,"blocked_reason":null}';
  String updateOutcomeValue = '{"state":"accepted","operation_id":"unused"}';
  final List<int> updateChecks = [];
  final List<(int, String)> updatePreviews = [];
  final List<String> updateApplies = [];
  final List<String> updateStatusChecks = [];
  bool updateApplyFails = false;

  @override
  Future<String> updateSettings(String machineId) async => updateSettingsValue;
  @override
  Future<String> serverLicences(String machineId) async =>
      '{"build_id":"build-one","complete":false,"notices":[{"package":"Test package","version":"1","expression":"MIT","notice":"Exact notice Ω\\r\\n"}]}';
  @override
  Future<String> checkServerUpdate(String machineId, int revision) async {
    updateChecks.add(revision);
    return updateCheckValue;
  }

  @override
  Future<String> previewServerUpdate(
    String machineId,
    int revision,
    String candidateId,
  ) async {
    updatePreviews.add((revision, candidateId));
    return updatePreviewValue;
  }

  @override
  Future<String> applyServerUpdate(String machineId, String request) async {
    updateApplies.add(request);
    if (updateApplyFails) throw StateError('Connection lost.');
    return updateOutcomeValue;
  }

  @override
  Future<String> serverUpdateStatus(
    String machineId,
    String operationId,
  ) async {
    updateStatusChecks.add(operationId);
    return updateOutcomeValue;
  }

  String storageSettingsValue =
      '{"infrastructure":{"storage_path":"/var/lib/kanto/attachments","vector_kind":"edge"},"usage":{"sqlite":{"bytes":1153434,"complete":true},"local_files":{"bytes":262144,"complete":false},"attachment_count":2,"attachment_stored_bytes":512,"saved_count":4,"retention":{"usage_cache_days":30}}}';
  @override
  Future<String> storageSettings(String machineId) async =>
      storageSettingsValue;

  final List<String> secretSaves = [];
  final List<(String, int)> secretRevokes = [];
  final List<(String, int)> secretDeletes = [];
  bool secretSaveFails = false;

  /// Saves like the service: the row comes back with the next revision and
  /// replaces the stored one.
  @override
  Future<api.SecretRow> saveSecret(String machineId, String request) async {
    if (secretSaveFails) throw StateError('Secret changed elsewhere.');
    secretSaves.add(request);
    final body = jsonDecode(request) as Map<String, dynamic>;
    final definition = body['definition'] as Map<String, dynamic>;
    final id = body['id'] as String;
    final row = api.SecretRow(
      id: id,
      revision: ((body['expected_revision'] as int?) ?? 0) + 1,
      name: definition['name'] as String,
      state: 'Configured',
      definition: jsonEncode(definition),
    );
    final at = secretsValue.indexWhere((secret) => secret.id == id);
    secretsValue = [
      for (final secret in secretsValue)
        if (secret.id == id) row else secret,
      if (at < 0) row,
    ];
    return row;
  }

  @override
  Future<void> revokeSecret(String machineId, String id, int revision) async {
    secretRevokes.add((id, revision));
    secretsValue = [
      for (final secret in secretsValue)
        if (secret.id == id)
          api.SecretRow(
            id: id,
            revision: revision + 1,
            name: secret.name,
            state: 'Revoked',
            definition: secret.definition,
          )
        else
          secret,
    ];
  }

  @override
  Future<void> deleteSecret(String machineId, String id, int revision) async {
    secretDeletes.add((id, revision));
    secretsValue = [
      for (final secret in secretsValue)
        if (secret.id != id) secret,
    ];
  }

  @override
  Future<api.AppearanceOptions> appearanceOptions() async =>
      api.AppearanceOptions(
        scales: Uint16List.fromList([80, 90, 100, 110, 125, 150]),
        codeSizeMin: 10,
        codeSizeMax: 18,
      );

  @override
  Future<void> saveDevicePreferences(api.DevicePreferences value) async {
    if (devicePreferencesSaveFails) {
      throw StateError("Couldn't save phone settings.");
    }
    devicePreferencesSaves.add(value);
    devicePreferencesValue = value;
  }

  @override
  Future<api.PhoneCheckout> phoneCheckout(String machineId, int chatId) async =>
      const api.PhoneCheckout(
        directoryId: 'dir',
        branch: 'main',
        path: '/project',
        branches: [],
        worktrees: [],
        agentPicks: true,
      );
  @override
  Future<api.PhoneCheckoutIssue?> phoneSelectCheckout(
    String machineId,
    int chatId, {
    required String directoryId,
    api.PhoneBranch? branch,
    String? worktree,
    required bool stash,
  }) async => null;
  @override
  Future<api.PhoneDirectory> phoneFiles(
    String machineId,
    int chatId,
    String path, {
    String? cursor,
  }) async => const api.PhoneDirectory(entries: [], truncated: false);
  @override
  Future<api.PhoneFile> phoneOpenFile(
    String machineId,
    int chatId,
    String path,
  ) => throw UnimplementedError('phoneOpenFile');
  @override
  Future<api.PhoneFile?> phoneSaveFile(
    String machineId,
    int chatId,
    api.PhoneFile file,
  ) => throw UnimplementedError('phoneSaveFile');
  @override
  Future<api.PhoneTerminalScope> phoneTerminalScope(
    String machineId,
    int chatId,
  ) => throw UnimplementedError('phoneTerminalScope');
  @override
  Future<api.PhoneTerminalView> phoneStartTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String operationId,
    int cols,
    int rows, {
    required bool fullHostAccess,
  }) => throw UnimplementedError('phoneStartTerminal');
  @override
  Future<api.PhoneTerminalView> phoneReadTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId, {
    BigInt? afterRevision,
  }) => throw UnimplementedError('phoneReadTerminal');
  @override
  Future<api.PhoneTerminalView> phoneTerminalInput(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId,
    BigInt sequence,
    String text, {
    bool close = false,
    bool paste = false,
  }) => throw UnimplementedError('phoneTerminalInput');
  @override
  Future<api.PhoneTerminalView> phoneResizeTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId,
    BigInt sequence,
    int cols,
    int rows,
  ) => throw UnimplementedError('phoneResizeTerminal');
  @override
  String? phoneEncodeTerminalKey(
    String key, {
    required bool ctrl,
    required bool alt,
    required bool shift,
    required bool keypad,
    required bool applicationCursor,
    required bool applicationKeypad,
  }) => switch ((key, ctrl, applicationCursor)) {
    ('c', true, _) => '\x03',
    ('d', true, _) => '\x04',
    ('Up', false, true) => '\x1bOA',
    ('Up', false, false) => '\x1b[A',
    ('Down', false, true) => '\x1bOB',
    ('Down', false, false) => '\x1b[B',
    ('Tab', false, _) => '\t',
    ('Escape', false, _) => '\x1b',
    _ => null,
  };
  List<api.PhoneWorker> workers = const [];
  @override
  Future<api.PhoneWorkers?> phoneSubagents(
    String machineId,
    int chatId,
  ) async =>
      api.PhoneWorkers(rootChatId: chatId, workers: workers, more: false);
  @override
  Future<String> phoneBrowserProfiles(String machineId) async => """
    {"revision":0,"default_profile":"default","agent_profile":null,"profiles":[
      {"id":"default","name":"Default"},{"id":"personal","name":"Personal"},
      {"id":"work","name":"Work"}
    ]}
    """;

  @override
  Future<String> phoneChangeBrowserProfiles(
    String machineId,
    String requestJson,
  ) => throw UnimplementedError('phoneChangeBrowserProfiles');

  int browsingDataClears = 0;
  bool clearBrowsingDataFails = false;

  /// The chat's desktop as the fake machine reports it, and every call.
  api.PhoneDesktopView desktop = const api.PhoneDesktopView(
    state: 'stopped',
    humanHolding: false,
    agentBusy: false,
  );
  final desktopActions = <api.PhoneDesktopAction>[];

  /// Actions the desktop refuses, by kind (`start`, `take`, …).
  final Set<String> refuseDesktop = {};

  /// The picture each Frame returns.
  String? desktopJpeg;

  @override
  Future<api.PhoneDesktopView> phoneDesktop(
    String machineId,
    int chatId,
    api.PhoneDesktopAction action,
  ) async {
    desktopActions.add(action);
    final kind = action.runtimeType.toString().split('_').last.toLowerCase();
    if (refuseDesktop.contains(kind)) throw StateError('private detail');
    final view = desktop;
    desktop = switch (action) {
      api.PhoneDesktopAction_Start() => api.PhoneDesktopView(
        state: 'running',
        sessionId: 'desktop-1',
        humanHolding: false,
        agentBusy: view.agentBusy,
      ),
      api.PhoneDesktopAction_Take() => api.PhoneDesktopView(
        state: view.state,
        sessionId: view.sessionId,
        humanHolding: true,
        lease: 'lease-1',
        agentBusy: false,
      ),
      api.PhoneDesktopAction_Release() => api.PhoneDesktopView(
        state: view.state,
        sessionId: view.sessionId,
        humanHolding: false,
        agentBusy: view.agentBusy,
      ),
      _ => view,
    };
    return action is api.PhoneDesktopAction_Frame
        ? api.PhoneDesktopView(
            state: desktop.state,
            sessionId: desktop.sessionId,
            humanHolding: desktop.humanHolding,
            lease: desktop.lease,
            agentBusy: desktop.agentBusy,
            jpeg: desktopJpeg,
          )
        : desktop;
  }

  @override
  Future<int> phoneClearBrowsingData(String machineId) async {
    if (clearBrowsingDataFails) throw StateError('private detail');
    browsingDataClears++;
    return 2;
  }

  /// Each output read, newest last; the test feeds the newest through
  /// [jobOutput].
  final jobOutputReads = <({String jobId, int? afterOffset})>[];
  StreamController<api.PhoneJobOutputUpdate>? jobOutput;
  final stoppedJobs = <String>[];
  bool refuseStopJob = false;

  @override
  Stream<api.PhoneJobOutputUpdate> phoneWatchJobOutput(
    String machineId,
    int chatId,
    String jobId, {
    int? afterOffset,
  }) {
    jobOutputReads.add((jobId: jobId, afterOffset: afterOffset));
    final output = jobOutput = StreamController<api.PhoneJobOutputUpdate>();
    return output.stream;
  }

  @override
  Future<void> stopBackgroundJob(
    String machineId,
    int chatId,
    String jobId,
  ) async {
    if (refuseStopJob) throw StateError('private detail');
    stoppedJobs.add(jobId);
  }

  /// Each read of a chat's background commands in turn; the last repeats.
  final backgroundJobReads = <List<api.PhoneBackgroundJob>>[];
  int backgroundJobCalls = 0;

  @override
  Future<List<api.PhoneBackgroundJob>> chatBackgroundJobs(
    String machineId,
    int chatId,
  ) async {
    backgroundJobCalls += 1;
    if (backgroundJobReads.isEmpty) return const [];
    return backgroundJobReads.length == 1
        ? backgroundJobReads.single
        : backgroundJobReads.removeAt(0);
  }

  @override
  Stream<api.PhoneBrowserUpdate> phoneWatchBrowser(
    String machineId, {
    String profile = 'sandbox',
    PhoneLive? live,
  }) => const Stream.empty();

  /// The texture new live pictures draw on; null for none.
  int? liveTexture;

  /// Whether new live pictures' input channels are open.
  bool liveOpen = false;

  /// Every live picture made, oldest first.
  final List<FakePhoneLive> lives = [];

  @override
  PhoneLive newPhoneLive() {
    final live = FakePhoneLive(texture: liveTexture, open: liveOpen);
    lives.add(live);
    return live;
  }

  @override
  Future<String> phoneBrowserGrant(
    String machineId,
    String profile,
    String grant,
  ) => throw UnimplementedError('phoneBrowserGrant');
  @override
  Future<api.PhoneBrowserView> phoneBrowserControl(
    String machineId,
    bool take,
    List<int> lease, {
    String profile = 'sandbox',
  }) => throw UnimplementedError('phoneBrowserControl');
  @override
  Future<api.PhoneBrowserView> phoneBrowserInput(
    String machineId,
    List<int> lease,
    api.PhoneBrowserAction action, {
    String profile = 'sandbox',
    String text = '',
    double x = 0,
    double y = 0,
  }) => throw UnimplementedError('phoneBrowserInput');

  /// The dashboard's runs; [runsList] returns those overlapping the window.
  List<api.RunHistoryRow> historyRuns = [];
  final List<({int from, int to, int? before})> runQueries = [];
  @override
  Future<api.RunHistoryPage> runsList(
    String machineId, {
    required int from,
    required int to,
    int? before,
    required int limit,
  }) async {
    runQueries.add((from: from, to: to, before: before));
    final rows = historyRuns.where((run) {
      final end = run.settledAt ?? to;
      return run.createdAt < to && end >= from;
    }).toList()..sort((a, b) => b.createdAt.compareTo(a.createdAt));
    return api.RunHistoryPage(runs: rows);
  }

  final List<String> dismissed = [];
  @override
  Future<void> attentionDismiss(String machineId, String eventId) async {
    dismissed.add(eventId);
  }

  final List<String> reconnected = [];

  /// When set, actions fail with this message, as a machine refusal would.
  String? refuse;
  @override
  Future<void> connectorReconnect(String machineId, String connectionId) async {
    if (refuse != null) throw refuse!;
    reconnected.add(connectionId);
  }

  List<api.ProjectName> projectNamesValue = [];
  @override
  Future<List<api.ProjectName>> projectNames(String machineId) async =>
      projectNamesValue;

  List<api.BotChangeInfo> botChanges = [];
  @override
  Future<List<api.BotChangeInfo>> listBotChanges(String machineId) async =>
      botChanges;

  final List<String> discarded = [];
  @override
  Future<void> discardBotChanges(
    String machineId,
    String botId,
    String projectId, {
    required String expectedRevision,
  }) async {
    discarded.add('$botId:$projectId');
  }

  final List<String> merged = [];
  @override
  Future<String> mergeBotChanges(
    String machineId,
    String botId,
    String projectId,
  ) async {
    if (refuse != null) throw refuse!;
    merged.add('$botId:$projectId');
    return 'Merged';
  }

  final List<String> uploads = [];

  @override
  Future<api.AttachmentInfo> uploadAttachment(
    String machineId,
    int chatId,
    String name,
    String contentType,
    List<int> bytes,
  ) async {
    uploads.add(name);
    return api.AttachmentInfo(
      id: 'att-${uploads.length}',
      name: name,
      contentType: contentType,
      size: BigInt.from(bytes.length),
      sizeLabel: '${(bytes.length + 1023) ~/ 1024} KB',
    );
  }
}

/// This phone's settings, from the bridge's defaults unless a test changes them.
api.DevicePreferences phonePreferences({
  api.PhoneTheme theme = api.PhoneTheme.system,
  int scale = 100,
  int codeSize = 12,
  api.PhoneMotion motion = api.PhoneMotion.system,
  api.PhoneThinkingView thinking = api.PhoneThinkingView.full,
  bool expandReasoning = false,
  bool confirmDelete = true,
  api.PhoneChatWidth chatWidth = api.PhoneChatWidth.reading,
  api.PhoneSendShortcut sendShortcut = api.PhoneSendShortcut.controlEnter,
  bool clipboardCopy = true,
}) => api.DevicePreferences(
  showStats: false,
  showContextInjection: false,
  theme: theme,
  scale: scale,
  codeSize: codeSize,
  motion: motion,
  toolCalls: api.PhoneToolCallView.minimal,
  thinking: thinking,
  expandReasoning: expandReasoning,
  confirmDelete: confirmDelete,
  chatWidth: chatWidth,
  codemodeCalls: api.PhoneCodemodeCallView.tools,
  sendShortcut: sendShortcut,
  clipboardCopy: clipboardCopy,
  startupDestination: api.PhoneStartupDestination.lastChat,
);

/// A tool with no saved rule: built-in tools ask as the chat's access level
/// says, MCP and extension tools start off.
api.ToolRuleRow _defaultToolRow(String tool) {
  final added = tool.startsWith('mcp:') || tool.startsWith('extension:');
  return api.ToolRuleRow(
    tool: tool,
    approval: added ? api.PhoneApproval.off : api.PhoneApproval.ask,
    builtIn: !added,
    saved: false,
  );
}

/// One provider with two models, nothing set, and a small prompt library.
api.ModelRulesPage _defaultModelRules() => api.ModelRulesPage(
  revision: 1,
  all: const api.PhoneModelRule(),
  providers: [
    api.ModelRuleProvider(
      id: 'openai',
      label: 'OpenAI',
      compactsOnServer: true,
      rule: const api.PhoneModelRule(),
      models: [
        api.ModelRuleModel(
          id: 'gpt-5.5',
          label: 'GPT-5.5',
          contextWindow: BigInt.from(409600),
          efforts: 4,
          accounts: const ['Work OpenAI'],
          rule: const api.PhoneModelRule(),
        ),
        api.ModelRuleModel(
          id: 'gpt-5.5-mini',
          label: 'GPT-5.5 mini',
          contextWindow: BigInt.from(204800),
          efforts: 2,
          accounts: const ['Work OpenAI'],
          rule: const api.PhoneModelRule(),
        ),
      ],
    ),
  ],
  prompts: const [
    api.LibraryPromptRow(
      id: 'kanto-compaction',
      name: 'Compaction',
      part_: api.PhonePromptPart.system,
      body: 'Keep the goal, the decisions and the open work.',
      everyone: [],
    ),
    api.LibraryPromptRow(
      id: 'terse',
      name: 'Terse replies',
      part_: api.PhonePromptPart.system,
      body: 'Answer in as few words as the question needs.',
      everyone: [],
    ),
    api.LibraryPromptRow(
      id: 'kanto-system',
      name: 'Kanto',
      part_: api.PhonePromptPart.system,
      body: 'You run inside Kanto.',
      everyone: [api.PhonePromptPart.system],
    ),
  ],
);

/// A live picture the test drives: its texture and whether its channel is
/// open. Input goes on the channel only while it is.
class FakePhoneLive implements PhoneLive {
  FakePhoneLive({this.texture, this.open = false});

  int? texture;
  bool open;
  bool? shown;
  bool disposed = false;
  int reportsAsked = 0;
  final List<({double x, double y, double width, double height})> taps = [];
  final List<({double dx, double dy})> pans = [];
  final List<({int usage, bool down})> keys = [];
  final List<String> texts = [];

  @override
  Future<int?> attachTexture() async => texture;

  @override
  void visible(bool visible) => shown = visible;

  @override
  void reportNext() => reportsAsked++;

  @override
  bool tap(List<int> lease, double x, double y, double width, double height) {
    if (!open || disposed) return false;
    taps.add((x: x, y: y, width: width, height: height));
    return true;
  }

  @override
  bool pan(
    List<int> lease,
    double x,
    double y,
    double width,
    double height,
    double dx,
    double dy,
    double pageWidth,
  ) {
    if (!open || disposed) return false;
    pans.add((dx: dx, dy: dy));
    return true;
  }

  @override
  bool key(
    List<int> lease, {
    required int usage,
    String? character,
    required bool down,
    required bool shift,
    required bool shortcut,
  }) {
    if (!open || disposed) return false;
    keys.add((usage: usage, down: down));
    return true;
  }

  @override
  String text(List<int> lease, String text) {
    if (!open || disposed) return text;
    texts.add(text);
    return '';
  }

  @override
  String? keyName(int usage) => const {
    0x00070028: 'Enter',
    0x0007002a: 'Backspace',
    0x000700e1: 'Shift',
  }[usage];

  @override
  api.PhoneLiveStats? stats() => null;

  @override
  void dispose() => disposed = true;
}
