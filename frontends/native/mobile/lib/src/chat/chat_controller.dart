import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';

import '../action_feedback.dart';
import '../bridge.dart';
import '../rust/api.dart' as api;
import '../settings/phone_preferences.dart';
import 'activity.dart';
import 'composer_choices.dart';
import 'pending_sends.dart';

/// The id every row carries, whatever its kind.
String rowId(api.ChatRow row) => switch (row) {
  api.ChatRow_User(:final id) => id,
  api.ChatRow_Assistant(:final id) => id,
  api.ChatRow_Thinking(:final id) => id,
  api.ChatRow_ToolGroup(:final id) => id,
  api.ChatRow_Tool(:final id) => id,
  api.ChatRow_Notice(:final id) => id,
  api.ChatRow_UsageLimit(:final id) => id,
  api.ChatRow_Retry(:final id) => id,
  api.ChatRow_Question(:final id) => id,
};

/// What the chat screen shows about its history and active run.
@immutable
class ChatStatus {
  const ChatStatus({
    this.loading = false,
    this.running = false,
    this.stopping = false,
    this.sending = false,
    this.reconnecting = false,
    this.offline = false,
    this.runId,
  });

  final bool loading;
  final bool running;
  final bool stopping;
  final bool sending;
  final bool reconnecting;

  /// The link to the machine dropped and is being retried.
  final bool offline;

  final String? runId;

  ChatStatus copyWith({
    bool? loading,
    bool? running,
    bool? stopping,
    bool? sending,
    bool? reconnecting,
    bool? offline,
    String? runId,
    bool clearRunId = false,
  }) {
    return ChatStatus(
      loading: loading ?? this.loading,
      running: running ?? this.running,
      stopping: stopping ?? this.stopping,
      sending: sending ?? this.sending,
      reconnecting: reconnecting ?? this.reconnecting,
      offline: offline ?? this.offline,
      runId: clearRunId ? null : (runId ?? this.runId),
    );
  }
}

/// Where a proposed plan stands on the Implementation plan card.
enum PlanStage { drafting, ready, saved }

/// One open chat: its rows, the run being watched, and the saved draft.
///
/// Rows live in two segments. History is what the runtime holds for the chat plus
/// turns this screen finished. Live is the run in progress, whose order the Rust
/// side sends. A live row that is already in history updates that row in place.
/// Each row has its own notifier, so a streamed token rebuilds only its row.
class ChatController {
  ChatController({
    required this.bridge,
    required this.machineId,
    required this.chatId,
    this.ownerChatId,
    required this.pendingSends,
    this.botId,
    PhonePreferences? preferences,
  }) : _choices = pendingSends.choicesFor(machineId, chatId),
       preferences = preferences ?? PhonePreferences(bridge),
       _ownsPreferences = preferences == null {
    this.preferences.addListener(_preferencesChanged);
  }

  final PhonePreferences preferences;
  final bool _ownsPreferences;
  Future<void>? _preferencesLoad;
  api.PhoneToolCallView _lastView = api.PhoneToolCallView.minimal;
  api.PhoneToolCallView get toolView =>
      preferences.value?.toolCalls ?? api.PhoneToolCallView.minimal;

  void _preferencesChanged() {
    if (toolView != _lastView) _overrides = const {};
    _lastView = toolView;
    _publish();
  }

  final ComposerChoices _choices;
  ValueNotifier<ComposerQueue> get queue => _choices.queue;
  bool _refreshAfterRun = false;
  bool _deferredQueueDrain = false;
  String? _deferredSettledThrough;

  final KantoBridge bridge;
  final String machineId;
  final int chatId;
  final int? ownerChatId;
  String? botId;
  final PendingSends pendingSends;

  final ValueNotifier<ChatStatus> status = ValueNotifier(
    const ChatStatus(loading: true),
  );

  /// Rows the list shows, in order. Collapsed tool-call groups hide their members.
  final ValueNotifier<List<String>> visibleIds = ValueNotifier(const []);

  final ValueNotifier<api.ChatRow_Question?> pendingQuestion = ValueNotifier(
    null,
  );

  /// The bot that started this chat by messaging the project's agent.
  final ValueNotifier<String?> startedBy = ValueNotifier(null);
  final Set<String> _closedQuestions = {};

  /// Files attached for the next send. A send that goes through clears them.
  ValueNotifier<List<api.AttachmentInfo>> get attachments => _choices.attachments;

  /// The speed the next message runs with, as the sheet's Speed row keeps it.
  ValueNotifier<String> get speed => _choices.speed;

  final Map<String, ValueNotifier<api.ChatRow>> _rows = {};
  List<String> _history = const [];
  List<String> _live = const [];
  bool _historyTailRunning = false;

  /// Newest stored message included in the loaded history, independent of row keys.
  int? get historyLastMessageId => _historyLastMessageId;
  int? _historyLastMessageId;
  Map<String, TurnActivity> _activities = const {};
  TurnActivity? activity(String id) => _activities[id];
  bool isActivityStep(String id) =>
      _activities.values.any((fold) => fold.members.contains(id));
  bool activityIsOpen(String id) =>
      (toolView == api.PhoneToolCallView.full) != _overrides.contains(id);

  StreamSubscription<api.MachineUpdate>? _machineWatch;
  (String, bool)? _machineRun;
  String? _settledMachineRun;
  String? _lastEndedRun;
  String? _followRun;
  bool _machineInterrupted = false;
  bool _transcriptChanged = false;
  bool _transcriptReading = false;
  Timer? _transcriptRetry;
  String? _transcriptClippedBy;
  bool _limitReading = false;
  bool _limitWriting = false;
  bool _refreshLimitAgain = false;

  /// Rows the person opened or closed since the saved view last changed.
  Set<String> _overrides = const {};
  int? _nextBefore;
  int? _draftRevision;
  bool get draftReady => _draftRevision != null && !_openingDraft;
  api.ChatGoal? _goal;
  api.ChatGoal? get goal => _goal;
  int _draftEdits = 0;

  /// Text that no draft save or send has acknowledged yet.
  String? _pendingDraft;
  RetainedDraft? _retainedDraft;
  final draftConflict = ValueNotifier<api.DraftState?>(null);
  Future<void>? _draftSave;
  bool _openingDraft = false;
  bool _sendingDraft = false;
  bool _loadingEarlier = false;
  bool _loadedEarlier = false;
  int _historyEpoch = 0;
  final _readRetries = <Timer, Completer<void>>{};
  Timer? _draftRetry;
  int _draftDelay = 500;
  String? _verifyDraftText;
  String? _unconfirmedSendText;
  int _localTurns = 0;
  Timer? _draftTimer;
  StreamSubscription<api.RunUpdate>? _watch;
  final _outcomeWatches = <StreamIterator<api.RunUpdate>>{};
  bool _disposed = false;

  // The live terminal event supplies the ID until the transcript is saved.
  final _failedTurns = <String, String>{};
  final _retryRequests = <String, String>{};
  final _retriedTurns = <String>{};
  String? _retrySource(String id) {
    final row = _rows[id]?.value;
    if (row case api.ChatRow_Notice(failedRun: final notice?)) {
      return notice.retryAllowed ? notice.runId : null;
    }
    return _failedTurns[id];
  }

  bool canRetryRow(String id) => _retrySource(id) != null;
  bool retriedRow(String id) => _retriedTurns.contains(id);

  Future<bool> retryFailedTurn(String row) async {
    final source = _retrySource(row);
    final current = status.value;
    if (_disposed || source == null || retriedRow(row) || current.running ||
        current.sending || current.loading || queue.value.sending != null) {
      return true;
    }
    status.value = current.copyWith(sending: true);
    try {
      final existing = _retryRequests[row];
      final request = existing ?? jsonEncode({
        'runtime_id': (await bridge.machineDetails(machineId)).runtimeId,
        'chat_id': chatId,
        'source_run_id': source,
        'operation_id': _newQueueId(),
      });
      if (_disposed) return true;
      _retryRequests[row] = request;

      Future<Map<String, dynamic>> call({required bool readOnly}) async =>
          jsonDecode(await bridge.retryFailedTurn(
            machineId, request, readOnly: readOnly,
          )) as Map<String, dynamic>;

      // A missing reply is not proof that a fresh run wasn't admitted.
      var result = existing == null
          ? await call(readOnly: false)
          : await call(readOnly: true);
      if (!_disposed && result['status'] == 'not_observed' && existing != null) {
        result = await call(readOnly: false);
      }
      if (_disposed) return true;
      if (result['status'] != 'accepted') {
        if (result['status'] == 'ineligible' || result['status'] == 'conflict') {
          _retryRequests.remove(row);
        }
        return false;
      }
      final runId = result['receipt']['run']['run_id'] as String;
      if (runId.isEmpty || runId == source) return false;
      _retriedTurns.add(row);
      _retryRequests.remove(row);
      _watchRun(runId, 0);
      return true;
    } catch (_) {
      return false;
    } finally {
      if (!_disposed) {
        status.value = status.value.copyWith(sending: false);
        _resumeDraftSaves();
        _followMachineRun();
        _drainIfDeferred();
      }
    }
  }

  final _retryDeadlines = <String, DateTime>{};
  final workerRows = ValueNotifier(<String, api.PhoneWorker>{});
  StreamSubscription<api.MachineUpdate>? _workerWatch;
  bool _readingWorkers = false;
  bool _hasWorkerRows = false;
  bool _refreshWorkersAgain = false;

  /// Where each background command of this chat is, by job id.
  final jobStates = ValueNotifier(<String, api.PhoneJobState>{});
  final _jobsAskedFor = <String>{};
  Timer? _jobPoll;
  bool _readingJobs = false;
  bool _readJobsAgain = false;

  /// Reads the chat's background commands once for a row's job it hasn't
  /// seen, then every few seconds while one runs.
  void watchJob(String jobId) {
    if (_jobsAskedFor.add(jobId) && !jobStates.value.containsKey(jobId)) {
      unawaited(_readJobs());
    }
  }

  Future<void> _readJobs() async {
    if (_disposed) return;
    if (_readingJobs) {
      _readJobsAgain = true;
      return;
    }
    _readingJobs = true;
    _jobPoll?.cancel();
    try {
      final jobs = await bridge.chatBackgroundJobs(machineId, chatId);
      if (!_disposed) {
        jobStates.value = {for (final job in jobs) job.id: job.state};
      }
    } catch (_) {
      // Keep the last snapshot; the next read tries again.
    } finally {
      _readingJobs = false;
    }
    if (_disposed) return;
    if (_readJobsAgain) {
      _readJobsAgain = false;
      unawaited(_readJobs());
    } else if (jobStates.value.containsValue(api.PhoneJobState.running)) {
      _jobPoll = Timer(
        const Duration(seconds: 3),
        () => unawaited(_readJobs()),
      );
    }
  }

  void watchWorkerRows() {
    if (_workerWatch != null) return;
    _workerWatch = bridge.watchMachine(machineId).listen((event) {
      if ((event is api.MachineUpdate_WorkersChanged &&
              event.chatId == (ownerChatId ?? chatId)) ||
          (event is api.MachineUpdate_DataChanged &&
              event.machineId == machineId &&
              event.domain == api.PhoneChangeDomain.all)) {
        unawaited(_refreshWorkerRows());
      }
    }, onError: (Object _) {});
    unawaited(_refreshWorkerRows());
  }

  Future<void> _refreshWorkerRows() async {
    if (_disposed) return;
    if (_readingWorkers) {
      _refreshWorkersAgain = true;
      return;
    }
    _readingWorkers = true;
    try {
      Future<List<api.PhoneWorker>> read() async =>
          (await bridge.phoneSubagents(machineId, ownerChatId ?? chatId))
              ?.workers ??
          const [];
      final workers = _hasWorkerRows ? await read() : await _retryRead(read);
      if (_disposed || workers == null) return;
      _hasWorkerRows = true;
      workerRows.value = {for (final worker in workers) worker.runId: worker};
    } catch (_) {
      // Keep the last snapshot until the next worker update.
    } finally {
      _readingWorkers = false;
      if (_refreshWorkersAgain) {
        _refreshWorkersAgain = false;
        unawaited(_refreshWorkerRows());
      }
    }
  }

  ValueNotifier<api.ChatRow>? rowNotifier(String id) => _rows[id];

  DateTime retryDeadline(String id) => _retryDeadlines[id]!;

  bool isLiveRow(String id) => _live.contains(id);

  /// When each row was written, UTC Unix seconds: the machine's time for stored
  /// rows, the time it arrived for a row the run is still streaming.
  final Map<String, int> _times = {};

  int? timeOf(String id) => _times[id];

  /// The bot that wrote each stored reply, where one did.
  final Map<String, String> _writers = {};

  String? writerOf(String id) => _writers[id];

  Future<api.ChatHistory> _openHistory() async {
    final history = await bridge.openChat(machineId, chatId);
    _noteTimes(history.times, history.writers);
    return history;
  }

  Future<api.EarlierRows> _earlierPage(int before) async {
    final page = await bridge.earlierRows(machineId, chatId, before);
    _noteTimes(page.times, page.writers);
    return page;
  }

  void _noteTimes(List<api.RowTime> times, List<api.RowWriter> writers) {
    for (final time in times) {
      _times[time.id] = time.at;
    }
    for (final writer in writers) {
      _writers[writer.id] = writer.botId;
    }
  }

  bool isGroupOpen(String headerId) => _overrides.contains(headerId);

  bool isDetailsShown(String id) =>
      (toolView == api.PhoneToolCallView.full) != _overrides.contains(id);

  /// Loads history and draft independently; neither blocks the other.
  Future<api.DraftState?> open() async {
    if (_ownsPreferences && !preferences.loaded) {
      _preferencesLoad ??= preferences.load();
    }
    final edits = _draftEdits;
    _machineWatch ??= bridge.watchMachineWithLink(machineId).listen(
      _onMachineUpdate,
      onError: (Object _) {},
    );
    unawaited(_reloadHistory());
    _openingDraft = true;
    try {
      await pendingSends.draftSend(machineId, chatId);
      if (_disposed) return null;
      await pendingSends.closingDraftSave(machineId, chatId);
      if (_disposed) return null;
      _readRetainedDraft();
      final retained = _retainedDraft;
      if (retained != null && edits == _draftEdits) {
        _pendingDraft = retained.text;
      }
      if (_draftRevision == null) {
        final draft = await _retryRead(() => bridge.loadDraft(machineId, chatId));
        if (_disposed || draft == null) return null;
        _draftRevision = draft.revision;
        if (retained == null) return draft;
      }
      return api.DraftState(
        text: retained?.text ?? '',
        revision: _draftRevision!,
      );
    } finally {
      _openingDraft = false;
      if (!_disposed) _resumeDraftSaves();
    }
  }

  Future<T?> _retryRead<T>(
    Future<T> Function() read, {
    bool Function()? isCurrent,
  }) async {
    var delay = 500;
    bool current() => !_disposed && (isCurrent?.call() ?? true);
    while (current()) {
      try {
        final result = await read();
        return current() ? result : null;
      } catch (_) {
        if (!current()) return null;
        final ready = Completer<void>();
        final timer = Timer(Duration(milliseconds: delay), ready.complete);
        _readRetries[timer] = ready;
        await ready.future;
        _readRetries.remove(timer);
        if (delay < 8000) delay *= 2;
      }
    }
    return null;
  }

  /// Refreshes the tail without dropping pages already loaded above it.
  Future<void> _reloadHistory({bool completed = false}) async {
    final lostRun = status.value.reconnecting && _watch == null
        ? status.value.runId
        : null;
    final epoch = ++_historyEpoch;
    final watch = _watch;
    bool current() => epoch == _historyEpoch && identical(watch, _watch);
    final history = await _retryRead(
      _openHistory,
      isCurrent: current,
    );
    if (_disposed || !current() || history == null) return;
    var rows = history.rows;
    var nextBefore = history.nextBefore;
    final oldIds = _history.toSet();
    // A long burst can move the newest page past every retained row. Fill
    // that gap before splicing so earlier pages never become disconnected.
    while (_loadedEarlier &&
        nextBefore != null &&
        !rows.any((row) => oldIds.contains(rowId(row)))) {
      final before = nextBefore;
      final page = await _retryRead(
        () => _earlierPage(before),
        isCurrent: () => epoch == _historyEpoch,
      );
      if (_disposed || !current() || page == null) return;
      rows = [...page.rows, ...rows];
      nextBefore = page.nextBefore;
      if (nextBefore != null && nextBefore >= before) return;
    }
    final active = history.activeRun;
    final refreshAfter =
        active != null &&
        active.runId == status.value.runId &&
        _refreshAfterRun;
    _watch?.cancel();
    _watch = null;
    _live = const [];
    _historyLastMessageId = history.lastMessageId;
    _historyTailRunning = active != null;
    startedBy.value = history.startedBy;
    final tail = [for (final row in rows) _store(row)];
    final shared = tail.where(oldIds.contains).firstOrNull;
    final sharedAt = shared == null ? -1 : _history.indexOf(shared);
    if (_loadedEarlier && sharedAt > 0 && nextBefore != null) {
      final refreshedIds = tail.toSet();
      _history = [
        for (final id in _history.take(sharedAt))
          if (!refreshedIds.contains(id)) id,
        ...tail,
      ];
    } else {
      _history = tail;
      _nextBefore = nextBefore;
      if (sharedAt < 0) _loadedEarlier = false;
    }
    _publish(prune: true);
    if (active != null) {
      status.value = status.value.copyWith(loading: false, reconnecting: false);
      _watchRun(active.runId, active.replayAfter, refreshAfter: refreshAfter);
    } else {
      if (lostRun != null && queue.value.messages.isNotEmpty) {
        final outcome = await _readRunOutcome(lostRun);
        if (_disposed || epoch != _historyEpoch) return;
        if (outcome != null) _lastEndedRun = lostRun;
        completed = outcome == api.RunOutcome.completed;
      }
      _refreshAfterRun = false;
      status.value = status.value.copyWith(
        loading: false,
        running: false,
        stopping: false,
        reconnecting: false,
        clearRunId: true,
      );
      if (_currentUsageRow != null) unawaited(_refreshUsageLimit());
      if (completed) {
        _sendNext(settledThrough: _hasUnstoredAnswer ? _history.last : null);
      } else if (queue.value.messages.isNotEmpty &&
          (lostRun != null || queue.value.sending == null)) {
        // Without a completion event, don't assume the previous run worked.
        _setQueue(paused: true);
      }
      _followMachineRun();
    }
    unawaited(_refreshTranscript());
  }

  /// Updates settled rows without touching the run watch or the older cursor.
  Future<void> _refreshSettledHistory() async {
    final epoch = _historyEpoch;
    final watch = _watch;
    bool current() =>
        epoch == _historyEpoch &&
        identical(watch, _watch) &&
        !status.value.running &&
        !status.value.sending &&
        queue.value.sending == null;

    final history = await _retryRead(
      _openHistory,
      isCurrent: current,
    );
    if (history == null || history.activeRun != null) return;
    final merged = await _mergeSettledRows(
      history.rows,
      history.nextBefore,
      current,
    );
    if (merged && !_disposed) _publish();
  }

  /// A queued send may win the race with the idle history read. Use the sent
  /// message as an exclusive cursor, so the new run is never part of this read.
  Future<void> _refreshHistoryBeforeSend(int before, String through) async {
    bool current() => _history.contains(through);
    final page = await _retryRead(
      () => _earlierPage(before),
      isCurrent: current,
    );
    if (page == null) return;
    final merged = await _mergeSettledRows(
      page.rows,
      page.nextBefore,
      current,
      through: through,
    );
    if (merged && !_disposed) _publish();
  }

  Future<bool> _mergeSettledRows(
    List<api.ChatRow> rows,
    int? nextBefore,
    bool Function() isCurrent, {
    String? through,
  }) async {
    bool current() => !_disposed && isCurrent();

    // The latest page may be entirely inside the finished turn. Read back to
    // a row we already have, not to a page-dependent tool group header.
    final pages = [rows];
    var before = nextBefore;
    while (current()) {
      final page = pages.last;
      final end = through == null
          ? _history.length
          : _history.indexOf(through) + 1;
      // A live tool already has a stable ID, but anchoring on it could leave
      // the first part of the same turn in its provisional form.
      final known = _history
          .take(end)
          .takeWhile((id) => !id.startsWith('local-') && !id.startsWith('run:'))
          .where(_isStoredRow)
          .toSet();
      final anchor = page.lastIndexWhere((row) => known.contains(rowId(row)));
      if (anchor >= 0) {
        // Overlap locates the new tail. Keep the loaded projection: a fresh
        // page can contain only part of an older script or tool group.
        final keep = _history.indexOf(rowId(page[anchor])) + 1;
        for (final row in page.take(anchor + 1)) {
          if (row is api.ChatRow_Assistant &&
              row.finalAnswer &&
              known.contains(row.id)) {
            _store(row);
          }
        }
        _history = [
          ..._history.take(keep),
          for (final row in page.skip(anchor + 1)) _store(row),
          for (final newer in pages.reversed.skip(1))
            for (final row in newer) _store(row),
          ..._history.skip(end),
        ];
        return true;
      }

      final cursor = before;
      if (cursor == null) {
        if (_nextBefore != null || known.isNotEmpty) return false;
        _history = [
          for (final page in pages.reversed)
            for (final row in page) _store(row),
          ..._history.skip(end),
        ];
        return true;
      }
      final older = _nextBefore;
      if (older != null && cursor <= older) return false;
      final earlier = await _retryRead(
        () => _earlierPage(cursor),
        isCurrent: current,
      );
      if (earlier == null) return false;
      before = earlier.nextBefore;
      if (before != null && before >= cursor) return false;
      pages.add(earlier.rows);
    }
    return false;
  }

  bool _isStoredRow(String id) => id.startsWith('m:') || id.startsWith('tool:');

  bool get _hasUnstoredAnswer => _history.any((id) {
    final row = _rows[id]?.value;
    return row is api.ChatRow_Assistant && row.finalAnswer && !_isStoredRow(id);
  });

  Future<void> _refreshFinishedHistory() async {
    final watch = _watch;
    final epoch = _historyEpoch;
    final history = await _openHistory();
    if (_disposed ||
        !identical(watch, _watch) ||
        epoch != _historyEpoch ||
        status.value.running ||
        history.activeRun != null) {
      return;
    }
    final through = history.lastMessageId;
    if (through != null &&
        through > (_historyLastMessageId ?? 0) &&
        history.rows.isNotEmpty) {
      // Replace the settled replay with the stored projection. Keep any older
      // rows already loaded when the new page overlaps the previous history.
      final overlap = _history.indexOf(rowId(history.rows.first));
      final preserveEarlier = history.nextBefore != null && overlap >= 0;
      final earlier = preserveEarlier
          ? _history.take(overlap).toList()
          : const <String>[];
      if (!preserveEarlier) {
        _historyEpoch++;
        _nextBefore = history.nextBefore;
      }
      _history = [...earlier, for (final row in history.rows) _store(row)];
      _historyLastMessageId = through;
      _publish();
      return;
    }

    // A final answer may already have been stored when this watch began.
    for (final row in history.rows) {
      if (row is api.ChatRow_Assistant && row.finalAnswer) {
        final stored = _rows[row.id];
        if (stored != null && _history.contains(row.id)) stored.value = row;
      }
    }
  }

  /// Loads the page above the rows already shown.
  Future<void> loadEarlier() async {
    final before = _nextBefore;
    if (before == null || _loadingEarlier) return;
    final epoch = _historyEpoch;
    bool current() => epoch == _historyEpoch && before == _nextBefore;
    _loadingEarlier = true;
    try {
      final page = await _retryRead(
        () => _earlierPage(before),
        isCurrent: current,
      );
      if (_disposed || !current() || page == null) return;
      final retained = _history.toSet();
      final earlier = [
        for (final row in page.rows)
          if (!retained.contains(rowId(row))) _store(row),
      ];
      _history = [...earlier, ..._history];
      _nextBefore = page.nextBefore;
      _loadedEarlier = true;
      _publish();
    } finally {
      _loadingEarlier = false;
    }
  }

  /// Adds an uploaded file to the next send.
  void addAttachment(api.AttachmentInfo file) {
    attachments.value = [...attachments.value, file];
  }

  /// Adds an existing Saved file to this chat's next send after it is confirmed.
  Future<api.AttachmentInfo> attachSavedFile(
    api.SavedFileRow row, {
    bool copyToChat = false,
  }) async {
    final revision = _draftRevision;
    final attaching = _choices.attachingSavedFile;
    final id = row.file.id;
    if (_disposed ||
        revision == null ||
        status.value.sending ||
        attaching.value != null ||
        _choices.changingProject.value ||
        pendingSends.fileIsRetiring(machineId, id)) {
      throw StaleAction.draft;
    }
    attaching.value = id;
    try {
      final file = await bridge.attachSavedFile(
        machineId,
        chatId,
        revision,
        row.directoryId,
        id,
        copyToChat: copyToChat,
      );
      if (_disposed || status.value.sending || revision != _draftRevision) {
        throw StaleAction.draft;
      }
      if (!attachments.value.any((attached) => attached.id == file.id)) {
        addAttachment(file);
      }
      return file;
    } finally {
      attaching.value = null;
    }
  }

  Listenable get projectLockChanges => Listenable.merge([
    status,
    attachments,
    _choices.attachingSavedFile,
    _choices.changingProject,
  ]);

  bool get projectLocked =>
      _disposed ||
      status.value.running ||
      attachments.value.isNotEmpty ||
      _choices.attachingSavedFile.value != null ||
      _choices.changingProject.value;

  Future<api.ProjectChoice?> changeProject(String value) async {
    if (projectLocked) throw StaleAction.draft;
    _choices.changingProject.value = true;
    try {
      return await bridge.openProject(machineId, chatId, value);
    } finally {
      _choices.changingProject.value = false;
    }
  }

  bool canRetireSavedFile(String id) => !pendingSends.fileIsQueued(machineId, id);

  Future<void> retireSavedFile(api.SavedFileRow row) async {
    final id = row.file.id;
    if (_disposed || !pendingSends.beginFileRetirement(machineId, id)) {
      throw StaleAction.draft;
    }
    var removed = false;
    try {
      final retired = await bridge.retireSavedFile(
        machineId,
        row.directoryId,
        id,
      );
      if (retired != id) throw StateError('Wrong file');
      removed = true;
    } finally {
      pendingSends.endFileRetirement(machineId, id, removed: removed);
    }
  }

  /// Takes a file out of the next send.
  void removeAttachment(String id) {
    attachments.value = [
      for (final file in attachments.value)
        if (file.id != id) file,
    ];
  }

  /// Takes the current composer contents into this chat's queue.
  bool enqueue(String text) {
    final files = attachments.value;
    if (files.any((file) => pendingSends.fileIsRetiring(machineId, file.id))) {
      return false;
    }
    final item = QueuedMessage(_newQueueId(), text, files, speed.value);
    _setQueue(messages: [...queue.value.messages, item]);
    attachments.value = const [];
    draftChanged('');
    return true;
  }

  bool beginQueuedEdit(QueuedMessage item) =>
      !_disposed &&
      queue.value.messages.contains(item) &&
      queue.value.sending != item.id &&
      _choices.editingQueueEntries.add(item);

  void cancelQueuedEdit(QueuedMessage item) {
    _choices.editingQueueEntries.remove(item);
  }

  bool finishQueuedEdit(QueuedMessage item, String text) {
    if (!_choices.editingQueueEntries.remove(item) || _disposed) return false;
    return editQueued(item, text);
  }


  bool editQueued(QueuedMessage item, String text) {
    if (!queue.value.messages.contains(item) ||
        queue.value.sending == item.id) {
      return false;
    }
    final edited = text.trim();
    if (bridge.parseGoalCommand(edited) != null) return false;
    if (edited.isEmpty && item.files.isEmpty) {
      removeQueued(item);
    } else if (edited != item.text) {
      _setQueue(
        messages: [
          for (final message in queue.value.messages)
            if (message == item)
              // An edited message must not reuse an earlier send's identity.
              QueuedMessage(_newQueueId(), edited, item.files, item.speed)
            else
              message,
        ],
      );
    }
    _sendNext();
    return true;
  }

  void removeQueued(QueuedMessage item) {
    if (queue.value.sending == item.id ||
        _choices.editingQueueEntries.contains(item)) {
      return;
    }
    _setQueue(
      messages: queue.value.messages.where((entry) => entry != item).toList(),
    );
  }

  void resumeQueue() {
    if (status.value.running || status.value.sending) return;
    _setQueue(paused: false);
    _sendNext();
  }

  static String _newQueueId() {
    final random = Random.secure();
    return List.generate(
      16,
      (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
    ).join();
  }

  void _setQueue({
    List<QueuedMessage>? messages,
    bool? paused,
    bool clearSending = false,
    String? sending,
  }) {
    final previous = queue.value;
    final entries = messages ?? previous.messages;
    queue.value = (
      messages: entries,
      paused: entries.isNotEmpty && (paused ?? previous.paused),
      sending: clearSending ? null : sending ?? previous.sending,
    );
  }

  void _sendNext({String? settledThrough}) {
    if (_disposed || status.value.running) return;
    final state = queue.value;
    if (state.paused || state.messages.isEmpty) return;
    if (status.value.sending || state.sending != null) {
      _deferredQueueDrain = true;
      _deferredSettledThrough = settledThrough ?? _deferredSettledThrough;
    } else {
      unawaited(sendQueued(state.messages.first, settledThrough: settledThrough));
    }
  }

  void _drainIfDeferred() {
    if (!_deferredQueueDrain) return;
    _deferredQueueDrain = false;
    final through = _deferredSettledThrough;
    _deferredSettledThrough = null;
    _sendNext(settledThrough: through);
  }

  Future<void> sendQueued(QueuedMessage item, {bool sendNow = false, String? settledThrough}) async {
    final state = queue.value;
    if (_disposed ||
        status.value.loading ||
        status.value.sending ||
        state.sending != null ||
        !state.messages.contains(item) ||
        _choices.editingQueueEntries.contains(item)) {
      return;
    }
    final runId = item.steeringRunId ?? status.value.runId;
    _setQueue(sending: item.id);
    final firstTry = item.steering == null;
    var steering = item.steering ?? (sendNow && runId != null);
    try {
      // A lost reply can be reconciled only against the original run.
      if (steering && runId != null) {
        item.steeringRunId = runId;
        await bridge.steerChat(
          machineId,
          chatId,
          runId,
          item.text,
          item.attachmentIds,
          item.id,
        );
        if (!_disposed && status.value.runId != null) {
          _refreshAfterRun = true;
          if (firstTry && status.value.runId == runId) {
            _addSentRow(item.text, item.files, steered: true);
          }
        } else if (!_disposed) {
          unawaited(_reloadHistory(completed: !queue.value.paused));
        }
      } else {
        steering = false;
        final outcome = await bridge.sendQueuedMessage(
          machineId,
          chatId,
          item.text,
          item.attachmentIds,
          item.speed,
          item.id,
          botId: botId,
        );
        if (!_disposed) {
          if (outcome.reconciled && status.value.runId != null) {
            _refreshAfterRun = true;
            if (status.value.runId != outcome.runId) {
              // This receipt belongs to an older run. Don't replay its rows
              // into the current run or change which run Stop targets.
              final ending = await _readRunOutcome(outcome.runId);
              if (!_disposed && ending != api.RunOutcome.completed) {
                _setQueue(paused: true);
              }
            }
          } else {
            if (!outcome.reconciled) _addSentRow(item.text, item.files);
            _watchRun(outcome.runId, 0, refreshAfter: outcome.reconciled);
            if (settledThrough != null) {
              unawaited(_refreshHistoryBeforeSend(outcome.userMessageId.toInt(), settledThrough));
            }
          }
        }
      }
      _setQueue(
        messages: queue.value.messages.where((entry) => entry != item).toList(),
        clearSending: true,
      );
    } catch (_) {
      item.steering = steering;
      _setQueue(paused: true, clearSending: true);
      if (!_disposed && !status.value.running && _hasUnstoredAnswer) {
        unawaited(_refreshSettledHistory());
      }
    } finally {
      _followMachineRun();
      _drainIfDeferred();
    }
  }

  /// Where a proposed plan stands. As on the web, the latest plan with no later
  /// message from you waits for approval; a plan the live run just made is
  /// still being prepared.
  PlanStage planStage(String id) {
    if (status.value.running) {
      return _live.contains(id) ? PlanStage.drafting : PlanStage.saved;
    }
    for (final row in [..._history, ..._live].reversed) {
      switch (_rows[row]?.value) {
        case api.ChatRow_User():
          return PlanStage.saved;
        case api.ChatRow_Tool(plan: _?):
          return row == id ? PlanStage.ready : PlanStage.saved;
        default:
          break;
      }
    }
    return PlanStage.saved;
  }

  /// Starts the proposed plan by sending "execute it", as the web does. The
  /// draft and attached files stay for the next message. Null when the chat
  /// is busy and nothing was sent.
  Future<bool?> executePlan() async {
    const text = 'execute it';
    if (_disposed ||
        status.value.loading ||
        status.value.running ||
        status.value.sending ||
        queue.value.sending != null) {
      return null;
    }
    status.value = status.value.copyWith(sending: true);
    try {
      final outcome = await bridge.sendQueuedMessage(
        machineId,
        chatId,
        text,
        const [],
        speed.value,
        _newQueueId(),
        botId: botId,
      );
      if (!_disposed) {
        if (!outcome.reconciled) _addSentRow(text, const []);
        _watchRun(outcome.runId, 0, refreshAfter: outcome.reconciled);
      }
      return true;
    } catch (_) {
      return false;
    } finally {
      if (!_disposed) status.value = status.value.copyWith(sending: false);
      _followMachineRun();
      _drainIfDeferred();
    }
  }

  void _addSentRow(
    String text,
    List<api.AttachmentInfo> files, {
    bool steered = false,
  }) {
    if (!steered) _settleLive();
    final localId = 'local-${_localTurns++}';
    _store(
      api.ChatRow.user(
        id: localId,
        text: text,
        attachments: files,
        steered: steered,
      ),
    );
    if (steered) {
      _live = [..._live, localId];
    } else {
      _history = [..._history, localId];
    }
    _publish();
  }

  /// Applies a goal command without sending a prompt or moving attached files.
  Future<api.ChatGoal?> applyGoal(api.GoalIntent intent) async {
    if (_disposed || status.value.sending) return null;
    status.value = status.value.copyWith(sending: true);
    try {
      // Clear must not overwrite a newer goal than the one we have seen.
      final expected = chatId > 0 && intent is! api.GoalIntent_Show
          ? (goal ??
                    await bridge.applyChatGoal(
                      machineId,
                      chatId,
                      const api.GoalIntent.show_(),
                    ))
                .revision
          : null;
      if (_disposed) return null;
      return _goal = await bridge.applyChatGoal(
        machineId,
        chatId,
        intent,
        expectedRevision: expected,
      );
    } catch (_) {
      _goal = null;
      return null;
    } finally {
      if (!_disposed) {
        status.value = status.value.copyWith(sending: false);
        _resumeDraftSaves();
        _followMachineRun();
        _drainIfDeferred();
      }
    }
  }

  bool hasUnconfirmedSend(String text) =>
      pendingSends.sendFor(machineId, chatId, text) != null;

  /// Sends a normal prompt as a new run; goal commands are routed separately.
  Future<api.SendOutcome?> send(
    String text, {
    ValueChanged<String>? onStale,
  }) async {
    if (_disposed ||
        _limitWriting ||
        status.value.sending ||
        queue.value.sending != null ||
        _openingDraft ||
        (draftConflict.value != null && !hasUnconfirmedSend(text)) ||
        pendingSends.draftSend(machineId, chatId) != null) {
      return null;
    }
    final sending = Completer<void>();
    pendingSends.beginDraftSend(machineId, chatId, sending.future);
    _sendingDraft = true;
    status.value = status.value.copyWith(sending: true);
    try {
      return await _sendDraft(text, onStale);
    } finally {
      _sendingDraft = false;
      pendingSends.endDraftSend(machineId, chatId);
      sending.complete();
      if (!_disposed) status.value = status.value.copyWith(sending: false);
      _resumeDraftSaves();
      _followMachineRun();
      _drainIfDeferred();
    }
  }

  Future<api.SendOutcome?> _sendDraft(
    String text,
    ValueChanged<String>? onStale,
  ) async {
    final files = List<api.AttachmentInfo>.of(attachments.value);
    final sentSpeed = speed.value;
    final edits = _draftEdits;
    final snapshot = _pendingDraft ?? text;
    _draftTimer?.cancel();
    _draftRetry?.cancel();
    // A save already on its way must land first, so the revision sent is current.
    await _draftSave;
    if (_disposed) return null;
    // A pending receipt may be checked even if another draft now exists.
    final earlier = pendingSends.sendFor(machineId, chatId, text);
    if (draftConflict.value != null && earlier == null) return null;
    final revision = _draftRevision;
    if (revision == null) return null;
    final send =
        earlier ?? PendingSend(text, revision, snapshot, files, sentSpeed);
    pendingSends.remember(machineId, chatId, send);
    final api.SendOutcome outcome;
    try {
      outcome = await bridge.sendMessage(
        machineId,
        chatId,
        text,
        send.revision,
        send.attachmentIds,
        send.speed,
        botId: botId,
      );
    } catch (error) {
      if (error == api.ChatSendFailure.draftChanged) {
        if (_pendingDraft != null) _verifyDraftText = snapshot;
      } else if (error != api.ChatSendFailure.rejected) {
        _unconfirmedSendText = send.text;
      }
      if (earlier == null &&
          (error == api.ChatSendFailure.rejected ||
              error == api.ChatSendFailure.draftChanged)) {
        pendingSends.forget(machineId, chatId, text);
      }
      final staleMessage = StaleAction.messageFor(error);
      if (!_disposed && staleMessage != null) onStale?.call(staleMessage);
      return null;
    }
    _acknowledgeSend(send);
    final conflict = _disposed ? null : draftConflict.value;
    final currentRevision = _draftRevision!;
    final consumed =
        outcome.draftConsumed &&
        edits == _draftEdits &&
        outcome.draftRevision >= currentRevision &&
        (conflict == null || outcome.draftRevision >= conflict.revision);
    if (outcome.draftRevision > currentRevision) {
      _draftRevision = outcome.draftRevision;
    }
    if (consumed) {
      _pendingDraft = null;
      _verifyDraftText = null;
      if (!_disposed) draftConflict.value = null;
      _forgetRetainedDraft();
    }
    if (_disposed) return outcome;
    status.value = status.value.copyWith(loading: false);
    if (outcome.reconciled) {
      // An old receipt must not replace a run already being watched.
      if (status.value.runId != null) {
        _refreshAfterRun = true;
      } else {
        status.value = status.value.copyWith(
          running: true,
          stopping: false,
          runId: outcome.runId,
        );
        unawaited(_reloadHistory());
      }
    } else {
      _addSentRow(text, send.files);
      _watchRun(outcome.runId, 0);
    }
    return api.SendOutcome(
      runId: outcome.runId,
      userMessageId: outcome.userMessageId,
      draftRevision: outcome.draftRevision,
      draftConsumed: consumed,
      reconciled: outcome.reconciled,
    );
  }

  void _acknowledgeSend(PendingSend send) {
    pendingSends.forget(machineId, chatId, send.text);
    final sentIds = send.attachmentIds.toSet();
    attachments.value = [
      for (final file in attachments.value)
        if (!sentIds.contains(file.id)) file,
    ];
    if (_unconfirmedSendText == send.text) _unconfirmedSendText = null;
  }

  /// Returns false only when the stop request was refused or not confirmed.
  Future<bool> stop() async {
    final runId = status.value.runId;
    if (runId == null || status.value.stopping) return true;
    status.value = status.value.copyWith(stopping: true);
    try {
      await bridge.stopRun(machineId, runId);
      return true;
    } catch (_) {
      if (_disposed || status.value.runId != runId) return true;
      status.value = status.value.copyWith(stopping: false);
      return false;
    }
  }

  /// Submits the person's choices for one question.
  Future<void> answer(
    String questionId,
    List<List<int>> selected,
    List<String> other,
  ) {
    return bridge.answerQuestion(
      machineId,
      chatId,
      questionId,
      selected,
      other,
    );
  }

  void closeQuestion(api.ChatRow_Question question, {bool dismissed = false}) {
    if (_disposed) return;
    _closedQuestions.add(question.id);
    final current = _rows[question.id]?.value;
    if (dismissed &&
        current is api.ChatRow_Question &&
        current.status == api.PhoneQuestionStatus.pending) {
      _store(current.copyWith(status: api.PhoneQuestionStatus.dismissed));
    }
    _publish();
  }

  /// Opens or closes one group or call's details, against the full view.
  void toggleOverride(String id) {
    final overrides = {..._overrides};
    if (!overrides.remove(id)) overrides.add(id);
    _overrides = overrides;
    _publish();
  }

  /// Cycles the saved view; preference changes discard per-row choices.
  Future<void> cycleToolView() async {
    final saved = preferences.value;
    if (saved == null) return;
    final next = switch (toolView) {
      api.PhoneToolCallView.full => api.PhoneToolCallView.minimal,
      api.PhoneToolCallView.minimal => api.PhoneToolCallView.compressed,
      api.PhoneToolCallView.compressed => api.PhoneToolCallView.full,
    };
    await preferences.update((current) => current.copyWith(toolCalls: next));
  }

  /// Saves the composer text after a short pause in typing.
  void draftChanged(String text) {
    _draftEdits++;
    _pendingDraft = text;
    _draftTimer?.cancel();
    _draftRetry?.cancel();
    _draftTimer = Timer(const Duration(milliseconds: 800), _resumeDraftSaves);
  }

  void _resumeDraftSaves() {
    if (_disposed ||
        _pendingDraft == null ||
        _draftRevision == null ||
        _draftTimer?.isActive == true ||
        _openingDraft ||
        _sendingDraft ||
        status.value.sending ||
        draftConflict.value != null) {
      return;
    }
    _draftSave ??= Future<void>.microtask(_drainDraftSaves);
  }

  void _readRetainedDraft() {
    final retained = pendingSends.retainedDraft(machineId, chatId);
    _retainedDraft = retained;
    _draftRevision = retained?.revision;
    _verifyDraftText = retained?.verifyText;
    _unconfirmedSendText = retained?.sentText;
  }

  Future<void> _saveOnClose(
    Future<void>? previous,
    Future<void>? sending,
    Future<void>? saving,
  ) async {
    await previous;
    await sending;
    if (_pendingDraft == null) return;
    try {
      if (_draftRevision == null) {
        _readRetainedDraft();
        _draftRevision ??= (await bridge.loadDraft(machineId, chatId)).revision;
      }
      // An in-flight save owns this flush, including any newer local text.
      await (saving ?? _drainDraftSaves());
    } catch (_) {
      // An unread revision must not become a save against revision zero.
    } finally {
      if (_pendingDraft case final text?) {
        pendingSends.retainDraft(
          machineId,
          chatId,
          _retainedDraft,
          RetainedDraft(
            text,
            _draftRevision,
            _verifyDraftText,
            _unconfirmedSendText,
          ),
        );
      }
    }
  }

  void _forgetRetainedDraft() {
    final retained = _retainedDraft;
    if (retained == null) return;
    pendingSends.forgetDraft(machineId, chatId, retained);
    _retainedDraft = null;
  }

  /// Uses the exact snapshot the person reviewed, never an unobserved revision.
  bool resolveDraftConflict(api.DraftState other, {required bool keepMine}) {
    if (_disposed || !identical(draftConflict.value, other)) return false;
    _draftRevision = other.revision;
    _verifyDraftText = null;
    if (!keepMine) {
      _draftEdits++;
      _pendingDraft = null;
      _forgetRetainedDraft();
    }
    draftConflict.value = null;
    _resumeDraftSaves();
    return true;
  }

  /// After a failed save, check what landed before trying the latest text again.
  Future<void> _drainDraftSaves() async {
    bool ready() =>
        _pendingDraft != null &&
        _draftTimer?.isActive != true &&
        !_sendingDraft &&
        (_disposed || (!status.value.sending && draftConflict.value == null));
    try {
      while (ready()) {
        if (_verifyDraftText case final submitted?) {
          try {
            final draft = await bridge.loadDraft(machineId, chatId);
            if (draft.revision > _draftRevision! &&
                draft.text != submitted &&
                draft.text != _pendingDraft) {
              final sentText = _unconfirmedSendText;
              final send = sentText == null
                  ? null
                  : pendingSends.sendFor(machineId, chatId, sentText);
              if (draft.text.isNotEmpty || send == null) {
                if (!_disposed) draftConflict.value = draft;
                return;
              }
              // When the editor still shows the original text, leave it for
              // an explicit Send retry. Otherwise check the old send without
              // submitting it again or acknowledging the newer editor text.
              if (_pendingDraft == send.draftText) return;
              if (!await _checkConsumedDraft(send, draft.revision)) {
                if (!_disposed) draftConflict.value = draft;
                return;
              }
            }
            if (draft.revision >= _draftRevision!) {
              _draftRevision = draft.revision;
              if (_pendingDraft == draft.text) {
                _pendingDraft = null;
                _forgetRetainedDraft();
              }
            }
            _verifyDraftText = null;
          } catch (_) {
            _retryDraftSave();
            return;
          }
          if (!ready()) return;
        }
        final text = _pendingDraft!;
        final edits = _draftEdits;
        try {
          final saved = await bridge.saveDraft(
            machineId,
            chatId,
            _draftRevision!,
            text,
          );
          if (saved.revision > _draftRevision!) _draftRevision = saved.revision;
          if (edits == _draftEdits) {
            _pendingDraft = null;
            _forgetRetainedDraft();
          }
          _draftDelay = 500;
        } catch (_) {
          _verifyDraftText = text;
          _retryDraftSave();
          return;
        }
      }
    } finally {
      _draftSave = null;
    }
  }

  Future<bool> _checkConsumedDraft(PendingSend send, int revision) async {
    try {
      final outcome = await bridge.sendMessage(
        machineId,
        chatId,
        send.text,
        send.revision,
        send.attachmentIds,
        send.speed,
        botId: botId,
        readOnly: true,
      );
      _acknowledgeSend(send);
      if (!_disposed) {
        if (status.value.runId == null) {
          unawaited(_reloadHistory());
        } else {
          _refreshAfterRun = true;
        }
      }
      return outcome.draftConsumed && outcome.draftRevision == revision;
    } on api.ChatSendFailure catch (error) {
      if (error == api.ChatSendFailure.notObserved) return false;
      rethrow;
    }
  }

  void _retryDraftSave() {
    if (_disposed || status.value.sending || _draftTimer?.isActive == true) {
      return;
    }
    _draftRetry?.cancel();
    _draftRetry = Timer(Duration(milliseconds: _draftDelay), _resumeDraftSaves);
    if (_draftDelay < 8000) _draftDelay *= 2;
  }

  Future<api.RunOutcome?> _readRunOutcome(String runId) async {
    final watch = StreamIterator(bridge.watchRun(machineId, chatId, runId, 0));
    _outcomeWatches.add(watch);
    try {
      while (await watch.moveNext()) {
        final update = watch.current;
        if (update.runId != runId) continue;
        switch (update.status) {
          case api.RunStatus_Ended(:final outcome):
            return outcome;
          case api.RunStatus_Lost():
            return null;
          default:
            break;
        }
      }
    } catch (_) {
      // An unavailable replay doesn't establish how the run ended.
    } finally {
      _outcomeWatches.remove(watch);
      await watch.cancel();
    }
    return null;
  }

  void _watchRun(
    String runId,
    int afterSequence, {
    bool refreshAfter = false,
  }) {
    _historyEpoch++;
    _watch?.cancel();
    _refreshAfterRun = refreshAfter;
    _historyTailRunning = true;
    status.value = status.value.copyWith(
      running: true,
      stopping: false,
      runId: runId,
    );
    late final StreamSubscription<api.RunUpdate> watch;
    void lost() {
      if (_disposed ||
          !identical(_watch, watch) ||
          status.value.runId != runId) {
        return;
      }
      _watch = null;
      unawaited(watch.cancel());
      // A lost stream is not a stopped run. Read fresh history and its replay
      // cursor, retrying the read if the machine is still unreachable.
      status.value = status.value.copyWith(reconnecting: true);
      unawaited(_reloadHistory());
    }

    watch = bridge.watchRun(machineId, chatId, runId, afterSequence).listen(
      (update) {
        if (_disposed || !identical(_watch, watch) || update.runId != runId) {
          return;
        }
        switch (update.status) {
          case api.RunStatus_Lost():
            lost();
            return;
          case api.RunStatus_Ended():
            _onRunUpdate(update);
            if (identical(_watch, watch)) {
              _watch = null;
              unawaited(watch.cancel());
            }
          default:
            _onRunUpdate(update);
        }
      },
      onError: (Object _) => lost(),
      onDone: lost,
    );
    _watch = watch;
    _followMachineRun();
  }

  void _onRunUpdate(api.RunUpdate update) {
    if (_disposed || update.runId != status.value.runId) return;
    for (final row in update.rows) {
      _store(row);
    }
    for (final append in update.appends) {
      final notifier = _rows[append.id];
      if (notifier != null) {
        notifier.value = _withAppended(notifier.value, append.text);
      }
    }
    final order = update.order;
    if (order != null) {
      // A row already in history keeps its place there; the live copy only updates it.
      final history = _history.toSet();
      final next = [
        for (final id in order)
          if (!history.contains(id)) id,
      ];
      // Keep acknowledged steers after their surviving predecessors.
      // Temporary rows still follow the bridge's order.
      final positions = {for (var i = 0; i < next.length; i++) next[i]: i};
      var after = 0;
      var inserts = 0;
      for (final id in _live) {
        if (id.startsWith('local-')) {
          next.insert(after++, id);
          inserts++;
        } else if (positions[id] case final index?) {
          after = max(after, index + 1 + inserts);
        }
      }
      _live = next;
    }
    if (order != null || update.rows.isNotEmpty) {
      _publish(prune: order != null);
    }
    switch (update.status) {
      case api.RunStatus_Running():
        if (status.value.reconnecting) {
          status.value = status.value.copyWith(reconnecting: false);
        }
      case api.RunStatus_Reconnecting():
        if (!status.value.reconnecting) {
          status.value = status.value.copyWith(reconnecting: true);
        }
      case api.RunStatus_Lost():
        break; // Handled by the subscription. It says nothing about the run.
      case api.RunStatus_Ended(:final outcome):
        _lastEndedRun = update.runId;
        for (final id in [..._history, ..._live]) {
          final row = _rows[id]?.value;
          if (row is api.ChatRow_Question &&
              row.status == api.PhoneQuestionStatus.pending &&
              row.runId == update.runId) {
            _store(row.copyWith(status: api.PhoneQuestionStatus.stopped));
          }
        }
        if (outcome == api.RunOutcome.failed) {
          final id = 'run:${update.runId}:end';
          _failedTurns[id] = update.runId;
          if (!_history.contains(id) && !_live.contains(id)) {
            _store(api.ChatRow.notice(
              id: id, text: '', kind: api.NoticeKind.error, names: const [],
            ));
            _live = [..._live, id];
          }
        }
        _settleLive();
        status.value = status.value.copyWith(
          running: false,
          stopping: false,
          reconnecting: false,
          clearRunId: true,
        );
        if (_currentUsageRow != null) unawaited(_refreshUsageLimit());
        if (outcome != api.RunOutcome.completed) _setQueue(paused: true);
        if (_refreshAfterRun || _followRun != null) {
          _refreshAfterRun = false;
          _followRun = null;
          unawaited(
            _reloadHistory(
              completed: outcome == api.RunOutcome.completed,
            ),
          );
        } else if (outcome == api.RunOutcome.completed) {
          final needsStoredAnswer = _hasUnstoredAnswer;
          if (needsStoredAnswer) {
            // Fork needs the stored message IDs, but the queue doesn't.
            unawaited(_refreshSettledHistory());
          } else {
            // The final answer may have been stored before this watch began.
            unawaited(_refreshFinishedHistory().catchError((Object _) {}));
          }
          _sendNext(settledThrough: needsStoredAnswer ? _history.last : null);
        }
        _refreshTranscriptAfterRun(update.runId);
    }
  }

  /// Moves the finished run's rows into history, so the next turn follows them.
  void _settleLive() {
    _historyTailRunning = false;
    _history = [
      ..._history,
      for (final id in _live)
        if (_rows[id]?.value is! api.ChatRow_Retry) id,
    ];
    _live = const [];
    _publish(prune: true);
  }

  api.ChatRow_UsageLimit? get _currentUsageRow {
    if (_history.isEmpty || _live.isNotEmpty) return null;
    final row = _rows[_history.last]?.value;
    return row is api.ChatRow_UsageLimit && row.limit.canResume ? row : null;
  }

  bool isCurrentUsageLimit(String id) => _currentUsageRow?.id == id &&
      !status.value.running && !status.value.sending;

  void _onMachineUpdate(api.MachineUpdate update) {
    if (_disposed) return;
    // Any later push means the link is back.
    final offline = update is api.MachineUpdate_Reconnecting;
    if (update is! api.MachineUpdate_Ended && status.value.offline != offline) {
      status.value = status.value.copyWith(offline: offline);
    }
    switch (update) {
      case api.MachineUpdate_RunChanged(
        chatId: final changedChat,
        :final runId,
        :final status,
      ) when changedChat == chatId:
        final going = const {'queued', 'running', 'cancelling'}.contains(status);
        final current = (runId, going);
        if (_machineRun == current) return;
        _machineRun = current;
        if (going) _noticeMachineRun(runId);
      case api.MachineUpdate_RunSettled(:final runId):
        if (_machineRun?.$1 == runId && _settledMachineRun != runId) {
          _settledMachineRun = runId;
          _noticeMachineRun(runId);
        }
        _refreshTranscriptAfterRun(runId);
      case api.MachineUpdate_Reconnecting():
        _machineInterrupted = true;
      case api.MachineUpdate_DataChanged(:final domain):
        if (_currentUsageRow != null &&
            (domain == api.PhoneChangeDomain.all ||
                domain == api.PhoneChangeDomain.sidebar)) {
          unawaited(_refreshUsageLimit());
        }
        if (domain == api.PhoneChangeDomain.all) {
          _transcriptChanged = true;
          unawaited(_refreshTranscript());
        }
        if (domain == api.PhoneChangeDomain.all && _machineInterrupted) {
          _machineInterrupted = false;
          if (_watch == null && !status.value.reconnecting) {
            unawaited(_reloadHistory());
          }
        }
      default:
        break;
    }
  }

  void _noticeMachineRun(String runId) {
    if (status.value.runId == runId || _lastEndedRun == runId) return;
    _followRun = runId;
    _followMachineRun();
  }

  void _followMachineRun() {
    if (_disposed || _followRun == null) return;
    if (_followRun == status.value.runId) {
      _followRun = null;
    } else if (_watch == null &&
        !status.value.reconnecting &&
        !status.value.sending &&
        queue.value.sending == null) {
      _followRun = null;
      unawaited(_reloadHistory());
    }
  }

  void _refreshTranscriptAfterRun(String runId) {
    if (runId == _transcriptClippedBy) {
      _transcriptClippedBy = null;
      _transcriptRetry?.cancel();
      _transcriptRetry = null;
    }
    unawaited(_refreshTranscript());
  }

  /// Refresh stored notices even if no run stream owns them.
  Future<void> _refreshTranscript() async {
    if (_disposed ||
        !_transcriptChanged ||
        _transcriptReading ||
        _transcriptRetry != null ||
        status.value.loading ||
        status.value.running) {
      return;
    }
    _transcriptChanged = false;
    _transcriptReading = true;
    final epoch = _historyEpoch;
    final watch = _watch;
    bool current() =>
        epoch == _historyEpoch &&
        !status.value.running &&
        identical(watch, _watch);
    try {
      final page = await _retryRead(
        _openHistory,
        isCurrent: current,
      );
      if (_disposed) return;
      if (page == null || !current()) {
        _transcriptChanged = true;
        return;
      }
      if (page.activeRun case final active?) {
        _transcriptChanged = true;
        _transcriptClippedBy = active.runId;
        // A settlement can pass while openChat is still returning its clipped page.
        _transcriptRetry = Timer(const Duration(seconds: 8), () {
          _transcriptRetry = null;
          _transcriptClippedBy = null;
          unawaited(_refreshTranscript());
        });
        return;
      }
      _mergeStoredNotices(page.rows);
    } finally {
      _transcriptReading = false;
      unawaited(_refreshTranscript());
    }
  }

  void _mergeStoredNotices(List<api.ChatRow> rows) {
    // Only add notices without a run to replay, such as a refused bot turn.
    // Replacing the page would lose stream-only rows (including Stopped), and
    // adding stored copies of run output would show the same output twice.
    final existing = _history.toSet();
    final before = <String?, List<String>>{};
    String? anchor;
    for (final row in rows.reversed) {
      final id = rowId(row);
      if (existing.contains(id)) {
        anchor = id;
      } else if (row is api.ChatRow_Notice &&
          row.kind == api.NoticeKind.error &&
          row.failedRun == null) {
        (before[anchor] ??= []).add(_store(row));
      }
    }
    if (before.isEmpty) return;
    _history = [
      for (final id in _history) ...[
        ...?before[id]?.reversed,
        id,
      ],
      ...?before[null]?.reversed,
    ];
    _publish();
  }

  Future<void> _refreshUsageLimit() async {
    final before = _currentUsageRow;
    if (before == null || !isCurrentUsageLimit(before.id)) return;
    if (_limitReading || _limitWriting) {
      _refreshLimitAgain = true;
      return;
    }
    _limitReading = true;
    try {
      final limit = await bridge.readChatUsageLimit(
        machineId, chatId, before.limit.runId,
      );
      if (!_disposed && !_limitWriting && isCurrentUsageLimit(before.id) &&
          identical(_rows[before.id]?.value, before)) {
        _applyUsageLimit(before.id, limit);
      }
    } catch (_) {
      // Background refresh must not replace the current notice with an error.
    } finally {
      _limitReading = false;
      _refreshUsageIfNeeded();
    }
  }

  void _refreshUsageIfNeeded() {
    if (_disposed || !_refreshLimitAgain || _limitWriting || _limitReading) {
      return;
    }
    _refreshLimitAgain = false;
    unawaited(_refreshUsageLimit());
  }

  void _applyUsageLimit(String id, api.PhoneUsageLimit limit) {
    _store(api.ChatRow.usageLimit(id: id, limit: limit));
    final successor = limit.successorRunId;
    if (successor != null && !limit.canResume) _watchRun(successor, 0);
    _publish();
  }

  /// All resume actions refer to the stopped run, never a new composer send.
  Future<bool> changeUsageLimit(String id, {bool? on, String? account}) async {
    final row = _currentUsageRow;
    if (row == null || _limitWriting || !isCurrentUsageLimit(id)) return false;
    _limitWriting = true;
    try {
      final limit = account == null
          ? await bridge.setChatResumeAtReset(machineId, chatId, row.limit.runId, on!)
          : await bridge.resumeChatOnAccount(machineId, chatId, row.limit.runId, account);
      if (!_disposed && _currentUsageRow?.id == id) _applyUsageLimit(id, limit);
      return true;
    } catch (_) {
      _refreshLimitAgain = true;
      return false;
    } finally {
      _limitWriting = false;
      _refreshUsageIfNeeded();
    }
  }

  /// Stores a row and returns its id.
  String _store(api.ChatRow row) {
    final id = rowId(row);
    if (row is api.ChatRow_Retry) {
      _retryDeadlines.putIfAbsent(
        id,
        () => DateTime.now().add(Duration(milliseconds: row.delayMs)),
      );
    }
    // A stored row without a time (an older machine) gets none rather than a
    // guess; a streaming one is stamped when it arrives.
    if (!_isStoredRow(id)) {
      _times.putIfAbsent(id, () => DateTime.now().millisecondsSinceEpoch ~/ 1000);
    }
    final notifier = _rows[id];
    if (notifier == null) {
      _rows[id] = ValueNotifier(row);
    } else {
      notifier.value = row;
    }
    return id;
  }

  /// Recomputes the visible order. A closed group hides its members.
  void _publish({bool prune = false}) {
    final folds = finishedActivities(
      _history,
      (id) => _rows[id]?.value,
      tailRunning: _historyTailRunning,
    );
    _activities = {for (final fold in folds) fold.id: fold};
    final starts = {for (final fold in folds) fold.members.first: fold};
    final work = {
      for (final fold in folds)
        for (final id in fold.members) id: fold,
    };
    final visible = <String>[];
    api.ChatRow_Question? question;
    var hideMembers = false;
    for (final id in [..._history, ..._live]) {
      final row = _rows[id]?.value;
      if (question == null &&
          row is api.ChatRow_Question &&
          row.status == api.PhoneQuestionStatus.pending &&
          !_closedQuestions.contains(id)) {
        question = row;
      }
      final fold = work[id];
      if (fold != null) {
        if (starts.containsKey(id)) visible.add(fold.id);
        if (row is api.ChatRow_ToolGroup) continue;
        if (!activityIsOpen(fold.id) && !pinnedActivityStep(row)) continue;
        hideMembers = false;
      }
      if (row is api.ChatRow_ToolGroup) {
        final compressed = toolView == api.PhoneToolCallView.compressed;
        if (compressed) visible.add(id);
        hideMembers = compressed && !isGroupOpen(id);
      } else if (row is api.ChatRow_Tool) {
        final scriptView =
            preferences.value?.codemodeCalls ==
            api.PhoneCodemodeCallView.script;
        if (scriptView && row.scriptCall) continue;
        if (!scriptView &&
            row.script?.recorded == true &&
            row.state == api.ToolState.succeeded) {
          continue;
        }
        if (!row.inGroup || !hideMembers) visible.add(id);
      } else {
        // Thinking belongs to the same stretch of calls as the preceding group.
        if (row is! api.ChatRow_Thinking) hideMembers = false;
        visible.add(id);
      }
    }
    pendingQuestion.value = question;
    visibleIds.value = visible;
    if (prune) _pruneRows();
  }

  void _pruneRows() {
    final retained = {..._history, ..._live};
    final removed = <ValueNotifier<api.ChatRow>>[];
    _rows.removeWhere((id, notifier) {
      if (retained.contains(id)) return false;
      removed.add(notifier);
      return true;
    });
    _closedQuestions.retainAll(retained);
    _times.removeWhere((id, _) => !retained.contains(id));
    _writers.removeWhere((id, _) => !retained.contains(id));
    _failedTurns.removeWhere((id, _) => !retained.contains(id));
    _retryRequests.removeWhere((id, _) => !retained.contains(id));
    _retriedTurns.retainAll(retained);
    _overrides = _overrides
        .where((id) => retained.contains(id) || _activities.containsKey(id))
        .toSet();
    if (removed.isNotEmpty) {
      SchedulerBinding.instance.addPostFrameCallback((_) {
        for (final notifier in removed) {
          notifier.dispose();
        }
      });
      SchedulerBinding.instance.ensureVisualUpdate();
    }
  }

  void dispose() {
    if (_disposed) return;
    final previous = pendingSends.closingDraftSave(machineId, chatId);
    final sending = pendingSends.draftSend(machineId, chatId);
    final saving = _draftSave;
    _draftTimer?.cancel();
    _draftRetry?.cancel();
    _transcriptRetry?.cancel();
    for (final entry in _readRetries.entries) {
      entry.key.cancel();
      entry.value.complete();
    }
    _readRetries.clear();
    _disposed = true;
    // A reopened controller may leave again before it has read a revision.
    // Put its closing save behind the preceding handoff as one operation.
    if (_pendingDraft case final text?) {
      pendingSends.trackClosingDraftSave(
        machineId,
        chatId,
        text,
        _saveOnClose(previous, sending, saving),
      );
    }
    _watch?.cancel();
    for (final watch in _outcomeWatches) {
      unawaited(watch.cancel());
    }
    _machineWatch?.cancel();
    unawaited(_workerWatch?.cancel());
    _jobPoll?.cancel();
    jobStates.dispose();
    workerRows.dispose();
    for (final notifier in _rows.values) {
      notifier.dispose();
    }
    status.dispose();
    draftConflict.dispose();
    visibleIds.dispose();
    pendingQuestion.dispose();
    startedBy.dispose();
    preferences.removeListener(_preferencesChanged);
    if (_ownsPreferences) {
      final load = _preferencesLoad;
      if (load == null) {
        preferences.dispose();
      } else {
        unawaited(load.whenComplete(preferences.dispose));
      }
    }
  }
}

api.ChatRow _withAppended(api.ChatRow row, String extra) => switch (row) {
  api.ChatRow_Assistant(
    :final id,
    :final text,
    :final streaming,
    :final finalAnswer,
  ) =>
    api.ChatRow.assistant(
      id: id,
      text: text + extra,
      streaming: streaming,
      finalAnswer: finalAnswer,
    ),
  api.ChatRow_Thinking(:final id, :final text, :final streaming) =>
    api.ChatRow.thinking(id: id, text: text + extra, streaming: streaming),
  _ => row,
};
