// One agent's or bot's prompt stack: the system prompt, sent once at the
// start, and the reminder prompt, sent every few turns, each in the order its
// blocks are dragged. After the mock's prompts/PhonePromptStack and
// prompts/PhonePromptPreview. Each change saves the whole stack at once.
import 'dart:async';

import 'package:flutter/material.dart';

import '../action_feedback.dart';
import '../bot_avatar.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_shell.dart';
import 'prompt_library.dart';
import 'prompts_page.dart' show openLibraryPrompt;
import 'settings_widgets.dart';

const _system = api.PhonePromptPart.system;
const _reminder = api.PhonePromptPart.reminder;
const _maxRemindEvery = 99;

typedef _Edit = api.PhonePromptStack Function(api.PhonePromptStack stack);

List<api.PhonePromptBlock> _partOf(
  List<api.PhonePromptBlock> blocks,
  api.PhonePromptPart part,
) => [
  for (final block in blocks)
    if (block.part_ == part) block,
];

api.PhonePromptBlock _block(
  api.PhonePromptBlock block, {
  api.PhonePromptPart? part,
  bool? on,
  api.PhoneBlockContent? content,
}) => api.PhonePromptBlock(
  id: block.id,
  part_: part ?? block.part_,
  on_: on ?? block.on_,
  content: content ?? block.content,
);

/// Moves a block to [index] within [part].
List<api.PhonePromptBlock> _moved(
  List<api.PhonePromptBlock> blocks,
  String id,
  api.PhonePromptPart part,
  int index,
) {
  final block = blocks.where((block) => block.id == id).firstOrNull;
  if (block == null) return blocks;
  final rest = [
    for (final other in blocks)
      if (other.id != id) other,
  ];
  final system = _partOf(rest, _system);
  final reminders = _partOf(rest, _reminder);
  final target = part == _system ? system : reminders;
  target.insert(index.clamp(0, target.length), _block(block, part: part));
  return [...system, ...reminders];
}

/// [block] at the end of its part.
List<api.PhonePromptBlock> _appended(
  List<api.PhonePromptBlock> blocks,
  api.PhonePromptBlock block,
) => _moved([...blocks, block], block.id, block.part_, blocks.length);

api.PhonePromptStack _withBlocks(
  api.PhonePromptStack stack,
  List<api.PhonePromptBlock> blocks, {
  int? remindEvery,
}) => api.PhonePromptStack(
  revision: stack.revision,
  ownerText: stack.ownerText,
  blocks: blocks,
  remindEvery: remindEvery ?? stack.remindEvery,
);

String _turns(int every) => every <= 1 ? 'turn' : '$every turns';

/// The instructions an agent or a bot sends, as a stack of blocks.
class PromptStackSection extends StatefulWidget {
  const PromptStackSection({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.owner,
    required this.ownerName,
    required this.own,
    required this.onOwnChanged,
    this.onOwnDone,
    this.onSaved,
    this.enabled = true,
    this.after,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.PhoneStackOwner owner;

  /// Who the stack belongs to, as its labels name it.
  final String ownerName;

  /// The owner's own instructions; its page saves them.
  final TextEditingController own;
  final VoidCallback onOwnChanged;

  /// Typing in the own instructions stopped.
  final VoidCallback? onOwnDone;

  /// A save moved the machine's settings from `before` to `after`.
  final void Function(int before, int after)? onSaved;
  final bool enabled;

  /// Under the reminder prompt: an agent's Re-read a file.
  final Widget? after;

  @override
  State<PromptStackSection> createState() => _PromptStackSectionState();
}

class _PromptStackSectionState extends State<PromptStackSection> {
  late PromptLibrary _library = _newLibrary();
  final _stack = ValueNotifier<api.PhonePromptStack?>(null);
  final _read = SettingsRead<api.PhonePromptStack>();
  final _feedback = PhoneSettingsFeedback();
  final _unsaved = <_Edit>[];
  StreamSubscription<api.MachineUpdate>? _updates;
  Future<void> _queue = Future.value();
  int _saving = 0;
  int _resource = 0;

  @override
  void initState() {
    super.initState();
    _start();
  }

  @override
  void didUpdateWidget(PromptStackSection oldWidget) {
    super.didUpdateWidget(oldWidget);
    _library.onSaved = widget.onSaved;
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId ||
        oldWidget.owner != widget.owner) {
      _resource++;
      _updates?.cancel();
      _read.cancel(clear: true);
      _unsaved.clear();
      _stack.value = null;
      _library.dispose();
      _library = _newLibrary();
      _start();
    }
  }

  @override
  void dispose() {
    _updates?.cancel();
    _read.cancel();
    _feedback.clear();
    _library.dispose();
    _stack.dispose();
    super.dispose();
  }

  PromptLibrary _newLibrary() =>
      PromptLibrary(bridge: widget.bridge, machineId: widget.machineId)
        ..onSaved = widget.onSaved
        ..start();

  void _start() {
    final machineId = widget.machineId;
    _updates = widget.bridge.watchMachine(machineId).listen((update) {
      if (update
          case api.MachineUpdate_DataChanged(
            machineId: final changed,
            :final domain,
          )
          when changed == machineId &&
              (domain == api.PhoneChangeDomain.configuration ||
                  domain == api.PhoneChangeDomain.all)) {
        unawaited(_reload());
      }
    }, onError: (Object _) {});
    unawaited(_reload());
  }

  Future<void> _reload() async {
    if (_saving > 0 || _unsaved.isNotEmpty) return;
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    final owner = widget.owner;
    await _read.load(() => bridge.promptStack(machineId, owner), () {
      final read = _read.value!;
      if (_unsaved.isEmpty &&
          read.revision >= (_stack.value?.revision ?? -1)) {
        _stack.value = read;
      }
    });
  }

  /// Applies [edit] here at once and saves the stack after any save before
  /// it. A save the machine refuses because settings changed elsewhere reads
  /// the stack again, makes the same edits to it, and tries once more.
  void _edit(_Edit edit) {
    final stack = _stack.value;
    if (!mounted || stack == null || !widget.enabled) return;
    _stack.value = edit(stack);
    _unsaved.add(edit);
    final finish = _feedback.begin(context);
    final resource = _resource;
    final run = _queue.then((_) => _send(resource));
    _queue = run.then((message) {
      if (message != null) finish(message);
    }, onError: (Object _) {});
  }

  api.PhonePromptStack _replay(api.PhonePromptStack base) =>
      _unsaved.fold(base, (stack, edit) => edit(stack));

  Future<String?> _send(int resource) async {
    if (_unsaved.isEmpty || !mounted || resource != _resource) return null;
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    final owner = widget.owner;
    _saving++;
    _read.cancel();
    var failed = false;
    try {
      for (var attempt = 0; ; attempt++) {
        final stack = _stack.value!;
        final sent = _unsaved.length;
        final result = await bridge.savePromptStack(
          machineId: machineId,
          revision: stack.revision,
          owner: owner,
          blocks: stack.blocks,
          remindEvery: stack.remindEvery,
        );
        if (!mounted || resource != _resource) return null;
        switch (result) {
          case api.PhoneStackSave_Saved(stack: final saved):
            widget.onSaved?.call(stack.revision, saved.revision);
            _unsaved.removeRange(0, sent);
            _stack.value = _replay(saved);
            return null;
          case api.PhoneStackSave_Changed():
            final fresh = await bridge.promptStack(machineId, owner);
            if (!mounted || resource != _resource) return null;
            if (attempt > 0) {
              _unsaved.clear();
              _stack.value = fresh;
              return StaleAction.prompts.message;
            }
            _stack.value = _replay(fresh);
        }
      }
    } catch (_) {
      if (!mounted || resource != _resource) return null;
      _unsaved.clear();
      failed = true;
      return PhoneSettingsFeedback.saveFailure;
    } finally {
      _saving--;
      // Shows what the machine has, since nothing here was saved.
      if (failed) unawaited(_reload());
    }
  }

  // Edits.

  void _setOn(String id, bool on) => _edit(
    (stack) => _withBlocks(stack, [
      for (final block in stack.blocks)
        block.id == id ? _block(block, on: on) : block,
    ]),
  );

  void _move(String id, api.PhonePromptPart part, int index) => _edit(
    (stack) => _withBlocks(stack, _moved(stack.blocks, id, part, index)),
  );

  /// Moving a block to the other part puts it at that part's end.
  void _sendAs(String id, api.PhonePromptPart part) => _edit((stack) {
    final block = stack.blocks.where((block) => block.id == id).firstOrNull;
    if (block == null || block.part_ == part) return stack;
    final end = _partOf(stack.blocks, part).length;
    return _withBlocks(stack, _moved(stack.blocks, id, part, end));
  });

  void _setContent(String id, api.PhoneBlockContent content) => _edit(
    (stack) => _withBlocks(stack, [
      for (final block in stack.blocks)
        block.id == id ? _block(block, content: content) : block,
    ]),
  );

  void _remove(String id) => _edit(
    (stack) => _withBlocks(stack, [
      for (final block in stack.blocks)
        if (block.id != id) block,
    ]),
  );

  void _add(api.PhonePromptBlock block) =>
      _edit((stack) => _withBlocks(stack, _appended(stack.blocks, block)));

  void _setRemindEvery(int every) =>
      _edit((stack) => _withBlocks(stack, stack.blocks, remindEvery: every));

  /// A library prompt at the end of [part]: linked, or a copy to edit here.
  void _addPrompt(
    api.LibraryPromptRow prompt,
    api.PhonePromptPart part,
    bool copy,
  ) => _add(
    api.PhonePromptBlock(
      id: newPromptId('b'),
      part_: part,
      on_: true,
      content: copy
          ? api.PhoneBlockContent.copy(promptId: prompt.id, body: prompt.body)
          : api.PhoneBlockContent.linked(promptId: prompt.id),
    ),
  );

  /// A new written block at the end of [part], opened to write in.
  void _write(api.PhonePromptPart part) {
    final block = api.PhonePromptBlock(
      id: newPromptId('b'),
      part_: part,
      on_: true,
      content: const api.PhoneBlockContent.text(name: 'New block', body: ''),
    );
    _add(block);
    unawaited(_openBlock(block.id));
  }

  /// Linked again: a copy edited here asks first, since its edits go.
  Future<void> _setMode(api.PhonePromptBlock block, bool linked) async {
    switch (block.content) {
      case api.PhoneBlockContent_Copy(:final promptId) when linked:
        if (_edited(block)) {
          final confirmed = await confirmPhoneAction(
            context: context,
            title: 'Use the library version?',
            message: 'The edits made here go.',
            confirmLabel: 'Use library version',
          );
          if (!confirmed || !mounted) return;
        }
        final linked = api.PhoneBlockContent.linked(promptId: promptId);
        _setContent(block.id, linked);
      case api.PhoneBlockContent_Linked(:final promptId) when !linked:
        _setContent(
          block.id,
          api.PhoneBlockContent.copy(
            promptId: promptId,
            body: _library.prompt(promptId)?.body ?? '',
          ),
        );
      default:
    }
  }

  Future<void> _delete(api.PhonePromptBlock block) async {
    if (block.content case api.PhoneBlockContent_Text(:final name, :final body)
        when body.trim().isNotEmpty) {
      final confirmed = await confirmPhoneAction(
        context: context,
        title: 'Delete ${name.trim().isEmpty ? 'this block' : name}?',
        message: 'Its words go with it.',
        confirmLabel: 'Delete',
      );
      if (!confirmed || !mounted) return;
    }
    _remove(block.id);
  }

  /// Written words become a library prompt, used here linked. The owner's
  /// own words move there: its block stays, empty, and the prompt goes where
  /// it was, so the words are sent once.
  Future<void> _saveToLibrary(api.PhonePromptBlock block) async {
    final view = _view(block);
    final own = block.content is api.PhoneBlockContent_Own;
    final label = own ? '${widget.ownerName} instructions' : view.title;
    final finish = _feedback.begin(context);
    final prompt = api.LibraryPromptRow(
      id: newPromptId('p'),
      name: label,
      part_: block.part_,
      body: view.body,
      everyone: const [],
    );
    final failure = await _library.save(prompt);
    if (!mounted) return;
    if (failure != null) {
      finish(failure);
      return;
    }
    final linked = api.PhoneBlockContent.linked(promptId: prompt.id);
    if (own) {
      final id = newPromptId('b');
      _edit((stack) {
        final at = _partOf(
          stack.blocks,
          block.part_,
        ).indexWhere((each) => each.id == block.id);
        final added = api.PhonePromptBlock(
          id: id,
          part_: block.part_,
          on_: block.on_,
          content: linked,
        );
        final blocks = [...stack.blocks, added];
        return _withBlocks(stack, _moved(blocks, id, block.part_, at));
      });
      widget.own.text = '';
      widget.onOwnChanged();
      widget.onOwnDone?.call();
    } else {
      _setContent(block.id, linked);
    }
    finish('$label is in your prompts now.');
  }

  /// Copies a block to another agent's or bot's stack: library blocks keep
  /// their link, written words arrive as a copy of the words.
  Future<void> _copyTo(String id, _Target target) async {
    final blocks = _stack.value?.blocks ?? const <api.PhonePromptBlock>[];
    final block = blocks.where((each) => each.id == id).firstOrNull;
    if (block == null) return;
    final view = _view(block);
    final from = widget.ownerName;
    final content = switch (block.content) {
      api.PhoneBlockContent_Linked() => block.content,
      api.PhoneBlockContent_Copy(:final promptId, :final body) =>
        api.PhoneBlockContent.copy(promptId: promptId, body: body, from: from),
      _ => api.PhoneBlockContent.text(
        name: view.title,
        body: view.body,
        from: from,
      ),
    };
    final copy = api.PhonePromptBlock(
      id: newPromptId('b'),
      part_: block.part_,
      on_: true,
      content: content,
    );
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    final finish = _feedback.begin(context);
    final run = _queue.then((_) async {
      _saving++;
      try {
        for (var attempt = 0; attempt < 2; attempt++) {
          final stack = await bridge.promptStack(machineId, target.owner);
          final result = await bridge.savePromptStack(
            machineId: machineId,
            revision: stack.revision,
            owner: target.owner,
            blocks: _appended(stack.blocks, copy),
            remindEvery: stack.remindEvery,
          );
          if (result case api.PhoneStackSave_Saved(stack: final saved)) {
            widget.onSaved?.call(stack.revision, saved.revision);
            return 'Copied to ${target.name}.';
          }
        }
        return StaleAction.prompts.message;
      } catch (_) {
        return "Couldn't copy it.";
      } finally {
        _saving--;
      }
    });
    _queue = run.then((message) {
      finish(message);
      unawaited(_reload());
    }, onError: (Object _) {});
  }

  // What a block shows.

  bool _edited(api.PhonePromptBlock block) => switch (block.content) {
    api.PhoneBlockContent_Copy(:final promptId, :final body) =>
      body != (_library.prompt(promptId)?.body ?? ''),
    _ => false,
  };

  /// A block's title, the line under it and its words.
  _BlockView _view(api.PhonePromptBlock block) {
    String line(String body, String from) => [
      promptFirstLine(body),
      from,
    ].where((part) => part.isNotEmpty).join(' · ');
    final name = widget.ownerName;
    switch (block.content) {
      case api.PhoneBlockContent_Own():
        final body = widget.own.text;
        return _BlockView(
          title: name,
          meta: promptFirstLine(body).ifEmpty('Only $name'),
          body: body,
        );
      case api.PhoneBlockContent_Text(
        name: final title,
        :final body,
        :final from,
      ):
        return _BlockView(
          title: title.trim().isEmpty ? 'Untitled' : title,
          meta: line(
            body,
            from == null ? '' : 'copied from $from',
          ).ifEmpty('Written here'),
          body: body,
        );
      case api.PhoneBlockContent_Linked(:final promptId):
        final prompt = _library.prompt(promptId);
        final body = prompt?.body ?? '';
        return _BlockView(
          title: prompt?.name ?? 'Removed prompt',
          meta: ['Linked', promptFirstLine(body)]
              .where((part) => part.isNotEmpty)
              .join(' · '),
          body: body,
        );
      case api.PhoneBlockContent_Copy(
        :final promptId,
        :final body,
        :final from,
      ):
        final edited = _edited(block);
        final note = from != null
            ? 'copy from $from'
            : edited
            ? 'edited for $name'
            : '';
        return _BlockView(
          title: _library.prompt(promptId)?.name ?? 'Removed prompt',
          meta: ['Copy', line(body, note)]
              .where((part) => part.isNotEmpty)
              .join(' · '),
          body: body,
        );
      case api.PhoneBlockContent_Inherited(:final promptId):
        final prompt = _library.prompt(promptId);
        final body = prompt?.body ?? '';
        return _BlockView(
          title: prompt?.name ?? 'Removed prompt',
          meta: promptFirstLine(body).ifEmpty('Nothing written yet'),
          body: body,
        );
    }
  }

  // Pages and sheets.

  void _openLibrary(String promptId) => unawaited(
    openLibraryPrompt(
      context,
      bridge: widget.bridge,
      machineId: widget.machineId,
      id: promptId,
    ),
  );

  Future<void> _openBlock(String id) async {
    await showPhoneSheet<void>(
      context: context,
      builder: (_) => _BlockSheet(section: this, id: id),
    );
    if (mounted) widget.onOwnDone?.call();
  }

  Future<void> _addMenu(api.PhonePromptPart part) async {
    final pick = await showPhoneSheet<String>(
      context: context,
      builder: (sheet) => SafeArea(
        top: false,
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 8),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              _SheetRow(
                icon: 'book',
                label: 'From library…',
                onTap: () => Navigator.of(sheet).pop('library'),
              ),
              _SheetRow(
                icon: 'edit',
                label: 'Write new',
                onTap: () => Navigator.of(sheet).pop('write'),
              ),
            ],
          ),
        ),
      ),
    );
    if (!mounted || pick == null) return;
    if (pick == 'write') {
      _write(part);
    } else {
      await showPhoneSheet<void>(
        context: context,
        builder: (_) => _PickSheet(section: this, part: part),
      );
    }
  }

  void _preview() {
    final route = phonePanelRoute(
      context,
      builder: (_) => _PromptPreviewPage(
        bridge: widget.bridge,
        machineId: widget.machineId,
        owner: widget.owner,
        ownerName: widget.ownerName,
      ),
    );
    unawaited(Navigator.of(context).push(route));
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_stack, _library, widget.own]),
    builder: (context, _) {
      final stack = _stack.value;
      return Padding(
        padding: const EdgeInsets.only(bottom: 26),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            _head(stack),
            if (stack != null) ...[
              for (final part in api.PhonePromptPart.values) ...[
                _partNote(part, stack),
                _partCard(stack, part),
              ],
            ],
            if (widget.after case final after?) ...[
              const SizedBox(height: 8),
              after,
            ],
          ],
        ),
      );
    },
  );

  Widget _head(api.PhonePromptStack? stack) {
    final colors = KantoColors.of(context);
    final on = stack?.blocks.where((block) => block.on_).length;
    return Padding(
      // On the section column, in the section heads' style.
      padding: const EdgeInsets.fromLTRB(0, 4, 0, 5.4),
      child: Row(
        children: [
          Expanded(
            child: Text.rich(
              TextSpan(
                text: 'Instructions',
                children: [if (on != null) TextSpan(text: '  $on on')],
              ),
              style: TextStyle(
                color: colors.textMuted,
                fontSize: 11.7,
                fontWeight: FontWeight.w600,
                height: 1.3,
              ),
            ),
          ),
          TextButton.icon(
            onPressed: stack == null ? null : _preview,
            icon: MockIcon('eye', size: 15, color: colors.textSecondary),
            label: const Text('Full prompt'),
          ),
        ],
      ),
    );
  }

  Widget _partNote(api.PhonePromptPart part, api.PhonePromptStack stack) {
    final colors = KantoColors.of(context);
    final style = TextStyle(color: colors.textMuted, fontSize: 11.7);
    return Padding(
      padding: EdgeInsets.fromLTRB(0, part == _system ? 0 : 12, 0, 6),
      child: part == _system
          ? Text('System prompt · sent once, at the start', style: style)
          : Row(
              children: [
                Flexible(
                  child: Text(
                    'Reminder prompt · sent every',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: style,
                  ),
                ),
                const SizedBox(width: 8),
                _Stepper(
                  value: stack.remindEvery,
                  enabled: widget.enabled,
                  onChanged: _setRemindEvery,
                ),
              ],
            ),
    );
  }

  Widget _partCard(api.PhonePromptStack stack, api.PhonePromptPart part) {
    final colors = KantoColors.of(context);
    final inPart = _partOf(stack.blocks, part);
    return PhoneSettingsCard(
      children: [
        if (inPart.isNotEmpty)
          ReorderableListView(
            shrinkWrap: true,
            physics: const NeverScrollableScrollPhysics(),
            buildDefaultDragHandles: widget.enabled,
            onReorder: (from, to) =>
                _move(inPart[from].id, part, to > from ? to - 1 : to),
            children: [
              for (final (index, block) in inPart.indexed)
                Column(
                  key: ValueKey(block.id),
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    if (index > 0)
                      Divider(height: 1, indent: 11, color: colors.border),
                    _row(block),
                  ],
                ),
            ],
          ),
        if (part == _reminder && inPart.isEmpty)
          const PhoneEmptyLine('No reminders yet'),
        PhoneAddRow(
          label: 'Add prompt',
          onTap: widget.enabled ? () => unawaited(_addMenu(part)) : null,
        ),
      ],
    );
  }

  Widget _row(api.PhonePromptBlock block) {
    final view = _view(block);
    return Opacity(
      opacity: block.on_ ? 1 : .5,
      child: PhoneSettingsTile(
        referenceStyle: true,
        title: view.title,
        subtitle: view.meta,
        minimumHeight: 60,
        onTap: () => unawaited(_openBlock(block.id)),
        trailing: MergeSemantics(
          child: Semantics(
            label: 'Send ${view.title}',
            child: PhoneSettingsSwitch(
              value: block.on_,
              onChanged: widget.enabled ? (on) => _setOn(block.id, on) : null,
            ),
          ),
        ),
      ),
    );
  }
}

class _BlockView {
  const _BlockView({
    required this.title,
    required this.meta,
    required this.body,
  });

  final String title;
  final String meta;
  final String body;
}

extension on String {
  String ifEmpty(String fallback) => isEmpty ? fallback : this;
}

/// A stack a block can be copied to.
class _Target {
  const _Target({required this.owner, required this.name, this.seed});

  final api.PhoneStackOwner owner;
  final String name;

  /// A bot's face.
  final String? seed;
}

/// − value +, for the turns between reminders.
class _Stepper extends StatelessWidget {
  const _Stepper({
    required this.value,
    required this.enabled,
    required this.onChanged,
  });

  final int value;
  final bool enabled;
  final ValueChanged<int> onChanged;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    Widget step(String icon, String label, int next) => IconButton(
      tooltip: label,
      visualDensity: VisualDensity.compact,
      onPressed: enabled && next >= 1 && next <= _maxRemindEvery
          ? () => onChanged(next)
          : null,
      icon: MockIcon(icon, size: 15, color: colors.textSecondary),
    );
    return Container(
      decoration: BoxDecoration(
        color: colors.raised,
        borderRadius: BorderRadius.circular(8),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          step('minus', 'Fewer turns between reminders', value - 1),
          Semantics(
            liveRegion: true,
            child: Text(
              _turns(value),
              style: TextStyle(color: colors.textPrimary, fontSize: 13),
            ),
          ),
          step('plus', 'More turns between reminders', value + 1),
        ],
      ),
    );
  }
}

/// A sheet's row: its icon and label.
class _SheetRow extends StatelessWidget {
  const _SheetRow({
    this.icon,
    required this.label,
    required this.onTap,
    this.danger = false,
    this.lead,
    this.end,
    this.hint,
  });

  final String? icon;
  final String label;
  final VoidCallback? onTap;
  final bool danger;

  /// In place of an icon: a bot's face.
  final Widget? lead;
  final Widget? end;
  final String? hint;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final color = danger ? colors.danger : colors.textPrimary;
    final mark =
        lead ??
        switch (icon) {
          final icon? => MockIcon(
            icon,
            size: 18,
            color: danger ? colors.danger : colors.textSecondary,
          ),
          null => null,
        };
    return InkWell(
      onTap: onTap,
      child: ConstrainedBox(
        constraints: const BoxConstraints(minHeight: 48),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
          child: Row(
            children: [
              if (mark != null) ...[mark, const SizedBox(width: 12)],
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      label,
                      style: TextStyle(
                        color: onTap == null ? colors.textMuted : color,
                        fontSize: 15,
                      ),
                    ),
                    if (hint case final hint? when hint.isNotEmpty)
                      Text(
                        hint,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(color: colors.textMuted, fontSize: 13),
                      ),
                  ],
                ),
              ),
              ?end,
            ],
          ),
        ),
      ),
    );
  }
}

/// A tall sheet: a title, then what scrolls under it.
class _TallSheet extends StatelessWidget {
  const _TallSheet({required this.children, this.header = const []});

  final List<Widget> header;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) => SafeArea(
    top: false,
    child: ConstrainedBox(
      constraints: BoxConstraints(
        maxHeight: MediaQuery.sizeOf(context).height * .85,
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ...header,
          Flexible(
            child: ListView(
              shrinkWrap: true,
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
              children: children,
            ),
          ),
        ],
      ),
    ),
  );
}

/// A block's sheet: its words (edited here when they're this stack's), Send
/// as, Linked or Copy, Send it, and its actions.
class _BlockSheet extends StatefulWidget {
  const _BlockSheet({required this.section, required this.id});

  final _PromptStackSectionState section;
  final String id;

  @override
  State<_BlockSheet> createState() => _BlockSheetState();
}

class _BlockSheetState extends State<_BlockSheet> {
  final _name = TextEditingController();
  final _body = TextEditingController();
  Timer? _pause;
  bool _filled = false;
  bool _closing = false;

  _PromptStackSectionState get _section => widget.section;

  @override
  void initState() {
    super.initState();
    final block = _block;
    if (block != null) _fill(block);
  }

  api.PhonePromptBlock? get _block => _section._stack.value?.blocks
      .where((block) => block.id == widget.id)
      .firstOrNull;

  @override
  void dispose() {
    _flush();
    _name.dispose();
    _body.dispose();
    super.dispose();
  }

  /// Saves what was typed in the block's name and words.
  void _flush() {
    _pause?.cancel();
    final block = _block;
    if (block == null || !_filled) return;
    switch (block.content) {
      case api.PhoneBlockContent_Text(:final name, :final body, :final from):
        final typed = _name.text.trim();
        final title = typed.isEmpty ? 'Untitled' : typed;
        if (title != name || _body.text != body) {
          _section._setContent(
            block.id,
            api.PhoneBlockContent.text(
              name: title,
              body: _body.text,
              from: from,
            ),
          );
        }
      case api.PhoneBlockContent_Copy(
        :final promptId,
        :final body,
        :final from,
      ):
        if (_body.text != body) {
          _section._setContent(
            block.id,
            api.PhoneBlockContent.copy(
              promptId: promptId,
              body: _body.text,
              from: from,
            ),
          );
        }
      default:
    }
  }

  void _typed(String _) {
    _pause?.cancel();
    _pause = Timer(const Duration(milliseconds: 600), _flush);
  }

  void _fill(api.PhonePromptBlock block) {
    if (_filled) return;
    _filled = true;
    switch (block.content) {
      case api.PhoneBlockContent_Text(:final name, :final body):
        _name.text = name;
        _body.text = body;
      case api.PhoneBlockContent_Copy(:final body):
        _body.text = body;
      default:
    }
  }

  void _close() {
    if (_closing) return;
    _closing = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) Navigator.of(context).pop();
    });
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([
      _section._stack,
      _section._library,
      _section.widget.own,
    ]),
    builder: (context, _) {
      final block = _block;
      // A block removed from its own sheet closes it.
      if (block == null) {
        _close();
        return const SizedBox.shrink();
      }
      return _sheet(context, block);
    },
  );

  Widget _sheet(BuildContext context, api.PhonePromptBlock block) {
    final colors = KantoColors.of(context);
    final section = _section;
    final view = section._view(block);
    final name = section.widget.ownerName;
    final enabled = section.widget.enabled;
    final hint = TextStyle(color: colors.textMuted, fontSize: 13);
    final heading = TextStyle(
      color: colors.textSecondary,
      fontSize: 13,
      fontWeight: FontWeight.w500,
    );
    Widget read(String body) => SelectableText(
      body.trim().isEmpty ? 'Nothing here yet.' : body,
      style: TextStyle(color: colors.textSecondary, fontSize: 15, height: 1.5),
    );
    Widget words(TextEditingController controller, String placeholder) =>
        TextField(
          controller: controller,
          enabled: enabled,
          minLines: 4,
          maxLines: 12,
          onChanged: _typed,
          decoration: InputDecoration(hintText: placeholder),
        );
    final content = block.content;
    final library = switch (content) {
      api.PhoneBlockContent_Linked(:final promptId) => promptId,
      api.PhoneBlockContent_Copy(:final promptId) => promptId,
      _ => null,
    };
    void run(VoidCallback action) {
      Navigator.of(context).pop();
      action();
    }

    return _TallSheet(
      header: [
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 16, 16, 14),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(view.title, style: Theme.of(context).textTheme.titleMedium),
              const SizedBox(height: 2),
              Text(view.meta, style: hint),
            ],
          ),
        ),
      ],
      children: [
        switch (content) {
          api.PhoneBlockContent_Own() => TextField(
            controller: section.widget.own,
            enabled: enabled,
            minLines: 4,
            maxLines: 12,
            onChanged: (_) => section.widget.onOwnChanged(),
            decoration: InputDecoration(
              hintText: 'What $name does and how it works.',
            ),
          ),
          api.PhoneBlockContent_Text() => Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              PhoneField(
                label: 'Name',
                child: TextField(
                  controller: _name,
                  enabled: enabled,
                  onChanged: _typed,
                ),
              ),
              const SizedBox(height: 14),
              words(_body, 'Write the words to send.'),
            ],
          ),
          api.PhoneBlockContent_Copy() => Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              words(_body, ''),
              const SizedBox(height: 8),
              Text(
                section._edited(block)
                    ? 'Edited for $name. The library version stays as it is.'
                    : 'A copy for $name. Edits stay here.',
                style: hint,
              ),
            ],
          ),
          api.PhoneBlockContent_Linked() => Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              read(view.body),
              const SizedBox(height: 8),
              Text(
                "Linked: edits in the library show up everywhere it's used.",
                style: hint,
              ),
            ],
          ),
          api.PhoneBlockContent_Inherited() => Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              read(view.body),
              const SizedBox(height: 8),
              Text(
                'Every agent and bot gets it. Edit it in Prompts.',
                style: hint,
              ),
            ],
          ),
        },
        const SizedBox(height: 18),
        Text('Send as', style: heading),
        const SizedBox(height: 6),
        PhoneSettingsChoices<api.PhonePromptPart>(
          value: block.part_,
          options: const [(_system, 'System prompt'), (_reminder, 'Reminder')],
          onChanged: (part) {
            if (enabled) section._sendAs(block.id, part);
          },
        ),
        if (library != null) ...[
          const SizedBox(height: 14),
          Text('From the library', style: heading),
          const SizedBox(height: 6),
          PhoneSettingsChoices<bool>(
            value: content is api.PhoneBlockContent_Linked,
            options: const [(true, 'Linked'), (false, 'Copy')],
            onChanged: (linked) {
              if (enabled) unawaited(section._setMode(block, linked));
            },
          ),
        ],
        const SizedBox(height: 14),
        PhoneSettingsCard(
          children: [
            PhoneSettingsTile(
              referenceStyle: true,
              title: 'Send it',
              trailing: MergeSemantics(
                child: Semantics(
                  label: 'Send ${view.title}',
                  child: PhoneSettingsSwitch(
                    value: block.on_,
                    onChanged: enabled
                        ? (on) => section._setOn(block.id, on)
                        : null,
                  ),
                ),
              ),
            ),
          ],
        ),
        const SizedBox(height: 10),
        ..._actions(block, content, library, run),
      ],
    );
  }

  List<Widget> _actions(
    api.PhonePromptBlock block,
    api.PhoneBlockContent content,
    String? library,
    void Function(VoidCallback) run,
  ) {
    final section = _section;
    final enabled = section.widget.enabled;
    final name = section.widget.ownerName;
    final colors = KantoColors.of(context);
    final copyTo = _SheetRow(
      icon: 'copy',
      label: 'Copy to…',
      end: MockIcon('right', size: 16, color: colors.textMuted),
      onTap: enabled
          ? () => run(
              () => unawaited(
                showPhoneSheet<void>(
                  context: section.context,
                  builder: (_) => _CopySheet(section: section, id: block.id),
                ),
              ),
            )
          : null,
    );
    final saveToLibrary = _SheetRow(
      icon: 'prompt',
      label: 'Save to library',
      onTap: enabled
          ? () => run(() => unawaited(section._saveToLibrary(block)))
          : null,
    );
    return switch (content) {
      api.PhoneBlockContent_Inherited(:final promptId) => [
        _SheetRow(
          icon: 'external',
          label: 'Edit in library',
          onTap: () => run(() => section._openLibrary(promptId)),
        ),
      ],
      api.PhoneBlockContent_Linked() || api.PhoneBlockContent_Copy() => [
        _SheetRow(
          icon: 'edit',
          label: content is api.PhoneBlockContent_Linked
              ? 'Edit in library'
              : 'Open in library',
          onTap: () => run(() => section._openLibrary(library!)),
        ),
        if (content is api.PhoneBlockContent_Copy &&
            section._library.prompt(library!) != null)
          _SheetRow(
            icon: 'link',
            label: 'Use the library version',
            onTap: enabled
                ? () => unawaited(section._setMode(block, true))
                : null,
          ),
        copyTo,
        _SheetRow(
          icon: 'trash',
          label: 'Remove from $name',
          danger: true,
          onTap: enabled ? () => run(() => section._remove(block.id)) : null,
        ),
      ],
      api.PhoneBlockContent_Text() => [
        saveToLibrary,
        copyTo,
        _SheetRow(
          icon: 'trash',
          label: 'Delete block',
          danger: true,
          onTap: enabled
              ? () => run(() => unawaited(section._delete(block)))
              : null,
        ),
      ],
      api.PhoneBlockContent_Own() => [saveToLibrary, copyTo],
    };
  }
}

/// "Add from library": every prompt by name; tap adds it linked, the copy
/// button adds a copy. A prompt every agent and bot gets isn't listed: the
/// stack has it already.
class _PickSheet extends StatefulWidget {
  const _PickSheet({required this.section, required this.part});

  final _PromptStackSectionState section;
  final api.PhonePromptPart part;

  @override
  State<_PickSheet> createState() => _PickSheetState();
}

class _PickSheetState extends State<_PickSheet> {
  String _query = '';

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([
      widget.section._stack,
      widget.section._library,
    ]),
    builder: (context, _) {
      final colors = KantoColors.of(context);
      final section = widget.section;
      final blocks =
          section._stack.value?.blocks ?? const <api.PhonePromptBlock>[];
      bool added(String id) => blocks.any(
        (block) => switch (block.content) {
          api.PhoneBlockContent_Linked(:final promptId) => promptId == id,
          api.PhoneBlockContent_Copy(:final promptId) => promptId == id,
          _ => false,
        },
      );
      final prompts =
          [
            for (final prompt
                in section._library.value?.prompts ??
                    const <api.LibraryPromptRow>[])
              if (prompt.everyone.isEmpty &&
                  '${prompt.name} ${promptFirstLine(prompt.body)}'
                      .toLowerCase()
                      .contains(_query))
                prompt,
          ]..sort(
            (a, b) => a.name.toLowerCase().compareTo(b.name.toLowerCase()),
          );
      void pick(api.LibraryPromptRow prompt, bool copy) {
        Navigator.of(context).pop();
        section._addPrompt(prompt, widget.part, copy);
      }

      return _TallSheet(
        header: [
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 16, 16, 10),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(
                  'Add from library',
                  style: Theme.of(context).textTheme.titleMedium,
                ),
                const SizedBox(height: 12),
                PhoneSearchField(
                  hint: 'Search prompts',
                  onChanged: (value) =>
                      setState(() => _query = value.trim().toLowerCase()),
                ),
                const SizedBox(height: 8),
                Text.rich(
                  TextSpan(
                    children: [
                      const TextSpan(text: 'Tap to add it linked. '),
                      WidgetSpan(
                        alignment: PlaceholderAlignment.middle,
                        child: MockIcon(
                          'copy',
                          size: 13,
                          color: colors.textMuted,
                        ),
                      ),
                      const TextSpan(text: ' adds a copy to edit here.'),
                    ],
                  ),
                  style: TextStyle(color: colors.textMuted, fontSize: 13),
                ),
              ],
            ),
          ),
        ],
        children: [
          if (prompts.isEmpty)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 12),
              child: Text(
                'Nothing matches',
                style: TextStyle(color: colors.textMuted, fontSize: 15),
              ),
            ),
          for (final prompt in prompts)
            Row(
              children: [
                Expanded(
                  child: _SheetRow(
                    label: prompt.name,
                    hint: promptFirstLine(prompt.body),
                    end: added(prompt.id)
                        ? Text(
                            'Added',
                            style: TextStyle(
                              color: colors.textMuted,
                              fontSize: 13,
                            ),
                          )
                        : null,
                    onTap: added(prompt.id) ? null : () => pick(prompt, false),
                  ),
                ),
                if (!added(prompt.id))
                  IconButton(
                    tooltip: 'Add ${prompt.name} as a copy',
                    onPressed: () => pick(prompt, true),
                    icon: MockIcon(
                      'copy',
                      size: 18,
                      color: colors.textSecondary,
                    ),
                  ),
              ],
            ),
        ],
      );
    },
  );
}

/// Copy to…: every agent and every bot but this one.
class _CopySheet extends StatefulWidget {
  const _CopySheet({required this.section, required this.id});

  final _PromptStackSectionState section;
  final String id;

  @override
  State<_CopySheet> createState() => _CopySheetState();
}

class _CopySheetState extends State<_CopySheet> {
  final _agents = SettingsRead<List<api.AgentChoice>>();
  final _bots = SettingsRead<List<api.BotInfo>>();
  String _query = '';

  @override
  void initState() {
    super.initState();
    final section = widget.section;
    final bridge = section.widget.bridge;
    final machineId = section.widget.machineId;
    _agents.load(() => bridge.agents(machineId), () => setState(() {}));
    _bots.load(() => bridge.listBots(machineId), () => setState(() {}));
  }

  @override
  void dispose() {
    _agents.cancel();
    _bots.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final section = widget.section;
    final owner = section.widget.owner;
    bool matches(String name) => name.toLowerCase().contains(_query);
    final groups = [
      (
        'Agents',
        [
          for (final agent in _agents.value ?? const <api.AgentChoice>[])
            if (matches(agent.name))
              _Target(
                owner: api.PhoneStackOwner.agent(id: agent.id),
                name: agent.name,
              ),
        ],
      ),
      (
        'Bots',
        [
          for (final bot in _bots.value ?? const <api.BotInfo>[])
            if (bot.id.isNotEmpty && matches(bot.name))
              _Target(
                owner: api.PhoneStackOwner.bot(id: bot.id),
                name: bot.name,
                seed: bot.avatarSeed,
              ),
        ],
      ),
    ];
    final shown = [
      for (final (group, targets) in groups)
        (group, [
          for (final target in targets)
            if (target.owner != owner) target,
        ]),
    ].where((group) => group.$2.isNotEmpty).toList();
    final ready = _agents.value != null && _bots.value != null;
    return _TallSheet(
      header: [
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 16, 16, 10),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(
                'Copy to…',
                style: Theme.of(context).textTheme.titleMedium,
              ),
              const SizedBox(height: 12),
              PhoneSearchField(
                hint: 'Search agents and bots',
                onChanged: (value) =>
                    setState(() => _query = value.trim().toLowerCase()),
              ),
            ],
          ),
        ),
      ],
      children: [
        if (ready && shown.isEmpty)
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 12),
            child: Text(
              'Nothing matches',
              style: TextStyle(color: colors.textMuted, fontSize: 15),
            ),
          ),
        for (final (group, targets) in shown) ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(0, 10, 0, 4),
            child: Text(
              group,
              style: TextStyle(
                color: colors.textMuted,
                fontSize: 11,
                fontWeight: FontWeight.w500,
              ),
            ),
          ),
          for (final target in targets)
            _SheetRow(
              lead: switch (target.seed) {
                final seed? => BotAvatar(seed: seed, size: 28),
                null => null,
              },
              label: target.name,
              onTap: () {
                Navigator.of(context).pop();
                unawaited(section._copyTo(widget.id, target));
              },
            ),
        ],
      ],
    );
  }
}

/// Full prompt: what the model gets, as the machine puts it together. The
/// system prompt is sent once at the start; the reminder prompt on the turns
/// it is due.
class _PromptPreviewPage extends StatefulWidget {
  const _PromptPreviewPage({
    required this.bridge,
    required this.machineId,
    required this.owner,
    required this.ownerName,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.PhoneStackOwner owner;
  final String ownerName;

  @override
  State<_PromptPreviewPage> createState() => _PromptPreviewPageState();
}

class _PromptPreviewPageState extends State<_PromptPreviewPage> {
  final _preview = SettingsRead<api.PhonePromptPreview>();
  var _part = _system;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    _preview.cancel();
    super.dispose();
  }

  Future<void> _load() => _preview.load(
    () => widget.bridge.previewPromptStack(widget.machineId, widget.owner),
    () => setState(() {}),
  );

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final preview = _preview.value;
    final text = preview == null
        ? ''
        : _part == _system
        ? preview.system
        : preview.reminder;
    final all = preview == null
        ? ''
        : [preview.system, preview.reminder]
              .where((part) => part.trim().isNotEmpty)
              .join('\n\n');
    final tokens = (all.trim().length / 4).ceil();
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: 'Full prompt',
      surfaceColor: focusSettingsBackground(context),
      onRefresh: _load,
      children: [
        PhoneSettingsChoices<api.PhonePromptPart>(
          value: _part,
          options: const [
            (_system, 'System prompt'),
            (_reminder, 'Reminder prompt'),
          ],
          onChanged: (part) => setState(() => _part = part),
        ),
        if (preview != null) ...[
          const SizedBox(height: 10),
          Text(
            '${widget.ownerName} · about $tokens tokens',
            style: TextStyle(color: colors.textMuted, fontSize: 13),
          ),
          const SizedBox(height: 12),
          PhoneSettingsCard(
            children: [
              Padding(
                padding: const EdgeInsets.all(14),
                child: text.trim().isEmpty
                    ? Text(
                        _part == _system
                            ? 'Nothing is sent at the start.'
                            : 'No reminders.',
                        style: TextStyle(color: colors.textMuted, fontSize: 15),
                      )
                    : SelectableText(
                        text,
                        style: TextStyle(
                          color: colors.textPrimary,
                          fontSize: 14,
                          height: 1.5,
                        ),
                      ),
              ),
            ],
          ),
        ],
      ],
    );
  }
}
