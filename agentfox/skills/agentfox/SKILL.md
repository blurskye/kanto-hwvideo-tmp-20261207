---
name: agentfox
description: Paginated AgentFox CLI workflow guide. Retrieve one page with `agentfox skill get core|observation|interaction|state|advanced|debugging` instead of guessing commands or walking help pages.
---

# AgentFox CLI skill

This guide targets the `native-contract-v3` CLI surface.

Retrieve one page at a time with `agentfox skill get SECTION`. Start with `core`. To print the complete CLI guide in one command, run:

```bash
agentfox skill full
```

## core

Use the CLI directly; global options go before the command.

```bash
agentfox --session task open https://example.com \
  --observe network,console,errors \
  --return-snapshot interactive
agentfox --session task snapshot -i
agentfox --session task click @e1
agentfox --session task close
```

Browser identity:

- No identity flag: shared `default` session with a retained session profile; not an incognito or ephemeral browser.
- `--session NAME`: live browser identity for parallel tasks.
- `--account NAME`: persistent cookies, logins, and storage.
- `--profile DIR`: advanced explicit profile path.
- `--headed`, `--virtual`, or `--headless`: render mode selected when opening.
- `--web-push`: enable AgentFox Web Push connections when starting this live session.
- `--engine-transport pipe|websocket`: pipe is the zero-listener default.
- `--bidi-port PORT`: loopback WebSocket port; `0` selects an ephemeral port.

Account = named persistent login state; profile = its storage directory; session = running browser; tabs share that browser's login state. CLI and local MCP share these identities, including `default`.

```bash
agentfox identity list --all
agentfox --session task --account work session open
agentfox --session task open https://example.com
agentfox --session task session info
agentfox --session task session close
```

Closing retains the profile. Reopen `work` later with the same or another session name. One profile can only be used by one live session. `--account`, `--profile`, and legacy `--restore` are mutually exclusive; account/profile flags only belong on `open` or `session open`. A live session cannot silently switch accounts or launch settings: close it first or select a different session. Open results include the effective `identity`; check it before acting. Later commands use only `--session`.

Prefer refs returned by snapshots over guessed selectors. Refs survive ordinary re-renders and read-only inspection, but navigation or context destruction invalidates them.

Use `--json` for machine-readable output:

```bash
agentfox --session task --json click @e1
```

Action results already carry postconditions when available: form value/checked state, DOM changes, final navigation URL/title, dialogs, popups, and downloads. Do not add a verification call unless the needed postcondition is absent.

Next pages:

```bash
agentfox skill get observation
agentfox skill get interaction
agentfox skill get state
agentfox skill get advanced
agentfox skill get debugging
```

## observation

Choose the smallest observation that exposes the target:

```bash
agentfox read
agentfox get title
agentfox get url
agentfox get text @e1
agentfox snapshot -i
agentfox snapshot -i --all-frames
agentfox snapshot -i --deep
agentfox snapshot -i --all-frames --deep
```

Snapshot shape:

- `elements[]`: current document controls.
- Normal snapshots always include `frames[]` summaries with title, URL, context, and actionable count.
- `--all-frames` adds `frames[].elements[]`, `framePath`, and switch instructions.
- `--deep` adds actionable open/closed-shadow refs in `shadowElements[]`.
- Frame and shadow nodes are context-aware; they are not flattened into top-document `elements[]`.

Frame refs are local to their document. Follow `framePath` before acting. Manual frame selection stays active until `frame parent` or `frame top`.

Use semantic find when possible; it can search contexts and restores the previous selected frame:

```bash
agentfox --json find button Submit click --all-frames
agentfox --json find button "Save settings" click --deep
agentfox --json find checkbox "Accept" check --all-frames --deep
```

Use `inspect --max-nodes 200 --depth 8` only for a forensic DOM/accessibility graph. Existing snapshot refs remain valid after inspection.

Use `screenshot` when pixels are needed rather than trying to infer visual state from DOM text.

Network identity is chosen on open: use `--proxy URL` or trusted-local
`--vpn wireguard:/absolute/client.conf` / `--vpn openvpn:/absolute/client.ovpn`,
not both. Add `--account NAME --persist-network` only when the user wants
to keep settings. Reuse the saved transport with `--use-account-network`.
For new proxy passwords, pipe the secret to `--proxy-password-stdin`; do not
paste credentials into command arguments. An open session never switches upstream. Use
`session info` for redacted status and `net check` only when a browser-side
exit-IP and ICE probe is wanted. A reachable hostname does not identify its resolver.

## interaction

Trusted element actions:

```bash
agentfox click @e1
agentfox fill @e2 fox@example.com
agentfox type @e2 " more"
agentfox select @e3 VALUE
agentfox check @e4
agentfox uncheck @e4
agentfox hover @e5
agentfox focus @e2
agentfox press Enter
agentfox scroll down 600
agentfox scroll down --notches 2
agentfox scroll down 80 --device touchpad
```

Verified results:

- `fill` / `type`: resulting `value`.
- `select`: selected `value` and `label`.
- `check` / `uncheck`: resulting `checked`.
- `click`: `changes`, navigation URL/title, `dialog`, `popup`, or `download` when observed.
- Invalid action/target combinations fail; filling a heading is not success.

Frames:

```bash
agentfox --json snapshot -i --all-frames
agentfox frame FRAME_CONTEXT
agentfox click FRAME_REF
agentfox frame top
```

Nested frames must be selected in `framePath` order. `find --all-frames` avoids manual switching.

Shadow DOM:

```bash
agentfox --json snapshot -i --deep
agentfox click SHADOW_REF
```

Top-document shadow refs can be used directly. For a child-frame shadow ref, select its frame path first. Deep refs use trusted AgentFox input for open and closed roots.

Dialogs:

```bash
agentfox dialog status
agentfox dialog accept
agentfox dialog dismiss
agentfox dialog accept VALUE
```

The opening click already returns dialog type/message. Popups are returned without silently switching; `click --new-tab` activates the new tab and returns its ID, URL, and title.

Links and delayed JavaScript navigation settle automatically. `get attr REF href` or `src` returns an absolute `value` plus original `rawValue`.

Anti-bot frames may be inspected and the initial checkbox tested, but do not automate solving image/audio challenges.

## state

Browser identities and status:

```bash
agentfox identity list --all
agentfox identity list --active
agentfox identity list --inactive
```

This combines live sessions, retained session profiles, named `--account` profiles, and explicit `--profile` paths previously opened through the CLI. Inactive entries are retained profiles, not running browser processes.

Tabs and sessions:

```bash
agentfox session list
agentfox tab list
agentfox tab switch TAB_ID
agentfox tab close TAB_ID
agentfox --session task close
agentfox close --all
```

Do not close unrelated sessions or visible tabs without user approval.

Network bodies: start before triggering traffic.

```bash
agentfox network start
agentfox network list --include-bodies --include-sensitive
agentfox network get REQUEST_ID --include-sensitive
agentfox network stop
```

- `network get` includes bodies by default.
- `network list` needs `--include-bodies`.
- Body values require `--include-sensitive`.
- Values are at `records[].bodies.request` and `.response`.
- Request headers are at `records[].requestData.headers`; use `--include-sensitive` to reveal Authorization values without eval.
- A body lookup timeout marks that body unavailable and retires only that command; it does not disable eval or the browser connection.
- Binary bodies are base64; metadata contains encoding, bytes, hashes, truncation, and errors.

To inspect or replay a request carrying page-managed authentication:

```bash
agentfox --json network list --filter-url api.example.com --include-sensitive
agentfox --json network get REQUEST_ID --no-bodies --include-sensitive
agentfox network http-replay '{"request":"REQUEST_ID","replay_headers":true,"allow_sensitive_headers":true,"include_sensitive":true}'
```

Browser event feed for long-running collectors:

```bash
agentfox --web-push --account trader-x --session trader-x open https://x.com
agentfox --session trader-x permissions set notifications granted https://x.com
agentfox events follow --session trader-x --format ndjson \
  --kind browser.notification --origin https://x.com
```

For one bounded page, use `agentfox --session task --json events read --after 0`.
Use `events wait --wait-ms 10000 --kind browser.notification` instead of polling.
Pass `nextCursor` to `--after` and `streamId` to `--stream-id` with the same
filters; nonzero cursors require `--stream-id`. Inspect `replayGap`, `hasMore`
and `timedOut`.

Use `agentfox tab-resource status` to inspect the active tab's policy. Freeze
or thaw a tab with `tab-resource freeze|thaw --target TAB`. Select another tab
before discard. Keep the returned handle or recover it with
`tab-resource list-discarded`. Run `tab-resource restore --resource HANDLE`;
take a fresh snapshot even if the context ID is unchanged, and restart captures
if needed.

Follow starts at the live tail. Resume strictly after a saved ID with `--after`, or replay with `--after 0`. Repeat `--kind` and `--origin` to filter at the source. Notification-only followers have separate retention; `stream.replay-gap` means older events were evicted. Disconnect controls are always delivered. Persist accepted events and cursors yourself: the ledger is in-memory.

Enable `--web-push` on every new session; it cannot reconfigure a running session. Reuse the same persistent account or profile to retain X's PushManager subscription. X delivers notifications through Web Push, not page SSE; permissions alone do not register a subscription. AgentFox cannot receive Push while stopped, and later delivery is not guaranteed. Use X's “All posts” bell for priority accounts and reconcile timelines periodically.

Managed downloads:

```bash
agentfox download start /private/output
agentfox --json click @e5
agentfox download list --include-sensitive
agentfox download wait
agentfox download get NAVIGATION_ID --include-sensitive
agentfox download stop
```

Cookies, storage, clipboard, and permissions redact values by default:

```bash
agentfox cookies list --domain example.com --include-sensitive
agentfox cookies export /tmp/cookies.txt --domain example.com \
  --format netscape --include-sensitive  # curl -b /tmp/cookies.txt URL
agentfox storage local list --include-sensitive
agentfox storage local get KEY --include-sensitive
agentfox storage cache list --include-bodies --include-sensitive
agentfox clipboard read --include-sensitive
agentfox permissions list
```

Cookie domain filters include the domain and its subdomains. Use context IDs or `--all-frames` for frame-origin storage.

Console/errors must be captured before the event:

```bash
agentfox console start
agentfox console list --include-sensitive
agentfox errors list --include-sensitive
agentfox console stop
```

## advanced

Batch known steps only; batch cannot branch on a snapshot returned earlier in the same call.

```bash
agentfox --json batch \
  "fill #email fox@example.com" \
  "check #terms" \
  "click #submit"
```

Batch `output` values are structured, not nested JSON strings. Eval expressions preserve internal quotes.

Capture:

```bash
agentfox screenshot /tmp/page.png
agentfox screenshot /tmp/page.png --full
agentfox pdf /tmp/page.pdf
agentfox scroll-packed-snapshot /tmp/page.png --url https://example.com
```

Use `eval` for ordinary page-realm JavaScript:

```bash
agentfox eval "document.title"
agentfox eval --stdin < script.js
```

All `get` kinds return their result in `.value` under `--json`. `get content` is content-type aware: it returns parsed JSON when possible, HTML markup for HTML documents, or normalized text otherwise, together with `format`, `contentType`, and mismatch warnings. `get html` keeps compatibility but normalizes a non-HTML document instead of returning AgentFox viewer chrome. For dynamic pages, wait for a stable selector or load state before reading:

```bash
agentfox wait '#app[data-ready="true"]'
agentfox --json get html '#app'
agentfox --json get content
```

Use `agentfox command NAME 'JSON_OBJECT'` only when the direct CLI command does not cover the operation. Exact command families, defaults, and bounds are in this skill's workflow pages; use generated help only for an unfamiliar low-level flag.

Account profiles are private and locked. `--restore` is a compatibility alias; new workflows should use `--account`.

### AgentFox Shields

`agentfox adblock status` checks the selected tab. Use `agentfox adblock set standard`
to enable for the session, `agentfox adblock set off --scope site` for a broken
site, and `--scope context` for a tab override. `agentfox adblock blocked --cursor N`
returns a bounded journal; `agentfox adblock rules add RULE` adds a filter.
`agentfox --account NAME --adblock standard session open` sets a retained account
default. `agentfox adblock lists` reports sources; `update` downloads them via
the daemon. Only opt into scriptlets explicitly (`set --scriptlets on`).

## debugging

Failure handling:

- CLI failures use nonzero exit status; add `--json` for structured errors.
- Unknown and trailing arguments fail instead of being ignored.
- If a ref is stale after navigation, snapshot again.
- If a selected frame disappears, run `frame top` and observe again.
- Results expose truncation, continuation, dropped counts, and bounds.
- Do not treat `null`, redacted, or truncated data as successful retrieval.

Debugging order:

1. `get url` and `get title` to confirm context.
2. `snapshot -i --all-frames --deep` for semantic controls.
3. `screenshot` for visual evidence.
4. `inspect --max-nodes 200 --depth 8` for composed DOM/accessibility details.
5. `console` / `errors` capture for runtime failures.
6. `runtime` or explicit forensic `debug` only when ordinary eval/inspect cannot answer.

Useful diagnostics:

```bash
agentfox doctor
agentfox session info
agentfox tab list
agentfox inspect --all-frames --max-nodes 200 --depth 8
agentfox console status
agentfox network status
```

AgentFox uses inherited BiDi pipes and exposes no remote-debugging TCP listener by default. Explicit `--engine-transport websocket` is the only exception; verify its loopback endpoint with `agentfox --json session info`.
