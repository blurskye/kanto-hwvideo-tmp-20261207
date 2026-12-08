# Resource control

## Browser/profile hard limits

AgentFox Rust launches a limited Firefox profile in its own delegated cgroup v2
scope and attaches the browser in `pre_exec`, before it can create descendants.
The broker remains outside the scope so it can observe, kill, restart, or restore
a limited browser.

The implemented controls are `cpu.max`, `memory.high`, `memory.max`, and
`pids.max`. Limits can be rewritten while the browser runs. Use `memory.high`
for ordinary reclaim pressure; reaching `memory.max` can kill a browser or
content process and is an emergency ceiling, not graceful memory management.

## Native per-tab freeze

The first native soft policy is a privileged freeze bit on the top-level
`CanonicalBrowsingContext`. It is synchronized to every process hosting that
context's descendants and survives navigation. Firefox applies it through its
existing window, worker, timeout, audio, and refresh-driver lifecycle:

- `nsGlobalWindowInner::Freeze/Thaw` pauses timers, idle callbacks, audio, and
  dedicated/shared workers while preserving the current inner global and DOM.
- `PresShell` becomes inactive so refresh-driver work and
  `requestAnimationFrame` stop.
- newly created local roots inherit the top-level freeze during navigation or a
  remote-frame process change.
- clearing the bit reverses only the matching AgentFox freeze depth, preserving
  unrelated modal, BFCache, and browsing-context-group suspension reasons.

The privileged BiDi vendor module is `agentfox:resource`:

- `setPolicy({context, policy: {frozen}})`
- `getPolicy({context})`
- `clearPolicy({context})`
- `freeze({context})`
- `thaw({context})`
- `discard({context})`
- `restore({resource})`
- `status({context})` or `status({resource})`

There is no page-realm API, injected scheduler, descriptor change, or debugger
attachment. A few already-dispatched callbacks can complete at the freeze
boundary. Freezing saves CPU but intentionally retains the live heap, so it is
not a memory-reclamation mechanism.

## Native discard and restore

`discard` flushes Firefox SessionStore and uses `gBrowser.discardBrowser` on a
non-selected tab. The live inner global, DOM heap, and active process ownership
are released while the tab shell, URL, history, profile, cookies, and lazy
restore state remain. `restore` selects the lazy tab and therefore follows the
normal SessionStore restoration path.

The tested desktop path preserves the tab's WebDriver BiDi context identity,
but creates a new inner global. Unsaved page-only state is expected to be lost.
A content process may remain alive when shared with other tabs or retained in
Firefox's process pool; process IDs reported by the command show ownership
removed from the discarded tab, not guaranteed process termination.

## Remaining soft budgets

A logical tab is not a kernel accounting boundary: processes, workers, caches,
sockets, and GPU work may be shared. Future CPU service levels should extend
Firefox's existing TaskController, DocGroup, TimeoutManager, refresh-driver,
worker, and process-priority behavior. Future memory policy should use Firefox's
tab estimate and cleanup path before choosing freeze or discard. It must not
claim precise per-tab hard accounting.

Resource throttling is physically observable through timing, scheduling, and GC
behavior. Fingerprint identity validation runs with normal foreground policy and
without cgroup limits.
