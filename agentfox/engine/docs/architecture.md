# AgentFox Engine v2 architecture

## Scope

AgentFox Engine starts from pristine Mozilla Firefox 152.0.4. It does not ship
Juggler, Playwright, Node.js, geckodriver, Marionette, a debugging TCP listener,
or page-realm API overrides.

The measurable stealth target is no known page-observable automation delta from
a matching stock Firefox control. Absolute invisibility or anonymity is not a
claim that finite tests can prove.

## Control plane

AgentFox Rust launches the browser directly and passes:

- FD 3: WebDriver BiDi commands.
- FD 4: WebDriver BiDi responses and events.
- A sealed policy descriptor for startup-only native configuration.

BiDi payloads retain the standard schema. AgentFox defaults to the inherited,
NUL-delimited pipe. Firefox's standard loopback WebSocket remains available as
an explicit interoperability mode for external WebDriver BiDi clients.

Firefox's BiDi window-realm evaluator now uses native JSAPI without
SpiderMonkey `Debugger`; retained handles, named sandboxes, frames, function
calls, Promises, exceptions, and lifecycle invalidation are smoke-tested.
Dedicated, nested, shared, and service-worker discovery and execution use a
process actor plus a main-thread-origin worker runnable against each existing
worker global. The registration map holds checked non-owning pointers, so a
nested worker is never refcounted from the wrong thread. Worker-local handles
and Promise settlement are cleared on termination without initializing a worker
debugger. See `native-realms.md`.

## Standard child contexts and prompts

Firefox's standard BiDi context tree, script, input, and prompt modules are the
only control path. Same-origin, cross-origin, and nested child contexts support
native evaluation and trusted input. Alert, confirm, and prompt handling uses
subscribed `browsingContext.userPromptOpened`/`userPromptClosed` events and
concurrent `browsingContext.handleUserPrompt` commands while the triggering
input command is pending. `tests/frame-dialog-smoke.mjs` proves this directly
over inherited FD 3/4 without an AgentFox-specific engine patch.

## Standard capture, print, and emulation

The existing standard modules provide viewport/document PNG and JPEG capture,
PDF printing for top-level and child contexts, viewport/DPR and geolocation
overrides, extra headers, permissions, and offline/reset behavior. The Rust
broker bounds and writes returned artifacts; the engine needs no capture or
emulation vendor command. `tests/capture-emulation-smoke.mjs` proves these paths
directly over inherited FD 3/4, including a cross-origin child context and zero
browser listeners.

## Trusted HTML5 drop

Firefox 152's classic and BiDi draggable-element WPT metadata marks all 0, 300,
and 800 ms variants expected-fail for bug 1515879. The shared WebDriver
`EventUtils.js::_maybeEndDragSession` path also carried an explicit TODO to
synthesize `drop`; it previously ended the native drag session without one.

AgentFox completes that privileged standard-action path: the final mouse release
sends one last trusted `dragover`, derives the allowed drag action from the
canceled event and `DataTransfer`, sends `drop` only for an accepting target,
and ends the drag session so `dragend` fires. A rejected target receives no
`drop`. Page code is limited to normal drag handlers and never dispatches an
event. `tests/html5-drop-smoke.mjs` verifies inherited-pipe transport, trusted
event order, payload preservation, action-shape variants, cleanup, listeners,
and process lifecycle.

## Inspection

Use standard BiDi for contexts, script, input, screenshots, cookies, network
data collectors, interception, emulation, and permissions. Add narrowly scoped
vendor commands only for missing capabilities. Closed author roots use standard
`includeShadowTree: "all"`. The opt-in serialization field
`includeAgentFoxUAShadowTree` adds Firefox UA/native widget roots and marks them
without changing the standard default. The same explicit deep serialization
adds bounded event-listener metadata and Firefox platform-accessibility IDs,
roles, states, actions, parent/child IDs, and relations. `agentfox:dom` accepts
only a context-local protocol `sharedId`; it provides bounded geometry,
read/mutation, and relationship resolution for native-widget nodes that page
JavaScript cannot dereference. It never returns a browser-chrome object.

The opt-in `agentfox:browser` histories cover bounded shared/service-worker
console and error snapshots plus navigation-safe WebSocket and individual
EventSource metadata. Opaque `ws-*`/`es-*` IDs address existing native objects
only. WebSocket text/binary send uses the same connection; inbound WebSocket
and EventSource injection is always reported as synthetic AgentFox input, never
as remote-server-authentic. Listeners follow new window globals and are removed
on stop/navigation. Clipboard, permission, browsing-data, and download gaps use
fixed-purpose, bounded methods rather than a general privileged bridge.

Web notifications are observed at `nsIAlertsService` in the browser process, so
page and service-worker notifications are visible even without a live page
realm. The wrapper forwards Firefox's original callback unchanged and the BiDi
module emits only actionable, non-private HTTP(S) title/body/tag/origin and
lifecycle metadata; notification structured data and browser/system alerts are
not exposed. WebDriver normally disables its Push connection recommended
preference; patch `0012` keeps it enabled only when the launcher supplies
`AGENTFOX_WEB_PUSH=1`.

Core inspection commands do not inject or replace page JavaScript. The event
feed separately installs one bounded, batched `MutationObserver` through a
standard BiDi preload channel; it emits counts and at most 32 same-origin status
URLs, never page text. Retained values have count and byte rings, and sensitive
payloads remain subject to the Rust broker's explicit access and secure-export
policy.

## Explicit forensic mode

Normal operation has no SpiderMonkey `Debugger` debuggees. With
`AGENTFOX_DEBUG_ACCESS=1`, `agentfox:debug` can explicitly attach one selected
window context for bounded source inventory/search/coverage, breakpoints,
pause/resume/step, frames/scopes/watches, getter-safe values, paused-frame
evaluation, and variable mutation. The Rust actor supports at most 64 checked
in-flight commands so a pending breakpoint-triggering evaluation remains
controllable through CLI, HTTP, or MCP without adding a TCP listener or DevTools
UI. Worker debugging is reported unavailable rather than routed through the
normal debugger-free worker runtime.

Heap capture is one-shot: it reports attachment during capture and detached
state on return. Parent-process-owned opaque handles enforce eight snapshots
and 1 GiB aggregate retention, context ownership, detached analysis after stop
or navigation, paged reads, mode-`0600` files, private export, deletion, and
session cleanup. Optimized-away/collected values, native C++ state, and
source or remote state Firefox never received remain unavailable. No page API,
prototype, descriptor, detection result, or function source is patched.

## Profiles

A profile is a persistent account identity and owns one Firefox process tree.
Different profiles can run concurrently; the same profile has one writer and
many brokered control clients. Sessions remain task/tab groupings inside a
profile.

## Rendering

Native headless remains a fast test mode but differs from normal headed Firefox
in widget/screen/media state and 578,794 of 655,360 calibrated pixels. The
measured operational target is normal Wayland Firefox in the private Weston GL
capsule. Three repeated capsule runs matched the headed control exactly while
Weston and Firefox independently reported AMD Renoir/radeonsi; software
renderers are rejected.

## Resources

Hard cgroup limits apply to an entire profile/browser process tree. The first
native per-tab policies provide reversible live freeze and SessionStore-backed
discard/restore; finer CPU service and memory-pressure policy remains advisory.
See `resource-budgets.md`.
