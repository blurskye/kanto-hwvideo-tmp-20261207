import 'dart:async';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart';
import 'phone_confirm_sheet.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'phone_preferences.dart';
import 'prompt_stack.dart';
import 'settings_widgets.dart';

const _mediumEffort = api.EffortOption(key: 'medium', label: 'Medium');

/// The tools Read only allows, as on the web.
const _readOnlyTools = {
  'glob',
  'grep',
  'file_read',
  'read_attachment',
  'web_fetch',
};

/// What a new re-read file starts as, as in the backend's default.
const _defaultTail = api.AgentTailFile(path: 'tail.md', everyTurns: 10);

enum _ModelChoice { inherit, saved }

/// Typing saves this long after the last key, and on leaving the field.
const _typingPause = Duration(milliseconds: 600);

enum _Tools { all, readOnly, custom }

class AgentEditorPage extends StatefulWidget {
  const AgentEditorPage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.id,
  });
  final KantoBridge bridge;
  final String machineId;
  final String id;

  @override
  State<AgentEditorPage> createState() => _AgentEditorPageState();
}

class _AgentEditorPageState extends State<AgentEditorPage> {
  api.AgentEditor? _saved;
  final _editor = SettingsRead<api.AgentEditor>();
  api.PhoneModelSelection? _selection;
  StreamSubscription<void>? _modelUpdates;
  final _models = SettingsRead<List<api.ProviderModels>>();
  final _toolRules = SettingsRead<List<String>>();
  final _feedback = PhoneSettingsFeedback();
  int _resource = 0;
  Set<String>? _tools;
  _Tools _toolMode = _Tools.all;
  final _name = TextEditingController(),
      _description = TextEditingController(),
      _instructions = TextEditingController(),
      _tailPath = TextEditingController();
  bool _main = false, _subagent = true, _tailOn = false, _saving = false;

  /// An agent that exists saves as you go: a switch or picker at once, typing
  /// after a pause. A new agent is added with the button at the bottom.
  Timer? _typing;
  Timer? _savedFade;
  bool _savedShown = false, _saveAgain = false, _leaving = false;
  Future<void>? _inFlight;

  /// The machine's settings revision this page saves against. Its prompt
  /// stack saves move it on.
  int _revision = 0;
  String _provider = '', _model = '';
  api.EffortOption? _effort;

  bool get _creating => widget.id.isEmpty;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(AgentEditorPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId ||
        oldWidget.id != widget.id) {
      _resource++;
      _feedback.clear();
      _saved = null;
      _name.clear();
      _saving = false;
      _typing?.cancel();
      _savedShown = false;
      _models.cancel(clear: true);
      _toolRules.cancel(clear: true);
      _load();
    }
  }

  @override
  void dispose() {
    // Leaving the page keeps what was typed.
    if (!_creating && _dirty) unawaited(_autosave(leaving: true));
    _typing?.cancel();
    _savedFade?.cancel();
    _editor.cancel();
    _modelUpdates?.cancel();
    _models.cancel();
    _toolRules.cancel();
    _name.dispose();
    _description.dispose();
    _instructions.dispose();
    _tailPath.dispose();
    super.dispose();
  }

  void _load() {
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    final id = widget.id;
    _editor.load(() => bridge.loadAgentEditor(machineId, id), () {
      final value = _editor.value!;
      final tools = value.tools?.toSet();
      setState(() {
        _saved = value;
        _revision = value.revision;
        _name.text = value.name;
        _description.text = value.description;
        _instructions.text = value.instructions;
        _tailOn = value.tail != null;
        _tailPath.text = (value.tail ?? _defaultTail).path;
        _main = value.main;
        _subagent = value.subagent;
        _selection = value.modelSelection;
        _provider = value.provider;
        _model = value.model;
        _effort = null;
        _tools = tools;
        _toolMode = tools == null
            ? _Tools.all
            : tools.length == _readOnlyTools.length &&
                  tools.containsAll(_readOnlyTools)
            ? _Tools.readOnly
            : _Tools.custom;
      });
    });
    _modelUpdates?.cancel();
    _modelUpdates = bridge
        .watchProviderAccountChanges(
          machineId,
          () => _models.load(
            () async => (await bridge.modelMenu(machineId)).accounts,
            () => setState(() {}),
          ),
        )
        .listen((_) {});
    _toolRules.load(
      () async => (await bridge.toolRules(machineId)).tools,
      () => setState(() {}),
    );
  }

  /// A switch, picker or segment: an agent that exists saves it at once.
  void _editDraft(VoidCallback edit) {
    _feedback.clear();
    setState(edit);
    if (!_creating) unawaited(_autosave());
  }

  /// Typing: an agent that exists saves after a pause.
  void _typed() {
    _feedback.clear();
    setState(() {});
    if (_creating) return;
    _typing?.cancel();
    _typing = Timer(_typingPause, () => unawaited(_autosave()));
  }

  /// The page as it stands. A blank name keeps the saved one.
  api.AgentEditor _editorNow() {
    final saved = _saved!;
    return api.AgentEditor(
      revision: _revision,
      id: widget.id,
      name: _creating || _name.text.trim().isNotEmpty ? _name.text : saved.name,
      main: _main,
      subagent: _subagent,
      description: _description.text,
      provider: _provider,
      model: _model,
      thinking: _effort?.label ?? saved.thinking,
      instructions: _instructions.text,
      icon: saved.icon,
      tools: _tools?.toList(),
      modelSelection: _selection,
      tail: _tail,
    );
  }

  /// Saves what changed. A change made while a save runs is saved right
  /// after it, against the revision that save returned.
  Future<void> _autosave({bool leaving = false}) async {
    _typing?.cancel();
    if (_creating || _saved == null || _saving) return;
    if (_inFlight case final running?) {
      _saveAgain = true;
      return running;
    }
    if (!_dirty) return;
    final done = Completer<void>();
    _inFlight = done.future;
    try {
      do {
        _saveAgain = false;
        if (!_dirty) break;
        await _saveOnce(leaving: leaving);
        // Keeps going after the page closed: what was typed last still saves.
      } while (_saveAgain);
    } finally {
      _inFlight = null;
      done.complete();
    }
  }

  Future<void> _saveOnce({required bool leaving}) async {
    final resource = _resource;
    final finish = leaving || !mounted ? null : _feedback.begin(context);
    final sent = _editorNow();
    String? failure;
    try {
      final result = await widget.bridge.saveAgentEditor(
        widget.machineId,
        sent,
      );
      if (resource != _resource) return;
      _revision = result.revision;
      _saved = api.AgentEditor(
        revision: result.revision,
        id: sent.id,
        name: sent.name,
        main: sent.main,
        subagent: sent.subagent,
        description: sent.description,
        provider: sent.provider,
        model: sent.model,
        thinking: sent.thinking,
        instructions: sent.instructions,
        icon: sent.icon,
        tools: sent.tools,
        modelSelection: sent.modelSelection,
        tail: sent.tail,
      );
    } catch (_) {
      failure = "Couldn't save this agent.";
    }
    if (!mounted || resource != _resource) return;
    finish?.call(failure);
    if (failure != null) {
      setState(() {});
      return;
    }
    _savedFade?.cancel();
    setState(() => _savedShown = true);
    _savedFade = Timer(const Duration(milliseconds: 1600), () {
      if (mounted) setState(() => _savedShown = false);
    });
  }

  /// Back from an agent that exists: save what was typed, then go.
  Future<void> _leave() async {
    if (_leaving) return;
    _leaving = true;
    await _autosave();
    if (_inFlight case final running?) await running;
    if (mounted) Navigator.of(context).pop(true);
  }

  /// The file it re-reads with the reminder, keeping the saved interval.
  api.AgentTailFile? get _tail => _tailOn
      ? api.AgentTailFile(
          path: _tailPath.text.trim(),
          everyTurns: (_saved?.tail ?? _defaultTail).everyTurns,
        )
      : null;

  bool get _dirty {
    final saved = _saved;
    if (saved == null) return false;
    final tools = _tools;
    final savedTools = saved.tools?.toSet();
    return _name.text != saved.name ||
        _description.text != saved.description ||
        _instructions.text != saved.instructions ||
        _main != saved.main ||
        _subagent != saved.subagent ||
        _selection != saved.modelSelection ||
        _provider != saved.provider ||
        _model != saved.model ||
        (_effort != null && _effort!.label != saved.thinking) ||
        _tail != saved.tail ||
        (tools == null) != (savedTools == null) ||
        (tools != null &&
            savedTools != null &&
            (tools.length != savedTools.length ||
                !tools.containsAll(savedTools)));
  }

  Future<void> _close() async {
    if (_saving) return;
    if (!_creating) return _leave();
    if (_dirty) {
      final resource = _resource;
      final discard = await confirmPhoneAction(
        context: context,
        title: 'Discard this agent?',
        message: "It hasn't been added yet.",
        confirmLabel: 'Discard',
      );
      if (!discard || !mounted || resource != _resource) return;
    }
    if (mounted) Navigator.of(context).pop();
  }

  Future<void> _write(
    Future<void> Function() action, {
    bool saveFirst = true,
  }) async {
    if (_saving || _saved == null) return;
    final resource = _resource;
    // Save what was typed first, so a copy is of the page as it stands; a
    // delete only waits for a save already running.
    _typing?.cancel();
    if (!_creating && saveFirst) await _autosave();
    if (_inFlight case final running?) await running;
    if (!mounted || resource != _resource || _saving) return;
    final finish = _feedback.begin(context);
    if (!_creating && saveFirst && _dirty) {
      finish("Couldn't save this agent.");
      return;
    }
    setState(() => _saving = true);
    try {
      await action();
    } catch (_) {
      if (mounted && resource == _resource) {
        setState(() => _saving = false);
        finish("Couldn't save this agent.");
      }
      return;
    }
    if (mounted && resource == _resource) Navigator.of(context).pop(true);
  }

  /// Add agent, or Delete: both close the page when they go through.
  Future<void> _save({bool delete = false}) => _write(
    () => widget.bridge.saveAgentEditor(
      widget.machineId,
      _editorNow(),
      delete: delete,
    ),
    saveFirst: !delete,
  );

  Future<void> _duplicate() => _write(
    () => widget.bridge.duplicateAgent(widget.machineId, widget.id, _revision),
  );

  Future<void> _delete() async {
    final resource = _resource;
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Delete ${_saved!.name}?',
      message: 'Existing chats are not deleted.',
      confirmLabel: 'Delete',
    );
    if (confirmed && mounted && resource == _resource) {
      await _save(delete: true);
    }
  }

  void _chooseTools(_Tools mode) => _editDraft(() {
    _toolMode = mode;
    _tools = switch (mode) {
      _Tools.all => null,
      _Tools.readOnly => {..._readOnlyTools},
      _Tools.custom => _tools ?? _knownTools,
    };
  });

  /// Every tool the machine lists, and any saved name it no longer does.
  Set<String> get _knownTools => {
    ...?_toolRules.value,
    ...?_tools,
  };

  /// Re-read a file: a project file sent with the reminder prompt.
  List<Widget> _reread(bool editable) => [
    PhoneSettingsCard(
      iconRows: true,
      children: [
        SettingsSwitchRow(
          title: 'Re-read a file',
          note: 'A project file, sent with the reminder prompt',
          icon: 'file',
          value: _tailOn,
          onChanged: editable ? (v) => _editDraft(() => _tailOn = v) : null,
        ),
      ],
    ),
    if (_tailOn) ...[
      const SizedBox(height: 14.4),
      PhoneField(
        label: 'File',
        hint: 'A path in the project',
        child: TextField(
          controller: _tailPath,
          enabled: editable,
          onChanged: (_) => _typed(),
          style: const TextStyle(fontFamily: 'Phone Mono', fontSize: 13.5),
          decoration: const InputDecoration(hintText: 'tail.md'),
        ),
      ),
    ],
  ];

  Widget _section(String title, List<Widget> children) => PhoneSettingsSection(
    title: title,
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: children,
    ),
  );

  Widget _menu(KantoColors colors) {
    PopupMenuItem<VoidCallback> item(
      String label,
      String icon,
      VoidCallback run, {
      bool danger = false,
    }) => PopupMenuItem(
      value: run,
      child: Row(
        children: [
          MockIcon(
            icon,
            size: 16,
            color: danger ? colors.danger : colors.textSecondary,
          ),
          const SizedBox(width: 10),
          Text(
            label,
            style: TextStyle(
              color: danger ? colors.danger : colors.textPrimary,
              fontSize: 15,
            ),
          ),
        ],
      ),
    );
    return PopupMenuButton<VoidCallback>(
      tooltip: 'More actions',
      enabled: !_saving && _saved != null,
      icon: MockIcon('more', size: 18, color: colors.textSecondary),
      onSelected: (run) {
        _feedback.clear();
        run();
      },
      itemBuilder: (_) => [
        item('Duplicate', 'copy', _duplicate),
        item('Delete ${_saved?.name ?? ''}', 'trash', _delete, danger: true),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final modelChoices = {
      for (final account in _models.value ?? const <api.ProviderModels>[])
        for (final model in account.models)
          account.select(model): (account, model),
    };
    final selection = _selection;
    final savedThinking = _saved?.thinking ?? 'Default';
    final efforts = {
      for (final effort
          in modelChoices[selection]?.$2.efforts ?? const <api.EffortOption>[])
        if (effort.key != 'default') effort.label: effort,
    };
    final thinking =
        _effort ??
        (savedThinking.isEmpty || savedThinking == 'Default'
            ? (efforts['Medium'] ??
                  (efforts.isEmpty ? _mediumEffort : efforts.values.first))
            : efforts[savedThinking]) ??
        api.EffortOption(key: savedThinking, label: savedThinking);
    final Object modelValue =
        selection ??
        (_model.isEmpty && _provider.isEmpty
            ? _ModelChoice.inherit
            : _ModelChoice.saved);
    final roles = [if (_main) 'Chats', if (_subagent) 'Subagent'].join(' · ');
    final saved = _saved;
    final canAdd = !_saving && saved != null && _name.text.trim().isNotEmpty;
    final editable = !_saving;
    return PopScope(
      canPop: _creating
          ? !_saving && !_dirty
          : !_saving && !_dirty && _inFlight == null,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _close();
      },
      child: PhoneSettingsDetail(
        title: _creating ? 'New agent' : saved?.name ?? '',
        backTooltip: 'Back',
        surfaceColor: focusSettingsBackground(context),
        actions: [
          if (!_creating) ...[
            PhoneSavedMark(on: _savedShown),
            _menu(colors),
          ],
        ],
        footer: _creating
            ? PhoneSheetAction(
                label: _saving ? 'Adding…' : 'Add agent',
                onPressed: canAdd ? () => _save() : null,
              )
            : null,
        children: [
          if (saved != null) ...[
            // `.sk-hero`: the name, edited in place, and the roles under it.
            Padding(
              padding: const EdgeInsets.only(bottom: 19.8),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  TextField(
                    controller: _name,
                    enabled: editable,
                    onChanged: (_) => _typed(),
                    style: TextStyle(
                      color: colors.textPrimary,
                      fontSize: 18,
                      fontWeight: FontWeight.w600,
                      height: 1.4,
                    ),
                    decoration: InputDecoration(
                      hintText: _creating ? 'Name your agent' : 'Name',
                      hintStyle: TextStyle(
                        color: colors.textMuted,
                        fontSize: 18,
                        fontWeight: FontWeight.w600,
                      ),
                      border: InputBorder.none,
                      enabledBorder: InputBorder.none,
                      focusedBorder: InputBorder.none,
                      disabledBorder: InputBorder.none,
                      contentPadding: EdgeInsets.zero,
                      constraints: const BoxConstraints(minHeight: 30),
                    ),
                  ),
                  const SizedBox(height: 3.6),
                  Text(
                    roles.isEmpty ? 'Not in use' : roles,
                    style: TextStyle(color: colors.textMuted, fontSize: 11.7),
                  ),
                ],
              ),
            ),
            _section('Use', [
              PhoneSettingsCard(
                iconRows: true,
                children: [
                  SettingsSwitchRow(
                    title: 'Use in chats',
                    note: 'Pick it in the composer',
                    icon: 'chat',
                    value: _main,
                    onChanged: editable
                        ? (v) => _editDraft(() => _main = v)
                        : null,
                  ),
                  SettingsSwitchRow(
                    title: 'Use as a subagent',
                    note: 'Other agents can hand it work',
                    icon: 'users',
                    value: _subagent,
                    onChanged: editable
                        ? (v) => _editDraft(() => _subagent = v)
                        : null,
                  ),
                ],
              ),
            ]),
            if (_subagent)
              _section('When to use it', [
                TextField(
                  controller: _description,
                  onChanged: (_) => _typed(),
                  enabled: editable,
                  minLines: 3,
                  maxLines: 6,
                  style: TextStyle(color: colors.textPrimary, fontSize: 13.5),
                  decoration: const InputDecoration(
                    hintText:
                        'When other agents should hand it work, like '
                        '“Reviews code after a change”',
                  ),
                ),
              ]),
            _section('Model', [
              PhoneSettingsCard(
                iconRows: true,
                children: [
                  PhoneSettingsDropdown<Object>(
                    key: ValueKey(modelValue),
                    row: true,
                    title: 'Model',
                    icon: 'brain',
                    searchable: true,
                    initialValue: modelValue,
                    items: [
                      DropdownMenuItem(
                        value: _ModelChoice.inherit,
                        child: Text(
                          _subagent ? 'Inherit parent model' : "Chat's model",
                        ),
                      ),
                      if (modelValue != _ModelChoice.inherit &&
                          !modelChoices.containsKey(selection))
                        DropdownMenuItem(
                          value: modelValue,
                          enabled: false,
                          child: Text(
                            selection is api.PhoneModelSelection_PoolAlias
                                ? selection.aliasId
                                : 'Saved model',
                          ),
                        ),
                      for (final MapEntry(key: pin, value: (account, model))
                          in modelChoices.entries)
                        DropdownMenuItem(
                          value: pin,
                          child: Text(
                            model.label.trim().isEmpty
                                ? 'Saved model'
                                : '${model.label}, ${account.accountLabel}',
                            overflow: TextOverflow.ellipsis,
                          ),
                        ),
                    ],
                    onChanged: editable
                        ? (value) {
                            if (value == modelValue ||
                                (value != _ModelChoice.inherit &&
                                    value is! api.PhoneModelSelection_Direct)) {
                              return;
                            }
                            final direct =
                                value is api.PhoneModelSelection_Direct
                                ? value
                                : null;
                            _editDraft(() {
                              _selection = direct;
                              _provider = direct?.providerId ?? '';
                              _model = direct?.modelId ?? '';
                              _effort = null;
                            });
                          }
                        : null,
                  ),
                  PhoneSettingsDropdown<api.EffortOption>(
                    key: ValueKey((modelValue, thinking)),
                    row: true,
                    title: 'Effort',
                    icon: 'bolt',
                    initialValue: thinking,
                    items: [
                      for (final effort in {...efforts.values, thinking})
                        DropdownMenuItem(
                          value: effort,
                          child: Text(effort.label),
                        ),
                    ],
                    onChanged: editable
                        ? (value) => _editDraft(() => _effort = value)
                        : null,
                  ),
                ],
              ),
            ]),
            if (_creating)
              // The prompt stack needs the agent to exist; until it is added,
              // its own instructions are typed here.
              _section('Instructions', [
                TextField(
                  controller: _instructions,
                  onChanged: (_) => _typed(),
                  enabled: editable,
                  minLines: 6,
                  maxLines: 20,
                  style: TextStyle(color: colors.textPrimary, fontSize: 13.5),
                  decoration: const InputDecoration(
                    hintText: 'You review code. Report bugs first.',
                  ),
                ),
                const SizedBox(height: 10.8),
                ..._reread(editable),
              ])
            else
              Padding(
                padding: const EdgeInsets.only(bottom: 19.8),
                child: PromptStackSection(
                  bridge: widget.bridge,
                  machineId: widget.machineId,
                  owner: api.PhoneStackOwner.agent(id: widget.id),
                  ownerName: saved.name,
                  own: _instructions,
                  onOwnChanged: _typed,
                  onSaved: (before, after) {
                    if (_revision == before) _revision = after;
                  },
                  enabled: editable,
                  after: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: _reread(editable),
                  ),
                ),
              ),
            _section('Tools', [
              PhoneSettingsCard(
                iconRows: true,
                children: [
                  PhoneSegmentRow<_Tools>(
                    title: 'Can use',
                    icon: 'wrench',
                    value: _toolMode,
                    options: const [
                      (_Tools.all, 'All tools'),
                      (_Tools.readOnly, 'Read only'),
                      (_Tools.custom, 'Custom'),
                    ],
                    onChanged: editable ? _chooseTools : (_) {},
                  ),
                  if (_toolMode == _Tools.custom)
                    for (final tool in _knownTools)
                      SettingsSwitchRow(
                        title: tool,
                        value: _tools!.contains(tool),
                        onChanged: editable
                            ? (enabled) => _editDraft(() {
                                if (enabled) {
                                  _tools!.add(tool);
                                } else {
                                  _tools!.remove(tool);
                                }
                              })
                            : null,
                      ),
                ],
              ),
            ]),
          ],
        ],
      ),
    );
  }
}
