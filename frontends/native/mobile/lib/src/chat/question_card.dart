import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bot_avatar.dart';
import '../color_tokens.dart';
import '../icons.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'chat_controller.dart';
import 'composer.dart' show ComposerAnswer;

/// Who asks. A bot shows its face; an agent is its name only.
typedef QuestionAsker = ({String name, ({String seed, String picture})? bot});

/// The agent's question, tucked behind the composer. Answering happens in the
/// composer: typed text wins over the picked option, and its Answer sends.
class QuestionCard extends StatefulWidget {
  const QuestionCard({
    super.key,
    required this.controller,
    required this.question,
    required this.answer,
    required this.draft,
    required this.onDraftChanged,
    this.composerFocus,
    this.face,
  });

  final ChatController controller;
  final api.ChatRow_Question question;

  /// The composer's Answer, kept current here.
  final ComposerAnswer answer;

  /// The composer's text: a typed answer.
  final TextEditingController draft;

  /// Called after a sent answer clears [draft].
  final VoidCallback onDraftChanged;

  /// Focused when "Something else" is picked, to type it.
  final FocusNode? composerFocus;
  final QuestionAsker? face;

  @override
  State<QuestionCard> createState() => _QuestionCardState();
}

const _typeAnswer = 'Type your own answer';

class _QuestionCardState extends State<QuestionCard> {
  late final _selected = [for (final _ in prompts) <int>{}];
  late final _answers = [for (final _ in prompts) ''];
  final _otherSteps = <int>{};
  int _step = 0;
  bool _busy = false;
  bool _folded = false;
  String? _feedback;
  List<api.QuestionPrompt> get prompts => widget.question.prompts;
  api.QuestionPrompt? get _prompt => prompts.isEmpty ? null : prompts[_step];
  bool get _other => _otherSteps.contains(_step);

  @override
  void initState() {
    super.initState();
    widget.draft.addListener(_draftEdited);
    // The composer reads this as it builds; tell it after this frame.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _publish();
    });
  }

  @override
  void didUpdateWidget(QuestionCard oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.draft != widget.draft) {
      oldWidget.draft.removeListener(_draftEdited);
      widget.draft.addListener(_draftEdited);
    }
  }

  @override
  void dispose() {
    widget.draft.removeListener(_draftEdited);
    widget.answer.reset();
    super.dispose();
  }

  void _draftEdited() {
    if (!mounted) return;
    setState(() => _feedback = null);
    _publish();
  }

  /// Whether a typed answer counts for this step.
  bool _takesText(api.QuestionPrompt prompt) =>
      prompt.allowOther ||
      prompt.kind == api.PromptKind.text ||
      prompt.kind == api.PromptKind.number;

  bool _fits(api.QuestionPrompt prompt, String value) {
    final length = prompt.kind == api.PromptKind.text
        ? value.runes.length
        : utf8.encode(value).length;
    return length <= prompt.answerLimit;
  }

  /// Why the typed text can't be sent, or null when it can.
  String? _typedProblem(api.QuestionPrompt prompt, String typed) {
    if (!_fits(prompt, typed)) {
      return 'Use at most ${prompt.answerLimit} characters.';
    }
    if (prompt.kind == api.PromptKind.number &&
        double.tryParse(typed)?.isFinite != true) {
      return 'Enter a number.';
    }
    return null;
  }

  bool _canAnswer() {
    final prompt = _prompt;
    if (_busy || prompt == null) return false;
    final typed = widget.draft.text.trim();
    if (typed.isNotEmpty && _takesText(prompt)) {
      return _typedProblem(prompt, typed) == null;
    }
    if (_other || !_hasOptions(prompt)) return false;
    return prompt.kind == api.PromptKind.checkbox
        ? _answers[_step].isNotEmpty
        : _selected[_step].isNotEmpty;
  }

  bool _hasOptions(api.QuestionPrompt prompt) =>
      prompt.kind == api.PromptKind.checkbox || prompt.options.isNotEmpty;

  /// Tell the composer what Answer does now.
  void _publish() {
    final prompt = _prompt;
    final blankPicks =
        prompt != null && _hasOptions(prompt) && !_other;
    final hint = prompt != null && !_takesText(prompt)
        ? 'Choose an option above'
        : blankPicks
        ? 'Type your own answer, or leave this blank to use the selected option'
        : _typeAnswer;
    widget.answer.update(hint, _canAnswer() ? _answerNow : null);
  }

  void _answerNow() {
    final prompt = _prompt;
    if (!mounted || !_canAnswer() || prompt == null) return;
    final typed = widget.draft.text.trim();
    if (typed.isNotEmpty && _takesText(prompt)) {
      _selected[_step].clear();
      _answers[_step] = typed;
      _next(typed: true);
    } else {
      if (prompt.kind != api.PromptKind.checkbox) _answers[_step] = '';
      _next(typed: false);
    }
  }

  void _next({required bool typed}) {
    if (_step + 1 == prompts.length) {
      unawaited(_act(clearDraft: typed));
      return;
    }
    if (typed) _clearDraft();
    setState(() {
      _step++;
      _feedback = null;
    });
    _publish();
  }

  void _clearDraft() {
    widget.draft.clear();
    widget.onDraftChanged();
  }

  Future<void> _act({bool dismiss = false, bool clearDraft = false}) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _feedback = null;
    });
    _publish();
    final chat = widget.controller;
    final question = widget.question;
    try {
      if (dismiss) {
        final dismissed = await chat.bridge.dismissQuestion(
          chat.machineId,
          question.runId,
          question.questionId,
        );
        chat.closeQuestion(question, dismissed: dismissed);
      } else {
        await chat.answer(question.questionId, [
          for (final choices in _selected) choices.toList()..sort(),
        ], List.of(_answers));
        if (clearDraft && mounted) _clearDraft();
        chat.closeQuestion(question);
      }
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _busy = false;
        _feedback = dismiss
            ? "Couldn't dismiss the question."
            : "Couldn't send your answer.";
      });
      _publish();
    }
  }

  void _select(int index) {
    final prompt = _prompt;
    if (_busy || prompt == null) return;
    final checkbox = prompt.kind == api.PromptKind.checkbox;
    var other = false;
    setState(() {
      _folded = false;
      if (checkbox) {
        _answers[_step] = index == 0 ? 'yes' : 'no';
      } else if (index == prompt.options.length && prompt.allowOther) {
        _otherSteps.add(_step);
        _selected[_step].clear();
        other = true;
      } else if (index < prompt.options.length) {
        _otherSteps.remove(_step);
        final choices = _selected[_step];
        if (!prompt.multiSelect) choices.clear();
        if (!choices.remove(index)) choices.add(index);
        _answers[_step] = '';
      }
      _feedback = null;
    });
    _publish();
    if (other) widget.composerFocus?.requestFocus();
  }

  void _back() {
    if (_busy || _step == 0) return;
    setState(() {
      _step--;
      _feedback = null;
    });
    // A typed answer goes back into an empty composer.
    final previous = _answers[_step];
    if (previous.isNotEmpty &&
        _prompt?.kind != api.PromptKind.checkbox &&
        widget.draft.text.trim().isEmpty) {
      widget.draft.text = previous;
      widget.onDraftChanged();
    }
    _publish();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final face = widget.face;
    final name = face?.name ?? 'Agent';
    final prompt = _prompt;
    final checkbox = prompt?.kind == api.PromptKind.checkbox;
    final rowCount = prompt == null
        ? 0
        : checkbox
        ? 2
        : prompt.options.length + (prompt.allowOther ? 1 : 0);
    final typed = widget.draft.text.trim();
    final problem = prompt != null && typed.isNotEmpty && _takesText(prompt)
        ? _typedProblem(prompt, typed)
        : null;
    final feedback = _feedback ?? problem;

    return Focus(
      autofocus: rowCount > 0,
      onKeyEvent: (_, event) {
        if (event is! KeyDownEvent ||
            HardwareKeyboard.instance.isControlPressed ||
            HardwareKeyboard.instance.isAltPressed ||
            HardwareKeyboard.instance.isMetaPressed ||
            HardwareKeyboard.instance.isShiftPressed) {
          return KeyEventResult.ignored;
        }
        if (event.logicalKey == LogicalKeyboardKey.escape) {
          if (!_busy) unawaited(_act(dismiss: true));
          return KeyEventResult.handled;
        }
        if (event.logicalKey == LogicalKeyboardKey.enter) {
          if (_canAnswer()) {
            _answerNow();
          } else if (_other) {
            widget.composerFocus?.requestFocus();
          }
          return KeyEventResult.handled;
        }
        final digit = int.tryParse(event.character ?? '');
        if (digit != null && digit >= 1 && digit <= rowCount && digit <= 9) {
          _select(digit - 1);
          return KeyEventResult.handled;
        }
        return KeyEventResult.ignored;
      },
      child: Semantics(
        container: true,
        label: '$name asks',
        child: DecoratedBox(
          decoration: BoxDecoration(
            color: colors.content,
            border: Border.all(color: colors.border),
            borderRadius: BorderRadius.circular(14.4),
          ),
          child: Padding(
            // The bottom 14 sits behind the composer.
            padding: const EdgeInsets.fromLTRB(21, 14, 21, 28),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Row(
                  children: [
                    if (face?.bot case final bot?) ...[
                      BotAvatar(seed: bot.seed, picture: bot.picture, size: 22),
                      const SizedBox(width: 8),
                    ],
                    Expanded(
                      child: Text.rich(
                        TextSpan(
                          children: [
                            TextSpan(
                              text: name,
                              style: TextStyle(
                                color: colors.textSecondary,
                                fontWeight: FontWeight.w600,
                              ),
                            ),
                            TextSpan(
                              text: prompts.length > 1
                                  ? '  asks · ${_step + 1} of ${prompts.length}'
                                  : '  asks',
                            ),
                          ],
                        ),
                        style: TextStyle(color: colors.textMuted, fontSize: 11),
                        overflow: TextOverflow.ellipsis,
                        maxLines: 1,
                      ),
                    ),
                    if (_step > 0)
                      _tool(
                        context,
                        'Back',
                        Transform.rotate(
                          angle: math.pi / 2,
                          child: MockIcon('chevron', size: 14, color: colors.textMuted),
                        ),
                        _busy ? null : _back,
                        showLabel: true,
                      ),
                    if (rowCount > 0)
                      _tool(
                        context,
                        _folded ? 'Show options' : 'Hide options',
                        AnimatedRotation(
                          turns: _folded ? .5 : 0,
                          duration: phoneMotionDuration(context, 150),
                          child: MockIcon('chevron', size: 14, color: colors.textMuted),
                        ),
                        () => setState(() => _folded = !_folded),
                      ),
                    _tool(
                      context,
                      'Dismiss',
                      MockIcon('x', size: 14, color: colors.textMuted),
                      _busy ? null : () => unawaited(_act(dismiss: true)),
                    ),
                  ],
                ),
                if (prompt != null) ...[
                  Padding(
                    padding: const EdgeInsets.only(top: 4, right: 8, bottom: 10),
                    child: Text(
                      prompt.text,
                      style: TextStyle(
                        color: colors.textPrimary,
                        fontSize: 14,
                        height: 1.45,
                      ),
                    ),
                  ),
                  if (!_folded && rowCount > 0)
                    Semantics(
                      label: prompt.text,
                      container: true,
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        spacing: 2,
                        children: [
                          if (checkbox) ...[
                            _option(context, 'Yes', _answers[_step] == 'yes', () => _select(0)),
                            _option(context, 'No', _answers[_step] == 'no', () => _select(1)),
                          ] else ...[
                            for (var i = 0; i < prompt.options.length; i++)
                              _option(
                                context,
                                prompt.options[i],
                                _selected[_step].contains(i),
                                () => _select(i),
                                description: prompt.optionDescriptions[i],
                              ),
                            if (prompt.allowOther)
                              _option(
                                context,
                                'Something else',
                                _other,
                                () => _select(prompt.options.length),
                              ),
                          ],
                        ],
                      ),
                    ),
                ],
                if (feedback case final message?)
                  Padding(
                    padding: const EdgeInsets.only(top: 6, right: 8),
                    child: Semantics(
                      liveRegion: true,
                      child: Text(
                        message,
                        style: TextStyle(color: colors.textSecondary, fontSize: 12),
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  /// A header control: 44 high to touch, muted until pressed.
  Widget _tool(
    BuildContext context,
    String label,
    Widget icon,
    VoidCallback? onTap, {
    bool showLabel = false,
  }) {
    final colors = KantoColors.of(context);
    final control = Semantics(
      button: true,
      enabled: onTap != null,
      label: label,
      excludeSemantics: true,
      child: InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(6),
        highlightColor: colors.hover,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minWidth: 44, minHeight: 44),
          child: Padding(
            padding: EdgeInsets.symmetric(horizontal: showLabel ? 4 : 0),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              mainAxisAlignment: MainAxisAlignment.center,
              spacing: 4,
              children: [
                icon,
                if (showLabel)
                  Text(label, style: TextStyle(color: colors.textMuted, fontSize: 12)),
              ],
            ),
          ),
        ),
      ),
    );
    return showLabel ? control : Tooltip(message: label, child: control);
  }

  Widget _option(
    BuildContext context,
    String label,
    bool selected,
    VoidCallback onTap, {
    String description = '',
  }) {
    final colors = KantoColors.of(context);
    return Semantics(
      selected: selected,
      button: true,
      child: InkWell(
        onTap: _busy ? null : onTap,
        borderRadius: BorderRadius.circular(10),
        highlightColor: colors.hover,
        splashFactory: NoSplash.splashFactory,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 5),
            child: Row(
              spacing: 10,
              children: [
                Container(
                  width: 17,
                  height: 17,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: selected ? colors.accent : Colors.transparent,
                    border: Border.all(
                      color: selected ? colors.accent : colors.textMuted,
                      width: 1.5,
                    ),
                  ),
                  child: selected
                      ? const DecoratedBox(
                          decoration: BoxDecoration(color: Colors.white, shape: BoxShape.circle),
                          child: SizedBox.square(dimension: 6),
                        )
                      : null,
                ),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    spacing: 1,
                    children: [
                      Text(
                        label,
                        style: TextStyle(
                          color: colors.textPrimary,
                          fontSize: 14,
                          fontWeight: FontWeight.w400,
                          height: 20 / 14,
                        ),
                      ),
                      if (description.isNotEmpty)
                        Text(
                          description,
                          style: TextStyle(
                            color: colors.textMuted,
                            fontSize: 12,
                            fontWeight: FontWeight.w400,
                            height: 1.35,
                          ),
                        ),
                    ],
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

/// A single transcript line, with the lead kept visible before the detail.
class QuestionRow extends StatelessWidget {
  const QuestionRow({super.key, required this.question, this.agentName});

  final api.ChatRow_Question question;
  final String? agentName;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final (lead, icon, tint) = switch (question.status) {
      api.PhoneQuestionStatus.pending => (
        'Waiting for your answer',
        null,
        colors.accent,
      ),
      api.PhoneQuestionStatus.answered => (
        '',
        Icons.check,
        colors.success,
      ),
      api.PhoneQuestionStatus.dismissed => (
        'Dismissed',
        Icons.remove,
        colors.textMuted,
      ),
      api.PhoneQuestionStatus.stopped => (
        'Not answered',
        Icons.remove,
        colors.textMuted,
      ),
    };
    final detail = question.prompts.firstOrNull?.text ?? '';
    final answer = question.answers.join(' · ');
    final waiting = question.status == api.PhoneQuestionStatus.pending;
    final style = TextStyle(color: colors.textSecondary, fontSize: 12);
    return Semantics(
      liveRegion: true,
      child: ConstrainedBox(
        constraints: const BoxConstraints(minHeight: 28),
        child: Row(
          spacing: 6,
          children: [
            SizedBox(
              width: 14,
              child: icon == null
                  ? _QuestionLoader(color: tint)
                  : Icon(icon, size: 13, color: tint),
            ),
            Flexible(
              child: Text.rich(
                TextSpan(
                  children: [
                    if (waiting && agentName != null && agentName!.isNotEmpty)
                      TextSpan(
                        text: '$agentName  ',
                        style: TextStyle(
                          color: colors.textPrimary,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                    if (lead.isNotEmpty) TextSpan(text: lead),
                    if (lead.isNotEmpty && detail.isNotEmpty) const TextSpan(text: ' · '),
                    TextSpan(text: detail.replaceAll(RegExp(r'[\r\n]'), ' ')),
                    if (answer.isNotEmpty) ...[
                      const TextSpan(text: ' · '),
                      TextSpan(
                        text: answer.replaceAll(RegExp(r'[\r\n]'), ' '),
                        style: TextStyle(color: colors.textPrimary),
                      ),
                    ],
                  ],
                ),
                style: style,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _QuestionLoader extends StatefulWidget {
  const _QuestionLoader({required this.color});

  final Color color;

  @override
  State<_QuestionLoader> createState() => _QuestionLoaderState();
}

class _QuestionLoaderState extends State<_QuestionLoader>
    with SingleTickerProviderStateMixin {
  late final _turn = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 1200),
  );

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (phoneReducedMotion(context)) {
      _turn.reset();
    } else if (!_turn.isAnimating) {
      _turn.repeat();
    }
  }

  @override
  void dispose() {
    _turn.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => RotationTransition(
    turns: _turn,
    child: DefaultTextStyle(
      style: TextStyle(color: widget.color),
      child: const WebIcon.loaderArc(size: 13),
    ),
  );
}
