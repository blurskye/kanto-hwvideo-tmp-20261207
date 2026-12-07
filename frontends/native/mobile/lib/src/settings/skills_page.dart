import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../loading_spinner.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'settings_widgets.dart';

/// Skills, after the mock's SkillsPanel: project chips, then your skills and
/// the chosen project's, each with its switch, and one "Add skill" row.
class SkillsPage extends StatefulWidget {
  const SkillsPage({
    super.key,
    required this.bridge,
    required this.machineId,
    this.project,
  });

  final KantoBridge bridge;
  final String? machineId;

  /// Opens filtered to this project's skills; its value is the directory id.
  final api.ProjectChoice? project;

  @override
  State<SkillsPage> createState() => _SkillsPageState();
}

class _SkillsPageState extends State<SkillsPage> {
  final _skills = SettingsRead<List<api.PhoneSkillCopy>>();
  final _projects = SettingsRead<List<api.ProjectChoice>>();
  late api.ProjectChoice? _project = widget.project;
  final _feedback = PhoneSettingsFeedback();
  int _resource = 0;
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _reload();
    _loadProjects();
  }

  @override
  void didUpdateWidget(SkillsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _resource++;
      _busy = false;
      _feedback.clear();
      _skills.cancel(clear: true);
      _projects.cancel(clear: true);
      _project = null;
      _reload();
      _loadProjects();
    }
  }

  @override
  void dispose() {
    _feedback.clear();
    _skills.cancel();
    _projects.cancel();
    super.dispose();
  }

  Future<void> _reload() async {
    final machineId = widget.machineId;
    if (machineId == null) return;
    final bridge = widget.bridge;
    final project = _project;
    final scope = project == null
        ? const api.PhoneSkillListingScope.personal()
        : api.PhoneSkillListingScope.project(directoryId: project.value);
    final resource = _resource;
    await _skills.load(
      () async {
        final entries = <api.PhoneSkillCopy>[];
        final seen = <String>{};
        String? cursor;
        do {
          final page = await bridge.skillsList(
            machineId,
            scope: scope,
            cursor: cursor,
          );
          entries.addAll(page.entries);
          cursor = page.nextCursor;
          if (cursor != null && !seen.add(cursor)) {
            throw StateError('The skill list did not advance.');
          }
        } while (cursor != null && mounted && resource == _resource);
        return entries;
      },
      () => setState(() {}),
      onRetry: () => setState(() {}),
    );
  }

  Future<void> _loadProjects() async {
    final machineId = widget.machineId;
    if (machineId == null) return;
    final bridge = widget.bridge;
    await _projects.load(
      () => bridge.botProjects(machineId),
      () {
        final selected = _project?.value;
        if (selected != null &&
            !_projects.value!.any((project) => project.value == selected)) {
          _selectProject(null);
        } else {
          setState(() {});
        }
      },
      onRetry: () => setState(() {}),
    );
  }

  Future<void> _refresh() async {
    await Future.wait([_reload(), _loadProjects()]);
  }

  void _selectProject(api.ProjectChoice? project) {
    if (_project?.value != project?.value) {
      setState(() {
        _project = project;
        _skills.cancel(clear: true);
      });
    }
    _reload();
  }

  Future<void> _change(
    Future<void> Function() action,
    String failureMessage,
  ) async {
    if (_busy) return;
    final resource = _resource;
    final finish = _feedback.begin(context);
    setState(() => _busy = true);
    try {
      await action();
    } catch (_) {
      finish(failureMessage);
      return;
    } finally {
      if (mounted && resource == _resource) {
        setState(() => _busy = false);
      }
    }
    if (mounted && resource == _resource) _reload();
  }

  Future<void> _addSkill() async {
    final machineId = widget.machineId;
    if (machineId == null || _busy) return;
    _feedback.clear();
    final git = await showPhoneChoiceSheet<bool>(
      context,
      title: 'Add skill',
      choices: const [
        PhoneChoice(true, 'From git URL…', icon: 'branch'),
        PhoneChoice(false, 'From folder…', icon: 'folder'),
      ],
    );
    if (git == null || !mounted) return;
    final bridge = widget.bridge;
    final resource = _resource;
    final preferences = PhonePreferencesScope.maybeOf(context);
    final destination = await showPhoneSheet<api.ProjectChoice>(
      context: context,
      builder: (_) {
        final sheet = _SkillInstall(
          bridge: bridge,
          machineId: machineId,
          git: git,
          project: _project,
        );
        return preferences == null
            ? sheet
            : PhonePreferencesScope(preferences: preferences, child: sheet);
      },
    );
    if (destination == null || !mounted || resource != _resource) return;
    _selectProject(destination.value.isEmpty ? null : destination);
    if (destination.value.isEmpty) {
      _feedback.begin(context)('Installed for you.');
    }
  }

  Widget _row(api.PhoneSkillCopy copy, List<api.PhoneSkillCopy> all) {
    final replaces =
        copy.target.scope == api.PhoneSkillScope.project &&
        all.any(
          (other) =>
              other.target.scope == api.PhoneSkillScope.personal &&
              other.target.name == copy.target.name,
        );
    final name = copy.target.name;
    return SettingsSwitchRow(
      key: ValueKey(copy.path),
      title: name,
      icon: 'book',
      note: switch ([
        if (replaces) 'Replaces your personal skill',
        if (copy.description.isNotEmpty) copy.description,
      ].join(' · ')) {
        '' => null,
        final note => note,
      },
      value: copy.enabled,
      onChanged: _busy
          ? null
          : (value) => _change(
              () => widget.bridge.setSkillEnabled(
                machineId: widget.machineId!,
                name: name,
                enabled: value,
              ),
              value
                  ? "Couldn't turn the skill on."
                  : "Couldn't turn the skill off.",
            ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final skills = _skills.value;
    final projects = _projects.value ?? const <api.ProjectChoice>[];
    final projectChoices = [
      ...projects,
      if (_project case final selected?)
        if (!projects.any((project) => project.value == selected.value))
          selected,
    ];
    final yours = [
      for (final copy in skills ?? const <api.PhoneSkillCopy>[])
        if (copy.target.scope == api.PhoneSkillScope.personal) copy,
    ]..sort((a, b) => a.target.name.compareTo(b.target.name));
    final theirs = [
      for (final copy in skills ?? const <api.PhoneSkillCopy>[])
        if (copy.target.scope == api.PhoneSkillScope.project) copy,
    ]..sort((a, b) => a.target.name.compareTo(b.target.name));
    Widget group(
      String label,
      String icon,
      List<api.PhoneSkillCopy> rows, {
      bool add = false,
    }) => PhoneSettingsSection(
      title: label,
      count: rows.isEmpty ? null : rows.length,
      leading: MockIcon(icon, size: 13.5),
      child: PhoneSettingsCard(
        iconRows: true,
        children: [
          if (rows.isEmpty) const PhoneEmptyLine('No skills yet'),
          for (final copy in rows) _row(copy, skills!),
          if (add)
            PhoneAddRow(
              label: 'Add skill',
              onTap: _busy ? null : () => unawaited(_addSkill()),
            ),
        ],
      ),
    );
    return PhoneSettingsDetail(
      surfaceColor: focusSettingsBackground(context),
      title: 'Skills',
      onRefresh: _refresh,
      children: [
        if (widget.machineId == null)
          const SettingsNote('No machine is chosen.')
        else ...[
          if (projectChoices.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(bottom: 14.4),
              child: _FilterChips(
                value: _project?.value ?? '',
                options: [
                  ('', 'Yours'),
                  for (final project in projectChoices)
                    (project.value, project.label),
                ],
                onChanged: _busy
                    ? null
                    : (value) => _selectProject(
                        projectChoices
                            .where((project) => project.value == value)
                            .firstOrNull,
                      ),
              ),
            ),
          if (_projects.retrying)
            Align(
              alignment: Alignment.centerLeft,
              child: PhoneRowButton(
                label: 'Retry loading projects',
                onPressed: () {
                  setState(() {});
                  _loadProjects();
                },
              ),
            ),
          // A refresh that fails behind a shown list stays quiet: the list
          // stays and the read retries.
          if (skills == null && _skills.retrying)
            Row(
              children: [
                const Expanded(child: SettingsNote('Retrying skills…')),
                PhoneRowButton(
                  label: 'Retry now',
                  onPressed: () {
                    setState(() {});
                    _reload();
                  },
                ),
              ],
            )
          else if (skills == null)
            const LoadingSpinner('Loading skills')
          else ...[
            group('Yours', 'user', yours, add: true),
            if (_project case final project?)
              group(project.label, 'folder', theirs),
          ],
        ],
      ],
    );
  }
}

/// The mock's FilterChips: one row of pills, the picked one filled.
class _FilterChips extends StatelessWidget {
  const _FilterChips({
    required this.value,
    required this.options,
    required this.onChanged,
  });

  final String value;
  final List<(String, String)> options;
  final ValueChanged<String>? onChanged;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Semantics(
      label: 'Show skills for',
      container: true,
      child: SingleChildScrollView(
        scrollDirection: Axis.horizontal,
        child: Row(
          spacing: 6.3,
          children: [
            for (final (option, label) in options)
              Semantics(
                selected: option == value,
                button: true,
                child: Material(
                  color: option == value ? colors.raised : Colors.transparent,
                  shape: StadiumBorder(
                    side: BorderSide(
                      color: option == value
                          ? colors.textMuted
                          : colors.border,
                    ),
                  ),
                  child: InkWell(
                    customBorder: const StadiumBorder(),
                    onTap: onChanged == null ? null : () => onChanged!(option),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 11.7,
                        vertical: 6.3,
                      ),
                      child: Text(
                        label,
                        style: TextStyle(
                          color: option == value
                              ? colors.textPrimary
                              : colors.textMuted,
                          fontSize: 12,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

/// The mock's SkillInstall sheet: the source with Preview in its field, the
/// skills it holds, the chosen one's files and SKILL.md, where it goes and one
/// Install button.
class _SkillInstall extends StatefulWidget {
  const _SkillInstall({
    required this.bridge,
    required this.machineId,
    required this.git,
    required this.project,
  });
  final KantoBridge bridge;
  final String machineId;
  final bool git;

  /// Where it installs at first: the chip picked on the page, or yours.
  final api.ProjectChoice? project;

  @override
  State<_SkillInstall> createState() => _SkillInstallState();
}

class _SkillInstallState extends State<_SkillInstall> {
  final _source = TextEditingController();
  final _feedback = PhoneSettingsFeedback();
  final _projects = SettingsRead<List<api.ProjectChoice>>();
  List<dynamic>? _found;
  Map<String, dynamic>? _chosen;
  String? _previewSource;
  late api.ProjectChoice? _destination = widget.project;
  String? _error;
  bool _busy = false;
  bool _installing = false;

  @override
  void initState() {
    super.initState();
    _loadProjects();
  }

  Future<void> _loadProjects() async {
    setState(() {});
    await _projects.load(
      () => widget.bridge.botProjects(widget.machineId),
      () => setState(() {}),
      onRetry: () => setState(() {}),
    );
  }

  @override
  void dispose() {
    _projects.cancel();
    _feedback.clear();
    _source.dispose();
    super.dispose();
  }

  Future<void> _preview() async {
    final source = _source.text.trim();
    if (_busy || source.isEmpty) return;
    final finish = _feedback.begin(context);
    final git = RegExp(r'^(https://|ssh://|git@)[^\s]+$').hasMatch(source);
    if (widget.git
        ? !git
        : !(source.startsWith('/') || source.startsWith('~/'))) {
      setState(
        () => _error = widget.git
            ? 'Use an https or ssh git URL.'
            : 'Use a full folder path.',
      );
      return;
    }
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final found =
          jsonDecode(
                await widget.bridge.previewSkills(widget.machineId, source),
              )
              as List;
      if (mounted && _source.text.trim() == source) {
        setState(() {
          _found = found;
          _chosen = found.isEmpty ? null : found.first as Map<String, dynamic>;
          _previewSource = source;
        });
      }
    } catch (_) {
      finish("Couldn't preview the skill.");
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _install() async {
    if (_busy || _chosen == null || _previewSource != _source.text.trim()) {
      return;
    }
    final finish = _feedback.begin(context);
    final destination = _destination;
    setState(() {
      _busy = true;
      _installing = true;
      _error = null;
    });
    try {
      await widget.bridge.installSkill(
        widget.machineId,
        jsonEncode({
          'source': _previewSource,
          'name': _chosen!['name'],
          'git_commit': ?_chosen!['git_commit'],
          'scope': destination == null ? 'personal' : 'project',
          'project_directory_id': destination?.value,
        }),
      );
      if (mounted) {
        Navigator.of(
          context,
        ).pop(destination ?? const api.ProjectChoice(value: '', label: 'Yours'));
      }
    } catch (_) {
      if (mounted) {
        finish(
          widget.git
              ? "Couldn't install the skill. Preview it again."
              : "Couldn't install the skill.",
        );
      }
    } finally {
      if (mounted) {
        setState(() {
          _busy = false;
          _installing = false;
        });
      }
    }
  }

  Future<void> _pickPlace(List<api.ProjectChoice> projects) async {
    final chosen = await showPhoneChoiceSheet<String>(
      context,
      title: 'Install to',
      selected: _destination?.value ?? '',
      choices: [
        const PhoneChoice('', 'Yours', icon: 'user'),
        for (final project in projects)
          PhoneChoice(project.value, project.label, icon: 'folder'),
      ],
    );
    if (chosen == null || !mounted) return;
    _feedback.clear();
    setState(
      () => _destination = projects
          .where((project) => project.value == chosen)
          .firstOrNull,
    );
  }

  static String _bytes(int value) {
    if (value < 1024) return '$value B';
    if (value < 1024 * 1024) {
      return '${(value / 1024).toStringAsFixed(value < 10240 ? 1 : 0)} KB';
    }
    return '${(value / 1024 / 1024).toStringAsFixed(1)} MB';
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final chosen = _chosen;
    final found = _found;
    final projects = _projects.value;
    final mono = TextStyle(
      color: colors.textPrimary,
      fontFamily: 'Phone Mono',
      fontSize: 12.6,
    );
    final ready =
        !_busy && chosen != null && _previewSource == _source.text.trim();
    return PopScope(
      canPop: !_installing,
      child: Theme(
        data: Theme.of(context).copyWith(
          inputDecorationTheme: phoneFieldDecorationTheme(colors),
        ),
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxHeight: MediaQuery.sizeOf(context).height * .9,
          ),
          child: GrabberSheetBody(
            footer: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (found != null)
                  PhoneSettingsCard(
                    iconRows: true,
                    children: [
                      PhoneSettingsTile(
                        title: 'Install to',
                        iconWidget: const MockIcon('folder', size: 14.4),
                        value: _destination?.label ?? 'Yours',
                        onTap: _busy || projects == null
                            ? null
                            : () => unawaited(_pickPlace(projects)),
                      ),
                    ],
                  ),
                if (found != null) const SizedBox(height: 10.8),
                PhoneSheetAction(
                  label: _installing ? 'Installing…' : 'Install',
                  onPressed: ready ? _install : null,
                ),
              ],
            ),
            children: [
              PhoneSheetTitle(
                widget.git ? 'Install from git URL' : 'Install from folder',
              ),
              PhoneField(
                label: widget.git ? 'Git URL' : 'Folder',
                child: Row(
                  spacing: 7.2,
                  children: [
                    Expanded(
                      child: TextField(
                        controller: _source,
                        autofocus: true,
                        autocorrect: false,
                        enableSuggestions: false,
                        enabled: !_installing,
                        style: mono,
                        decoration: InputDecoration(
                          hintText: widget.git
                              ? 'https://github.com/owner/skills.git'
                              : '/home/you/skills/my-skill',
                        ),
                        onChanged: (_) {
                          _feedback.clear();
                          setState(() {
                            _found = null;
                            _chosen = null;
                            _error = null;
                          });
                        },
                        onSubmitted: (_) => _preview(),
                      ),
                    ),
                    PhoneRowButton(
                      label: 'Preview',
                      busy: _busy && found == null,
                      onPressed: _busy || _source.text.trim().isEmpty
                          ? null
                          : _preview,
                    ),
                  ],
                ),
              ),
              if (_error case final error?) SettingsNote(error, isError: true),
              if (found != null && _projects.retrying)
                Align(
                  alignment: Alignment.centerLeft,
                  child: PhoneRowButton(
                    label: 'Retry loading projects',
                    onPressed: _busy ? null : _loadProjects,
                  ),
                ),
              if (found != null) ...[
                const SizedBox(height: 14.4),
                PhoneField(
                  label: found.length == 1 ? 'Skill' : '${found.length} skills',
                  child: PhoneSettingsCard(
                    children: [
                      if (found.isEmpty)
                        const PhoneEmptyLine('No skills found'),
                      for (final raw in found)
                        if (raw case final Map<String, dynamic> item)
                          PhoneSettingsTile(
                            title: item['name'] as String,
                            subtitle: item['description'] as String?,
                            onTap: _busy
                                ? null
                                : () => setState(() => _chosen = item),
                            trailing: Row(
                              mainAxisSize: MainAxisSize.min,
                              spacing: 7.2,
                              children: [
                                if (item['has_scripts'] == true)
                                  const PhoneChip('Has scripts'),
                                SizedBox(
                                  width: 16,
                                  child: chosen?['name'] == item['name']
                                      ? MockIcon(
                                          'check',
                                          size: 15,
                                          color: colors.link,
                                        )
                                      : null,
                                ),
                              ],
                            ),
                          ),
                    ],
                  ),
                ),
              ],
              if (chosen != null) ...[
                const SizedBox(height: 14.4),
                PhoneField(
                  label: 'Files · ${chosen['total_files']}',
                  child: PhoneSettingsCard(
                    children: [
                      for (final file in chosen['files'] as List)
                        Padding(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 12.6,
                            vertical: 7.2,
                          ),
                          child: Row(
                            spacing: 10.8,
                            children: [
                              Expanded(
                                child: Text(
                                  file['path'] as String,
                                  overflow: TextOverflow.ellipsis,
                                  style: mono,
                                ),
                              ),
                              Text(
                                _bytes(file['bytes'] as int),
                                style: TextStyle(
                                  color: colors.textMuted,
                                  fontSize: 11.7,
                                ),
                              ),
                            ],
                          ),
                        ),
                      if ((chosen['total_files'] as int) >
                          (chosen['files'] as List).length)
                        PhoneEmptyLine(
                          '${(chosen['total_files'] as int) - (chosen['files'] as List).length} more',
                        ),
                    ],
                  ),
                ),
                const SizedBox(height: 14.4),
                PhoneField(
                  label: 'SKILL.md',
                  child: Container(
                    padding: const EdgeInsets.all(10.8),
                    decoration: BoxDecoration(
                      color: colors.canvas,
                      border: Border.all(color: colors.border),
                      borderRadius: BorderRadius.circular(7.2),
                    ),
                    child: SelectableText(
                      chosen['instructions'] as String,
                      style: mono,
                    ),
                  ),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}
