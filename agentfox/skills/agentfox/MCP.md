# AgentFox MCP skill

This guide targets the `native-contract-v3` six-tool surface.

Retrieve one page at a time with `browser.state`:

```json
{"name":"browser.state","arguments":{"op":"skill","action":"get","section":"core"}}
```

Use `action: "list"` to list pages. Start with `core`. To retrieve the complete MCP guide in one call, use:

```json
{"name":"browser.state","arguments":{"op":"skill","action":"full"}}
```

## core

AgentFox exposes six MCP tools:

- `browser.act`: navigation, trusted input, frame selection, waits, eval, and capture.
- `browser.see`: snapshot, inspect, read, get, and semantic find.
- `browser.state`: capability discovery, skill pages, sessions, tabs, dialogs, cookies, storage, network, console, errors, runtime, downloads, clipboard, and permissions.
- `browser.run`: 1–64 serial act, see, or state steps; stops at `failedStep`.
- `browser.vision`: screenshot returned as native MCP image content.
- `browser.command`: advanced exact command/payload escape hatch.

All tools accept optional `session` (default `default`). Read results from `structuredContent`, not `content[0].text`; large text content is intentionally summarized.

Preferred first call: atomically arm observers before navigation and return the first snapshot.

```json
{
  "name":"browser.act",
  "arguments":{
    "session":"task",
    "action":"open",
    "url":"https://example.com",
    "observe":{"network":true,"console":true,"errors":true},
    "return":{"snapshot":"interactive"}
  }
}
```

Discover the exact live contract without loading a skill page:

```json
{"name":"browser.state","arguments":{"op":"capabilities","topic":"open"}}
```

Omit `topic` for the complete canonical manifest.

Second call: act with returned refs. Actions already return verified values, DOM changes, navigation URL/title, dialogs, popups, or downloads when available.

Account = named persistent login state; profile = its storage; session = running browser; tabs share its login state. Use one explicit session per parallel task. `default` is shared with other clients of the same tenant, including local CLI, and its profile is retained—not ephemeral.

```json
{"name":"browser.state","arguments":{"op":"identity","filter":"all"}}
{"name":"browser.state","arguments":{"session":"task","op":"session","action":"open","launch_options":{"account":"work"}}}
{"name":"browser.state","arguments":{"session":"task","op":"session","action":"info"}}
```

For per-session routing, add a `launch_options.proxy` URL (HTTP(S) or SOCKS5(H))
or, only for trusted local MCP, `launch_options.vpn: "wireguard:/absolute/client.conf"`
(or `openvpn:/absolute/client.ovpn`). These are exclusive. Add
`persist_network: true` to save effective settings to the named account.
After provisioning, use `launch_options: {"account":"work","use_account_network":true}`
to require the stored proxy/VPN without putting credentials in tool arguments.
Optional `timezone`, `locale` and `accept_languages` do not synthesize an identity.
`geo_consistency: "auto"` reports a skip if there is no trusted resolver.
Read sanitized status from `op=session action=info`; use `action=net-check`
to intentionally send an exit-IP probe from the browser.

Then navigate with `browser.act action=open` and the same `session`. `launch_options.account` also works directly on that open. Check the returned `identity` before acting. Accounts work in both local and OAuth MCP; OAuth account names are isolated by authenticated owner. Local `launch_options.user_data_dir` is an advanced explicit profile override, mutually exclusive with account and unavailable to OAuth users. A profile cannot be used concurrently by two sessions. Opening a live session with a different identity or launch setting fails; it never silently switches.

Get another workflow page instead of guessing fields:

```json
{"name":"browser.state","arguments":{"op":"skill","action":"get","section":"observation"}}
```

## observation

Choose the smallest observation:

```json
{"name":"browser.see","arguments":{"session":"task","view":"read"}}
{"name":"browser.see","arguments":{"session":"task","view":"get","kind":"title"}}
{"name":"browser.see","arguments":{"session":"task","view":"snapshot","interactive":true}}
{"name":"browser.see","arguments":{"session":"task","view":"snapshot","interactive":true,"all_frames":true}}
{"name":"browser.see","arguments":{"session":"task","view":"snapshot","interactive":true,"deep":true}}
{"name":"browser.see","arguments":{"session":"task","view":"snapshot","interactive":true,"all_frames":true,"deep":true}}
```

Snapshot shape:

- `elements[]`: selected document controls.
- Normal snapshots include direct `frames[]` summaries.
- `all_frames` adds `frames[].elements[]`, context IDs, parent IDs, and `framePath`.
- `deep` adds actionable open/closed-shadow refs in `shadowElements[]`.
- Frame/shadow nodes remain context-aware; they are not flattened into top-document elements.

Refs survive ordinary re-renders and read-only inspect. Navigation/context destruction invalidates refs. Frame refs require selecting their context first; child-frame shadow refs require their frame path.

Use semantic targets directly for mutation. The resolver searches frames by default, can pierce supported shadow roots, restores the previous selected frame, and returns `target_not_found` or `target_ambiguous` instead of guessing:

```json
{"name":"browser.act","arguments":{"session":"task","action":"click","target":{"role":"button","name":"Submit","exact":true}}}
{"name":"browser.act","arguments":{"session":"task","action":"fill","target":{"label":"Email address"},"text":"fox@example.com"}}
{"name":"browser.act","arguments":{"session":"task","action":"click","target":{"testId":"save-button","deep":true}}}
```

`browser.see view=find` remains available for read-only candidate discovery and compatibility.

Use inspect only for forensic detail:

```json
{"name":"browser.see","arguments":{"session":"task","view":"inspect","all_frames":true,"max_nodes":200,"depth":8}}
```

Use `browser.vision` when pixels are required.

## interaction

Known top-document actions:

```json
{"name":"browser.act","arguments":{"session":"task","action":"fill","selector":"@e1","text":"fox@example.com"}}
{"name":"browser.act","arguments":{"session":"task","action":"check","selector":"@e2"}}
{"name":"browser.act","arguments":{"session":"task","action":"select","selector":"@e3","values":["High"]}}
{"name":"browser.act","arguments":{"session":"task","action":"click","selector":"@e4"}}
```

Verified results:

- fill/type: `value`.
- check/uncheck: `checked`.
- select: `value` and `label`.
- click: `changes`, final navigation URL/title, `dialog`, `popup`, or `download`.
- Invalid action/target combinations return `isError`.

Frame action after all-frame discovery:

```json
{
  "name":"browser.run",
  "arguments":{
    "session":"task",
    "steps":[
      {"action":"frame","target":"FRAME_CONTEXT"},
      {"action":"click","selector":"FRAME_REF"},
      {"action":"frame","target":"top"}
    ]
  }
}
```

Nested frames require `framePath` order. Manual frame selection is sticky. Prefer cross-context find when semantic lookup is enough.

Dialogs can be opened and resolved in one run:

```json
{
  "name":"browser.run",
  "arguments":{
    "session":"task",
    "steps":[
      {"action":"click","selector":"@e4"},
      {"op":"dialog","action":"accept"}
    ]
  }
}
```

A normal popup click returns ID/URL/title without switching. Set `new_tab: true` to activate it. Delayed JavaScript navigation settles automatically.

Deep refs produce trusted input for open and closed roots. Anti-bot widgets may be inspected/tested, but do not automate image/audio challenge solutions.

## state

Tabs/dialogs:

```json
{"name":"browser.state","arguments":{"session":"task","op":"tabs"}}
{"name":"browser.state","arguments":{"session":"task","op":"switch","target":"TAB_ID"}}
{"name":"browser.state","arguments":{"session":"task","op":"dialog","action":"status"}}
```

Network capture must start before traffic:

```json
{"name":"browser.state","arguments":{"session":"task","op":"network","action":"start"}}
{"name":"browser.state","arguments":{"session":"task","op":"network","action":"list","include_bodies":true,"include_sensitive":true}}
{"name":"browser.state","arguments":{"session":"task","op":"network","action":"get","request":"REQUEST_ID","include_sensitive":true}}
{"name":"browser.state","arguments":{"session":"task","op":"network","action":"stop"}}
```

Use `op: "events"` with `action: "read"` or `"wait"`. Pass `kinds` and `origins`
arrays to filter at the source. Example:

```json
{"name":"browser.state","arguments":{"session":"task","op":"events","action":"wait","kinds":["browser.notification"],"origins":["https://example.com"],"wait_ms":10000}}
```

Omit `after` for the live tail or pass `"0"` for replay. Resume with
`nextCursor` as `after` and `streamId` as `stream_id`; keep the same filters.
Any nonzero `after` requires `stream_id`.
`hasMore` means another page is available. `replayGap` means some history
was evicted; `event_stream_reset` means start a new cursor. A timeout is an
empty success, not a tool error. Continuous collectors can still use
`GET /v1/events` SSE. Web Push must be enabled on every new session with
`launch_options.web_push=true`; persistence requires the same account/profile.
The event ledger is in-memory, not a durable notification queue.

Use `op: "tab-resource"` for `status`, `get-policy`, `set-policy` (with
`frozen`), `clear-policy`, `freeze`, `thaw`, `discard`, `list-discarded`,
and `restore`. `target` is a top-level ID, label or zero-based index. Select a
different tab before discard. Save `resource` for status or restore; use
`list-discarded` to recover a lost handle. Restore selects the tab and preserves
its label, but the document is new even if the BiDi ID is unchanged. Take a
fresh snapshot and restart any captures you need.

- `get` includes bodies by default; `list` requires `include_bodies`.
- Body values require `include_sensitive`.
- Values are at `records[].bodies.request` and `.response`.
- Sensitive request headers, including Authorization, are at `records[].requestData.headers` when `include_sensitive` is true; this does not require eval.
- A body lookup timeout retires only that lookup and leaves eval/browser control available.
- Binary bodies are base64; `bodyMetadata` carries encoding, size, hash, truncation, and errors.
- Use `action: "http-replay"` with `replay_headers`, `allow_sensitive_headers`, and `include_sensitive` all true to replay a captured bearer-authenticated request inside the browser context.

Downloads: start tracking before click, then list/wait/get/cancel through `browser.state` with `op: "download"`. The initiating click can return `download` directly.

Cookies/storage/clipboard redact values unless `include_sensitive` is true. Cookie `domain` filters include subdomains; cookie export supports `format: "netscape"` for curl-compatible jars. `storage` with `area: "local"`, `action: "list"`, and `include_sensitive: true` returns all current key/value pairs. Storage can target explicit frame context IDs or all frames.

Console/errors must be started before the event. Use `op: "console"` or `op: "errors"`; inspect `structuredContent` for bounded entries and dropped counts.

Close only the task's session; its account/profile is retained for reopening:

```json
{"name":"browser.state","arguments":{"session":"task","op":"session","action":"close"}}
{"name":"browser.state","arguments":{"op":"identity","filter":"inactive"}}
```

`op: "tab-close"` closes a tab instead. Legacy `op: "close"` still means tab-close, not session-close. Do not use `op: "close-all"` unless the user approved closing every session of this tenant.

## advanced

AgentFox uses inherited BiDi pipes by default. For explicit loopback WebSocket interoperability, set launch options on the first open:

```json
{"name":"browser.act","arguments":{"session":"task","action":"open","url":"https://example.com","launch_options":{"engine_transport":"websocket","bidi_port":0}}}
```

Read the selected endpoint with `browser.state` using `op: "session"`; it appears under `diagnostics.bidiEndpoint`. A WebDriver session has one controlling client, so external automation libraries should launch their own engine process rather than attach to an AgentFox-owned active session.

Use `browser.run` to reduce transport calls for known serial work. It can contain act, see, and state steps, but it cannot branch on an earlier step's result.

Two-call all-context pattern:

```json
{
  "name":"browser.run",
  "arguments":{
    "session":"task",
    "steps":[
      {"action":"open","url":"https://example.com"},
      {"view":"snapshot","interactive":true,"all_frames":true,"deep":true}
    ]
  }
}
```

Then submit a second run containing frame selection and actions using the returned refs.

Capture choices:

- `browser.vision`: pixels returned to the model.
- `browser.act` with `action: "screenshot"`: file/result workflow.
- `browser.act` with `action: "scroll"`: pass a CSS-pixel `amount` target,
  or use `notches` for exact mouse steps in pipe mode. `device: "touchpad"`
  selects a pixel pan instead; results report actual offsets.
- `browser.act` with `action: "capture"`: packed scrolling capture.
- `browser.act` with `action: "pdf"`: print selected context.

Use `browser.act` eval for ordinary page JavaScript. Every `browser.see` get result uses the `value` field. Use `kind: "content"` for content-type-aware retrieval: JSON documents return parsed JSON, HTML returns markup, and other documents return text with `format`, `contentType`, and mismatch warnings. `kind: "html"` keeps compatibility but normalizes non-HTML documents rather than returning AgentFox viewer chrome. Wait for a stable selector/load state before reading a dynamic app. Use `browser.command` only when convenience tools do not expose the canonical command:

```json
{"name":"browser.command","arguments":{"session":"task","command":"COMMAND","payload":{}}}
```

Advertised schemas are compact; runtime validation remains command/action-specific. Unknown fields and invalid combinations return `isError`.

### AgentFox Shields

Use `browser.state {"op":"adblock"}` for status. To update the selected site's
policy: `{"op":"adblock","shield":{"op":"set","scope":"site","level":"off"}}`.
Use `shield.op` of `blocked`, `lists`, `update`, `rules`, `add-rules`, or
`clear-rules`; add `shield.cursor` for paging or `shield.rules` to add rules.
Per-tab policy uses `scope:"context"` and the optional top-level `context` ID.
A named account can retain `launch_options:{"account":"name","adblock":"standard"}`.
Shields and scriptlets both default off. Adblock is part of the `network`
canonical command; use `action:"adblock"` with `browser.command`.

## debugging

Check every MCP result:

- `isError: true` means failure even when JSON-RPC succeeded.
- `browser.run` returns `failedStep` plus completed `steps`.
- A stale ref after navigation requires a new snapshot.
- A disappeared frame requires selecting top and observing again.
- Respect truncation, continuation, redaction, dropped counts, and bounds.

Debugging order:

1. `browser.see` get URL/title.
2. Snapshot with `all_frames` and `deep`.
3. `browser.vision` for visual evidence.
4. Inspect with bounded nodes/depth.
5. Console/errors state capture.
6. Runtime or explicit forensic command only if ordinary eval/inspect is insufficient.

Examples:

```json
{"name":"browser.see","arguments":{"session":"task","view":"get","kind":"url"}}
{"name":"browser.state","arguments":{"session":"task","op":"network","action":"status"}}
{"name":"browser.state","arguments":{"session":"task","op":"console","action":"status"}}
```

AgentFox uses inherited BiDi pipes and exposes no remote-debugging TCP listener by default. Explicit WebSocket transport is the only exception and must report a loopback endpoint.
