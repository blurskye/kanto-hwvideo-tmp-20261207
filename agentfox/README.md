# AgentFox

AgentFox is Firefox automation built as a small, replayable patch series over a
pinned Mozilla Firefox release plus one native Rust control plane.

- Firefox is patched, not wrapped in Playwright.
- Rust talks to Firefox through inherited WebDriver BiDi file descriptors.
- Firefox opens no automation TCP listener in the default pipe mode.
- CLI, HTTP, and MCP share one typed 61-command contract.
- Runtime dependencies do not include Node.js, Python, Playwright, Juggler,
  geckodriver, or Marionette.

Linux `x86_64` is the currently validated platform. On Windows and macOS the
crate builds an `agentfox` that only reports that it runs on Linux.

## Architecture

```text
engine/
  source.mk                 pinned official Firefox source + SHA-512
  patches/0001..0025.patch  ordered AgentFox changes
  scripts/apply-patches.sh  transactional replay and tree verification

src/
  bidi.rs + bidi/           bounded pipe transport, launch, and raw operations
  capabilities.rs + capabilities/
                            canonical contracts, registry, schemas, and help
  cli.rs + cli/             global parsing and domain command adapters
  browser.rs + browser/      sessions, pages, input, state, and observability
  server.rs                 daemon and authenticated Streamable HTTP
  mcp.rs                    stdio MCP protocol adapter
skills/agentfox/SKILL.md    paginated CLI workflow source
skills/agentfox/MCP.md      paginated MCP workflow source
```

The engine starts from the pinned official Mozilla source archive and applies
only the ordered patches in this repository. The separate Rust binary provides
the agent-facing CLI/MCP API while the Firefox patches provide capabilities
that standard upstream BiDi does not expose.

## Build from source

Prepare and verify the patched Firefox tree:

```bash
make -C engine prepare
make -C engine check-patches
engine/scripts/build.sh bootstrap
make -C engine build
```

`make prepare` downloads Firefox 152.0.4 from Mozilla, verifies its SHA-512,
and applies twenty-three patches. `make check-patches` replays every patch against the
baseline in a temporary Git index and requires the exact recorded tree hash.
It does not modify the working tree.

Build AgentFox:

```bash
cargo build --release
export AGENTFOX_ENGINE_BROWSER="$PWD/engine/source/objdir/dist/bin/agentfox"
```

The engine executable is `agentfox`, with product name **AgentFox**. It lives
in its own runtime directory, separate from the Rust `agentfox` CLI; point
`AGENTFOX_ENGINE_BROWSER` at the engine, not the CLI. Firefox remains the
upstream source and web user-agent compatibility token.

A packaged build may set `AGENTFOX_ENGINE_BROWSER`, Weston, and graphics library
paths in its wrapper. AgentFox otherwise uses no dynamic Nix lookup at runtime.

## CLI quickstart

The default browser needs no identity flags:

```bash
agentfox skill get core
agentfox open https://example.com
agentfox snapshot -i --all-frames --deep
agentfox click @e1
agentfox fill '#email' fox@example.com
agentfox get title
agentfox screenshot /tmp/page.png
agentfox close
```

Use `--session NAME` only to run multiple live browsers in parallel.

The CLI starts the local daemon when the configured Firefox engine is available.
Use `agentfox version` to identify the exact packaged build without starting it.
Use `agentfox help`, `agentfox help COMMAND`, or `agentfox help FAMILY ACTION`
for generated contract help. Bash users can run `source <(agentfox completion bash)`.
`agentfox --json completion bash` returns the script in a `script` field.
For ordinary command errors, JSON mode includes `error.status`, `error.code`,
`error.message`, and (when available) `error.details`. Unknown and trailing arguments fail instead of
being silently ignored. `--json` emits structured success and error objects.

Use an account name to keep cookies, logins, and browser state across runs:

```bash
agentfox --account work open https://example.com
# Later commands use the already-running default browser.
agentfox snapshot -i
agentfox close
# Reopening the same account restores its browser state.
agentfox --account work open https://example.com
```

For parallel accounts, give each live browser a session name:

```bash
agentfox --session work --account work open https://example.com
agentfox --session personal --account personal open https://example.com
```

List both running and retained browser identities directly:

```bash
agentfox identity list --all
agentfox identity list --active
agentfox identity list --inactive
```

The identity list is served by the daemon and shared by CLI and MCP. It combines
active sessions, inactive session profiles, managed accounts, and explicit
profiles opened through either interface. Listings are bounded and report
`truncated` when an inventory source exceeds 1,024 entries.

An **account** is named persistent login state; its **profile** is the storage
directory; a **session** is a running browser using that profile. Tabs share the
session's login state. The `default` session is deliberately shared between
clients of the same tenant and its profile is retained, not ephemeral. Use
explicit session names for parallel tasks.

```bash
agentfox --session task --account work session open
agentfox --session task session info
agentfox --session task session close
```

Closing retains the profile. Reopening a live session with a different account,
profile, or explicit launch setting returns a conflict before navigation. Open
results identify the effective `account`, `profile`, and `session` under
`identity`. One profile cannot back two live sessions.

`--profile DIR` is the advanced explicit-path form. Persistent profiles are
private, symlink-safe, and exclusively locked. `--restore` remains a legacy
alias for `--account`; these three selectors are mutually exclusive and only
valid when opening. Later commands select the running browser with `--session`.

## Per-session network identity

```bash
agentfox --session work --account work --proxy socks5h://127.0.0.1:1080 --persist-network session open
agentfox --session tunnel --vpn wireguard:/absolute/client.conf session open
agentfox --session work net check
```

Use one of `--proxy` (HTTP, HTTPS, SOCKS5 or SOCKS5H, optional `user:pass@`)
or `--vpn` (`wireguard:/path.conf` or `openvpn:/path.ovpn`, trusted local
only). Both require Linux unprivileged user namespaces and inherited BiDi
pipes. Protected sessions disable WebRTC, speculative DNS and DoH. Proxy
targets resolve upstream; VPN DNS comes from the profile. A broken upstream
does not fall back to the host connection. Use `--virtual` for a private
display instead of handing a protected session your host desktop.

`--persist-network` saves the effective settings to the named account's
mode-`0600` `network.json`. Omit it for session-only overrides. Persist
`--proxy direct` to forget a saved transport. To require reuse of a saved
transport, open with `--account NAME --use-account-network`.
For new proxy credentials, prefer `AGENTFOX_PROXY_PASSWORD` or
`--proxy-password-stdin` with a piped secret. Supply the username in the URL or
via `AGENTFOX_PROXY_USERNAME`. `user:pass@` in argv still works but may be visible
in process listings or shell history; avoid it. Launch replies redact credentials.
Opt in to `--timezone Europe/Paris`, `--locale en-GB`, and
`--accept-languages en-GB,en` independently; `--geo-consistency auto` currently
reports a skip because no trusted in-browser geolocation service is configured.

`session info` reports the mode and last result; `net check` opens a temporary
tab and visits an exit-IP endpoint. It checks HTTP reachability by hostname
and WebRTC ICE locally; it cannot identify the resolver or audit every leak
path. The VPN requires `slirp4netns`, `ip`, `sysctl`, and either kernel WireGuard
+ `wg` or `/dev/net/tun` + `openvpn`. Both modes use util-linux `unshare`;
VPN also uses `nsenter`. See [Security](SECURITY.md#protected-browser-networking).

## Engine transport

AgentFox uses inherited BiDi pipes by default, so Firefox has no automation
listener. Explicit WebSocket mode uses Firefox's standard loopback WebDriver
BiDi server:

```bash
agentfox --engine-transport websocket --bidi-port 0 open https://example.com
agentfox --json session info   # diagnostics.bidiEndpoint contains the URL
```

Port `0` selects an ephemeral port; a fixed `0..65535` port is also accepted.
The listener is always validated as `127.0.0.1`. Pipe and WebSocket modes are
mutually exclusive. A WebDriver BiDi session has one controlling client: tools
such as Puppeteer should launch the packaged engine in WebSocket mode as their
own process rather than attach to an AgentFox-owned active session.

Environment equivalents are `AGENTFOX_ENGINE_TRANSPORT=pipe|websocket` and
`AGENTFOX_BIDI_PORT=PORT`.

## AgentFox Shields

Shields is off by default. Use the shield in the browser toolbar (headed or
`--virtual`) or control it from CLI/MCP. Page screenshots omit browser chrome.

```bash
agentfox --account everyday --adblock standard open https://example.com
agentfox adblock status
agentfox adblock set off --scope site
agentfox adblock set aggressive --scope context
agentfox adblock rules add 'example.com##.sponsored'
agentfox adblock blocked --limit 20
agentfox adblock update
```

Tab policy overrides site policy, then session policy, then the account default.
Use `inherit` to clear a tab, site, or session override. Standard uses EasyList
and EasyPrivacy; aggressive adds uBlock, annoyances, and cookie-notice rules.
Only the daemon downloads lists (on first enable or explicit `update`). These
fixed HTTPS requests go directly from the daemon, not through a browser proxy;
a host-level VPN may still route them. Nothing is downloaded for fresh off
profiles. Scriptlets are separate and off by default. See [stealth trade-offs](docs/stealth.md#agentfox-shields).

## MCP

Configure a local stdio server with the engine path in its environment:

```json
{
  "mcpServers": {
    "agentfox": {
      "command": "/absolute/path/to/agentfox",
      "args": ["mcp"],
      "env": {
        "AGENTFOX_ENGINE_BROWSER": "/absolute/path/to/agentfox-engine/agentfox"
      }
    }
  }
}
```

AgentFox exposes six tools:

- `browser.act` — trusted navigation and interaction.
- `browser.see` — snapshot, inspection, reading, and lookup.
- `browser.state` — live capability discovery and paginated skill pages plus tabs, dialogs, storage, network, console, and runtime state.
- `browser.run` — 1–64 serial act, see, or state steps with direct structured results.
- `browser.vision` — bounded native MCP image content.
- `browser.command` — invoke any of the 61 typed commands, subject to transport admission.

MCP uses the same account and lifecycle contract:

```json
{"name":"browser.state","arguments":{"op":"identity","filter":"all"}}
{"name":"browser.state","arguments":{"session":"task","op":"session","action":"open","launch_options":{"account":"work"}}}
{"name":"browser.state","arguments":{"session":"task","op":"session","action":"info"}}
{"name":"browser.state","arguments":{"session":"task","op":"session","action":"close"}}
```

`browser.act action=open` also accepts `launch_options.account`. OAuth accounts
are scoped to the authenticated owner; explicit `user_data_dir` paths remain
trusted-local only. `op=session` without an action still lists sessions.
`op=tab-close` (legacy `op=close`) closes a tab, not its session.

CLI and MCP receive different, syntax-specific workflow pages. Use
`agentfox skill list` / `agentfox skill get SECTION` in the CLI, or use
`agentfox skill full` for the complete CLI guide. Call
`browser.state` with `{"op":"skill","action":"get","section":"core"}` in MCP.
The compatibility resource `agentfox://skill/agentfox` returns the MCP page
index. `browser.state {"op":"capabilities","topic":"open"}` returns targeted
live contract help; omit `topic` for the full canonical manifest. Successful tool calls include `structuredContent`; payloads larger than
4 KiB use a short compatibility text summary instead of duplicating the full
result. Stdio validates JSON-RPC 2.0 request shapes and
never responds to valid notifications.

`browser.act` accepts direct semantic targets (`ref`, CSS selector, role/name,
text, label, or test ID), reports ambiguous matches instead of guessing, and
searches frames automatically. Open can atomically arm network/console/error
observers before navigation and return an interactive or full first snapshot.
`get content` returns parsed JSON for JSON documents, markup for HTML, or text
with content-type mismatch warnings; compatibility `get html` uses the same
normalization on non-HTML pages.

Authenticated, POST-only Streamable HTTP is available at `/mcp`. The current
surface implements MCP `2026-07-28` request metadata, strict header/body
matching, Host/Origin defense, bounded OAuth introspection, audience binding,
and `agentfox:control` scope checks. OAuth deployments must return a stable
`sub` claim. AgentFox derives a SHA-256 opaque internal owner from that claim and
namespaces sessions, profiles, close/list operations, and relative artifact
paths by owner. Active MCP request IDs are further scoped by credential and
client connection. Explicit profile paths, file-URL navigation,
absolute/parent file paths, and raw BiDi are denied to remote OAuth users.
Static-token HTTP and
stdio remain one trusted local tenant.

Stdio processes browser requests in order within each session, with independent
sessions running concurrently. Event waits do not block session work. Replies can arrive out of order; await results
that later calls depend on. Stdin EOF drains outstanding work for up to 30
seconds. Use `notifications/cancelled` with `requestId` to cancel a stdio call.
Over HTTP, close the POST response to cancel. To explicitly cancel across HTTP
connections, send the same `AgentFox-MCP-Client` value (a random, 1–128 byte
ASCII identifier using letters, digits, `-` or `_`) and bearer credential on
both POSTs. The notification gets 202; the original request gets JSON-RPC
error `-32800`. Cancellation does not roll back actions. `browser.run` reports completed steps when the caller supplies
`params._meta.progressToken` (over request-local SSE on HTTP). Other HTTP
responses use JSON. MCP requests and responses are capped at 1 MB and 32 MiB.
JSON-RPC IDs must be integers or strings of at most 256 bytes; floats and null
are rejected. Omit `id` on notifications. Reusing an active ID in the same
scope returns `-32600` with a null response ID, leaving the first request intact.
`server/discover` reports a compact surface summary, with `ttlMs` and
`cacheScope` hints; request the full manifest
through `browser.state op=capabilities` or the authenticated `GET /capabilities` route.

## Browser events and notifications

Use a bounded MCP read/wait instead of polling page state:

```json
{"name":"browser.state","arguments":{"session":"task","op":"events","action":"wait","kinds":["browser.notification"],"wait_ms":10000}}
```

Or use `agentfox --session task --json events wait --kind browser.notification`.
Without `after`, each call starts at the live tail. Use `after:"0"` to replay,
then pass `nextCursor` as `after` and `streamId` as `stream_id` with the same
filters. A nonzero `after` requires `stream_id`. `hasMore` means drain another page; `timedOut` is not an error.
`replayGap` describes evicted history, and `event_stream_reset` means the
session ledger was replaced. Read/wait does not lock the browser. Waits share
admission limits with SSE followers. Continuous collectors can use SSE as below.

For resource control, use `agentfox tab-resource status` or
`browser.state op=tab-resource`. You can freeze/thaw a top-level tab or set/clear
its policy. Select another tab before discarding. Save the returned `resource`
handle, or recover it with `list-discarded` if the reply was lost. Restore
selects the tab and preserves its label. The tested engine keeps the BiDi ID but
replaces the document: use the returned context and take a fresh snapshot.
Discard stops and clears that tab's network, console, and download captures;
restart any you need after restore. Handles are session-scoped and single-use.

Start sessions that need Web Push with the explicit launch opt-in, then follow
one as newline-delimited JSON:

```bash
agentfox --web-push --account trader-x --session trader-x open https://x.com
agentfox events follow --session trader-x --format ndjson \
  --kind browser.notification --origin https://x.com --after 12345
```

The same owner-scoped feed is available as SSE at
`GET /v1/events?session=trader-x&kind=browser.notification&origin=https%3A%2F%2Fx.com`.
Repeated `kind` and `origin` values filter at the source. Notification-only
followers use a separate bounded priority lane, so network and DOM telemetry
cannot evict their notification replay history. Followers without `--after` or SSE `Last-Event-ID` receive only new events. `--after 0` explicitly replays all retained history; any other cursor replays retained later events with `redelivered: true`.
Subscriber-specific `stream.replay-gap` control records report unavailable
history without entering the shared ledger; disconnect control records are
always delivered. Event bodies never contain network headers or response bodies.

Granting permission is supported directly:

```bash
agentfox --session trader-x permissions set notifications granted https://x.com
```

Pipe sessions preserve the profile's stock Push connection default.
`--web-push` explicitly enables the connection even if the profile turned it
off; it must be present when a new live session starts. WebSocket sessions still
disable the connection by default. Permission alone does
not create a push subscription. X must still register the profile with
`PushManager`, normally through its notification settings, and
per-account post bells control which posts X chooses to send. X to Firefox uses
Web Push and a service worker, not page SSE. The SSE/NDJSON connection is the
separate AgentFox-to-collector hop. Push can be delayed, aggregated, disabled,
or dropped, so consumers should still reconcile curated timelines at low
frequency.

## Network bodies

Start capture before triggering traffic:

```bash
agentfox --session task network start
# trigger requests
agentfox --session task network list --include-bodies --include-sensitive
agentfox --session task network get REQUEST_ID --include-sensitive
agentfox --session task network stop
```

Body capture is on by default after `network start`. `network list` requires
`--include-bodies`; values remain redacted unless `--include-sensitive` is
explicit. Values are direct strings at `records[].bodies.request` and
`records[].bodies.response`. Binary data is base64. Encoding, hashes, byte
counts, truncation, and errors are reported separately under `bodyMetadata`.
Unavailable bodies are `null`. A `network.getData` timeout retires only that body lookup and leaves the BiDi connection usable.

Sensitive request headers are available without eval:

```bash
agentfox --json network list --filter-url api.example.com --include-sensitive
agentfox --json network get REQUEST_ID --no-bodies --include-sensitive
```

Cookie state can be filtered across a domain and its subdomains or exported directly for curl:

```bash
agentfox cookies list --domain example.com --include-sensitive
agentfox cookies export /tmp/cookies.txt --domain example.com --format netscape --include-sensitive
curl -b /tmp/cookies.txt https://example.com/
```

## Firefox patch stack

The twenty-three patches are intentionally concern-sized and ordered:

1. inherited-FD WebDriver BiDi transport;
2. native no-debugger window realms;
3. tab freeze/discard resources;
4. dedicated, nested, shared, and service-worker realms;
5. trusted standard-BiDi HTML5 drop completion;
6. opt-in UA-widget shadow serialization;
7. bounded browser access primitives;
8. deep worker, accessibility, and stream metadata;
9. existing WebSocket/EventSource controls;
10. explicit, environment-gated forensic debugging;
11. browser-process page/service-worker notification lifecycle events;
12. explicit Web Push connection opt-in for automated sessions;
13. AgentFox executable, application identity, and unofficial UI branding;
14. AgentFox desktop artwork, vendor metadata, and remaining product labels;
15. opt-in AgentFox Shields: native request filtering, cosmetic rules, and browser chrome;
16. an unattended-chrome and control preference allowlist for inherited-pipe sessions;
17. separate public Remote Agent listener status from the private pipe lifecycle;
18. native zero click count for WebDriver pointer movement;
19. native content focus on explicit pipe tab activation;
20. parent input dispatch with native mouse wheel and touchpad pan;
21. an answered `browser.close` before any window closes over the pipe;
22. tab state, a change event, tab mute, and single native wheel samples for an
    embedding host that shows a person a live picture of the window;
23. that live picture itself: render-thread capture after WebRender composites,
    low-delay H.264 from Firefox's FFmpeg encoder, written to the host's socket.

Standard BiDi remains the default path wherever Firefox already has the needed
operation. Vendor methods are bounded and limited to missing browser-level
capabilities. See [`engine/patches/README.md`](engine/patches/README.md) and
[`docs/architecture.md`](docs/architecture.md).

## Security and bounds

- The daemon binds to loopback by default; non-loopback binding requires a
  bearer token unless an explicitly unsafe isolated-network override is used.
- Profiles/state are mode `0700`; locks and generated sensitive artifacts are
  mode `0600`; symlink profile paths are rejected. OAuth MCP users cannot see,
  control, close, or reuse another subject's session/profile namespace.
- BiDi admits at most 64 pending commands, 1,024 packets, and 64 MiB per frame.
  The daemon admits at most 32 browser sessions globally, 8 per owner, 64
  concurrent MCP authorizations, 256 active MCP requests globally, and 32 per
  owner. Event feeds admit 64 followers globally, 16 per owner, and 8 per
  session. Each session retains at most 2,048 general events or 16 MiB plus
  2,048 priority notification/control events or 16 MiB (4,096 entries/32 MiB total).
- WebSocket transport is explicit, loopback-only, and exposes full browser
  control for that browser lifetime; pipe mode remains the default.
- Network, body, stream, DOM, capture, PDF, heap, and export paths have visible
  count/byte bounds and truncation metadata.
- Normal operation creates no SpiderMonkey `Debugger`. Forensic operations
  require `AGENTFOX_DEBUG_ACCESS=1` before Firefox starts.
- Synthetic inbound WebSocket/EventSource data is labeled synthetic and is not
  presented as server-authentic traffic.

AgentFox does not claim CAPTCHA bypass, anonymity, universal bot-detection
avoidance, arbitrary lexical-closure recovery, packet-level shaping without
privileges, worker forensic debugging, or WebGPU availability.

## Development checks

```bash
cargo fmt --check
cargo test
cargo clippy --all-targets --all-features -- -D warnings
package_target=$(mktemp -d); trap 'rm -rf "$package_target"' EXIT
CARGO_TARGET_DIR="$package_target" cargo package --allow-dirty

make -C engine check-patches
engine/scripts/build.sh check
engine/scripts/build.sh smoke
node tests/websocket-transport-smoke.mjs /path/to/agentfox-engine/agentfox
node tests/event-stream-smoke.mjs /path/to/agentfox-engine/agentfox
node tests/web-push-smoke.mjs /path/to/agentfox-engine/agentfox
```

The live browser smoke suites under `tests/` cover interaction, capture,
profiles, total access, network bodies, rendering, lifecycle cancellation,
notification/SSE events, and MCP HTTP behavior.

Runtime cleanup is deliberately limited to AgentFox-owned state and secure
implicit outputs. Build trees such as `target/`, `target/package/`,
`engine/.build/`, and `/tmp/nix-build-*` belong to Cargo, the engine builder, or
Nix; clean them with the producing tool (`cargo clean`, the engine build
script, or Nix garbage collection) and the account that owns them. AgentFox
will not recursively delete foreign-owned build workspaces. Keeping package
verification in a temporary `CARGO_TARGET_DIR`, as above, also prevents its
extracted source tree from replacing the checkout's normal debug artifact.

## License

The Rust control plane is Apache-2.0. The embedded 5×7 bitmap font data is
public domain. AgentFox Engine patches are MPL-2.0; files patched from Firefox
retain their upstream licensing and Mozilla trademarks are not granted.
