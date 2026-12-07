import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/services.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart'
    as frb
    show Int64List;

import 'rust/api.dart' as api;

export 'rust/api.dart' show FailedRunNotice;

enum SettingsSaveRefusal implements Exception {
  conflict,
  hookRefused,
  connectorRefused,
  connectorConflict,
  connectorRemoved,
  mcpConflict,
}

class MemorySaveUnconfirmed implements Exception {
  const MemorySaveUnconfirmed();
}

/// One browser screen's live picture and input. The picture is drawn on a
/// platform texture; taps, drags and keys go on the live channel. Every input
/// call returns false when it did not go there, and the screen then sends the
/// same input as an HTTP command.
abstract class PhoneLive {
  /// Makes the texture the live picture is drawn on. Null where there is none.
  Future<int?> attachTexture();

  /// The browser is on screen.
  void visible(bool visible);

  /// The screen dropped its picture: report the next one.
  void reportNext();

  /// A tap at [x], [y] on the page picture shown [width] x [height].
  bool tap(List<int> lease, double x, double y, double width, double height);

  /// A finger at [x], [y] dragging the page picture by [dx], [dy];
  /// [pageWidth] is the page's width in CSS pixels.
  bool pan(
    List<int> lease,
    double x,
    double y,
    double width,
    double height,
    double dx,
    double dy,
    double pageWidth,
  );

  /// A hardware keyboard key by its USB HID usage.
  bool key(
    List<int> lease, {
    required int usage,
    String? character,
    required bool down,
    required bool shift,
    required bool shortcut,
  });

  /// The key name to press over HTTP for a key that types no text.
  String? keyName(int usage);

  /// Text from the page keyboard. Returns what did not go on the live channel,
  /// for the screen to type over HTTP; empty when all of it went.
  String text(List<int> lease, String text);

  /// The decoder drawing the picture and its counts, for the log.
  api.PhoneLiveStats? stats();

  /// Releases the texture and the live picture.
  void dispose();
}

final class RustPhoneLive implements PhoneLive {
  RustPhoneLive() : live = api.newPhoneLive();

  static const _textures = MethodChannel('bot.kanto.flutter/browser_live');
  final api.PhoneLive live;
  int? _texture;
  bool _disposed = false;

  @override
  Future<int?> attachTexture() async {
    if (_disposed || _texture != null) return _texture;
    final int? id;
    try {
      id = await _textures.invokeMethod<int>('create');
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
    if (id == null) return null;
    if (_disposed || _texture != null) {
      unawaited(_release(id));
      return _texture;
    }
    _texture = id;
    api.phoneLiveTexture(live: live, texture: id);
    return id;
  }

  Future<void> _release(int id) async {
    try {
      await _textures.invokeMethod<void>('release', id);
    } on MissingPluginException {
      // No texture plugin: nothing to release.
    } on PlatformException {
      // The texture went with its engine.
    }
  }

  @override
  void visible(bool visible) {
    if (!_disposed) api.phoneLiveVisible(live: live, visible: visible);
  }

  @override
  void reportNext() {
    if (!_disposed) api.phoneLiveReportNext(live: live);
  }

  @override
  bool tap(List<int> lease, double x, double y, double width, double height) =>
      !_disposed &&
      api.phoneLiveTap(
        live: live,
        lease: Uint8List.fromList(lease),
        x: x,
        y: y,
        width: width,
        height: height,
      );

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
  ) =>
      !_disposed &&
      api.phoneLivePan(
        live: live,
        lease: Uint8List.fromList(lease),
        x: x,
        y: y,
        width: width,
        height: height,
        dx: dx,
        dy: dy,
        pageWidth: pageWidth,
      );

  @override
  bool key(
    List<int> lease, {
    required int usage,
    String? character,
    required bool down,
    required bool shift,
    required bool shortcut,
  }) =>
      !_disposed &&
      api.phoneLiveKey(
        live: live,
        lease: Uint8List.fromList(lease),
        usage: usage,
        character: character,
        down: down,
        shift: shift,
        shortcut: shortcut,
      );

  @override
  String? keyName(int usage) => api.phoneLiveKeyName(usage: usage);

  @override
  String text(List<int> lease, String text) => _disposed
      ? text
      : api.phoneLiveText(
          live: live,
          lease: Uint8List.fromList(lease),
          text: text,
        );

  @override
  api.PhoneLiveStats? stats() =>
      _disposed ? null : api.phoneLiveStats(live: live);

  @override
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    final texture = _texture;
    _texture = null;
    // The decoder stops drawing before the texture goes.
    api.phoneLiveTexture(live: live, texture: 0);
    if (texture != null) unawaited(_release(texture));
    live.dispose();
  }
}

/// Phone display values and the unchanged redacted report for copying.
class PhoneDiagnostics {
  PhoneDiagnostics.decode(String json)
    : report = jsonDecode(json) as Map<String, dynamic>;

  final Map<String, dynamic> report;
  DateTime? get observedAt => _date(report['observed_at']);

  Iterable<(String, String?)> get checks sync* {
    for (final check in report['checks'] as List<dynamic>) {
      final name = switch (check['name']) {
        'Canonical SQLite' => 'Storage',
        'Active work' => 'Active work',
        'Provider/connector reachability' => 'Connections',
        _ => null,
      };
      if (name == null) continue;
      final state = switch (check['state']) {
        'available' => 'Available',
        'unavailable' => 'Unavailable',
        'present' => 'Present',
        'not observed' => 'Not observed',
        'not tested' => 'Not tested',
        _ => null,
      };
      yield (name, state);
    }
  }

  Iterable<(DateTime?, Object?, Object?)> get events sync* {
    for (final event in report['events'] as List<dynamic>) {
      yield (_date(event['at']), event['operation'], event['outcome']);
    }
  }

  static DateTime? _date(Object? seconds) {
    // Dart DateTime supports at most 100,000,000 days from the epoch.
    const limit = 8640000000000;
    if (seconds is! int || seconds < -limit || seconds > limit) return null;
    return DateTime.fromMillisecondsSinceEpoch(seconds * 1000, isUtc: true);
  }
}

class PasswordSaveRefusal implements Exception {
  const PasswordSaveRefusal(this.message);

  final String message;
}

// FRB transports these errors as strings. Convert codes before they reach UI.
Future<T> _settingsCall<T>(Future<T> call) async {
  try {
    return await call;
  } on String catch (error) {
    switch (error) {
      case 'settings_conflict':
        throw SettingsSaveRefusal.conflict;
      case 'hook_refused':
        throw SettingsSaveRefusal.hookRefused;
      case 'connector_refused':
        throw SettingsSaveRefusal.connectorRefused;
      case 'connector_conflict':
        throw SettingsSaveRefusal.connectorConflict;
      case 'connector_removed':
        throw SettingsSaveRefusal.connectorRemoved;
      case 'mcp_conflict':
        throw SettingsSaveRefusal.mcpConflict;
      case 'memory_save_unconfirmed':
        throw const MemorySaveUnconfirmed();
    }
    const prefix = 'password: ';
    if (error.startsWith(prefix)) {
      throw PasswordSaveRefusal(error.substring(prefix.length));
    }
    rethrow;
  }
}

/// Everything the screens need from the native client. The app uses
/// [RustKantoBridge]; widget tests substitute a fake.
class InvalidPhonePreferences implements Exception {
  const InvalidPhonePreferences();
}

abstract interface class KantoBridge {
  /// Gives the Rust side the app's private files directory. Runs before pairing.
  Future<void> initialize();

  Future<List<api.MachineSummary>> pairedMachines();

  Future<api.MachineDetails> machineDetails(String machineId);

  bool isPairingTicket(String ticket);
  Future<api.MachineSummary?> pairMachine(String ticket);

  Future<List<api.ProjectGroup>> listChats(String machineId);
  Future<api.ChatSidebar> chatSidebar(String machineId, {String? after});
  Future<api.RememberedChatSummary?> rememberedChat(
    String machineId,
    int chatId,
  );

  /// The project chat a bot asked: how it is doing and what it answered.
  Future<api.AskedChatView> askedProjectChat(String machineId, int chatId);
  Future<int> placeChat(
    String machineId,
    int chatId,
    int anchorId,
    bool after,
    int revision,
  );

  Future<int> createChat(String machineId, int? projectId);

  /// A new chat with [botId] as its bot, made in one step.
  Future<int> createChatWithBot(String machineId, String botId);
  Future<int> createProject(String machineId, String title);
  Future<List<api.BotInfo>> listBots(String machineId);
  Future<List<api.BotPoolChoice>> botPoolChoices(String machineId);
  Future<bool> saveBot(String machineId, api.BotInfo bot);

  /// The registered project directories a bot can be given.
  Future<List<api.ProjectChoice>> botProjects(String machineId);
  Future<void> deleteBot(String machineId, String id);

  /// Deletes a bot; with [deleteProjects] the projects it made leave your
  /// projects too (their files and chats stay), otherwise they become yours.
  Future<void> deleteBotWithProjects(
    String machineId,
    String id, {
    required bool deleteProjects,
  });

  /// The chats a bot started, newest first, a page at a time.
  Future<api.BotStartedChatsPage> botStartedChats(
    String machineId,
    String id, {
    int? before,
  });

  /// What is deleted with a bot: its schedules, channel links and own secrets.
  Future<api.BotBelongingsView> botBelongings(String machineId, String id);

  /// How many saved hooks are scoped to this bot.
  Future<int> botHookCount(String machineId, String id);

  /// The projects a bot made, which it always reaches Live.
  Future<List<String>> botMadeProjects(String machineId, String id);

  /// How a bot's own copy of a project is made on this machine.
  /// Throws `settings_conflict` when the settings changed since [revision].
  Future<List<String>> addChatBot(String machineId, int chatId, String botId);

  /// Previews for each bot's own newest chat and the loaded group chats.
  Future<List<api.LatestWords>> latestWords(
    String machineId,
    List<int> groupChats,
  );

  /// What needs the person on one machine.
  Future<api.AttentionFeed> attentionList(String machineId);

  /// One machine's live changes; cancel the subscription to stop.
  Stream<api.MachineUpdate> watchMachine(String machineId);
  Future<void> markChatSeen(String machineId, int chatId, int through);
  Future<String?> greetingHint(String machineId, int chatId);

  Future<api.ChatEditSnapshot> chatEditSnapshot(String machineId, int chatId);

  Future<bool> editChat(
    String machineId,
    int chatId,
    String expectedTitle,
    int? projectId,
    String? title,
    int lastMessageId,
  );
  Future<void> moveChat(
    String machineId,
    int chatId,
    int? projectId,
    int? expectedProjectId,
  );
  Future<api.ChatSummary> forkChat(String machineId, int chatId, int messageId);
  Future<String> attachmentDirectory(String machineId, String id);
  Future<Uint8List?> attachmentPreview(
    String machineId,
    String id,
    bool expanded,
  );

  api.GoalIntent? parseGoalCommand(String text);

  Future<api.ChatGoal> applyChatGoal(
    String machineId,
    int chatId,
    api.GoalIntent intent, {
    int? expectedRevision,
  });

  /// Saved error rows can carry a failed run notice for the selected machine.
  Future<api.ChatHistory> openChat(String machineId, int chatId);
  Future<api.PhoneUsageLimit> readChatUsageLimit(
    String machineId,
    int chatId,
    String runId,
  );
  Future<api.PhoneUsageLimit> setChatResumeAtReset(
    String machineId,
    int chatId,
    String runId,
    bool on,
  );
  Future<List<api.PhoneUsageAccount>> chatUsageAccounts(
    String machineId,
    int chatId,
    String runId,
  );
  Future<api.PhoneUsageLimit> resumeChatOnAccount(
    String machineId,
    int chatId,
    String runId,
    String accountId,
  );

  /// Older saved rows carry the same notice metadata as the initial page.
  Future<api.EarlierRows> earlierRows(String machineId, int chatId, int before);

  Future<api.DraftState> loadDraft(String machineId, int chatId);

  Future<api.DraftState> saveDraft(
    String machineId,
    int chatId,
    int expectedRevision,
    String text,
  );

  Future<api.SendOutcome> sendMessage(
    String machineId,
    int chatId,
    String text,
    int draftRevision,
    List<String> attachmentIds,
    String speed, {
    String? botId,
    bool readOnly = false,
  });

  Future<api.SendOutcome> sendQueuedMessage(
    String machineId,
    int chatId,
    String text,
    List<String> attachmentIds,
    String speed,
    String clientId, {
    String? botId,
  });

  /// Pass the same retry request with [readOnly] to check an uncertain result.
  Future<String> retryFailedTurn(
    String machineId,
    String request, {
    required bool readOnly,
  });

  Future<void> steerChat(
    String machineId,
    int chatId,
    String runId,
    String text,
    List<String> attachmentIds,
    String clientId,
  );

  Future<bool> dismissQuestion(
    String machineId,
    String runId,
    String questionId,
  );

  Future<void> answerQuestion(
    String machineId,
    int chatId,
    String questionId,
    List<List<int>> selected,
    List<String> other,
  );

  Future<void> answerBotAsk(String machineId, String askId, bool allow);

  Future<void> stopRun(String machineId, String runId);

  Stream<api.RunUpdate> watchRun(
    String machineId,
    int chatId,
    String runId,
    int afterSequence,
  );

  /// The agents the runtime has configured.
  Future<List<api.AgentChoice>> agents(String machineId);

  /// Conversation models grouped by their exact accounts.
  Future<api.ModelMenu> modelMenu(String machineId);

  /// The agent, model, effort and access a chat runs with, or null before it has any.
  Future<api.ChatRuntime?> chatRuntime(String machineId, int chatId);

  /// An explicit model pick replaces the chat's saved model selection.
  Future<void> saveChatRuntime(
    String machineId,
    int chatId, {
    required String agentId,
    required String providerId,
    required String modelId,
    required String effort,
    api.PhoneModelSelection? modelSelection,
  });

  List<api.AccessOption> get accessOptions;
  Future<void> saveChatAccess(
    String machineId,
    int chatId,
    api.AccessChoice access,
  );

  /// The projects a chat can open in; the value "" is the default project.
  Future<List<api.ProjectChoice>> projects(String machineId);

  Future<api.ProjectChoice?> openProject(
    String machineId,
    int chatId,
    String value,
  );

  /// Renames a saved project; [expectedTitle] is the name the page showed.
  Future<api.ProjectChoice> renameProject(
    String machineId, {
    required int projectId,
    required String directoryId,
    required String expectedTitle,
    required String title,
  });

  /// Takes a saved project off the list. Its chats and files stay.
  Future<void> forgetProject(
    String machineId, {
    required int projectId,
    required String directoryId,
  });

  /// Points a saved project at the folder it was moved to on the machine.
  /// [expectedPath] is the path the page showed; files never move.
  Future<api.ProjectChoice> relocateProject(
    String machineId, {
    required int projectId,
    required String directoryId,
    required String expectedPath,
    required String path,
  });

  /// How many hooks and skills a saved project has of its own.
  Future<api.ProjectToolCountsView> projectToolCounts(
    String machineId, {
    required int projectId,
    required String directoryId,
  });

  /// Gives one of your secrets to a saved project, or takes it back.
  Future<void> setProjectSecretGrant(
    String machineId, {
    required api.SecretRow secret,
    required int projectId,
    required String directoryId,
    required bool granted,
  });

  /// The chat's context window and cost, or null before it has any.
  Future<api.ContextUsage?> contextUsage(String machineId, int chatId);

  /// The saved project or the chat's private workspace, if one has been prepared.
  Future<api.ProjectChoice?> chatProject(String machineId, int chatId);

  Future<bool> workspaceReady(String machineId, int chatId);

  Future<String?> savedFilesDirectory(String machineId, int chatId);

  /// Uploads a picked file into the chat, for the next send.
  Future<api.AttachmentInfo> uploadAttachment(
    String machineId,
    int chatId,
    String name,
    String contentType,
    List<int> bytes,
  );

  /// This phone's saved name and picture and how many machines still need the
  /// name, or null before one is saved.
  Future<api.DeviceProfileInfo?> deviceProfile();

  /// Saves this phone's name and picture; a null [avatar] removes it.
  Future<api.DeviceProfileInfo> saveDeviceProfile({
    required String name,
    String? avatar,
  });

  /// The account a machine reports for this phone's session, and whether it has an owner password.
  Future<api.AccountStatus> accountStatus(String machineId);

  /// Sets the owner password on a machine. Replacing one needs the current password.
  Future<void> saveOwnerPassword({
    required String machineId,
    String? currentPassword,
    required String password,
    required String repeat,
  });

  /// This phone's display settings.
  Future<String> notificationPage(String machineId, BigInt? after);
  Future<String> shortcutSettings();
  Future<String> previewShortcutSettings(String overrides);

  Future<String> saveShortcutSettings(String overrides);
  Future<String> hooksList(String machineId);
  Future<String> hookIdentity(String machineId);
  Future<String> saveHook(String machineId, String request);
  Future<String> enableHook(String machineId, String request);
  Future<String> deleteHook(String machineId, String request);
  Future<String> duplicateHook(String machineId, String request);
  Future<String> previewHookImport(String request);
  Future<String> importHooks(String machineId, String request);
  Future<String> hookActivity(String machineId, String request);
  Future<String> previewHookTest(String machineId, String id, int revision);
  Future<String> testHook(String machineId, String request);

  Future<api.DevicePreferences> devicePreferences({bool reset = false});

  /// Saves this phone's display settings.
  Future<void> saveDevicePreferences(api.DevicePreferences value);

  /// The interface scales and code sizes this phone offers.
  Future<api.AppearanceOptions> appearanceOptions();

  /// Every provider account on the machine, with the words and actions the shared rules give them.
  Future<api.AccountsPage> providerAccountsPage(String machineId);

  /// The providers the phone can add an API-key connection for.
  Future<List<api.ProviderChoice>> apiKeyProviders();

  /// Save the returned ID with the machine and target before submitting.
  Future<String> newProviderOperationId();

  Future<String> providerAccountUsage({
    required String machineId,
    required String providerId,
    required String accountId,
  });

  Future<api.ProviderAccountRow> renameProviderAccount({
    required String machineId,
    required api.ProviderAccountTarget target,
    required String operationId,
    required String label,
    required bool enabled,
  });

  Future<api.ProviderAccountRow> replaceProviderKey({
    required String machineId,
    required api.ProviderAccountTarget target,
    required String operationId,
    required String label,
    required String credential,
  });

  Future<api.ProviderRefresh> refreshProviderAccount({
    required String machineId,
    required api.ProviderAccountTarget target,
    required String operationId,
  });

  Future<api.ProviderOperations> pendingProviderOperations(String machineId);

  Future<api.ProviderOperation> providerOperationStatus({
    required String machineId,
    required String providerId,
    required String? accountId,
    required api.ProviderOperationKind kind,
    required String operationId,
  });

  Future<List<api.ProviderSignInMethod>> providerSignInMethods();

  Future<api.ProviderSignInAttempt> startProviderSignIn({
    required String machineId,
    required api.ProviderSignInIntent intent,
  });

  Future<api.ProviderSignInAttempt> providerSignInStatus({
    required String machineId,
    required api.ProviderSignInIntent intent,
  });

  Future<void> submitProviderSignInRedirect({
    required String machineId,
    required api.ProviderSignInIntent intent,
    required String redirectUrl,
  });

  /// Pauses or resumes an account. `revision` is the one the page last read.
  Future<void> setProviderAccountEnabled({
    required String machineId,
    required String providerId,
    required String accountId,
    required String label,
    required bool enabled,
    required int revision,
  });

  /// Adds an API-key connection; false is a definite refusal.
  Future<bool> connectApiKeyAccount({
    required String machineId,
    required String providerId,
    required String method,
    required String label,
    required String credential,
    required String operationId,
    required bool retry,
  });

  /// Removes an account.
  Future<void> deleteProviderAccount({
    required String machineId,
    required String providerId,
    required String accountId,
  });

  /// The pools the machine has.
  Future<api.PoolListPage> poolRows(String machineId, {String? after});

  /// The agent profiles the machine has.
  Future<List<api.AgentRow>> agentRows(String machineId);

  Future<String> networkSettings(String machineId);

  Future<String> networkTargets(String machineId);

  Future<String> saveNetworkSettings(String machineId, String request);

  Future<String> backupBots(String machineId);

  Future<String> exportBackup(String machineId, String request);

  Future<String> previewBackupImport(String machineId, String request);

  Future<api.BackupImportOutcome> applyBackupImport(
    String machineId,
    String request,
  );

  Future<String> storageSettings(String machineId);

  /// Saves a secret and returns the saved row with its new revision.
  Future<api.SecretRow> saveSecret(String machineId, String request);

  Future<void> revokeSecret(String machineId, String id, int revision);

  Future<void> deleteSecret(String machineId, String id, int revision);

  Future<String> editorSettings(String machineId);

  Future<String> saveEditorSettings(String machineId, String configuration);

  Future<api.AgentEditor> loadAgentEditor(String machineId, String id);

  /// Saves the agent and returns its id and the revision to save against
  /// next.
  Future<api.AgentSaved> saveAgentEditor(
    String machineId,
    api.AgentEditor request, {
    bool delete = false,
  });

  Future<void> duplicateAgent(String machineId, String id, int revision);

  Future<String> uploadRecording(
    String machineId,
    int chatId,
    String operationId,
    Uint8List bytes,
  );

  Future<String> transcribeRecording(
    String machineId,
    int chatId,
    String operationId,
    String attachment,
    bool resume,
  );

  Future<api.MediaPreferences> loadMediaPreferences(
    String machineId, {
    bool includeChoices = true,
  });

  Future<int> saveMediaPreferences(
    String machineId,
    api.MediaPreferences request,
  );

  /// The machine's tool rules and its built-in tools.
  Future<api.ToolPolicySnapshot> toolRules(String machineId);
  Future<List<api.ToolRuleChoice>> toolRuleChoices(String machineId);

  /// Changes one tool's rule, or every tool of a built-in row. Saves nothing
  /// if the rules changed since [revision].
  Future<api.PhoneRuleSave> saveToolRule({
    required String machineId,
    required String tool,
    required int revision,
    required api.PhoneToolRuleChange change,
  });

  /// The machine's model rules, with the models its ready accounts offer and
  /// its prompt library.
  Future<List<api.PhoneUsedReset>> resetHistory({
    required String machineId,
    required String providerId,
    required String accountId,
  });

  Future<api.PhoneResetOutcome> useSavedReset({
    required String machineId,
    required String providerId,
    required String accountId,
    required String operationId,
  });

  Future<api.ModelRulesPage> modelRules(String machineId);

  /// The machine's prompt library and where each prompt is used.
  Future<api.PhonePromptLibrary> promptLibrary(String machineId);

  /// Adds a library prompt or changes the one with its id. Saves nothing if
  /// the machine's settings changed since [revision].
  Future<api.PhoneLibrarySave> saveLibraryPrompt({
    required String machineId,
    required int revision,
    required api.LibraryPromptRow prompt,
  });

  /// Deletes a library prompt; stacks keep their copies as written text.
  Future<api.PhoneLibrarySave> deleteLibraryPrompt({
    required String machineId,
    required int revision,
    required String id,
  });

  Future<api.PhonePromptStack> promptStack(
    String machineId,
    api.PhoneStackOwner owner,
  );

  /// Replaces an agent's or bot's stack. Saves nothing if the machine's
  /// settings changed since [revision].
  Future<api.PhoneStackSave> savePromptStack({
    required String machineId,
    required int revision,
    required api.PhoneStackOwner owner,
    required List<api.PhonePromptBlock> blocks,
    required int remindEvery,
  });

  /// The system prompt and reminder prompt the owner sends.
  Future<api.PhonePromptPreview> previewPromptStack(
    String machineId,
    api.PhoneStackOwner owner,
  );

  /// Replaces one model rule. Saves nothing if the rules changed since
  /// [revision].
  Future<api.PhoneModelRuleSave> saveModelRule({
    required String machineId,
    required int revision,
    required api.ModelRuleScope scope,
    required api.PhoneModelRule rule,
  });

  /// The ranges the usage page offers.
  Future<List<api.UsageRangeChoice>> usageRanges();

  Future<api.PhoneUsageReport> usageReport(
    String machineId,
    api.PhoneUsageQuery query,
  );

  Future<api.PhoneUsageRequestPage> usageRequests(
    String machineId,
    api.PhoneUsageQuery query,
  );
  Future<api.PhoneUsageRequest> usageRequest(
    String machineId,
    api.PhoneUsageQuery query,
    api.UsageCursor selected,
  );
  Future<api.PhoneUsageExport> exportUsageReport(
    String machineId,
    api.PhoneUsageQuery query,
    api.UsageExportFormat format,
  );

  /// The machine's usage over the last `days` days.
  Future<api.UsageSummary> usageSummary({
    required String machineId,
    required int days,
    String? providerId,
    String search = '',
  });

  /// Each account's plan and state.
  Future<List<api.UsageAccountRow>> usageAccounts(String machineId);

  /// The accounts the Dashboard's Usage section shows.
  Future<api.DashboardAccounts> dashboardAccounts(String machineId);

  /// The days starting at `starts` (local midnights in unix seconds, oldest
  /// first) up to `now`, for the Dashboard's Used card.
  Future<List<api.UsedDay>> usedDays({
    required String machineId,
    required List<int> starts,
    required int now,
    required int utcOffsetMinutes,
  });

  /// How agents remember and the memory agent's model.
  Future<api.MemorySettingsView> memorySettings(String machineId);

  Future<void> saveMemorySettings(
    String machineId,
    api.MemorySettingsView request,
  );

  /// How many things the memory agent knows.
  Future<int> memoryKnowledgeCount(String machineId);

  /// The embedding models offered: this machine's, then each provider's.
  Future<List<api.EmbeddingModelRow>> embeddingModels(String machineId);

  /// Gets a local model ready, downloading it if needed.
  Future<api.EmbeddingSetupView> startEmbedding(
    String machineId,
    int revision,
    String modelId,
  );
  Future<api.EmbeddingSetupView> embeddingSetup(
    String machineId,
    String operationId,
  );

  /// Embeds what it knows again with the saved local model, as [chatId]
  /// sees it. The number of notes queued.
  Future<int> reembedMemory(String machineId, int revision, int chatId);

  /// The share embedded while a rebuild runs; null once nothing waits.
  Future<int?> memoryEmbeddedShare(String machineId, int chatId);

  /// What it knows that matches, as [chatId] sees it.
  Future<api.MemorySearchView> searchMemory(
    String machineId,
    int chatId,
    String query, {
    required bool meaning,
  });

  /// Forgets note [id] at [version], so a newer edit is never forgotten by
  /// accident.
  Future<void> forgetMemory(
    String machineId,
    int chatId,
    String id,
    int version,
  );

  /// The memory agent's answer to [question] about what it knows, as [chatId]
  /// sees it, with the notes it cited.
  Future<api.MemoryAgentAnswerView> askMemoryAgent(
    String machineId,
    int chatId,
    String question,
  );

  /// Forgets everything [chatId] can see; returns how many.
  Future<int> forgetAllMemories(String machineId, int chatId);

  /// Model serving: the switches, port, served models and API keys.
  Future<api.ServingView> modelServing(String machineId);

  /// Saves serving; the reply carries the next revision.
  Future<api.ServingSettings> saveModelServing(
    String machineId,
    api.ServingSettings settings,
  );

  /// Makes an API key. Empty [models] lets it call every served model. The
  /// secret comes back once.
  Future<api.CreatedServingKeyRow> createServingKey(
    String machineId, {
    required String label,
    int? expiresAt,
    List<String> models = const [],
  });

  Future<void> revokeServingKey(String machineId, String id);

  /// Makes a paired machine the one the app opens first.
  Future<void> setDefaultMachine(String machineId);

  /// Stops choosing a machine first.
  Future<void> clearDefaultMachine();

  /// Removes a paired machine from this phone.
  Future<void> forgetMachine(String machineId);

  /// The devices paired with the machine.
  Future<List<api.DeviceRow>> pairedDevices(String machineId);

  /// Revokes a paired device. Returns whether the machine removed it.
  Future<bool> revokeDevice({
    required String machineId,
    required String deviceId,
  });

  /// A pairing ticket for another phone.
  Future<api.PairingOfferView> createPairingOffer(String machineId);

  /// What the connected machine reports about this phone's sign-in and connection.
  Future<api.DiagnosticsView> diagnostics(String machineId);

  /// The schedules that are not removed.
  Future<api.ScheduleListPage> schedulesList(String machineId, {String? after});

  Future<api.ScheduleHistoryPage> scheduleHistory(
    String machineId,
    String id,
    int? before,
  );

  /// Pauses or resumes a schedule.
  Future<void> setSchedulePaused({
    required String machineId,
    required String id,
    required int revision,
    required bool paused,
  });

  /// Runs or skips an occurrence of a schedule set to ask each time.
  Future<void> decideScheduleOccurrence({
    required String machineId,
    required String id,
    required int revision,
    required String occurrenceId,
    required bool run,
  });

  /// Runs a schedule now. A retry of an unconfirmed start passes the same
  /// [operationId].
  Future<void> runScheduleNow({
    required String machineId,
    required String id,
    required int revision,
    required String operationId,
  });

  /// Removes a schedule.
  Future<void> removeSchedule({
    required String machineId,
    required String id,
    required int revision,
  });

  /// The skills the machine has.
  Future<api.PhoneSkillPage> skillsList(
    String machineId, {
    api.PhoneSkillListingScope scope =
        const api.PhoneSkillListingScope.personal(),
    int limit = 100,
    String? cursor,
  });
  Future<void> updateSkill(String machineId, api.PhoneSkillTarget target);
  Future<void> removeSkill(String machineId, api.PhoneSkillTarget target);
  Future<void> transferSkill(
    String machineId,
    api.PhoneSkillTarget source,
    api.PhoneSkillTarget destination, {
    required bool removeOriginal,
  });

  Future<String> previewSkills(String machineId, String source);
  Future<void> installSkill(String machineId, String request);

  /// Turns a skill on or off.
  Future<void> setSkillEnabled({
    required String machineId,
    required String name,
    required bool enabled,
  });

  Future<String> updateSettings(String machineId);
  Future<String> serverLicences(String machineId);
  Future<String> checkServerUpdate(String machineId, int revision);
  Future<String> previewServerUpdate(
    String machineId,
    int revision,
    String candidateId,
  );
  Future<String> applyServerUpdate(String machineId, String request);
  Future<String> serverUpdateStatus(String machineId, String operationId);

  Future<String> poolForm(String machineId);
  Future<void> savePool(String machineId, String request);
  Future<String> machineDefaults(String machineId);
  Future<void> saveMachineDefaults(String machineId, String request);
  Future<String> newScheduleId(String machineId);

  /// Saves a schedule; the answer is the schedule as the machine saved it.
  Future<api.ScheduleRow> saveSchedule(String machineId, String request);
  Future<String> resolveScheduleTime(String machineId, String request);

  /// The time zones a schedule can use, with this phone's own when listed.
  api.ScheduleZones scheduleTimeZones();

  /// The machine's saved workflows, for an After an event schedule.
  Future<List<api.ScheduleWorkflowRow>> scheduleWorkflows(String machineId);
  Future<String> providerTools(String machineId);
  Future<void> updateProviderTool(String machineId, String request);
  Future<api.PhoneConnectorDetail> saveConnector(
    String machineId,
    String request,
  );
  Future<api.PhoneConnectorDetail> connectorDetail(
    String machineId,
    String connectionId,
  );
  Future<String> checkConnectorCredentials(String machineId, String request);
  Future<void> activateConnector(String machineId, String request);

  /// A pair code for a saved, active connector at [revision].
  Future<api.ConnectorPairCodeView> connectorPairCode(
    String machineId,
    String connectionId,
    int revision,
  );

  /// The chats that sent the current pair code; nothing is granted yet.
  Future<List<api.PhoneConnectorPairCandidate>> connectorPairCandidates(
    String machineId,
    String connectionId,
    int revision,
  );

  Future<void> removeConnector(
    String machineId,
    String connectionId,
    int revision,
  );
  Future<api.PhoneConnectorDelivery> testConnectorMessage(
    String machineId,
    api.PhoneConnectorTest request,
  );
  Future<api.PhoneConnectorActivityPage> connectorActivity(
    String machineId,
    String connectionId,
    int after,
    int limit,
  );
  Future<api.PhoneSenderGrantPage> connectorSenderGrants(
    String machineId,
    String connectionId,
    String? after,
    int limit,
  );
  Future<api.PhoneSenderGrantReceipt> saveConnectorSenderGrant(
    String machineId,
    String request,
  );
  Future<void> revokeConnectorSenderGrant(
    String machineId,
    String grantId,
    int expectedRevision,
    bool confirmed,
  );
  Future<void> installExtension(String machineId, String request);
  Future<api.PhoneMcpServer> saveMcpServer(String machineId, String request);

  /// Imports a standard MCP config; the machine moves its env values into
  /// Secrets.
  Future<List<api.PhoneMcpServer>> importMcpServers(
    String machineId,
    String json,
  );

  /// The extensions installed on the machine.
  Future<api.PhoneExtensionPage> extensionsList(
    String machineId, {
    String? after,
  });
  Future<api.PhoneExtensionView> configureExtension(
    String machineId,
    api.PhoneExtensionRef reference, {
    required bool enabled,
    required List<String> grantedTools,
    required bool instructionsGranted,
  });
  Future<api.PhoneExtensionVersionPage> extensionVersions(
    String machineId,
    api.PhoneExtensionRef reference, {
    int? before,
  });
  Future<api.PhoneExtensionView> rollbackExtension(
    String machineId,
    api.PhoneExtensionRef reference,
    int versionRevision,
  );
  Future<void> uninstallExtension(
    String machineId,
    api.PhoneExtensionRef reference,
  );

  /// The MCP servers configured on the machine.
  Future<api.PhoneMcpPage> mcpList(String machineId, {String? after});
  Future<api.PhoneMcpServer> configureMcpServer(
    String machineId,
    api.PhoneMcpRef reference, {
    required bool enabled,
    required List<String> grantedTools,
  });
  Future<api.PhoneMcpServer> discoverMcpTools(
    String machineId,
    api.PhoneMcpRef reference,
    String operationId,
  );
  Future<api.PhoneMcpDiscovery> inspectMcpDiscovery(
    String machineId,
    api.PhoneMcpRef reference,
    String operationId,
  );
  Future<void> removeMcpServer(String machineId, api.PhoneMcpRef reference);

  Future<String> secretAudit(String machineId, String id, {int? before});
  Future<String> secretConsumerCandidates(
    String machineId, {
    String? projectDirectoryId,
    String? after,
  });

  /// The bot connectors configured on the machine.
  Future<List<api.ConnectorRow>> connectorsList(String machineId);

  /// The stored secrets on the machine: names and states only.
  Future<List<api.SecretRow>> secretsList(String machineId);
  Future<List<api.SecretRow>> projectSecrets(
    String machineId,
    String projectDirectoryId,
  );

  /// A bot's own secrets, private to it and absent from the other lists.
  Future<List<api.SecretRow>> botSecrets(String machineId, String botId);
  Future<String> diagnosticsBundle(String machineId);
  Future<String> checkNetworkSettings(String machineId, int revision);

  /// The files saved in a project folder.
  Future<api.SavedFilePage> savedFiles(
    String machineId,
    String directoryId,
    String? after,
  );
  Future<api.AttachmentInfo> attachSavedFile(
    String machineId,
    int chatId,
    int expectedRevision,
    String directoryId,
    String id, {
    required bool copyToChat,
  });
  Future<String> retireSavedFile(
    String machineId,
    String directoryId,
    String id,
  );
  Future<Uint8List?> savedFilePreview(
    String machineId,
    String directoryId,
    String id,
    bool expanded,
  );
  Future<api.AttachmentChunk> savedFileChunk(
    String machineId,
    String directoryId,
    String id,
    BigInt offset,
  );

  Future<api.PhoneCheckout> phoneCheckout(String machineId, int chatId);

  /// Neither a branch nor a worktree is Agent picks.
  Future<api.PhoneCheckoutIssue?> phoneSelectCheckout(
    String machineId,
    int chatId, {
    required String directoryId,
    api.PhoneBranch? branch,
    String? worktree,
    required bool stash,
  });

  Future<api.PhoneDirectory> phoneFiles(
    String machineId,
    int chatId,
    String path, {
    String? cursor,
  });
  Future<api.PhoneFile> phoneOpenFile(
    String machineId,
    int chatId,
    String path,
  );
  Future<api.PhoneFile?> phoneSaveFile(
    String machineId,
    int chatId,
    api.PhoneFile file,
  );
  Future<api.PhoneTerminalScope> phoneTerminalScope(
    String machineId,
    int chatId,
  );
  Future<api.PhoneTerminalView> phoneStartTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String operationId,
    int cols,
    int rows, {
    required bool fullHostAccess,
  });
  Future<api.PhoneTerminalView> phoneReadTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId, {
    BigInt? afterRevision,
  });
  Future<api.PhoneTerminalView> phoneTerminalInput(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId,
    BigInt sequence,
    String text, {
    bool close = false,
    bool paste = false,
  });
  Future<api.PhoneTerminalView> phoneResizeTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId,
    BigInt sequence,
    int cols,
    int rows,
  );
  String? phoneEncodeTerminalKey(
    String key, {
    required bool ctrl,
    required bool alt,
    required bool shift,
    required bool keypad,
    required bool applicationCursor,
    required bool applicationKeypad,
  });
  Future<api.PhoneWorkers?> phoneSubagents(String machineId, int chatId);
  Future<api.PhoneSubagentBar> phoneSubagentBar(
    String machineId,
    int chatId,
    int? viewingWorkerChat,
  );
  Future<String> phoneBrowserProfiles(String machineId);
  Future<String> phoneChangeBrowserProfiles(
    String machineId,
    String requestJson,
  );

  /// Clears history, saved tabs and caches; sign-ins stay. Returns how many
  /// profiles were cleared.
  Future<int> phoneClearBrowsingData(String machineId);

  /// Starts, shows or drives the chat's own desktop.
  Future<api.PhoneDesktopView> phoneDesktop(
    String machineId,
    int chatId,
    api.PhoneDesktopAction action,
  );

  /// What a chat's background command printed after [afterOffset] (its kept
  /// tail when null), then more until it ends. Cancelling never stops it.
  Stream<api.PhoneJobOutputUpdate> phoneWatchJobOutput(
    String machineId,
    int chatId,
    String jobId, {
    int? afterOffset,
  });

  /// Stops a chat's background command. Its output stays readable.
  Future<void> stopBackgroundJob(String machineId, int chatId, String jobId);

  /// A chat's newest background commands and where each is.
  Future<List<api.PhoneBackgroundJob>> chatBackgroundJobs(
    String machineId,
    int chatId,
  );
  Stream<api.PhoneBrowserUpdate> phoneWatchBrowser(
    String machineId, {
    String profile = 'sandbox',
    PhoneLive? live,
  });

  /// A browser screen's live picture and input; it outlives the screen's watches.
  PhoneLive newPhoneLive();
  Future<String> phoneBrowserGrant(
    String machineId,
    String profile,
    String grant,
  );
  Future<api.PhoneBrowserView> phoneBrowserControl(
    String machineId,
    bool take,
    List<int> lease, {
    String profile = 'sandbox',
  });
  Future<api.PhoneBrowserView> phoneBrowserInput(
    String machineId,
    List<int> lease,
    api.PhoneBrowserAction action, {
    String profile = 'sandbox',
    String text = '',
    double x = 0,
    double y = 0,
  });

  // The dashboard: what needs the person, the day's runs, and bots' changes.

  /// Runs that overlap `[from, to)` seconds, newest first; `before` pages on.
  Future<api.RunHistoryPage> runsList(
    String machineId, {
    required int from,
    required int to,
    int? before,
    required int limit,
  });

  /// Clears an informational row on every device.
  Future<void> attentionDismiss(String machineId, String eventId);
  Future<void> connectorReconnect(String machineId, String connectionId);

  /// Project names under the ids rows carry: saved ids and directory ids.
  Future<List<api.ProjectName>> projectNames(String machineId);
  Future<List<api.BotChangeInfo>> listBotChanges(String machineId);
  Future<void> discardBotChanges(
    String machineId,
    String botId,
    String projectId, {
    required String expectedRevision,
  });

  /// Merges a bot's branch; returns the machine's own summary of the merge.
  Future<String> mergeBotChanges(
    String machineId,
    String botId,
    String projectId,
  );
}

extension AccessOptions on KantoBridge {
  api.AccessOption accessOption(api.AccessChoice choice) =>
      accessOptions.firstWhere((option) => option.choice == choice);
}

extension BotProjectUpdates on KantoBridge {
  Stream<List<api.ProjectChoice>> watchBotProjects(String machineId) =>
      _watchDomains(this, machineId, {
        api.PhoneChangeDomain.sidebar,
      }, () => botProjects(machineId));
}

class TranscriptionNotStarted implements Exception {
  const TranscriptionNotStarted();
}

/// Account and catalog reads follow committed changes, including reconnects.
extension ProviderAccountUpdates on KantoBridge {
  Stream<List<api.BotPoolChoice>> watchBotPoolChoices(String machineId) =>
      watchProviderAccountChanges(
        machineId,
        () => botPoolChoices(machineId),
        also: {api.PhoneChangeDomain.pools},
      );

  Stream<T> watchProviderAccountChanges<T>(
    String machineId,
    Future<T> Function() read, {
    Set<api.PhoneChangeDomain> also = const {},
  }) => _watchDomains(this, machineId, {
    api.PhoneChangeDomain.accounts,
    api.PhoneChangeDomain.catalog,
    ...also,
  }, read);
}

extension MachineDetailsUpdates on KantoBridge {
  Stream<api.MachineDetails> watchMachineDetails(String machineId) =>
      _watchDomains(this, machineId, {
        api.PhoneChangeDomain.machines,
        api.PhoneChangeDomain.configuration,
      }, () => machineDetails(machineId));
}

Stream<T> _watchDomains<T>(
  KantoBridge bridge,
  String machineId,
  Set<api.PhoneChangeDomain> domains,
  Future<T> Function() read,
) {
  late final StreamController<T> controller;
  late final StreamSubscription<api.MachineUpdate> updates;
  var reading = false;
  var pending = false;
  var ended = false;

  Future<void> refresh() async {
    if (reading) return;
    reading = true;
    while (pending && controller.hasListener && !controller.isPaused) {
      pending = false;
      try {
        final value = await read();
        if (controller.hasListener) controller.add(value);
      } catch (_) {
        // Keep the last value until the next change or reconnect.
      }
    }
    reading = false;
    if (ended && !pending) unawaited(controller.close());
  }

  controller = StreamController<T>(
    onListen: () {
      updates = bridge
          .watchMachine(machineId)
          .listen(
            (update) {
              if (update
                  case api.MachineUpdate_DataChanged(
                    machineId: final changed,
                    :final domain,
                  )
                  when changed == machineId &&
                      (domain == api.PhoneChangeDomain.all ||
                          domains.contains(domain))) {
                pending = true;
                unawaited(refresh());
              }
            },
            onError: (Object _) {},
            onDone: () {
              ended = true;
              unawaited(refresh());
            },
          );
      // The shared watch may have sent its baseline before we joined.
      pending = true;
      unawaited(refresh());
    },
    onResume: () => unawaited(refresh()),
    onCancel: () {
      pending = false;
      return updates.cancel();
    },
  );
  return controller.stream;
}

/// Uses the same native save dialog as backups. A dismissed dialog returns null.
Future<Uri?> saveUsageExport(api.PhoneUsageExport file) => FilePicker.saveFile(
  dialogTitle: 'Export',
  fileName: file.name,
  mimeType: file.mimeType,
  bytes: file.bytes,
);

extension MachineWatchWithLink on KantoBridge {
  Stream<api.MachineUpdate> watchMachineWithLink(String machineId) {
    final bridge = this;
    if (bridge is! RustKantoBridge) return watchMachine(machineId);
    return Stream.multi((controller) {
      final subscription = bridge
          .watchMachine(machineId)
          .listen(
            controller.add,
            onError: controller.addError,
            onDone: controller.close,
          );
      controller.onCancel = subscription.cancel;
      final link = RustKantoBridge._machineLinks[machineId];
      if (link != null) controller.add(link);
    });
  }
}

extension AccountModelSelection on api.ProviderModels {
  api.PhoneModelSelection_Direct select(api.ModelChoice model) =>
      api.PhoneModelSelection_Direct(
        providerId: providerId,
        accountId: accountId,
        modelId: model.id,
        protocol: model.protocol,
      );
}

/// The real bridge: plain calls into the Rust library.
final class RustKantoBridge implements KantoBridge {
  static final _accessOptions = List<api.AccessOption>.unmodifiable(
    api.accessOptions(),
  );

  @override
  List<api.AccessOption> get accessOptions => _accessOptions;

  @override
  Future<String> networkSettings(String machineId) =>
      api.networkSettings(machineId: machineId);

  @override
  Future<String> networkTargets(String machineId) =>
      api.networkTargets(machineId: machineId);

  @override
  Future<String> saveNetworkSettings(String machineId, String request) =>
      api.saveNetworkSettings(machineId: machineId, request: request);

  @override
  Future<String> backupBots(String machineId) =>
      api.backupBots(machineId: machineId);

  @override
  Future<String> exportBackup(String machineId, String request) =>
      api.exportBackup(machineId: machineId, request: request);

  @override
  Future<String> previewBackupImport(String machineId, String request) =>
      api.previewBackupImport(machineId: machineId, request: request);

  @override
  Future<api.BackupImportOutcome> applyBackupImport(
    String machineId,
    String request,
  ) => api.applyBackupImport(machineId: machineId, request: request);

  @override
  Future<String> storageSettings(String machineId) =>
      api.storageSettings(machineId: machineId);

  @override
  Future<api.SecretRow> saveSecret(String machineId, String request) =>
      api.saveSecret(machineId: machineId, request: request);

  @override
  Future<void> revokeSecret(String machineId, String id, int revision) =>
      api.revokeSecret(machineId: machineId, id: id, revision: revision);

  @override
  Future<void> deleteSecret(String machineId, String id, int revision) =>
      api.deleteSecret(machineId: machineId, id: id, revision: revision);

  @override
  Future<String> editorSettings(String machineId) =>
      api.editorSettings(machineId: machineId);

  @override
  Future<String> saveEditorSettings(String machineId, String configuration) =>
      _settingsCall(
        api.saveEditorSettings(
          machineId: machineId,
          configuration: configuration,
        ),
      );

  @override
  Future<String> updateSettings(String machineId) =>
      api.updateSettings(machineId: machineId);

  @override
  Future<String> serverLicences(String machineId) =>
      api.serverLicences(machineId: machineId);

  @override
  Future<String> checkServerUpdate(String machineId, int revision) => api
      .checkServerUpdate(machineId: machineId, revision: BigInt.from(revision));

  @override
  Future<String> previewServerUpdate(
    String machineId,
    int revision,
    String candidateId,
  ) => api.previewServerUpdate(
    machineId: machineId,
    revision: BigInt.from(revision),
    candidateId: candidateId,
  );

  @override
  Future<String> applyServerUpdate(String machineId, String request) =>
      api.applyServerUpdate(machineId: machineId, request: request);

  @override
  Future<String> serverUpdateStatus(String machineId, String operationId) =>
      api.serverUpdateStatus(machineId: machineId, operationId: operationId);

  const RustKantoBridge();

  static const _filesChannel = MethodChannel('bot.kanto.flutter/files');

  @override
  Future<void> initialize() async {
    final path = await _filesChannel.invokeMethod<String>('filesDir');
    if (path == null || path.isEmpty) {
      throw StateError('The app files directory is not available.');
    }
    await api.initAppFiles(path: path);
  }

  @override
  Future<List<api.MachineSummary>> pairedMachines() => api.pairedMachines();

  @override
  Future<api.MachineDetails> machineDetails(String machineId) =>
      api.machineDetails(machineId: machineId);

  @override
  bool isPairingTicket(String ticket) => api.isPairingTicket(ticket: ticket);

  @override
  Future<api.MachineSummary?> pairMachine(String ticket) =>
      api.pairMachine(ticket: ticket);

  @override
  Future<List<api.ProjectGroup>> listChats(String machineId) =>
      api.listChats(machineId: machineId);

  @override
  Future<List<api.BotInfo>> listBots(String machineId) =>
      api.listBots(machineId: machineId);
  @override
  Future<List<api.BotPoolChoice>> botPoolChoices(String machineId) =>
      api.botPoolChoices(machineId: machineId);
  @override
  Future<bool> saveBot(String machineId, api.BotInfo bot) =>
      api.saveBot(machineId: machineId, bot: bot);
  @override
  Future<List<api.ProjectChoice>> botProjects(String machineId) =>
      api.botProjects(machineId: machineId);
  @override
  Future<void> deleteBot(String machineId, String id) =>
      api.deleteBot(machineId: machineId, id: id);
  @override
  Future<void> deleteBotWithProjects(
    String machineId,
    String id, {
    required bool deleteProjects,
  }) => api.deleteBotWithProjects(
    machineId: machineId,
    id: id,
    deleteProjects: deleteProjects,
  );
  @override
  Future<api.BotStartedChatsPage> botStartedChats(
    String machineId,
    String id, {
    int? before,
  }) => api.botStartedChats(machineId: machineId, id: id, before: before);
  @override
  Future<api.BotBelongingsView> botBelongings(String machineId, String id) =>
      api.botBelongings(machineId: machineId, id: id);

  @override
  Future<int> botHookCount(String machineId, String id) =>
      api.botHookCount(machineId: machineId, id: id);
  @override
  Future<List<String>> botMadeProjects(String machineId, String id) =>
      api.botMadeProjects(machineId: machineId, id: id);
  @override
  Future<List<String>> addChatBot(String machineId, int chatId, String botId) =>
      api.addChatBot(machineId: machineId, chatId: chatId, botId: botId);

  @override
  Future<List<api.LatestWords>> latestWords(
    String machineId,
    List<int> groupChats,
  ) => api.latestWords(
    machineId: machineId,
    groupChats: frb.Int64List.fromList(groupChats),
  );

  @override
  Future<api.AttentionFeed> attentionList(String machineId) =>
      api.attentionList(machineId: machineId);

  @override
  Stream<api.MachineUpdate> watchMachine(String machineId) =>
      _machineWatches.putIfAbsent(machineId, () => _watchMachine(machineId));

  static final Map<String, Stream<api.MachineUpdate>> _machineWatches = {};
  static final Map<String, api.MachineUpdate> _machineLinks = {};

  // The sidebar, dashboard and tools share the machine's connection.
  Stream<api.MachineUpdate> _watchMachine(String machineId) {
    api.MachineWatch? watch;
    StreamSubscription<api.MachineUpdate>? subscription;
    late final Stream<api.MachineUpdate> stream;
    late final StreamController<api.MachineUpdate> controller;
    controller = StreamController<api.MachineUpdate>.broadcast(
      onListen: () {
        final current = api.newMachineWatch();
        watch = current;
        subscription = api
            .watchMachine(machineId: machineId, watch: current)
            .listen(
              (update) {
                if (identical(_machineWatches[machineId], stream) &&
                    (update is api.MachineUpdate_Reconnecting ||
                        update is api.MachineUpdate_Ended ||
                        update is api.MachineUpdate_DataChanged &&
                            update.domain == api.PhoneChangeDomain.all)) {
                  _machineLinks[machineId] = update;
                }
                controller.add(update);
              },
              onError: controller.addError,
              onDone: controller.close,
            );
      },
      onCancel: () {
        if (identical(_machineWatches[machineId], stream)) {
          _machineWatches.remove(machineId);
          _machineLinks.remove(machineId);
        }
        final current = watch;
        if (current != null) api.cancelMachineWatch(watch: current);
        unawaited(subscription?.cancel());
      },
    );
    stream = controller.stream;
    return stream;
  }

  @override
  Future<String?> greetingHint(String machineId, int chatId) =>
      api.greetingHint(machineId: machineId, chatId: chatId);

  @override
  Future<void> markChatSeen(String machineId, int chatId, int through) =>
      api.markChatSeen(machineId: machineId, chatId: chatId, through: through);

  @override
  Future<api.ChatEditSnapshot> chatEditSnapshot(String machineId, int chatId) =>
      api.chatEditSnapshot(machineId: machineId, chatId: chatId);

  @override
  Future<bool> editChat(
    String machineId,
    int chatId,
    String expectedTitle,
    int? projectId,
    String? title,
    int lastMessageId,
  ) => api.editChat(
    machineId: machineId,
    chatId: chatId,
    expectedTitle: expectedTitle,
    projectId: projectId,
    title: title,
    lastMessageId: lastMessageId,
  );
  @override
  Future<api.ChatSidebar> chatSidebar(String machineId, {String? after}) =>
      api.chatSidebar(machineId: machineId, after: after);

  @override
  Future<api.RememberedChatSummary?> rememberedChat(
    String machineId,
    int chatId,
  ) => api.rememberedChatSummary(machineId: machineId, chatId: chatId);

  @override
  Future<api.AskedChatView> askedProjectChat(String machineId, int chatId) =>
      api.askedProjectChat(machineId: machineId, chatId: chatId);

  @override
  Future<int> placeChat(
    String machineId,
    int chatId,
    int anchorId,
    bool after,
    int revision,
  ) => api.placeChat(
    machineId: machineId,
    chatId: chatId,
    anchorId: anchorId,
    after: after,
    revision: revision,
  );

  @override
  Future<void> moveChat(
    String machineId,
    int chatId,
    int? projectId,
    int? expectedProjectId,
  ) => api.moveChat(
    machineId: machineId,
    chatId: chatId,
    projectId: projectId,
    expectedProjectId: expectedProjectId,
  );
  @override
  Future<api.ChatSummary> forkChat(
    String machineId,
    int chatId,
    int messageId,
  ) => api.forkChat(machineId: machineId, chatId: chatId, messageId: messageId);
  @override
  Future<String> attachmentDirectory(String machineId, String id) =>
      api.attachmentDirectory(machineId: machineId, id: id);

  @override
  Future<Uint8List?> attachmentPreview(
    String machineId,
    String id,
    bool expanded,
  ) => api.attachmentPreview(machineId: machineId, id: id, expanded: expanded);

  @override
  Future<int> createProject(String machineId, String title) =>
      api.createProject(machineId: machineId, title: title);

  @override
  Future<int> createChat(String machineId, int? projectId) =>
      api.createChat(machineId: machineId, projectId: projectId);

  @override
  Future<int> createChatWithBot(String machineId, String botId) =>
      api.createChatWithBot(machineId: machineId, botId: botId);

  @override
  api.GoalIntent? parseGoalCommand(String text) =>
      api.parseGoalCommand(text: text);

  @override
  Future<api.ChatGoal> applyChatGoal(
    String machineId,
    int chatId,
    api.GoalIntent intent, {
    int? expectedRevision,
  }) => api.applyChatGoal(
    machineId: machineId,
    chatId: chatId,
    intent: intent,
    expectedRevision: expectedRevision,
  );

  @override
  Future<api.ChatHistory> openChat(String machineId, int chatId) =>
      api.openChat(machineId: machineId, chatId: chatId);

  @override
  Future<api.PhoneUsageLimit> readChatUsageLimit(
    String machineId,
    int chatId,
    String runId,
  ) => api.readChatUsageLimit(
    machineId: machineId,
    chatId: chatId,
    runId: runId,
  );

  @override
  Future<api.PhoneUsageLimit> setChatResumeAtReset(
    String machineId,
    int chatId,
    String runId,
    bool on,
  ) => api.setChatResumeAtReset(
    machineId: machineId,
    chatId: chatId,
    runId: runId,
    on_: on,
  );

  @override
  Future<List<api.PhoneUsageAccount>> chatUsageAccounts(
    String machineId,
    int chatId,
    String runId,
  ) =>
      api.chatUsageAccounts(machineId: machineId, chatId: chatId, runId: runId);

  @override
  Future<api.PhoneUsageLimit> resumeChatOnAccount(
    String machineId,
    int chatId,
    String runId,
    String accountId,
  ) => api.resumeChatOnAccount(
    machineId: machineId,
    chatId: chatId,
    runId: runId,
    accountId: accountId,
  );

  @override
  Future<api.EarlierRows> earlierRows(
    String machineId,
    int chatId,
    int before,
  ) => api.earlierRows(machineId: machineId, chatId: chatId, before: before);

  @override
  Future<api.DraftState> loadDraft(String machineId, int chatId) =>
      api.loadDraft(machineId: machineId, chatId: chatId);

  @override
  Future<api.DraftState> saveDraft(
    String machineId,
    int chatId,
    int expectedRevision,
    String text,
  ) => api.saveDraft(
    machineId: machineId,
    chatId: chatId,
    expectedRevision: expectedRevision,
    text: text,
  );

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
  }) => api.sendMessage(
    machineId: machineId,
    chatId: chatId,
    text: text,
    draftRevision: draftRevision,
    attachmentIds: attachmentIds,
    speed: speed,
    botId: botId,
    readOnly: readOnly,
  );

  @override
  Future<api.SendOutcome> sendQueuedMessage(
    String machineId,
    int chatId,
    String text,
    List<String> attachmentIds,
    String speed,
    String clientId, {
    String? botId,
  }) => api.sendQueuedMessage(
    machineId: machineId,
    chatId: chatId,
    text: text,
    attachmentIds: attachmentIds,
    speed: speed,
    clientId: clientId,
    botId: botId,
  );

  @override
  Future<String> retryFailedTurn(
    String machineId,
    String request, {
    required bool readOnly,
  }) => api.retryFailedTurn(
    machineId: machineId,
    request: request,
    readOnly: readOnly,
  );

  @override
  Future<void> steerChat(
    String machineId,
    int chatId,
    String runId,
    String text,
    List<String> attachmentIds,
    String clientId,
  ) => api.steerChat(
    machineId: machineId,
    chatId: chatId,
    runId: runId,
    text: text,
    attachmentIds: attachmentIds,
    clientId: clientId,
  );

  @override
  Future<bool> dismissQuestion(
    String machineId,
    String runId,
    String questionId,
  ) => api.dismissQuestion(
    machineId: machineId,
    runId: runId,
    questionId: questionId,
  );

  @override
  Future<void> answerQuestion(
    String machineId,
    int chatId,
    String questionId,
    List<List<int>> selected,
    List<String> other,
  ) => api.answerQuestion(
    machineId: machineId,
    chatId: chatId,
    questionId: questionId,
    selected: [for (final choices in selected) Uint32List.fromList(choices)],
    other: other,
  );

  @override
  Future<void> answerBotAsk(String machineId, String askId, bool allow) =>
      api.answerBotAsk(machineId: machineId, askId: askId, allow: allow);

  @override
  Future<void> stopRun(String machineId, String runId) =>
      api.stopRun(machineId: machineId, runId: runId);

  @override
  Stream<api.RunUpdate> watchRun(
    String machineId,
    int chatId,
    String runId,
    int afterSequence,
  ) {
    final watch = api.newRunWatch();
    StreamSubscription<api.RunUpdate>? subscription;
    late final StreamController<api.RunUpdate> controller;
    controller = StreamController<api.RunUpdate>(
      onListen: () {
        subscription = api
            .watchRun(
              machineId: machineId,
              chatId: chatId,
              runId: runId,
              afterSequence: afterSequence,
              watch: watch,
            )
            .listen(
              controller.add,
              onError: controller.addError,
              onDone: controller.close,
            );
      },
      onPause: () => subscription?.pause(),
      onResume: () => subscription?.resume(),
      onCancel: () async {
        api.cancelRunWatch(watch: watch);
        await subscription?.cancel();
      },
    );
    return controller.stream;
  }

  @override
  Future<List<api.AgentChoice>> agents(String machineId) =>
      api.agents(machineId: machineId);

  @override
  Future<api.ModelMenu> modelMenu(String machineId) =>
      api.modelMenu(machineId: machineId);

  @override
  Future<api.ChatRuntime?> chatRuntime(String machineId, int chatId) =>
      api.chatRuntime(machineId: machineId, chatId: chatId);

  @override
  Future<void> saveChatRuntime(
    String machineId,
    int chatId, {
    required String agentId,
    required String providerId,
    required String modelId,
    required String effort,
    api.PhoneModelSelection? modelSelection,
  }) => api.saveChatRuntime(
    machineId: machineId,
    chatId: chatId,
    agentId: agentId,
    providerId: providerId,
    modelId: modelId,
    effort: effort,
    modelSelection: modelSelection,
  );

  @override
  Future<void> saveChatAccess(
    String machineId,
    int chatId,
    api.AccessChoice access,
  ) => api.saveChatAccess(machineId: machineId, chatId: chatId, access: access);

  @override
  Future<List<api.ProjectChoice>> projects(String machineId) =>
      api.projects(machineId: machineId);

  @override
  Future<api.ProjectChoice?> openProject(
    String machineId,
    int chatId,
    String value,
  ) => api.openProject(machineId: machineId, chatId: chatId, value: value);

  @override
  Future<api.ContextUsage?> contextUsage(String machineId, int chatId) =>
      api.contextUsage(machineId: machineId, chatId: chatId);

  @override
  Future<String?> savedFilesDirectory(String machineId, int chatId) =>
      api.savedFilesDirectory(machineId: machineId, chatId: chatId);

  @override
  Future<bool> workspaceReady(String machineId, int chatId) =>
      api.workspaceReady(machineId: machineId, chatId: chatId);

  @override
  Future<api.ProjectChoice> renameProject(
    String machineId, {
    required int projectId,
    required String directoryId,
    required String expectedTitle,
    required String title,
  }) => api.renameProject(
    machineId: machineId,
    projectId: projectId,
    directoryId: directoryId,
    expectedTitle: expectedTitle,
    title: title,
  );

  @override
  Future<void> forgetProject(
    String machineId, {
    required int projectId,
    required String directoryId,
  }) => api.forgetProject(
    machineId: machineId,
    projectId: projectId,
    directoryId: directoryId,
  );

  @override
  Future<api.ProjectChoice> relocateProject(
    String machineId, {
    required int projectId,
    required String directoryId,
    required String expectedPath,
    required String path,
  }) => api.relocateProject(
    machineId: machineId,
    projectId: projectId,
    directoryId: directoryId,
    expectedPath: expectedPath,
    path: path,
  );

  @override
  Future<api.ProjectToolCountsView> projectToolCounts(
    String machineId, {
    required int projectId,
    required String directoryId,
  }) => api.projectToolCounts(
    machineId: machineId,
    projectId: projectId,
    directoryId: directoryId,
  );

  @override
  Future<void> setProjectSecretGrant(
    String machineId, {
    required api.SecretRow secret,
    required int projectId,
    required String directoryId,
    required bool granted,
  }) => api.setProjectSecretGrant(
    machineId: machineId,
    secretId: secret.id,
    revision: secret.revision,
    projectId: projectId,
    directoryId: directoryId,
    granted: granted,
  );

  @override
  Future<api.ProjectChoice?> chatProject(String machineId, int chatId) =>
      api.chatProject(machineId: machineId, chatId: chatId);

  @override
  Future<api.DeviceProfileInfo?> deviceProfile() => api.deviceProfile();

  @override
  Future<api.DeviceProfileInfo> saveDeviceProfile({
    required String name,
    String? avatar,
  }) => api.saveDeviceProfile(name: name, avatar: avatar);

  @override
  Future<api.AccountStatus> accountStatus(String machineId) =>
      api.accountStatus(machineId: machineId);

  @override
  Future<void> saveOwnerPassword({
    required String machineId,
    String? currentPassword,
    required String password,
    required String repeat,
  }) => _settingsCall(
    api.saveOwnerPassword(
      machineId: machineId,
      currentPassword: currentPassword,
      password: password,
      repeat: repeat,
    ),
  );

  @override
  Future<String> notificationPage(String machineId, BigInt? after) =>
      api.notificationPage(machineId: machineId, after: after);

  @override
  Future<String> shortcutSettings() => api.shortcutSettings();
  @override
  Future<String> previewShortcutSettings(String overrides) =>
      api.saveShortcutSettings(overrides: overrides, preview: true);

  @override
  Future<String> saveShortcutSettings(String overrides) =>
      api.saveShortcutSettings(overrides: overrides, preview: false);
  @override
  Future<String> hooksList(String machineId) =>
      api.hooksList(machineId: machineId);
  @override
  Future<String> hookIdentity(String machineId) =>
      api.hookIdentity(machineId: machineId);
  @override
  Future<String> saveHook(String machineId, String request) =>
      api.saveHook(machineId: machineId, request: request);
  @override
  Future<String> enableHook(String machineId, String request) =>
      api.enableHook(machineId: machineId, request: request);
  @override
  Future<String> deleteHook(String machineId, String request) =>
      api.deleteHook(machineId: machineId, request: request);
  @override
  Future<String> duplicateHook(String machineId, String request) =>
      _settingsCall(api.duplicateHook(machineId: machineId, request: request));
  @override
  Future<String> previewHookImport(String request) =>
      api.previewHookImport(request: request);
  @override
  Future<String> importHooks(String machineId, String request) =>
      _settingsCall(api.importHooks(machineId: machineId, request: request));
  @override
  Future<String> hookActivity(String machineId, String request) =>
      api.hookActivity(machineId: machineId, request: request);
  @override
  Future<String> previewHookTest(String machineId, String id, int revision) =>
      api.previewHookTest(machineId: machineId, id: id, revision: revision);
  @override
  Future<String> testHook(String machineId, String request) =>
      _settingsCall(api.testHook(machineId: machineId, request: request));
  @override
  Future<api.DevicePreferences> devicePreferences({bool reset = false}) async {
    try {
      return await api.devicePreferences(reset: reset);
    } on String catch (error) {
      if (error == 'invalid_phone_preferences') {
        throw const InvalidPhonePreferences();
      }
      rethrow;
    }
  }

  @override
  Future<void> saveDevicePreferences(api.DevicePreferences value) =>
      api.saveDevicePreferences(value: value);

  @override
  Future<api.AppearanceOptions> appearanceOptions() => api.appearanceOptions();

  @override
  Future<api.AccountsPage> providerAccountsPage(String machineId) =>
      api.providerAccountsPage(machineId: machineId);

  @override
  Future<List<api.ProviderChoice>> apiKeyProviders() => api.apiKeyProviders();

  @override
  Future<String> newProviderOperationId() => api.newProviderOperationId();

  @override
  Future<String> providerAccountUsage({
    required String machineId,
    required String providerId,
    required String accountId,
  }) => api.providerAccountUsage(
    machineId: machineId,
    providerId: providerId,
    accountId: accountId,
  );

  @override
  Future<api.ProviderAccountRow> renameProviderAccount({
    required String machineId,
    required api.ProviderAccountTarget target,
    required String operationId,
    required String label,
    required bool enabled,
  }) => api.renameProviderAccount(
    machineId: machineId,
    target: target,
    operationId: operationId,
    label: label,
    enabled: enabled,
  );

  @override
  Future<api.ProviderAccountRow> replaceProviderKey({
    required String machineId,
    required api.ProviderAccountTarget target,
    required String operationId,
    required String label,
    required String credential,
  }) => api.replaceProviderKey(
    machineId: machineId,
    target: target,
    operationId: operationId,
    label: label,
    credential: credential,
  );

  @override
  Future<api.ProviderRefresh> refreshProviderAccount({
    required String machineId,
    required api.ProviderAccountTarget target,
    required String operationId,
  }) => api.refreshProviderAccount(
    machineId: machineId,
    target: target,
    operationId: operationId,
  );

  @override
  Future<api.ProviderOperations> pendingProviderOperations(String machineId) =>
      api.pendingProviderOperations(machineId: machineId);

  @override
  Future<api.ProviderOperation> providerOperationStatus({
    required String machineId,
    required String providerId,
    required String? accountId,
    required api.ProviderOperationKind kind,
    required String operationId,
  }) => api.providerOperationStatus(
    machineId: machineId,
    providerId: providerId,
    accountId: accountId,
    kind: kind,
    operationId: operationId,
  );

  @override
  Future<List<api.ProviderSignInMethod>> providerSignInMethods() =>
      api.providerSignInMethods();

  @override
  Future<api.ProviderSignInAttempt> startProviderSignIn({
    required String machineId,
    required api.ProviderSignInIntent intent,
  }) => api.startProviderSignIn(machineId: machineId, intent: intent);

  @override
  Future<api.ProviderSignInAttempt> providerSignInStatus({
    required String machineId,
    required api.ProviderSignInIntent intent,
  }) => api.providerSignInStatus(machineId: machineId, intent: intent);

  @override
  Future<void> submitProviderSignInRedirect({
    required String machineId,
    required api.ProviderSignInIntent intent,
    required String redirectUrl,
  }) => api.submitProviderSignInRedirect(
    machineId: machineId,
    intent: intent,
    redirectUrl: redirectUrl,
  );

  @override
  Future<void> setProviderAccountEnabled({
    required String machineId,
    required String providerId,
    required String accountId,
    required String label,
    required bool enabled,
    required int revision,
  }) => api.setProviderAccountEnabled(
    machineId: machineId,
    providerId: providerId,
    accountId: accountId,
    label: label,
    enabled: enabled,
    revision: revision,
  );

  @override
  Future<bool> connectApiKeyAccount({
    required String machineId,
    required String providerId,
    required String method,
    required String label,
    required String credential,
    required String operationId,
    required bool retry,
  }) => api.connectApiKeyAccount(
    machineId: machineId,
    providerId: providerId,
    method: method,
    label: label,
    credential: credential,
    operationId: operationId,
    retry: retry,
  );

  @override
  Future<api.PoolListPage> poolRows(String machineId, {String? after}) =>
      api.poolsList(machineId: machineId, after: after);

  @override
  Future<List<api.AgentRow>> agentRows(String machineId) =>
      api.agentsList(machineId: machineId);

  @override
  Future<api.AgentEditor> loadAgentEditor(String machineId, String id) =>
      api.loadAgentEditor(machineId: machineId, id: id);

  @override
  Future<api.AgentSaved> saveAgentEditor(
    String machineId,
    api.AgentEditor request, {
    bool delete = false,
  }) => api.saveAgentEditor(
    machineId: machineId,
    request: request,
    delete: delete,
  );

  @override
  Future<void> duplicateAgent(String machineId, String id, int revision) =>
      api.duplicateAgent(machineId: machineId, id: id, revision: revision);

  @override
  Future<String> uploadRecording(
    String machineId,
    int chatId,
    String operationId,
    Uint8List bytes,
  ) => api.uploadRecording(
    machineId: machineId,
    chatId: chatId,
    operationId: operationId,
    bytes: bytes,
  );

  @override
  Future<String> transcribeRecording(
    String machineId,
    int chatId,
    String operationId,
    String attachment,
    bool resume,
  ) async {
    try {
      return await api.transcribeRecording(
        machineId: machineId,
        chatId: chatId,
        operationId: operationId,
        attachment: attachment,
        resume: resume,
      );
    } on String catch (error) {
      if (error == 'transcription_not_started') {
        throw const TranscriptionNotStarted();
      }
      rethrow;
    }
  }

  @override
  Future<api.MediaPreferences> loadMediaPreferences(
    String machineId, {
    bool includeChoices = true,
  }) => api.loadMediaPreferences(
    machineId: machineId,
    includeChoices: includeChoices,
  );

  @override
  Future<int> saveMediaPreferences(
    String machineId,
    api.MediaPreferences request,
  ) => api.saveMediaPreferences(machineId: machineId, request: request);

  @override
  Future<api.ToolPolicySnapshot> toolRules(String machineId) =>
      api.toolRules(machineId: machineId);

  @override
  Future<List<api.ToolRuleChoice>> toolRuleChoices(String machineId) =>
      api.toolRuleChoices(machineId: machineId);

  @override
  Future<api.PhoneRuleSave> saveToolRule({
    required String machineId,
    required String tool,
    required int revision,
    required api.PhoneToolRuleChange change,
  }) => api.saveToolRule(
    machineId: machineId,
    tool: tool,
    revision: revision,
    change: change,
  );

  @override
  Future<List<api.PhoneUsedReset>> resetHistory({
    required String machineId,
    required String providerId,
    required String accountId,
  }) => api.resetHistory(
    machineId: machineId,
    providerId: providerId,
    accountId: accountId,
  );

  @override
  Future<api.PhoneResetOutcome> useSavedReset({
    required String machineId,
    required String providerId,
    required String accountId,
    required String operationId,
  }) => api.useSavedReset(
    machineId: machineId,
    providerId: providerId,
    accountId: accountId,
    operationId: operationId,
  );

  @override
  Future<api.ModelRulesPage> modelRules(String machineId) =>
      api.modelRules(machineId: machineId);

  @override
  Future<api.PhonePromptLibrary> promptLibrary(String machineId) =>
      api.promptLibrary(machineId: machineId);

  @override
  Future<api.PhoneLibrarySave> saveLibraryPrompt({
    required String machineId,
    required int revision,
    required api.LibraryPromptRow prompt,
  }) => api.saveLibraryPrompt(
    machineId: machineId,
    revision: revision,
    prompt: prompt,
  );

  @override
  Future<api.PhoneLibrarySave> deleteLibraryPrompt({
    required String machineId,
    required int revision,
    required String id,
  }) =>
      api.deleteLibraryPrompt(machineId: machineId, revision: revision, id: id);

  @override
  Future<api.PhonePromptStack> promptStack(
    String machineId,
    api.PhoneStackOwner owner,
  ) => api.promptStack(machineId: machineId, owner: owner);

  @override
  Future<api.PhoneStackSave> savePromptStack({
    required String machineId,
    required int revision,
    required api.PhoneStackOwner owner,
    required List<api.PhonePromptBlock> blocks,
    required int remindEvery,
  }) => api.savePromptStack(
    machineId: machineId,
    revision: revision,
    owner: owner,
    blocks: blocks,
    remindEvery: remindEvery,
  );

  @override
  Future<api.PhonePromptPreview> previewPromptStack(
    String machineId,
    api.PhoneStackOwner owner,
  ) => api.previewPromptStack(machineId: machineId, owner: owner);

  @override
  Future<api.PhoneModelRuleSave> saveModelRule({
    required String machineId,
    required int revision,
    required api.ModelRuleScope scope,
    required api.PhoneModelRule rule,
  }) => api.saveModelRule(
    machineId: machineId,
    revision: revision,
    scope: scope,
    rule: rule,
  );

  @override
  Future<api.PhoneUsageReport> usageReport(
    String machineId,
    api.PhoneUsageQuery query,
  ) => api.usageReport(machineId: machineId, query: query);

  @override
  Future<api.PhoneUsageRequestPage> usageRequests(
    String machineId,
    api.PhoneUsageQuery query,
  ) => api.usageRequests(machineId: machineId, query: query);

  @override
  Future<api.PhoneUsageRequest> usageRequest(
    String machineId,
    api.PhoneUsageQuery query,
    api.UsageCursor selected,
  ) => api.usageRequest(machineId: machineId, query: query, selected: selected);

  @override
  Future<api.PhoneUsageExport> exportUsageReport(
    String machineId,
    api.PhoneUsageQuery query,
    api.UsageExportFormat format,
  ) =>
      api.exportUsageReport(machineId: machineId, query: query, format: format);

  @override
  Future<List<api.UsageRangeChoice>> usageRanges() => api.usageRanges();

  @override
  Future<api.UsageSummary> usageSummary({
    required String machineId,
    required int days,
    String? providerId,
    String search = '',
  }) => api.usageSummary(
    machineId: machineId,
    days: days,
    providerId: providerId,
    search: search,
  );

  @override
  Future<List<api.UsageAccountRow>> usageAccounts(String machineId) =>
      api.usageAccounts(machineId: machineId);

  @override
  Future<api.DashboardAccounts> dashboardAccounts(String machineId) =>
      api.dashboardAccounts(machineId: machineId);

  @override
  Future<List<api.UsedDay>> usedDays({
    required String machineId,
    required List<int> starts,
    required int now,
    required int utcOffsetMinutes,
  }) => api.usedDays(
    machineId: machineId,
    starts: frb.Int64List.fromList(starts),
    now: now,
    utcOffsetMinutes: utcOffsetMinutes,
  );

  @override
  Future<api.MemorySettingsView> memorySettings(String machineId) =>
      api.memorySettings(machineId: machineId);

  @override
  Future<void> saveMemorySettings(
    String machineId,
    api.MemorySettingsView request,
  ) => _settingsCall(
    api.saveMemorySettings(machineId: machineId, request: request),
  );

  @override
  Future<int> memoryKnowledgeCount(String machineId) =>
      api.memoryKnowledgeCount(machineId: machineId);

  @override
  Future<List<api.EmbeddingModelRow>> embeddingModels(String machineId) =>
      api.embeddingModels(machineId: machineId);

  @override
  Future<api.EmbeddingSetupView> startEmbedding(
    String machineId,
    int revision,
    String modelId,
  ) => api.startEmbedding(
    machineId: machineId,
    revision: revision,
    modelId: modelId,
  );

  @override
  Future<api.EmbeddingSetupView> embeddingSetup(
    String machineId,
    String operationId,
  ) => api.embeddingSetup(machineId: machineId, operationId: operationId);

  @override
  Future<int> reembedMemory(String machineId, int revision, int chatId) => api
      .reembedMemory(machineId: machineId, revision: revision, chatId: chatId);

  @override
  Future<int?> memoryEmbeddedShare(String machineId, int chatId) =>
      api.memoryEmbeddedShare(machineId: machineId, chatId: chatId);

  @override
  Future<api.MemorySearchView> searchMemory(
    String machineId,
    int chatId,
    String query, {
    required bool meaning,
  }) => api.searchMemory(
    machineId: machineId,
    chatId: chatId,
    query: query,
    meaning: meaning,
  );

  @override
  Future<void> forgetMemory(
    String machineId,
    int chatId,
    String id,
    int version,
  ) => api.forgetMemory(
    machineId: machineId,
    chatId: chatId,
    id: id,
    version: version,
  );

  @override
  Future<api.MemoryAgentAnswerView> askMemoryAgent(
    String machineId,
    int chatId,
    String question,
  ) => api.askMemoryAgent(
    machineId: machineId,
    chatId: chatId,
    question: question,
  );

  @override
  Future<int> forgetAllMemories(String machineId, int chatId) =>
      api.forgetAllMemories(machineId: machineId, chatId: chatId);

  @override
  Future<api.ServingView> modelServing(String machineId) =>
      api.modelServing(machineId: machineId);

  @override
  Future<api.ServingSettings> saveModelServing(
    String machineId,
    api.ServingSettings settings,
  ) => api.saveModelServing(machineId: machineId, settings: settings);

  @override
  Future<api.CreatedServingKeyRow> createServingKey(
    String machineId, {
    required String label,
    int? expiresAt,
    List<String> models = const [],
  }) => api.createServingKey(
    machineId: machineId,
    label: label,
    expiresAt: expiresAt,
    models: models,
  );

  @override
  Future<void> revokeServingKey(String machineId, String id) =>
      api.revokeServingKey(machineId: machineId, id: id);

  @override
  Future<void> setDefaultMachine(String machineId) =>
      api.setDefaultMachine(machineId: machineId);

  @override
  Future<void> clearDefaultMachine() => api.clearDefaultMachine();

  @override
  Future<void> forgetMachine(String machineId) =>
      api.forgetMachine(machineId: machineId);

  @override
  Future<List<api.DeviceRow>> pairedDevices(String machineId) =>
      api.pairedDevices(machineId: machineId);

  @override
  Future<bool> revokeDevice({
    required String machineId,
    required String deviceId,
  }) => api.revokeDevice(machineId: machineId, deviceId: deviceId);

  @override
  Future<api.PairingOfferView> createPairingOffer(String machineId) =>
      api.createPairingOffer(machineId: machineId);

  @override
  Future<api.DiagnosticsView> diagnostics(String machineId) =>
      api.diagnostics(machineId: machineId);

  @override
  Future<api.ScheduleListPage> schedulesList(
    String machineId, {
    String? after,
  }) => api.schedulesList(machineId: machineId, after: after);

  @override
  Future<api.ScheduleHistoryPage> scheduleHistory(
    String machineId,
    String id,
    int? before,
  ) => api.scheduleHistory(machineId: machineId, id: id, before: before);

  @override
  Future<void> setSchedulePaused({
    required String machineId,
    required String id,
    required int revision,
    required bool paused,
  }) => api.setSchedulePaused(
    machineId: machineId,
    id: id,
    revision: revision,
    paused: paused,
  );

  @override
  Future<void> decideScheduleOccurrence({
    required String machineId,
    required String id,
    required int revision,
    required String occurrenceId,
    required bool run,
  }) => api.decideScheduleOccurrence(
    machineId: machineId,
    id: id,
    revision: revision,
    occurrenceId: occurrenceId,
    run: run,
  );

  @override
  Future<void> runScheduleNow({
    required String machineId,
    required String id,
    required int revision,
    required String operationId,
  }) => api.runScheduleNow(
    machineId: machineId,
    id: id,
    revision: revision,
    operationId: operationId,
  );

  @override
  Future<void> removeSchedule({
    required String machineId,
    required String id,
    required int revision,
  }) => api.removeSchedule(machineId: machineId, id: id, revision: revision);

  @override
  Future<api.PhoneSkillPage> skillsList(
    String machineId, {
    api.PhoneSkillListingScope scope =
        const api.PhoneSkillListingScope.personal(),
    int limit = 100,
    String? cursor,
  }) => api.skillsList(
    machineId: machineId,
    scope: scope,
    limit: limit,
    cursor: cursor,
  );

  @override
  Future<void> updateSkill(String machineId, api.PhoneSkillTarget target) =>
      api.updateSkill(machineId: machineId, target: target);

  @override
  Future<void> removeSkill(String machineId, api.PhoneSkillTarget target) =>
      api.removeSkill(machineId: machineId, target: target);

  @override
  Future<void> transferSkill(
    String machineId,
    api.PhoneSkillTarget source,
    api.PhoneSkillTarget destination, {
    required bool removeOriginal,
  }) => api.transferSkill(
    machineId: machineId,
    source: source,
    destination: destination,
    removeOriginal: removeOriginal,
  );

  @override
  Future<String> previewSkills(String machineId, String source) =>
      api.previewSkills(machineId: machineId, source: source);

  @override
  Future<void> installSkill(String machineId, String request) =>
      api.installSkill(machineId: machineId, request: request);

  @override
  Future<void> setSkillEnabled({
    required String machineId,
    required String name,
    required bool enabled,
  }) => api.setSkillEnabled(machineId: machineId, name: name, enabled: enabled);

  @override
  Future<void> deleteProviderAccount({
    required String machineId,
    required String providerId,
    required String accountId,
  }) => api.deleteProviderAccount(
    machineId: machineId,
    providerId: providerId,
    accountId: accountId,
  );

  @override
  Future<api.AttachmentInfo> uploadAttachment(
    String machineId,
    int chatId,
    String name,
    String contentType,
    List<int> bytes,
  ) => api.uploadAttachment(
    machineId: machineId,
    chatId: chatId,
    name: name,
    contentType: contentType,
    bytes: bytes,
  );

  @override
  Future<String> poolForm(String machineId) =>
      api.poolForm(machineId: machineId);
  @override
  Future<void> savePool(String machineId, String request) =>
      api.savePool(machineId: machineId, request: request);
  @override
  Future<String> machineDefaults(String machineId) =>
      api.machineDefaults(machineId: machineId);
  @override
  Future<void> saveMachineDefaults(String machineId, String request) =>
      api.saveMachineDefaults(machineId: machineId, request: request);
  @override
  Future<String> newScheduleId(String machineId) =>
      api.newScheduleId(machineId: machineId);
  @override
  Future<api.ScheduleRow> saveSchedule(String machineId, String request) =>
      api.saveSchedule(machineId: machineId, request: request);
  @override
  Future<String> resolveScheduleTime(String machineId, String request) =>
      api.resolveScheduleTime(machineId: machineId, request: request);
  @override
  api.ScheduleZones scheduleTimeZones() => api.scheduleTimeZones();
  @override
  Future<List<api.ScheduleWorkflowRow>> scheduleWorkflows(String machineId) =>
      api.scheduleWorkflows(machineId: machineId);

  @override
  Future<String> providerTools(String machineId) =>
      api.providerTools(machineId: machineId);

  @override
  Future<void> updateProviderTool(String machineId, String request) =>
      api.updateProviderTool(machineId: machineId, request: request);

  @override
  Future<api.PhoneConnectorDetail> saveConnector(
    String machineId,
    String request,
  ) => _settingsCall(api.saveConnector(machineId: machineId, request: request));

  @override
  Future<api.PhoneConnectorDetail> connectorDetail(
    String machineId,
    String connectionId,
  ) => _settingsCall(
    api.connectorDetail(machineId: machineId, connectionId: connectionId),
  );

  @override
  Future<String> checkConnectorCredentials(String machineId, String request) =>
      api.checkConnectorCredentials(machineId: machineId, request: request);

  @override
  Future<void> activateConnector(String machineId, String request) =>
      api.activateConnector(machineId: machineId, request: request);

  @override
  Future<api.ConnectorPairCodeView> connectorPairCode(
    String machineId,
    String connectionId,
    int revision,
  ) => api.connectorPairCode(
    machineId: machineId,
    connectionId: connectionId,
    revision: revision,
  );

  @override
  Future<List<api.PhoneConnectorPairCandidate>> connectorPairCandidates(
    String machineId,
    String connectionId,
    int revision,
  ) => api.connectorPairCandidates(
    machineId: machineId,
    connectionId: connectionId,
    revision: revision,
  );

  @override
  Future<void> removeConnector(
    String machineId,
    String connectionId,
    int revision,
  ) => api.removeConnector(
    machineId: machineId,
    connectionId: connectionId,
    revision: revision,
  );

  @override
  Future<api.PhoneConnectorDelivery> testConnectorMessage(
    String machineId,
    api.PhoneConnectorTest request,
  ) => api.testConnectorMessage(machineId: machineId, request: request);

  @override
  Future<api.PhoneConnectorActivityPage> connectorActivity(
    String machineId,
    String connectionId,
    int after,
    int limit,
  ) => api.connectorActivity(
    machineId: machineId,
    connectionId: connectionId,
    after: after,
    limit: limit,
  );

  @override
  Future<api.PhoneSenderGrantPage> connectorSenderGrants(
    String machineId,
    String connectionId,
    String? after,
    int limit,
  ) => api.connectorSenderGrants(
    machineId: machineId,
    connectionId: connectionId,
    after: after,
    limit: limit,
  );

  @override
  Future<api.PhoneSenderGrantReceipt> saveConnectorSenderGrant(
    String machineId,
    String request,
  ) => api.saveConnectorSenderGrant(machineId: machineId, request: request);

  @override
  Future<void> revokeConnectorSenderGrant(
    String machineId,
    String grantId,
    int expectedRevision,
    bool confirmed,
  ) => api.revokeConnectorSenderGrant(
    machineId: machineId,
    grantId: grantId,
    expectedRevision: expectedRevision,
    confirmed: confirmed,
  );

  @override
  Future<void> installExtension(String machineId, String request) =>
      api.installExtension(machineId: machineId, request: request);

  @override
  Future<api.PhoneMcpServer> saveMcpServer(String machineId, String request) =>
      api.saveMcpServer(machineId: machineId, request: request);

  @override
  Future<List<api.PhoneMcpServer>> importMcpServers(
    String machineId,
    String json,
  ) => api.importMcpServers(machineId: machineId, json: json);

  @override
  Future<api.PhoneExtensionPage> extensionsList(
    String machineId, {
    String? after,
  }) => api.extensionsList(machineId: machineId, after: after);

  @override
  Future<api.PhoneExtensionView> configureExtension(
    String machineId,
    api.PhoneExtensionRef reference, {
    required bool enabled,
    required List<String> grantedTools,
    required bool instructionsGranted,
  }) => api.configureExtension(
    machineId: machineId,
    reference: reference,
    enabled: enabled,
    grantedTools: grantedTools,
    instructionsGranted: instructionsGranted,
  );

  @override
  Future<api.PhoneExtensionVersionPage> extensionVersions(
    String machineId,
    api.PhoneExtensionRef reference, {
    int? before,
  }) => api.extensionVersions(
    machineId: machineId,
    reference: reference,
    before: before,
  );

  @override
  Future<api.PhoneExtensionView> rollbackExtension(
    String machineId,
    api.PhoneExtensionRef reference,
    int versionRevision,
  ) => api.rollbackExtension(
    machineId: machineId,
    reference: reference,
    versionRevision: versionRevision,
  );

  @override
  Future<void> uninstallExtension(
    String machineId,
    api.PhoneExtensionRef reference,
  ) => api.uninstallExtension(machineId: machineId, reference: reference);

  @override
  Future<api.PhoneMcpPage> mcpList(String machineId, {String? after}) =>
      api.mcpList(machineId: machineId, after: after);

  @override
  Future<api.PhoneMcpServer> configureMcpServer(
    String machineId,
    api.PhoneMcpRef reference, {
    required bool enabled,
    required List<String> grantedTools,
  }) => _settingsCall(
    api.configureMcpServer(
      machineId: machineId,
      reference: reference,
      enabled: enabled,
      grantedTools: grantedTools,
    ),
  );

  @override
  Future<api.PhoneMcpServer> discoverMcpTools(
    String machineId,
    api.PhoneMcpRef reference,
    String operationId,
  ) => api.discoverMcpTools(
    machineId: machineId,
    reference: reference,
    operationId: operationId,
  );

  @override
  Future<api.PhoneMcpDiscovery> inspectMcpDiscovery(
    String machineId,
    api.PhoneMcpRef reference,
    String operationId,
  ) => api.inspectMcpDiscovery(
    machineId: machineId,
    reference: reference,
    operationId: operationId,
  );

  @override
  Future<void> removeMcpServer(String machineId, api.PhoneMcpRef reference) =>
      api.removeMcpServer(machineId: machineId, reference: reference);

  @override
  Future<String> secretAudit(String machineId, String id, {int? before}) =>
      api.secretAudit(machineId: machineId, id: id, before: before);

  @override
  Future<String> secretConsumerCandidates(
    String machineId, {
    String? projectDirectoryId,
    String? after,
  }) => api.secretConsumerCandidates(
    machineId: machineId,
    projectDirectoryId: projectDirectoryId,
    after: after,
  );

  @override
  Future<List<api.ConnectorRow>> connectorsList(String machineId) =>
      api.connectorsList(machineId: machineId);

  @override
  Future<List<api.SecretRow>> secretsList(String machineId) =>
      api.secretsList(machineId: machineId);

  @override
  Future<List<api.SecretRow>> projectSecrets(
    String machineId,
    String projectDirectoryId,
  ) => api.projectSecrets(
    machineId: machineId,
    projectDirectoryId: projectDirectoryId,
  );

  @override
  Future<List<api.SecretRow>> botSecrets(String machineId, String botId) =>
      api.botSecrets(machineId: machineId, botId: botId);

  @override
  Future<String> diagnosticsBundle(String machineId) =>
      api.diagnosticsBundle(machineId: machineId);

  @override
  Future<String> checkNetworkSettings(String machineId, int revision) =>
      api.checkNetworkSettings(machineId: machineId, revision: revision);

  @override
  Future<api.SavedFilePage> savedFiles(
    String machineId,
    String directoryId,
    String? after,
  ) => api.savedFiles(
    machineId: machineId,
    directoryId: directoryId,
    after: after,
  );

  @override
  Future<api.AttachmentInfo> attachSavedFile(
    String machineId,
    int chatId,
    int expectedRevision,
    String directoryId,
    String id, {
    required bool copyToChat,
  }) => api.attachSavedFile(
    machineId: machineId,
    chatId: chatId,
    expectedRevision: expectedRevision,
    directoryId: directoryId,
    id: id,
    copyToChat: copyToChat,
  );

  @override
  Future<String> retireSavedFile(
    String machineId,
    String directoryId,
    String id,
  ) => api.retireSavedFile(
    machineId: machineId,
    directoryId: directoryId,
    id: id,
  );

  @override
  Future<Uint8List?> savedFilePreview(
    String machineId,
    String directoryId,
    String id,
    bool expanded,
  ) => api.savedFilePreview(
    machineId: machineId,
    directoryId: directoryId,
    id: id,
    expanded: expanded,
  );

  @override
  Future<api.AttachmentChunk> savedFileChunk(
    String machineId,
    String directoryId,
    String id,
    BigInt offset,
  ) => api.savedFileChunk(
    machineId: machineId,
    directoryId: directoryId,
    id: id,
    offset: offset,
  );

  @override
  Future<api.PhoneCheckout> phoneCheckout(String machineId, int chatId) =>
      api.phoneCheckout(machineId: machineId, chatId: chatId);
  @override
  Future<api.PhoneCheckoutIssue?> phoneSelectCheckout(
    String machineId,
    int chatId, {
    required String directoryId,
    api.PhoneBranch? branch,
    String? worktree,
    required bool stash,
  }) => api.phoneSelectCheckout(
    machineId: machineId,
    chatId: chatId,
    directoryId: directoryId,
    branch: branch,
    worktree: worktree,
    stash: stash,
  );
  @override
  Future<api.PhoneDirectory> phoneFiles(
    String machineId,
    int chatId,
    String path, {
    String? cursor,
  }) => api.phoneFiles(
    machineId: machineId,
    chatId: chatId,
    path: path,
    cursor: cursor,
  );
  @override
  Future<api.PhoneFile> phoneOpenFile(
    String machineId,
    int chatId,
    String path,
  ) => api.phoneOpenFile(machineId: machineId, chatId: chatId, path: path);
  @override
  Future<api.PhoneFile?> phoneSaveFile(
    String machineId,
    int chatId,
    api.PhoneFile file,
  ) => api.phoneSaveFile(machineId: machineId, chatId: chatId, file: file);
  @override
  Future<api.PhoneTerminalScope> phoneTerminalScope(
    String machineId,
    int chatId,
  ) => api.phoneTerminalScope(machineId: machineId, chatId: chatId);
  @override
  Future<api.PhoneTerminalView> phoneStartTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String operationId,
    int cols,
    int rows, {
    required bool fullHostAccess,
  }) => api.phoneStartTerminal(
    machineId: machineId,
    scope: scope,
    operationId: operationId,
    cols: cols,
    rows: rows,
    fullHostAccess: fullHostAccess,
  );
  @override
  Future<api.PhoneTerminalView> phoneReadTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId, {
    BigInt? afterRevision,
  }) => api.phoneReadTerminal(
    machineId: machineId,
    scope: scope,
    sessionId: sessionId,
    afterRevision: afterRevision,
  );
  @override
  Future<api.PhoneTerminalView> phoneTerminalInput(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId,
    BigInt sequence,
    String text, {
    bool close = false,
    bool paste = false,
  }) => api.phoneTerminalInput(
    machineId: machineId,
    scope: scope,
    sessionId: sessionId,
    sequence: sequence,
    text: text,
    close: close,
    paste: paste,
  );
  @override
  Future<api.PhoneTerminalView> phoneResizeTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId,
    BigInt sequence,
    int cols,
    int rows,
  ) => api.phoneResizeTerminal(
    machineId: machineId,
    scope: scope,
    sessionId: sessionId,
    sequence: sequence,
    cols: cols,
    rows: rows,
  );
  @override
  String? phoneEncodeTerminalKey(
    String key, {
    required bool ctrl,
    required bool alt,
    required bool shift,
    required bool keypad,
    required bool applicationCursor,
    required bool applicationKeypad,
  }) => api.phoneEncodeTerminalKey(
    key: key,
    ctrl: ctrl,
    alt: alt,
    shift: shift,
    keypad: keypad,
    applicationCursor: applicationCursor,
    applicationKeypad: applicationKeypad,
  );
  @override
  Future<api.PhoneWorkers?> phoneSubagents(String machineId, int chatId) =>
      api.phoneSubagents(machineId: machineId, chatId: chatId);

  @override
  Future<String> phoneBrowserProfiles(String machineId) =>
      api.phoneBrowserProfiles(machineId: machineId);

  @override
  Future<String> phoneChangeBrowserProfiles(
    String machineId,
    String requestJson,
  ) => api.phoneChangeBrowserProfiles(
    machineId: machineId,
    requestJson: requestJson,
  );

  @override
  Future<int> phoneClearBrowsingData(String machineId) =>
      api.phoneClearBrowsingData(machineId: machineId);

  @override
  Future<api.PhoneDesktopView> phoneDesktop(
    String machineId,
    int chatId,
    api.PhoneDesktopAction action,
  ) => api.phoneDesktop(machineId: machineId, chatId: chatId, action: action);

  @override
  Future<api.PhoneSubagentBar> phoneSubagentBar(
    String machineId,
    int chatId,
    int? viewingWorkerChat,
  ) => api.phoneSubagentBar(
    machineId: machineId,
    chatId: chatId,
    viewingWorkerChat: viewingWorkerChat,
  );
  @override
  Future<void> stopBackgroundJob(String machineId, int chatId, String jobId) =>
      api.stopBackgroundJob(machineId: machineId, chatId: chatId, jobId: jobId);

  @override
  Future<List<api.PhoneBackgroundJob>> chatBackgroundJobs(
    String machineId,
    int chatId,
  ) => api.chatBackgroundJobs(machineId: machineId, chatId: chatId);

  @override
  Stream<api.PhoneJobOutputUpdate> phoneWatchJobOutput(
    String machineId,
    int chatId,
    String jobId, {
    int? afterOffset,
  }) {
    final watch = api.newJobOutputWatch();
    StreamSubscription<api.PhoneJobOutputUpdate>? subscription;
    late final StreamController<api.PhoneJobOutputUpdate> controller;
    controller = StreamController<api.PhoneJobOutputUpdate>(
      onListen: () {
        subscription = api
            .phoneWatchJobOutput(
              machineId: machineId,
              chatId: chatId,
              jobId: jobId,
              afterOffset: afterOffset,
              watch: watch,
            )
            .listen(
              controller.add,
              onError: controller.addError,
              onDone: controller.close,
            );
      },
      onCancel: () async {
        api.cancelJobOutputWatch(watch: watch);
        await subscription?.cancel();
      },
    );
    return controller.stream;
  }

  @override
  PhoneLive newPhoneLive() => RustPhoneLive();

  @override
  Stream<api.PhoneBrowserUpdate> phoneWatchBrowser(
    String machineId, {
    String profile = 'sandbox',
    PhoneLive? live,
  }) {
    final watch = api.newBrowserWatch();
    final picture = live is RustPhoneLive ? live.live : api.newPhoneLive();
    StreamSubscription<api.PhoneBrowserUpdate>? subscription;
    late final StreamController<api.PhoneBrowserUpdate> controller;
    controller = StreamController<api.PhoneBrowserUpdate>(
      onListen: () {
        subscription = api
            .phoneWatchBrowser(
              machineId: machineId,
              profile: profile,
              watch: watch,
              live: picture,
            )
            .listen(
              controller.add,
              onError: controller.addError,
              onDone: controller.close,
            );
      },
      onCancel: () async {
        api.cancelBrowserWatch(watch: watch);
        await subscription?.cancel();
      },
    );
    return controller.stream;
  }

  @override
  Future<api.PhoneBrowserView> phoneBrowserControl(
    String machineId,
    bool take,
    List<int> lease, {
    String profile = 'sandbox',
  }) => api.phoneBrowserControl(
    machineId: machineId,
    profile: profile,
    take: take,
    lease: Uint8List.fromList(lease),
  );
  @override
  Future<api.PhoneBrowserView> phoneBrowserInput(
    String machineId,
    List<int> lease,
    api.PhoneBrowserAction action, {
    String profile = 'sandbox',
    String text = '',
    double x = 0,
    double y = 0,
  }) => api.phoneBrowserInput(
    machineId: machineId,
    profile: profile,
    lease: Uint8List.fromList(lease),
    action: action,
    text: text,
    x: x,
    y: y,
  );
  @override
  Future<String> phoneBrowserGrant(
    String machineId,
    String profile,
    String grant,
  ) => api.phoneBrowserGrant(
    machineId: machineId,
    profile: profile,
    grant: grant,
  );
  @override
  Future<api.RunHistoryPage> runsList(
    String machineId, {
    required int from,
    required int to,
    int? before,
    required int limit,
  }) => api.runsList(
    machineId: machineId,
    from: from,
    to: to,
    before: before,
    limit: limit,
  );
  @override
  Future<void> attentionDismiss(String machineId, String eventId) =>
      api.attentionDismiss(machineId: machineId, eventId: eventId);
  @override
  Future<void> connectorReconnect(String machineId, String connectionId) =>
      api.connectorReconnect(machineId: machineId, connectionId: connectionId);
  @override
  Future<List<api.ProjectName>> projectNames(String machineId) =>
      api.projectNames(machineId: machineId);
  @override
  Future<List<api.BotChangeInfo>> listBotChanges(String machineId) =>
      api.listBotChanges(machineId: machineId);
  @override
  Future<void> discardBotChanges(
    String machineId,
    String botId,
    String projectId, {
    required String expectedRevision,
  }) => api.discardBotChanges(
    machineId: machineId,
    botId: botId,
    projectId: projectId,
    expectedRevision: expectedRevision,
  );
  @override
  Future<String> mergeBotChanges(
    String machineId,
    String botId,
    String projectId,
  ) => api.mergeBotChanges(
    machineId: machineId,
    botId: botId,
    projectId: projectId,
  );
}
