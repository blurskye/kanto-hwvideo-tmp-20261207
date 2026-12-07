# Native Firefox control architecture

AgentFox controls a patched Firefox directly through WebDriver BiDi. Native
Firefox is the only supported backend.

## Rust module map

The control plane is split by responsibility rather than protocol call site:

- `bidi.rs` and `bidi/` own the bounded pipe actor, Firefox launch lifecycle,
  profiles, rendering, and low-level inspection operations;
- `capabilities.rs` and `capabilities/` own the canonical command types,
  61-command registry, schema generation, validation, MCP normalization, help,
  and manifest;
- `cli.rs` and `cli/` own global parsing plus capture, browser-access, state,
  and session command adapters;
- `browser.rs` and `browser/` own live sessions plus page observation, trusted
  input, context, storage, download, network, console, and runtime behavior;
- `server.rs` owns daemon and Streamable HTTP admission, while `mcp.rs` owns
  the stdio MCP adapter.

Private unit tests remain beside the module whose invariants they exercise.
Cross-surface behavior is covered by the smoke suites under `tests/`.

## Transport

The Rust broker launches Firefox with two inherited Unix streams:

- FD 3 carries NUL-delimited JSON commands to Firefox.
- FD 4 carries NUL-delimited JSON responses and events to Rust.

Firefox opens no automation TCP listener in the default pipe mode. The
loopback HTTP daemon is the agent-facing broker and is not a browser debugging
endpoint.

Explicit WebSocket mode launches Firefox with `--remote-debugging-port`, waits
for the engine-reported endpoint, requires a `ws://127.0.0.1:PORT/session` URL,
and then uses that standard WebDriver BiDi transport internally. Port zero asks
Firefox for an ephemeral port. Pipe and WebSocket flags are never combined.
WebSocket mode is for interoperability and intentionally makes full browser
control reachable on loopback for that browser lifetime. Public Remote Agent
listener state continues to describe that socket server, never the private
pipe. The inherited transport keeps only the startup chrome and control
preferences needed for unattended use, including active-tab focus without a
desktop input seat. Explicit pipe activation focuses the selected browser via
Gecko so content input does not bypass a focused URL bar. See
[the preference audit](stealth.md#pipe-preference-audit).

Frames are capped at 64 MiB. At most 64 command IDs may be pending and at most
1,024 unconsumed packets may be queued. Unknown, future, duplicate, missing, or
non-integer response IDs fail the pipe instead of being treated as events.
Compound operations form FIFO barriers; simple checked calls may multiplex.
Mandatory input and lifecycle cleanup remains actor-owned when callers cancel. A command timeout retires that response ID so a late response cannot be misrouted, but does not poison an otherwise healthy connection; malformed frames, unknown IDs, and I/O closure remain fatal. Body lookups use a shorter timeout and stop probing that collector after its first timeout.

## Browser lifecycle

One named session owns one Firefox process tree and one top-level task context.
An explicit persistent profile is mode `0700`, current-user owned, symlink-free,
and exclusively locked for the process lifetime. Distinct profiles may run in
parallel. Session shutdown waits for lifecycle cleanup and then terminates the
whole browser tree.

Accounts are named profiles, not running sessions. `launch_options.account`
resolves in the daemon to the existing local `state_dir/restore/NAME` layout or
an OAuth owner's `profiles/users/OWNER/accounts/NAME`. Explicit profile paths
remain local-only. `launch_options.account` and `user_data_dir` are mutually
exclusive. A running session rejects any explicitly requested different profile
or launch setting before navigation; an omitted identity reuses its current one.

Canonical `identity` lists bounded retained identities for that owner. Canonical
`session` supports open/list/info/close without conflating tabs with browsers.
Both CLI and MCP use these commands, including `browser.state op=session` and
`op=identity`. The `default` session remains shared between clients of the same
tenant and its profile is retained on close. No implicit cloning or ephemeral
profile semantics are introduced. Open results include effective `identity`.

Render mode is selected when a session opens:

- `--headless` — Firefox native headless mode;
- `--headed` — the current desktop;
- `--virtual` — headed Firefox in the private Weston GPU capsule. Its default
  1200×800 window is separate from the 1920×1080 compositor output. Gecko
  reports the actual compositor work area and scale.

The packaged wrapper supplies the patched engine and capsule paths. Source
builds set `AGENTFOX_ENGINE_BROWSER` explicitly.

### Session network identity

Before Firefox starts, protected launch creates a user-owned network namespace.
Proxy browsers have no IP interfaces up and use a private Unix SOCKS5 relay;
upstream TLS/authentication live in Rust. VPN browsers have a tunnel default
route and a separate fwmark-only IPv4 slirp route. A mount overlay supplies DNS
with common host sockets masked, and a nested user namespace removes authority
over the network namespace. A PID namespace contains each launched process
tree, while the browser pidfd and holder pipe drive cleanup on exit. The
existing cgroup attaches before the namespace exec; the Weston capsule uses
the same network policy. Current launch/network config is never returned with
secrets. VPN paths follow the trusted-local explicit-path rule.

## Contract surfaces

`NATIVE_COMMAND_SPECS` is the canonical 61-command graph. The shared
`prepare_native_invocation()` boundary owns defaults, recursive validation,
conditional requirements, routing, and the effective payload.

The same graph drives:

- `agentfox command NAME JSON_OBJECT`;
- `POST /command` and the session-scoped HTTP route;
- MCP `browser.command` with 61 command names and on-demand exact payload schemas;
- six generated/curated MCP tools;
- help and the capability manifest.

Direct convenience CLI commands parse human-friendly arguments, reject unknown
or trailing options, and then enter the same daemon boundary. HTTP and MCP
reject unknown object fields recursively.

## MCP

Stdio uses one JSON-RPC 2.0 object per line with up to 32 concurrent
requests. Cancellation drops the async daemon exchange; related state changes
already dispatched are not rolled back. EOF cancels outstanding calls. AgentFox validates protocol, method,
id, and parameter shape and emits no response for valid notifications. When an
engine path is configured, stdio attempts to start the local daemon before the
client initializes. CLI and MCP skills are distinct and split into bounded
core, observation, interaction, state, advanced, and debugging pages. CLI uses
`skill get`; MCP uses `browser.state op=skill`. The MCP resource exposes the
same MCP page index and remains readable when browser tools are unavailable.

Streamable HTTP implements the MCP `2026-07-28` POST-only shape: strict request
metadata/header matching, Host and Origin validation, no protocol sessions, no
GET stream, bounded external OAuth introspection, resource/audience binding,
and `agentfox:control` scope checks. OAuth introspection must also return a
stable `sub`; its SHA-256/base64url internal owner key namespaces the registry,
default profiles, list/close operations, active JSON-RPC IDs, and artifact
roots. Remote OAuth requests cannot provide explicit profiles, file URLs,
absolute or parent-relative artifact paths, or raw BiDi. Stdio and static-token HTTP use the
single local owner for backward compatibility. HTTP aborts browser work on
request disconnect. AgentFox also accepts explicit owner-scoped cancellation
POSTs as a compatibility extension. A progress token on a run enables
monotonic step notifications on its originating POST response (SSE) or stdio.

The same principal key gates `GET /v1/events?session=...`. Each browser session
owns a bounded in-memory event ledger; a Firefox browser-process alert observer
captures page and service-worker notification requests/lifecycle without a live
page realm. Standard BiDi response events and a bounded preload-script mutation
channel feed the general ledger. Notifications and disconnects are also copied
to an independently bounded priority lane. Repeated `kind` and `origin` query
values filter before delivery; notification-only followers read the priority
lane. SSE cursors replay only that owner's retained session events. A stale
cursor receives one subscriber-local `stream.replay-gap`; ordinary eviction and
subscriber gaps never add records to the shared ledger. The CLI maps `--after`
to `Last-Event-ID` and emits compact NDJSON; X-to-Firefox Web Push is unrelated to
this AgentFox-to-client SSE hop. The typed `events` command, also
`browser.state op=events`, reads bounded pages or waits without a browser
command lock. It returns an exclusive cursor, generation ID, and replay-gap
metadata; it reuses the same owner isolation and filtering. `--web-push` sets `AGENTFOX_WEB_PUSH=1` only
for the launched Firefox process, overriding a disabled Push connection.
Without the opt-in, pipe sessions leave Push at the profile default; WebSocket
sessions retain WebDriver’s default disabling preference.

Tool results expose native values under `structuredContent`; results up to 4 KiB
also include full JSON text, while larger results use a short compatibility
summary. `browser.run` accepts act, see, and state steps and returns direct
per-step values rather than nesting MCP result envelopes.

## Interaction

Pointer, wheel, keyboard, form, upload, and drag actions use Firefox's standard
trusted WebDriver paths. Rust generates bounded pointer trajectories and key
pauses before submitting actions. Set `AGENTFOX_HUMANIZE=0` for immediate test
input.

Snapshots retain at most 400 elements per context and 2 MiB total. Direct-frame
summaries are always included; `all_frames` adds bounded frame snapshots and
`deep` adds compact actionable open/closed-shadow refs. Re-render-safe `@eN`
refs use structural fingerprints, survive read-only deep inspection, and are
invalidated on navigation or context destruction. Frame selection is frame-local. Each top-level context tracks the last pointer
position, translated to the selected frame when dispatching input. Daemon-owned window scripts target a named Xray sandbox;
explicit page-JavaScript commands target the page realm. See [page observation
boundaries](stealth.md#page-observation-and-input).

## Browser-level access

Standard BiDi handles navigation, contexts, script calls, input, screenshots,
printing, cookies, network collectors, interception, emulation, and
permissions. AgentFox vendor methods cover only missing browser-level gaps:

- bounded UA-widget and platform-accessibility inspection;
- worker realm execution without normal-mode debugger attachment;
- tab freeze/discard controls;
- clipboard, download, and browsing-data operations;
- existing WebSocket/EventSource observation and explicit controls;
- opt-in forensic window debugging and detached heap analysis.

Every retained journal has count and byte limits, visible drops, and explicit
redaction. Mutations report that they are mutations; synthetic stream injection
is never labeled trusted or server-authentic.

## AgentFox Shields

Firefox's parent-process `http-on-modify-request` observer classifies Gecko
channel types, with one synchronous call into pinned adblock-rust through
js-ctypes. It sees HTTP redirect hops and WebSocket handshake channels. The
state key is the top browser's `permanentKey`, which survives navigation; BiDi
resolves its stable navigable IDs to that same browser. Worker channels without
an associated browsing context use the partition key or initiator site and
session/account policy; they cannot be assigned to a tab or its counters.
Service-worker responses synthesized without a network channel are not HTTP
requests and never reach the observer. DNS prefetch and bare preconnect can warm
DNS/TLS before an HTTP channel exists; Shields does not suppress those hints.
HTTP early-hint preloads use the initiating document's principal. A child
window actor applies bounded selector batches as document user sheets; no
WebExtension or page interception is involved. Counts reset on top-level
document commits (not same-document navigation). The bounded request journal
retains its monotonic cursor across navigations. Advanced procedural actions,
the full surrogate library, and uBO preprocessor parity are not implemented.

The daemon fetches only the sources required by the effective tier and stores
a matcher/attribution pair in an integrity-checked, private, versioned cache.
Partial list failures preserve working sources and never prevent opening a
session. The browser requests missing or stale tiers from the daemon; it never
fetches lists itself. File reads are asynchronous, verification yields between
chunks, and each tier is installed on the native handle's owning thread. Per-account
settings and rules use a private JSON file; site overrides stay in the Firefox
profile (private windows keep their overrides in memory). Tab and session
changes do not write account defaults. The engine package must carry the
adblock library beside the `agentfox` program (the engine's `GreBinD`):
`libagentfox_adblock.so` on Linux, `agentfox_adblock.dll` on Windows and
`libagentfox_adblock.dylib` in the macOS bundle's `Contents/MacOS`.
`engine/scripts/install-adblock.sh` builds it with the engine's own cargo and
Rust target, and `engine/scripts/build.sh` stages it after every build and
package, before the runtime is archived.

## Network bodies

`network start` enables bounded request and response body collection by default.
`network list` attaches values only with `include_bodies`; all body values stay
redacted unless `include_sensitive` is explicit. `network get` includes bodies
by default but follows the same sensitive-value gate.

Text and base64 values live directly under `bodies.request` and
`bodies.response`. Encoding, hashes, sizes, truncation, empty state, and errors
live under `bodyMetadata`. Missing data is `null` with a reason, not a nested
availability wrapper.

## Explicit forensics

Normal operation creates no SpiderMonkey `Debugger`. Forensic commands require
`AGENTFOX_DEBUG_ACCESS=1` before Firefox starts and an explicit attach to one
window context. Worker forensic debugging is unavailable.

Source, coverage, breakpoint, pause/step, frame/scope/watch, and one-shot heap
operations are bounded. Debugger detach is mandatory on stop, navigation,
session close, process loss, and cancellation. Heap snapshots are private
mode-`0600` files and detached analysis is parent-process owned.

## Resource controls

Optional cgroup v2 controls apply to the entire Firefox process tree before
`exec`: CPU quota, `memory.high`, `memory.max`, and `pids.max`. The Rust broker
stays outside the scope so it can observe and clean up browser failure.

The daemon also bounds live browser sessions to 32 globally and 8 per owner,
with 64 concurrent OAuth checks, 256 active MCP requests globally, and 32 per
owner. These are process-tree
and admission limits, not hard per-tab, OS-user, or network isolation. Resource
throttling changes timing and should not be used while comparing browser
identity. Hostile tenants require separate containers/Unix users and egress
policy.

## Explicit limits

AgentFox does not claim arbitrary lexical-closure or complete heap recovery,
optimized-away values, worker forensic debugging, descriptor-free gRPC
interpretation, unprivileged packet shaping, hard tab process isolation,
arbitrary desktop automation, CAPTCHA bypass, anonymity, universal rendering
identity, universal bot-detection avoidance, or WebGPU support.
