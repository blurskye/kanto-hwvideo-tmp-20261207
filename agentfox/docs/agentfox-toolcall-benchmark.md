# AgentFox Tool-Call Chaining Benchmark

## Purpose

Find cases where an agent needs prior product knowledge, repeated observations, or avoidable CLI/MCP round trips to complete a browser task.

No product fixes were applied during the original benchmark. The baseline below is retained for comparison.

## Resolution

The subsequent fix pass is complete:

- Compact MCP tool metadata fell from **424,866 bytes to 35,012 bytes** (91.8% smaller).
- `browser.run` now accepts act, see, and state steps, so open + all-frame/deep snapshot can share one call.
- The combined cross-frame + closed-shadow proof now completes in **2 MCP calls** with a 7,977-byte discovery result and verified DOM changes.
- Snapshots always include direct-frame summaries; `--all-frames` includes bounded child snapshots and switch paths; `--deep` adds compact actionable open/closed-shadow refs.
- Cross-context `find --all-frames --deep` acts directly and restores the prior selected frame.
- Read-only deep inspection preserves snapshot refs.
- Fill/type reject incompatible targets; fill, select, and check return verified state.
- Click results now surface DOM changes, final navigation URL/title, dialogs, popups, and downloads.
- JavaScript-triggered navigation settles, and stale navigation-event cleanup no longer rejects busy pages.
- MCP no longer duplicates structured payloads larger than 4 KiB in text content.
- CLI batch emits nested structured values and preserves eval expressions without double quote parsing.

Evidence: `/tmp/agentfox-mcp-two-call-final.json` and `/tmp/fixed-tools-final.json`.

## Method

- Build: `dev-agent-ready`, Firefox 152.0.4, native BiDi.
- Surfaces: direct CLI, CLI `batch`, and MCP stdio.
- Fixture: local forms, links, JavaScript navigation, dialogs, popups, nested cross-origin frames, open shadow DOM, and closed shadow DOM.
- Live evidence: DEV Community reCAPTCHA, Mastodon hCaptcha, Mail.tm email frames, and ad-heavy navigation.
- One **tool call** means one CLI invocation or one MCP `tools/call` request.
- Initialization and MCP `tools/list` are excluded from per-task call counts but measured separately.
- Batched steps still count as underlying browser operations; batching does not make them free.

## Scorecard

| Workflow | Direct CLI calls | CLI batch calls | MCP calls | Reasonable target |
|---|---:|---:|---:|---:|
| Discover form, fill four controls, click, verify | 10 | 2 | 3 | 2 |
| Follow ordinary link and verify destination | 4 | 2 | 3 | 2 |
| JavaScript-button navigation and verify | 5 | 2 | 3 | 2 |
| Discover and operate one cross-origin frame | 6 | 4 | 5 | 2–3 |
| Discover and operate nested cross-origin frame | 10 | 5–6 | 7–8 | 3 |
| Open and resolve a dialog | 6 | 2–3 | 3–4 | 2 |
| Detect a popup opened by a normal click | 4 | 2–3 | 3–4 | 2 |
| Discover and click open + closed shadow controls | 7 | 3 | 4 | 2–3 |
| Discover reCAPTCHA checkbox and image grid | 9 | Not safely batchable | 8–9 | 2–3 |

The target is not fewer browser operations. It is fewer agent round trips with verified outcomes.

## Measured MCP results

| Scenario | Tool calls | Output bytes | Time |
|---|---:|---:|---:|
| Form discovery + verified action | 3 | 9,642 | 2,442 ms |
| Cross-frame discovery + action | 5 | 11,912 | 697 ms |
| Shadow discovery prefix | 3 | 287,444 | 439 ms |
| Shadow actions after discovery | 1 | 814 | 802 ms |
| Known selectors, no discovery | 1 | 844 | 6,051 ms |

The one-call result is only possible when the agent already knows every selector and required action. It is not a discovery benchmark.

## Critical findings

### P0 — MCP advertises six tools but sends a 425 KB compact schema

Compact `tools/list` payload for the six tools: **424,866 bytes**.

| Tool | Compact schema size |
|---|---:|
| `browser.state` | 149,742 bytes |
| `browser.run` | 92,308 bytes |
| `browser.act` | 92,048 bytes |
| `browser.command` | 82,468 bytes |
| `browser.see` | 7,468 bytes |
| `browser.vision` | 824 bytes |

The six-tool surface is small by count but not by context cost. Large `oneOf` branches duplicate full command contracts across `act`, `run`, `state`, and `command`.

### P0 — Invalid actions can return successful no-ops

Observed:

```json
{"message":"fill h1","success":true}
```

The heading remained unchanged. An agent must spend another call verifying every action because `success` currently means that input dispatch finished, not that the intended state changed.

### P0 — JavaScript navigation is not settled

Observed immediately after clicking a button that navigates after 75 ms:

```json
{"message":"click #js-nav","navigated":false,"success":true}
{"success":true,"value":"http://127.0.0.1:41371/"}
```

A later wait reached the destination. The robust chain is therefore:

```text
click → wait URL → get URL
```

Ordinary links settle correctly, but still require a separate `get url` because the click result does not include the destination.

### P0 — Read-only deep inspection invalidates existing refs

Reproduction:

```text
snapshot → @e1
inspect --all-frames
fill @e1 value → Unknown or stale ref
```

There was no navigation or DOM mutation. Deep inspection replaces the active ref map with deep shared-node refs. An observation command therefore forces another snapshot before acting.

### P0 — Cross-frame discovery requires prior knowledge

The first DEV signup snapshot exposed only:

```text
@e26 [presentation] "reCAPTCHA"
```

It did not expose an iframe, child context, checkbox, or switch hint. The checkbox appeared only after out-of-band frame enumeration and an explicit frame switch:

```text
frame inventory → frame reCAPTCHA → snapshot → checkbox
```

The image challenge then required another top-frame observation, challenge-frame switch, and snapshot.

This is a cross-origin browsing-context issue, not shadow DOM.

### P0 — Busy pages can overflow navigation-event cleanup

On Mail.tm, attempting a normal refresh link produced:

```text
too many queued link-navigation events
```

The page's ads and nested frames generated enough navigation/load events to exhaust the bounded stale-event drain. A routine click failed before input was dispatched.

## High-impact findings

### P1 — Normal snapshots do not traverse shadow roots

The everyday snapshot omitted both open and closed shadow buttons.

Deep inspection found them and produced actionable refs, proving the engine can perform trusted clicks in both roots. The cost was:

- CLI snapshot: 3,801 bytes.
- CLI deep inspect: 130,229 bytes.
- MCP three-call discovery prefix: 287,444 bytes.

The capability exists, but the normal discovery path hides it behind a very large forensic response.

### P1 — Action responses omit deterministic postconditions

Observed action responses contain messages but not final state:

```json
{"message":"fill #name","success":true}
{"message":"select #priority","success":true}
{"message":"check #ready","success":true}
```

Required follow-ups include:

- `fill` → `get value`
- `check` → evaluate checked state
- `select` → get/evaluate selected value
- `click` → inspect result

This doubles calls for ordinary form work and is necessary because false success is currently possible.

### P1 — Dialog-opening clicks hide the dialog

Click result:

```json
{"message":"click #dialog","navigated":false,"success":true}
```

A separate `dialog status` call was required to learn the type and message, followed by accept and another status check.

### P1 — Popup-opening clicks hide the new tab unless predicted

A normal click that called `window.open()` returned no popup information. `tab list` was required to discover it.

Using `--new-tab` returned an ID, but no title or URL, so destination verification still needed another call. The agent must predict popup behavior before clicking to get the better result.

### P1 — Frame state is hidden and sticky

After `frame TARGET`, future snapshot, get, eval, and click operations silently target that frame until `frame parent` or `frame top` is issued. Results do not consistently remind the agent of the selected frame.

Nested-frame work required repeated:

```text
snapshot → frame → snapshot → frame → snapshot → click → verify
```

### P1 — `find` is current-frame only

Semantic find supports roles and text but does not search child frames or shadow roots. An agent must discover and select each context first.

### P1 — MCP `browser.run` reduces transport calls only after discovery

`browser.run` can combine known open/fill/click/eval/frame steps. It cannot:

- Snapshot during a run and branch on discovered refs.
- Search all frames.
- Use one step's observed output to choose a later step.
- Return a compact verified-state contract automatically.

It reduced the known form workflow to one call, but the realistic discover-then-act workflow still required three calls.

### P1 — MCP duplicates large results

MCP responses retain JSON text in `content` and the same object in `structuredContent`. Deep inspection is therefore approximately doubled on the wire and in clients that retain both representations.

## CLI-specific findings

### P1 — `batch --json` double-encodes every result

Batch output is an array whose `output` fields contain JSON strings:

```json
{"success":true,"output":"{\"success\":true,...}\n"}
```

Agents must parse JSON, then parse nested JSON again.

### P1 — Batch command strings are parsed twice

An eval expression containing `document.querySelector('#name')` lost its inner quoting and failed with:

```text
SyntaxError: private names aren't valid in this context
```

Base64 encoding the expression worked, but adds preparation and token overhead.

### P2 — Raw `href` differs from snapshot URL behavior

`snapshot --urls` reports resolved absolute URLs. `get attr REF href` returns the raw relative attribute. Passing that directly to `open` can be interpreted as a hostname, as observed with a Mail.tm `/en/view/...` link.

### P2 — Large command families are discoverable only after a second help level

`help network` lists actions; flags appear only under `help network list`. This is structurally correct but creates another discovery call when the agent does not already know the action.

## Positive results

- Ordinary anchor navigation settles and reports `navigated: true`.
- Frame refs are accepted directly by `frame @eN`.
- Nested cross-origin frames are controllable after explicit selection.
- Open and closed shadow controls can receive trusted input through deep refs.
- Re-rendered elements with stable selectors remain usable through existing refs.
- `browser.run` is effective for known deterministic sequences.
- Cancellation and prompt recovery remained healthy during the benchmark.
- Firefox exposed no remote-debugging TCP listener.

## Root cause pattern

AgentFox has the underlying capabilities, but they are split into separate context-specific operations:

```text
observe top → infer hidden context → enumerate → switch → observe again → act → verify → restore context
```

The engine is powerful. The agent-facing composition layer is missing.

## Prioritized fix targets

No fixes are included here. The later fix pass should prioritize:

1. Preserve refs across read-only inspection.
2. Reject incompatible action targets and return verified postconditions.
3. Settle all click-triggered navigation, including JavaScript and form navigation.
4. Return final URL/title, prompt, popup, and changed state directly from actions.
5. Add compact all-context snapshots with frame/shadow sections and frame-local refs.
6. Add cross-context semantic find.
7. Replace MCP schema duplication with compact discriminated contracts or profile-specific discovery.
8. Avoid duplicating full structured results in MCP text content.
9. Return native structured objects from CLI batch without double encoding.
10. Replace bounded event draining with an atomic event checkpoint/filter design.

## Evidence files

- `/tmp/agentfox-mcp-chain-bench.json`
- `/tmp/agentfox-tools.json`
- `/tmp/browser-run-schema.json`
- `/tmp/chain-shadow-snapshot.json`
- `/tmp/chain-shadow-inspect.json`
- `/tmp/chain-batch-discovery.json`
- `/tmp/chain-batch-action.json`
- `/tmp/agentfox-chain-bench-server.mjs`
- `/tmp/agentfox-mcp-chain-bench.mjs`

The local benchmark server and browser sessions were intentionally left available for follow-up. No existing headed windows or tabs were closed.
