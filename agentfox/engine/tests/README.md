# Validation gates

The engine does not replace stable AgentFox until pipe lifecycle, standard BiDi
commands, workers, retained handles, profile isolation, headed/render-capsule
parity, resource budgets, repeated FPJS controls, and zero-listener checks pass.

Current runnable gates:

```bash
node tests/adblock-smoke.mjs --unit source/browser/components/adblock/AgentFoxShieldsPolicy.sys.mjs
node tests/adblock-smoke.mjs source/objdir/dist/bin/agentfox
# Also run with --headed under a desktop or Weston to exercise Shields chrome.
node tests/branding-smoke.mjs source/objdir/dist/bin/agentfox
node tests/bidi-pipe-smoke.mjs source/objdir/dist/bin/agentfox
node tests/capture-emulation-smoke.mjs source/objdir/dist/bin/agentfox
node tests/frame-dialog-smoke.mjs source/objdir/dist/bin/agentfox
node tests/forensic-debug-smoke.mjs source/objdir/dist/bin/agentfox
node tests/html5-drop-smoke.mjs source/objdir/dist/bin/agentfox
node tests/live-stream-control-smoke.mjs source/objdir/dist/bin/agentfox
tests/no-debugger-check.sh source
node tests/resource-control-smoke.mjs source/objdir/dist/bin/agentfox
node tests/native-realm-parity-smoke.mjs source/objdir/dist/bin/agentfox
node tests/stealth-tells-smoke.mjs source/objdir/dist/bin/agentfox
# Also run with --headed on a desktop larger than 1200×800 (e.g. Weston 1920×1080).
node tests/native-worker-parity-smoke.mjs source/objdir/dist/bin/agentfox
node tests/notification-events-smoke.mjs source/objdir/dist/bin/agentfox
node tests/view-smoke.mjs source/objdir/dist/bin/agentfox
# Also run with --headed under Weston: the GTK wheel path differs from headless.
node tests/ml-off-smoke.mjs source/objdir/dist/bin/agentfox
```

The branding smoke needs a real engine: it checks `--version`, `--help`,
`application.ini`, and Linux web identity using a local HTTP fixture and standard
WebSocket BiDi. The pipe smoke checks `session.new` reports `browserName: agentfox`.
The ML-off smoke checks that every machine-learning and AI pref patch 0033
sets holds its off value and is locked, that the inference engine refuses to
start, and that a browser opening a page, an address form and a PDF in several
tabs and then running its idle-time work never contacts a model host
(model-hub.mozilla.org, huggingface.co, hf.co and their subdomains) or asks for
an ML Remote Settings collection or attachment. The remote agent's recommended
prefs are off for it, and its traffic goes to a local recording proxy, so
nothing leaves the machine.

The pipe smoke also proves standard closed-author shadow serialization plus the
explicit `includeAgentFoxUAShadowTree` extension for Firefox date-widget roots;
the marker is absent from standard BiDi serialization when the option is off.
The opt-in path proves event-listener/platform-accessibility metadata,
handle-only native-widget geometry/read/relationship access, WebSocket frame
retention across navigation, shared/service-worker console/error history,
clipboard, permissions, browsing-data clearing, and bounded download inventory.

The notification test grants a loopback origin permission and proves that the
browser-process observer sees both page and service-worker notifications plus
page close lifecycle without monkey-patching `window.Notification`; the worker
notification arrives after the origin page has navigated away.

The native-realm test proves retained window/DOM and top-level dedicated-worker
handles, disown and lifecycle errors, named sandboxes, same- and cross-origin
frames, Promises, 25 repeated worker lifecycles, and cancellation of an
unsettled Promise on termination. It also verifies sandbox preload and call
channels, native evaluation stack locations, and zero attached debuggee realms
using the native probe (the forensic gate is enabled for that probe only).
The native-worker test uses a loopback HTTP
fixture to prove native nested dedicated, shared, and service-worker evaluation,
calls, Promise rejection recovery, retained handles, disown, unregister, and
stale-realm errors. See `docs/native-realms.md`.

The stealth-tells smoke compares a fresh pipe profile to a fresh ordinary
launch of the same engine on a loopback HTTP fixture. It tests window, same- and
cross-site frames, worker navigator surfaces, native source and stack shape,
permissions, Push API presence, activation and background focus, popup
blocking, request headers and trusted input. It requires focus in the active
document after explicit activation and during typing, plus native focus
and blur events on the input target. It covers both directions of a tab switch,
including a return to the original tab that Firefox opened at `about:blank`.
The builder runs it headless on objdir and packaged builds and headed under Weston. See [input comparison](../../docs/stealth.md#input-and-display-parity)
for the independent stock Firefox X11 reference.

The capture/emulation test proves standard BiDi PNG/JPEG capture and PDF for
top-level and cross-origin child contexts, viewport/DPR and geolocation
overrides, extra headers, offline/reset behavior, inherited-pipe lifecycle,
and zero browser listeners without a runtime control dependency.

The forensic gate proves explicit attachment, breakpoint pause/step/resume,
scopes/watches/mutation, coverage, navigation detach, parent-owned heap analysis
after navigation, mode-`0600` snapshots, deletion, and that heap capture does not
crash or replace a content process. The static gate keeps all normal paths
Debugger-free and forbids parent-only heap file I/O in the window-global module.

The frame/dialog test proves standard BiDi evaluation and trusted input in
same-origin, cross-origin, and nested child contexts. It also pipelines prompt
handling while the triggering input command is pending for alert, confirm, and
prompt, including prompt text and trusted frame events.

The HTML5-drop test covers the upstream WebDriver action shapes at durations 0,
300, and 800 ms, Rust-shaped and viewport trajectories, split commands,
explicit and release-only pointer-up, a non-accepting target, error cleanup,
trusted event order, and `DataTransfer` preservation. Firefox 152 marks the
corresponding classic and BiDi WPTs expected-fail for bug 1515879; AgentFox
completes the existing privileged EventUtils path without page-side event
injection.

The resource gate uses page scripts only as counters. Enforcement is the synced
privileged browsing-context field plus Firefox's native window, worker,
refresh-driver, and SessionStore paths.
