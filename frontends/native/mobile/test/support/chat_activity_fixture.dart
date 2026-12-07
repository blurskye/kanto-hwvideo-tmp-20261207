import 'package:kanto/src/rust/api.dart' as api;

api.ChatHistory activityHistory() => api.ChatHistory(writers: [], times: [], rows: [
  const api.ChatRow.user(id: 'm:1', text: 'Tighten the spacing.', attachments: [], steered: false),
  _step('read', 'Read transcript.css', 10000),
  _step('test', 'Run transcript tests', 15000, failed: true),
  _step('edit', 'Edit transcript.css', 11000),
  const api.ChatRow.assistant(
    id: 'm:5', text: 'The spacing is tighter.', streaming: false, finalAnswer: true,
  ),
]);

api.ChatRow _step(String id, String title, int duration, {bool failed = false}) =>
    api.ChatRow.tool(
      id: 'tool:$id',
      title: title,
      target: null,
      state: failed ? api.ToolState.failed : api.ToolState.succeeded,
      details: '',
      durationMs: BigInt.from(duration),
      files: [],
      inGroup: false,
      scriptCall: false,
      script: null,
    );

api.PhoneUsageLimit limitState({
  bool queued = false,
  bool resumedAtReset = false,
  String? resumedAccount,
  String? successor,
}) => api.PhoneUsageLimit(
  runId: 'run-limit',
  provider: 'OpenCode',
  resetsAt: DateTime.now().millisecondsSinceEpoch ~/ 1000 + 180,
  resumeAtReset: queued,
  resumedAtReset: resumedAtReset,
  resumedAccount: resumedAccount,
  successorRunId: successor,
  canResume: !resumedAtReset && resumedAccount == null,
);

api.ChatHistory usageHistory(api.PhoneUsageLimit state) => api.ChatHistory(writers: [], times: [], rows: [
  const api.ChatRow.user(id: 'm:1', text: 'Draft the release notes.', attachments: [], steered: false),
  api.ChatRow.usageLimit(id: 'm:2', limit: state),
]);

const failedHistory = api.ChatHistory(writers: [], times: [], rows: [
  api.ChatRow.user(id: 'm:1', text: 'Summarize the week.', attachments: [], steered: false),
  api.ChatRow.notice(
    id: 'm:2', kind: api.NoticeKind.error, text: "Couldn't finish.",
    failedRun: api.FailedRunNotice(runId: 'saved-run', retryAllowed: false),
    names: [],
  ),
]);
