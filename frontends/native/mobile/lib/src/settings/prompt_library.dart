// The machine's prompt library as the phone holds it: read, saved one change
// at a time, and who uses each prompt in plain words. Shared by Settings ›
// Prompts and every prompt stack.
import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';

import '../action_feedback.dart';
import '../bridge.dart';
import '../rust/api.dart' as api;
import 'phone_preferences.dart';
import 'phone_settings_detail.dart' show SettingsRead;

/// The prompt model rules write summaries with unless one picks another.
const defaultSummaryPrompt = 'kanto-compaction';

final _random = math.Random();

/// A new id for a library prompt or a stack block: never "own" and never
/// "inherit:…", which the machine keeps for its own blocks.
String newPromptId(String lead) =>
    '$lead${DateTime.now().microsecondsSinceEpoch.toRadixString(36)}'
    '${_random.nextInt(1 << 30).toRadixString(36)}';

/// The first line of a body, as plain words.
String promptFirstLine(String body) =>
    (body.split('\n').where((line) => line.trim().isNotEmpty).firstOrNull ??
            '')
        .replaceAll(RegExp(r'[*_`#>]'), '')
        .trim();

/// A list of names as a sentence: "A", "A and B", "A, B and 2 more".
String promptNameList(List<String> names) => switch (names.length) {
  0 => '',
  1 => names.first,
  2 || 3 =>
    '${names.sublist(0, names.length - 1).join(', ')} and ${names.last}',
  _ => '${names.take(3).join(', ')} and ${names.length - 3} more',
};

class PromptLibrary extends ChangeNotifier {
  PromptLibrary({required this.bridge, required this.machineId});

  final KantoBridge bridge;
  final String machineId;

  /// A save moved the machine's settings from `before` to `after`.
  void Function(int before, int after)? onSaved;

  api.PhonePromptLibrary? value;

  /// The model rules, to say which of them use a prompt.
  api.ModelRulesPage? rules;

  final _read = SettingsRead<api.PhonePromptLibrary>();
  final _rules = SettingsRead<api.ModelRulesPage>();
  StreamSubscription<api.MachineUpdate>? _updates;
  Future<void> _queue = Future.value();
  int _saving = 0;
  bool _disposed = false;

  /// Reads the library and follows the machine's changes.
  void start() {
    _updates = bridge.watchMachine(machineId).listen((update) {
      if (update
          case api.MachineUpdate_DataChanged(
            machineId: final changed,
            :final domain,
          )
          when changed == machineId &&
              (domain == api.PhoneChangeDomain.configuration ||
                  domain == api.PhoneChangeDomain.all)) {
        unawaited(refresh());
      }
    }, onError: (Object _) {});
    unawaited(refresh());
  }

  Future<void> refresh() async {
    if (_saving > 0) return;
    unawaited(
      _rules.load(() => bridge.modelRules(machineId), () {
        rules = _rules.value;
        _changed();
      }),
    );
    await _read.load(() => bridge.promptLibrary(machineId), () {
      final read = _read.value!;
      if (read.revision >= (value?.revision ?? -1)) {
        value = read;
        _changed();
      }
    });
  }

  api.LibraryPromptRow? prompt(String id) =>
      value?.prompts.where((prompt) => prompt.id == id).firstOrNull;

  /// Adds [prompt] or changes the one with its id. Returns null once saved,
  /// else the line to show.
  Future<String?> save(api.LibraryPromptRow prompt) => _write(
    (revision) => bridge.saveLibraryPrompt(
      machineId: machineId,
      revision: revision,
      prompt: prompt,
    ),
  );

  /// Deletes a prompt; copies of it stay in their stacks as written text.
  Future<String?> delete(String id) => _write(
    (revision) => bridge.deleteLibraryPrompt(
      machineId: machineId,
      revision: revision,
      id: id,
    ),
  );

  /// Runs [change] after any change before it, against the newest library. A
  /// change made elsewhere first reads the library again and tries once more.
  Future<String?> _write(
    Future<api.PhoneLibrarySave> Function(int revision) change,
  ) {
    final run = _queue.then((_) async {
      _saving++;
      _read.cancel();
      try {
        for (var attempt = 0; ; attempt++) {
          final revision =
              value?.revision ??
              (await bridge.promptLibrary(machineId)).revision;
          switch (await change(revision)) {
            case api.PhoneLibrarySave_Saved(library_: final library):
              onSaved?.call(revision, library.revision);
              value = library;
              _changed();
              return null;
            case api.PhoneLibrarySave_Changed():
              value = await bridge.promptLibrary(machineId);
              _changed();
              if (attempt > 0) return StaleAction.prompts.message;
          }
        }
      } catch (_) {
        return PhoneSettingsFeedback.saveFailure;
      } finally {
        _saving--;
      }
    });
    _queue = run.then((_) {}, onError: (Object _) {});
    return run;
  }

  /// Who sends a prompt, in a few words: "Every agent and bot", "Used by
  /// Atlas, Scout +2" or "Not used yet".
  String usersOf(api.LibraryPromptRow prompt) {
    final uses = [
      for (final use in value?.uses ?? const <api.PhonePromptUse>[])
        if (use.promptId == prompt.id) use,
    ];
    if (prompt.everyone.isNotEmpty) {
      final off = {
        for (final use in uses)
          if (use.mode == api.PhonePromptUseMode.inherited && !use.on_)
            use.owner,
      };
      final agents = off.whereType<api.PhoneStackOwner_Agent>().length;
      final bots = off.length - agents;
      if (off.isEmpty) return 'Every agent and bot';
      String count(int n, String one) => '$n $one${n == 1 ? '' : 's'}';
      final but = [
        if (agents > 0) count(agents, 'agent'),
        if (bots > 0) count(bots, 'bot'),
      ].join(' and ');
      return 'Every agent and bot but $but';
    }
    final names = <String>[
      ...{
        for (final use in uses)
          if (use.on_ && use.mode != api.PhonePromptUseMode.inherited)
            use.ownerName,
      },
      ..._ruleNames(prompt.id, switchedOn: true),
    ];
    if (names.isEmpty) return 'Not used yet';
    final shown = names.length > 2
        ? '${names[0]}, ${names[1]} +${names.length - 2}'
        : names.join(', ');
    return 'Used by $shown';
  }

  /// Everyone a prompt's deletion takes it from, by name.
  List<String> holdersOf(String id) => [
    ...{
      for (final use in value?.uses ?? const <api.PhonePromptUse>[])
        if (use.promptId == id && use.mode != api.PhonePromptUseMode.inherited)
          use.ownerName,
    },
    ..._ruleNames(id, switchedOn: false),
  ];

  /// The model rules that use a prompt in their stack (switched on, when
  /// [switchedOn]) or write summaries with it.
  List<String> _ruleNames(String id, {required bool switchedOn}) {
    final page = rules;
    if (page == null) return const [];
    bool uses(api.PhoneModelRule rule, {bool widest = false}) =>
        (rule.summaryPrompt ?? (widest ? defaultSummaryPrompt : null)) == id ||
        (rule.prompts ?? const <api.ModelPromptRow>[]).any(
          (row) => row.promptId == id && (row.on_ || !switchedOn),
        );
    final models = <String, String>{};
    for (final provider in page.providers) {
      for (final model in provider.models) {
        if (uses(model.rule)) models[model.id] = model.label;
      }
    }
    return [
      if (uses(page.all, widest: true)) 'Every model',
      for (final provider in page.providers)
        if (uses(provider.rule)) 'All ${provider.label} models',
      ...models.values,
    ];
  }

  void _changed() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _updates?.cancel();
    _read.cancel();
    _rules.cancel();
    super.dispose();
  }
}
