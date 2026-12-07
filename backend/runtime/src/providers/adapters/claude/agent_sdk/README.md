# Claude Agent SDK helper

Kanto uses the official Python SDK and its unmodified bundled CLI pinned in
[`release.txt`](release.txt), not a system `claude` installation.

Install on Linux with CPython 3.11 and venv support:

```sh
python3.11 kanto/backend/runtime/src/providers/adapters/claude/agent_sdk/install.py --data-dir /absolute/runtime-data
```

The installer uses hash-locked official PyPI wheels. `--wheelhouse /absolute/path`
installs offline. Stop SDK runs before `--replace`; the previous helper is retained.
The installer and daemon probe the pinned SDK and bundled CLI without inference.
Private sessions live separately under `provider-session-data`; do not delete them
when repairing an installation. Missing or incompatible sessions fail rather than
silently starting fresh. Sessions remain bound to their account, model, directory,
instructions and tool configuration.

All built-in tools, delegation, skills, plugins and setting sources are disabled.
Claude Code's built-in plugins are switched off by name in the launch settings and
its built-in subagents with `CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS`. If a release
still lists the built-in agents, they are accepted only while no delegation tool
is offered; any other skill, plugin or agent refuses the session.
Only Kanto's MCP tool search and invocation are exposed; Kanto validates captured
schemas, permissions and budgets where tools execute. SDK tool observations never
execute tools or write duplicate results. Instructions and MCP credentials stay out
of command-line arguments. Kanto supplies its own skills and instructions.

The SDK owns its internal model cycle. Kanto refuses finite model-attempt and
per-request pool limits it cannot enforce. Tool/time limits remain enforced and
session capacity is held until the process stops. SDK-reported turns, tokens and
estimated cost are recorded separately from HTTP attempts; estimated cost is not
a provider bill. Steering and report-back wait for an SDK result boundary.

Only direct egress (including ambient egress without an inherited proxy) is
supported. Unsupported proxy and HTTP-identity settings fail before inference.
Changed authorization interrupts the session; MCP rechecks it at every effect.
No live or paid calls are needed for offline helper probes and regression tests.

## Connection method and sign-in

This is the `agent_sdk` method of the `claude` provider. Use Claude browser
sign-in in Kanto. The bundled CLI receives the account's access token through
`CLAUDE_CODE_OAUTH_TOKEN` and uses a private `HOME` and `CLAUDE_CONFIG_DIR`.
It does not inherit a local Claude login or API key. The offline readiness
probe checks the installed bridge, SDK and bundled CLI versions, not the
account's login.

The `claude_code` method instead finds the installed `claude` on `PATH` (or
`KANTO_CLAUDE_PATH`), checks its version, and speaks stream-json directly.
It also uses Kanto's sign-in. Both transports use the same event codec and
expose only the tools supplied by Kanto's per-run MCP endpoint.
