import 'dart:async';

import '../rust/api.dart' as api;
import 'composer_choices.dart';

/// Composer state that stays with its chat when a screen closes, including
/// unconfirmed sends and the choices a reopened composer should show.
class PendingSends {
  final _sends = <(String, int, String), PendingSend>{};
  final _choices = <(String, int), ComposerChoices>{};
  final _retiringFiles = <(String, String)>{};
  final _drafts = <(String, int), RetainedDraft>{};
  final _sending = <(String, int), Future<void>>{};
  final _saving = <(String, int), ({String text, Future<void> done})>{};

  ComposerChoices choicesFor(String machineId, int chatId) =>
      _choices.putIfAbsent((machineId, chatId), ComposerChoices.new);

  bool fileIsQueued(String machineId, String id) => _choices.entries.any(
    (entry) =>
        entry.key.$1 == machineId &&
        entry.value.queue.value.messages.any(
          (item) => item.files.any((file) => file.id == id),
        ),
  );

  bool fileIsRetiring(String machineId, String id) =>
      _retiringFiles.contains((machineId, id));

  bool beginFileRetirement(String machineId, String id) =>
      !fileIsQueued(machineId, id) &&
      !_choices.entries.any(
        (entry) =>
            entry.key.$1 == machineId &&
            entry.value.attachingSavedFile.value == id,
      ) &&
      _retiringFiles.add((machineId, id));

  void endFileRetirement(String machineId, String id, {required bool removed}) {
    if (removed) {
      for (final entry in _choices.entries.toList()) {
        if (entry.key.$1 != machineId) continue;
        final attachments = entry.value.attachments;
        final files = attachments.value;
        final remaining = files.where((file) => file.id != id).toList();
        if (remaining.length != files.length) attachments.value = remaining;
      }
    }
    _retiringFiles.remove((machineId, id));
  }

  RetainedDraft? retainedDraft(String machineId, int chatId) =>
      _drafts[(machineId, chatId)];

  void retainDraft(
    String machineId,
    int chatId,
    RetainedDraft? previous,
    RetainedDraft draft,
  ) {
    final key = (machineId, chatId);
    if (identical(_drafts[key], previous)) _drafts[key] = draft;
  }

  void forgetDraft(String machineId, int chatId, RetainedDraft draft) {
    if (identical(_drafts[(machineId, chatId)], draft)) {
      _drafts.remove((machineId, chatId));
    }
  }

  Future<void>? draftSend(String machineId, int chatId) =>
      _sending[(machineId, chatId)];

  void beginDraftSend(String machineId, int chatId, Future<void> send) {
    _sending[(machineId, chatId)] = send;
  }

  void endDraftSend(String machineId, int chatId) {
    _sending.remove((machineId, chatId));
  }

  Future<void>? closingDraftSave(String machineId, int chatId) =>
      _saving[(machineId, chatId)]?.done;

  /// Display the closing editor's text before its save has an observed revision.
  String? closingDraftText(String machineId, int chatId) =>
      _saving[(machineId, chatId)]?.text;

  void trackClosingDraftSave(
    String machineId,
    int chatId,
    String text,
    Future<void> save,
  ) {
    final key = (machineId, chatId);
    _saving[key] = (text: text, done: save);
    unawaited(
      save.whenComplete(() {
        if (identical(_saving[key]?.done, save)) _saving.remove(key);
      }),
    );
  }

  PendingSend? sendFor(String machineId, int chatId, String text) =>
      _sends[(machineId, chatId, text)];

  void remember(String machineId, int chatId, PendingSend send) {
    _sends[(machineId, chatId, send.text)] = send;
  }

  void forget(String machineId, int chatId, String text) {
    _sends.remove((machineId, chatId, text));
  }
}

/// The original dispatch, before the reply went missing.
class PendingSend {
  PendingSend(this.text, this.revision, this.draftText, this.files, this.speed);

  final String text;
  final int revision;
  final String draftText;
  final List<api.AttachmentInfo> files;
  final String speed;

  List<String> get attachmentIds => [for (final file in files) file.id];
}

/// Unsaved editor text retained across navigation, with its observed revision.
class RetainedDraft {
  RetainedDraft(this.text, this.revision, this.verifyText, this.sentText);

  final String text;
  final int? revision;
  final String? verifyText;
  final String? sentText;
}
