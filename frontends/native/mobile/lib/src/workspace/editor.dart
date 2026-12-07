import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../icons.dart';
import '../loading_spinner.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../mock_icons.dart';
import '../rust/api.dart' as api;
import '../settings/phone_settings_detail.dart' show PhoneSettingsSwitch;
import '../settings/settings_widgets.dart' show PhoneSearchField;
import '../sidebar/sidebar_parts.dart' show RunningSpinner;
import 'code_controller.dart';
import 'tool_style.dart';

class PhoneEditor extends StatefulWidget {
  const PhoneEditor({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.chatId,
    required this.onDirtyChanged,
    required this.onFileChanged,
    required this.checkoutBlocked,
    required this.applyCheckout,
  });
  final KantoBridge bridge;
  final String machineId;
  final int chatId;
  final ValueChanged<bool> onDirtyChanged;

  /// The file on screen, for the Tools sheet's line under Editor.
  final ValueChanged<String?> onFileChanged;
  final bool Function() checkoutBlocked;
  /// Neither a branch nor a worktree is Agent picks.
  final Future<bool> Function({
    required String directoryId,
    api.PhoneBranch? branch,
    String? worktree,
    required bool stash,
  }) applyCheckout;

  @override
  State<PhoneEditor> createState() => PhoneEditorState();
}

class _Buffer {
  _Buffer(this.file)
    : text = CodeController(text: file.content, path: file.path);
  api.PhoneFile file;
  bool conflict = false;
  final CodeController text;
  _CodeLines? _lines;
  _CodeLines get lines {
    final source = text.text;
    final cached = _lines;
    if (cached != null && cached.source == source) return cached;
    return _lines = _CodeLines(source);
  }

  bool get dirty => text.text != file.content;
}

class PhoneEditorState extends State<PhoneEditor> {
  final Map<String, _Buffer> _buffers = {};
  String? _active;
  String? _opening;
  final _vertical = ScrollController();
  final _horizontal = ScrollController();
  bool _saving = false;
  bool _changingCheckout = false;
  bool _explorer = false;
  String? _reported;

  bool get hasPendingFileAction => _opening != null || _saving;
  bool get _checkoutBusy => _changingCheckout || widget.checkoutBlocked();

  @override
  void dispose() {
    _vertical.dispose();
    _horizontal.dispose();
    for (final buffer in _buffers.values) {
      buffer.text.dispose();
    }
    super.dispose();
  }

  void _files() {
    if (_checkoutBusy) return;
    setState(() => _explorer = !_explorer);
  }

  Future<void> _openFile(String path) async {
    if (_opening != null || _checkoutBusy) return;
    setState(() => _explorer = false);
    if (_buffers.containsKey(path)) {
      setState(() => _active = path);
      return;
    }
    setState(() => _opening = path);
    try {
      final file = await widget.bridge.phoneOpenFile(
        widget.machineId,
        widget.chatId,
        path,
      );
      if (!mounted) return;
      final buffer = _Buffer(file);
      var lastText = buffer.text.text;
      buffer.text.addListener(() {
        if (!mounted) return;
        if (lastText != buffer.text.text) {
          lastText = buffer.text.text;
        }
        setState(() {});
        _dirtyChanged();
      });
      setState(() {
        _buffers[path] = buffer;
        if (_opening == path) {
          _active = path;
          _opening = null;
        }
      });
    } catch (_) {
      if (mounted) {
        setState(() => _opening = null);
        showPhoneBanner(context, "Couldn't open the file.");
      }
    }
  }

  Future<void> _checkout() async {
    if (hasPendingFileAction || _checkoutBusy) return;
    if (_hasDirtyFiles) {
      _showCheckoutGuard();
      return;
    }
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    final chatId = widget.chatId;
    bool sameChat() =>
        mounted &&
        widget.bridge == bridge &&
        widget.machineId == machineId &&
        widget.chatId == chatId;
    bool current() => sameChat() && !widget.checkoutBlocked();
    setState(() => _changingCheckout = true);
    try {
      final checkout = await bridge.phoneCheckout(machineId, chatId);
      if (!current()) return;
      if (!mounted) return;
      final choice = await showPhoneSheet<_CopyChoice>(
        context: context,
        backgroundColor: KantoColors.of(context).panel,
        builder: (sheet) => _WorkingCopySheet(checkout: checkout),
      );
      if (choice == null || !current()) return;
      if (!mounted) return;
      final main = checkout.worktrees.where((tree) => tree.main).firstOrNull;
      final auto = choice.branch == null && choice.tree == null;
      if (auto && (main == null || main.path == checkout.path)) {
        // Agent picks in the main checkout only clears the pinned worktree.
        await bridge.phoneSelectCheckout(
          machineId,
          chatId,
          directoryId: checkout.directoryId,
          stash: choice.stash,
        );
        return;
      }
      final selection =
          choice.branch?.name ??
          (auto ? _worktreeName(main!) : _worktreeName(choice.tree!));
      final confirmed = await showPhoneDialog<bool>(
        context: context,
        builder: (dialog) => ToolDialog(
          title: Text('Switch to $selection?'),
          content: const Text(
            'The editor, agent and Terminal use the same working copy. The open Terminal will close.',
          ),
          actions: [
            ToolButton(
              onPressed: () => Navigator.pop(dialog, false),
              child: const Text('Cancel'),
            ),
            ToolButton(
              onPressed: () => Navigator.pop(dialog, true),
              child: const Text('Switch'),
            ),
          ],
        ),
      );
      if (confirmed != true || !current()) return;
      if (_hasDirtyFiles) {
        _showCheckoutGuard();
        return;
      }
      final confirmedSwitch = await widget.applyCheckout(
        directoryId: checkout.directoryId,
        branch: choice.branch,
        worktree: choice.tree?.path,
        stash: choice.stash,
      );
      if (!confirmedSwitch && sameChat() && widget.checkoutBlocked()) {
        if (!mounted) return;
        showPhoneBanner(
          context,
          "Couldn't confirm the switch. Editing is paused.",
        );
      }
    } catch (_) {
      if (!current()) return;
      if (mounted) showPhoneBanner(context, "Couldn't switch.");
    } finally {
      if (mounted && _changingCheckout) {
        setState(() => _changingCheckout = false);
      }
    }
  }

  bool get _hasDirtyFiles => _buffers.values.any((buffer) => buffer.dirty);

  void _showCheckoutGuard() => showPhoneBanner(
    context,
    'Save or close changed files before switching branch or worktree.',
  );

  Future<void> _save() async {
    final buffer = _buffers[_active];
    if (buffer == null ||
        !buffer.dirty ||
        buffer.conflict ||
        _saving ||
        _checkoutBusy) {
      return;
    }
    final request = api.PhoneFile(
      directoryId: buffer.file.directoryId,
      path: buffer.file.path,
      revision: buffer.file.revision,
      content: buffer.text.text,
    );
    setState(() => _saving = true);
    try {
      final file = await widget.bridge.phoneSaveFile(
        widget.machineId,
        widget.chatId,
        request,
      );
      if (!mounted) return;
      if (file == null) {
        setState(() => buffer.conflict = true);
        showPhoneBanner(context, 'The file changed on the machine.');
      } else {
        setState(() => buffer.file = file);
        _dirtyChanged();
      }
    } catch (_) {
      if (mounted) {
        showPhoneBanner(context, "Couldn't save the file.");
      }
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  Future<void> _readCurrent(_Buffer buffer) async {
    if (_saving || _checkoutBusy) return;
    setState(() => _saving = true);
    try {
      final current = await widget.bridge.phoneOpenFile(
        widget.machineId,
        widget.chatId,
        buffer.file.path,
      );
      if (!mounted) return;
      if (current.directoryId != buffer.file.directoryId) {
        throw StateError('The chat project changed.');
      }
      final keepEditing = await showPhoneDialog<bool>(
        context: context,
        builder: (dialog) => ToolDialog(
          title: const Text('File on machine'),
          content: SelectableText(current.content),
          actions: [
            ToolButton(
              onPressed: () => Navigator.pop(dialog),
              child: const Text('Close'),
            ),
            ToolButton(
              onPressed: () => Navigator.pop(dialog, true),
              child: const Text('Keep my edits'),
            ),
          ],
        ),
      );
      if (mounted && keepEditing == true) {
        setState(() {
          buffer.file = current;
          buffer.conflict = false;
        });
        _dirtyChanged();
      }
    } catch (_) {
      if (mounted) showPhoneBanner(context, "Couldn't read the current file.");
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  Future<void> _close(String path) async {
    if (_checkoutBusy) return;
    final buffer = _buffers[path]!;
    if (buffer.dirty) {
      final discard = await showPhoneDialog<bool>(
        context: context,
        builder: (context) => ToolDialog(
          title: const Text('Discard changes?'),
          content: Text(path),
          actions: [
            ToolButton(
              onPressed: () => Navigator.pop(context, false),
              child: const Text('Cancel'),
            ),
            ToolButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('Discard'),
            ),
          ],
        ),
      );
      if (discard != true || !mounted) return;
    }
    setState(() {
      _buffers.remove(path);
      if (_active == path) _active = _buffers.keys.lastOrNull;
    });
    buffer.text.dispose();
    _dirtyChanged();
  }

  void _dirtyChanged() => widget.onDirtyChanged(_hasDirtyFiles);

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final buffer = _buffers[_active];
    if (_reported != _active) {
      _reported = _active;
      final file = _active;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) widget.onFileChanged(file);
      });
    }
    return Shortcuts(
      shortcuts: const {
        SingleActivator(LogicalKeyboardKey.keyS, control: true): _SaveIntent(),
      },
      child: Actions(
        actions: {
          _SaveIntent: CallbackAction<_SaveIntent>(
            onInvoke: (_) {
              _save();
              return null;
            },
          ),
        },
        child: Stack(
          children: [
            Column(
              children: [
                _tabBar(),
                Expanded(
                  child: Stack(
                    children: [
                      Positioned.fill(child: _code(buffer)),
                      Positioned.fill(
                        child: Offstage(
                          offstage: !_explorer || _checkoutBusy,
                          child: ColoredBox(
                            color: colors.navigationCanvas,
                            child: _FilePicker(
                              key: ValueKey((
                                widget.bridge,
                                widget.machineId,
                                widget.chatId,
                              )),
                              visible: _explorer && !_checkoutBusy,
                              bridge: widget.bridge,
                              machineId: widget.machineId,
                              chatId: widget.chatId,
                              onSelected: _openFile,
                              onClose: () => setState(() => _explorer = false),
                              onCheckout: () {
                                setState(() => _explorer = false);
                                _checkout();
                              },
                            ),
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
                _status(buffer),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Widget _code(_Buffer? buffer) {
    final colors = KantoColors.of(context);
    return _opening != null
        ? const LoadingSpinner('Opening file')
        : buffer == null
        ? Center(
            child: ToolButton(
              onPressed: _checkoutBusy ? null : _files,
              child: const Text('Open file'),
            ),
          )
        : LayoutBuilder(
            builder: (context, constraints) {
              final lines = buffer.lines;
              final activeLine = lines.rowAt(buffer.text.selection.extentOffset);
              final scaler = MediaQuery.textScalerOf(context);
              final codeStyle = workspaceCodeStyle(context).copyWith(
                color: colors.textPrimary,
              );
              final metrics = lines.measure(codeStyle, scaler);
              const top = 11.0;
              final width = math.max(
                constraints.maxWidth,
                metrics.gutter + metrics.width + 8,
              );
              return Stack(
                children: [
                  Positioned.fill(
                    child: IgnorePointer(
                      child: CustomPaint(
                        painter: _CodeMargin(
                          lines: lines,
                          metrics: metrics,
                          style: codeStyle,
                          scaler: scaler,
                          colors: colors,
                          activeLine: activeLine,
                          vertical: _vertical,
                          horizontal: _horizontal,
                          top: top,
                        ),
                      ),
                    ),
                  ),
                  SingleChildScrollView(
                    controller: _vertical,
                    child: SingleChildScrollView(
                      controller: _horizontal,
                      scrollDirection: Axis.horizontal,
                      child: SizedBox(
                        width: width,
                        child: Padding(
                          padding: EdgeInsets.only(
                            top: top,
                            left: metrics.gutter,
                          ),
                          child: TextField(
                            key: ValueKey(_active),
                            cursorWidth: 1,
                            cursorColor: colors.textPrimary,
                            controller: buffer.text,
                            readOnly: _checkoutBusy,
                            maxLines: null,
                            autocorrect: false,
                            enableSuggestions: false,
                            keyboardType: TextInputType.multiline,
                            smartDashesType: SmartDashesType.disabled,
                            smartQuotesType: SmartQuotesType.disabled,
                            textDirection: TextDirection.ltr,
                            style: codeStyle,
                            strutStyle: StrutStyle.fromTextStyle(
                              codeStyle,
                              forceStrutHeight: true,
                            ),
                            decoration: const InputDecoration(
                              isCollapsed: true,
                              filled: false,
                              border: InputBorder.none,
                              enabledBorder: InputBorder.none,
                              focusedBorder: InputBorder.none,
                              contentPadding: EdgeInsets.zero,
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ],
              );
            },
          );
  }

  /// The Editor's top row, drawn like the other tools' tops: open files as
  /// soft pills, then the files toggle.
  Widget _tabBar() {
    final colors = KantoColors.of(context);
    return ToolTop(
      inset: 7.2,
      end: 3.6,
      child: Row(
        children: [
          Expanded(
            child: SizedBox(
              height: toolTouch,
              child: ListView(
                scrollDirection: Axis.horizontal,
                children: [
                  for (final entry in _buffers.entries) ...[
                    if (entry.key != _buffers.keys.first)
                      const SizedBox(width: 3.6),
                    _FileTab(
                      path: entry.key,
                      active: _active == entry.key,
                      dirty: entry.value.dirty,
                      onSelect: _checkoutBusy
                          ? null
                          : () => setState(() => _active = entry.key),
                      onClose: _saving || _checkoutBusy
                          ? null
                          : () => _close(entry.key),
                    ),
                  ],
                ],
              ),
            ),
          ),
          const SizedBox(width: 3.6),
          ToolPress(
            label: 'Open file',
            onTap: _checkoutBusy ? null : _files,
            child: ToolIcon(
              ToolGlyph.panelRight,
              size: 14.4,
              color: colors.textSecondary,
            ),
          ),
        ],
      ),
    );
  }

  /// The status line: where the file is, Save while it has changes, and its
  /// language.
  Widget _status(_Buffer? buffer) {
    final colors = KantoColors.of(context);
    final style = toolText(colors.textMuted, size: 10.8);
    return Container(
      constraints: const BoxConstraints(minHeight: toolTouch),
      padding: const EdgeInsets.symmetric(horizontal: 10.8),
      decoration: BoxDecoration(
        border: Border(top: BorderSide(color: colors.border)),
      ),
      child: Row(
        children: [
          Expanded(
            child: Text(
              _active ?? '',
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: style,
            ),
          ),
          if (buffer?.conflict == true) ...[
            const SizedBox(width: 7.2),
            ToolButton(
              onPressed: _saving || _checkoutBusy
                  ? null
                  : () => _readCurrent(buffer!),
              child: const Text('Read current file'),
            ),
          ] else if (buffer?.dirty == true) ...[
            const SizedBox(width: 7.2),
            ToolButton(
              onPressed: _saving || _checkoutBusy ? null : _save,
              style: TextButton.styleFrom(
                foregroundColor: colors.textPrimary,
                padding: const EdgeInsets.symmetric(horizontal: 10.8),
              ),
              child: Text(
                _saving ? 'Saving…' : 'Save',
                style: toolText(colors.textPrimary, size: 10.8),
              ),
            ),
          ],
          if (buffer != null) ...[
            const SizedBox(width: 7.2),
            Text(buffer.text.language.label, style: style),
          ],
        ],
      ),
    );
  }
}

/// One open file as a soft pill; the one on screen is raised.
class _FileTab extends StatelessWidget {
  const _FileTab({
    required this.path,
    required this.active,
    required this.dirty,
    required this.onSelect,
    required this.onClose,
  });

  final String path;
  final bool active;
  final bool dirty;
  final VoidCallback? onSelect;
  final VoidCallback? onClose;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final name = path.split('/').last;
    final ink = active ? colors.textPrimary : colors.textSecondary;
    return ConstrainedBox(
      constraints: BoxConstraints(
        maxWidth: MediaQuery.sizeOf(context).width * .7,
      ),
      child: Material(
        color: active ? colors.raised : Colors.transparent,
        borderRadius: BorderRadius.circular(10.8),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Flexible(
              child: Semantics(
                selected: active,
                child: InkWell(
                  onTap: onSelect,
                  borderRadius: BorderRadius.circular(10.8),
                  splashFactory: NoSplash.splashFactory,
                  highlightColor: colors.hover,
                  child: Padding(
                    padding: const EdgeInsets.only(left: 10.8, right: 3.6),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        DefaultTextStyle.merge(
                          style: TextStyle(color: colors.link),
                          child: const WebIcon.fileCode(size: 12.6),
                        ),
                        const SizedBox(width: 6.3),
                        Flexible(
                          child: Text(
                            name,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: toolText(
                              ink,
                              size: 12.6,
                              weight: FontWeight.w500,
                            ),
                          ),
                        ),
                        if (dirty) ...[
                          const SizedBox(width: 6.3 + 1.8),
                          Container(
                            width: 6.3,
                            height: 6.3,
                            decoration: BoxDecoration(
                              color: colors.warning,
                              shape: BoxShape.circle,
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                ),
              ),
            ),
            ToolPress(
              label: 'Close $path',
              radius: 9,
              onTap: onClose,
              child: ToolIcon(ToolGlyph.x, size: 10.8, stroke: 1.8, color: ink),
            ),
            const SizedBox(width: 1.8),
          ],
        ),
      ),
    );
  }
}

typedef _CodeMetrics = ({
  double width,
  double cell,
  double gutter,
  double rowHeight,
});

class _CodeLines {
  _CodeLines(this.source) {
    var start = 0;
    for (final line in source.split('\n')) {
      starts.add(start);
      var indent = 0;
      for (final char in line.codeUnits) {
        if (char == 32) {
          indent++;
        } else if (char == 9) {
          indent += 4 - indent % 4;
        } else {
          break;
        }
      }
      indents.add(indent);
      start += line.length + 1;
    }
  }

  final String source;
  final starts = <int>[];
  final indents = <int>[];
  TextStyle? _style;
  TextScaler? _scaler;
  _CodeMetrics? _metrics;

  int rowAt(int offset) {
    var low = 0;
    var high = starts.length;
    while (low + 1 < high) {
      final mid = (low + high) ~/ 2;
      if (starts[mid] <= offset) {
        low = mid;
      } else {
        high = mid;
      }
    }
    return low;
  }

  _CodeMetrics measure(TextStyle style, TextScaler scaler) {
    if (_style == style && _scaler == scaler) return _metrics!;
    final painter = TextPainter(
      text: TextSpan(text: source, style: style),
      textScaler: scaler,
      textDirection: TextDirection.ltr,
      strutStyle: StrutStyle.fromTextStyle(style, forceStrutHeight: true),
    )..layout();
    final width = painter.maxIntrinsicWidth.ceilToDouble();
    painter.text = TextSpan(text: 'M', style: style);
    painter.layout();
    final cell = painter.width;
    // Measure a whole row step, including the forced strut's rounding.
    painter.text = TextSpan(text: 'M\nM\nM', style: style);
    painter.layout();
    final rows = painter.computeLineMetrics();
    final rowHeight = rows[1].baseline - rows[0].baseline;
    painter.text = TextSpan(
      text: List.filled(starts.length.toString().length, '8').join(),
      style: style,
    );
    painter.layout();
    final gutter = painter.width.ceilToDouble() + 8;
    painter.dispose();
    _style = style;
    _scaler = scaler;
    return _metrics = (
      width: width,
      cell: cell,
      gutter: gutter,
      rowHeight: rowHeight,
    );
  }
}

class _CodeMargin extends CustomPainter {
  _CodeMargin({
    required this.lines,
    required this.metrics,
    required this.style,
    required this.scaler,
    required this.colors,
    required this.activeLine,
    required this.vertical,
    required this.horizontal,
    required this.top,
  }) : super(repaint: Listenable.merge([vertical, horizontal]));

  final _CodeLines lines;
  final _CodeMetrics metrics;
  final TextStyle style;
  final TextScaler scaler;
  final KantoColors colors;
  final int activeLine;
  final ScrollController vertical;
  final ScrollController horizontal;
  final double top;

  @override
  void paint(Canvas canvas, Size size) {
    final x = horizontal.hasClients ? horizontal.offset : 0.0;
    final y = (vertical.hasClients ? vertical.offset : 0.0) - top;
    final rowHeight = metrics.rowHeight;
    final first = math.max(0, (y / rowHeight).floor());
    final last = math.min(
      lines.starts.length,
      ((y + size.height) / rowHeight).ceil(),
    );
    canvas.save();
    canvas.clipRect(Offset.zero & size);
    canvas.translate(-x, -y);
    canvas.drawRect(
      Rect.fromLTWH(
        metrics.gutter,
        activeLine * rowHeight,
        size.width + x,
        rowHeight,
      ),
      Paint()..color = colors.raised,
    );
    final guides = Paint()
      ..color = colors.border
      ..strokeWidth = 1;
    final numbers = TextPainter(
      textScaler: scaler,
      textDirection: TextDirection.ltr,
      strutStyle: StrutStyle.fromTextStyle(style, forceStrutHeight: true),
    );
    final step = 4 * metrics.cell;
    final firstGuide = math.max(0, ((x - metrics.gutter) / step).floor());
    final lastGuide = ((x + size.width - metrics.gutter) / step).ceil();
    for (var row = first; row < last; row++) {
      final dy = row * rowHeight;
      if (x < metrics.gutter) {
        numbers.text = TextSpan(
          text: '${row + 1}',
          style: style.copyWith(
            color: row == activeLine ? colors.textPrimary : colors.textMuted,
          ),
        );
        numbers.layout();
        numbers.paint(canvas, Offset(metrics.gutter - 8 - numbers.width, dy));
      }
      final end = math.min(lines.indents[row] ~/ 4, lastGuide);
      for (var indent = firstGuide; indent < end; indent++) {
        final dx = metrics.gutter + indent * step + .5;
        canvas.drawLine(Offset(dx, dy), Offset(dx, dy + rowHeight), guides);
      }
    }
    numbers.dispose();
    canvas.restore();
  }

  @override
  bool shouldRepaint(_CodeMargin old) =>
      old.lines != lines ||
      old.metrics != metrics ||
      old.style != style ||
      old.scaler != scaler ||
      old.colors != colors ||
      old.activeLine != activeLine ||
      old.vertical != vertical ||
      old.horizontal != horizontal ||
      old.top != top;
}

class _SaveIntent extends Intent {
  const _SaveIntent();
}

class _FilePicker extends StatefulWidget {
  const _FilePicker({
    required super.key,
    required this.visible,
    required this.bridge,
    required this.machineId,
    required this.chatId,
    required this.onCheckout,
    required this.onSelected,
    required this.onClose,
  });
  final KantoBridge bridge;
  final String machineId;
  final int chatId;
  final bool visible;
  final VoidCallback onCheckout;
  final ValueChanged<String> onSelected;
  final VoidCallback onClose;
  @override
  State<_FilePicker> createState() => _FilePickerState();
}

class _FilePickerState extends State<_FilePicker> {
  String _path = '';
  // Match the server's 8,192-entry scan cap at 128 entries per page.
  static const _maxPages = 64;
  api.PhoneDirectory? _listingPage;
  Timer? _retry;
  int _read = 0;
  int _pages = 0;
  bool _loading = false;
  bool _failed = false;
  bool _failedMore = false;

  @override
  void initState() {
    super.initState();
    if (widget.visible) unawaited(_load());
  }

  @override
  void didUpdateWidget(_FilePicker oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.visible == oldWidget.visible) return;
    if (widget.visible) {
      unawaited(_load());
    } else {
      _cancelRead();
    }
  }

  @override
  void dispose() {
    _cancelRead();
    super.dispose();
  }

  void _cancelRead() {
    _retry?.cancel();
    _read++;
  }

  Future<void> _load({String? cursor, int delay = 500}) async {
    _cancelRead();
    final read = _read;
    final path = _path;
    bool current() =>
        mounted && widget.visible && read == _read && path == _path;
    setState(() {
      _failed = false;
      _failedMore = false;
      _loading = true;
    });
    try {
      final listing = await widget.bridge.phoneFiles(
        widget.machineId,
        widget.chatId,
        path,
        cursor: cursor,
      );
      if (!current()) return;
      final previous = cursor == null ? null : _listingPage;
      setState(() {
        _pages = cursor == null ? 1 : _pages + 1;
        final atLimit = _pages >= _maxPages && listing.nextCursor != null;
        _listingPage = api.PhoneDirectory(
          entries: [...?previous?.entries, ...listing.entries],
          truncated: listing.truncated || previous?.truncated == true || atLimit,
          nextCursor: atLimit ? null : listing.nextCursor,
        );
      });
    } catch (_) {
      if (!current()) return;
      setState(() {
        _failed = true;
        _failedMore = cursor != null;
      });
      if (cursor == null && _listingPage != null) {
        _retry = Timer(Duration(milliseconds: delay), () {
          unawaited(_load(delay: math.min(delay * 2, 4000)));
        });
      }
    } finally {
      if (current()) setState(() => _loading = false);
    }
  }

  void _go(String path) {
    setState(() {
      _path = path;
      _listingPage = null;
      _pages = 0;
    });
    unawaited(_load());
  }

  @override
  Widget build(BuildContext context) => Column(
    children: [
      ToolRow(
        title: const Text('Open file'),
        trailing: ToolButton(
          onPressed: widget.onClose,
          child: const WebIcon.close(size: 12),
        ),
      ),
      ToolRow(
        leading: const WebIcon.branch(size: 16),
        title: const Text('Branch / worktree', style: TextStyle(fontSize: 14)),
        trailing: const WebIcon.chevronDown(size: 16),
        onTap: widget.onCheckout,
      ),
      if (_path.isNotEmpty)
        ToolRow(
          leading: const WebIcon.back(size: 16),
          title: Text(_path),
          onTap: () => _go(
            _path.contains('/')
                ? _path.substring(0, _path.lastIndexOf('/'))
                : '',
          ),
        ),
      Expanded(child: _listing()),
    ],
  );

  Widget _listing() {
    if (!widget.visible) return const SizedBox.shrink();
    final listing = _listingPage;
    if (listing == null) {
      if (_failed) {
        return ToolProblem("Couldn't read this folder.", onRetry: () => _load());
      }
      return const LoadingSpinner('Loading folder');
    }
    final Widget? notice = listing.truncated
        ? const Padding(
            padding: EdgeInsets.all(12),
            child: Text('Some files are not shown.'),
          )
        : listing.entries.isEmpty && listing.nextCursor == null
        ? const Padding(padding: EdgeInsets.all(12), child: Text('No files.'))
        : null;
    final Widget? more = _failedMore
        ? ToolRow(
            title: const Text("Couldn't read more files."),
            trailing: ToolButton(
              onPressed: () => _load(),
              child: const Text('Reload folder'),
            ),
          )
        : listing.nextCursor != null
        ? ToolRow(
            title: const Text('More files'),
            trailing: _loading
                ? const ExcludeSemantics(child: RunningSpinner())
                : null,
            onTap: _loading ? null : () => _load(cursor: listing.nextCursor),
          )
        : null;
    final start = notice == null ? 0 : 1;
    return ListView.builder(
      itemCount: start + listing.entries.length + (more == null ? 0 : 1),
      itemBuilder: (context, index) {
        if (index < start) return notice!;
        final row = index - start;
        if (row == listing.entries.length) return more!;
        final entry = listing.entries[row];
        return ToolRow(
          minTileHeight: 44,
          leading: entry.directory
              ? const WebIcon.folder(size: 16)
              : const WebIcon.file(size: 16),
          title: Text(entry.name, style: const TextStyle(fontSize: 14)),
          onTap: () {
            final path = _path.isEmpty ? entry.name : '$_path/${entry.name}';
            if (entry.directory) {
              _go(path);
            } else {
              widget.onSelected(path);
            }
          },
        );
      },
    );
  }
}

/// A pick from the working copy sheet. Neither a branch nor a worktree is
/// Agent picks.
typedef _CopyChoice = ({
  api.PhoneBranch? branch,
  api.PhoneWorktree? tree,
  bool stash,
});

String _worktreeName(api.PhoneWorktree tree) =>
    tree.main ? 'Main checkout' : tree.path.split('/').last;

/// "topic · 3 changed": its branch, and how many files changed when known.
String _worktreeDetail(api.PhoneWorktree tree) {
  final changed = tree.changedFiles;
  final branch = tree.branch ?? 'Detached';
  return changed != null && changed > 0 ? '$branch · $changed changed' : branch;
}

/// Worktrees with Agent picks first, then the branches no worktree has out.
class _WorkingCopySheet extends StatefulWidget {
  const _WorkingCopySheet({required this.checkout});

  final api.PhoneCheckout checkout;

  @override
  State<_WorkingCopySheet> createState() => _WorkingCopySheetState();
}

class _WorkingCopySheetState extends State<_WorkingCopySheet> {
  String _search = '';
  bool _stash = true;

  bool _matches(String text) =>
      text.toLowerCase().contains(_search.trim().toLowerCase());

  void _pick({api.PhoneBranch? branch, api.PhoneWorktree? tree}) =>
      Navigator.pop<_CopyChoice>(context, (
        branch: branch,
        tree: tree,
        stash: _stash,
      ));

  Widget _section(String title) => Padding(
    padding: const EdgeInsets.fromLTRB(12, 12, 12, 4),
    child: Text(
      title,
      style: TextStyle(
        fontSize: 13,
        fontWeight: FontWeight.w500,
        color: KantoColors.of(context).textMuted,
      ),
    ),
  );

  Widget _row({
    required String icon,
    required String title,
    String? detail,
    required bool current,
    required VoidCallback onTap,
  }) {
    final colors = KantoColors.of(context);
    return ToolRow(
      minTileHeight: 52,
      leading: MockIcon(icon, size: 18, color: colors.textMuted),
      title: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(title, style: const TextStyle(fontSize: 14)),
          if (detail != null)
            Text(
              detail,
              style: TextStyle(fontSize: 12, color: colors.textMuted),
            ),
        ],
      ),
      trailing: current ? const WebIcon.check(size: 16) : null,
      onTap: current ? null : onTap,
    );
  }

  @override
  Widget build(BuildContext context) {
    final checkout = widget.checkout;
    final colors = KantoColors.of(context);
    final trees = [
      ...checkout.worktrees.where((tree) => tree.main),
      ...checkout.worktrees.where((tree) => !tree.main),
    ];
    final checkedOut = {
      checkout.branch,
      for (final tree in trees) ?tree.branch,
    };
    const agent = 'Agent picks', agentDetail = 'Starts on the current branch';
    return Semantics(
      label: 'Working copy',
      child: SafeArea(
        child: SizedBox(
          height: MediaQuery.sizeOf(context).height * .65,
          child: ListView(
            padding: const EdgeInsets.fromLTRB(12, 12, 12, 8),
            children: [
              PhoneSearchField(
                hint: 'Switch branch or worktree…',
                onChanged: (value) => setState(() => _search = value),
              ),
              _section('Worktrees'),
              if (_matches('$agent $agentDetail'))
                _row(
                  icon: 'worktree',
                  title: agent,
                  detail: agentDetail,
                  current: checkout.agentPicks,
                  onTap: _pick,
                ),
              for (final tree in trees)
                if (_matches('${_worktreeName(tree)} ${tree.branch ?? ''}'))
                  _row(
                    icon: 'worktree',
                    title: _worktreeName(tree),
                    detail: _worktreeDetail(tree),
                    current:
                        !checkout.agentPicks && tree.path == checkout.path,
                    onTap: () => _pick(tree: tree),
                  ),
              _section('Branches'),
              if (checkout.branches == null)
                const ToolRow(title: Text('Too many branches to list.')),
              for (final branch in checkout.branches ?? const [])
                if (!checkedOut.contains(branch.name) && _matches(branch.name))
                  _row(
                    icon: 'git',
                    title: branch.name,
                    current: false,
                    onTap: () => _pick(branch: branch),
                  ),
              Divider(height: 17, color: colors.border),
              Row(
                children: [
                  const SizedBox(width: 12),
                  const Expanded(
                    child: Text(
                      'Stash changes when switching',
                      style: TextStyle(fontSize: 14),
                    ),
                  ),
                  Semantics(
                    label: 'Stash changes when switching',
                    child: PhoneSettingsSwitch(
                      value: _stash,
                      onChanged: (value) => setState(() => _stash = value),
                    ),
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }
}
