import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'choice_page.dart';

/// The composer's model rows: favorites first, then every connected account's
/// models. A model name offered by more than one account says which one.
List<ChoiceItem<api.PhoneModelSelection>> modelChoiceItems(
  List<api.ProviderModels> models, {
  List<api.PhoneModelSelection> favorites = const [],
}) {
  final counts = <String, int>{};
  final accountsByLabel = <String, Set<(String, String)>>{};
  for (final entry in models) {
    accountsByLabel
        .putIfAbsent(entry.accountLabel, () => {})
        .add((entry.providerId, entry.accountId));
    for (final model in entry.models) {
      final key = model.label.toLowerCase();
      counts.update(key, (count) => count + 1, ifAbsent: () => 1);
    }
  }
  final items = [
    for (final entry in models)
      for (final model in entry.models)
        ChoiceItem<api.PhoneModelSelection>(
          value: entry.select(model),
          label: model.label,
          detail: entry.accountLabel,
          modelDetail: counts[model.label.toLowerCase()]! > 1
              ? _modelDetail(
                  entry,
                  model,
                  showAccountId:
                      accountsByLabel[entry.accountLabel]!.length > 1,
                )
              : null,
          provider: entry.providerId,
          logoSvg: entry.logoSvg,
        ),
  ];
  return [
    ...items.where((item) => favorites.contains(item.value)),
    ...items.where((item) => !favorites.contains(item.value)),
  ];
}

/// The label a saved model shows: its name, or null when no connected account
/// offers it any more.
String? modelChoiceLabel(
  List<api.ProviderModels> models,
  api.PhoneModelSelection? selection,
) {
  if (selection == null) return null;
  for (final entry in models) {
    for (final model in entry.models) {
      if (entry.select(model) == selection) return model.label;
    }
  }
  return null;
}

/// The composer's model list in its own sheet, for settings that pick one
/// model. The sheet closes after [onPick] saves; a failed save keeps it open
/// with a one-line banner.
Future<void> showModelChoiceSheet({
  required BuildContext context,
  required List<api.ProviderModels> models,
  required api.PhoneModelSelection? selected,
  required Future<void> Function(api.PhoneModelSelection value) onPick,
  String title = 'Model',
  String failureText = "Couldn't change the model.",
}) => showChoiceSheet<api.PhoneModelSelection>(
  context: context,
  title: title,
  failureText: failureText,
  searchable: true,
  items: modelChoiceItems(models),
  selected: selected,
  onPick: onPick,
);

/// One list of choices in its own sheet: a grabber, the title and the rows.
/// The sheet closes after [onPick]; a failed pick keeps it open with a banner.
Future<void> showChoiceSheet<T>({
  required BuildContext context,
  required String title,
  required List<ChoiceItem<T>> items,
  required T? selected,
  required Future<void> Function(T value) onPick,
  bool searchable = false,
  String empty = 'No results found.',
  String failureText = "Couldn't save that.",
}) => showPhoneSheet<void>(
  context: context,
  backgroundColor: KantoColors.of(context).panel,
  builder: (sheet) => SafeArea(
    top: false,
    child: ConstrainedBox(
      constraints: BoxConstraints(
        maxHeight: MediaQuery.sizeOf(sheet).height * .8,
      ),
      child: GrabberSheetBody(
        children: [
          ChoicePage<T>(
            key: ValueKey('page-$title'),
            title: title,
            failureText: failureText,
            searchable: searchable,
            emptyText: empty,
            items: items,
            selected: selected,
            onPick: onPick,
            onBack: () => Navigator.of(sheet).pop(),
            backLink: false,
          ),
        ],
      ),
    ),
  ),
);

String _modelDetail(
  api.ProviderModels entry,
  api.ModelChoice model, {
  required bool showAccountId,
}) {
  final account = showAccountId
      ? '${entry.accountLabel} (${entry.providerId}/${entry.accountId})'
      : entry.accountLabel;
  final protocol = switch (model.protocol) {
    api.PhoneModelProtocol.openAiCompatible => 'OpenAI Chat',
    api.PhoneModelProtocol.openAiResponses => 'OpenAI Responses',
    api.PhoneModelProtocol.anthropicMessages => 'Anthropic Messages',
    api.PhoneModelProtocol.alibabaChatCompletions => 'Alibaba Chat',
    api.PhoneModelProtocol.radiusMessages => 'Radius Messages',
    api.PhoneModelProtocol.claudeAgentSdk => 'Claude Agent SDK',
  };
  return '$account · $protocol';
}
