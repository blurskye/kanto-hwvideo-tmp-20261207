import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';

import '../action_feedback.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../phone_banner.dart';
import '../rust/api.dart' as api;

/// The project's saved files, with actions scoped to the open composer.
class SavedFilesPage extends StatefulWidget {
  const SavedFilesPage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.directoryId,
    required this.onBack,
    this.onAttach,
    this.onRetire,
    this.canRetire,
  });

  static Widget withoutWorkspace({required VoidCallback onBack}) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      _SavedBack(onBack: onBack),
      const _SavedMessage(
        title: 'No workspace for this chat',
        detail: 'Choose a project to see saved files.',
      ),
    ],
  );

  final KantoBridge bridge;
  final String machineId;
  final String directoryId;
  final Future<void> Function(api.SavedFileRow)? onAttach;
  final Future<void> Function(api.SavedFileRow)? onRetire;
  final bool Function(String)? canRetire;

  /// Returns to the sheet's main page.
  final VoidCallback onBack;

  @override
  State<SavedFilesPage> createState() => _SavedFilesPageState();
}

class _SavedFilesPageState extends State<SavedFilesPage> {
  List<api.SavedFileRow>? _files;
  String? _nextAfter;
  final _scroll = ScrollController();
  final _rowKeys = <String, GlobalKey>{};
  Map<String, int> _rowIndices = {};
  bool _loading = false;
  bool _refreshPending = false;
  Timer? _retry;
  Timer? _refreshTimer;
  int _resource = 0;
  StreamSubscription<api.MachineUpdate>? _watch;
  bool _acting = false;

  @override
  void initState() {
    super.initState();
    _start();
  }

  @override
  void didUpdateWidget(SavedFilesPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge == widget.bridge &&
        oldWidget.machineId == widget.machineId &&
        oldWidget.directoryId == widget.directoryId) {
      return;
    }
    _resource++;
    _stop();
    _files = null;
    _acting = false;
    _nextAfter = null;
    _rowKeys.clear();
    _rowIndices.clear();
    _loading = false;
    _refreshPending = false;
    _start();
  }

  void _start() {
    final machineId = widget.machineId;
    final resource = _resource;
    _watch = widget.bridge.watchMachine(machineId).listen((update) {
      if (!mounted || resource != _resource) return;
      if (update case api.MachineUpdate_DataChanged(
        machineId: final changed,
        :final domain,
      ) when changed == machineId &&
          (domain == api.PhoneChangeDomain.all ||
              domain == api.PhoneChangeDomain.savedFiles)) {
        _refreshPending = true;
        if (!_loading) _scheduleRefresh();
      }
    }, onError: (Object _) {});
    unawaited(_load());
  }

  void _scheduleRefresh() {
    _retry?.cancel();
    if (_refreshTimer?.isActive ?? false) return;
    _refreshTimer = Timer(const Duration(milliseconds: 150), () {
      unawaited(_load());
    });
  }

  void _stop() {
    _retry?.cancel();
    _refreshTimer?.cancel();
    unawaited(_watch?.cancel());
  }

  @override
  void dispose() {
    _stop();
    _scroll.dispose();
    super.dispose();
  }

  Future<void> _load({String? after, int delay = 500}) async {
    if (_loading || (after != null && _refreshPending)) return;
    final resource = _resource;
    _retry?.cancel();
    _refreshTimer?.cancel();
    _refreshPending = false;
    setState(() => _loading = true);
    final previous = _files;
    final loadedCount = after == null ? previous?.length ?? 0 : 0;
    final wasExhausted = _nextAfter == null;
    final rows = <api.SavedFileRow>[];
    var cursor = after;
    var complete = false;
    try {
      while (true) {
        final page = await widget.bridge.savedFiles(
          widget.machineId,
          widget.directoryId,
          cursor,
        );
        if (!mounted || resource != _resource) return;
        rows.addAll(page.rows);
        cursor = page.nextAfter;
        // IDs are opaque and ordered by the server. Re-read an exhausted
        // library, or enough pages to replace the loaded rows.
        if (cursor == null ||
            loadedCount == 0 ||
            (!wasExhausted && rows.length >= loadedCount)) {
          complete = true;
          break;
        }
      }
    } catch (_) {
      // Keep all displayed rows until the whole range can be read.
    }
    if (!mounted || resource != _resource) return;
    setState(() {
      _loading = false;
      if (complete) {
        final next = after == null ? rows : [..._files!, ...rows];
        if (!listEquals(next, _files)) _replaceRows(next);
        _nextAfter = cursor;
      }
    });
    if (_refreshPending) {
      _scheduleRefresh();
    } else if (!complete) {
      _retry = Timer(Duration(milliseconds: delay), () {
        unawaited(_load(after: after, delay: delay < 8000 ? delay * 2 : delay));
      });
    }
  }

  void _replaceRows(List<api.SavedFileRow> rows) {
    final indices = <String, int>{
      for (var i = 0; i < rows.length; i++) rows[i].file.id: i,
    };
    final anchor = _visibleAnchor(indices);
    _files = rows;
    _rowIndices = indices;
    _rowKeys.removeWhere((id, _) => !indices.containsKey(id));
    if (anchor == null) return;
    final resource = _resource;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || resource != _resource || !_scroll.hasClients) return;
      final row = _rowBox(anchor.id);
      if (row == null) return;
      final position = _scroll.position;
      final offset = RenderAbstractViewport.of(row).getOffsetToReveal(row, 0);
      final target = (offset.offset - anchor.top)
          .clamp(position.minScrollExtent, position.maxScrollExtent)
          .toDouble();
      if ((target - position.pixels).abs() > 0.5) position.jumpTo(target);
    });
  }

  ({String id, double top})? _visibleAnchor(Map<String, int> indices) {
    if (!_scroll.hasClients || !_scroll.position.hasContentDimensions) {
      return null;
    }
    final position = _scroll.position;
    ({String id, double top})? anchor;
    for (final id in _rowKeys.keys) {
      if (!indices.containsKey(id)) continue;
      final row = _rowBox(id);
      if (row == null) continue;
      final offset = RenderAbstractViewport.of(row).getOffsetToReveal(row, 0);
      final top = offset.offset - position.pixels;
      if (top + row.size.height <= 0 || top >= position.viewportDimension) {
        continue;
      }
      if (anchor == null || top < anchor.top) anchor = (id: id, top: top);
    }
    return anchor;
  }

  RenderBox? _rowBox(String id) {
    final render = _rowKeys[id]?.currentContext?.findRenderObject();
    return render is RenderBox && render.attached && render.hasSize
        ? render
        : null;
  }

  Future<void> _act(api.SavedFileRow file, {required bool remove}) async {
    if (_acting || file.directoryId != widget.directoryId) return;
    final resource = _resource;
    final onAttach = widget.onAttach;
    final onRetire = widget.onRetire;
    bool current() => mounted && resource == _resource;
    final id = file.file.id;

    bool canRetire() {
      if (widget.canRetire?.call(id) != false) return true;
      showPhoneBanner(context, 'This file is in a queued message.');
      return false;
    }

    if (remove && !canRetire()) return;
    setState(() => _acting = true);
    try {
      if (!remove) {
        await onAttach?.call(file);
        return;
      }
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text('Remove ${file.file.name}?'),
          content: const Text('This removes the file from Saved.'),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Cancel'),
            ),
            TextButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('Remove'),
            ),
          ],
        ),
      );
      if (confirmed != true || !current() || !canRetire()) return;
      await onRetire?.call(file);
      if (!current()) return;
      setState(() {
        final files = _files;
        if (files != null) {
          _replaceRows(files.where((row) => row.file.id != id).toList());
        }
        _refreshPending = true;
      });
      if (!_loading) _scheduleRefresh();
    } catch (error) {
      if (!current()) return;
      if (mounted) {
        showPhoneBanner(
          context,
          StaleAction.messageFor(error) ??
              (remove ? "Couldn't remove the file." : "Couldn't attach the file."),
        );
      }
    } finally {
      if (current()) setState(() => _acting = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final files = _files;
    final nextAfter = _nextAfter;
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _SavedBack(onBack: widget.onBack),
        if (files != null && files.isEmpty)
          const _SavedMessage(
            title: 'No saved files here',
            detail: 'Files you create or attach here are saved with this chat.',
          )
        else if (files != null)
          Flexible(
            child: ListView.builder(
              controller: _scroll,
              shrinkWrap: true,
              padding: EdgeInsets.zero,
              findChildIndexCallback: (key) =>
                  key is ValueKey<String> ? _rowIndices[key.value] : null,
              itemCount: files.length + (nextAfter == null ? 0 : 1),
              itemBuilder: (context, index) {
                if (index == files.length) {
                  return TextButton(
                    onPressed: _loading || _refreshPending || nextAfter == null
                        ? null
                        : () => _load(after: nextAfter),
                    child: const Text('Load more'),
                  );
                }
                final file = files[index];
                final id = file.file.id;
                return KeyedSubtree(
                  key: ValueKey(id),
                  child: Padding(
                    key: _rowKeys.putIfAbsent(id, GlobalKey.new),
                    padding: const EdgeInsets.symmetric(
                      horizontal: 12,
                      vertical: 8,
                    ),
                    child: Row(
                        children: [
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  file.file.name,
                                  style: TextStyle(
                                    color: colors.textPrimary,
                                    fontSize: 14.4,
                                  ),
                                ),
                                Text(
                                  '${file.kind} · ${file.sizeLabel}',
                                  style: TextStyle(
                                    color: colors.textMuted,
                                    fontSize: 12,
                                  ),
                                ),
                              ],
                            ),
                          ),
                          if (widget.onAttach != null)
                            IconButton(
                              tooltip: 'Attach',
                              onPressed: _acting
                                  ? null
                                  : () => unawaited(_act(file, remove: false)),
                              icon: const Icon(Icons.attach_file),
                            ),
                          if (widget.onRetire != null)
                            IconButton(
                              tooltip: 'Remove',
                              onPressed: _acting
                                  ? null
                                  : () => unawaited(_act(file, remove: true)),
                              icon: const Icon(Icons.delete_outline),
                            ),
                        ],
                    ),
                  ),
                );
              },
            ),
          ),
      ],
    );
  }
}

class _SavedBack extends StatelessWidget {
  const _SavedBack({required this.onBack});

  final VoidCallback onBack;

  @override
  Widget build(BuildContext context) => Align(
    alignment: Alignment.centerLeft,
    child: TextButton(
      key: const ValueKey('saved-back'),
      onPressed: onBack,
      style: TextButton.styleFrom(
        foregroundColor: KantoColors.of(context).textMuted,
        padding: const EdgeInsets.symmetric(horizontal: 8),
      ),
      child: const Text(
        '‹ Back',
        style: TextStyle(fontSize: 13.6, fontWeight: FontWeight.w400),
      ),
    ),
  );
}

class _SavedMessage extends StatelessWidget {
  const _SavedMessage({required this.title, this.detail});

  final String title;
  final String? detail;

  @override
  Widget build(BuildContext context) {
    final color = KantoColors.of(context).textMuted;
    return Padding(
      padding: const EdgeInsets.all(16),
      child: Column(
        children: [
          Text(title, style: TextStyle(color: color, fontSize: 13.6)),
          if (detail case final message?) ...[
            const SizedBox(height: 6),
            Text(
              message,
              textAlign: TextAlign.center,
              style: TextStyle(color: color, fontSize: 12.8),
            ),
          ],
        ],
      ),
    );
  }
}
