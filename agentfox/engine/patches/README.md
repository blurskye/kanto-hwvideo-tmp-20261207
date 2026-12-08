# Patch policy

Patches apply to pristine Mozilla Firefox 152.0.4 in basename order:

1. `0001-webdriver-bidi-pipe.patch` — inherited FD transport. On Windows the
   pipe handles come from `AGENTFOX_PIPE_READ`/`AGENTFOX_PIPE_WRITE`, or else
   from C runtime descriptors 3 and 4 as Node passes them.
2. `0002-native-bidi-runtime.patch` — native no-debugger window realms.
3. `0003-native-tab-resources.patch` — privileged freeze/thaw and
   SessionStore-backed discard/restore.
4. `0004-native-worker-runtime.patch` — dedicated, nested, shared, and
   service-worker JSAPI, handles, Promises, and process-actor routing without a
   debugger global.
5. `0005-standard-bidi-html5-drop.patch` — trusted accepted-target drop,
   DataTransfer action selection, dragend, and rejected-target behavior through
   Firefox's standard WebDriver input path.
6. `0006-ua-widget-shadow-serialization.patch` — opt-in, bounded serialization
   of Firefox UA/native widget roots while preserving standard BiDi defaults.
7. `0007-bounded-browser-access.patch` — explicit bounded clipboard,
   permission inventory/reset, origin-scoped browsing-data clearing, and
   download inventory/cancellation.
8. `0008-deep-worker-metadata.patch` — bounded event-listener and platform
   accessibility metadata, privileged handle-only UA-widget access, opt-in
   shared/service-worker console/error history, and bounded WebSocket history.
9. `0009-native-live-stream-controls.patch` — navigation-safe native WebSocket
   and individual EventSource observation, existing-connection text/binary
   send, and explicitly synthetic inbound injection with bounded opaque IDs.
10. `0010-explicit-forensic-debugging.patch` — environment-gated window-context
    sources, coverage, breakpoints, pause/step, scopes/watches, mutation, and
    bounded one-shot heap capture with parent-owned detached analysis and
    deterministic detach.
11. `0011-browser-notification-events.patch` — browser-process observation of
    actionable HTTP(S) page and service-worker notification show, click, and
    close lifecycle events without changing the original alert callbacks.
12. `0012-opt-in-web-push.patch` — allows `AGENTFOX_WEB_PUSH=1` to keep Firefox's
    Web Push connection enabled instead of applying WebDriver's disabling preference.
13. `0013-agentfox-branding.patch` — AgentFox executable, application/remoting
    identity, and unofficial product-name strings; upstream attribution and
    the Firefox web user-agent token are retained.
14. `0014-agentfox-desktop-branding.patch` — Linux desktop artwork and wordmarks,
    application vendor metadata, and en-US browser chrome product labels.
    Attribution and the names of separate Mozilla products are preserved.
15. `0015-native-adblock.patch` — browser-process request and cosmetic filtering
    (`engine/adblock` built into libxul as the `nsIAgentFoxShields` component;
    `scripts/sync-adblock.sh` writes its copy),
    private toolbar panel, and the bounded AgentFox Shields BiDi module.
16. `0016-pipe-stock-preferences.patch` — limit startup recommendations to
    unattended chrome and control, including focus and privileged uploads.
    Preserve normal website and background service settings by default.
17. `0017-pipe-listener-status.patch` — keep Gecko’s public Remote Agent listener
    state separate from pipe lifecycle, including automation-state consumers.
18. `0018-pointer-move-click-count.patch` — preserve the native zero click count
    for mouse movement in WebDriver actions.
19. `0019-pipe-activate-content-focus.patch` — explicitly focus the selected
    browser on pipe activation so trusted input does not bypass chrome focus.

20. `0020-pipe-native-input.patch` — parent input dispatch, coalescible mouse
    samples, GTK native mouse wheel and touchpad pan, and keys routed to an
    open select dropdown in the parent.
21. `0021-pipe-close-response.patch` — over the pipe, `browser.close` keeps one
    tab per window so the response is written before any window closes.
22. `0022-pipe-view-state.patch` — what an embedding host shows beside a live
    picture of the window: bounded tab state (selected, loading, audible, muted,
    history, the icon Gecko already holds), a change event, tab mute, and one
    native wheel notch or touchpad-pan sample per call for a person's scrolling.
23. `0023-live-video-stream.patch` — for a host that sets `AGENTFOX_VIDEO_SOCKET`,
    the parent's WebRender render thread crops and scales each composited frame of
    the browser window on the GPU, encodes it as low-delay H.264 with Firefox's
    FFmpeg encoder and writes it to that Unix socket; `agentfox:view.state`
    reports where the selected page sits in the window picture. On Linux the
    encoder is h264_vaapi on the render node, with the GPU's video processor
    turning each picture into NV12 (`media/mozva` gains libva's `va_vpp.h` for
    it); when VA-API is missing or fails, the stream goes on in software for
    the rest of the session (0030 makes that OpenH264). macOS and Windows ask their platform encoders for
    hardware first. The greeting names the encoder and says whether it is
    hardware. Nothing runs in a content process and no page-visible state
    changes.
24. `0024-live-scroll-stamp.patch` — for that host, every encoded picture
    carries where the selected page was scrolled in it (offset, smooth-scroll
    destination, range, zoom, snap and overflow locks) from the APZ sample that
    built the frame, and a `V` message says what a new wheel at the pointer
    will do (scrolls the page or something else, cancelable by the page, the
    line size). `agentfox:view.overscan` shows a few CSS pixels of the page
    past the top and bottom of its viewport by growing only the painted clips;
    the viewport and everything a page can measure stay the same.
25. `0025-remote-layers.patch` — with `gfx.webrender.agentfox.layers` and the
    software backend, the host composites the page itself: WebRender's software
    compositor hands over each tile it draws (changed rows only, LZ4) and, per
    frame, the surface list with transforms, clips and the scroll frame each
    surface moves with (a slice WebRender merged across scroll frames is marked
    mixed, so the host never moves it), plus every APZ scroll frame's offset, range, displayport,
    snap and overflow locks (`R` turns it on). Wheel answers go to a layer host
    too, and name the spot of the last mouse move or wheel APZ saw (the host's
    pointer moves reach content without passing APZ). Tiles are drawn past the screen
    while on, and video stays in the tiles. Same code on every OS; layout and
    everything a page can measure stay the same.
26. `0026-portable-video-stream.patch` — the picture socket of patch 0023 on
    Windows and macOS too: a local (AF_UNIX) socket everywhere, through Winsock
    on Windows 10 1803 and later, with paths checked against each OS's limit
    (104 bytes on macOS). Stamps are microseconds of CLOCK_MONOTONIC on Linux
    and macOS and of QueryPerformanceCounter on Windows. The encoder is
    Firefox's own platform one: Media Foundation on Windows and VideoToolbox on
    macOS, hardware first, then software for the rest of the session. Linux
    keeps h264_vaapi with OpenH264 as its software encoder (0030).
27. `0027-embedded-window.patch` — with `AGENTFOX_EMBEDDED_WINDOW=1` on
    Windows or macOS, a host shows the browser's pictures in its own window:
    the browser's windows and popups are never seen (cloaked on Windows, fully
    transparent and click-through on macOS), never take focus or the Dock, and
    the page runs as if its window were in front. The compositor stays in the
    parent process, the OS never slows the process for being hidden, and
    nothing reaches the owner's desktop: no cursor changes, native menus, file
    pickers or system drags. Linux and unset environments are unchanged.
28. `0028-live-input.patch` — for that embedded window, the host's mouse,
    wheel, touchpad pan and keys arrive on the picture socket and are
    dispatched as widget events of the browser window (never OS input), with an
    `A` ack for each message once it is handled. Popups roll up as a native
    press would, keys reach an open select dropdown in the parent, and
    everything held is let go on leave, on a lost connection and on a new one.
    Touchpad pans go through APZ, so the patch makes
    `nsIWidget::DispatchPanGestureInput` public.
    Other engines read these messages and drop them.
29. `0029-sound-sink.patch` — with `AGENTFOX_AUDIO_SINK=1`, cubeb uses only
    the `agentfox` backend: no device of the machine is opened. A clock thread
    of its own pulls every playing stream (media elements, Web Audio, WebRTC)
    at its normal rate every 10 ms, resamples and mixes them into 48 kHz
    stereo, and sends each chunk to the host on the picture socket as a `U`
    message: u64 when its first frame plays (the picture clock), u32 frames,
    then the frames as interleaved signed 16-bit little-endian. Chunks go out
    while the host watches the picture. Streams report one period of latency
    and a position that counts what has played by that clock. Pages see one
    output device and no microphone.
30. `0030-live-video-copies.patch` — the live picture of patch 0023 with fewer copies
    on Linux. With GL and a VA-API encoder, the render thread blits the
    cropped, scaled frame straight into a BGRX surface the encoder owns
    (exported as a dmabuf and imported with EGL; an EGL fence, waited on the
    encoder's thread, says when it is drawn), and the video processor makes
    NV12 from it. Without that, a shader packs NV12 for VA-API or I420 for
    OpenH264 and the picture is read back once. Software WebRender converts its
    frame in memory in one libyuv pass, and WebRender's screenshot is the last
    resort. FFmpeg's software H.264 is OpenH264 (libopenh264), never libx264.
    The greeting, now version 4 with a length before the name, also says how
    pictures reach the encoder: the path (dmabuf or readback), the GPU passes,
    the CPU copies and whether the CPU converts colours. A path that fails is
    logged and sent as an `E` message, and the next picture goes the next
    way under a new greeting. Stamps, crop, scale, key pictures, sound and
    layers are unchanged.
31. `0031-live-video-iosurface.patch` — on macOS the render thread blits the
    cropped, scaled frame straight into a BGRA IOSurface from a CoreVideo pool
    that hands out only surfaces nobody holds, and VideoToolbox takes the
    CVPixelBuffer as it is (a GL fence, waited on the render thread on a later
    frame, says when it is drawn). The greeting's path is `iosurface`. Which
    copies each system's encoder adds is one function, `WithEncoder`.
32. `0032-live-video-d3d11.patch` — on Windows with ANGLE the render thread
    blits into a shared BGRA D3D11 texture through an EGLImage, one texture a
    slot. The Media Foundation encoder opens it on its own video device and
    the GPU's video processor makes NV12: into the encoder's textures for a
    hardware encoder that says it takes them (`MF_SA_D3D11_AWARE`; it gets
    the device manager before its media types), or into one texture read back
    for a software encoder. The greeting's path is `d3d11`. When the textures
    fail, the cause is logged and sent as an `E` message and the stream goes
    on with a new encoder that takes BGRA in memory.
33. `0033-machine-learning-off.patch` — Firefox's machine-learning and AI
    features are off and locked in the browser's defaults (`firefox.js`), on
    every system: the inference engine (`browser.ml.enable`), and each
    feature's own switch and AI control, blocked the way the AIControls
    policy blocks them: smart tab groups, address-bar ML suggestions and
    semantic history, link previews, the chatbot sidebar and Smart Window,
    PDF alt text, form-autofill ML and the extensions' ML API. Nothing
    downloads or runs a model, and no web API changes. Translations stay:
    they fetch a language model only when someone asks for a translation.
    The engine is built without ONNX Runtime (`mozconfig`), and the
    packaging drops libmozinference, which only the local-model backend
    loads.

Keep each patch limited to one engine concern. This repository does not replay
or depend on another browser fork's patch stack. `make check-patches` must replay
all thirty-three patches to tree `cc5481613e6b23264d3f5861a327b866900af660` before
publication. Patch files are MPL-2.0; modified Firefox files retain upstream
license headers.
