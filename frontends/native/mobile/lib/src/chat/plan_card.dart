import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';

import '../color_tokens.dart';
import '../icons.dart';
import '../settings/phone_preferences.dart';
import 'chat_controller.dart' show PlanStage;
import 'message_views.dart' show answerStyleSheet;

/// A proposed plan as its own document, as on the web: a header with Copy,
/// the plan, and while it waits for approval, Execute plan.
class PlanCard extends StatelessWidget {
  const PlanCard({
    super.key,
    required this.text,
    required this.stage,
    this.onExecute,
    this.offlineMachine,
  });

  final String text;
  final PlanStage stage;

  /// The machine's name while the link to it is down; the plan waits for it.
  final String? offlineMachine;

  /// Starts the plan. Null while it can't start, such as during a send.
  final VoidCallback? onExecute;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final copyAllowed =
        PhonePreferencesScope.maybeOf(context)?.value?.clipboardCopy ?? true;
    final line = BorderSide(color: colors.border);
    return Semantics(
      container: true,
      label: 'Implementation plan',
      child: Container(
        clipBehavior: Clip.antiAlias,
        decoration: BoxDecoration(
          color: colors.content,
          border: Border.fromBorderSide(line),
          borderRadius: BorderRadius.circular(14),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Container(
              constraints: const BoxConstraints(minHeight: 48),
              padding: const EdgeInsets.fromLTRB(14, 4, 4, 4),
              decoration: BoxDecoration(
                color: colors.panel,
                border: Border(bottom: line),
              ),
              child: Row(
                children: [
                  Container(
                    width: 28,
                    height: 28,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(
                      color: colors.content,
                      border: Border.fromBorderSide(line),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: DefaultTextStyle.merge(
                      style: TextStyle(color: colors.textSecondary),
                      child: const WebIcon.fileText(),
                    ),
                  ),
                  const SizedBox(width: 12),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'Implementation plan',
                          style: TextStyle(
                            color: colors.textPrimary,
                            fontSize: 13,
                            height: 20 / 13,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                        Text(
                          switch (stage) {
                            PlanStage.drafting => 'Preparing a read-only plan',
                            PlanStage.ready => 'Ready for your review',
                            PlanStage.saved => 'Saved plan',
                          },
                          style: TextStyle(
                            color: colors.textMuted,
                            fontSize: 11,
                            height: 16 / 11,
                          ),
                        ),
                      ],
                    ),
                  ),
                  if (copyAllowed) _PlanCopy(text: text),
                ],
              ),
            ),
            Padding(
              padding: const EdgeInsets.all(16),
              child: MarkdownBody(
                data: text,
                selectable: true,
                styleSheet: answerStyleSheet(context),
              ),
            ),
            if (stage == PlanStage.ready)
              Container(
                padding: const EdgeInsets.fromLTRB(16, 12, 16, 12),
                decoration: BoxDecoration(
                  color: colors.panel,
                  border: Border(top: line),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    // Said aloud when the machine goes offline, as a status.
                    Semantics(
                      liveRegion: offlineMachine != null,
                      child: Text(
                        offlineMachine == null
                            ? 'Approve this plan to start implementation and '
                                  'verification.'
                            : '$offlineMachine is offline. Execute it once it '
                                  'is back.',
                        style: TextStyle(
                          color: colors.textSecondary,
                          fontSize: 12,
                          height: 20 / 12,
                        ),
                      ),
                    ),
                    const SizedBox(height: 12),
                    FilledButton.icon(
                      onPressed: offlineMachine == null ? onExecute : null,
                      iconAlignment: IconAlignment.end,
                      icon: const WebIcon.arrowUpRight(),
                      label: const Text('Execute plan'),
                    ),
                  ],
                ),
              ),
          ],
        ),
      ),
    );
  }
}

class _PlanCopy extends StatefulWidget {
  const _PlanCopy({required this.text});

  final String text;

  @override
  State<_PlanCopy> createState() => _PlanCopyState();
}

class _PlanCopyState extends State<_PlanCopy> {
  bool _copied = false;
  Timer? _timer;

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  Future<void> _copy() async {
    try {
      await Clipboard.setData(ClipboardData(text: widget.text));
    } on PlatformException {
      return;
    }
    if (!mounted) return;
    setState(() => _copied = true);
    _timer?.cancel();
    _timer = Timer(const Duration(milliseconds: 1600), () {
      if (mounted) setState(() => _copied = false);
    });
  }

  @override
  Widget build(BuildContext context) {
    return IconButton(
      tooltip: _copied ? 'Plan copied' : 'Copy plan',
      onPressed: _copy,
      icon: DefaultTextStyle.merge(
        style: TextStyle(color: KantoColors.of(context).textSecondary),
        child: _copied
            ? const WebIcon.check(size: 17)
            : const WebIcon.copy(size: 17),
      ),
    );
  }
}
