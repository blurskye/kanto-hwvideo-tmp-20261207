/// Only known stale-action messages may pass through to the user. In
/// particular, never display a raw StateError or bridge error.
enum StaleAction implements Exception {
  machine('Machine changed.'),
  shortcuts('Shortcut page changed.'),
  draft('The draft changed. Reopen the chat.'),
  rules('These rules changed elsewhere.'),
  prompts('These prompts changed elsewhere.');

  const StaleAction(this.message);
  final String message;

  static String? messageFor(Object error) =>
      error is StaleAction ? error.message : null;
}
