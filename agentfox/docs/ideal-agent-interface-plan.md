# AgentFox Ideal Agent Interface Plan

## Implementation status

Implemented on the v3 native surface:

- Typed semantic `browser.act` targets for refs/selectors, role/name, text, label, and test IDs, with exact matching, automatic frame lookup, supported shadow-root lookup, and explicit not-found/ambiguity errors.
- Atomic open with pre-navigation network/console/error observers and optional interactive/full first snapshot.
- Structured error details, session IDs on successful command results, native snapshot labels/test IDs, focus/select semantic actions, and MCP capability discovery.
- Content-type-aware `get content` plus safe `get html` fallback for JSON and other non-HTML documents.

Still intentionally deferred to later phases: transactional multi-step workflows, frame-path hint caching, a bounded MCP event poll primitive, and checkpoint-backed ambiguous-write retry guidance.

**TODO — broader JSON API response handling:** expose a bounded first-class path from retained network response records to normalized API content (parsed JSON when valid, raw text otherwise), preserve status/content-type/request identity, report declared-vs-observed format mismatches, and avoid repeating authenticated or non-idempotent requests. The current page-content path handles top-level JSON navigations; retained subresource/API responses need this separate contract.

## Verdict

The current interface is powerful, but it is not yet ideal.

The **six-tool MCP topology is already close to the right shape**:

- `browser.act` — mutate the page.
- `browser.see` — observe the page.
- `browser.state` — inspect or manage browser state.
- `browser.run` — execute a known bounded sequence.
- `browser.vision` — return pixels.
- `browser.command` — exact advanced escape hatch.

Do not replace this with dozens of MCP tools, a natural-language browser sub-agent, or a workflow language. The host agent should remain the planner. AgentFox should be the deterministic, truthful browser actuator and sensor.

The remaining problem is semantic friction inside those six tools:

1. Setup and instrumentation are separate concepts, so an agent can miss the first navigation's network, console, download, or error events.
2. Semantic find and action are split, and `browser.see` can currently mutate through `find`, weakening the act/see model.
3. Frame and shadow-root context can require manual selection even when AgentFox already knows the target's context.
4. Results vary by operation, so agents must remember where URL, value, navigation, dialog, popup, download, and recovery data appear.
5. Common action schemas are compact but not self-explanatory enough; agents must retrieve skill pages or guess fields.
6. Most actions verify their mechanical outcome, but they do not provide one common way to express the user's intended postcondition.
7. A full snapshot after every mutation wastes tokens; no first-class revision/delta contract exists.
8. The default browser session can collide when multiple agents share one daemon.
9. Long-running events use SSE outside MCP, while bounded agent polling is missing.
10. Sensitive access is safe but coarse: `include_sensitive` reveals a broad category rather than a named field class.

## North star

For every browser capability the environment honestly supports, an agent should be able to:

1. **Start correctly in one call.** Launch/reuse a browser, arm requested observers before navigation, navigate, settle, and receive the first useful observation.
2. **Address a target directly.** Use a retained ref, role/name, label, text, test ID, or CSS without a mandatory preliminary find call.
3. **Act and verify in one call.** Receive the observed postcondition and all resulting browser effects.
4. **Continue from a small delta.** Avoid re-reading the whole page when only one region changed.
5. **Recover in one call.** Every failure supplies a stable code and a machine-usable next call when recovery is deterministic.
6. **Reach every deeper layer progressively.** Page semantics first, pixels second, page JavaScript third, native command escape hatch last.
7. **Never confuse execution with success.** No silent no-op, guessed selector, hidden retry, fabricated body, or false claim.

“Anything browser” means complete access through a capability ladder, not pretending every site or operating-system surface is automatable:

| Need | Preferred interface |
|---|---|
| Ordinary reading and forms | `browser.see`, `browser.act` |
| Known multi-step sequence | `browser.run` |
| Visual-only state | `browser.vision` |
| Tabs, dialogs, cookies, storage, network, downloads | `browser.state` |
| Page-specific logic | `browser.act` with `action: "eval"` |
| Rare native AgentFox capability | `browser.command` |
| Browser internals and debugger | Explicit debug capability only |

CAPTCHAs, unavailable credentials, OS dialogs outside Firefox, provider outages, and policy-denied secrets must remain honest boundaries.

## The ideal v3 contract

This should be an additive evolution of the existing six tools where possible. Do not create a second implementation path: every convenience input must normalize into the existing canonical native command contract.

### 1. One-call browser bootstrap

Extend `browser.act` open rather than adding a seventh setup tool:

```json
{
  "name": "browser.act",
  "arguments": {
    "session": "auto",
    "action": "open",
    "url": "https://example.com",
    "account": "work",
    "observe": {
      "network": true,
      "console": true,
      "errors": true,
      "downloads": true
    },
    "return": {
      "snapshot": "interactive"
    }
  }
}
```

Required semantics:

1. Resolve or create the scoped session.
2. Launch at `about:blank` when any pre-navigation observer is requested.
3. Arm requested observers.
4. Navigate to the URL.
5. Settle the navigation and prompt lifecycle.
6. Return page identity, observer status, and the requested first observation.

This fixes the current impossible ordering where opening the target page can happen before network capture starts. It also replaces the common `open → network start → reload → snapshot` sequence.

`observe` is explicit. Do not start every forensic collector by default: that would waste memory and expose more sensitive state than requested.

### 2. Scoped default sessions

For MCP:

- Omitted `session` should resolve to a session scoped to the MCP connection/session ID and authenticated owner.
- `session: "auto"` should explicitly request that behavior and return the resolved stable ID.
- An explicit session name remains available for reconnecting or sharing intentionally.
- CLI behavior can retain `default` for compatibility.

Every response must include the resolved session ID. This prevents unrelated agents from silently sharing the same selected tab, refs, profile, and frame state.

### 3. One universal target shape

Every target-taking action should accept a string shorthand or a typed target:

```json
{"target":"@e4"}
{"target":{"role":"button","name":"Save","exact":true}}
{"target":{"label":"Email"}}
{"target":{"text":"Sign in","exact":true}}
{"target":{"testId":"submit"}}
{"target":{"css":"form button[type=submit]"}}
```

Optional constraints belong inside the target:

```json
{
  "target": {
    "role": "button",
    "name": "Save",
    "within": "@e2",
    "context": "optional-context-id",
    "deep": true
  }
}
```

Resolution rules:

1. A retained ref is exact and carries its own frame/shadow context.
2. Semantic locators use accessibility data before DOM text heuristics.
3. Label lookup follows native labeling relationships.
4. Test ID supports one configured attribute name, defaulting to `data-testid`.
5. CSS is an explicit lower-level fallback.
6. Cross-frame and shadow resolution returns the owning context automatically; it must not require sticky manual frame selection.
7. Zero matches returns `target_not_found`.
8. Multiple viable matches returns `target_ambiguous` with a bounded candidate list. Never click the first guessed match.

Move mutation out of `browser.see view=find`. Keep a deprecated compatibility path, but make the preferred flow `browser.act` with a semantic target. `browser.see` may find and return candidates; it should not mutate.

### 4. Common settle and expectation contract

Every action gets the same optional controls:

```json
{
  "action": "click",
  "target": {"role":"button","name":"Continue"},
  "settle": "auto",
  "expect": {
    "url": "**/checkout",
    "visible": {"role":"heading","name":"Checkout"}
  },
  "return": {"delta": true}
}
```

`settle` values:

- `auto` — default; settle navigation, prompt, popup, download, and bounded DOM activity caused by the action.
- `none` — return after the native action completes.
- A typed object — explicit URL, load state, selector/target, predicate, or timeout.

Known actions retain automatic mechanical verification:

- fill/type → observed final value.
- check/uncheck → observed checked state.
- select → observed values and labels.
- upload → observed file count/names where browser policy permits.
- click → observed DOM/navigation/dialog/popup/download effects.

`expect` verifies user intent, not just mechanics. A failed expectation returns `expectation_failed`; it must not rewrite a successful click as if the intended page state occurred.

Do not add automatic retries. A retry can duplicate purchases, submissions, messages, uploads, and other irreversible actions.

### 5. One response envelope

Keep the existing `success` vocabulary and normalize all six tools around one bounded envelope:

```json
{
  "success": true,
  "session": "mcp-7f31",
  "page": {
    "context": "...",
    "url": "https://example.com/checkout",
    "title": "Checkout",
    "revision": 18
  },
  "result": {
    "action": "click",
    "target": {"ref":"@e4","role":"button","name":"Continue"},
    "verified": true
  },
  "effects": [
    {"kind":"navigation","url":"https://example.com/checkout"}
  ],
  "observation": {
    "kind": "delta",
    "fromRevision": 17,
    "toRevision": 18,
    "changed": []
  },
  "warnings": [],
  "truncated": false
}
```

Operation-specific data stays under `result`; common browser identity and effects never move.

For MCP, `isError` remains the protocol-level signal. Its `structuredContent` should contain the same error shape used by CLI and HTTP:

```json
{
  "success": false,
  "error": {
    "code": "target_ambiguous",
    "message": "3 buttons match role=button name=Save",
    "retryable": true,
    "at": {"session":"mcp-7f31","context":"...","revision":18},
    "candidates": [
      {"ref":"@e4","name":"Save","description":"Profile form"},
      {"ref":"@e9","name":"Save","description":"Billing form"}
    ],
    "recovery": {
      "tool": "browser.act",
      "arguments": {
        "action": "click",
        "target": {"ref":"@e4"}
      }
    }
  }
}
```

Recovery objects must be emitted only when AgentFox can construct a safe, valid next call. Otherwise return a short human-readable recovery explanation.

### 6. Revisioned observations and deltas

Every successful page observation should return a monotonically increasing page revision. Add:

```json
{
  "name": "browser.see",
  "arguments": {
    "view": "snapshot",
    "since": 17,
    "interactive": true
  }
}
```

Response behavior:

- If retained mutation history covers revision 17, return removed refs, changed nodes, new interactive refs, page identity, and relevant live-region text.
- If history is unavailable or the context navigated, return a bounded full snapshot with `reset: true`.
- Refs carry context and revision metadata internally, but stable rebound behavior remains available across ordinary rerenders.
- Navigation invalidates old-context refs explicitly.

Action responses should return a delta by default when there was a meaningful page change. This removes many `act → full snapshot` round trips without hiding verification.

### 7. Compact observations by default

Defaults should optimize agent reasoning, not forensic completeness:

- `browser.see` with omitted `view` → interactive snapshot.
- Snapshot → role, accessible name, state, compact text, ref, and frame ownership.
- `read` → structured readable content with headings and links, bounded and paginated.
- `get` → always `result.value`, regardless of title, URL, HTML, text, or attribute kind.
- Network list → method, status, type, origin/path, request ID, body availability, and timing summary.
- Network get → full headers and requested body detail.
- Inspect/runtime/debug → explicit advanced calls only.

All large collections use the same pagination vocabulary:

```json
{
  "items": [],
  "page": {"cursor":"opaque","hasMore":true,"next":{"cursor":"opaque"}}
}
```

Do not use operation-specific `offset`, `after`, `continuation`, and `nextToken` variants when one opaque cursor works.

### 8. Bounded events inside MCP

Keep SSE/NDJSON for long-running external collectors. Add bounded polling through `browser.state` for ordinary agents:

```json
{
  "name": "browser.state",
  "arguments": {
    "op": "events",
    "action": "poll",
    "cursor": "now",
    "kinds": ["browser.notification", "network.response"],
    "waitMs": 5000,
    "limit": 50
  }
}
```

The result includes an opaque next cursor. `cursor: "now"` means no replay; `cursor: "start"` explicitly requests retained history. This makes notifications and asynchronous browser effects available without asking an MCP agent to operate a separate streaming client.

### 9. Granular sensitive access

Retain `include_sensitive` for compatibility. Add a narrower preferred field selector:

```json
{
  "reveal": [
    "network.request.headers.authorization",
    "network.response.body"
  ]
}
```

Rules:

- Reveal nothing by default.
- A reveal applies only to the current call.
- Echo the granted reveal classes in the response.
- Never return secrets in error messages, traces, logs, candidates, or recovery arguments.
- Cookie/storage/clipboard/account-profile access remains owner scoped.
- Exported sensitive files remain mode `0600`.

Do not build an AgentFox password vault. Use persistent Firefox accounts and a headed human handoff for login/re-authentication. Add external credential-provider integration only when a real provider is selected.

### 10. Self-describing without schema explosion

Keep six MCP tools. Do not expose 57 native commands as 57 tools.

Add generated discovery through `browser.state`:

```json
{"op":"capabilities"}
{"op":"capabilities","topic":"browser.act.click"}
{"op":"capabilities","topic":"network"}
```

The response should be generated from the canonical registry and include:

- Whether the capability is available in this build/session.
- Exact accepted fields and enum values.
- Defaults and bounds.
- Sensitive-data classification.
- One minimal example.
- One common recovery example.
- Required preconditions, such as arming network capture before traffic.

Keep paginated skill pages for workflow teaching, but a routine agent should complete ordinary browsing without reading them first. Invalid calls should list the valid discriminators and point to one exact capabilities query.

## Ideal two-call loop

Unknown pages fundamentally require observation before choosing a precise target. Two agent calls is the honest optimum:

### Call 1 — setup and observe

```json
{
  "name":"browser.act",
  "arguments":{
    "session":"auto",
    "action":"open",
    "url":"https://example.com/login",
    "observe":{"network":true,"console":true,"errors":true},
    "return":{"snapshot":"interactive"}
  }
}
```

### Call 2 — semantic action, expectation, and delta

```json
{
  "name":"browser.run",
  "arguments":{
    "steps":[
      {"action":"fill","target":{"label":"Email"},"text":"fox@example.com"},
      {"action":"fill","target":{"label":"Password"},"text":"..."},
      {
        "action":"click",
        "target":{"role":"button","name":"Sign in"},
        "expect":{"url":"**/dashboard"},
        "return":{"delta":true}
      }
    ]
  }
}
```

A known page can be handled in one `browser.run` call with semantic targets. Do not add branching or references between arbitrary step outputs. If the next decision depends on new evidence, return control to the host agent.

## CLI shape

The CLI can retain its broad command vocabulary because humans and shell scripts benefit from direct verbs. It should mirror the same semantics:

```bash
agentfox open https://example.com \
  --observe network,console,errors \
  --return-snapshot interactive

agentfox click --role button --name Save \
  --expect-url '**/done' --return-delta

agentfox snapshot --since REVISION -i
agentfox events poll --cursor now --wait 5s
agentfox capabilities click
```

Do not force the CLI and MCP to have identical syntax. They must normalize into the same typed command plan and return the same semantic result.

## What not to build

- No `browser.do_task("buy this")` autonomous sub-agent. It duplicates the host model, obscures side effects, and makes recovery unauditable.
- No custom workflow language, loops, conditions, variables, or templates inside `browser.run`.
- No automatic retry of mutating actions.
- No dozens of MCP tools.
- No provider/plugin framework before a second real browser backend exists.
- No custom credential vault.
- No unbounded DOM, network, storage, heap, or video result.
- No secret access by default.
- No fake support for CAPTCHA solving, unavailable browser internals, or operating-system surfaces outside the Firefox process.

## Implementation sequence

### Phase 0 — Freeze evidence before changing the contract

1. Add golden transcripts for the current six MCP tools.
2. Define 25 representative tasks across navigation, forms, dynamic DOM, frames, shadow DOM, dialogs, tabs, downloads, authentication state, network, storage, events, pixels, and failure recovery.
3. Record task success, agent calls, returned bytes, latency, false successes, and recovery calls.
4. Version the current contract as v2 and proposed contract as v3.

**Exit gate:** every interface change can be measured against a fixed baseline.

### Phase 1 — One response and error model

Primary code:

- `src/capabilities/contract.rs`
- `src/capabilities/contract/surface.rs`
- `src/formatting.rs`
- `src/mcp.rs`
- `src/errors.rs`

Work:

1. Define common page identity, effects, warnings, truncation, and error/recovery fields.
2. Adapt existing operation results at the canonical response boundary rather than rewriting each transport.
3. Preserve operation-specific data under `result`.
4. Add golden parity tests for CLI JSON, HTTP, and MCP structured content.

**Exit gate:** an agent can parse success, page identity, effects, and failure identically for every routine operation.

### Phase 2 — Universal targets

Primary code:

- `src/browser/interaction.rs`
- Existing snapshot/ref and accessibility resolver code
- MCP normalization in `src/capabilities/contract/surface.rs`

Work:

1. Add the target union and one shared resolver.
2. Implement role/name, label, text, test ID, CSS, and retained-ref strategies.
3. Carry target context through action execution automatically.
4. Return bounded ambiguity candidates.
5. Route existing selector/ref inputs through the same resolver.
6. Deprecate mutation through `browser.see find`.

**Exit gate:** routine actions across direct frames and supported shadow roots need no manual frame switch or preliminary find call.

### Phase 3 — Atomic open and observer setup

Primary code:

- `src/browser/session.rs`
- `src/browser/observability.rs`
- `src/browser/page.rs`
- `src/capabilities/contract/registry.rs`

Work:

1. Add `observe` and `return` to open.
2. Launch blank, arm collectors, then navigate when required.
3. Return actual observer status and the first observation.
4. Scope omitted MCP sessions to the MCP connection/owner.
5. Preserve explicit named sessions and CLI compatibility.

**Exit gate:** initial navigation traffic and errors are capturable without reload, in one agent call.

### Phase 4 — Expectations and deltas

Primary code:

- `src/browser/interaction.rs`
- `src/browser/page.rs`
- `src/events.rs`

Work:

1. Add common `settle`, `expect`, and `return` controls.
2. Normalize navigation, DOM, dialog, popup, and download effects.
3. Add page revision tracking and bounded retained mutation summaries.
4. Return action deltas by default.
5. Fall back to a reset/full snapshot after navigation or a retention gap.

**Exit gate:** the benchmark needs at least 25% fewer follow-up snapshots/waits with no increase in false success.

### Phase 5 — Agent-sized state and events

Primary code:

- `src/browser/observability.rs`
- `src/events.rs`
- `src/server.rs`
- `src/formatting.rs`

Work:

1. Add compact network summaries.
2. Add bounded MCP event polling with opaque cursors.
3. Standardize collection pagination on opaque cursors.
4. Add granular reveal classes while preserving `include_sensitive`.

**Exit gate:** routine network/event/state inspection fits in one bounded model turn and never requires an external SSE process.

### Phase 6 — Generated capability discovery

Primary code:

- `src/capabilities/contract/registry.rs`
- `src/capabilities/contract/surface/help.rs`
- `skills/agentfox/MCP.md`

Work:

1. Generate `browser.state op=capabilities` from the existing registry.
2. Include build/session availability, fields, defaults, bounds, classification, examples, and preconditions.
3. Link validation errors to one exact capabilities topic.
4. Keep tool schemas compact and skill pages paginated.

**Exit gate:** an unfamiliar valid operation can be discovered and executed with at most one discovery call.

### Phase 7 — Migration and release

1. Advertise v2 and v3 contract versions in health and MCP initialization.
2. Keep existing selector strings, named sessions, `include_sensitive`, and command payloads working through a documented compatibility window.
3. Update all live smoke suites to test semantic v3 paths and v2 compatibility.
4. Rebuild the packaged CLI/daemon/engine together and verify their identities.
5. Publish benchmark deltas, not a feature-count announcement.

## Scorecard

Release v3 only when all gates pass:

| Metric | Required |
|---|---:|
| Core task completion | ≥99% |
| False-success actions | 0 |
| Unknown-page setup + first observation | 1 agent call |
| Known semantic form workflow | 1 agent call |
| Unknown semantic workflow | 2 agent calls before any new decision point |
| Manual frame switches for retained/semantic targets | 0 |
| Errors with stable code and relevant location | 100% |
| Deterministic errors with valid recovery call | 100% |
| Session usable after recoverable timeout/error | 100% |
| Initial navigation observable without reload | 100% |
| Median agent-visible output reduction vs v2 | ≥30% |
| Median tool-call reduction vs v2 | ≥25% |
| Secret exposure without explicit reveal | 0 |
| CLI/HTTP/MCP semantic parity tests | 100% |
| Live smoke suites | 100% |

## Priority order

The highest-value order is:

1. Common response/error envelope.
2. Universal semantic targets with automatic context.
3. Atomic open + observer setup + first snapshot.
4. Expectations and action deltas.
5. Scoped MCP default sessions.
6. Compact state and bounded event polling.
7. Generated capability discovery.
8. Granular secret reveal.

Do not begin annotated screenshots, video, credential-provider integration, another browser backend, or plugin architecture until the first four items pass the benchmark. Those features increase breadth; they do not fix the core agent loop.

## Definition of ideal

AgentFox is ideal when the host agent does not need to understand daemon startup, BiDi transport, frame selection, collector ordering, stale internal IDs, or operation-specific result shapes. It should need only four concepts:

1. **Open with the observations the task needs.**
2. **See the smallest useful state.**
3. **Act on an exact or semantic target and state the expected outcome.**
4. **Escalate to state, vision, eval, or native command only when necessary.**

Everything beneath that remains explicit, bounded, secure, and available—but not in the agent's way.
