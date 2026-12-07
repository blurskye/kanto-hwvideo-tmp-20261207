import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:url_launcher/url_launcher.dart';

import '../bridge.dart';
import '../chat/pending_sends.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../icons.dart';
import '../loading_spinner.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../phone_focus.dart';
import '../rust/api.dart' as api;
import 'browser.dart';
import 'command_output.dart';
import 'desktop.dart';
import 'editor.dart';
import 'subagents.dart';
import 'terminal.dart';
import 'tool_style.dart';

Future<void> showWorkspace(
  BuildContext context, {
  required KantoBridge bridge,
  required String machineId,
  required int chatId,
  required PendingSends pendingSends,
  PhoneTool? tool,
  CommandJob? job,
}) => Navigator.of(context).push<void>(
  phonePanelRoute(
    context,
    builder: (_) => WorkspacePanel(
      bridge: bridge,
      machineId: machineId,
      chatId: chatId,
      pendingSends: pendingSends,
      tool: tool,
      job: job,
    ),
  ),
);

/// The phone tools frame, after the design mock's PhoneTools and the web's
/// `features/workspace/phone.rs`: where you are on top (a website's address
/// pill, the Editor's files, or a plain title), one bottom bar, and bottom
/// sheets for the open tools and the rare actions.
///
/// Each opened tool stays mounted when switching tools, retaining editor
/// buffers and terminal input. Leaving Tools never stops an agent run.
class WorkspacePanel extends StatefulWidget {
  const WorkspacePanel({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.chatId,
    required this.pendingSends,
    this.tool,
    this.job,
  });

  final KantoBridge bridge;
  final PendingSends pendingSends;

  /// The tool open when the panel opens, as a takeover's Open asks.
  final PhoneTool? tool;

  /// A background command whose output opens in its own tab, as its chat
  /// row's open asks.
  final CommandJob? job;
  final String machineId;
  final int chatId;

  @override
  State<WorkspacePanel> createState() => _WorkspacePanelState();
}

/// What a panel tab shows.
enum PhoneTool {
  browser('Browser', ToolGlyph.globe),
  terminal('Terminal', ToolGlyph.terminal),
  editor('Editor', ToolGlyph.code),
  desktop('Desktop', ToolGlyph.desktop),
  subagents('Subagents', ToolGlyph.users),

  /// A background command's output, opened from its chat row only.
  output('Output', ToolGlyph.terminal);

  const PhoneTool(this.label, this.glyph);
  final String label;
  final ToolGlyph glyph;

  /// What the New tab page and the Tools sheet open, in design order.
  static const newTab = [browser, terminal, editor, desktop, subagents];

  /// A list opened by name, not a tool you start: the sheet offers it only
  /// while it is closed, without "New" and +.
  bool get single => this == desktop || this == subagents;
}

/// Why Terminal and Editor are greyed out.
const _needsProject = 'Pick a project first';

/// Why Subagents is greyed out: it is never an empty tab.
const _noSubagents = 'No subagents in this chat';

enum _ProjectAvailability { checking, unavailable, absent, available }

class _ToolTab {
  _ToolTab(this.tool, this.number, {this.job});
  final PhoneTool tool;
  final int number;

  /// The command an Output tab shows.
  final CommandJob? job;
  final terminal = GlobalKey<PhoneTerminalState>();
  var editor = GlobalKey<PhoneEditorState>();
  bool dirty = false;

  /// The Editor's file on screen.
  String? file;
  String get label =>
      job?.command ?? (number == 1 ? tool.label : '${tool.label} $number');
}

/// One open tool as the Tools sheet lists it: a tab, or one page of the
/// browser.
class _Row {
  const _Row(this.tab, this.name, {this.page, this.current});
  final _ToolTab tab;
  final String name;
  final api.PhoneBrowserTab? page;
  final bool? current;
}

class _WorkspacePanelState extends State<WorkspacePanel> {
  final List<_ToolTab> _open = [];
  final _browser = GlobalKey<PhoneBrowserState>();

  /// Bumped on every change, so open sheets redraw with the panel.
  final _revision = ValueNotifier(0);
  _ProjectAvailability _project = _ProjectAvailability.checking;

  /// Whether the chat has subagents; null until read, or when the read
  /// failed (then Subagents stays open to try).
  bool? _hasSubagents;
  StreamSubscription<api.MachineUpdate>? _workers;
  bool _checkingOut = false;
  bool _removing = false;
  Timer? _projectRetry;
  int _projectRead = 0;
  _ToolTab? _active;
  bool _allowExit = false;
  bool _checkoutUnconfirmed = false;

  @override
  void initState() {
    super.initState();
    if (widget.job case final job?) {
      _open.add(_active = _ToolTab(PhoneTool.output, 1, job: job));
    } else if (widget.tool case final tool? when _available(tool)) {
      _open.add(_active = _ToolTab(tool, 1));
    }
    _loadProject();
    _followSubagents();
  }

  @override
  void didUpdateWidget(WorkspacePanel oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId ||
        oldWidget.chatId != widget.chatId) {
      _projectRetry?.cancel();
      _project = _ProjectAvailability.checking;
      _loadProject();
      unawaited(_workers?.cancel());
      _hasSubagents = null;
      _followSubagents();
    }
  }

  /// Reads whether the chat has subagents, and reads again on a workers
  /// change while it has none, so the row turns on when the first starts.
  void _followSubagents() {
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    final chatId = widget.chatId;
    bool current() =>
        mounted &&
        widget.bridge == bridge &&
        widget.machineId == machineId &&
        widget.chatId == chatId;
    Future<void> read() async {
      try {
        final result = await bridge.phoneSubagents(machineId, chatId);
        if (!current()) return;
        _update(
          () => _hasSubagents = result == null
              ? null
              : result.workers.isNotEmpty || result.more,
        );
      } catch (_) {
        if (current()) _update(() => _hasSubagents = null);
      }
    }

    _workers = bridge.watchMachine(machineId).listen((update) {
      if (_hasSubagents != false) return;
      if (update case api.MachineUpdate_WorkersChanged()) unawaited(read());
    }, onError: (Object _) {});
    unawaited(read());
  }

  @override
  void dispose() {
    unawaited(_workers?.cancel());
    _projectRetry?.cancel();
    _revision.dispose();
    super.dispose();
  }

  void _update(VoidCallback change) {
    setState(change);
    _revision.value++;
  }

  Future<void> _loadProject([int delaySeconds = 1]) async {
    _projectRetry?.cancel();
    final read = ++_projectRead;
    try {
      final available = await widget.bridge.workspaceReady(
        widget.machineId,
        widget.chatId,
      );
      if (!mounted || read != _projectRead) return;
      _update(() {
        _project = available
            ? _ProjectAvailability.available
            : _ProjectAvailability.absent;
      });
    } catch (_) {
      if (!mounted || read != _projectRead) return;
      _update(() => _project = _ProjectAvailability.unavailable);
      _projectRetry = Timer(
        Duration(seconds: delaySeconds),
        () => _loadProject(delaySeconds < 16 ? delaySeconds * 2 : 16),
      );
    }
  }

  void _retryProject() {
    if (_project != _ProjectAvailability.unavailable) return;
    _update(() => _project = _ProjectAvailability.checking);
    unawaited(_loadProject());
  }

  Widget _projectStatus() => switch (_project) {
    _ProjectAvailability.checking => const LoadingSpinner('Checking project'),
    _ProjectAvailability.unavailable => Row(
      children: [
        const Expanded(child: Text("Couldn't check the project.")),
        TextButton(onPressed: _retryProject, child: const Text('Retry')),
      ],
    ),
    _ => const SizedBox.shrink(),
  };

  bool get _missingProject => _project == _ProjectAvailability.absent;

  bool get _tabsLocked => _checkingOut || _removing;

  bool _available(PhoneTool tool) => switch (tool) {
    PhoneTool.browser || PhoneTool.desktop => true,
    PhoneTool.subagents => _hasSubagents != false,
    _ => _project == _ProjectAvailability.available,
  };

  /// Why a greyed-out tool can't open, in its row; null while the project
  /// is still being checked (its status line says so).
  String? _reason(PhoneTool tool) => switch (tool) {
    PhoneTool.subagents => _noSubagents,
    PhoneTool.terminal || PhoneTool.editor when _missingProject =>
      _needsProject,
    _ => null,
  };

  Future<bool> _applyCheckout({
    required String directoryId,
    api.PhoneBranch? branch,
    String? worktree,
    required bool stash,
  }) async {
    if (_checkingOut ||
        _checkoutUnconfirmed ||
        _editorDirty ||
        _open.any(
          (tab) => tab.editor.currentState?.hasPendingFileAction == true,
        )) {
      throw StateError('An editor is busy or has unsaved changes.');
    }
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    final chatId = widget.chatId;
    bool current() =>
        mounted &&
        widget.bridge == bridge &&
        widget.machineId == machineId &&
        widget.chatId == chatId;
    _update(() => _checkingOut = true);
    try {
      final terminals = _open
          .where((tab) => tab.tool == PhoneTool.terminal)
          .toList();
      for (final tab in terminals) {
        await tab.terminal.currentState?.closeSession();
        if (!current()) return false;
        _forgetTab(tab);
      }
      final notice = await bridge.phoneSelectCheckout(
        machineId,
        chatId,
        directoryId: directoryId,
        branch: branch,
        worktree: worktree,
        stash: stash,
      );
      if (!current()) return false;
      if (!mounted) return false;
      if (notice != null) {
        final message = notice.message.trim().split('\n').first;
        if (message.isNotEmpty) showPhoneBanner(context, message);
        if (!notice.uncertain && !notice.confirmed) return false;
      }
      _update(() {
        for (final tab in _open.where((tab) => tab.tool == PhoneTool.editor)) {
          // Drop the old buffers and listing without closing the pane.
          tab.editor = GlobalKey<PhoneEditorState>();
          tab.file = null;
        }
      });
      if (notice?.uncertain == true) {
        // The operation may still be in flight; block writes and discard stale buffers.
        _update(() => _checkoutUnconfirmed = true);
        return false;
      }
      return true;
    } finally {
      if (mounted) _update(() => _checkingOut = false);
    }
  }

  bool get _editorDirty => _open.any((tab) => tab.dirty);

  Future<void> _leave() async {
    if (_tabsLocked) return;
    final pending = _open
        .where((tab) => tab.terminal.currentState?.hasPendingStart == true)
        .firstOrNull;
    if (pending != null) {
      _update(() => _active = pending);
      showPhoneBanner(context, "Terminal opening isn't confirmed yet.");
      return;
    }
    if (_editorDirty) {
      final discard = await showPhoneDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('Discard changes?'),
          content: const Text('The editor has unsaved changes.'),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: const Text('Cancel'),
            ),
            TextButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('Discard'),
            ),
          ],
        ),
      );
      if (discard != true || !mounted) return;
    }
    if (!mounted) return;
    setState(() => _allowExit = true);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) Navigator.pop(context);
    });
  }

  void _select(PhoneTool tool, {bool create = false}) {
    if (_tabsLocked || !_available(tool)) return;
    final existing = _open.where((tab) => tab.tool == tool).lastOrNull;
    if (existing != null &&
        (!create ||
            tool == PhoneTool.browser ||
            tool == PhoneTool.desktop ||
            tool == PhoneTool.subagents)) {
      _update(() => _active = existing);
      if (create && tool == PhoneTool.browser) _browser.currentState?.newTab();
      return;
    }
    var number = 1;
    while (_open.any((tab) => tab.tool == tool && tab.number == number)) {
      number++;
    }
    final tab = _ToolTab(tool, number);
    _update(() {
      _open.add(tab);
      _active = tab;
    });
  }

  Future<void> _close(_ToolTab tab) async {
    if (_checkingOut &&
        (tab.tool == PhoneTool.editor || tab.tool == PhoneTool.terminal)) {
      return;
    }
    // Editors own their unsaved text; closing is explicit, never a switch side effect.
    if (tab.dirty) {
      final discard = await showPhoneDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('Close Editor?'),
          content: const Text('Unsaved changes will be lost.'),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: const Text('Cancel'),
            ),
            TextButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('Close'),
            ),
          ],
        ),
      );
      if (discard != true || !mounted) return;
    }
    try {
      await tab.terminal.currentState?.closeSession();
      if (mounted) _forgetTab(tab);
    } catch (_) {
      if (mounted) {
        showPhoneBanner(context, "Couldn't confirm Terminal closed.");
      }
    }
  }

  void _forgetTab(_ToolTab tab) {
    _update(() {
      _open.remove(tab);
      if (_active == tab) _active = _open.lastOrNull;
    });
  }

  /// Closes one row: a browser page, or the browser with its last page.
  Future<void> _remove(_Row row) async {
    if (_tabsLocked || !_open.contains(row.tab)) return;
    _update(() => _removing = true);
    try {
      final page = row.page;
      final pages = _browser.currentState?.tabs ?? const [];
      if (page != null && pages.length > 1) {
        await _browser.currentState?.closeTab(page.id);
      } else {
        await _close(row.tab);
      }
    } catch (_) {
      if (mounted) {
        showPhoneBanner(context, "Couldn't confirm the tab closed.");
      }
    } finally {
      if (mounted) _update(() => _removing = false);
    }
  }

  /// The open tools: each tab, and each page of the browser.
  List<_Row> _rows() => [
    for (final tab in _open)
      if (tab.tool == PhoneTool.browser &&
          (_browser.currentState?.tabs.isNotEmpty ?? false))
        for (final page in _browser.currentState!.tabs)
          _Row(
            tab,
            _pageName(page),
            page: page,
            current: _active == tab && page.active,
          )
      else if (tab.tool == PhoneTool.browser)
        _browserRow(tab)
      else
        _Row(tab, tab.label, current: _active == tab),
  ];

  /// The browser before it lists its pages: the one page on screen.
  _Row _browserRow(_ToolTab tab) {
    final url = _browser.currentState?.url ?? '';
    final title = _browser.currentState?.title ?? '';
    return _Row(
      tab,
      _pageName(
        api.PhoneBrowserTab(id: 0, url: url, title: title, active: true),
      ),
      current: _active == tab,
    );
  }

  static bool _blank(String url) => url.isEmpty || url == 'about:blank';

  static String _pageName(api.PhoneBrowserTab page) => _blank(page.url)
      ? 'New tab'
      : page.title.isNotEmpty
      ? page.title
      : shownUrl(page.url);

  Future<void> _tools() {
    if (_tabsLocked) return Future.value();
    return showGrabberSheet<void>(
      context,
      tools: true,
      builder: (sheet) => Theme(
        data: toolTheme(context),
        child: ValueListenableBuilder(
          valueListenable: _revision,
          builder: (context, _, _) {
            final rows = _rows();
            final open = {for (final tab in _open) tab.tool};
            return PhoneFocusRegion(
              child: GrabberSheetBody(
                tools: true,
                children: [
                  // On the rows' text column.
                  const Padding(
                    padding: EdgeInsets.only(left: 10.8),
                    child: PhoneSheetTitle('Tools'),
                  ),
                  for (final row in rows)
                    _ToolCard(
                      key: ValueKey(
                        '${identityHashCode(row.tab)}-${row.page?.id ?? 0}',
                      ),
                      row: row,
                      onSelect: () {
                        if (_tabsLocked || !_open.contains(row.tab)) return;
                        Navigator.pop(sheet);
                        _update(() => _active = row.tab);
                        final page = row.page;
                        if (page != null && !page.active) {
                          _browser.currentState?.selectTab(page.id);
                        }
                      },
                      onRemove: () => _remove(row),
                    ),
                  if (rows.isNotEmpty) const _Divider(),
                  Semantics(
                    container: true,
                    label: 'Open a new tool',
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        for (final tool in PhoneTool.newTab)
                          if (!tool.single || !open.contains(tool))
                            _NewTool(
                              tool: tool,
                              reason: _available(tool) ? null : _reason(tool),
                              onTap: _available(tool)
                                  ? () {
                                      if (_tabsLocked) return;
                                      Navigator.pop(sheet);
                                      _select(tool, create: true);
                                    }
                                  : null,
                            ),
                      ],
                    ),
                  ),
                  _projectStatus(),
                ],
              ),
            );
          },
        ),
      ),
    );
  }

  Future<void> _more() {
    if (_tabsLocked) return Future.value();
    final tab = _active;
    if (tab == null) return Future.value();
    final browser = tab.tool == PhoneTool.browser
        ? _browser.currentState
        : null;
    return showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      backgroundColor: KantoColors.of(context).panel,
      barrierColor: const Color(0x6B000000),
      elevation: 0,
      clipBehavior: Clip.hardEdge,
      constraints: BoxConstraints(
        maxHeight: MediaQuery.sizeOf(context).height * .88,
      ),
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(18)),
      ),
      // The mock moves only the surface on entry and removes it on close.
      sheetAnimationStyle: AnimationStyle.noAnimation,
      builder: (sheet) => TweenAnimationBuilder<double>(
        tween: Tween(begin: 24, end: 0),
        duration: phoneMotionDuration(context, 220),
        curve: const Cubic(.2, .8, .2, 1),
        builder: (_, offset, child) =>
            Transform.translate(offset: Offset(0, offset), child: child),
        child: Theme(
          data: toolTheme(context),
          child: ValueListenableBuilder(
            valueListenable: _revision,
            builder: (context, _, _) {
              final terminal = tab.terminal.currentState;
              final page = browser?.tabs
                  .where((page) => page.active)
                  .firstOrNull;
              final url = browser?.url;
              final uri = url == null ? null : Uri.tryParse(url);
              final webUrl =
                  uri != null &&
                      (uri.scheme == 'https' || uri.scheme == 'http') &&
                      uri.host.isNotEmpty
                  ? uri
                  : null;
              return GrabberSheetBody(
                tools: true,
                children: [
                  ...?browser?.moreActions(
                    (label, onTap) => _Action(
                      glyph: label == 'Take control'
                          ? ToolGlyph.globe
                          : ToolGlyph.reload,
                      label: label,
                      onTap: onTap,
                    ),
                  ),
                  if (terminal?.canPaste == true)
                    _Action(
                      glyph: ToolGlyph.copy,
                      label: 'Paste',
                      onTap: () {
                        Navigator.pop(sheet);
                        unawaited(terminal!.pasteClipboard());
                      },
                    ),
                  if (url != null && !_blank(url)) ...[
                    _Action(
                      glyph: ToolGlyph.copy,
                      label: 'Copy link',
                      onTap: () async {
                        Navigator.pop(sheet);
                        String message;
                        try {
                          await Clipboard.setData(ClipboardData(text: url));
                          message = 'Link copied';
                        } catch (_) {
                          message = "Couldn't copy the link.";
                        }
                        if (mounted) showPhoneBanner(this.context, message);
                      },
                    ),
                    _Action(
                      glyph: ToolGlyph.externalLink,
                      label: 'Open in system browser',
                      onTap: webUrl == null
                          ? null
                          : () async {
                              Navigator.pop(sheet);
                              try {
                                if (await launchUrl(
                                  webUrl,
                                  mode: LaunchMode.externalApplication,
                                )) {
                                  return;
                                }
                              } catch (_) {
                                // A missing handler also reports false.
                              }
                              if (mounted) {
                                showPhoneBanner(
                                  this.context,
                                  "Couldn't open the link.",
                                );
                              }
                            },
                    ),
                  ],
                  if (tab.tool == PhoneTool.terminal)
                    _Action(
                      glyph: ToolGlyph.paste,
                      label: 'Paste',
                      onTap: terminal?.canPaste != true
                          ? null
                          : () {
                              Navigator.pop(sheet);
                              unawaited(terminal!.pasteClipboard());
                            },
                    ),
                  _Action(
                    glyph: ToolGlyph.x,
                    label: browser == null ? 'Close ${tab.label}' : 'Close tab',
                    onTap: () {
                      Navigator.pop(sheet);
                      _remove(_Row(tab, '', page: page));
                    },
                  ),
                  if (browser?.hasPageKeyboard == true)
                    _Action(
                      glyph: ToolGlyph.code,
                      icon: const WebIcon.keyboard(),
                      label: 'Page keyboard',
                      onTap: () {
                        Navigator.pop(sheet);
                        browser!.togglePageKeyboard();
                      },
                    ),
                ],
              );
            },
          ),
        ),
      ),
    );
  }

  Widget _body(_ToolTab tab) {
    final bridge = widget.bridge;
    final editor = tab.editor;
    return switch (tab.tool) {
      PhoneTool.browser => PhoneBrowser(
        key: _browser,
        visible: _active == tab,
        bridge: bridge,
        machineId: widget.machineId,
        onChanged: () {
          if (mounted) _update(() {});
        },
      ),
      PhoneTool.terminal => PhoneTerminal(
        key: tab.terminal,
        visible: _active == tab,
        bridge: bridge,
        machineId: widget.machineId,
        chatId: widget.chatId,
      ),
      PhoneTool.editor => PhoneEditor(
        key: editor,
        bridge: bridge,
        machineId: widget.machineId,
        chatId: widget.chatId,
        checkoutBlocked: () =>
            _checkingOut || _checkoutUnconfirmed || tab.editor != editor,
        applyCheckout: _applyCheckout,
        onDirtyChanged: (dirty) {
          if (tab.editor == editor) _update(() => tab.dirty = dirty);
        },
        onFileChanged: (file) {
          if (tab.editor == editor) _update(() => tab.file = file);
        },
      ),
      PhoneTool.desktop => PhoneDesktop(
        visible: _active == tab,
        bridge: bridge,
        machineId: widget.machineId,
        chatId: widget.chatId,
      ),
      PhoneTool.subagents => PhoneSubagents(
        bridge: bridge,
        machineId: widget.machineId,
        chatId: widget.chatId,
        pendingSends: widget.pendingSends,
      ),
      PhoneTool.output => PhoneCommandOutput(
        bridge: bridge,
        machineId: widget.machineId,
        chatId: widget.chatId,
        job: tab.job!,
      ),
    };
  }

  /// The top of a tool that does not draw its own.
  Widget? _top() {
    final tab = _active;
    return switch (tab?.tool) {
      null => ToolTitle('Open a tool', onBack: _leave),
      PhoneTool.terminal ||
      PhoneTool.desktop ||
      PhoneTool.subagents ||
      PhoneTool.output => ToolTitle(tab!.label, onBack: _leave),
      PhoneTool.browser || PhoneTool.editor => null,
    };
  }

  @override
  Widget build(BuildContext context) {
    final top = _top();
    final browser = _active?.tool == PhoneTool.browser
        ? _browser.currentState
        : null;
    final count = _rows().length;
    return Theme(
      data: toolTheme(context),
      child: PopScope(
        canPop: !_tabsLocked && (!_editorDirty || _allowExit),
        onPopInvokedWithResult: (didPop, _) {
          if (!didPop) _leave();
        },
        child: Scaffold(
          backgroundColor: toolCanvas(context),
          body: SafeArea(
            top: false,
            bottom: false,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (top != null) PhoneFocusRegion(child: top),
                Expanded(
                  child: PhoneFocusRegion(
                    autofocus: true,
                    child: _active == null
                        ? _Chooser(
                            available: _available,
                            reason: _reason,
                            projectStatus: _projectStatus(),
                            onOpen: _select,
                          )
                        : IndexedStack(
                            index: _open.indexOf(_active!),
                            children: [
                              for (final tab in _open)
                                ExcludeFocus(
                                  key: ObjectKey(tab),
                                  excluding: tab != _active,
                                  child: _body(tab),
                                ),
                            ],
                          ),
                  ),
                ),
                PhoneFocusRegion(
                  child: _ToolBar(
                    web: browser != null,
                    backReady: browser?.canGoBack ?? false,
                    forwardReady: browser?.canGoForward ?? false,
                    count: count,
                    onChat: _leave,
                    onBack: browser?.back,
                    onForward: browser?.forward,
                    onTools: _tabsLocked ? null : _tools,
                    onMore: _tabsLocked ? null : _more,
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// The New tab page: what to open. Nothing starts until a choice is made.
class _Chooser extends StatelessWidget {
  const _Chooser({
    required this.available,
    required this.reason,
    required this.projectStatus,
    required this.onOpen,
  });

  final String? Function(PhoneTool) reason;
  final Widget projectStatus;

  final bool Function(PhoneTool) available;
  final ValueChanged<PhoneTool> onOpen;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Semantics(
      container: true,
      label: 'New tab',
      child: ListView(
        padding: const EdgeInsets.symmetric(horizontal: 10.8, vertical: 7.2),
        children: [
          for (final (index, tool) in PhoneTool.newTab.indexed) ...[
            if (index > 0) const SizedBox(height: 1.8),
            InkWell(
              onTap: available(tool) ? () => onOpen(tool) : null,
              borderRadius: BorderRadius.circular(7.2),
              splashFactory: NoSplash.splashFactory,
              highlightColor: colors.hover,
              child: ConstrainedBox(
                constraints: const BoxConstraints(minHeight: 46.8),
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 10.8),
                  child: Row(
                    children: [
                      ToolIcon(
                        tool.glyph,
                        size: 13.5,
                        color: available(tool)
                            ? colors.textPrimary
                            : colors.textMuted,
                      ),
                      const SizedBox(width: 12.6),
                      Expanded(
                        child: Text(
                          tool.label,
                          style: toolText(
                            available(tool)
                                ? colors.textPrimary
                                : colors.textMuted,
                          ),
                        ),
                      ),
                      // A tool that can't open here says why in its row.
                      if (!available(tool))
                        if (reason(tool) case final why?)
                          Text(why, style: toolText(colors.textMuted, size: 12)),
                    ],
                  ),
                ),
              ),
            ),
          ],
          projectStatus,
        ],
      ),
    );
  }
}

/// The bottom bar on every tool, in equal slots so a thumb learns them: the
/// chat, Back and Forward on a website, the tools (their count, or the grid
/// with none open), and More while something is open. Five slots on a
/// website, three elsewhere.
class _ToolBar extends StatelessWidget {
  const _ToolBar({
    required this.web,
    required this.backReady,
    required this.forwardReady,
    required this.count,
    required this.onChat,
    required this.onBack,
    required this.onForward,
    required this.onTools,
    required this.onMore,
  });

  final bool web;

  final bool backReady;
  final bool forwardReady;
  final int count;
  final VoidCallback onChat;
  final VoidCallback? onBack;
  final VoidCallback? onForward;
  final VoidCallback? onTools;
  final VoidCallback? onMore;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final bottom = MediaQuery.paddingOf(context).bottom;
    Widget button(String label, Widget child, VoidCallback? onTap) => Opacity(
      opacity: onTap == null ? .45 : 1,
      child: DefaultTextStyle.merge(
        style: TextStyle(
          color: onTap == null ? colors.textMuted : colors.textPrimary,
        ),
        child: ToolPress(label: label, size: 48, onTap: onTap, child: child),
      ),
    );
    Widget icon(ToolGlyph glyph) => ToolIcon(glyph, size: 19.8, stroke: 1.7);
    final cells = <Widget?>[
      button('Back to chat', icon(ToolGlyph.chat), onChat),
      if (web) ...[
        button('Back', icon(ToolGlyph.back), backReady ? onBack : null),
        button('Forward', icon(ToolGlyph.forward), forwardReady ? onForward : null),
      ],
      if (count == 0)
        button('Tools', icon(ToolGlyph.grid), onTools)
      else
        button(
          count == 1 ? 'Tools, 1 open' : 'Tools, $count open',
          _Count(count),
          onTools,
        ),
      if (count > 0) button('More', icon(ToolGlyph.more), onMore) else null,
    ];
    return Material(
      color: toolCanvas(context),
      child: Container(
        constraints: BoxConstraints(minHeight: toolBar + bottom),
        padding: EdgeInsets.fromLTRB(7.2, 1.8, 7.2, bottom),
        decoration: BoxDecoration(
          border: Border(
            top: BorderSide(color: colors.border.withValues(alpha: .7)),
          ),
        ),
        child: Row(
          children: [
            for (final cell in cells) Expanded(child: Center(child: cell)),
          ],
        ),
      ),
    );
  }
}

class _Count extends StatelessWidget {
  const _Count(this.count);
  final int count;

  @override
  Widget build(BuildContext context) {
    final color = DefaultTextStyle.of(context).style.color!;
    return Container(
      constraints: const BoxConstraints(minWidth: 19.8),
      height: 19.8,
      padding: const EdgeInsets.symmetric(horizontal: 3.6),
      decoration: BoxDecoration(
        border: Border.all(color: color, width: 1.53),
        borderRadius: BorderRadius.circular(5.4),
      ),
      child: Center(
        widthFactor: 1,
        child: Text(
          count > 99 ? '99+' : '$count',
          style: toolText(
            color,
            size: 10.8,
            weight: FontWeight.w600,
            height: 1,
          ).copyWith(fontFeatures: const [FontFeature.tabularFigures()]),
        ),
      ),
    );
  }
}

/// How far a sideways drag must go, as a share of the row, to close it.
const _closeShare = .35;

/// One open tool in the Tools sheet; the current one is outlined. Swipe it
/// sideways past 35 % of its width, or tap ×, to close it; a shorter drag
/// springs back and up-down drags scroll the sheet.
class _ToolCard extends StatefulWidget {
  const _ToolCard({
    super.key,
    required this.row,
    required this.onSelect,
    required this.onRemove,
  });

  final _Row row;
  final VoidCallback onSelect;
  final Future<void> Function() onRemove;

  @override
  State<_ToolCard> createState() => _ToolCardState();
}

class _ToolCardState extends State<_ToolCard>
    with SingleTickerProviderStateMixin {
  late final _slide = AnimationController.unbounded(vsync: this);
  double _width = 1;
  bool _leaving = false;

  @override
  void dispose() {
    _slide.dispose();
    super.dispose();
  }

  Duration get _motion => phoneMotionDuration(context, 140);

  Future<void> _lift(double velocity) async {
    final dx = _slide.value;
    if (dx.abs() <= _width * _closeShare) {
      await _slide.animateTo(0, duration: _motion, curve: Curves.ease);
      return;
    }
    setState(() => _leaving = true);
    await _slide.animateTo(dx.sign * _width, duration: _motion);
    await widget.onRemove();
    // Still here: the close was refused (an Editor with unsaved changes).
    if (mounted) {
      _slide.value = 0;
      setState(() => _leaving = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final row = widget.row;
    return LayoutBuilder(
      builder: (context, constraints) {
        _width = constraints.maxWidth;
        return GestureDetector(
          onHorizontalDragUpdate: _leaving
              ? null
              : (drag) => _slide.value += drag.delta.dx,
          onHorizontalDragEnd: _leaving
              ? null
              : (drag) => _lift(drag.primaryVelocity ?? 0),
          onHorizontalDragCancel: () {
            if (!_leaving) _slide.value = 0;
          },
          child: AnimatedBuilder(
            animation: _slide,
            builder: (context, child) {
              final share = (_slide.value.abs() / _width).clamp(0.0, 1.0);
              return Transform.translate(
                offset: Offset(_slide.value, 0),
                child: Opacity(
                  opacity: _leaving ? 1 - share : (1 - share).clamp(.3, 1),
                  child: child,
                ),
              );
            },
            child: Material(
              type: MaterialType.transparency,
              child: Padding(
                padding: const EdgeInsets.only(left: 10.8),
                child: Row(
                  children: [
                    Expanded(
                      child: Semantics(
                        selected: row.current == true,
                        button: true,
                        child: InkWell(
                          onTap: widget.onSelect,
                          borderRadius: BorderRadius.circular(12.6),
                          splashFactory: NoSplash.splashFactory,
                          highlightColor: colors.hover,
                          child: ConstrainedBox(
                            constraints: const BoxConstraints(minHeight: 44),
                            child: Row(
                              children: [
                                ToolIcon(
                                  row.tab.tool.glyph,
                                  size: 16.2,
                                  color: colors.textSecondary,
                                ),
                                const SizedBox(width: 10.8),
                                Expanded(
                                  child: Text(
                                    row.name,
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: toolText(
                                      colors.textPrimary,
                                      size: 13.5,
                                    ),
                                  ),
                                ),
                                if (row.current == true)
                                  SizedBox(
                                    width: 18,
                                    child: ToolIcon(
                                      ToolGlyph.check,
                                      size: 14.4,
                                      color: colors.textPrimary,
                                    ),
                                  ),
                              ],
                            ),
                          ),
                        ),
                      ),
                    ),
                    ToolPress(
                      label: 'Close ${row.name}',
                      radius: 12.6,
                      onTap: _leaving ? null : widget.onRemove,
                      child: ToolIcon(
                        ToolGlyph.x,
                        size: 14.4,
                        color: colors.textMuted,
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}

/// `.ps-divider`: the line between the open tools and the new ones.
class _Divider extends StatelessWidget {
  const _Divider();

  @override
  Widget build(BuildContext context) => Container(
    height: 1,
    margin: const EdgeInsets.symmetric(horizontal: 10.8, vertical: 5.4),
    color: KantoColors.of(context).border,
  );
}

/// A tool the Tools sheet can open: "New browser" with a + for one you
/// start, the name alone for a list. Greyed out, it says why on a line under.
class _NewTool extends StatelessWidget {
  const _NewTool({required this.tool, required this.reason, this.onTap});

  final PhoneTool tool;
  final String? reason;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final starts = tool != PhoneTool.subagents;
    final label = starts ? 'New ${tool.label.toLowerCase()}' : tool.label;
    return Opacity(
      opacity: onTap == null ? .45 : 1,
      child: Semantics(
        button: true,
        enabled: onTap != null,
        child: InkWell(
          onTap: onTap,
          borderRadius: BorderRadius.circular(12.6),
          splashFactory: NoSplash.splashFactory,
          highlightColor: colors.hover,
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 44),
            child: Padding(
              padding: EdgeInsets.fromLTRB(
                10.8,
                reason == null ? 5.4 : 7.2,
                starts ? 0 : 10.8,
                reason == null ? 5.4 : 7.2,
              ),
              child: Row(
                children: [
                  ToolIcon(
                    tool.glyph,
                    size: 16.2,
                    color: colors.textSecondary,
                  ),
                  const SizedBox(width: 10.8),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(
                          label,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: toolText(
                            onTap == null
                                ? colors.textMuted
                                : colors.textPrimary,
                            size: 13.5,
                          ),
                        ),
                        if (reason case final reason?) ...[
                          const SizedBox(height: 1.8),
                          Text(
                            reason,
                            style: toolText(
                              colors.textMuted,
                              size: 12,
                              height: 1.3,
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                  if (starts)
                    SizedBox.square(
                      dimension: toolTouch,
                      child: Center(
                        child: ToolIcon(
                          ToolGlyph.plus,
                          size: 14.4,
                          color: colors.textMuted,
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// A row of the More sheet: the rare things for the tool on screen.
class _Action extends StatefulWidget {
  const _Action({
    required this.glyph,
    required this.label,
    required this.onTap,
    this.icon,
  });

  final ToolGlyph glyph;
  final String label;
  final VoidCallback? onTap;
  final Widget? icon;

  @override
  State<_Action> createState() => _ActionState();
}

class _ActionState extends State<_Action> {
  bool _hovered = false;
  bool _pressed = false;
  bool _focused = false;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return InkWell(
      onTap: widget.onTap,
      onHover: (value) => setState(() => _hovered = value),
      onHighlightChanged: (value) => setState(() => _pressed = value),
      onFocusChange: (value) => setState(() => _focused = value),
      mouseCursor: widget.onTap == null
          ? SystemMouseCursors.basic
          : SystemMouseCursors.click,
      hoverColor: Colors.transparent,
      focusColor: Colors.transparent,
      borderRadius: BorderRadius.circular(12),
      splashFactory: NoSplash.splashFactory,
      highlightColor: Colors.transparent,
      child: AnimatedContainer(
        duration: phoneMotionDuration(context, 120),
        curve: Curves.ease,
        constraints: const BoxConstraints(minHeight: 52),
        padding: const EdgeInsets.symmetric(horizontal: 12),
        decoration: BoxDecoration(
          color: widget.onTap != null && (_hovered || _pressed)
              ? colors.hover
              : Colors.transparent,
          borderRadius: BorderRadius.circular(12),
        ),
        foregroundDecoration: BoxDecoration(
          borderRadius: BorderRadius.circular(12),
          border: _focused
              ? Border.all(
                  color: colors.textPrimary,
                  width: 2,
                  strokeAlign: BorderSide.strokeAlignOutside,
                )
              : Border.all(color: Colors.transparent, width: 2),
        ),
        child: Opacity(
          opacity: widget.onTap == null ? .45 : 1,
          child: Row(
            children: [
              widget.icon ??
                  ToolIcon(
                    widget.glyph,
                    size: 20,
                    stroke: 1.7,
                    color: colors.textSecondary,
                  ),
              const SizedBox(width: 14),
              Expanded(
                child: Text(
                  widget.label,
                  style: toolText(colors.textPrimary, size: 15),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
