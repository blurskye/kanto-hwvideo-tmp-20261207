import 'dart:async';

import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../action_feedback.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../composer/choice_page.dart';
import '../composer/model_choice_sheet.dart' show showChoiceSheet;
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'agents_page.dart';
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_shell.dart';
import 'prompts_page.dart' show openLibraryPrompt;
import 'provider_logo.dart';
import 'settings_widgets.dart';

const _compactAt = 80;
const _summaryPrompt = 'kanto-compaction';
const _minContextLimit = 1024;
const _system = api.PhonePromptPart.system;
const _reminder = api.PhonePromptPart.reminder;

const _codemodeMeta = {
  api.PhoneCodemode.off: 'Calls the tools one at a time',
  api.PhoneCodemode.on_: 'Tools, plus scripts that call them',
  api.PhoneCodemode.only: 'Writes one script that calls the tools',
};

const _codemodeShort = {
  api.PhoneCodemode.off: 'Tool calls',
  api.PhoneCodemode.on_: 'Tools and scripts',
  api.PhoneCodemode.only: 'Scripts only',
};

String _codemodeName(api.PhoneCodemode mode) => switch (mode) {
  api.PhoneCodemode.off => 'Off',
  api.PhoneCodemode.on_ => 'On',
  api.PhoneCodemode.only => 'Only',
};

/// The agent's own parts of a model's stack, as each agent's page sets them.
const _agentPart = {
  _system: (
    title: "Agent's system prompt",
    body:
        'What each agent’s page puts in its system prompt: its own text, its '
        'library prompts and the prompts every agent gets. Switched off, none '
        'of that is sent, only the prompts here. The project’s AGENTS.md and '
        'memory still go.',
  ),
  _reminder: (
    title: "Agent's reminder prompt",
    body:
        'What each agent’s page puts in its reminder prompt, on the turns it '
        'sets. Switched off, none of that is sent, only the prompts here.',
  ),
};

bool _isEmpty(api.PhoneModelRule rule) =>
    rule.codemode == null &&
    rule.prompts == null &&
    rule.contextLimit == null &&
    rule.compactAt == null &&
    rule.compaction == null &&
    rule.summaryModel == null &&
    rule.summaryPrompt == null;

/// [narrow] where it sets a field, [wide] where it does not.
api.PhoneModelRule _over(api.PhoneModelRule wide, api.PhoneModelRule narrow) =>
    api.PhoneModelRule(
      codemode: narrow.codemode ?? wide.codemode,
      prompts: narrow.prompts ?? wide.prompts,
      contextLimit: narrow.contextLimit ?? wide.contextLimit,
      compactAt: narrow.compactAt ?? wide.compactAt,
      compaction: narrow.compaction ?? wide.compaction,
      summaryModel: narrow.summaryModel ?? wide.summaryModel,
      summaryPrompt: narrow.summaryPrompt ?? wide.summaryPrompt,
    );

/// The rule saved at [scope], or null for a provider or model the page no
/// longer lists.
api.PhoneModelRule? _ruleAt(
  api.ModelRulesPage page,
  api.ModelRuleScope scope,
) => switch (scope) {
  api.ModelRuleScope_All() => page.all,
  api.ModelRuleScope_Provider(:final id) =>
    page.providers.where((provider) => provider.id == id).firstOrNull?.rule,
  api.ModelRuleScope_Model(:final id) =>
    page.providers
        .expand((provider) => provider.models)
        .where((model) => model.id == id)
        .firstOrNull
        ?.rule,
};

/// [page] with the rule at [scope] replaced, as saved at [revision].
api.ModelRulesPage modelRulesWith(
  api.ModelRulesPage page,
  api.ModelRuleScope scope,
  api.PhoneModelRule rule,
  int revision,
) => api.ModelRulesPage(
  revision: revision,
  all: scope is api.ModelRuleScope_All ? rule : page.all,
  providers: [
    for (final provider in page.providers)
      api.ModelRuleProvider(
        id: provider.id,
        label: provider.label,
        logoSvg: provider.logoSvg,
        compactsOnServer: provider.compactsOnServer,
        rule: scope == api.ModelRuleScope.provider(id: provider.id)
            ? rule
            : provider.rule,
        models: [
          for (final model in provider.models)
            api.ModelRuleModel(
              id: model.id,
              label: model.label,
              contextWindow: model.contextWindow,
              efforts: model.efforts,
              accounts: model.accounts,
              rule: scope == api.ModelRuleScope.model(id: model.id)
                  ? rule
                  : model.rule,
            ),
        ],
      ),
  ],
  prompts: page.prompts,
);

String _firstLine(String body) =>
    (body.split('\n').where((line) => line.trim().isNotEmpty).firstOrNull ??
            '')
        .replaceAll(RegExp(r'[*_`#>]'), '')
        .trim();

List<api.ModelPromptRow> _partOf(
  List<api.ModelPromptRow> rows,
  api.PhonePromptPart part,
) => [
  for (final row in rows)
    if (row.part_ == part) row,
];

/// A stack as it shows: the system part, then the reminder part, each with
/// the agent's own part in it (by default at the end of the system part and
/// the start of the reminder part).
List<api.ModelPromptRow> _stack(List<api.ModelPromptRow> rows) {
  final out = [..._partOf(rows, _system), ..._partOf(rows, _reminder)];
  for (final part in api.PhonePromptPart.values) {
    if (out.any((row) => row.promptId == null && row.part_ == part)) continue;
    out.insert(
      _partOf(out, _system).length,
      api.ModelPromptRow(id: 'agent-${part.name}', part_: part, on_: true),
    );
  }
  return out;
}

api.ModelPromptRow _withRow(
  api.ModelPromptRow row, {
  api.PhonePromptPart? part,
  bool? on,
}) => api.ModelPromptRow(
  id: row.id,
  part_: part ?? row.part_,
  on_: on ?? row.on_,
  promptId: row.promptId,
);

/// Moves a row to [index] within [part].
List<api.ModelPromptRow> _moved(
  List<api.ModelPromptRow> rows,
  String id,
  api.PhonePromptPart part,
  int index,
) {
  final row = rows.where((row) => row.id == id).firstOrNull;
  if (row == null) return rows;
  final rest = [
    for (final other in rows)
      if (other.id != id) other,
  ];
  final system = _partOf(rest, _system);
  final reminders = _partOf(rest, _reminder);
  final target = part == _system ? system : reminders;
  target.insert(index.clamp(0, target.length), _withRow(row, part: part));
  return [...system, ...reminders];
}

int _rowCounter = 0;

String _rowId(List<api.ModelPromptRow> rows) {
  while (true) {
    final stamp = DateTime.now().microsecondsSinceEpoch.toRadixString(36);
    final id = 'b$stamp${(_rowCounter++).toRadixString(36)}';
    if (!rows.any((row) => row.id == id)) return id;
  }
}

String _grouped(BigInt value) {
  final digits = value.toString();
  final out = StringBuffer();
  for (var at = 0; at < digits.length; at++) {
    if (at > 0 && (digits.length - at) % 3 == 0) out.write(',');
    out.write(digits[at]);
  }
  return out.toString();
}

/// What a rule sets itself, in short notes.
List<String> _notes(api.PhoneModelRule rule) {
  final prompts = rule.prompts;
  final summary = rule.summaryModel;
  final sent = [
    for (final row in _stack(prompts ?? const []))
      if (row.on_) row,
  ];
  return [
    if (rule.codemode case final mode?) 'Codemode ${_codemodeName(mode)}',
    if (prompts != null) ...[
      switch (prompts.where((row) => row.promptId != null && row.on_).length) {
        0 => 'No model prompts',
        1 => '1 prompt',
        final count => '$count prompts',
      },
      if (!sent.any((row) => row.promptId == null && row.part_ == _system))
        'No agent system prompt',
      if (!sent.any((row) => row.part_ == _reminder)) 'No reminders',
    ],
    if (rule.contextLimit != null || rule.compactAt != null) 'Limits',
    if (rule.compaction case final compaction?)
      compaction == api.PhoneCompaction.provider
          ? 'Provider compacts'
          : 'Kanto compacts',
    if (summary != null)
      switch (summary) {
        api.PhoneSummaryModel_ThisModel() => 'Summary by this model',
        api.PhoneSummaryModel_Model(:final modelId) => 'Summary by $modelId',
      },
    if (rule.summaryPrompt != null) 'Own summary prompt',
  ];
}

/// The rule a detail page edits, and the provider it was opened under.
typedef _Target = ({
  api.ModelRuleScope scope,
  String title,
  String subtitle,
  api.ModelRuleProvider? provider,
  api.ModelRuleModel? model,
});

/// Saves a rule. A failure shows on [context], or on the list when leaving.
typedef _SaveRule =
    Future<bool> Function(
      api.ModelRuleScope scope,
      api.PhoneModelRule rule, {
      BuildContext? context,
    });

/// Model overrides, after the mock's Models page: the defaults for every
/// model, then each provider's models with a rule for all of them and one for
/// each model. A rule's page sets codemode, its prompt stack, its limits and
/// how its chats compact. Everything saves as it changes, numbers after a
/// pause.
class ModelOverridesPage extends StatefulWidget {
  const ModelOverridesPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<ModelOverridesPage> createState() => _ModelOverridesPageState();
}

class _ModelOverridesPageState extends State<ModelOverridesPage> {
  late String? _machineId = widget.machineId;
  final _read = SettingsRead<api.ModelRulesPage>();
  final _rules = ValueNotifier<api.ModelRulesPage?>(null);
  final _saved = ValueNotifier(false);
  final _feedback = PhoneSettingsFeedback();
  StreamSubscription<api.MachineUpdate>? _updates;
  Timer? _savedTimer;
  Future<void> _queue = Future.value();
  int _resource = 0;
  int _saving = 0;
  String _query = '';

  @override
  void initState() {
    super.initState();
    _watch();
    _refresh();
  }

  @override
  void didUpdateWidget(ModelOverridesPage oldWidget) {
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
    _read.cancel();
    _feedback.clear();
    _rules.dispose();
    _saved.dispose();
    super.dispose();
  }

  void _select(String? machineId) {
    _resource++;
    _read.cancel(clear: true);
    _rules.value = null;
    setState(() => _machineId = machineId);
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
              (domain == api.PhoneChangeDomain.configuration ||
                  domain == api.PhoneChangeDomain.accounts ||
                  domain == api.PhoneChangeDomain.catalog ||
                  domain == api.PhoneChangeDomain.all)) {
        unawaited(_refresh());
      }
    }, onError: (Object _) {});
  }

  Future<void> _refresh() async {
    final machineId = _machineId;
    if (machineId == null || _saving > 0) return;
    await _read.load(() => widget.bridge.modelRules(machineId), () {
      final read = _read.value!;
      if (read.revision >= (_rules.value?.revision ?? -1)) {
        _rules.value = read;
      }
    });
  }

  /// Saves after any save before it, against the newest rules.
  Future<bool> _save(
    api.ModelRuleScope scope,
    api.PhoneModelRule rule, {
    BuildContext? context,
  }) {
    final resource = _resource;
    final finish = _feedback.begin(context ?? this.context);
    final run = _queue.then((_) async {
      final machineId = _machineId;
      final page = _rules.value;
      if (!mounted || resource != _resource || machineId == null) return false;
      if (page == null) return false;
      _saving++;
      _read.cancel();
      api.PhoneModelRuleSave? result;
      try {
        result = await widget.bridge.saveModelRule(
          machineId: machineId,
          revision: page.revision,
          scope: scope,
          rule: rule,
        );
      } catch (_) {
        // Said below, never in the bridge's words.
      } finally {
        _saving--;
      }
      if (!mounted || resource != _resource) return false;
      switch (result) {
        case api.PhoneModelRuleSave_Saved(:final revision):
          _rules.value = modelRulesWith(_rules.value!, scope, rule, revision);
          _flashSaved();
          return true;
        case api.PhoneModelRuleSave_Changed():
          unawaited(_refresh());
          finish(StaleAction.rules.message);
          return false;
        case null:
          unawaited(_refresh());
          finish(PhoneSettingsFeedback.saveFailure);
          return false;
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

  void _open(_Target target) {
    final machineId = _machineId;
    if (machineId == null) return;
    final route = phonePanelRoute(
      context,
      builder: (_) => _ModelRulePage(
        bridge: widget.bridge,
        machineId: machineId,
        target: target,
        rules: _rules,
        saved: _saved,
        onSave: _save,
      ),
    );
    unawaited(Navigator.of(context).push(route));
  }

  @override
  Widget build(BuildContext context) => PhoneSettingsDetail(
    referenceStyle: true,
    title: 'Model overrides',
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
      else
        ValueListenableBuilder(
          valueListenable: _rules,
          builder: (context, page, _) =>
              page == null ? const SizedBox.shrink() : _list(page),
        ),
    ],
  );

  Widget _list(api.ModelRulesPage page) {
    final all = page.all;
    final summary = all.summaryModel;
    final groups = [
      for (final provider in page.providers)
        (
          provider,
          [
            for (final model in provider.models)
              if ('${model.id} ${provider.label}'.toLowerCase().contains(
                _query,
              ))
                model,
          ],
        ),
    ].where((group) => group.$2.isNotEmpty).toList();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Defaults',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [
              PhoneSettingsTile(
                referenceStyle: true,
                title: 'Defaults for every model',
                subtitle: [
                  _codemodeShort[all.codemode ?? api.PhoneCodemode.only]!,
                  if (summary case api.PhoneSummaryModel_Model(:final modelId))
                    'Summary by $modelId',
                ].join(' · '),
                iconWidget: const MockIcon('layers', size: 16),
                onTap: () => _open((
                  scope: const api.ModelRuleScope.all(),
                  title: 'Defaults for every model',
                  subtitle: 'Every model follows these unless it has its own',
                  provider: null,
                  model: null,
                )),
              ),
            ],
          ),
        ),
        PhoneSearchField(
          hint: 'Search models',
          onChanged: (value) =>
              setState(() => _query = value.trim().toLowerCase()),
        ),
        const SizedBox(height: 18),
        if (groups.isEmpty)
          const PhoneSettingsCard(
            children: [PhoneEmptyLine('No models match')],
          ),
        for (final (provider, models) in groups)
          PhoneSettingsSection(
            referenceStyle: true,
            title: provider.label,
            count: models.length,
            leading: ProviderLogo(
              provider.logoSvg,
              size: 14,
              fallback: 'layers',
            ),
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: 'All ${provider.label} models',
                  subtitle: _notes(provider.rule).join(' · ').ifEmpty(
                    'Follows All models',
                  ),
                  iconWidget: const MockIcon('layers', size: 16),
                  onTap: () => _open((
                    scope: api.ModelRuleScope.provider(id: provider.id),
                    title: 'All ${provider.label} models',
                    subtitle: 'Every model from this provider',
                    provider: provider,
                    model: null,
                  )),
                ),
                for (final model in models)
                  PhoneSettingsTile(
                    referenceStyle: true,
                    title: model.id,
                    subtitle: _notes(model.rule).join(' · ').ifEmpty(
                      _modelFacts(model),
                    ),
                    iconWidget: ProviderLogo(
                      provider.logoSvg,
                      size: 16,
                      fallback: 'layers',
                    ),
                    onTap: () => _open((
                      scope: api.ModelRuleScope.model(id: model.id),
                      title: model.id,
                      subtitle: provider.label,
                      provider: provider,
                      model: model,
                    )),
                  ),
              ],
            ),
          ),
      ],
    );
  }
}

/// "200K context · 4 efforts", from what the accounts say about a model.
String _modelFacts(api.ModelRuleModel model) {
  final window = model.contextWindow;
  return [
    if (window != null) '${(window.toInt() / 1024).round()}K context',
    if (model.efforts > 0)
      '${model.efforts} ${model.efforts == 1 ? 'effort' : 'efforts'}',
  ].join(' · ');
}

extension on String {
  String? ifEmpty(String fallback) {
    final text = isEmpty ? fallback : this;
    return text.isEmpty ? null : text;
  }
}

/// A rule's fields as its page edits them; unset fields follow the wider rule.
class _Draft {
  _Draft(api.PhoneModelRule rule)
    : codemode = rule.codemode,
      prompts = rule.prompts,
      contextLimit = rule.contextLimit,
      compactAt = rule.compactAt,
      compaction = rule.compaction,
      summaryModel = rule.summaryModel,
      summaryPrompt = rule.summaryPrompt;

  api.PhoneCodemode? codemode;
  List<api.ModelPromptRow>? prompts;
  BigInt? contextLimit;
  int? compactAt;
  api.PhoneCompaction? compaction;
  api.PhoneSummaryModel? summaryModel;
  String? summaryPrompt;

  api.PhoneModelRule get rule => api.PhoneModelRule(
    codemode: codemode,
    prompts: prompts,
    contextLimit: contextLimit,
    compactAt: compactAt,
    compaction: compaction,
    summaryModel: summaryModel,
    summaryPrompt: summaryPrompt,
  );
}

/// One rule, after the mock's ModelDetail: where the model is offered, its
/// codemode, its prompt stack and its context limits and compaction. On a
/// narrower rule each row shows the wider rule's value until it is set here;
/// a set row has a button that makes it follow the wider rule again.
class _ModelRulePage extends StatefulWidget {
  const _ModelRulePage({
    required this.bridge,
    required this.machineId,
    required this.target,
    required this.rules,
    required this.saved,
    required this.onSave,
  });

  final KantoBridge bridge;
  final String machineId;
  final _Target target;
  final ValueListenable<api.ModelRulesPage?> rules;
  final ValueListenable<bool> saved;
  final _SaveRule onSave;

  @override
  State<_ModelRulePage> createState() => _ModelRulePageState();
}

class _ModelRulePageState extends State<_ModelRulePage> {
  late _Draft _draft = _Draft(_stored ?? const api.PhoneModelRule());
  late final _limitText = TextEditingController(
    text: _draft.contextLimit?.toString() ?? '',
  );
  late final _atText = TextEditingController(
    text: _draft.compactAt?.toString() ?? '',
  );
  final _limitFocus = FocusNode();
  final _atFocus = FocusNode();
  final _open = <String>{};
  Timer? _typing;
  int _inFlight = 0;

  api.ModelRuleScope get _scope => widget.target.scope;
  bool get _wide => _scope is api.ModelRuleScope_All;

  api.PhoneModelRule? get _stored {
    final page = widget.rules.value;
    return page == null ? null : _ruleAt(page, _scope);
  }

  /// What this rule follows where it sets nothing.
  api.PhoneModelRule get _inherited {
    final page = widget.rules.value;
    final provider = widget.target.provider;
    if (page == null || _wide) return const api.PhoneModelRule();
    if (_scope is api.ModelRuleScope_Provider || provider == null) {
      return page.all;
    }
    final providerRule =
        _ruleAt(page, api.ModelRuleScope.provider(id: provider.id)) ??
        const api.PhoneModelRule();
    return _over(page.all, providerRule);
  }

  String get _wider => switch (_scope) {
    api.ModelRuleScope_All() => '',
    api.ModelRuleScope_Provider() => 'Every model',
    api.ModelRuleScope_Model() => 'All ${widget.target.provider?.label} models',
  };

  /// The biggest context window among the rule's models.
  BigInt? get _window {
    final page = widget.rules.value;
    if (page == null) return null;
    final windows = [
      for (final provider in page.providers)
        if (switch (_scope) {
          api.ModelRuleScope_Provider(:final id) => provider.id == id,
          _ => true,
        })
          for (final model in provider.models)
            if (switch (_scope) {
              api.ModelRuleScope_Model(:final id) => model.id == id,
              _ => true,
            })
              ?model.contextWindow,
    ];
    return windows.isEmpty ? null : windows.reduce((a, b) => a > b ? a : b);
  }

  @override
  void initState() {
    super.initState();
    widget.rules.addListener(_changed);
    _limitFocus.addListener(() {
      if (!_limitFocus.hasFocus) _flush();
    });
    _atFocus.addListener(() {
      if (!_atFocus.hasFocus) _flush();
    });
  }

  @override
  void dispose() {
    widget.rules.removeListener(_changed);
    _typing?.cancel();
    _limitText.dispose();
    _atText.dispose();
    _limitFocus.dispose();
    _atFocus.dispose();
    super.dispose();
  }

  /// A read from the machine replaces the draft unless an edit is on its way.
  void _changed() {
    if (_inFlight == 0 && _typing == null) _reload();
    setState(() {});
  }

  void _reload() {
    final stored = _stored;
    if (stored == null) return;
    _draft = _Draft(stored);
    _showNumbers();
  }

  /// Puts the draft's numbers in their fields, leaving a field that already
  /// shows its number alone so its cursor stays put.
  void _showNumbers() {
    final limit = _draft.contextLimit?.toString() ?? '';
    final at = _draft.compactAt?.toString() ?? '';
    if (_limitText.text != limit) _limitText.text = limit;
    if (_atText.text != at) _atText.text = at;
  }

  String? _limitProblem(BigInt? limit) {
    if (limit == null) return null;
    if (limit < BigInt.from(_minContextLimit)) {
      return 'Context limit must be at least 1,024 tokens.';
    }
    final window = _window;
    if (window != null && limit > window) {
      final which = _scope is api.ModelRuleScope_Model
          ? 'this model'
          : 'these models';
      return 'Up to ${_grouped(window)} for $which.';
    }
    return null;
  }

  String? _atProblem(int? at) => at == null || (at >= 10 && at <= 100)
      ? null
      : 'Compact at must be a whole number from 10 to 100%.';

  /// Saves the draft. A limit that can't be saved keeps its saved value;
  /// everything else still saves.
  Future<void> _commit({bool leaving = false}) async {
    _typing?.cancel();
    _typing = null;
    final stored = _stored;
    final rule = _Draft(_draft.rule);
    if (_limitProblem(rule.contextLimit) != null) {
      rule.contextLimit = stored?.contextLimit;
    }
    if (_atProblem(rule.compactAt) != null) rule.compactAt = stored?.compactAt;
    if (stored != null && rule.rule == stored) return;
    _inFlight++;
    final saved = await widget.onSave(
      _scope,
      rule.rule,
      context: leaving ? null : context,
    );
    _inFlight--;
    if (!mounted) return;
    if (!saved && _inFlight == 0 && _typing == null) setState(_reload);
  }

  void _set(void Function(_Draft draft) change) {
    setState(() => change(_draft));
    unawaited(_commit());
  }

  void _typed() {
    _draft
      ..contextLimit = BigInt.tryParse(_limitText.text)
      ..compactAt = int.tryParse(_atText.text);
    setState(() {});
    _typing?.cancel();
    _typing = Timer(const Duration(milliseconds: 600), () {
      if (mounted) unawaited(_commit());
    });
  }

  void _flush({bool leaving = false}) {
    if (_typing == null) return;
    unawaited(_commit(leaving: leaving));
  }

  /// Clears one field so it follows the wider rule again.
  void _follow(void Function(_Draft draft) clear) {
    _set(clear);
    _showNumbers();
  }

  Future<void> _reset() async {
    final title = widget.target.title;
    final confirmed = await confirmPhoneAction(
      context: context,
      title: _wide ? 'Reset to Kanto defaults?' : 'Reset $title?',
      message: _wide
          ? 'Every setting here goes back to Kanto’s.'
          : 'Everything set here goes. It follows $_wider again.',
      confirmLabel: 'Reset',
    );
    if (!confirmed || !mounted) return;
    _follow((_) => _draft = _Draft(const api.PhoneModelRule()));
  }

  void _openLibrary(String promptId) {
    _flush();
    unawaited(
      openLibraryPrompt(
        context,
        bridge: widget.bridge,
        machineId: widget.machineId,
        id: promptId,
      ),
    );
  }

  void _openAgents() {
    _flush();
    final route = phonePanelRoute(
      context,
      builder: (_) =>
          AgentsPage(bridge: widget.bridge, machineId: widget.machineId),
    );
    unawaited(Navigator.of(context).push(route));
  }

  @override
  Widget build(BuildContext context) => PopScope(
    onPopInvokedWithResult: (didPop, _) {
      if (didPop) _flush(leaving: true);
    },
    child: _page(context),
  );

  Widget _page(BuildContext context) {
    final colors = KantoColors.of(context);
    final target = widget.target;
    final provider = target.provider;
    final inherited = _inherited;
    final accounts = target.model?.accounts ?? const <String>[];
    final limitHint = inherited.contextLimit ?? target.model?.contextWindow;
    final problem =
        _limitProblem(_draft.contextLimit) ?? _atProblem(_draft.compactAt);
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: target.title,
      actions: [
        ValueListenableBuilder(
          valueListenable: widget.saved,
          builder: (context, saved, _) => PhoneSavedMark(on: saved),
        ),
        if (!_isEmpty(_draft.rule))
          PopupMenuButton<String>(
            tooltip: 'More actions',
            icon: const MockIcon('more', size: 18),
            onSelected: (_) => unawaited(_reset()),
            itemBuilder: (_) => [
              PopupMenuItem(
                value: 'reset',
                child: Text(
                  _wide ? 'Reset to Kanto defaults' : 'Reset to default',
                ),
              ),
            ],
          ),
      ],
      children: [
        PhoneDetailHero(
          lead: provider == null
              ? const MockIcon('layers', size: 20)
              : ProviderLogo(
                  provider.logoSvg,
                  size: 20,
                  fallback: 'layers',
                ),
          title: target.title,
          subtitle: target.subtitle,
        ),
        const SizedBox(height: 24),
        if (accounts.isNotEmpty)
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Available on',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                PhoneSettingsTile(
                  referenceStyle: true,
                  title: accounts.join(', '),
                  iconWidget: const MockIcon('key', size: 16),
                ),
              ],
            ),
          ),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Tools',
          child: PhoneSettingsCard(
            iconRows: true,
            children: [_codemode(inherited)],
          ),
        ),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Prompts',
          action: _draft.prompts == null
              ? null
              : _followButton((draft) => draft.prompts = null),
          child: _prompts(inherited),
        ),
        PhoneSettingsSection(
          referenceStyle: true,
          title: 'Context',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Expanded(
                    child: _numberField(
                      label: 'Context limit',
                      suffix: 'tokens',
                      controller: _limitText,
                      focus: _limitFocus,
                      hint: limitHint?.toString() ?? 'Full',
                      set: _draft.contextLimit != null,
                      clear: (draft) => draft.contextLimit = null,
                    ),
                  ),
                  const SizedBox(width: 12),
                  Expanded(
                    child: _numberField(
                      label: 'Compact at',
                      suffix: '%',
                      controller: _atText,
                      focus: _atFocus,
                      hint: '${inherited.compactAt ?? _compactAt}',
                      set: _draft.compactAt != null,
                      clear: (draft) => draft.compactAt = null,
                    ),
                  ),
                ],
              ),
              if (problem != null)
                Padding(
                  padding: const EdgeInsets.fromLTRB(4, 8, 4, 0),
                  child: Semantics(
                    liveRegion: true,
                    child: Text(
                      problem,
                      style: TextStyle(color: colors.danger, fontSize: 12),
                    ),
                  ),
                ),
              const SizedBox(height: 12),
              _compaction(inherited),
            ],
          ),
        ),
      ],
    );
  }

  /// The button that makes a field follow the wider rule again.
  Widget? _followButton(void Function(_Draft draft) clear) {
    if (_wide) return null;
    final label = _wider.endsWith('s')
        ? "Use $_wider' setting"
        : "Use $_wider's setting";
    return IconButton(
      tooltip: label,
      visualDensity: VisualDensity.compact,
      onPressed: () => _follow(clear),
      icon: MockIcon(
        'refresh',
        size: 14,
        color: KantoColors.of(context).textMuted,
      ),
    );
  }

  Widget _trailing(Widget? follow, Widget control) => Row(
    mainAxisSize: MainAxisSize.min,
    children: [?follow, control],
  );

  Widget _codemode(api.PhoneModelRule inherited) {
    final mode =
        _draft.codemode ?? inherited.codemode ?? api.PhoneCodemode.only;
    return PhoneSettingsTile(
      referenceStyle: true,
      title: 'Codemode',
      subtitle: _codemodeMeta[mode],
      iconWidget: const MockIcon('code', size: 16),
      trailing: _trailing(
        _draft.codemode == null
            ? null
            : _followButton((draft) => draft.codemode = null),
        PhoneSettingsChoices<api.PhoneCodemode>(
          referenceStyle: true,
          fontSize: 13,
          value: mode,
          options: [
            for (final option in api.PhoneCodemode.values)
              (option, _codemodeName(option)),
          ],
          onChanged: (picked) => _set((draft) => draft.codemode = picked),
        ),
      ),
    );
  }

  Widget _numberField({
    required String label,
    required String suffix,
    required TextEditingController controller,
    required FocusNode focus,
    required String hint,
    required bool set,
    required void Function(_Draft draft) clear,
  }) {
    final colors = KantoColors.of(context);
    return PhoneField(
      label: label,
      child: TextField(
        controller: controller,
        focusNode: focus,
        keyboardType: TextInputType.number,
        inputFormatters: [FilteringTextInputFormatter.digitsOnly],
        onChanged: (_) => _typed(),
        style: TextStyle(color: colors.textPrimary, fontSize: 14),
        decoration: InputDecoration(
          hintText: hint,
          suffixText: suffix,
          suffixIcon: set ? _followButton(clear) : null,
        ),
      ),
    );
  }

  Widget _compaction(api.PhoneModelRule inherited) {
    final page = widget.rules.value;
    final provider = widget.target.provider;
    final canServer = _wide || (provider?.compactsOnServer ?? false);
    final method =
        _draft.compaction ?? inherited.compaction ?? api.PhoneCompaction.kanto;
    final onServer =
        !_wide && canServer && method == api.PhoneCompaction.provider;
    final servers = [
      for (final each in page?.providers ?? const <api.ModelRuleProvider>[])
        if (each.compactsOnServer) each.label,
    ];
    final providerMeta = !_wide
        ? '${provider?.label} compacts on its server'
        : switch (servers) {
            [] => 'The provider compacts where its server can',
            [final one] =>
              '$one compacts on its server; Kanto does it for the rest',
            _ =>
              '${servers.join(' and ')} compact on their server; Kanto does '
              'it for the rest',
          };
    final summary =
        _draft.summaryModel ??
        inherited.summaryModel ??
        const api.PhoneSummaryModel.thisModel();
    final promptId =
        _draft.summaryPrompt ?? inherited.summaryPrompt ?? _summaryPrompt;
    final prompt = page?.prompts
        .where((prompt) => prompt.id == promptId)
        .firstOrNull;
    return PhoneSettingsCard(
      iconRows: true,
      children: [
        if (canServer)
          PhoneSettingsTile(
            referenceStyle: true,
            title: 'Compacted by',
            subtitle: method == api.PhoneCompaction.kanto
                ? 'Kanto writes a summary with the model and prompt below'
                : providerMeta,
            iconWidget: const MockIcon('minimize', size: 16),
            trailing: _trailing(
              _draft.compaction == null
                  ? null
                  : _followButton((draft) => draft.compaction = null),
              PhoneSettingsChoices<api.PhoneCompaction>(
                referenceStyle: true,
                fontSize: 13,
                value: method,
                options: const [
                  (api.PhoneCompaction.kanto, 'Kanto'),
                  (api.PhoneCompaction.provider, 'Provider'),
                ],
                onChanged: (picked) =>
                    _set((draft) => draft.compaction = picked),
              ),
            ),
          ),
        if (!onServer) ...[
          PhoneSettingsTile(
            referenceStyle: true,
            title: 'Summary model',
            subtitle: 'Writes the summary when a chat compacts',
            iconWidget: const MockIcon('brain', size: 16),
            onTap: () => unawaited(_pickSummaryModel(summary)),
            trailing: _trailing(
              _draft.summaryModel == null
                  ? null
                  : _followButton((draft) => draft.summaryModel = null),
              PhoneRowValue(_summaryLabel(summary)),
            ),
          ),
          PhoneSettingsTile(
            referenceStyle: true,
            title: 'Summary prompt',
            subtitle: _firstLine(prompt?.body ?? '').ifEmpty(
              'What the summary keeps',
            ),
            iconWidget: const MockIcon('prompt', size: 16),
            onTap: () => unawaited(_pickSummaryPrompt(prompt?.id)),
            trailing: _trailing(
              _draft.summaryPrompt == null
                  ? null
                  : _followButton((draft) => draft.summaryPrompt = null),
              PhoneRowValue(prompt?.name ?? 'Choose a prompt'),
            ),
          ),
        ],
      ],
    );
  }

  String _summaryLabel(api.PhoneSummaryModel summary) => switch (summary) {
    api.PhoneSummaryModel_ThisModel() => 'This model',
    api.PhoneSummaryModel_Model(:final providerId, :final modelId) =>
      widget.rules.value?.providers
              .where((provider) => provider.id == providerId)
              .expand((provider) => provider.models)
              .where((model) => model.id == modelId)
              .firstOrNull
              ?.label ??
          modelId,
  };

  Future<void> _pickSummaryModel(api.PhoneSummaryModel current) =>
      showChoiceSheet<api.PhoneSummaryModel>(
        context: context,
        title: 'Summary model',
        searchable: true,
        failureText: PhoneSettingsFeedback.saveFailure,
        items: [
          const ChoiceItem(
            value: api.PhoneSummaryModel.thisModel(),
            label: 'This model',
          ),
          for (final provider in widget.rules.value?.providers ?? const [])
            for (final model in provider.models)
              ChoiceItem(
                value: api.PhoneSummaryModel.model(
                  providerId: provider.id,
                  modelId: model.id,
                ),
                label: model.label,
                detail: provider.label,
                provider: provider.id,
                logoSvg: provider.logoSvg,
              ),
        ],
        selected: current,
        onPick: (summary) async {
          if (summary != current) _set((draft) => draft.summaryModel = summary);
        },
      );

  Future<void> _pickSummaryPrompt(String? current) {
    final library = [...?widget.rules.value?.prompts]
      ..sort((a, b) => a.name.toLowerCase().compareTo(b.name.toLowerCase()));
    return showChoiceSheet<String>(
      context: context,
      title: 'Summary prompt',
      searchable: library.length > 6,
      empty: 'No prompts in the library',
      failureText: PhoneSettingsFeedback.saveFailure,
      items: [
        for (final prompt in library)
          ChoiceItem(value: prompt.id, label: prompt.name),
      ],
      selected: current,
      onPick: (id) async {
        if (id != current) _set((draft) => draft.summaryPrompt = id);
      },
    );
  }

  /// The stack in effect; changing it here gives this rule its own.
  Widget _prompts(api.PhoneModelRule inherited) {
    final rows = _stack(_draft.prompts ?? inherited.prompts ?? const []);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final part in api.PhonePromptPart.values) ...[
          if (part == _reminder) const SizedBox(height: 14),
          _partHead(part),
          _partCard(rows, part),
        ],
      ],
    );
  }

  Widget _partHead(api.PhonePromptPart part) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: const EdgeInsets.fromLTRB(9, 0, 9, 7),
      child: Text.rich(
        TextSpan(
          children: [
            TextSpan(
              text: part == _system ? 'System prompt' : 'Reminder prompt',
              style: TextStyle(
                color: colors.textSecondary,
                fontWeight: FontWeight.w600,
              ),
            ),
            TextSpan(
              text: part == _system
                  ? '  Sent once, at the start'
                  : '  Sent every few turns, as each agent sets',
              style: TextStyle(color: colors.textMuted),
            ),
          ],
        ),
        style: const TextStyle(fontSize: 12),
      ),
    );
  }

  void _setRows(List<api.ModelPromptRow> rows) =>
      _set((draft) => draft.prompts = rows);

  Widget _partCard(List<api.ModelPromptRow> rows, api.PhonePromptPart part) {
    final colors = KantoColors.of(context);
    final inPart = _partOf(rows, part);
    return PhoneSettingsCard(
      children: [
        ReorderableListView(
          shrinkWrap: true,
          physics: const NeverScrollableScrollPhysics(),
          onReorder: (from, to) {
            final row = inPart[from];
            _setRows(_moved(rows, row.id, part, to > from ? to - 1 : to));
          },
          children: [
            for (final (index, row) in inPart.indexed)
              Column(
                key: ValueKey(row.id),
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (index > 0)
                    Divider(height: 1, indent: 11, color: colors.border),
                  _block(rows, row),
                ],
              ),
          ],
        ),
        PhoneAddRow(
          label: 'Add prompt',
          onTap: () => unawaited(_add(rows, part)),
        ),
      ],
    );
  }

  Widget _block(List<api.ModelPromptRow> rows, api.ModelPromptRow row) {
    final colors = KantoColors.of(context);
    final promptId = row.promptId;
    final prompt = promptId == null
        ? null
        : widget.rules.value?.prompts
              .where((prompt) => prompt.id == promptId)
              .firstOrNull;
    final agent = _agentPart[row.part_]!;
    final title = promptId == null
        ? agent.title
        : prompt?.name ?? 'Removed prompt';
    final meta = promptId == null
        ? 'Set on each agent’s page'
        : _firstLine(prompt?.body ?? '').ifEmpty('Nothing written yet');
    final body = promptId == null ? agent.body : prompt?.body ?? '';
    final open = _open.contains(row.id);
    final other = row.part_ == _system ? _reminder : _system;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        PhoneSettingsTile(
          referenceStyle: true,
          title: title,
          subtitle: meta,
          onTap: () => setState(
            () => open ? _open.remove(row.id) : _open.add(row.id),
          ),
          trailing: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              MergeSemantics(
                child: Semantics(
                  label: 'Send $title',
                  child: PhoneSettingsSwitch(
                    value: row.on_,
                    onChanged: (on) => _setRows([
                      for (final each in rows)
                        each.id == row.id ? _withRow(each, on: on) : each,
                    ]),
                  ),
                ),
              ),
              PopupMenuButton<String>(
                tooltip: 'More for $title',
                icon: MockIcon('more', size: 16, color: colors.textMuted),
                onSelected: (action) {
                  switch (action) {
                    case 'part':
                      final end = _partOf(rows, other).length;
                      _setRows(_moved(rows, row.id, other, end));
                    case 'remove':
                      _setRows([
                        for (final each in rows)
                          if (each.id != row.id) each,
                      ]);
                    case 'library':
                      _openLibrary(promptId!);
                    default:
                      _openAgents();
                  }
                },
                itemBuilder: (_) => [
                  if (promptId == null)
                    const PopupMenuItem(
                      value: 'agents',
                      child: Text('Open agents'),
                    )
                  else ...[
                    const PopupMenuItem(
                      value: 'library',
                      child: Text('Edit in library'),
                    ),
                    PopupMenuItem(
                      value: 'part',
                      child: Text(
                        other == _system
                            ? 'Send as system prompt'
                            : 'Send as reminder',
                      ),
                    ),
                    PopupMenuItem(
                      value: 'remove',
                      child: Text(
                        'Remove',
                        style: TextStyle(color: colors.danger),
                      ),
                    ),
                  ],
                ],
              ),
            ],
          ),
        ),
        if (open)
          Padding(
            padding: const EdgeInsets.fromLTRB(11, 0, 11, 12),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                SelectableText(
                  body.trim().isEmpty ? 'Nothing here yet.' : body,
                  style: TextStyle(
                    color: colors.textSecondary,
                    fontSize: 13,
                    height: 1.45,
                  ),
                ),
                if (promptId != null) ...[
                  const SizedBox(height: 8),
                  Text(
                    "Linked: edits in the library show up everywhere it's "
                    'used.',
                    style: TextStyle(color: colors.textMuted, fontSize: 12),
                  ),
                ],
              ],
            ),
          ),
      ],
    );
  }

  /// A part's Add prompt lists the library, less what that part already has
  /// and what every agent already gets there.
  Future<void> _add(List<api.ModelPromptRow> rows, api.PhonePromptPart part) {
    final inPart = _partOf(rows, part);
    final addable =
        [
          for (final prompt in widget.rules.value?.prompts ?? const [])
            if (!prompt.everyone.contains(part) &&
                !inPart.any((row) => row.promptId == prompt.id))
              prompt,
        ]..sort(
          (a, b) => a.name.toLowerCase().compareTo(b.name.toLowerCase()),
        );
    return showChoiceSheet<String>(
      context: context,
      title: 'Add prompt',
      searchable: addable.length > 6,
      empty: 'Every library prompt is in here',
      failureText: PhoneSettingsFeedback.saveFailure,
      items: [
        for (final prompt in addable)
          ChoiceItem(value: prompt.id, label: prompt.name),
      ],
      selected: null,
      onPick: (promptId) async {
        final row = api.ModelPromptRow(
          id: _rowId(rows),
          part_: part,
          on_: true,
          promptId: promptId,
        );
        _setRows(_moved([...rows, row], row.id, part, inPart.length));
      },
    );
  }
}

/// A provider's logo, or a plain mark when it has none.
