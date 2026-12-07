import 'dart:async';

import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:flutter/material.dart';

import '../action_feedback.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../composer/choice_page.dart';
import '../composer/model_choice_sheet.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../workspace/browser_profiles.dart';
import 'browser_profiles_page.dart';
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'model_overrides_page.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'provider_tools_section.dart';
import 'settings_widgets.dart';

typedef _Tool = ({String label, String icon, String description});

/// The mock's built-in rows, by the first runtime tool of each. A row's change
/// saves every tool of its group (the bridge knows the groups).
const _builtIns = <String, _Tool>{
  'command_run': (
    label: 'Run commands',
    icon: 'terminal',
    description: 'Shell commands on this machine',
  ),
  'file_patch': (
    label: 'Edit files',
    icon: 'edit',
    description: 'Create, change and delete files',
  ),
  'web_search': (
    label: 'Web search',
    icon: 'search',
    description: 'Search and read web pages',
  ),
  'browser': (
    label: 'Browser',
    icon: 'globe',
    description: 'Open and use web pages',
  ),
  'subagent_start': (
    label: 'Subagents',
    icon: 'users',
    description: 'Hand separate work to another agent',
  ),
  'todo_write': (
    label: 'To-dos',
    icon: 'checks',
    description: 'Track steps for longer work',
  ),
};

/// The lists a built-in tool can be limited to, in the mock's order.
const _limits = <String, List<api.PhoneToolLimit>>{
  'command_run': [api.PhoneToolLimit.programs, api.PhoneToolLimit.paths],
  'file_patch': [api.PhoneToolLimit.paths],
  'web_search': [api.PhoneToolLimit.hosts],
};

typedef _Limit = ({String label, String icon, String hint});

const _limitText = <api.PhoneToolLimit, _Limit>{
  api.PhoneToolLimit.programs: (
    label: 'Programs',
    icon: 'terminal',
    hint: '/usr/bin/git',
  ),
  api.PhoneToolLimit.paths: (label: 'Folders', icon: 'folder', hint: 'src/'),
  api.PhoneToolLimit.hosts: (
    label: 'Websites',
    icon: 'globe',
    hint: 'github.com',
  ),
};

List<String>? _list(api.ToolRuleRow row, api.PhoneToolLimit limit) =>
    switch (limit) {
      api.PhoneToolLimit.paths => row.paths,
      api.PhoneToolLimit.programs => row.programs,
      api.PhoneToolLimit.hosts => row.hosts,
    };

bool _added(String tool) =>
    tool.startsWith('mcp:') || tool.startsWith('extension:');

/// A tool with no saved rule: built-in tools follow the chat's access level,
/// MCP and extension tools start off.
api.ToolRuleRow _blank(String tool) => api.ToolRuleRow(
  tool: tool,
  approval: _added(tool) ? api.PhoneApproval.off : api.PhoneApproval.ask,
  builtIn: !_added(tool),
  saved: false,
);

/// "Always allow" and "Limited", or nothing for a tool at its default.
String? _summary(api.ToolRuleRow? row) {
  if (row == null) return null;
  final lists = [row.projects, row.paths, row.programs, row.hosts];
  final limited = lists.any((list) => list != null);
  final parts = [
    if (row.approval == api.PhoneApproval.alwaysAllow) 'Always allow',
    if (limited) 'Limited',
  ];
  return parts.isEmpty ? null : parts.join(' · ');
}

/// Saves one change to a tool's rule. Returns why the machine would not take a
/// limit list, or null. A failure shows on [context], else on the list; with
/// [raise] it throws instead, for a choice sheet to say.
typedef _SaveRule =
    Future<String?> Function(
      api.PhoneToolRuleChange change, {
      BuildContext? context,
      bool raise,
    });

/// Tools & permissions, after the mock's PermissionsPanel: the provider's own
/// tools, the built-in tools and the MCP and extension tools, each with a
/// switch, and a tool's page with when it asks, the project it applies to and
/// what it is limited to. Everything saves as it changes, lists after a pause.
class ToolsPermissionsPage extends StatefulWidget {
  const ToolsPermissionsPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<ToolsPermissionsPage> createState() => _ToolsPermissionsPageState();
}

class _ToolsPermissionsPageState extends State<ToolsPermissionsPage> {
  late String? _machineId = widget.machineId;
  final _page = SettingsRead<api.ToolPolicySnapshot>();
  final _choices = SettingsRead<List<api.ToolRuleChoice>>();
  final _rules = ValueNotifier<api.ToolPolicySnapshot?>(null);
  final _saved = ValueNotifier(false);
  final _feedback = PhoneSettingsFeedback();

  /// Switches already flipped whose save has not come back.
  final _on = <String, bool>{};
  BrowserProfiles? _browser;
  StreamSubscription<api.MachineUpdate>? _updates;
  Timer? _savedTimer;
  Future<void> _queue = Future.value();
  int _resource = 0;
  int _saving = 0;

  @override
  void initState() {
    super.initState();
    _watch();
    _refresh();
  }

  @override
  void didUpdateWidget(ToolsPermissionsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _select(widget.machineId);
    }
  }

  @override
  void dispose() {
    _updates?.cancel();
    _savedTimer?.cancel();
    _page.cancel();
    _choices.cancel();
    _feedback.clear();
    _rules.dispose();
    _saved.dispose();
    super.dispose();
  }

  void _select(String? machineId) {
    _resource++;
    _page.cancel(clear: true);
    _choices.cancel(clear: true);
    _rules.value = null;
    setState(() {
      _machineId = machineId;
      _browser = null;
      _on.clear();
    });
    _watch();
    _refresh();
  }

  void _watch() {
    _updates?.cancel();
    final machineId = _machineId;
    if (machineId == null) return;
    _updates = widget.bridge.watchMachine(machineId).listen((update) {
      if (update
          case api.MachineUpdate_DataChanged(
            machineId: final changed,
            :final domain,
          )
          when changed == machineId &&
              (domain == api.PhoneChangeDomain.toolPolicy ||
                  domain == api.PhoneChangeDomain.extensions ||
                  domain == api.PhoneChangeDomain.all)) {
        unawaited(_refresh());
      }
    }, onError: (Object _) {});
  }

  Future<void> _refresh() async {
    final machineId = _machineId;
    if (machineId == null) return;
    final bridge = widget.bridge;
    final resource = _resource;
    unawaited(_readBrowser(machineId, resource));
    await Future.wait([
      if (_saving == 0)
        _page.load(() => bridge.toolRules(machineId), () {
          final read = _page.value!;
          if (read.revision >= (_rules.value?.revision ?? -1)) {
            _rules.value = read;
          }
        }),
      _choices.load(
        () => bridge.toolRuleChoices(machineId),
        () => setState(() {}),
      ),
    ]);
  }

  Future<void> _readBrowser(String machineId, int resource) async {
    try {
      final read = BrowserProfiles.decode(
        await widget.bridge.phoneBrowserProfiles(machineId),
      );
      if (mounted && resource == _resource) setState(() => _browser = read);
    } catch (_) {
      // The Browser row says Sandbox until a read works.
    }
  }

  /// Saves after any save before it, against the newest rules.
  Future<String?> _save(
    String tool,
    api.PhoneToolRuleChange change, {
    BuildContext? context,
    bool raise = false,
  }) {
    final resource = _resource;
    final finish = _feedback.begin(context ?? this.context);
    final run = _queue.then((_) async {
      final machineId = _machineId;
      final rules = _rules.value;
      if (!mounted || resource != _resource || machineId == null) return null;
      if (rules == null) return null;
      _saving++;
      _page.cancel();
      api.PhoneRuleSave? result;
      try {
        result = await widget.bridge.saveToolRule(
          machineId: machineId,
          tool: tool,
          revision: rules.revision,
          change: change,
        );
      } catch (_) {
        // Said below, never in the bridge's words.
      } finally {
        _saving--;
      }
      if (!mounted || resource != _resource) return null;
      switch (result) {
        case api.PhoneRuleSave_Saved(:final snapshot):
          _rules.value = snapshot;
          _flashSaved();
          return null;
        case api.PhoneRuleSave_Invalid(:final message):
          return message;
        case api.PhoneRuleSave_Changed():
          unawaited(_refresh());
          if (raise) throw StaleAction.rules;
          finish(StaleAction.rules.message);
          return null;
        case null:
          unawaited(_refresh());
          if (raise) throw StateError('The tool rule was not saved.');
          finish(PhoneSettingsFeedback.saveFailure);
          return null;
      }
    });
    _queue = run.then((_) {}, onError: (Object _) {});
    return run;
  }

  void _flashSaved() {
    _saved.value = true;
    _savedTimer?.cancel();
    _savedTimer = Timer(const Duration(milliseconds: 1600), () {
      if (mounted) _saved.value = false;
    });
  }

  Future<void> _turn(String tool, bool on) async {
    setState(() => _on[tool] = on);
    await _save(tool, api.PhoneToolRuleChange.turn(on_: on));
    if (mounted && _on[tool] == on) setState(() => _on.remove(tool));
  }

  void _open(String tool, String label) {
    final machineId = _machineId;
    if (machineId == null) return;
    _push(
      (_) => _ToolRulePage(
        bridge: widget.bridge,
        machineId: machineId,
        tool: tool,
        label: label,
        icon: _builtIns[tool]?.icon ?? 'plug',
        rules: _rules,
        saved: _saved,
        onSave: (change, {context, raise = false}) =>
            _save(tool, change, context: context, raise: raise),
      ),
    );
  }

  void _push(WidgetBuilder builder) {
    final route = phonePanelRoute(context, builder: builder);
    unawaited(Navigator.of(context).push(route));
  }

  @override
  Widget build(BuildContext context) => PhoneSettingsDetail(
    referenceStyle: true,
    title: 'Tools & permissions',
    surfaceColor: focusSettingsBackground(context),
    onRefresh: _refresh,
    machinePicker: PhoneSettingsMachinePicker(
      bridge: widget.bridge,
      value: _machineId,
      referenceStyle: true,
      onChanged: _select,
    ),
    children: [
      if (_machineId case final machineId?) ...[
        ProviderToolsSection(
          key: ValueKey(_resource),
          bridge: widget.bridge,
          machineId: machineId,
        ),
        ValueListenableBuilder(
          valueListenable: _rules,
          builder: (context, rules, _) =>
              rules == null ? const SizedBox.shrink() : _lists(rules),
        ),
      ] else
        const SettingsNote('No machine is chosen.'),
    ],
  );

  Widget _lists(api.ToolPolicySnapshot rules) {
    final rows = {for (final row in rules.rows) row.tool: row};
    final extra = _choices.value;
    final profiles = _browser?.profiles ?? const <SavedBrowserProfile>[];
    final agent = _browser?.agentProfile;
    final profile =
        profiles.where((saved) => saved.id == agent).firstOrNull?.name ??
        'Sandbox';
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Built-in',
          action: ValueListenableBuilder(
            valueListenable: _saved,
            builder: (context, saved, _) => PhoneSavedMark(on: saved),
          ),
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              for (final MapEntry(key: tool, value: info) in _builtIns.entries)
                if (rows[tool] case final row?)
                  _row(
                    tool: tool,
                    title: info.label,
                    icon: info.icon,
                    approval: row.approval,
                    meta: tool == 'browser'
                        ? 'Agent profile: $profile'
                        : _summary(row) ?? info.description,
                    onTap: switch (tool) {
                      'todo_write' => null,
                      'browser' => () => _push(
                        (_) => BrowserProfilesPage(
                          bridge: widget.bridge,
                          machineId: _machineId,
                        ),
                      ),
                      _ => () => _open(tool, info.label),
                    },
                  ),
            ],
          ),
        ),
        if (extra != null)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'MCP and extension tools',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                if (extra.isEmpty)
                  const PhoneEmptyLine('No MCP or extension tools'),
                for (final choice in extra)
                  _row(
                    tool: choice.tool,
                    title: choice.label,
                    icon: 'plug',
                    approval: (rows[choice.tool] ?? _blank(choice.tool))
                        .approval,
                    meta: _summary(rows[choice.tool]),
                    onTap: () => _open(choice.tool, choice.label),
                  ),
              ],
            ),
          ),
        PhoneSettingsCard(
          iconRows: true,
          children: [
            PhoneSettingsTile(
              referenceStyle: true,
              title: 'Codemode per model',
              subtitle: 'Off, On or Only, and the guide each model gets',
              iconWidget: const MockIcon('code', size: 16),
              onTap: () => _push(
                (_) => ModelOverridesPage(
                  bridge: widget.bridge,
                  machineId: _machineId,
                ),
              ),
            ),
          ],
        ),
      ],
    );
  }

  Widget _row({
    required String tool,
    required String title,
    required String icon,
    required api.PhoneApproval approval,
    required String? meta,
    required VoidCallback? onTap,
  }) => PhoneSettingsTile(
    referenceStyle: true,
    title: title,
    subtitle: meta,
    iconWidget: MockIcon(icon, size: 16),
    onTap: onTap,
    // A row that opens a page ends in a chevron, after its switch.
    chevron: onTap != null,
    trailing: MergeSemantics(
      child: Semantics(
        label: 'Turn $title on or off',
        child: PhoneSettingsSwitch(
          value: _on[tool] ?? approval != api.PhoneApproval.off,
          onChanged: (on) => unawaited(_turn(tool, on)),
        ),
      ),
    ),
  );
}

/// One tool's rule, after the mock's tool page: when it asks, the project it
/// applies to, and the lists it is limited to.
class _ToolRulePage extends StatefulWidget {
  const _ToolRulePage({
    required this.bridge,
    required this.machineId,
    required this.tool,
    required this.label,
    required this.icon,
    required this.rules,
    required this.saved,
    required this.onSave,
  });

  final KantoBridge bridge;
  final String machineId;
  final String tool;
  final String label;
  final String icon;
  final ValueListenable<api.ToolPolicySnapshot?> rules;
  final ValueListenable<bool> saved;
  final _SaveRule onSave;

  @override
  State<_ToolRulePage> createState() => _ToolRulePageState();
}

class _ToolRulePageState extends State<_ToolRulePage> {
  late final _kinds = _limits[widget.tool] ?? const <api.PhoneToolLimit>[];
  late final _text = {
    for (final limit in _kinds)
      limit: TextEditingController(text: _list(_row, limit)?.join('\n')),
  };
  late final Map<api.PhoneToolLimit, FocusNode> _focus = {
    for (final limit in _kinds)
      limit: FocusNode()
        ..addListener(() {
          if (!_focus[limit]!.hasFocus) unawaited(_flush(limit));
        }),
  };
  final _timers = <api.PhoneToolLimit, Timer>{};
  final _errors = <api.PhoneToolLimit, String>{};

  /// Limit switches already flipped whose save has not come back.
  final _limited = <api.PhoneToolLimit, bool>{};
  List<api.ProjectChoice> _projects = const [];

  api.ToolRuleRow get _row =>
      widget.rules.value?.rows
          .where((row) => row.tool == widget.tool)
          .firstOrNull ??
      _blank(widget.tool);

  @override
  void initState() {
    super.initState();
    unawaited(_readProjects());
  }

  @override
  void dispose() {
    for (final timer in _timers.values) {
      timer.cancel();
    }
    for (final controller in _text.values) {
      controller.dispose();
    }
    for (final node in _focus.values) {
      node.dispose();
    }
    super.dispose();
  }

  Future<void> _readProjects() async {
    try {
      final projects = await widget.bridge.projects(widget.machineId);
      if (mounted) setState(() => _projects = projects);
    } catch (_) {
      // Applies to still offers All projects.
    }
  }

  bool _on(api.PhoneToolLimit limit) =>
      _limited[limit] ?? _list(_row, limit) != null;

  /// Saves a list now, as its pause or leaving the field would.
  Future<void> _flush(api.PhoneToolLimit limit, {bool leaving = false}) async {
    final timer = _timers.remove(limit);
    if (timer == null) return;
    timer.cancel();
    final text = _text[limit]!.text;
    final message = await widget.onSave(
      api.PhoneToolRuleChange.limit(limit: limit, text: text),
      context: leaving ? null : context,
    );
    if (!mounted) return;
    setState(() {
      if (message == null) {
        _errors.remove(limit);
      } else {
        _errors[limit] = message;
      }
    });
  }

  void _typed(api.PhoneToolLimit limit) {
    _timers[limit]?.cancel();
    _timers[limit] = Timer(
      const Duration(milliseconds: 600),
      () => unawaited(_flush(limit)),
    );
  }

  Future<void> _limit(api.PhoneToolLimit limit, bool on) async {
    _timers.remove(limit)?.cancel();
    _text[limit]!.clear();
    setState(() {
      _limited[limit] = on;
      _errors.remove(limit);
    });
    await widget.onSave(
      api.PhoneToolRuleChange.limit(limit: limit, text: on ? '' : null),
      context: context,
    );
    if (mounted && _limited[limit] == on) {
      setState(() => _limited.remove(limit));
    }
  }

  Future<void> _reset() async {
    for (final limit in _kinds) {
      _timers.remove(limit)?.cancel();
      _text[limit]!.clear();
    }
    setState(_errors.clear);
    const reset = api.PhoneToolRuleChange.reset();
    await widget.onSave(reset, context: context);
  }

  /// The mock's "When it asks" sheet; the pick saves once it closes.
  Future<void> _pickApproval(api.PhoneApproval current) async {
    final choices = _added(widget.tool)
        ? const [
            (api.PhoneApproval.off, 'Off'),
            (api.PhoneApproval.ask, 'On'),
            (api.PhoneApproval.alwaysAllow, 'Always allow'),
          ]
        : const [
            (api.PhoneApproval.ask, 'Default'),
            (api.PhoneApproval.alwaysAllow, 'Always allow'),
            (api.PhoneApproval.off, 'Off'),
          ];
    final approval = await showPhoneChoiceSheet<api.PhoneApproval>(
      context,
      title: 'When it asks',
      selected: current,
      choices: [
        for (final (value, label) in choices) PhoneChoice(value, label),
      ],
    );
    if (approval == null || approval == current || !mounted) return;
    await widget.onSave(
      api.PhoneToolRuleChange.approval(approval: approval),
      context: context,
    );
  }

  Future<void> _pickProject(String current) => showChoiceSheet<String>(
    context: context,
    title: 'Applies to',
    failureText: PhoneSettingsFeedback.saveFailure,
    searchable: _projects.length > 6,
    items: [
      const ChoiceItem(value: '', label: 'All projects'),
      for (final project in _projects)
        if (project.directoryId case final id?)
          ChoiceItem(value: id, label: project.label),
    ],
    selected: current,
    onPick: (project) async {
      if (project == current) return;
      await widget.onSave(
        api.PhoneToolRuleChange.project(
          project: project.isEmpty ? null : project,
        ),
        raise: true,
      );
    },
  );

  @override
  Widget build(BuildContext context) => PopScope(
    onPopInvokedWithResult: (didPop, _) {
      if (!didPop) return;
      for (final limit in _kinds) {
        unawaited(_flush(limit, leaving: true));
      }
    },
    child: ValueListenableBuilder(
      valueListenable: widget.rules,
      builder: (context, _, _) => _page(context, _row),
    ),
  );

  Widget _page(BuildContext context, api.ToolRuleRow row) {
    final added = _added(widget.tool);
    final approval = switch (row.approval) {
      api.PhoneApproval.ask => added ? 'On' : 'Default',
      api.PhoneApproval.alwaysAllow => 'Always allow',
      api.PhoneApproval.off => 'Off',
    };
    final project = row.projects?.firstOrNull ?? '';
    final chosen = _projects.where((choice) => choice.directoryId == project);
    final place = project.isEmpty
        ? 'All projects'
        : chosen.firstOrNull?.label ?? 'One project';
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: widget.label,
      actions: [
        ValueListenableBuilder(
          valueListenable: widget.saved,
          builder: (context, saved, _) => PhoneSavedMark(on: saved),
        ),
        if (row.saved)
          PopupMenuButton<String>(
            tooltip: 'More actions',
            icon: const MockIcon('more', size: 18),
            onSelected: (_) => unawaited(_reset()),
            itemBuilder: (_) => const [
              PopupMenuItem(value: 'reset', child: Text('Reset to default')),
            ],
          ),
      ],
      children: [
        PhoneDetailHero(
          lead: MockIcon(widget.icon, size: 20),
          title: widget.label,
          subtitle: added ? 'MCP or extension tool' : 'Built-in tool',
        ),
        const SizedBox(height: 24),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Approval',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'When it asks',
                iconWidget: const MockIcon('shield', size: 16),
                trailing: PhoneRowValue(approval),
                onTap: () => unawaited(_pickApproval(row.approval)),
              ),
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'Applies to',
                iconWidget: const MockIcon('folder', size: 16),
                trailing: PhoneRowValue(place),
                onTap: () => unawaited(_pickProject(project)),
              ),
            ],
          ),
        ),
        if (_kinds.isNotEmpty)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Limit to',
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                for (final (index, limit) in _kinds.indexed) ...[
                  if (index > 0) const SizedBox(height: 10),
                  _limitCard(limit),
                ],
              ],
            ),
          ),
      ],
    );
  }

  Widget _limitCard(api.PhoneToolLimit limit) {
    final colors = KantoColors.of(context);
    final text = _limitText[limit]!;
    final on = _on(limit);
    return PhoneSettingsCard(
      iconRows: true,
      children: [
        PhoneSettingsTile(
          referenceStyle: true,
          title: text.label,
          subtitle: on ? 'Only these' : 'Any',
          iconWidget: MockIcon(text.icon, size: 16),
          trailing: MergeSemantics(
            child: Semantics(
              label: 'Limit ${text.label}',
              child: PhoneSettingsSwitch(
                value: on,
                onChanged: (value) => unawaited(_limit(limit, value)),
              ),
            ),
          ),
        ),
        if (on)
          Padding(
            padding: const EdgeInsets.fromLTRB(11, 0, 11, 11),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Semantics(
                  label: text.label,
                  child: TextField(
                    controller: _text[limit],
                    focusNode: _focus[limit],
                    minLines: 2,
                    maxLines: 8,
                    keyboardType: TextInputType.multiline,
                    autocorrect: false,
                    enableSuggestions: false,
                    onChanged: (_) => _typed(limit),
                    style: TextStyle(
                      color: colors.textPrimary,
                      fontFamily: 'Phone Mono',
                      fontSize: 13,
                    ),
                    decoration: InputDecoration(
                      hintText: 'One per line, like ${text.hint}',
                    ),
                  ),
                ),
                if (_errors[limit] case final error?)
                  Padding(
                    padding: const EdgeInsets.only(top: 6),
                    child: Text(
                      error,
                      style: TextStyle(color: colors.danger, fontSize: 12),
                    ),
                  ),
              ],
            ),
          ),
      ],
    );
  }
}
