import 'package:kanto/src/rust/api.dart' as api;

// Recorded showcase exec: mock-crisp/src/lib/showcase.ts:62-99, represented
// exactly as mobile_bridge/src/transcript.rs carries it to the phone.
final recordedScript = api.ToolScript(
  recorded: true,
  code:
      r'''const callers = await shell.execute("rg -nF 'summarize(' research tests");
const config = await file.read("research/config.py").catch(() => null);
const rule = await file.read("docs/sample-windows.md");
const history = await shell.execute("git log --oneline -3 -- research/pipeline.py");
return {
  callers: callers.stdout.trim().split("\n"),
  config: config ? "found" : "missing",
  rule: rule.split("\n")[2],
  history: history.stdout.trim().split("\n"),
};''',
  calls: [
    api.ScriptCall(
      name: 'shell.execute',
      target: "rg -nF 'summarize(' research tests",
      failed: false,
      pending: false,
      durationMs: BigInt.from(80),
    ),
    api.ScriptCall(
      name: 'file.read',
      target: 'research/config.py',
      failed: true,
      pending: false,
      durationMs: BigInt.from(10),
      error: 'No such file: research/config.py',
    ),
    api.ScriptCall(
      name: 'file.read',
      target: 'docs/sample-windows.md',
      failed: false,
      pending: false,
      durationMs: BigInt.from(20),
    ),
    api.ScriptCall(
      name: 'shell.execute',
      target: 'git log --oneline -3 -- research/pipeline.py',
      failed: false,
      pending: false,
      durationMs: BigInt.from(110),
    ),
  ],
  output: '''{
  "callers": [
    "research/pipeline.py:8:def summarize(observations, config):",
    "tests/test_pipeline.py:1:from research.pipeline import ResearchConfig, summarize"
  ],
  "config": "missing",
  "rule": "A window needs at least 12 observations before it is summarized.",
  "history": [
    "4f2c1a9 Summaries use a configurable sample window",
    "9b7e0d3 Keep citations with every claim",
    "1c5a6f2 Read each source once"
  ]
}''',
);
