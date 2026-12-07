import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../action_feedback.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../device_shortcuts.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_banner.dart';
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_confirm_sheet.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'settings_widgets.dart';

const _groups = <String, List<String>>{
  'General': [
    'app.commands.open',
    'app.chat.new',
    'app.sidebar.toggle',
    'app.settings.open',
    'app.shortcuts.show',
  ],
  'Navigation': ['app.surface.close', 'app.chat.search', 'app.project.search'],
  'Chat': [
    'app.run.stop',
    'app.composer.focus',
    'app.runtime.model.select',
    'app.runtime.mainAgent.select',
    'app.runtime.thinking.select',
  ],
  'Transcript': [
    toolExpansionShortcutId,
    'app.reasoning.toggle',
    'app.message.copyLastFinal',
  ],
};

String shortcutTitle(Map<String, dynamic> row) => switch (row['id']) {
  'app.commands.open' => 'All commands',
  'app.sidebar.toggle' => 'Sidebar',
  'app.settings.open' => 'Settings',
  'app.shortcuts.show' => 'All shortcuts',
  _ => row['title'] as String,
};

class ShortcutsPage extends StatefulWidget {
  const ShortcutsPage({super.key, required this.bridge});
  final KantoBridge bridge;
  @override
  State<ShortcutsPage> createState() => _ShortcutsPageState();
}

class _ShortcutsPageState extends State<ShortcutsPage> {
  Map<String, dynamic>? _page;
  String _query = '';
  bool _busy = false;
  bool _readFailed = false;
  int _request = 0;
  Timer? _retry;

  @override
  void initState() {
    super.initState();
    unawaited(_load(widget.bridge, _request));
  }

  @override
  void didUpdateWidget(ShortcutsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.bridge, widget.bridge)) {
      _retry?.cancel();
      _page = null;
      _busy = false;
      _readFailed = false;
      unawaited(_load(widget.bridge, ++_request));
    }
  }

  @override
  void dispose() {
    _retry?.cancel();
    super.dispose();
  }

  bool _current(KantoBridge bridge, int request) =>
      mounted && identical(bridge, widget.bridge) && request == _request;

  // These bindings belong to the device, not the selected machine.
  Future<void> _load(KantoBridge bridge, int request, [int delay = 1]) async {
    try {
      final shortcuts = DeviceShortcuts.of(bridge);
      await shortcuts.load();
      if (_current(bridge, request)) {
        setState(() {
          _page = shortcuts.value;
          _busy = false;
          _readFailed = false;
        });
      }
    } catch (_) {
      if (_current(bridge, request)) {
        setState(() {
          _busy = false;
          _readFailed = true;
        });
        _retry = Timer(Duration(seconds: delay), () {
          unawaited(_load(bridge, request, delay < 16 ? delay * 2 : 30));
        });
      }
    }
  }

  Future<void> _save(KantoBridge bridge, Map<String, dynamic> overrides) async {
    if (!mounted || !identical(bridge, widget.bridge) || _busy) {
      throw StaleAction.shortcuts;
    }
    final request = ++_request;
    _retry?.cancel();
    setState(() => _busy = true);
    var readingBack = false;
    try {
      final shortcuts = DeviceShortcuts.of(bridge);
      final decoded = await shortcuts.save(jsonEncode(overrides));
      if (!_current(bridge, request)) return;
      if (decoded) {
        setState(() {
          _page = shortcuts.value;
          _readFailed = false;
        });
      } else {
        readingBack = true;
        unawaited(_load(bridge, request));
      }
    } finally {
      if (!readingBack && _current(bridge, request)) {
        setState(() => _busy = false);
        if (_readFailed) unawaited(_load(bridge, request));
      }
    }
  }

  List<Map<String, dynamic>> get _rows =>
      (_page?['rows'] as List? ?? []).cast<Map<String, dynamic>>();

  bool _editable(Map<String, dynamic> row) =>
      row['id'] == toolExpansionShortcutId && row['editable'] == true;

  // Every row opens its sheet; only the ones this device can change edit.
  Future<void> _edit(Map<String, dynamic> row, {bool add = false}) async {
    final bridge = widget.bridge;
    final overrides = Map<String, dynamic>.from(_page!['overrides'] as Map);
    await showGrabberSheet<void>(
      context,
      builder: (_) => _ShortcutEditor(
        row: row,
        commands: add ? _rows.where(_addable).toList() : null,
        editable: _editable(row),
        overrides: overrides,
        onSave: (next) => _save(bridge, next),
      ),
    );
  }

  bool _addable(Map<String, dynamic> row) =>
      _editable(row) && (row['chords'] as List).length < 2;

  Future<void> _restore() async {
    final bridge = widget.bridge;
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Restore all shortcuts?',
      message: 'Your custom shortcuts are replaced.',
      confirmLabel: 'Restore',
      danger: false,
    );
    if (!confirmed || !mounted) return;
    try {
      await _save(bridge, {});
    } catch (error) {
      if (mounted && ModalRoute.isCurrentOf(context) != false) {
        showPhoneBanner(
          context,
          StaleAction.messageFor(error) ?? "Couldn't restore the shortcuts.",
        );
      }
    }
  }

  Widget _row(Map<String, dynamic> row) {
    final colors = KantoColors.of(context);
    final condition = row['always'] == true
        ? null
        : row['id'] == 'app.surface.close'
        ? 'Something is open'
        : row['id'] == 'app.run.stop'
        ? 'A run is going'
        : 'When not typing';
    final labels = (row['labels'] as List).cast<String>();
    return Semantics(
      button: true,
      label: 'Edit ${shortcutTitle(row)}',
      child: InkWell(
        onTap: _busy || _page == null ? null : () => _edit(row),
        splashFactory: NoSplash.splashFactory,
        highlightColor: colors.hover,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 10.8, vertical: 9),
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 44),
            child: Row(
              children: [
                Expanded(
                  child: Column(
                    mainAxisAlignment: MainAxisAlignment.center,
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        shortcutTitle(row),
                        style: TextStyle(
                          color: colors.textPrimary,
                          fontSize: 12.6,
                          height: 1.35,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                      if (condition case final condition?) ...[
                        const SizedBox(height: .9),
                        Text(
                          condition,
                          style: TextStyle(
                            color: colors.textMuted,
                            fontSize: 12,
                            height: 1.45,
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
                const SizedBox(width: 9),
                _Bindings(labels: labels, builtIn: _builtIn(row)),
                const SizedBox(width: 7.2),
                MockIcon('right', size: 13.5, color: colors.textMuted),
              ],
            ),
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final needle = _query.trim().toLowerCase();
    final rows = _rows
        .where(
          (r) => '${shortcutTitle(r)} ${r['description']} ${r['labels']}'
              .toLowerCase()
              .contains(needle),
        )
        .toList();
    final groups = [
      for (final group in _groups.entries)
        (
          group.key,
          [
            for (final id in group.value)
              ...rows.where((row) => row['id'] == id),
          ],
        ),
    ].where((group) => group.$2.isNotEmpty).toList();
    return PhoneSettingsDetail(
      title: 'Shortcuts',
      surfaceColor: focusSettingsBackground(context),
      children: [
        PhoneSearchField(
          hint: 'Search keybindings',
          onChanged: (value) => setState(() => _query = value),
        ),
        const SizedBox(height: 19.8),
        if (_readFailed && _page == null)
          const SettingsNote(
            'Could not load shortcuts. You can restore defaults.',
          ),
        for (final (name, members) in groups)
          PhoneSettingsSection(
            title: name,
            child: PhoneSettingsCard(
              children: [
                for (final row in members) _row(row),
                if (name == groups.last.$1)
                  PhoneAddRow(
                    label: 'Add keybinding',
                    onTap: _busy || !_rows.any(_addable)
                        ? null
                        : () => _edit(_rows.firstWhere(_addable), add: true),
                  ),
              ],
            ),
          ),
        if (rows.isEmpty && _page != null)
          const SettingsNote('No matching shortcuts.'),
        PhoneSettingsCard(
          children: [
            PhoneSettingsTile(
              title: 'Restore defaults',
              subtitle: 'Put every shortcut back the way it shipped',
              onTap: _busy || (_page == null && !_readFailed)
                  ? null
                  : _restore,
            ),
          ],
        ),
        const SizedBox(height: 12),
        Text(
          'Only tool expansion shortcuts can be changed on this device.',
          style: TextStyle(fontSize: 11, color: colors.textMuted),
        ),
      ],
    );
  }
}

/// Built-in shortcuts ship with the app and only show their keys.
bool _builtIn(Map<String, dynamic> row) => row['editable'] != true;

/// One binding's keys (`.shortcut-cap`): soft caps with no border.
class _Caps extends StatelessWidget {
  const _Caps(this.label);

  final String label;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Row(
      mainAxisSize: MainAxisSize.min,
      spacing: 2.7,
      children: [
        for (final key in label.split('+'))
          Container(
            height: 18,
            constraints: const BoxConstraints(minWidth: 18),
            padding: const EdgeInsets.symmetric(horizontal: 5.4),
            alignment: Alignment.center,
            decoration: BoxDecoration(
              color: colors.textPrimary.withValues(alpha: .09),
              borderRadius: BorderRadius.circular(4.5),
            ),
            child: Text(
              key,
              style: TextStyle(
                color: colors.textSecondary,
                fontSize: 10.8,
                fontWeight: FontWeight.w500,
                height: 1,
              ),
            ),
          ),
      ],
    );
  }
}

/// A row's bindings: caps split by a muted "or", Unassigned when it has
/// none, and Default after a built-in one.
class _Bindings extends StatelessWidget {
  const _Bindings({required this.labels, this.builtIn = false});

  final List<String> labels;
  final bool builtIn;

  @override
  Widget build(BuildContext context) {
    final muted = TextStyle(
      color: KantoColors.of(context).textMuted,
      fontSize: 10.8,
    );
    return Row(
      mainAxisSize: MainAxisSize.min,
      spacing: 5.4,
      children: [
        for (var i = 0; i < labels.length; i++) ...[
          if (i > 0) Text('or', style: muted),
          _Caps(labels[i]),
        ],
        if (labels.isEmpty) Text('Unassigned', style: muted),
        if (builtIn) Text('Default', style: muted),
      ],
    );
  }
}

/// The binding sheet: the command's bindings as rows with × to remove. The
/// chosen row listens for the new keys; Add shortcut takes its place to add
/// one. With [commands] it adds a binding to the picked command instead.
class _ShortcutEditor extends StatefulWidget {
  const _ShortcutEditor({
    required this.row,
    required this.overrides,
    required this.onSave,
    required this.editable,
    this.commands,
  });
  final Map<String, dynamic> row;
  final Map<String, dynamic> overrides;
  final Future<void> Function(Map<String, dynamic>) onSave;
  final bool editable;
  final List<Map<String, dynamic>>? commands;
  @override
  State<_ShortcutEditor> createState() => _ShortcutEditorState();
}

class _ShortcutEditorState extends State<_ShortcutEditor> {
  late var _row = widget.row;
  late var _draft = _bindings(_row);
  late int? _index = widget.commands != null || _draft.isEmpty ? null : 0;
  Map<String, dynamic>? _candidate;
  String? _label;
  bool _busy = false;
  final _focus = FocusNode();

  static List<(Map<String, dynamic>, String)> _bindings(
    Map<String, dynamic> row,
  ) => [
    for (var i = 0; i < (row['chords'] as List).length; i++)
      (
        Map<String, dynamic>.from(row['chords'][i] as Map),
        (row['labels'] as List)[i] as String,
      ),
  ];

  bool get _adding => widget.commands != null;

  bool get _changed =>
      _candidate != null ||
      _draft.length != (_row['chords'] as List).length;

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  void _choose(int? index) {
    setState(() {
      _index = index;
      _candidate = null;
      _label = null;
    });
    _focus.requestFocus();
  }

  void _remove(int index) {
    setState(() => _draft = [..._draft]..removeAt(index));
    _choose(_draft.isEmpty ? null : 0);
  }

  void _pick(String? id) {
    final row = widget.commands!.where((row) => row['id'] == id).firstOrNull;
    if (row == null) return;
    setState(() {
      _row = row;
      _draft = _bindings(row);
    });
    _choose(null);
  }

  Future<void> _submit({bool restore = false}) async {
    final next = Map<String, dynamic>.from(widget.overrides);
    final id = _row['id'] as String;
    if (restore) {
      next.remove(id);
    } else {
      final chords = [for (final (chord, _) in _draft) chord];
      if (_candidate case final candidate?) {
        if (_index case final index? when index < chords.length) {
          chords[index] = candidate;
        } else {
          chords.add(candidate);
        }
      }
      next[id] = chords;
    }
    setState(() => _busy = true);
    try {
      await widget.onSave(next);
      if (mounted) Navigator.pop(context);
    } catch (error) {
      if (mounted) {
        setState(() => _busy = false);
        showPhoneBanner(
          context,
          StaleAction.messageFor(error) ?? "Couldn't save the shortcut.",
        );
      }
    }
  }

  KeyEventResult _capture(FocusNode node, KeyEvent event) {
    if (event is! KeyDownEvent ||
        _busy ||
        !widget.editable ||
        event.logicalKey == LogicalKeyboardKey.tab ||
        event.logicalKey == LogicalKeyboardKey.escape) {
      return KeyEventResult.ignored;
    }
    final keyboard = HardwareKeyboard.instance;
    final key = event.logicalKey.keyLabel;
    if ([
      LogicalKeyboardKey.controlLeft,
      LogicalKeyboardKey.controlRight,
      LogicalKeyboardKey.shiftLeft,
      LogicalKeyboardKey.shiftRight,
      LogicalKeyboardKey.altLeft,
      LogicalKeyboardKey.altRight,
      LogicalKeyboardKey.metaLeft,
      LogicalKeyboardKey.metaRight,
    ].contains(event.logicalKey)) {
      return KeyEventResult.handled;
    }
    setState(() {
      _label = [
        if (keyboard.isControlPressed) 'Ctrl',
        if (keyboard.isAltPressed) 'Alt',
        if (keyboard.isShiftPressed) 'Shift',
        if (keyboard.isMetaPressed) 'Command',
        key,
      ].join('+');
      _candidate = {
        'key': key.length == 1 ? key.toLowerCase() : key.replaceAll(' ', ''),
        'control': keyboard.isControlPressed,
        'meta': keyboard.isMetaPressed,
        'alt': keyboard.isAltPressed,
        'shift': keyboard.isShiftPressed,
      };
    });
    return KeyEventResult.handled;
  }

  /// The listening row: an accent outline, the keys so far, and what to do.
  Widget _listening({required String hint, bool add = false}) {
    final colors = KantoColors.of(context);
    final keys = _label ?? (add ? null : _draft[_index!].$2);
    return Semantics(
      label: 'Record shortcut',
      button: true,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: _focus.requestFocus,
        child: Container(
          constraints: const BoxConstraints(minHeight: 48),
          padding: const EdgeInsets.symmetric(horizontal: 14.4, vertical: 7.2),
          decoration: BoxDecoration(
            border: Border.all(color: colors.accent),
            borderRadius: BorderRadius.circular(11.7),
          ),
          child: Row(
            children: [
              if (add) ...[
                SizedBox(
                  width: 16.2,
                  child: MockIcon('plus', size: 13.5, color: colors.textMuted),
                ),
                const SizedBox(width: 10.8),
              ],
              Expanded(
                child: Column(
                  mainAxisAlignment: MainAxisAlignment.center,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  spacing: 3.6,
                  children: [
                    if (keys != null) _Caps(keys),
                    if (keys == null || !add)
                      Text(
                        _candidate != null && !add ? 'New keys' : hint,
                        style: TextStyle(
                          color: colors.textMuted,
                          fontSize: keys == null ? 13.5 : 12,
                        ),
                      ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _binding(int index) {
    final colors = KantoColors.of(context);
    final label = _draft[index].$2;
    return ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 48),
      child: Row(
        children: [
          Expanded(
            child: _index == index
                ? _listening(hint: 'Press keys to replace')
                : Semantics(
                    label: 'Replace $label',
                    button: true,
                    child: InkWell(
                      onTap: _busy ? null : () => _choose(index),
                      splashFactory: NoSplash.splashFactory,
                      highlightColor: colors.hover,
                      child: Padding(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 14.4,
                          vertical: 15,
                        ),
                        child: Align(
                          alignment: Alignment.centerLeft,
                          child: _Caps(label),
                        ),
                      ),
                    ),
                  ),
          ),
          IconButton(
            tooltip: 'Remove $label',
            onPressed: _busy ? null : () => _remove(index),
            icon: MockIcon('x', size: 12.6, color: colors.textMuted),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final builtIn = !widget.editable;
    final footer = builtIn
        ? PhoneSheetAction(
            label: 'Done',
            onPressed: () => Navigator.pop(context),
          )
        : Row(
            spacing: 7.2,
            children: [
              if (!_adding)
                OutlinedButton(
                  onPressed: _busy || _row['custom'] != true
                      ? null
                      : () => _submit(restore: true),
                  style: OutlinedButton.styleFrom(
                    minimumSize: const Size(0, 43.2),
                    padding: const EdgeInsets.symmetric(horizontal: 14.4),
                    foregroundColor: colors.textPrimary,
                    disabledForegroundColor: colors.textMuted,
                    side: BorderSide(color: colors.border),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(12.6),
                    ),
                    textStyle: const TextStyle(fontFamily: 'Phone Sans', fontSize: 12.6),
                    splashFactory: NoSplash.splashFactory,
                  ),
                  child: const Text('Restore default'),
                ),
              Expanded(
                child: PhoneSheetAction(
                  label: _busy ? 'Saving…' : 'Save',
                  onPressed: _busy || !_changed ? null : _submit,
                ),
              ),
            ],
          );
    return PopScope(
      canPop: !_busy,
      child: Focus(
        autofocus: !builtIn,
        focusNode: _focus,
        onKeyEvent: _capture,
        child: GrabberSheetBody(
          footer: footer,
          children: [
            PhoneSheetTitle(_adding ? 'Add keybinding' : shortcutTitle(_row)),
            Text(
              _row['id'] == 'app.surface.close' || _row['id'] == 'app.run.stop'
                  ? 'Escape always closes the top surface before stopping a '
                        'run.'
                  : _builtIn(_row)
                  ? 'This shortcut ships with the app.'
                  : builtIn
                  ? 'This one can be changed on a desktop.'
                  : _adding
                  ? 'Pick a command, then press the keys you want.'
                  : 'Choose a binding, then press the keys you want.',
              style: TextStyle(
                color: colors.textMuted,
                fontSize: 12,
                height: 1.5,
              ),
            ),
            const SizedBox(height: 10.8),
            if (widget.commands case final commands? when commands.length > 1)
              Padding(
                padding: const EdgeInsets.only(bottom: 10.8),
                child: PhoneSettingsDropdown<String>(
                  title: 'Command',
                  initialValue: _row['id'] as String,
                  items: [
                    for (final row in commands)
                      DropdownMenuItem(
                        value: row['id'] as String,
                        child: Text(shortcutTitle(row)),
                      ),
                  ],
                  onChanged: _busy ? null : _pick,
                ),
              ),
            if (builtIn)
              PhoneSettingsCard(
                children: [
                  Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 14.4,
                      vertical: 15,
                    ),
                    child: Row(
                      children: [
                        _Bindings(
                          labels: (_row['labels'] as List).cast<String>(),
                        ),
                        const Spacer(),
                        if (_builtIn(_row))
                          Text(
                            'Default',
                            style: TextStyle(
                              color: colors.textMuted,
                              fontSize: 10.8,
                            ),
                          ),
                      ],
                    ),
                  ),
                ],
              )
            else
              PhoneSettingsCard(
                children: [
                  if (!_adding)
                    for (var i = 0; i < _draft.length; i++) _binding(i),
                  if (_index == null)
                    _listening(hint: 'Press keys to add…', add: true)
                  else if (_draft.length < 2)
                    PhoneAddRow(
                      label: 'Add shortcut',
                      onTap: _busy ? null : () => _choose(null),
                    ),
                ],
              ),
          ],
        ),
      ),
    );
  }
}
