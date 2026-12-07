import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../rust/api.dart' as api;
import '../sidebar/sidebar_parts.dart' show RunningSpinner, WorkEnd, WorkMark;

class SubagentBar extends StatefulWidget {
  const SubagentBar({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.ownerChatId,
    required this.viewingChatId,
    required this.viewingName,
    required this.onMain,
    required this.onPick,
  });

  final KantoBridge bridge;
  final String machineId;
  final int ownerChatId;
  final int? viewingChatId;
  final String viewingName;
  final VoidCallback onMain;
  final ValueChanged<api.PhoneBarAgent> onPick;

  @override
  State<SubagentBar> createState() => _SubagentBarState();
}

class _SubagentBarState extends State<SubagentBar> {
  final _anchor = GlobalKey();
  api.PhoneSubagentBar? _bar;
  StreamSubscription<api.MachineUpdate>? _updates;
  int _read = 0;
  bool _open = false;

  @override
  void initState() {
    super.initState();
    _updates = widget.bridge.watchMachine(widget.machineId).listen((event) {
      if (event is api.MachineUpdate_WorkersChanged &&
              event.chatId == widget.ownerChatId ||
          event is api.MachineUpdate_DataChanged &&
              event.machineId == widget.machineId &&
              event.domain == api.PhoneChangeDomain.all) {
        unawaited(_load());
      }
    }, onError: (Object _) {});
    unawaited(_load());
  }

  Future<void> _load() async {
    final read = ++_read;
    try {
      final bar = await widget.bridge.phoneSubagentBar(
        widget.machineId,
        widget.ownerChatId,
        widget.viewingChatId,
      );
      if (!mounted || read != _read) return;
      setState(() => _bar = bar);
    } catch (_) {
      // Keep the current bar until the next push.
    }
  }

  @override
  void dispose() {
    unawaited(_updates?.cancel());
    super.dispose();
  }

  /// Agents are names only: a row leads with how its work is going.
  Widget _mark(api.PhoneBarAgent agent) => SizedBox(
    width: 20,
    child: Center(child: WorkMark(end: agent.live ? null : WorkEnd.done)),
  );

  Future<void> _switch(List<api.PhoneBarAgent> agents) async {
    if (_open) return;
    final anchor = _anchor.currentContext?.findRenderObject() as RenderBox?;
    final overlay = Navigator.of(context, rootNavigator: true)
        .overlay?.context.findRenderObject() as RenderBox?;
    if (anchor == null || overlay == null) return;
    final start = anchor.localToGlobal(Offset.zero, ancestor: overlay);
    final padding = MediaQuery.paddingOf(context);
    final height = math.min(320.0, start.dy - padding.top - 6);
    if (height < 44) return;
    final colors = KantoColors.of(context);
    setState(() => _open = true);
    final pick = await showGeneralDialog<(api.PhoneBarAgent?,)>(
      context: context,
      barrierDismissible: true,
      barrierLabel: MaterialLocalizations.of(context).modalBarrierDismissLabel,
      barrierColor: Colors.transparent,
      transitionDuration: Duration.zero,
      pageBuilder: (context, _, _) => Stack(
        children: [
          Positioned(
            left: start.dx,
            bottom: overlay.size.height - start.dy + 6,
            width: math.min(340.0, anchor.size.width),
            child: ConstrainedBox(
              constraints: BoxConstraints(maxHeight: height),
              child: Material(
                color: colors.raised,
                elevation: 6,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(12),
                  side: BorderSide(color: colors.border),
                ),
                clipBehavior: Clip.antiAlias,
                child: Semantics(
                  label: 'Switch chat',
                  container: true,
                  child: ListView(
                    padding: const EdgeInsets.all(5),
                    shrinkWrap: true,
                    children: [
                      _menuRow(context, colors, null),
                      for (final agent in agents)
                        _menuRow(context, colors, agent),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    );
    if (!mounted) return;
    setState(() => _open = false);
    if (pick == null) return;
    final agent = pick.$1;
    if (agent == null) {
      if (widget.viewingChatId != null) widget.onMain();
    } else {
      widget.onPick(agent);
    }
  }

  Widget _menuRow(BuildContext context, KantoColors colors, api.PhoneBarAgent? agent) {
    final selected = agent?.chatId == widget.viewingChatId;
    return Semantics(
      selected: selected,
      child: TextButton(
        onPressed: () => Navigator.of(context).pop((agent,)),
        style: TextButton.styleFrom(
          minimumSize: const Size(0, 44),
          alignment: Alignment.centerLeft,
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
          backgroundColor: selected ? colors.selected : null,
          foregroundColor: colors.textPrimary,
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(8)),
        ),
        child: Row(
          spacing: 10,
          children: [
            if (agent == null)
              const SizedBox(width: 20, child: Icon(Icons.chat_bubble_outline, size: 14))
            else
              _mark(agent),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(agent?.name ?? 'Main chat', maxLines: 1, overflow: TextOverflow.ellipsis),
                  if (agent != null && agent.task.isNotEmpty)
                    Text(
                      agent.task,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(fontSize: 11, color: colors.textMuted),
                    ),
                ],
              ),
            ),
            if (agent != null && !agent.live)
              Text('Done', style: TextStyle(fontSize: 11, color: colors.textMuted)),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final viewing = widget.viewingChatId != null;
    final agents = _bar?.agents ?? const <api.PhoneBarAgent>[];
    if (agents.isEmpty && !viewing) return const SizedBox.shrink();
    final label = viewing && (_bar == null || !_bar!.label.startsWith('Talking to '))
        ? 'Talking to ${widget.viewingName}'
        : _bar!.label;
    final buttonStyle = TextButton.styleFrom(
      foregroundColor: colors.textSecondary,
      minimumSize: const Size(0, 44),
      padding: const EdgeInsets.symmetric(horizontal: 8),
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(6)),
    );
    return Padding(
      padding: const EdgeInsets.fromLTRB(20, 0, 20, 6),
      child: Align(
        alignment: Alignment.centerLeft,
        child: Row(
          key: _anchor,
          children: [
            Flexible(
              child: Semantics(
                expanded: _open,
                child: TextButton(
                  onPressed: () => unawaited(_switch(agents)),
                  style: buttonStyle,
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    spacing: 7,
                    children: [
                      if (agents.any((agent) => agent.live))
                        const RunningSpinner(),
                      Flexible(
                        child: Text(
                          label,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: const TextStyle(fontSize: 12),
                        ),
                      ),
                      const Icon(Icons.keyboard_arrow_down, size: 14),
                    ],
                  ),
                ),
              ),
            ),
            if (viewing)
              TextButton.icon(
                onPressed: widget.onMain,
                style: buttonStyle,
                icon: const Icon(Icons.arrow_back, size: 14),
                label: const Text('Main chat'),
              ),
          ],
        ),
      ),
    );
  }
}
