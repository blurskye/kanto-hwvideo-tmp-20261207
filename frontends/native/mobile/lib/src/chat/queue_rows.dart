import 'dart:async';

import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../icons.dart';
import '../phone_motion.dart';
import 'answer_quote.dart';
import 'chat_controller.dart';
import 'composer_choices.dart';

class QueueRows extends StatelessWidget {
  const QueueRows({
    super.key,
    required this.controller,
    required this.maxHeight,
    this.onEditRefused,
  });

  final ChatController controller;
  final double maxHeight;
  final VoidCallback? onEditRefused;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return ListenableBuilder(
      listenable: Listenable.merge([controller.queue, controller.status]),
      builder: (context, _) {
        final queue = controller.queue.value;
        final status = controller.status.value;
        if (queue.messages.isEmpty) return const SizedBox.shrink();
        return Semantics(
          label: 'Queued messages',
          container: true,
          child: Container(
            margin: const EdgeInsets.symmetric(horizontal: 16),
            padding: const EdgeInsets.fromLTRB(6, 4, 6, 4),
            constraints: BoxConstraints(maxHeight: maxHeight),
            decoration: BoxDecoration(
              color: colors.content,
              border: Border.all(color: colors.border),
              borderRadius: BorderRadius.circular(14.4),
            ),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Padding(
                  padding: const EdgeInsets.only(left: 8),
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(minHeight: 32),
                    child: Row(
                      children: [
                        Expanded(
                          child: Text(
                            '${queue.messages.length} ${queue.paused ? 'paused' : 'queued'}',
                            style: TextStyle(
                              color: colors.textMuted,
                              fontSize: 12,
                            ),
                          ),
                        ),
                        if (queue.paused)
                          _ResumeButton(
                            onPressed: status.running || queue.sending != null
                                ? null
                                : controller.resumeQueue,
                          ),
                      ],
                    ),
                  ),
                ),
                Flexible(
                  child: SingleChildScrollView(
                    child: Column(
                      children: [
                        for (final entry in queue.messages)
                          _QueueRow(
                            key: ValueKey(entry.id),
                            item: entry,
                            send:
                                status.loading ||
                                    status.sending ||
                                    queue.sending != null
                                ? null
                                : () => unawaited(
                                    controller.sendQueued(entry, sendNow: true),
                                  ),
                            remove: queue.sending == entry.id
                                ? null
                                : () => controller.removeQueued(entry),
                            beginEdit: queue.sending == entry.id
                                ? null
                                : () => controller.beginQueuedEdit(entry),
                            finishEdit: (text) {
                              if (!controller.finishQueuedEdit(entry, text)) {
                                onEditRefused?.call();
                              }
                            },
                            cancelEdit: () => controller.cancelQueuedEdit(entry),
                          ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}

class _QueueRow extends StatefulWidget {
  const _QueueRow({
    super.key,
    required this.item,
    this.send,
    this.remove,
    this.beginEdit,
    required this.finishEdit,
    required this.cancelEdit,
  });

  final QueuedMessage item;
  final VoidCallback? send;
  final VoidCallback? remove;
  final bool Function()? beginEdit;
  final ValueChanged<String> finishEdit;
  final VoidCallback cancelEdit;

  @override
  State<_QueueRow> createState() => _QueueRowState();
}

class _QueueRowState extends State<_QueueRow> {
  final _text = TextEditingController();
  bool _editing = false;

  @override
  void dispose() {
    if (_editing) widget.cancelEdit();
    _text.dispose();
    super.dispose();
  }

  void _finish() {
    if (!mounted || !_editing) return;
    setState(() => _editing = false);
    widget.finishEdit(_text.text);
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final message = QuotedMessage.parse(widget.item.text);
    final preview = message.text.trim().isNotEmpty
        ? message.text
        : message.quotes.isNotEmpty
        ? message.quotes.first.label
        : widget.item.files.map((file) => file.name).join(' · ');
    final style = TextStyle(color: colors.textSecondary, fontSize: 14);
    final shape = BorderRadius.circular(10.8);
    return SizedBox(
      height: 44,
      child: _editing
          ? Center(
              child: Focus(
                onFocusChange: (focused) {
                  if (!focused) _finish();
                },
                child: Semantics(
                  label: 'Edit queued message',
                  child: TextField(
                    autofocus: true,
                    controller: _text,
                    onSubmitted: (_) => _finish(),
                    textInputAction: TextInputAction.done,
                    style: TextStyle(color: colors.textPrimary, fontSize: 14),
                    decoration: InputDecoration(
                      isDense: true,
                      filled: true,
                      fillColor: colors.input,
                      contentPadding: const EdgeInsets.symmetric(
                        horizontal: 10,
                        vertical: 10,
                      ),
                      border: OutlineInputBorder(
                        borderRadius: shape,
                        borderSide: BorderSide(color: colors.border),
                      ),
                      focusedBorder: OutlineInputBorder(
                        borderRadius: shape,
                        borderSide: BorderSide(color: colors.border),
                      ),
                    ),
                  ),
                ),
              ),
            )
          : Row(
              spacing: 2,
              children: [
                Expanded(
                  child: Semantics(
                    label: 'Edit queued message',
                    button: true,
                    child: InkWell(
                      borderRadius: shape,
                      onTap: widget.beginEdit == null
                          ? null
                          : () {
                              if (!widget.beginEdit!()) return;
                              _text.text = widget.item.text;
                              setState(() => _editing = true);
                            },
                      hoverColor: colors.hover,
                      highlightColor: colors.selected,
                      child: Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 8),
                        child: Align(
                          alignment: Alignment.centerLeft,
                          child: Text(
                            preview,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: style,
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
                _action(
                  'Send now',
                  widget.send,
                  const WebIcon.send(size: 14),
                  colors,
                  fill: colors.raised,
                ),
                _action(
                  'Remove',
                  widget.remove,
                  const WebIcon.close(size: 14),
                  colors,
                ),
              ],
            ),
    );
  }

  /// A composer-style round action: a 32 circle in a 44 touch square.
  Widget _action(
    String label,
    VoidCallback? onTap,
    Widget icon,
    KantoColors colors, {
    Color? fill,
  }) => Semantics(
    label: label,
    button: true,
    enabled: onTap != null,
    child: InkWell(
      onTap: onTap,
      customBorder: const CircleBorder(),
      splashFactory: NoSplash.splashFactory,
      highlightColor: colors.hover,
      child: SizedBox.square(
        dimension: 44,
        child: Center(
          child: DecoratedBox(
            decoration: BoxDecoration(
              color: fill ?? Colors.transparent,
              shape: BoxShape.circle,
            ),
            child: SizedBox.square(
              dimension: 32,
              child: Center(
                child: DefaultTextStyle(
                  style: TextStyle(
                    color: onTap == null
                        ? colors.textMuted
                        : colors.textSecondary,
                  ),
                  child: icon,
                ),
              ),
            ),
          ),
        ),
      ),
    ),
  );
}

/// The paused queue's Resume: the composer's blue pill, grey while a run or
/// a send is in flight.
class _ResumeButton extends StatelessWidget {
  const _ResumeButton({required this.onPressed});

  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final enabled = onPressed != null;
    return Semantics(
      button: true,
      enabled: enabled,
      label: 'Resume',
      excludeSemantics: true,
      child: InkWell(
        onTap: onPressed,
        borderRadius: BorderRadius.circular(16),
        splashFactory: NoSplash.splashFactory,
        highlightColor: colors.hover,
        child: AnimatedContainer(
          duration: phoneMotionDuration(context, 120),
          height: 32,
          padding: const EdgeInsets.symmetric(horizontal: 14),
          alignment: Alignment.center,
          decoration: BoxDecoration(
            color: enabled ? colors.accent : colors.raised,
            borderRadius: BorderRadius.circular(16),
          ),
          child: Text(
            'Resume',
            style: TextStyle(
              color: enabled ? Colors.white : colors.textMuted,
              fontSize: 13,
              fontWeight: FontWeight.w500,
            ),
          ),
        ),
      ),
    );
  }
}
