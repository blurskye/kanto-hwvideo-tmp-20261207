import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../composer/choice_page.dart';
import '../composer/model_choice_sheet.dart';
import '../mock_icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_shell.dart'
    show PhoneSettingsChoices, PhoneSettingsRoute;
import 'schedule_time.dart';
import 'secret_kinds.dart';
import 'settings_widgets.dart';

/// Who can be given a secret: shell commands, a proxy or an MCP server slot.
class SecretTarget {
  const SecretTarget({
    required this.consumer,
    required this.label,
    required this.machineOnly,
  });

  factory SecretTarget.fromJson(Map<String, dynamic> item) {
    final consumer = Map<String, dynamic>.from(item['consumer'] as Map);
    final label = item['label'] as String;
    final slot = consumer['slot'] as String;
    return SecretTarget(
      consumer: consumer,
      label: switch (consumer['kind']) {
        'tool_environment' => 'Shell commands',
        'proxy_password' => '$label · proxy password',
        _ => 'MCP $label · ${slot == 'BEARER_TOKEN' ? 'bearer token' : slot}',
      },
      machineOnly: item['machine_only'] == true,
    );
  }

  final Map<String, dynamic> consumer;
  final String label;

  /// Only one of your own secrets can fill it, never a project's or a bot's.
  final bool machineOnly;

  bool matches(Object? other) =>
      other is Map &&
      other['kind'] == consumer['kind'] &&
      other['id'] == consumer['id'] &&
      other['slot'] == consumer['slot'];
}

/// Every target a secret in [place] can be given to.
Future<List<SecretTarget>> secretTargets(
  KantoBridge bridge,
  String machineId,
  SecretPlace place,
) async {
  if (place.spaceId != null) return [];
  final targets = <SecretTarget>[];
  String? after;
  do {
    final page =
        jsonDecode(
              await bridge.secretConsumerCandidates(
                machineId,
                projectDirectoryId: place.projectId,
                after: after,
              ),
            )
            as Map<String, dynamic>;
    for (final item in (page['items'] as List).cast<Map<String, dynamic>>()) {
      final target = SecretTarget.fromJson(item);
      if (place.isYours || !target.machineOnly) targets.add(target);
    }
    after = page['next_after'] as String?;
  } while (after != null);
  return targets;
}

/// The secrets of one place, read the way its own list reads them.
Future<List<api.SecretRow>> readSecretPlace(
  KantoBridge bridge,
  String machineId,
  SecretPlace place,
) {
  if (place.botId case final bot?) return bridge.botSecrets(machineId, bot);
  if (place.projectId case final project?) {
    return bridge.projectSecrets(machineId, project);
  }
  return bridge.secretsList(machineId);
}

/// The value field: hidden, with a button that shows it while you check it.
class SecretInput extends StatefulWidget {
  const SecretInput({
    super.key,
    required this.controller,
    this.placeholder,
    this.autofocus = false,
    this.multiline = false,
    this.onChanged,
  });

  final TextEditingController controller;
  final String? placeholder;
  final bool autofocus;

  /// A private key is many lines; it is shown only while revealed.
  final bool multiline;
  final ValueChanged<String>? onChanged;

  @override
  State<SecretInput> createState() => _SecretInputState();
}

class _SecretInputState extends State<SecretInput> {
  bool _shown = false;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final lines = widget.multiline && _shown;
    return TextField(
      controller: widget.controller,
      autofocus: widget.autofocus,
      obscureText: !_shown,
      autocorrect: false,
      enableSuggestions: false,
      keyboardType: lines ? TextInputType.multiline : TextInputType.text,
      minLines: 1,
      maxLines: lines ? 6 : 1,
      onChanged: widget.onChanged,
      style: const TextStyle(fontFamily: 'Phone Mono'),
      decoration: InputDecoration(
        hintText: widget.placeholder,
        suffixIcon: IconButton(
          tooltip: _shown ? 'Hide' : 'Show',
          onPressed: () => setState(() => _shown = !_shown),
          icon: MockIcon(
            _shown ? 'eye-off' : 'eye',
            size: 16,
            color: colors.textMuted,
          ),
        ),
      ),
    );
  }
}

/// New secret: a sheet that saves one secret in its place and returns it.
/// From a bot's or a project's page [place] is fixed; from Settings › Secrets
/// it is picked from [projects] and [bots].
Future<api.SecretRow?> showNewSecretSheet(
  BuildContext context, {
  required KantoBridge bridge,
  required String machineId,
  required List<api.SecretRow> existing,
  SecretPlace? place,
  List<api.ProjectChoice> projects = const [],
  List<api.BotInfo> bots = const [],
}) => showPhoneSheet<api.SecretRow>(
  context: context,
  backgroundColor: KantoColors.of(context).panel,
  builder: (_) => _NewSecretSheet(
    bridge: bridge,
    machineId: machineId,
    existing: existing,
    place: place,
    projects: projects,
    bots: bots,
  ),
);

class _NewSecretSheet extends StatefulWidget {
  const _NewSecretSheet({
    required this.bridge,
    required this.machineId,
    required this.existing,
    required this.place,
    required this.projects,
    required this.bots,
  });

  final KantoBridge bridge;
  final String machineId;
  final List<api.SecretRow> existing;
  final SecretPlace? place;
  final List<api.ProjectChoice> projects;
  final List<api.BotInfo> bots;

  @override
  State<_NewSecretSheet> createState() => _NewSecretSheetState();
}

class _NewSecretSheetState extends State<_NewSecretSheet> {
  final _name = TextEditingController();
  final _value = TextEditingController();
  final _username = TextEditingController();
  final _note = TextEditingController();
  var _kind = SecretKind.token;
  late var _place = widget.place ?? const SecretPlace.yours();
  var _tried = false;
  var _saving = false;

  @override
  void dispose() {
    _name.dispose();
    _value.dispose();
    _username.dispose();
    _note.dispose();
    super.dispose();
  }

  String? get _problem {
    final name = _name.text.trim();
    if (name.isEmpty) return 'Give it a name.';
    if (secretNameTaken(name, _place, widget.existing)) {
      return 'That name is taken here.';
    }
    if (_kind == SecretKind.account && _username.text.trim().isEmpty) {
      return 'Add the login.';
    }
    if (_value.text.isEmpty) {
      return 'Add the ${valueLabel(_kind).toLowerCase()}.';
    }
    return null;
  }

  Future<void> _pickPlace() => showChoiceSheet<String>(
    context: context,
    title: 'Belongs to',
    searchable: true,
    items: [
      for (final option in secretPlaces(widget.projects, widget.bots))
        ChoiceItem(
          value: option.place.key,
          label: option.label,
          detail: option.detail,
        ),
    ],
    selected: _place.key,
    onPick: (key) async => setState(() => _place = SecretPlace.fromKey(key)),
  );

  Future<void> _save() async {
    setState(() => _tried = true);
    if (_problem != null || _saving) return;
    setState(() => _saving = true);
    final name = _name.text.trim();
    final place = _place;
    try {
      final saved = await widget.bridge.saveSecret(
        widget.machineId,
        jsonEncode({
          'id': 'secret-${DateTime.now().microsecondsSinceEpoch}',
          'expected_revision': null,
          'definition': {
            'name': name,
            'metadata': secretMetadata(
              _kind,
              username: _username.text,
              note: _note.text,
            ),
            'owner': place.toJson(),
            // A token or key saved under a command name is read by name in
            // the shell commands of the chats and bots it is given to.
            'consumers': [
              if (_kind != SecretKind.account && validShellName(name))
                shellConsumer,
            ],
            'expires_at': null,
          },
          'replacement': _value.text,
        }),
      );
      if (mounted) Navigator.of(context).pop(saved);
    } catch (_) {
      if (!mounted) return;
      setState(() => _saving = false);
      showPhoneBanner(context, "Couldn't add the secret.");
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final fixed = widget.place;
    final problem = _tried ? _problem : null;
    void changed(String _) {
      if (_tried) setState(() {});
    }

    return SafeArea(
      top: false,
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(16),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text('New secret', style: Theme.of(context).textTheme.titleMedium),
            if (fixed != null && !fixed.isYours)
              Padding(
                padding: const EdgeInsets.only(top: 2),
                child: Text(
                  'Only ${placeName(fixed, widget.projects, widget.bots)} '
                  'can use it',
                  style: TextStyle(color: colors.textMuted, fontSize: 13),
                ),
              ),
            const SizedBox(height: 14),
            Semantics(
              container: true,
              label: 'Kind',
              child: PhoneSettingsChoices<SecretKind>(
                referenceStyle: true,
                fontSize: 13,
                value: _kind,
                options: secretKinds,
                onChanged: (kind) => setState(() => _kind = kind),
              ),
            ),
            const SizedBox(height: 14),
            PhoneField(
              label: 'Name',
              child: TextField(
                controller: _name,
                autocorrect: false,
                enableSuggestions: false,
                onChanged: changed,
                decoration: InputDecoration(
                  hintText: switch (_kind) {
                    SecretKind.account => 'e.g. Shop login',
                    SecretKind.ssh => 'e.g. BUILD_BOX_SSH_KEY',
                    SecretKind.token => 'e.g. GITHUB_TOKEN',
                  },
                ),
              ),
            ),
            if (fixed == null) ...[
              const SizedBox(height: 14),
              PhoneField(
                label: 'Belongs to',
                child: OutlinedButton(
                  onPressed: _pickPlace,
                  style: OutlinedButton.styleFrom(
                    minimumSize: const Size.fromHeight(44),
                    alignment: Alignment.centerLeft,
                  ),
                  child: Row(
                    children: [
                      Expanded(
                        child: Text(
                          placeName(_place, widget.projects, widget.bots),
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(color: colors.textPrimary),
                        ),
                      ),
                      MockIcon('down', size: 14, color: colors.textMuted),
                    ],
                  ),
                ),
              ),
            ],
            const SizedBox(height: 14),
            if (_kind == SecretKind.account) ...[
              PhoneField(
                label: 'Login',
                child: TextField(
                  controller: _username,
                  autocorrect: false,
                  enableSuggestions: false,
                  keyboardType: TextInputType.emailAddress,
                  onChanged: changed,
                  decoration: const InputDecoration(
                    hintText: 'name@example.com',
                  ),
                ),
              ),
              const SizedBox(height: 14),
              PhoneField(
                label: 'Password',
                child: SecretInput(controller: _value, onChanged: changed),
              ),
              const SizedBox(height: 14),
              PhoneField(
                label: 'Note',
                child: TextField(
                  controller: _note,
                  minLines: 3,
                  maxLines: 8,
                  decoration: const InputDecoration(
                    hintText: 'Where it signs in, how to get past a second step',
                  ),
                ),
              ),
            ] else
              PhoneField(
                label: valueLabel(_kind),
                child: SecretInput(
                  controller: _value,
                  multiline: _kind == SecretKind.ssh,
                  onChanged: changed,
                  placeholder: _kind == SecretKind.ssh
                      ? 'Paste the private key'
                      : 'Paste the token',
                ),
              ),
            if (problem != null) ...[
              const SizedBox(height: 10),
              SettingsNote(problem, isError: true),
            ],
            const SizedBox(height: 16),
            FilledButton(
              onPressed: _saving ? null : _save,
              style: FilledButton.styleFrom(
                minimumSize: const Size.fromHeight(44),
              ),
              child: Text(_saving ? 'Adding…' : 'Add secret'),
            ),
          ],
        ),
      ),
    );
  }
}

/// Opens one secret's page over the current one.
Future<void> showSecretDetail(
  BuildContext context, {
  required KantoBridge bridge,
  required String machineId,
  required api.SecretRow secret,
  required List<api.SecretRow> all,
  List<api.ProjectChoice> projects = const [],
  List<api.BotInfo> bots = const [],
  ValueChanged<api.BotInfo>? onOpenBot,
}) => Navigator.of(context).push<void>(
  PhoneSettingsRoute<void>(
    reducedMotion: phoneReducedMotion(context),
    builder: (_) => SecretDetailPage(
      bridge: bridge,
      machineId: machineId,
      secret: secret,
      all: all,
      projects: projects,
      bots: bots,
      onOpenBot: onOpenBot,
    ),
  ),
);

/// One secret's page. It saves as you go: the name, login and note after a
/// pause, the place, expiry and what it is given to at once, and a new value
/// from its sheet. Revoke and Delete sit in the ••• menu.
class SecretDetailPage extends StatefulWidget {
  const SecretDetailPage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.secret,
    required this.all,
    this.projects = const [],
    this.bots = const [],
    this.onOpenBot,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.SecretRow secret;

  /// Every secret on the machine, for name clashes and overrides.
  final List<api.SecretRow> all;
  final List<api.ProjectChoice> projects;
  final List<api.BotInfo> bots;
  final ValueChanged<api.BotInfo>? onOpenBot;

  @override
  State<SecretDetailPage> createState() => _SecretDetailPageState();
}

class _SecretDetailPageState extends State<SecretDetailPage> {
  late api.SecretRow _row = widget.secret;
  late String _name;
  late SecretKind _kind;
  late String _username;
  late SecretPlace _place;
  int? _expires;
  late List<Map<String, dynamic>> _consumers;
  late final _note = TextEditingController();
  final _noteFocus = FocusNode();
  Timer? _noteTimer;
  final _targets = SettingsRead<List<SecretTarget>>();
  final _audit = SettingsRead<List<Map<String, dynamic>>>();
  final _feedback = PhoneSettingsFeedback();
  var _saved = false;
  Timer? _savedTimer;
  Future<void>? _saving;
  var _saveAgain = false;

  @override
  void initState() {
    super.initState();
    _adopt(_row);
    _noteFocus.addListener(() {
      if (!_noteFocus.hasFocus) _saveNote();
    });
    _loadTargets();
    _loadAudit();
  }

  @override
  void dispose() {
    _noteTimer?.cancel();
    if (_note.text.trim() != secretKind(_row).note) unawaited(_save());
    _savedTimer?.cancel();
    _feedback.clear();
    _targets.cancel();
    _audit.cancel();
    _noteFocus.dispose();
    _note.dispose();
    super.dispose();
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  void _adopt(api.SecretRow row) {
    final definition = secretDefinition(row);
    final (:kind, :username, :note) = secretKind(row);
    _row = row;
    _name = row.name;
    _kind = kind;
    _username = username;
    if (!_noteFocus.hasFocus) _note.text = note;
    _place = secretPlace(row);
    final expires = definition['expires_at'];
    _expires = expires is int ? expires : null;
    _consumers = [
      for (final consumer in definition['consumers'] as List? ?? const [])
        if (consumer is Map) Map<String, dynamic>.from(consumer),
    ];
  }

  void _loadTargets() => _targets.load(
    () => secretTargets(widget.bridge, widget.machineId, _place),
    _changed,
  );

  void _loadAudit() => _audit.load(() async {
    final page =
        jsonDecode(await widget.bridge.secretAudit(widget.machineId, _row.id))
            as Map<String, dynamic>;
    return (page['entries'] as List).cast<Map<String, dynamic>>();
  }, _changed);

  String? get _problem {
    if (_name.trim().isEmpty) return 'Give it a name.';
    if (secretNameTaken(_name, _place, widget.all, self: _row.id)) {
      return 'That name is taken there.';
    }
    if (_consumers.any(isShellConsumer) && !validShellName(_name.trim())) {
      return 'Use a valid environment variable name for shell commands.';
    }
    return null;
  }

  Map<String, dynamic> _definition() {
    final saved = secretDefinition(_row);
    return {
      'name': _name.trim(),
      // An old record without a kind keeps none until its kind is saved.
      if (saved['metadata'] != null || _kind != SecretKind.token)
        'metadata': secretMetadata(
          _kind,
          username: _username,
          note: _note.text,
        ),
      'owner': _place.toJson(),
      'consumers': _consumers,
      'expires_at': _expires,
    };
  }

  /// Saves the page under the row's revision; a second change while one save
  /// runs is saved right after it.
  Future<void> _save({String? replacement}) async {
    if (_problem != null) {
      setState(() {});
      return;
    }
    if (_saving != null && replacement == null) {
      _saveAgain = true;
      return _saving;
    }
    final run = _write(replacement);
    _saving = run;
    await run;
    _saving = null;
    if (_saveAgain && mounted) {
      _saveAgain = false;
      await _save();
    }
  }

  Future<void> _write(String? replacement) async {
    final finish = _feedback.begin(context);
    final bridge = widget.bridge;
    final sent = _row;
    try {
      final saved = await bridge.saveSecret(
        widget.machineId,
        jsonEncode({
          'id': sent.id,
          'expected_revision': sent.revision,
          'definition': _definition(),
          'replacement': replacement,
        }),
      );
      if (!mounted) return;
      setState(() {
        _row = saved;
        _saved = true;
      });
      _savedTimer?.cancel();
      _savedTimer = Timer(const Duration(milliseconds: 1600), () {
        if (mounted) setState(() => _saved = false);
      });
      _loadAudit();
    } catch (_) {
      if (!mounted) return;
      _saveAgain = false;
      api.SecretRow? latest;
      try {
        final rows = await readSecretPlace(
          bridge,
          widget.machineId,
          secretPlace(sent),
        );
        latest = rows.where((row) => row.id == sent.id).firstOrNull;
      } catch (_) {
        // Keep the page as it is; the banner says the save failed.
      }
      if (!mounted) return;
      final moved = latest != null && latest.revision != sent.revision;
      if (moved) setState(() => _adopt(latest!));
      finish(
        moved
            ? 'These settings changed elsewhere.'
            : "Couldn't save the secret.",
      );
    }
  }

  void _saveNote() {
    _noteTimer?.cancel();
    if (_note.text.trim() != secretKind(_row).note) unawaited(_save());
  }

  Future<void> _textSheet({
    required String title,
    required String label,
    required String value,
    required bool secret,
    String? hint,
    required void Function(String text) onSave,
  }) async {
    final field = TextEditingController(text: secret ? '' : value);
    await showPhoneSheet<void>(
      context: context,
      backgroundColor: KantoColors.of(context).panel,
      builder: (sheet) => DisposeWhenGone(
        notifiers: [field],
        child: StatefulBuilder(
          builder: (sheet, update) {
            final ready = secret
                ? field.text.isNotEmpty
                : field.text.trim().isNotEmpty;
            return SafeArea(
              top: false,
              child: SingleChildScrollView(
                padding: const EdgeInsets.all(16),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Text(title, style: Theme.of(sheet).textTheme.titleMedium),
                    const SizedBox(height: 14),
                    PhoneField(
                      label: label,
                      child: secret
                          ? SecretInput(
                              controller: field,
                              autofocus: true,
                              multiline: _kind == SecretKind.ssh,
                              onChanged: (_) => update(() {}),
                            )
                          : TextField(
                              controller: field,
                              autofocus: true,
                              autocorrect: false,
                              style: const TextStyle(fontFamily: 'Phone Mono'),
                              onChanged: (_) => update(() {}),
                            ),
                    ),
                    if (hint != null)
                      Padding(
                        padding: const EdgeInsets.only(top: 6),
                        child: Text(
                          hint,
                          style: TextStyle(
                            color: KantoColors.of(sheet).textMuted,
                            fontSize: 12,
                          ),
                        ),
                      ),
                    const SizedBox(height: 16),
                    FilledButton(
                      onPressed: ready
                          ? () {
                              onSave(field.text);
                              Navigator.of(sheet).pop();
                            }
                          : null,
                      style: FilledButton.styleFrom(
                        minimumSize: const Size.fromHeight(44),
                      ),
                      child: const Text('Save'),
                    ),
                  ],
                ),
              ),
            );
          },
        ),
      ),
    );
  }

  Future<void> _rename() => _textSheet(
    title: 'Name',
    label: 'Name',
    value: _name,
    secret: false,
    onSave: (text) {
      setState(() => _name = text.trim());
      unawaited(_save());
    },
  );

  Future<void> _changeLogin() => _textSheet(
    title: 'Login',
    label: 'Login',
    value: _username,
    secret: false,
    onSave: (text) {
      setState(() => _username = text.trim());
      unawaited(_save());
    },
  );

  Future<void> _replaceValue() => _textSheet(
    title: 'New ${valueLabel(_kind).toLowerCase()}',
    label: valueLabel(_kind),
    value: '',
    secret: true,
    hint: _version == null ? null : 'Saved as version ${_version! + 1}',
    onSave: (text) => unawaited(_save(replacement: text)),
  );

  Future<void> _pickPlace() => showChoiceSheet<String>(
    context: context,
    title: 'Belongs to',
    searchable: true,
    items: [
      for (final option in secretPlaces(widget.projects, widget.bots))
        ChoiceItem(
          value: option.place.key,
          label: option.label,
          detail: option.detail,
        ),
    ],
    selected: _place.key,
    onPick: (key) async {
      final place = SecretPlace.fromKey(key);
      if (place == _place) return;
      final targets = _targets.value ?? const <SecretTarget>[];
      setState(() {
        _place = place;
        // A project's or a bot's secret can't fill a machine-wide slot.
        if (!place.isYours) {
          _consumers.removeWhere(
            (consumer) => targets.any(
              (target) => target.machineOnly && target.matches(consumer),
            ),
          );
        }
      });
      _loadTargets();
      await _save();
    },
  );

  Future<void> _pickExpiry() {
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    final saved = _expires;
    return showChoiceSheet<int>(
      context: context,
      title: 'Expires',
      items: [
        const ChoiceItem(value: 0, label: 'Never'),
        if (saved != null)
          ChoiceItem(value: saved, label: dayAndTime(saved, DateTime.now())),
        for (final (days, label) in const [
          (30, 'In 30 days'),
          (90, 'In 90 days'),
          (365, 'In a year'),
        ])
          ChoiceItem(value: now + days * 86400, label: label),
      ],
      selected: saved ?? 0,
      onPick: (at) async {
        setState(() => _expires = at == 0 ? null : at);
        await _save();
      },
    );
  }

  void _give(SecretTarget target, bool on) {
    setState(() {
      _consumers.removeWhere(target.matches);
      if (on) _consumers.add(target.consumer);
    });
    unawaited(_save());
  }

  void _ungive(Map<String, dynamic> consumer) {
    setState(() => _consumers.remove(consumer));
    unawaited(_save());
  }

  Future<void> _change({required bool remove}) async {
    final name = _row.name;
    final confirmed = await confirmPhoneAction(
      context: context,
      title: remove ? 'Delete $name?' : 'Revoke $name?',
      message: '$name stops being used right away.',
      confirmLabel: remove ? 'Delete' : 'Revoke',
    );
    if (!confirmed || !mounted) return;
    final finish = _feedback.begin(context);
    final bridge = widget.bridge;
    try {
      if (remove) {
        await bridge.deleteSecret(widget.machineId, _row.id, _row.revision);
        if (mounted) Navigator.of(context).pop();
        return;
      }
      await bridge.revokeSecret(widget.machineId, _row.id, _row.revision);
      final rows = await readSecretPlace(bridge, widget.machineId, _place);
      final latest = rows.where((row) => row.id == _row.id).firstOrNull;
      if (!mounted) return;
      if (latest != null) setState(() => _adopt(latest));
      _loadAudit();
    } catch (_) {
      finish(remove ? "Couldn't delete the secret." : "Couldn't revoke it.");
    }
  }

  /// How many values it has held, while its whole history is in view.
  int? get _version {
    final entries = _audit.value;
    if (entries == null) return null;
    final count = entries
        .where((entry) => {'created', 'replaced'}.contains(entry['action']))
        .length;
    return count == 0 ? null : count;
  }

  String _activity(Map<String, dynamic> entry) {
    final revision = (entry['reference'] as Map?)?['revision'];
    return switch (entry['action']) {
      'created' || 'replaced' => _savedLine(entry),
      'metadata_changed' => 'Details updated · value withheld',
      'revoked' => 'Revoked · value withheld',
      'deleted' => 'Deleted · value withheld',
      'resolved' => 'Used · value withheld',
      _ => 'Changed · revision $revision',
    };
  }

  String _savedLine(Map<String, dynamic> entry) {
    final entries = _audit.value ?? const [];
    final values = entries.reversed
        .where((other) => {'created', 'replaced'}.contains(other['action']))
        .toList();
    final version = values.indexOf(entry) + 1;
    return 'Saved · version $version · value withheld';
  }

  List<api.BotInfo> get _users {
    final place = _place;
    if (place.spaceId != null) return [];
    if (place.botId case final id?) {
      return [
        for (final bot in widget.bots)
          if (bot.id == id) bot,
      ];
    }
    if (place.projectId case final id?) {
      return [
        for (final bot in widget.bots)
          if (bot.projects.rows.any((grant) => grant.projectId == id) ||
              bot.projects.anyProject)
            bot,
      ];
    }
    return [
      for (final bot in widget.bots)
        if (bot.secrets.any((grant) => grant.id == _row.id)) bot,
    ];
  }

  Widget _value(String text) {
    final colors = KantoColors.of(context);
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 170),
          child: Text(
            text,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(color: colors.textMuted, fontSize: 13),
          ),
        ),
        const SizedBox(width: 6),
        MockIcon('right', size: 14, color: colors.textMuted),
      ],
    );
  }

  Widget _plain(String text) => Text(
    text,
    style: TextStyle(color: KantoColors.of(context).textMuted, fontSize: 13),
  );

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final problem = _problem;
    final targets = _targets.value;
    final audit = _audit.value;
    final users = _users;
    final mark = switch (_row.state) {
      'Revoked' => 'Revoked',
      'Expired' => 'Expired',
      'Unavailable' => 'Missing',
      _ => null,
    };
    final placeLabel = placeName(_place, widget.projects, widget.bots);
    final line = [
      _kind == SecretKind.account && _username.isNotEmpty
          ? 'Account · $_username'
          : kindLabel(_kind),
      placeLabel,
    ].join(' · ');
    final gone = [
      for (final consumer in _consumers)
        if (targets != null && !targets.any((t) => t.matches(consumer)))
          consumer,
    ];
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: _name.isEmpty ? 'Secret' : _name,
      actions: [
        PhoneSavedMark(on: _saved),
        PopupMenuButton<String>(
          tooltip: 'More actions',
          icon: const MockIcon('more', size: 18),
          onSelected: (action) => _change(remove: action == 'delete'),
          itemBuilder: (_) => [
            if (_row.state != 'Revoked')
              const PopupMenuItem(value: 'revoke', child: Text('Revoke')),
            PopupMenuItem(
              value: 'delete',
              child: Text(
                'Delete secret',
                style: TextStyle(color: colors.danger),
              ),
            ),
          ],
        ),
      ],
      children: [
        Semantics(
          button: true,
          label: 'Rename $_name',
          excludeSemantics: true,
          child: InkWell(
            onTap: _rename,
            borderRadius: BorderRadius.circular(8),
            child: Padding(
              padding: const EdgeInsets.fromLTRB(4, 8, 4, 0),
              child: Row(
                children: [
                  Container(
                    width: 48,
                    height: 48,
                    decoration: BoxDecoration(
                      color: colors.raised,
                      borderRadius: BorderRadius.circular(12),
                    ),
                    alignment: Alignment.center,
                    child: MockIcon(
                      _kind == SecretKind.account ? 'users' : 'key',
                      size: 20,
                    ),
                  ),
                  const SizedBox(width: 14),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Row(
                          children: [
                            Flexible(
                              child: Text(
                                _name,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: TextStyle(
                                  color: colors.textPrimary,
                                  fontFamily: 'Phone Mono',
                                  fontSize: 17,
                                  fontWeight: FontWeight.w600,
                                ),
                              ),
                            ),
                            if (mark != null) ...[
                              const SizedBox(width: 8),
                              Text(
                                mark,
                                style: TextStyle(
                                  color: colors.danger,
                                  fontSize: 12,
                                ),
                              ),
                            ],
                          ],
                        ),
                        const SizedBox(height: 4),
                        Text(
                          line,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(
                            color: colors.textSecondary,
                            fontSize: 14,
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
        const SizedBox(height: 24),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Value',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              if (_kind == SecretKind.account)
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'Login',
                  iconWidget: const MockIcon('user', size: 16),
                  trailing: _value(_username.isEmpty ? 'None' : _username),
                  onTap: _changeLogin,
                ),
              PhoneSettingsTile(
                referenceStyle: true,
                title: valueLabel(_kind),
                iconWidget: const MockIcon('key', size: 16),
                trailing: _value(
                  _version == null ? 'Replace' : 'Version $_version',
                ),
                onTap: _replaceValue,
              ),
            ],
          ),
        ),
        if (_kind == SecretKind.account)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Note',
            child: TextField(
              controller: _note,
              focusNode: _noteFocus,
              minLines: 3,
              maxLines: 10,
              onChanged: (_) {
                _noteTimer?.cancel();
                _noteTimer = Timer(
                  const Duration(milliseconds: 600),
                  _saveNote,
                );
              },
              decoration: const InputDecoration(
                hintText: 'Where it signs in, how to get past a second step',
              ),
            ),
          ),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Where',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'Belongs to',
                iconWidget: const MockIcon('folder', size: 16),
                // This editor can move only between owners it lists.
                trailing: _place.botId != null || _place.spaceId != null
                    ? _plain(placeLabel)
                    : _value(placeLabel),
                onTap: _place.botId != null || _place.spaceId != null
                    ? null
                    : _pickPlace,
              ),
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'Expires',
                iconWidget: const MockIcon('calendar', size: 16),
                trailing: _value(
                  _expires == null
                      ? 'Never'
                      : dayAndTime(_expires!, DateTime.now()),
                ),
                onTap: _pickExpiry,
              ),
            ],
          ),
        ),
        if (users.isNotEmpty)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Used by',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                for (final bot in users)
                  PhoneSettingsTile(
                    referenceStyle: true,
                    title: bot.name,
                    subtitle: bot.tag.isEmpty ? 'Bot' : bot.tag,
                    iconWidget: BotAvatar(
                      seed: faceSeed(bot),
                      picture: bot.icon,
                      size: 27,
                    ),
                    onTap: widget.onOpenBot == null
                        ? null
                        : () => widget.onOpenBot!(bot),
                  ),
              ],
            ),
          ),
        if (targets != null && (targets.isNotEmpty || gone.isNotEmpty))
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Give to',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                for (final target in targets)
                  PhoneSettingsTile(
                    referenceStyle: true,
                    title: target.label,
                    iconWidget: MockIcon(
                      target.consumer['kind'] == 'tool_environment'
                          ? 'terminal'
                          : 'plug',
                      size: 16,
                    ),
                    trailing: Semantics(
                      label: target.label,
                      child: PhoneSettingsSwitch(
                        value: _consumers.any(target.matches),
                        onChanged: (on) => _give(target, on),
                      ),
                    ),
                  ),
                for (final consumer in gone)
                  PhoneSettingsTile(
                    referenceStyle: true,
                    title: _goneLabel(consumer),
                    subtitle: 'Not available',
                    iconWidget: const MockIcon('plug', size: 16),
                    trailing: IconButton(
                      tooltip: 'Remove ${_goneLabel(consumer)}',
                      onPressed: () => _ungive(consumer),
                      icon: MockIcon('x', size: 14, color: colors.textMuted),
                    ),
                  ),
              ],
            ),
          ),
        if (audit != null)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Activity',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                for (final entry in audit.take(8))
                  PhoneSettingsTile(
                    referenceStyle: true,
                    title: _activity(entry),
                    iconWidget: const MockIcon('activity', size: 16),
                  ),
                if (audit.isEmpty) const PhoneEmptyLine('No activity yet'),
              ],
            ),
          ),
        if (problem != null) SettingsNote(problem, isError: true),
      ],
    );
  }

  String _goneLabel(Map<String, dynamic> consumer) =>
      switch (consumer['kind']) {
        'mcp_environment' => 'A deleted MCP server',
        'hook_environment' => 'A deleted hook',
        'connector_credential' => 'A deleted connector',
        'proxy_password' => 'A deleted proxy',
        _ => 'Something deleted',
      };
}
