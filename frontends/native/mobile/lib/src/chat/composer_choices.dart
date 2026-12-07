import 'package:flutter/foundation.dart';

import '../rust/api.dart' as api;

/// Next-send choices retained under their original machine and chat.
class ComposerChoices {
  final attachments = ValueNotifier<List<api.AttachmentInfo>>(const []);
  final speed = ValueNotifier<String>('default');
  final attachingSavedFile = ValueNotifier<String?>(null);
  final changingProject = ValueNotifier(false);
  final editingQueueEntries = <QueuedMessage>{};
  final queue = ValueNotifier<ComposerQueue>((
    messages: const [],
    paused: false,
    sending: null,
  ));
}

typedef ComposerQueue = ({
  List<QueuedMessage> messages,
  bool paused,
  String? sending,
});

class QueuedMessage {
  QueuedMessage(
    this.id,
    this.text,
    this.files,
    this.speed, {
    this.steeringRunId,
  });

  final String id;
  final String text;
  final List<api.AttachmentInfo> files;
  final String speed;
  String? steeringRunId;
  bool? steering;

  List<String> get attachmentIds => [for (final file in files) file.id];
}
