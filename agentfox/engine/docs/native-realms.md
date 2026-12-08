# Native realm parity

## Proven window paths

Firefox 152's existing BiDi remote-value serializer continues to work when the
window evaluator is replaced by `ChromeUtils.agentFox*` native JSAPI calls.
`tests/native-realm-parity-smoke.mjs` proves, over inherited FD 3/4:

- root-owned object and DOM-node handles remain live across calls;
- handles work as arguments and as `this` in their owning realm;
- `script.disown`, cross-realm rejection, and navigation invalidation use the
  standard `no such handle` / `no such frame` errors;
- named sandboxes are reused, isolated from each other, and destroyed on
  navigation;
- same-origin and opaque cross-origin child frames support native evaluation,
  calls, handles, and Promise completion; and
- Promise resolve/reject serialization remains standard BiDi.

No extra engine patch was needed for these paths. Realm ownership already lives
in `Realm.sys.mjs`, and `WindowGlobalMessageHandler` destroys all strong handle
maps with the window global.

## Workers

Worker discovery and execution are separate in pristine Firefox 152. AgentFox
keeps standard discovery metadata and routes dedicated, nested, shared, and
service-worker targets back to their owning process through
`WebDriverWorkerListener`. The process actor calls the ChromeOnly
`ChromeUtils.agentFoxWorkerCommand`; no page message or network listener is
involved.

`AgentFoxWorkerRuntime` registers each local `WorkerPrivate` for exactly its
native debugger-registration lifetime. Its main-thread map uses checked
non-owning pointers rather than refcounting nested workers from the wrong
thread. A `MainThreadWorkerRunnable` enters the existing worker global and
performs JSAPI evaluation and function calls on the worker thread. Values never
cross threads as raw JS objects:

- primitive results and bounded internal response objects serialize before
  returning to the process actor;
- root-owned objects remain in worker-thread `PersistentRooted` handles;
- `script.disown` removes those roots on the worker thread;
- all remaining roots are cleared before worker globals are unrooted; and
- canceled runnables and unsettled Promise handlers complete once with standard
  stale-realm errors.

The runtime does not call `nsIWorkerDebugger.initialize`, `postMessageMoz`,
`WorkerDebuggerRunnable`, `WorkerDebuggerGlobalScope`, or SpiderMonkey
`Debugger`. The static gate scans both remote modules and the native runtime for
those execution paths.

The native-realm smoke verifies top-level dedicated-worker evaluation, calls,
`this`, Promise resolve/reject, root ownership, disown, cross-worker handle
rejection, 25 create/use/terminate cycles, and termination of an unsettled
Promise. The native-worker smoke uses an HTTP fixture to verify the same native
evaluate/call, Promise rejection recovery, handle reuse/disown, disappearance,
and stale-realm behavior for an actual nested dedicated worker, a shared worker,
and a held service worker.

The first native serializer intentionally supports the types needed for direct
worker automation: primitives and root-owned ordinary objects. Rich structured
values can be added when a real protocol consumer requires them; raw values
must still remain on the worker thread.
