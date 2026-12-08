# MCP and CLI quality audit

Baseline: 6a7773c. Findings below describe the baseline, not the implementation
follow-up. Evidence is source review and the historical
[tool-call benchmark](agentfox-toolcall-benchmark.md), not a new model success-rate
measurement. Priorities estimate impact on correctness, task round trips, and
context cost, in that order.

| Rank | Impact on success and cost | Finding and next step |
| --- | --- | --- |
| P0 | Hung calls block unrelated requests; retry can double-submit a mutation | Stdio processes one line through a blocking HTTP client before reading the next. Cancellation is a no-op there. HTTP disconnect drops the browser future, but a POSTed cancellation is silently ignored. Implement concurrent bounded stdio with cancellable daemon forwarding; preserve HTTP disconnect cancellation, add owner-scoped POST cancellation as a compatibility extension, and test that another call can use the session immediately. Cancellation is not rollback. |
| P0 | Unsafe remote deployment can expose accounts or host access | Preserve OAuth audience/scope/owner isolation. Reject malformed/duplicate Host and Origin; bound output and frame sizes. Reverse proxies must enforce TLS, canonical authority, and admission; browser/scripting access is not an OS, egress, or tenant sandbox. |
| P1 | Eliminates polling and cross-transport joins for async workflows | Add typed events read/long-poll to `browser.state` and CLI. Keep monotonic cursor, source filters, replay-gap information, bounded pages, and no browser command lock during wait. Keep SSE for continuously running collectors. |
| P1 | Prevents client incompatibility and silent operations | Final MCP 2026-07-28 is stateless, not initialized. Keep legacy stdio handshake, stamp modern responses consistently, distinguish request errors from tool errors, never execute request-only methods as notifications. Add opt-in progress for serial runs; use SSE on the originating POST if HTTP progress is emitted, not a GET stream. |
| P1 | Removes recovery calls and pays down model context cost on every task | The earlier pass shrank compact discovery from 425 KB to ~35 KB, but flattened schema unions still permit fields owned by another selector and obscure conditional defaults. Keep six stable names; reserve generic `browser.command` for parity, use focused generated help, and retain strict recursive runtime validation. Test byte budget and useful defaults rather than growing another union. |
| P1 | Fewer observations after normal mutations | AgentFox already has refs, scoped and interactive snapshots, action verification, navigation settling, and run open + snapshot. Dynamic applications still need explicit selector/URL/load waits; wait for an expected outcome, not global network idle by default (long-lived requests). Add meaningful compact deltas and pre-action actionable/stable waits with browser-side support, not fixed sleeps. |
| P2 | Removes the last privileged-only lifecycle operation | Add typed tab resource actions. Safe full discard/restore needs old/new context reconciliation, invalidated refs, active context selection and label retention; do not publish a raw shim that loses this bookkeeping. |
| P2 | Faster CLI discovery and predictable automation | Preserve JSON shape and exit meanings; add actionable structured details and completions based on the registry. Distinguish setup/daemon errors from target errors by code, direct non-JSON diagnostics to stderr, and show the verb + flags together in command help. |

## Protocol and transport

- The final [transport](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports)
  revision uses POST per request and supports a JSON result or request-local SSE.
  Modern capabilities come from optional `server/discover` and request metadata;
  no protocol sessions or GET streams are needed. Baseline offers discovery but
  also accepts initialize with the modern HTTP envelope (compatibility), omits
  modern server identity and result shaping on some responses, and re-probes
  its own health over HTTP for discover/list. Legacy stdio selects a supported
  version via initialize but does not enforce the handshake or retain client
  capabilities it does not use. Server capabilities are tools/resources, with
  no list change or resource subscriptions; prompts are not advertised.
- `tools/list` is a single bounded list (six entries, no nextCursor needed);
  silently returning page one for an unknown cursor is wrong. Same for the
  resource index. Skill index is a static resource; section URIs are readable
  but not described by a resource template. Avoid using public cache metadata
  for per-owner data or transient readiness.
- Tool schemas have no outputSchema. MCP structured results are objects and
  vision is native image content, not a JSON screenshot. Introduce outputSchema
  only when it covers the result shapes truthfully, including heterogeneous
  command/step families; an untyped object schema adds little. Existing tool
  names and validated execution failures are usefully distinct from unknown
  tools or malformed JSON-RPC; keep actionable failures in `isError`, with
  stable codes/details. Baseline small results are duplicated for legacy text
  clients, large successes get a stub (text-only agents lose the observation),
  and large failures duplicate the entire partial run.
- Valid notifications cannot generate responses. In baseline, non-object
  params can trigger notification error responses and HTTP notification
  `tools/call` executes side effects behind a 202. Null IDs and structured
  request param validation differ across transports. [Cancellation](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/cancellation)
  is a stdio notification; on final modern HTTP closing the request stream is
  the specified signal. Progress is per request via a progress token, not a
  global subscription; meaningful batch step counts are preferable to fabricated
  percentages for opaque BiDi calls.
- Host/Origin allowlists mitigate DNS rebinding on MCP and the event endpoint;
  baseline treats a non-text Origin like an absent one, and does not reject
  duplicate singleton headers. OAuth external introspection bounds latency and
  response size, checks active/audience/scope/sub, and derives ownership from
  the trusted subject; accounts, sessions, artifacts, and active request IDs
  are namespaced. Static token and stdio intentionally use the local owner.
  Remote raw BiDi, explicit profiles, file URLs and unrestricted artifact paths
  are denied. Plain local HTTP is not a public TLS endpoint. Review the
  separate daemon routes and proxy boundary before remote exposure.
- HTTP JSON input and BiDi frames have byte bounds, per-owner active calls and
  followers have quotas, and browser operations have deadlines. Baseline
  stdio lines, serialized aggregate responses, and blocking CLI response reads
  lack an explicit global bound. Vision has a 16 MiB input limit and private
  temporary file cleanup; avoid base64 in both content channels and document
  that PNG/JPEG can still be expensive for the model.

## Tool and CLI ergonomics

Keep the six tools: act/see/state give intent-level discovery, run amortizes
transport, vision returns pixels only, and command reaches all 61 canonical
operations (not all are admitted remotely). The canonical discriminator is
usually `action`, but curated state adds `op` and see adds `view`; document
these upfront and advertise CLI helper names beside MCP examples. Standardize
explicit targets/units/defaults; do not broaden oneOf branches just to help
clients that flatten them. `run` serializes its own steps and returns results
up to the failed step; it is not a transaction or a workflow interpreter.
Existing semantic find already reports bounded candidates with refs, unlike
some raw selector errors; preserve these in CLI JSON and teach retry on ambiguous,
stale ref, and vanished frame failures. Compact views, rendered text, URLs and
truncation are present; incremental snapshots and user-chosen response budgets
are missing.

CLI generated help is offline and machine-readable at command level. Nested
commands can require another help lookup; include a runnable short example for
frequent workflows. Batch JSON is already native-valued (not JSON encoded inside
strings), with a deliberately distinct shape. CLI result failures are generally
exit 1; JSON output uses stdout even on failure and human errors use stderr,
but main discards error details and some special commands have their own
formatting paths. Auto-start and health probes are useful; adoption of a stale
daemon and unbounded client-side response reads need explicit diagnostics. No
generated shell completions. Accounts and sessions have distinct lifecycle
commands; intentionally shared `default` and retained profiles should be
explained before examples, and parallel jobs should use explicit sessions.

## Comparison / concrete next gaps

- [Playwright MCP](https://github.com/microsoft/playwright-mcp) and its
  [snapshot guide](https://github.com/microsoft/playwright.dev/blob/main/mcp/snapshots.mdx):
  ref-first observations, narrower operations, explicit stale-ref errors and
  optional snapshot artifacts. AgentFox should match ease of picking verbs and
  actionable postconditions without multiplying overlapping tools.
- [agent-browser](https://github.com/vercel-labs/agent-browser): compact scoped
  snapshots, explicit baseline diff and batched actions. Add a diff mode tied to
  session/context and a previous observation ID; don't diff strings with
  potentially reassigned refs.
- Browser Use-style orchestration bundles page state and action outcomes into one
  loop. AgentFox can get much of that benefit with opt-in post-action compact
  observation and single-call wait/read, without adopting an autonomous agent.
- Stagehand-style act/observe/extract separates targeting, discovery and typed
  data extraction. AgentFox's find and see cover the first two; simple structured
  extraction of common records and tables without arbitrary eval is worth testing
  against the benchmark before adding an LLM dependency.
