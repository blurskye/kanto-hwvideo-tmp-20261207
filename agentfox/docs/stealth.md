# Browser identity and automation boundaries

AgentFox uses the real Linux Firefox identity of the machine running it. It does
not claim to be Windows or macOS while retaining a Linux network stack, and it
does not patch page-visible APIs merely to satisfy a fingerprint test.

## What is changed

The Firefox patch series adds an inherited WebDriver BiDi transport and bounded
browser capabilities that upstream BiDi does not expose. Trusted input continues
through Firefox's WebDriver implementation. Normal runtime evaluation uses
native realm APIs and does not retain SpiderMonkey `Debugger` debuggees.

## What is not changed

AgentFox does not replace navigator, canvas, WebGL, font, screen, media, or
function-source values with target personas. It does not inject a permanent
page script, expose a DevTools server, or open a browser automation TCP port.
The GPU capsule runs normal headed Firefox against the host's real graphics
stack; native headless mode remains observably different from headed Firefox.

## Pipe preference audit

Pipe mode applies a bounded startup allowlist for unattended browser chrome
and control. It does not apply the full WebDriver test map or BiDi-specific
test recommendations. `focusmanager.testmode` lets the selected tab receive
normal DOM focus and blur transitions without a desktop seat; an inactive
tab must still be hidden and unfocused. Firefox can restore URL-bar focus
when switching back to a tab. Explicit pipe `browsingContext.activate`
focuses the selected browser through Gecko’s native focus manager, without
scrolling, so keyboard input does not bypass chrome focus. Popup blocking, permission checks,
input security timing and background network service policy stay at profile
defaults. An explicit `--web-push` still enables Push, even in a profile that
disabled it. WebSocket mode retains upstream recommendations and patch `0012`.

Existing profile choices are not scrubbed. For new profiles, the Rust launcher
seeds `browser.shell.checkDefaultBrowser=false` to prevent a startup prompt
and `browser.startup.page=0` to open the requested starting tab.
Explicit proxy/VPN sessions still disable captive-portal and connectivity
probes, speculation and WebRTC for isolation; they are not network parity modes.

All unique entries in Firefox 152.0.4’s `COMMON_PREFERENCES` and the BiDi-only
entry are below. “Drop” means **do not apply the upstream test override**; it
does not force the opposite value.

| Preference | Upstream value | Pipe | Reason |
| --- | --- | --- | --- |
| `app.normandy.api_url` | `""` | Drop | Keep normal experiment and rollout traffic. |
| `app.update.disabledForTesting` | `true` | Drop | Do not disable updates for tests. |
| `apz.content_response_timeout` | `60000` | Drop | Preserve scroll response timing. |
| `browser.backup.enabled` | `false` | Keep | Unattended profile control: skip BackupService initialization and its failing default-directory probe in a minimal runtime. |
| `browser.contentblocking.introCount` | `99` | Keep | Chrome-only: suppress the content blocking introduction panel. |
| `browser.discovery.enabled` | `false` | Drop | Keep normal add-on discovery behavior and traffic. |
| `browser.dom.window.dump.enabled` | `true` | Drop | Do not expose test logging to web content. |
| `browser.download.panel.shown` | `true` | Keep | Chrome-only: prevent the first-download panel from taking focus. |
| `browser.http.blank_page_with_error_response.enabled` | `true` | Drop | Preserve HTTP error-page behavior. |
| `browser.ml.enable` | `false` | Drop | Keep normal ML features and model downloads. |
| `browser.newtabpage.activity-stream.asrouter.userprefs.cfr.features` | `false` | Keep | Chrome-only: keep CFR recommendation doorhangers out of unattended input. |
| `browser.newtabpage.activity-stream.testing.shouldInitializeFeeds` | `false` | Drop | Keep normal new-tab feeds. |
| `browser.newtabpage.activity-stream.showSponsoredTopSites` | `false` | Drop | Keep normal sponsored-tile requests. |
| `browser.pagethumbnails.capturing_disabled` | `true` | Drop | Leave thumbnail capture and rendering cost alone. |
| `browser.region.network.url` | `""` | Drop | Keep normal region lookup. |
| `browser.safebrowsing.blockedURIs.enabled` | `false` | Drop | Keep URI protection. |
| `browser.safebrowsing.downloads.enabled` | `false` | Drop | Keep download protection and lookups. |
| `browser.safebrowsing.malware.enabled` | `false` | Drop | Keep malware protection and list updates. |
| `browser.safebrowsing.phishing.enabled` | `false` | Drop | Keep phishing protection and list updates. |
| `browser.search.update` | `false` | Drop | Keep normal search updates. |
| `browser.sessionstore.resume_from_crash` | `false` | Keep | Unattended startup: do not restore crashed tabs or their navigation traffic. |
| `browser.shell.checkDefaultBrowser` | `false` | Keep | Chrome-only: suppress the default-browser prompt. |
| `browser.startup.couldRestoreSession.count` | `-1` | Keep | Chrome-only: suppress the session restore infobar. |
| `browser.startup.homepage_override.mstone` | `"ignore"` | Keep | Unattended startup: do not open an upgrade onboarding tab. |
| `browser.tabs.remote.unloadDelayMs` | `0` | Drop | Preserve background tab timing. |
| `browser.tabs.unloadOnLowMemory` | `false` | Drop | Preserve normal low-memory eviction. |
| `browser.tabs.warnOnClose` | `false` | Keep | Chrome-only: avoid a modal when closing the last window with multiple tabs. |
| `browser.tabs.warnOnCloseOtherTabs` | `false` | Keep | Chrome-only: avoid a modal when closing other tabs. |
| `browser.tabs.warnOnOpen` | `false` | Keep | Chrome-only: avoid a modal when opening multiple tabs. |
| `browser.toolbars.bookmarks.visibility` | `"never"` | Drop | Keep native chrome and viewport geometry. |
| `browser.topsites.contile.enabled` | `false` | Drop | Keep normal tile requests. |
| `browser.translations.enable` | `false` | Drop | Preserve translation and model download behavior. |
| `browser.usedOnWindows10.introURL` | `""` | Drop | Not needed on Linux; preserve other platform onboarding. |
| `browser.urlbar.merino.endpointURL` | `""` | Drop | Keep normal suggestion traffic. |
| `browser.urlbar.merino.ohttpConfigURL` | `""` | Drop | Keep normal suggestion OHTTP config. |
| `browser.urlbar.merino.ohttpRelayURL` | `""` | Drop | Keep normal suggestion OHTTP relay. |
| `browser.urlbar.suggest.searches` | `false` | Drop | Leave suggestion behavior and traffic alone. |
| `browser.warnOnQuit` | `false` | Keep | Chrome-only: avoid a quit confirmation blocking shutdown. |
| `datareporting.healthreport.documentServerURI` | `"http://%(server)s/dummy/healthreport/"` | Drop | Do not substitute dummy reporting URL. |
| `datareporting.healthreport.logging.consoleEnabled` | `false` | Drop | Do not alter reporting logs; no control dependency. |
| `datareporting.healthreport.service.enabled` | `false` | Drop | Leave normal reporting service policy alone. |
| `datareporting.healthreport.service.firstRun` | `false` | Drop | Leave normal reporting initialization alone. |
| `datareporting.healthreport.uploadEnabled` | `false` | Drop | Honor profile upload policy. |
| `datareporting.policy.dataSubmissionEnabled` | `false` | Drop | Honor profile submission policy. |
| `datareporting.policy.dataSubmissionPolicyAccepted` | `false` | Drop | Do not rewrite reporting consent. |
| `datareporting.policy.dataSubmissionPolicyBypassNotification` | `true` | Keep | Chrome-only: suppress the reporting policy notification; leave reporting enablement and endpoints alone. |
| `datareporting.usage.uploadEnabled` | `false` | Drop | Honor profile usage-reporting policy. |
| `telemetry.fog.test.localhost_port` | `-1` | Drop | Do not enable a test upload route. |
| `dom.disable_open_during_load` | `false` | Drop | Preserve popup blocking and user activation. |
| `dom.file.createInChild` | `true` | Keep | Control-only: enables privileged File.createFromFileName for input.setFiles; not exposed to pages. |
| `dom.input_events.security.minNumTicks` | `0` | Drop | Preserve normal input security timing. |
| `dom.input_events.security.minTimeElapsedInMS` | `0` | Drop | Preserve normal input security timing. |
| `dom.ipc.reportProcessHangs` | `false` | Drop | Keep process hang monitoring. |
| `threads.lower_mainthread_priority_in_background.enabled` | `false` | Drop | Preserve background scheduling. |
| `dom.ipc.processPriorityManager.enabled` | `false` | Drop | Preserve normal process scheduling. |
| `dom.max_chrome_script_run_time` | `0` | Keep | Chrome-only: avoid the slow-script modal for privileged browser code; content keeps its own limit. |
| `dom.max_script_run_time` | `0` | Drop | Preserve content slow-script behavior. |
| `dom.navigation.navigationRateLimit.count` | `0` | Drop | Preserve navigation rate limiting. |
| `dom.permissions.testing.enabled` | `true` | Drop | Preserve OS permission checks. |
| `dom.push.connection.enabled` | `false` | Drop | Do not disable the Push connection; profile default unless explicitly enabled by --web-push. |
| `dom.screenorientation.allow-lock` | `true` | Drop | Preserve platform orientation lock rules. |
| `dom.successive_dialog_time_limit` | `0` | Keep | Control: otherwise repeat dialogs become `alertCheck` prompts that WebDriver BiDi cannot report or handle, blocking the triggering action. The suppression checkbox is chrome-only. |
| `extensions.autoDisableScopes` | `0` | Drop | Preserve normal add-on loading and security policy. |
| `extensions.enabledScopes` | `5` | Drop | Preserve normal add-on locations and page effects. |
| `extensions.formautofill.addresses.enabled` | `false` | Drop | Preserve address autofill on web forms. |
| `extensions.formautofill.creditCards.enabled` | `false` | Drop | Preserve payment autofill on web forms. |
| `extensions.getAddons.cache.enabled` | `false` | Drop | Keep normal metadata caching and retrieval. |
| `extensions.installDistroAddons` | `false` | Drop | Leave distribution add-ons alone. |
| `extensions.update.enabled` | `false` | Drop | Keep add-on update traffic. |
| `extensions.update.notifyUser` | `false` | Keep | Chrome-only: suppress extension-update notices; keep update traffic enabled. |
| `extensions.getAddons.discovery.api_url` | `"data:, "` | Drop | Keep normal discovery traffic (listed twice upstream). |
| `extensions.blocklist.detailsURL` | `"http://%(server)s/extensions-dummy/blocklistDetailsURL"` | Drop | Do not substitute dummy blocklist URL. |
| `extensions.blocklist.itemURL` | `"http://%(server)s/extensions-dummy/blocklistItemURL"` | Drop | Do not substitute dummy blocklist URL. |
| `extensions.hotfix.url` | `"http://%(server)s/extensions-dummy/hotfixURL"` | Drop | Do not substitute dummy hotfix URL. |
| `extensions.systemAddon.update.enabled` | `false` | Drop | Keep system add-on update traffic. |
| `extensions.update.background.url` | `"http://%(server)s/extensions-dummy/updateBackgroundURL"` | Drop | Do not substitute dummy update URL. |
| `extensions.update.url` | `"http://%(server)s/extensions-dummy/updateURL"` | Drop | Do not substitute dummy update URL. |
| `extensions.getAddons.get.url` | `"http://%(server)s/extensions-dummy/repositoryGetURL"` | Drop | Do not substitute dummy repository URL. |
| `extensions.getAddons.search.browseURL` | `"http://%(server)s/extensions-dummy/repositoryBrowseURL"` | Drop | Do not substitute dummy repository URL. |
| `focusmanager.testmode` | `true` | Keep | Required for unattended control: keep the active tab focused in headless and seatless Weston. Background tabs still lose focus. |
| `general.useragent.updates.enabled` | `false` | Drop | Leave stock UA update policy. |
| `geo.prompt.open_system_prefs` | `false` | Drop | Preserve platform permission prompting. |
| `geo.provider.network.url` | `""` | Drop | Keep normal geolocation endpoint. |
| `geo.provider.testing` | `true` | Drop | Do not force the testing provider. |
| `geo.wifi.scan` | `false` | Drop | Preserve stock location provider behavior. |
| `identity.fxaccounts.auth.uri` | `"https://{server}/dummy/fxa"` | Drop | Do not substitute dummy sign-in endpoint. |
| `mousewheel.allow_scrolling_more_than_one_page` | `true` | Drop | Preserve native scroll limits. |
| `network.captive-portal-service.enabled` | `false` | Drop | Keep captive-portal checks. |
| `network.connectivity-service.enabled` | `false` | Drop | Keep connectivity probes. |
| `network.http.prompt-temp-redirect` | `false` | Drop | Preserve redirect handling. |
| `network.manage-offline-status` | `false` | Drop | Preserve online and offline transitions. |
| `network.sntp.pools` | `"%(server)s"` | Drop | Keep normal time-check endpoints. |
| `places.semanticHistory.featureGate` | `false` | Drop | Leave history feature and model download policy alone. |
| `privacy.trackingprotection.enabled` | `false` | Drop | Preserve normal request blocking. |
| `privacy.trackingprotection.pbmode.enabled` | `false` | Drop | Preserve normal private-window request blocking. |
| `remote.prefs.recommended.applied` | `true` | Drop | Only an upstream test marker; pipe does not apply those prefs. |
| `security.certerrors.mitm.priming.enabled` | `false` | Drop | Preserve certificate-error probes and handling. |
| `security.fileuri.strict_origin_policy` | `false` | Drop | Keep file-origin security boundaries. |
| `security.notification_enable_delay` | `0` | Drop | Preserve prompt button security delay. |
| `security.remote_settings.intermediates.enabled` | `false` | Drop | Preserve intermediate certificate downloads. |
| `services.settings.loglevel` | `"off"` | Drop | No control dependency; preserve default logging. |
| `services.settings.server` | `"data:,#remote-settings-dummy/v1"` | Drop | Keep normal Remote Settings traffic. |
| `signon.autofillForms` | `false` | Drop | Preserve login autofill behavior. |
| `signon.management.page.breach-alerts.enabled` | `false` | Drop | Preserve breach alerts and lookups. |
| `signon.management.page.vulnerable-passwords.enabled` | `false` | Drop | Preserve saved-password warnings. |
| `signon.rememberSignons` | `false` | Drop | Preserve password saving. |
| `startup.homepage_welcome_url` | `"about:blank"` | Keep | Unattended startup: do not open a first-run onboarding tab. |
| `startup.homepage_welcome_url.additional` | `""` | Keep | Unattended startup: do not open an additional first-run tab. |
| `termsofuse.bypassNotification` | `true` | Keep | Chrome-only: keep the first-run terms modal from blocking unattended commands. |
| `toolkit.startup.max_resumed_crashes` | `-1` | Keep | Unattended startup: prevent the safe-mode prompt after repeated terminated sessions. |
| `toolkit.telemetry.server` | `"https://%(server)s/telemetry-dummy/"` | Drop | Do not replace the telemetry endpoint. |
| `widget.windows.window_occlusion_tracking.enabled` | `false` | Drop | Preserve platform occlusion and background behavior. |
| `permissions.isolateBy.userContext` | `true` | Drop | BiDi-only recommendation; preserve the profile's native container permission semantics. |

## Runtime and listener state

Public Remote Agent `running` describes the socket listener, not an active
pipe. Firefox’s navigator, content-process initialization, browser chrome,
update stub, translations and WebCompat extension read the normal non-listener
state. The pipe state is checked separately for shutdown and for Gecko’s
explicit BiDi certificate override; it is not propagated to content processes.
Windows and their frames expose the native `navigator.webdriver` getter with
value `false` in pipe-only operation; stock worker navigators do not expose the
property at all. Enabling other automation modes is outside this guarantee.

Named sandboxes use the same native JSAPI eval/call path as window realms.
Preload and call channels cross the sandbox boundary without attaching a
debuggee. The native realm smoke checks the live runtimes, channel source and
stack frames. The test enables the forensic gate to read the native counter;
it does not start a forensic session.

## Input and display parity

| Surface | Expected behavior and limits |
| --- | --- |
| Trusted events, mouse source, pointer data | Normal Firefox dispatch supplies `isTrusted`, mouse `mozInputSource`, pointer type/ID, primary state, pressure, shape, tilt and buttons. BiDi mouse moves now have native `detail=0` rather than a synthetic click count. This does not emulate multiple physical devices. |
| Coordinates and movement | Gecko computes `clientX/Y`, `screenX/Y` and `movementX/Y` from the widget and previous point; the first move can have zero displacement. Wayland may lack absolute window placement; do not fabricate screen offsets. |
| Coalescing and timing | Pipe mouse input enters through the parent widget/APZ/IPC route. Humanized unpressed moves sample a curved, speed-varying path on an 8 ms (125 Hz) clock, and Gecko can coalesce adjacent samples at refresh time. The final sample is acknowledged before later actions; held-button moves preserve the BiDi drag path. Actual event rates depend on scheduler, display, rendering and IPC load; this is not OS hardware sampling, acceleration or raw motion. |
| Wheel | Pipe mode routes standard BiDi wheel through the widget/APZ path while keeping pixel units (including packed capture). AgentFox's mouse-device scroll uses the GTK smooth-wheel path with ±1 native unit per notch: GTK maps a notch to 3 lines and stock GTK builds apply `mousewheel.system_scroll_override.vertical.factor=200`, so pages see `deltaMode=1`, `deltaY=±6`, `wheelDeltaY=∓120` and Gecko's legacy `DOMMouseScroll`/`MozMousePixelScroll`, the same values the stock Xvfb/XTEST reference produced for one notch. With passive listeners APZ may scroll before the wheel DOM event is dispatched, as with hardware input. The touchpad device uses a native pan with start/update/end: stock GTK defaults produce pixel-mode events, with APZ and profile prefs controlling scrolling/momentum. A requested device is not a physical seat or trackpad. Daemon scrolls happen under the pointer: without a selector they use the last cursor position (or the viewport centre), and the pointer first moves there with normal trusted motion. Native wheel/pan delivery is bounded (2 s per event) and an open pan is always ended. |
| Keyboard | Normal keydown/keypress/keyup, repeat state, legacy keyCode, code and location for the tested ASCII key. BiDi key values are not physical scancodes; platform layouts, text composition, dead keys and OS auto-repeat cadence are not replicated. A pipe-mode click on a `<select>` opens the real parent-process dropdown; while it is open, key actions go to that popup like hardware keys do, so the page sees the click, then `input`/`change` when Enter commits, and no keydowns for the navigation, as with a person. |
| Focus and crossings | Native hover/enter and pointer/mouse/focus ordering is checked for a click/type/wheel sequence. Moving between desktop windows or compositor surfaces is not represented by viewport BiDi actions. |

Use `agentfox scroll down 500` for a pixel target, `agentfox scroll down
--notches 2` for exact mouse steps, or `agentfox scroll down 80 --device
touchpad` for a pixel pan. Mouse pixel targets are estimates: at most three
batches and 64 notches, observing settled offsets between batches. Overshoot
within a notch, scroll snap, scroll chaining, cancellations by page handlers,
motion after the bounded settle window, and viewport edges can affect the final
distance. Results report actual viewport and selected scroll-target offsets.
WebSocket mode keeps standard BiDi pixel scroll and does not accept explicit
native devices. Native headless has a separate widget implementation, not a
real GTK seat; GTK touchpad prefs or display scale can change the result.

The builder collects the comparison on an ordinary launch and a separate pipe
launch of the same binary. To independently record stock Firefox 152.0.4’s
widget input path for the same fixture, use a private Xvfb display with XTEST
and a 1920×1080 1× screen (requires Python, libX11 and libXtst). Only
this disposable reference profile bypasses the official-release first-run
modal so it cannot consume the XTEST input:

```sh
Xvfb :87 -screen 0 1920x1080x24 -dpi 96 -nolisten tcp &
# Wait for the X server to become ready, then:
env -u WAYLAND_DISPLAY DISPLAY=:87 node engine/tests/stealth-tells-smoke.mjs \
  /absolute/path/to/stock/firefox --x11-reference
# Stop that Xvfb when done.
```

The Weston desktop-shell fixture asks both binaries for a normal 1200×800
window on the same 1920×1080 output. It compares all six screen/work-area
values, outer dimensions, outer-minus-inner deltas, screen X/Y and DPR. It
checks that GTK3/Wayland reports the full output as available, starting at
(0, 0). This does not describe panel-reserved work areas on other desktops.
These are platform properties, not constants to spoof. Native headless is
not a substitute for the capsule. Explicit `AGENTFOX_WINDOW` calibration can
override the default window size and intentionally affect these metrics.

## Network comparison

The builder runs `engine/tests/network-fingerprint-smoke.mjs` with the
packaged AgentFox binary and the official Mozilla Firefox 152.0.4 Linux
x86-64 en-US archive. The release's **`SHA256SUMS` from
`archive.mozilla.org` over HTTPS is the trust root** for this comparison;
the builder verifies the archive even on cache hits. On NixOS without the
standard glibc loader, only the staged executable's interpreter path is
changed. Each phase gets a separate disposable profile. The stock background
profile retains the release's first-run chrome and welcome behavior; pipe mode
intentionally suppresses onboarding UI.

The direct, no-proxy test sends the same hostname/SNI to loopback. It compares
the first TLS ClientHello and record sizes for AgentFox ordinary, AgentFox pipe
and stock: versions, cipher order, compression, ordered extensions and their
values (including ALPN, groups, signatures, key-share groups/sizes, PSK modes,
certificate compression, delegated credentials, record-size limit and ECH/
GREASE). It ignores randoms, session ID and key-share contents, random GREASE
codepoints, and NSS's random ECH GREASE config ID, AEAD choice and ciphertext;
it retains their sizes and padding. This is a fresh TCP connection without
an HTTPS record containing real ECH configuration; not a resumption, QUIC or
full handshake parity claim.

The HTTP/2 fixture imports the same throwaway CA into each profile's NSS
certificate database and doesn't bypass certificate checks. It records and
compares the client frames from the connection preface through the first
navigation HEADERS block: ordered SETTINGS, WINDOW_UPDATE, priority/stream
metadata and the decoded header pairs in wire order (including pseudo-headers).
It does not compare later multiplexing, timing or packet segmentation.

A separate headed proxy run records HTTP request and CONNECT hostnames and
arrival times for 30 seconds of fresh-profile startup plus one fixture
navigation and 10 seconds after its request. The proxy serves only the fixture;
it does not forward background requests or decrypt CONNECT tunnels. The job
uses a loopback-only namespace if available. This shows attempted HTTP(S)
hosts, not successfully downloaded data, DNS/UDP behavior, later scheduled
traffic or warmed-profile behavior. Host equality is not asserted: first-run
onboarding, update channel, build flags and API keys can change the host sets
or the responses behind common hostnames. The smoke prints the classified diff.

The build doesn't enable the Mozilla application updater or crash reporter,
and does not add telemetry or update requests for parity. Remote Settings and
tracking-protection requests are not disabled by the plain pipe preferences.
The engine build uses the official Mozilla API, Google Location Service and
Google Safe Browsing keys from stock Firefox, committed in `engine/keys/` and
checked against the SHA-256-verified stock payload on every engine build, so Safe Browsing list updates and
network geolocation use the same keyed requests as stock; the network smoke
fails if stock contacts a keyed service that AgentFox does not. A no-upstream proxy cannot establish list contents, banner decisions,
safebrowsing verdicts or location results. Daemon-driven Shields list downloads
are separate from all these browser measurements.

## Session shutdown

Session close makes best-effort prompt and input cleanup (up to two seconds
per operation and five seconds total for preparation, after a separate
two-second budget for draining lifecycle work). If the browser or the session lock is stuck, the process
close/kill path runs independently; timeouts are logged. Over the pipe, `browser.close` keeps one tab per window so its response is written before any window closes (the stock `closeWindowWithLastTab` preference would otherwise start quitting first); the forced quit then closes those tabs without beforeunload prompts. The process wait
and resource teardown have separate deadlines.

## Page observation and input

The daemon uses a named Firefox WebDriver BiDi sandbox (`agentfox`) for
DOM reads, frame resolution, capture helpers, browser-API calls, and the DOM
mutation journal. This is a realm in the existing document, not a frame or a
page script element. Firefox's Xray wrappers isolate daemon helpers from page
expandos and prototype overrides. Explicit `eval`, runtime execution, wait
functions, and requests for arbitrary DOM JS properties or methods instead
target the page realm (or the explicitly requested runtime realm). Explicit `get value`, `dom get value`,
and `dom set-value` use the site property for non-native controls; those
getters and setters can run site code. Snapshots use native state and reflected
attributes (including ARIA) only, so an unreflected custom state may be absent.
Deep inspection marks inaccessible node details with `detailsUnavailable: true`
rather than using an engine fallback that would scroll the node into view.

Ordinary snapshot, get, find, frame selection, and screenshot do not set page
attributes, inject overlays, change focus or selection, or scroll. Style,
geometry, and screenshots still have rendering and timing costs. The
sandboxed DOM and click observers receive normal mutation delivery and their
execution costs are not timing-invisible. They do not alter a page's records.
Trusted clicks and typing produce normal input, hover, focus, selection, and
site-handler effects. Explicit element input can scroll an offscreen target
into view. `AGENTFOX_HUMANIZE=0` removes generated delays and intermediate
waypoints; any explicit per-key delay is still honored.

Packed scroll capture is **page-visible** by design: invoking it opts into
trusted pointer movement and wheel scrolling. The browser may load lazy content
or run site handlers, and those effects are not undone. AgentFox restores
tracked scroll offsets when the capture finishes, fails, or is cancelled, as
long as the document and tracked targets still exist. Offsets may be clamped
if the document changes; closed shadow scrollers cannot always be tracked.
The browser does not undo pointer hover on capture completion.

* `--viewport WIDTHxHEIGHT`, explicit `viewport_width` / `viewport_height`, or
  `sync_viewport: true` opt into a temporary viewport override.
  `sync_viewport: false` overrides the dimensions without changing the viewport. The previous AgentFox viewport override, or the native
  viewport if there was none, is restored. Do not combine with raw BiDi
  viewport control: raw overrides are not managed by this capture.
* `--hide-cookie-banners` (legacy payload key `dismiss_cookie_banners: true`)
  temporarily masks a detected banner for capture. It does **not** click
  a consent button or store a consent decision. `--keep-cookie-banners` disables
  masking.
* `--force-reveal-hidden` temporarily overrides inline styles on a hidden
  app shell and gated text. Both style options are off by default and restore
  original inline styles without leaving marker attributes. Mutation observers
  and CSS transitions can still observe both applying and undoing the styles.
* `--preload-assets` and `--start-top` opt into extra scroll; `--reload`
  and `--url` are explicit page navigation. Frame labels are drawn on
  the resulting image in Rust, not on the page.

## Honest claims

A clean comparison against matching stock Firefox can reveal regressions, but no
finite fingerprint suite proves invisibility. Results change with browser
versions, graphics drivers, fonts, locale, network reputation, and proprietary
detection models.

AgentFox therefore reports capabilities and unavailable data directly. It does
not promise CAPTCHA bypass, anonymity, IP reputation, universal bot-detection
avoidance, or cross-machine rendering identity.

## AgentFox Shields

Blocking is **off by default**: AgentFox installs no request-blocking observer
or cosmetic sheet in a fresh profile. Sites can detect blockers by measuring
which scripts load or which elements are visible. Blocking anti-bot or
fingerprinting scripts can break logins or increase bot scores; use Shields down
for those sites. User-level cosmetic sheets do not create an injected `<style>`
node or a `document.styleSheets` entry, but the resulting styles remain visible.
Page-visible scriptlets need separate opt-in and are never enabled by a blocking
level alone.

## Forensic mode

`AGENTFOX_DEBUG_ACCESS=1` explicitly enables bounded window-context forensic
operations. Attachment state is visible and cleanup is mandatory. This mode is
not part of normal browsing and should not be enabled for identity comparisons.
