// Settings › Prompts: the prompt library any agent or bot can use, linked or
// as a copy, or that every agent and bot gets. After the mock's
// prompts/PromptsPanel and prompts/PromptDetail. No icons: a prompt is its
// words.
import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'extensions_mcp_page.dart';
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'prompt_library.dart';
import 'settings_widgets.dart';

const _fillIns = ['today', 'project', 'bot', 'agent', 'budget', 'user'];
const _extensionPage = 10;

/// Opens one library prompt on its own page, as a stack's "Edit in library"
/// does.
Future<void> openLibraryPrompt(
  BuildContext context, {
  required KantoBridge bridge,
  required String machineId,
  required String id,
}) async {
  final library = PromptLibrary(bridge: bridge, machineId: machineId)
    ..start();
  try {
    await Navigator.of(context).push(
      phonePanelRoute(
        context,
        builder: (_) => PromptDetailPage(library: library, id: id),
      ),
    );
  } finally {
    library.dispose();
  }
}

class PromptsPage extends StatefulWidget {
  const PromptsPage({super.key, required this.bridge, this.machineId});

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<PromptsPage> createState() => _PromptsPageState();
}

class _PromptsPageState extends State<PromptsPage> {
  late String? _machineId = widget.machineId;
  PromptLibrary? _library;
  final _feedback = PhoneSettingsFeedback();
  List<api.PhoneExtensionView>? _extensions;
  String? _extensionsAfter;
  String? _extensionsProblem;
  bool _loadingMore = false;
  int _shown = _extensionPage;
  int _resource = 0;
  String _query = '';

  @override
  void initState() {
    super.initState();
    _open();
  }

  @override
  void didUpdateWidget(PromptsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _select(widget.machineId);
    }
  }

  @override
  void dispose() {
    _library?.dispose();
    _feedback.clear();
    super.dispose();
  }

  void _open() {
    final machineId = _machineId;
    if (machineId == null) return;
    _library = PromptLibrary(bridge: widget.bridge, machineId: machineId)
      ..addListener(_changed)
      ..start();
    unawaited(_loadExtensions());
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  void _select(String? machineId) {
    _resource++;
    _library?.dispose();
    _library = null;
    _extensions = null;
    _extensionsAfter = null;
    _extensionsProblem = null;
    _shown = _extensionPage;
    setState(() => _machineId = machineId);
    _open();
  }

  Future<void> _refresh() async {
    await Future.wait([
      ?_library?.refresh(),
      if (!_loadingMore) _loadExtensions(),
    ]);
  }

  /// Instructions from extensions, read a page at a time.
  Future<void> _loadExtensions({bool more = false}) async {
    final machineId = _machineId;
    if (machineId == null) return;
    final resource = _resource;
    if (more) setState(() => _loadingMore = true);
    try {
      final page = await widget.bridge.extensionsList(
        machineId,
        after: more ? _extensionsAfter : null,
      );
      if (!mounted || resource != _resource) return;
      setState(() {
        _extensions = [
          if (more) ...?_extensions,
          for (final extension in page.items)
            if (extension.kind == 'Instructions') extension,
        ];
        _extensionsAfter = page.nextAfter;
        _extensionsProblem = null;
        if (more) _shown += _extensionPage;
      });
    } catch (_) {
      if (!mounted || resource != _resource) return;
      setState(
        () => _extensionsProblem = more
            ? "Couldn't load more. Nothing changed."
            : "Couldn't load installed instructions.",
      );
    } finally {
      if (mounted && resource == _resource && more) {
        setState(() => _loadingMore = false);
      }
    }
  }

  Future<void> _useExtension(api.PhoneExtensionView extension, bool on) async {
    final machineId = _machineId;
    if (machineId == null) return;
    final resource = _resource;
    final finish = _feedback.begin(context);
    try {
      final saved = await widget.bridge.configureExtension(
        machineId,
        extension.reference,
        enabled: extension.enabled,
        grantedTools: extension.grantedTools,
        instructionsGranted: on,
      );
      if (!mounted || resource != _resource) return;
      setState(() {
        _extensions = [
          for (final each in _extensions ?? const <api.PhoneExtensionView>[])
            each.reference == extension.reference ? saved : each,
        ];
      });
    } catch (_) {
      finish(PhoneSettingsFeedback.saveFailure);
    }
  }

  void _openExtensions() {
    final route = phonePanelRoute(
      context,
      builder: (_) =>
          ExtensionsMcpPage(bridge: widget.bridge, machineId: _machineId),
    );
    unawaited(Navigator.of(context).push(route));
  }

  void _openPrompt(String? id) {
    final library = _library;
    if (library == null) return;
    final route = phonePanelRoute(
      context,
      builder: (_) => PromptDetailPage(library: library, id: id),
    );
    unawaited(Navigator.of(context).push(route));
  }

  @override
  Widget build(BuildContext context) => PhoneSettingsDetail(
    referenceStyle: true,
    title: 'Prompts',
    surfaceColor: focusSettingsBackground(context),
    onRefresh: _refresh,
    machinePicker: PhoneSettingsMachinePicker(
      bridge: widget.bridge,
      value: _machineId,
      referenceStyle: true,
      onChanged: _select,
    ),
    children: [
      if (_machineId == null)
        const SettingsNote('No machine is chosen.')
      else if (_library?.value case final library?) ...[
        PhoneSearchField(
          hint: 'Search prompts',
          onChanged: (value) =>
              setState(() => _query = value.trim().toLowerCase()),
        ),
        const SizedBox(height: 12),
        _prompts(library),
        if (_query.isEmpty) ..._fromExtensions(),
        const SettingsNote(
          'A project’s AGENTS.md is read from its folder and sent just '
          'before memory.md.',
        ),
      ],
    ],
  );

  Widget _prompts(api.PhonePromptLibrary library) {
    final rows =
        [
          for (final prompt in library.prompts)
            if ('${prompt.name} ${prompt.body}'.toLowerCase().contains(_query))
              prompt,
        ]..sort(
          (a, b) => a.name.toLowerCase().compareTo(b.name.toLowerCase()),
        );
    return PhoneSettingsSection(
      referenceStyle: true,
      title: 'Prompts',
      child: PhoneSettingsCard(
        children: [
          for (final prompt in rows)
            PhoneSettingsTile(
              referenceStyle: true,
              title: prompt.name,
              subtitle: _library!.usersOf(prompt),
              onTap: () => _openPrompt(prompt.id),
            ),
          if (rows.isEmpty) const PhoneEmptyLine('No prompts match'),
          PhoneAddRow(label: 'New prompt', onTap: () => _openPrompt(null)),
        ],
      ),
    );
  }

  List<Widget> _fromExtensions() {
    final colors = KantoColors.of(context);
    final extensions = _extensions ?? const <api.PhoneExtensionView>[];
    final shown = extensions.take(_shown).toList();
    final more = extensions.length > _shown || _extensionsAfter != null;
    if (shown.isEmpty && _extensionsProblem == null) return const [];
    return [
      PhoneSettingsSection(
        referenceStyle: true,
        title: 'From extensions',
        bottomSpacing: _extensionsProblem == null ? 26 : 0,
        child: PhoneSettingsCard(
          iconRows: true,
          children: [
            for (final extension in shown)
              PhoneSettingsTile(
                referenceStyle: true,
                title: extension.name,
                iconWidget: MockIcon(
                  'book',
                  size: 18,
                  color: colors.textSecondary,
                ),
                subtitle: extension.enabled
                    ? 'Version ${extension.version}'
                    : 'Turn it on in Extensions first',
                onTap: extension.enabled ? null : _openExtensions,
                trailing: MergeSemantics(
                  child: Semantics(
                    label: 'Use ${extension.name}',
                    child: PhoneSettingsSwitch(
                      value: extension.enabled && extension.instructionsGranted,
                      onChanged: extension.enabled
                          ? (on) => unawaited(_useExtension(extension, on))
                          : null,
                    ),
                  ),
                ),
              ),
            if (more)
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'Show more',
                iconWidget: MockIcon(
                  'down',
                  size: 18,
                  color: colors.textSecondary,
                ),
                onTap: _loadingMore
                    ? null
                    : () {
                        if (extensions.length > _shown) {
                          setState(() => _shown += _extensionPage);
                        } else {
                          unawaited(_loadExtensions(more: true));
                        }
                      },
              ),
          ],
        ),
      ),
      if (_extensionsProblem case final problem?)
        Padding(
          padding: const EdgeInsets.only(top: 6, bottom: 20),
          child: SettingsNote(problem),
        ),
    ];
  }
}

/// Settings › Prompts / `<name>`: one library prompt. Whether every agent and
/// bot gets it, then its words on a blank canvas. An existing prompt saves as
/// it changes; a new one has Cancel / Add prompt.
class PromptDetailPage extends StatefulWidget {
  const PromptDetailPage({super.key, required this.library, this.id});

  final PromptLibrary library;

  /// Null for a new prompt.
  final String? id;

  @override
  State<PromptDetailPage> createState() => _PromptDetailPageState();
}

class _PromptDetailPageState extends State<PromptDetailPage> {
  late final _id = widget.id ?? newPromptId('p');
  final _name = TextEditingController();
  final _body = TextEditingController();
  final _bodyFocus = FocusNode();
  final _feedback = PhoneSettingsFeedback();
  var _everyone = <api.PhonePromptPart>[];
  api.LibraryPromptRow? _original;
  String _savedKey = '';
  Timer? _pause;
  Timer? _savedFade;
  Timer? _copiedFade;
  bool _saved = false;
  bool _copied = false;
  bool _busy = false;
  bool _leaving = false;

  bool get _editing => widget.id != null;

  PromptLibrary get _library => widget.library;

  @override
  void initState() {
    super.initState();
    _library.addListener(_libraryChanged);
    _bodyFocus.addListener(() {
      if (!_bodyFocus.hasFocus) unawaited(_commit());
    });
    _fill();
  }

  @override
  void dispose() {
    _library.removeListener(_libraryChanged);
    _pause?.cancel();
    _savedFade?.cancel();
    _copiedFade?.cancel();
    _feedback.clear();
    _name.dispose();
    _body.dispose();
    _bodyFocus.dispose();
    super.dispose();
  }

  void _libraryChanged() {
    _fill();
    if (mounted) setState(() {});
  }

  /// Fills the page once the prompt is read; a prompt deleted elsewhere
  /// closes it.
  void _fill() {
    if (!_editing || _leaving || _library.value == null) return;
    final prompt = _library.prompt(_id);
    if (prompt == null) {
      _leaving = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) Navigator.of(context).maybePop();
      });
      return;
    }
    if (_original != null) return;
    _original = prompt;
    _name.text = prompt.name;
    _body.text = prompt.body;
    _everyone = [...prompt.everyone];
    _savedKey = _key;
  }

  String get _key => [
    _name.text.trim(),
    _body.text,
    for (final part in _everyone) part.name,
  ].join('\n');

  bool get _valid => _name.text.trim().isNotEmpty;

  api.LibraryPromptRow _row() => api.LibraryPromptRow(
    id: _id,
    name: _name.text.trim(),
    // A new prompt starts in the system prompt; one saved keeps its part.
    part_: _original?.part_ ?? api.PhonePromptPart.system,
    body: _body.text,
    everyone: [
      for (final part in api.PhonePromptPart.values)
        if (_everyone.contains(part)) part,
    ],
  );

  void _textEdited(String _) {
    _feedback.clear();
    setState(() {});
    _pause?.cancel();
    if (_editing) {
      _pause = Timer(const Duration(milliseconds: 600), _commit);
    }
  }

  void _setEveryone(api.PhonePromptPart part, bool on) {
    setState(() {
      _everyone = [
        for (final each in api.PhonePromptPart.values)
          if (each == part ? on : _everyone.contains(each)) each,
      ];
    });
    if (_editing) unawaited(_commit());
  }

  /// Saves what changed since the last save.
  Future<void> _commit({bool leaving = false}) async {
    _pause?.cancel();
    if (!_editing || _original == null || !_valid || _key == _savedKey) {
      return;
    }
    final key = _key;
    _savedKey = key;
    final finish = leaving || !mounted ? null : _feedback.begin(context);
    final failure = await _library.save(_row());
    if (failure != null) {
      if (_savedKey == key) _savedKey = '';
      finish?.call(failure);
      return;
    }
    if (leaving || !mounted) return;
    _savedFade?.cancel();
    setState(() => _saved = true);
    _savedFade = Timer(const Duration(milliseconds: 1600), () {
      if (mounted) setState(() => _saved = false);
    });
  }

  bool get _dirty =>
      !_editing &&
      (_name.text.trim().isNotEmpty ||
          _body.text.isNotEmpty ||
          _everyone.isNotEmpty);

  Future<void> _close() async {
    if (_busy) return;
    if (_dirty) {
      final discard = await confirmPhoneAction(
        context: context,
        title: 'Discard this prompt?',
        message: "It hasn't been added yet.",
        confirmLabel: 'Discard',
      );
      if (!discard || !mounted) return;
    }
    _leaving = true;
    Navigator.of(context).pop();
  }

  Future<void> _add() async {
    if (!_valid || _busy) return;
    final finish = _feedback.begin(context);
    setState(() => _busy = true);
    final failure = await _library.save(_row());
    if (!mounted) return;
    setState(() => _busy = false);
    if (failure != null) {
      finish(failure);
      return;
    }
    _replaceWith(_id);
  }

  void _replaceWith(String id) {
    _leaving = true;
    final library = _library;
    unawaited(
      Navigator.of(context).pushReplacement(
        phonePanelRoute(
          context,
          builder: (_) => PromptDetailPage(library: library, id: id),
        ),
      ),
    );
  }

  Future<void> _duplicate() async {
    final original = _original;
    if (original == null) return;
    await _commit();
    if (!mounted) return;
    final finish = _feedback.begin(context);
    final name = _name.text.trim().isEmpty ? original.name : _name.text.trim();
    final copy = api.LibraryPromptRow(
      id: newPromptId('p'),
      name: '$name copy',
      part_: original.part_,
      body: _body.text,
      everyone: const [],
    );
    final failure = await _library.save(copy);
    if (!mounted) return;
    if (failure != null) {
      finish(failure);
      return;
    }
    _replaceWith(copy.id);
  }

  Future<void> _delete() async {
    final original = _original;
    if (original == null) return;
    await _commit();
    if (!mounted) return;
    final name = _name.text.trim().isEmpty ? original.name : _name.text.trim();
    final list = promptNameList(_library.holdersOf(original.id));
    final said = [
      if (_everyone.isNotEmpty) 'Every agent and bot stops getting it.',
      if (list.isNotEmpty) 'It goes from $list.',
    ];
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Delete $name?',
      message: said.isEmpty
          ? 'It is not used anywhere.'
          : '${said.join(' ')} Copies stay as written text.',
      confirmLabel: 'Delete',
    );
    if (!confirmed || !mounted) return;
    final finish = _feedback.begin(context);
    _leaving = true;
    final failure = await _library.delete(original.id);
    if (!mounted) return;
    if (failure != null) {
      _leaving = false;
      finish(failure);
      return;
    }
    Navigator.of(context).pop();
  }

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
          Flexible(
            child: Text(
              label,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(
                color: danger ? colors.danger : colors.textPrimary,
                fontSize: 15,
              ),
            ),
          ),
        ],
      ),
    );
    final name = _original?.name ?? 'prompt';
    return PopupMenuButton<VoidCallback>(
      tooltip: 'More actions',
      icon: MockIcon('more', size: 18, color: colors.textSecondary),
      onSelected: (run) {
        _feedback.clear();
        run();
      },
      itemBuilder: (_) => [
        item('Duplicate', 'copy', () => unawaited(_duplicate())),
        item(
          'Delete $name',
          'trash',
          () => unawaited(_delete()),
          danger: true,
        ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final ready = !_editing || _original != null;
    return PopScope(
      canPop: _editing || !_dirty,
      onPopInvokedWithResult: (didPop, _) {
        if (didPop) {
          _leaving = true;
          unawaited(_commit(leaving: true));
        } else {
          unawaited(_close());
        }
      },
      child: PhoneSettingsDetail(
        referenceStyle: true,
        title: _editing ? (_library.prompt(_id)?.name ?? '') : 'New prompt',
        surfaceColor: focusSettingsBackground(context),
        actions: _editing && ready
            ? [PhoneSavedMark(on: _saved), _menu(colors)]
            : null,
        children: [
          if (ready) ...[
            PhoneField(
              label: 'Name',
              child: TextField(
                controller: _name,
                autofocus: !_editing,
                textInputAction: TextInputAction.next,
                onChanged: _textEdited,
                onSubmitted: (_) => _bodyFocus.requestFocus(),
                decoration: InputDecoration(
                  hintText: _editing ? 'Name' : 'Name your prompt',
                ),
              ),
            ),
            const SizedBox(height: 22),
            PhoneSettingsSection(
              referenceStyle: true,
              title: 'Every agent and bot',
              child: PhoneSettingsCard(
                children: [
                  for (final (part, label) in const [
                    (api.PhonePromptPart.system, 'In the system prompt'),
                    (api.PhonePromptPart.reminder, 'In the reminder prompt'),
                  ])
                    PhoneSettingsTile(
                      referenceStyle: true,
                      title: label,
                      trailing: MergeSemantics(
                        child: Semantics(
                          label:
                              'Every agent and bot gets it in the '
                              '${part.name} prompt',
                          child: PhoneSettingsSwitch(
                            value: _everyone.contains(part),
                            onChanged: (on) => _setEveryone(part, on),
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ),
            _canvas(colors),
            if (!_editing) ...[
              const SizedBox(height: 18),
              Row(
                mainAxisAlignment: MainAxisAlignment.end,
                spacing: 8,
                children: [
                  OutlinedButton(
                    onPressed: _busy ? null : _close,
                    child: const Text('Cancel'),
                  ),
                  FilledButton(
                    onPressed: _valid && !_busy ? _add : null,
                    child: const Text('Add prompt'),
                  ),
                ],
              ),
            ],
          ],
        ],
      ),
    );
  }

  /// The words on a blank canvas, with Copy at its top right.
  Widget _canvas(KantoColors colors) => Stack(
    children: [
      TextField(
        controller: _body,
        focusNode: _bodyFocus,
        onChanged: _textEdited,
        minLines: 10,
        maxLines: null,
        keyboardType: TextInputType.multiline,
        style: TextStyle(color: colors.textPrimary, fontSize: 15, height: 1.5),
        decoration: InputDecoration(
          hintText:
              'Write the prompt. '
              '${_fillIns.map((name) => '{{$name}}').join(', ')} are filled '
              "in when it's sent.",
          hintMaxLines: 4,
          border: InputBorder.none,
          enabledBorder: InputBorder.none,
          focusedBorder: InputBorder.none,
          filled: false,
          contentPadding: const EdgeInsets.fromLTRB(4, 4, 44, 4),
        ),
      ),
      if (_body.text.trim().isNotEmpty)
        Positioned(
          top: 0,
          right: 0,
          child: IconButton(
            tooltip: _copied ? 'Copied' : 'Copy prompt',
            icon: MockIcon(
              _copied ? 'check' : 'copy',
              size: 16,
              color: colors.textMuted,
            ),
            onPressed: () {
              unawaited(Clipboard.setData(ClipboardData(text: _body.text)));
              _copiedFade?.cancel();
              setState(() => _copied = true);
              _copiedFade = Timer(const Duration(milliseconds: 1200), () {
                if (mounted) setState(() => _copied = false);
              });
            },
          ),
        ),
    ],
  );
}
