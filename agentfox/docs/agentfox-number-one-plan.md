# Plan: Make AgentFox the #1 Browser for Agents

The concrete v3 interface contract and migration gates are specified in
[`ideal-agent-interface-plan.md`](ideal-agent-interface-plan.md).

## Goal

AgentFox should win on the metric agents actually care about:

> **Complete the intended browser task correctly, with the fewest agent round trips, least output, lowest latency, and clearest recovery path.**

“Everything” does not mean copying every competitor feature. AgentFox should first dominate normal web tasks, then add broader platforms only when measured demand justifies them.

## Success criteria

Measure AgentFox against the installed direct Agent Browser binary, not `bunx` startup overhead.

| Metric | Target |
|---|---:|
| Core task completion | ≥99% |
| False-success actions | 0 |
| Cancellation recovery | 100% |
| Median agent tool calls per task | 20% fewer than Agent Browser |
| Median agent-visible output | 30% fewer tokens |
| Warm simple-command latency | <50 ms median |
| Link-navigation verification | No extra wait command |
| Install-to-first-task | <3 minutes |
| Browser remote-debug TCP listeners | 0 |
| Live regression suites | 100% pass |

## What “fewer commands” means

It means fewer **agent-to-tool round trips**, not fewer browser operations and not weaker verification.

Good reductions:

- `click` settles navigation and returns the destination URL, replacing `click` → `wait` → `get url`.
- `fill` returns the final observed value, replacing `fill` → `get value`.
- `check` and `select` return the resulting state.
- A bounded `run` executes a known sequence in one tool call and returns every step.

Bad reductions:

- Claiming success without checking the page.
- Hiding an unbounded script behind one command.
- Removing a wait when completion is genuinely asynchronous.
- Counting internal browser operations as free.

Correctness remains the first metric. Collapse calls only when AgentFox can return the verified postcondition in the original response.

## Phase 0 — Ship the build already proven

**Priority: immediate**

1. Commit and release the current cancellation, navigation, JSON, and configuration fixes.
2. Keep the Nix package and running daemon on the same revision as the checkout.
3. Keep the unit tests and live smoke suites as release gates.
4. Publish the exact build ID through both `agentfox version` and daemon health.

**Exit gate:** a clean install runs the fixed build without temporary wrappers or environment setup.

## Phase 1 — Make every result trustworthy

**Priority: P0**

### 1. Eliminate false success

Actions must reject incompatible targets:

- `fill` and `type`: editable elements only.
- `check` and `uncheck`: checkbox/radio controls only.
- `select`: select/list controls only.
- `upload`: file inputs only.
- Link and form actions: verify navigation when navigation starts.

Return an agent-ready error:

```json
{
  "success": false,
  "error": {
    "code": "invalid_target",
    "message": "fill requires an editable element; @e1 is a heading",
    "recovery": "Run snapshot -i and choose a textbox or combobox"
  }
}
```

Do not add generic retries. Validate before acting and verify deterministic postconditions after acting.

### 2. Standardize lifecycle behavior

Use one action lifecycle for CLI, HTTP, and MCP:

1. Resolve target.
2. Validate target type and state.
3. Perform trusted action.
4. Settle prompt/navigation caused by the action.
5. Return the observable result.
6. Clean up safely after cancellation.

### 3. Make failures recoverable

Every error should contain:

- Stable error code.
- Plain-language cause.
- Safe recovery instruction.
- Relevant tab, frame, selector, or ref when available.

**Exit gate:** the competitive task suite contains no successful no-ops and no poisoned sessions after errors or cancellation.

## Phase 2 — Win the everyday agent loop

**Priority: P1**

### 1. Generate useful help from the canonical command registry

Add:

```bash
agentfox version
agentfox help network list
agentfox help click
agentfox examples click
```

Help must show arguments, flags, defaults, JSON shape, one example, and common recovery advice. Generate it from the existing capability registry instead of maintaining another command catalog.

### 2. Complete semantic locators

AgentFox already supports role and text finders. Add label and test-ID strategies without requiring CSS:

```bash
agentfox find role button click --name Save
agentfox find text "Sign in" click
agentfox find label Email fill user@example.com
agentfox find testid submit click
```

Reuse the existing snapshot/accessibility data and trusted action handlers.

### 3. Make output compact by default

- Human `network list`: one line per request.
- `network get ID`: full detail and bodies.
- `--json`: complete structured data.
- Large responses: continuation token plus a clear next command.
- Never print duplicate lifecycle metadata unless requested.

### 4. Add a CLI batch command

Expose the existing bounded `browser.run` behavior through the CLI:

```bash
agentfox run '[
  ["fill", "#email", "user@example.com"],
  ["click", "#submit"],
  ["get", "url"]
]'
```

Stop at the first failure and return each completed step. Do not create a new workflow language.

### 5. Improve visual evidence

Add numbered annotations to screenshots using snapshot refs and bounding boxes. Keep ordinary screenshots unchanged.

**Exit gate:** the standard open → snapshot → act workflow returns verified outcomes with fewer agent tool calls and fewer output tokens than Agent Browser on the same tasks.

## Phase 3 — Match general-purpose table stakes

**Priority: P2**

Build only capabilities that materially improve measured task coverage:

1. **Authentication and accounts:** build named account listing, inspection, and cleanup on the existing `--account NAME` profile model. Retain `--restore` only as a legacy alias. Reuse existing cookie/storage import and export. Add OS/external credential providers only for fresh login or re-authentication; do not build custom secret storage.
2. **QA evidence:** annotated screenshots first; video recording second, using the existing display/FFmpeg stack where available.
3. **Accessibility:** add a structured audit command with violations, selectors, impact, and remediation links.
4. **Safety containment:** allowed-domain enforcement for navigation, requests, workers, WebSockets, and WebRTC, with fail-closed startup rules.
5. **Documentation reading:** readable rendered DOM plus direct markdown/`llms.txt` retrieval with strict output bounds.
6. **Session ergonomics:** scoped session ID generation, profile/restore status, and clear stale-session cleanup.

**Exit gate:** AgentFox covers authentication, QA, accessibility, documentation, and restricted-domain workflows without weakening its Firefox-native security model.

## Phase 4 — Turn the Firefox advantage into a moat

**Priority: continuous**

Double down on capabilities competitors cannot easily reproduce through CDP:

- Trusted Firefox input and native event provenance.
- Closed shadow DOM and UA-widget inspection.
- Frame-local refs with safe rebound behavior.
- Full request, response, WebSocket, and EventSource journals.
- Debugger, heap, runtime, storage, and process-tree access.
- Capsule rendering parity and hardware acceleration.
- No Firefox remote-debugging TCP listener.
- Deterministic cleanup and bounded resource use.

Package these as short, task-focused MCP operations instead of exposing raw internals first.

## Phase 5 — Expand beyond Firefox only when gated

**Priority: P3**

To become the default for “everything,” AgentFox will eventually need Chromium/Electron, Safari, mobile, and cloud browsers. Do not introduce a speculative provider framework.

Use this gate:

1. Firefox core score is ≥99%.
2. A real second backend is funded and ready to ship.
3. Extract only the interface required by that second implementation.
4. Keep native Firefox capabilities available through explicit capability discovery.

Suggested order:

1. Chromium/CDP for Electron and Chrome-only applications.
2. Remote/cloud provider adapter.
3. Safari WebDriver.
4. iOS/Android device providers.

**Exit gate:** adding an engine does not reduce Firefox capability, output consistency, or task reliability.

## Competitive benchmark

Create one small benchmark runner using the existing smoke-test style. Run identical tasks against AgentFox and Agent Browser.

Task groups:

- Navigation and reading.
- Forms and trusted interaction.
- Dynamic DOM and stale refs.
- Frames, dialogs, tabs, and downloads.
- Authentication and persistence.
- Request/response and stream inspection.
- Screenshots and visual QA.
- Accessibility.
- Failure recovery and cancellation.
- Adversarial pages and resource limits.

Record:

- Correct final state.
- False successes.
- Agent tool calls and underlying browser operations.
- Agent-visible bytes/tokens.
- Warm latency.
- Recovery commands.
- Browser and daemon crashes.

Publish the scoreboard for every release. A feature does not count until it improves a task score.

## First execution tranche

Do these next, in order:

1. Release the already-tested fixed build.
2. Keep `agentfox version` and generated detailed help covered by release checks.
3. Reject invalid action/target combinations.
4. Add compact network-list formatting.
5. Expose bounded CLI batch execution.
6. Add annotated screenshots.
7. Build and publish the competitive benchmark.

| Work | Primary code |
|---|---|
| Version and generated help | `src/cli.rs`, `src/capabilities.rs` |
| Action validation and postconditions | `src/browser/interaction.rs` |
| Compact output | `src/formatting.rs`, `src/cli.rs` |
| CLI batch reuse | `src/cli.rs`, existing MCP run path |
| Annotated screenshots | existing snapshot bounds and screenshot path |
| Competitive benchmark | one script beside the current live smoke tests |

## Delivery sequence

- **Week 1:** release current fixes; version/help; action-target validation.
- **Weeks 2–3:** compact output, CLI batch, benchmark scoreboard.
- **Weeks 4–6:** semantic locators, annotated screenshots, session ergonomics.
- **Weeks 7–10:** auth/state portability, domain containment, accessibility, QA recording.
- **Weeks 11–12:** hardening, documentation, packaging, and a public benchmark release.
- **After week 12:** add another browser backend only if the Phase 5 gate is satisfied.

## Explicit non-goals

- Do not clone Agent Browser command-for-command.
- Do not build a plugin framework before a second real provider exists.
- Do not invent a workflow language.
- Do not implement a custom credential vault.
- Do not trade Firefox-native access or security for superficial parity.
- Do not count features; count successfully completed agent tasks.

## Definition of #1

AgentFox is #1 when an agent can choose it by default and expect:

1. The action either worked or clearly failed—never silent success.
2. Navigation, prompts, and cancellation do not poison the session.
3. Output is compact enough to reason about in one turn.
4. Recovery instructions are immediately actionable.
5. Advanced Firefox access is available without a second tool.
6. The public benchmark shows better task success, fewer agent round trips, and lower output than the alternatives.
