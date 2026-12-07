import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/bridge.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/theme.dart';
import 'package:kanto/src/workspace/workspace_panel.dart';

import 'fake_bridge.dart';

class ToolsBridge extends FakeBridge {
  ToolsBridge()
    : super(
        groups: const [
          api.ProjectGroup(
            projectId: 1,
            title: 'Research',
            chats: [
              api.ChatSummary(
                id: 1,
                title: 'Research chat',
                botIds: [],
                unread: 0,
              ),
            ],
          ),
        ],
      );

  int projectReads = 0;
  bool missFirstProjectRead = false;

  @override
  Future<bool> workspaceReady(String machineId, int chatId) async {
    if (++projectReads == 1 && missFirstProjectRead) {
      throw StateError('RAW PROJECT READ');
    }
    return super.workspaceReady(machineId, chatId);
  }

  final browser = StreamController<api.PhoneBrowserUpdate>.broadcast();
  final inputs = <String>[];
  final pastes = <String>[];
  final fileSaves = <(String, int, api.PhoneFile)>[];
  bool conflict = false;
  String fileRevision = 'revision';
  int terminalReads = 0;
  bool failTerminalRead = false;
  bool failInput = false;
  int directoryReads = 0;
  bool failDirectory = false;
  bool failOpen = false;
  bool failCheckout = false;
  bool checkoutUnconfirmed = false;
  bool agentPicks = false;
  String checkoutPath = '/project';
  final stashes = <bool>[];
  final openedFiles = <String>[];
  bool failBrowserInput = false;
  final browserInputs = <(api.PhoneBrowserAction, String)>[];
  final starts = <String>[];

  // Opt-in navigation for screenshot fixtures; the browser itself owns Recent.
  bool recordBrowserHistory = false;
  final browserHistory = <String>['about:blank'];
  int browserPosition = 0;

  api.PhoneBrowserView browserView = api.PhoneBrowserView(
    session: BigInt.from(41),
    revision: BigInt.one,
    viewportWidth: 1280,
    viewportHeight: 800,
    url: 'about:blank',
    title: '',
    lease: Uint8List(16),
    tabs: const [
      api.PhoneBrowserTab(id: 1, url: 'about:blank', title: '', active: true),
    ],
  );
  @override
  Future<api.PhoneBrowserView> phoneBrowserControl(
    String machineId,
    bool take,
    List<int> lease, {
    String profile = 'sandbox',
  }) async => browserView;
  @override
  Future<api.PhoneBrowserView> phoneBrowserInput(
    String machineId,
    List<int> lease,
    api.PhoneBrowserAction action, {
    String profile = 'sandbox',
    String text = '',
    double x = 0,
    double y = 0,
  }) async {
    browserInputs.add((action, text));
    if (failBrowserInput) throw StateError('Private browser detail');
    if (recordBrowserHistory &&
        (action == api.PhoneBrowserAction.navigate ||
            action == api.PhoneBrowserAction.back ||
            action == api.PhoneBrowserAction.forward)) {
      if (action == api.PhoneBrowserAction.navigate) {
        browserHistory.removeRange(browserPosition + 1, browserHistory.length);
        browserHistory.add(text);
        browserPosition++;
      } else if (action == api.PhoneBrowserAction.back && browserPosition > 0) {
        browserPosition--;
      } else if (action == api.PhoneBrowserAction.forward &&
          browserPosition + 1 < browserHistory.length) {
        browserPosition++;
      }
      final url = browserHistory[browserPosition];
      final title = url == 'about:blank' ? '' : 'Web browser';
      browserView = api.PhoneBrowserView(
        session: browserView.session,
        revision: browserView.revision + BigInt.one,
        viewportWidth: browserView.viewportWidth,
        viewportHeight: browserView.viewportHeight,
        url: url,
        title: title,
        lease: browserView.lease,
        agentGrant: 'none',
        tabs: [
          api.PhoneBrowserTab(
            id: 1,
            url: url,
            title: title,
            active: true,
            canGoBack: browserPosition > 0,
            canGoForward: browserPosition + 1 < browserHistory.length,
          ),
        ],
      );
      browser.add(api.PhoneBrowserUpdate.view(view: browserView));
      return browserView;
    }
    final id = int.tryParse(text);
    final tabs = [
      for (final tab in browserView.tabs)
        if (action != api.PhoneBrowserAction.closeTab || tab.id != id)
          api.PhoneBrowserTab(
            id: tab.id,
            url: tab.url,
            title: tab.title,
            active: action == api.PhoneBrowserAction.selectTab
                ? tab.id == id
                : false,
          ),
      if (action == api.PhoneBrowserAction.newTab)
        api.PhoneBrowserTab(
          id: browserView.tabs.length + 1,
          url: 'about:blank',
          title: '',
          active: true,
        ),
    ];
    browserView = api.PhoneBrowserView(
      session: browserView.session,
      revision: browserView.revision + BigInt.one,
      viewportWidth: browserView.viewportWidth,
      viewportHeight: browserView.viewportHeight,
      url: 'about:blank',
      title: '',
      lease: Uint8List(16),
      tabs: tabs,
    );
    browser.add(api.PhoneBrowserUpdate.view(view: browserView));
    return browserView;
  }

  final sizes = <(int, int)>[];
  final checkouts = <String>[];
  String source = 'original';
  String fileName = 'main.dart';
  @override
  Future<api.ChatHistory> openChat(String machineId, int chatId) async =>
      const api.ChatHistory(writers: [], times: [],
        rows: [
          api.ChatRow.question(
            id: 'question-row',
            questionId: 'question-1',
            runId: 'run-1',
            answers: [],
            prompts: [
              api.QuestionPrompt(
                text: 'Which split should I use?',
                kind: api.PromptKind.text,
                options: [],
                optionDescriptions: [],
                answerLimit: 500,
                multiSelect: false,
                allowOther: false,
              ),
            ],
            status: api.PhoneQuestionStatus.stopped,
          ),
        ],
        nextBefore: null,
        activeRun: null,
      );
  api.PhoneTerminalView terminal = terminalView(
    rows: [terminalCells('real output')],
    cursorVisible: true,
  );

  @override
  Stream<api.PhoneBrowserUpdate> phoneWatchBrowser(
    String machineId, {
    String profile = 'sandbox',
    PhoneLive? live,
  }) => browser.stream;
  @override
  Future<api.PhoneDirectory> phoneFiles(
    String machineId,
    int chatId,
    String path, {
    String? cursor,
  }) async {
    directoryReads++;
    if (failDirectory) throw StateError('Private directory detail');
    return api.PhoneDirectory(
      entries: [api.PhoneFileEntry(name: fileName, directory: false)],
      truncated: false,
    );
  }

  @override
  Future<api.PhoneFile> phoneOpenFile(
    String machineId,
    int chatId,
    String path,
  ) async {
    openedFiles.add(path);
    if (failOpen) throw StateError('Private file detail');
    return api.PhoneFile(
      directoryId: 'project',
      path: path,
      revision: fileRevision,
      content: source,
    );
  }

  @override
  Future<api.PhoneFile?> phoneSaveFile(
    String machineId,
    int chatId,
    api.PhoneFile file,
  ) async {
    if (conflict || file.revision != fileRevision) return null;
    fileSaves.add((machineId, chatId, file));
    fileRevision = '$fileRevision-next';
    return api.PhoneFile(
      directoryId: file.directoryId,
      path: file.path,
      revision: fileRevision,
      content: file.content,
    );
  }

  @override
  Future<api.PhoneTerminalScope> phoneTerminalScope(
    String machineId,
    int chatId,
  ) async => terminal.scope;

  @override
  Future<api.PhoneTerminalView> phoneStartTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String operationId,
    int cols,
    int rows, {
    required bool fullHostAccess,
  }) async {
    expect(fullHostAccess, isTrue);
    starts.add(operationId);
    return terminal;
  }

  @override
  Future<api.PhoneTerminalView> phoneReadTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId, {
    BigInt? afterRevision,
  }) async {
    terminalReads++;
    if (failTerminalRead) throw StateError('Private terminal read detail');
    return terminal;
  }

  @override
  Future<api.PhoneTerminalView> phoneTerminalInput(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId,
    BigInt sequence,
    String text, {
    bool close = false,
    bool paste = false,
  }) async {
    inputs.add(close ? 'close' : text);
    if (paste) pastes.add(text);
    if (!close && failInput) throw StateError('Private input detail');
    if (close) {
      terminal = terminalView(
        rows: terminal.rows,
        running: false,
        cleanupConfirmed: true,
      );
    }
    return terminal;
  }

  @override
  Future<api.PhoneTerminalView> phoneResizeTerminal(
    String machineId,
    api.PhoneTerminalScope scope,
    String sessionId,
    BigInt sequence,
    int cols,
    int rows,
  ) async {
    expect(scope, terminal.scope);
    sizes.add((cols, rows));
    return terminal;
  }

  @override
  Future<api.PhoneCheckout> phoneCheckout(String machineId, int chatId) async =>
      api.PhoneCheckout(
        directoryId: 'dir',
        branch: 'main',
        path: checkoutPath,
        branches: const [
          api.PhoneBranch(
            name: 'main',
            objectId: 'main-tip',
            runtimeId: 'runtime',
            directoryId: 'directory',
          ),
          api.PhoneBranch(
            name: 'feature',
            objectId: 'feature-tip',
            runtimeId: 'runtime',
            directoryId: 'directory',
          ),
        ],
        worktrees: const [
          api.PhoneWorktree(
            path: '/project',
            branch: 'main',
            main: true,
            changedFiles: 0,
          ),
          api.PhoneWorktree(
            path: '/project/.kanto/worktrees/topic',
            branch: 'topic',
            main: false,
            changedFiles: 3,
          ),
        ],
        agentPicks: agentPicks,
      );
  @override
  Future<api.PhoneCheckoutIssue?> phoneSelectCheckout(
    String machineId,
    int chatId, {
    required String directoryId,
    api.PhoneBranch? branch,
    String? worktree,
    required bool stash,
  }) async {
    checkouts.add(branch?.name ?? worktree ?? 'Agent picks');
    stashes.add(stash);
    if (failCheckout) throw StateError('Private checkout detail');
    return checkoutUnconfirmed
        ? const api.PhoneCheckoutIssue(message: '', uncertain: true, confirmed: false)
        : null;
  }

  List<api.PhoneWorker> phoneWorkers = const [
    api.PhoneWorker(
      runId: 'child-run',
      chatId: 8,
      name: 'Sisyphus',
      assignment: 'Verify tests',
      status: api.PhoneWorkerStatus.done,
      active: false,
    ),
  ];
  int? rootWorkerChatId;
  bool failWorkerRead = false;
  bool failStop = false;
  int workerReads = 0;

  @override
  Future<api.PhoneWorkers?> phoneSubagents(
    String machineId,
    int chatId,
  ) async {
    workerReads++;
    if (failWorkerRead) return null;
    return api.PhoneWorkers(
      rootChatId: rootWorkerChatId ?? chatId,
      workers: phoneWorkers,
      more: false,
    );
  }

  @override
  Future<void> stopRun(String machineId, String runId) async {
    await super.stopRun(machineId, runId);
    if (failStop) throw StateError('Private stop detail');
  }
}

/// Visit a page through the address field, then go back to the new tab.
Future<void> seedBrowserRecent(WidgetTester tester, ToolsBridge bridge) async {
  bridge.recordBrowserHistory = true;
  bridge.browser.add(api.PhoneBrowserUpdate.view(view: bridge.browserView));
  await tester.pumpAndSettle();
  await tester.enterText(
    find.byType(TextField).first, 'https://en.wikipedia.org/wiki/Web_browser',
  );
  await tester.testTextInput.receiveAction(TextInputAction.go);
  await tester.pumpAndSettle();
  expect(bridge.browserView.title, 'Web browser');
  await tester.tap(find.byTooltip('Back'));
  await tester.pumpAndSettle();
  expect(bridge.browserView.url, 'about:blank');
  expect(bridge.browserHistory, hasLength(2));
}

api.PhoneTerminalView terminalView({
  required List<List<api.PhoneTerminalCell>> rows,
  bool running = true,
  bool cleanupConfirmed = false,
  bool cursorVisible = false,
  int cursorCol = 0,
  int revision = 1,
  String? detail,
}) => api.PhoneTerminalView(
  sessionId: 'terminal',
  nextSequence: BigInt.one,
  rows: rows,
  cursorVisible: cursorVisible,
  cursorRow: 0,
  cursorCol: cursorCol,
  running: running,
  detail: detail,
  scope: const api.PhoneTerminalScope(
    runtimeId: 'runtime',
    directoryId: 'project',
    chatId: 1,
  ),
  revision: BigInt.from(revision),
  cleanupConfirmed: cleanupConfirmed,
  failed: false,
  applicationCursor: false,
  applicationKeypad: false,
);

List<api.PhoneTerminalCell> terminalCells(String text, {int? foreground}) => [
  for (final char in text.runes)
    api.PhoneTerminalCell(
      text: String.fromCharCode(char),
      wide: false,
      continuation: false,
      foreground: foreground,
      bold: false,
      dim: false,
      italic: false,
      underline: false,
      inverse: false,
    ),
];

Future<void> surface(WidgetTester tester, Widget child) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(theme: kantoTheme(Brightness.dark), home: child),
  );
  await tester.pumpAndSettle();
}

Future<void> workspace(
  WidgetTester tester,
  ToolsBridge bridge, {
  int chatId = 1,
}) => surface(
  tester,
  WorkspacePanel(
    bridge: bridge,
    machineId: 'a',
    chatId: chatId,
    pendingSends: PendingSends(),
  ),
);
