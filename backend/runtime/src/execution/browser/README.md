# Runtime browser

Each owner/profile gets a persistent AgentFox profile. AgentFox is a patched
Firefox 152 (the engine, built from ../../../../agentfox/engine) driven over
WebDriver BiDi on a pipe by its Rust control plane. The daemon runs the control
plane as the session's protocol helper, `agentfox embed`, which speaks JSON
lines on its stdin and stdout and launches the engine with the same prefs it
uses everywhere. There is no TCP listener and no remote-debugging port.

The engine runs as a normal headful Wayland browser inside a private cage
compositor with the headless wlroots backend, so it never touches the user's
desktop. cage renders with GLES2 on the GPU render node when one exists,
otherwise with pixman. Firefox's own headless mode is never used.

## Live picture and sound

AgentFox is its own streamer. Engine patch 0023 captures the window after
WebRender composites it, only when something changed, encodes it as H.264
through Firefox's FFmpeg loader in the parent process, and sends it to the
daemon over a private Unix socket (AGENTFOX_VIDEO_SOCKET). It encodes with
h264_vaapi on the GPU render node, and with OpenH264 when VA-API is missing or
fails (Media Foundation on Windows, VideoToolbox on macOS). Its greeting names
the encoder, whether it is hardware, and how pictures reach it (patches
0030-0032: dmabuf, iosurface, d3d11 or readback, with the GPU passes and CPU
copies); the daemon logs that once per stream and whenever it changes, and
passes it to viewers with the decoder configuration. display.rs passes
LIBVA_DRIVERS_PATH and LIBVA_DRIVER_NAME on to the engine; without a setting of
the daemon's own, libva looks in every distribution's driver folder (Debian and
Ubuntu, Fedora, Arch, NixOS). Content
processes never see the capture. The daemon only relays: screen.rs crops the
stream to the page, asks for key pictures and frame rate, and forwards each
part to viewers on the session stream. The display is sized over cage's own
socket (wlroots output management, in kanto-browser-input) to the viewer's page
size plus the window's own toolbars, so the page keeps the asked size. Pictures are marked hidden while the page changes size or tab,
until the helper reports the page fills its area and has painted.

The engine makes its own sound stream on every system. host.rs starts it with
AGENTFOX_AUDIO_SINK=1, and engine patch 0029 then opens no sound device: its
own cubeb backend pulls every playing stream at its normal rate, mixes them
into 48 kHz stereo and sends 10 ms chunks (`U` messages, stamped with the
picture clock) on the picture socket. screen.rs regroups them into 20 ms
chunks for viewers. Web plays the sound with WebAudio; the Linux desktop app
plays it on the desktop's own PulseAudio (or PipeWire) server.

Viewers get live pictures while they hold an input-only WebRTC peer owned by
the daemon (webrtc.rs); its data channel carries pointer and key input under
the viewer's input lease. Web and the Linux desktop app both use it. Without a
peer, the helper sends periodic still pictures instead.

## Live input

A viewer's input does not go through the helper or WebDriver BiDi.
kanto-browser-input (backend/browser-input) connects to the session's cage
socket and drives the display's own wlroots virtual pointer and virtual
keyboard, the way a VNC server does, so Firefox gets ordinary OS input:
absolute pointer motion over the window, buttons, wheel notches as discrete
steps, touchpad pans with an end, and keys through one US keymap with their
modifiers. Events go out in order without waiting for answers; only
consecutive moves are merged. Whatever a viewer holds is let go when its lease
or connection ends. Agent actions still go through BiDi. On Windows and macOS
there is no live input yet.

## Agent tool

Agent operations map to AgentFox commands. Snapshots list links, buttons and
fields as @eN refs; click and fill take a ref or a CSS selector. Downloads and
file choosers go through the engine's own handling.

## Packaging

The browser ships inside the daemon package as `browser/`, next to
`kanto-daemon`, and the daemon finds it from its own path.
`scripts/package-browser.sh` lays it out from `agentfox/compat`, built for
glibc 2.31. On Linux it holds `agentfox` (the control plane), `engine/` (the
AgentFox engine), `cage`, `lib/` and the data its libraries need under
`share/`. Every program uses the standard loader and its own folders, so the
package runs on any glibc 2.31 or newer system with only the OS and the GPU
driver beside it. A library the GPU driver loads too (libstdc++, libdrm and the
like) sits in `lib/newer-wins/`, which no search path names. Each session gets a
private directory with a link per such library to the newer of the package's
copy and the system's (kanto-platform's newer_wins), its fontconfig and
gdk-pixbuf settings with the package's path filled in, and the environment
`share/environment` lists, with `LD_LIBRARY_PATH` set to those links. A
computer with no EGL, GLES or gbm of its own (no Mesa, no GPU driver) gets the
package's software GL instead: libglvnd, Mesa's EGL and gbm and its llvmpipe
renderer from `lib/fallback/`, the settings in `share/fallback/environment`,
and cage drawing with pixman (kanto-platform's software_gl). A system copy
always wins, whatever its version. On
Windows it is `browser\agentfox.exe` and `browser\engine\agentfox.exe`; on macOS
`browser/agentfox` and `browser/AgentFox.app`. For development,
KANTO_BROWSER_AGENTFOX and KANTO_BROWSER_ENGINE name a browser instead (cage
then comes from PATH). Runtime startup never downloads browser software.

Before releasing a daemon package, run
`bash scripts/check-browser-package.sh PACKAGE OUTPUT --input KANTO_BROWSER_INPUT`
from kanto/ on a Linux host. It opens real sites in the packaged browser the way
the daemon does, drives it through the display's own pointer and keyboard, and
measures the live stream's frame rate and wheel- and key-to-picture latency;
`--fingerprint` adds the public fingerprinting pages and `--stock DIR` compares
them with stock Firefox. It also repeats the wheel test at 120 Hz to show whether the
first moved picture waits on the display's refresh.

Then run the end-to-end latency check, which measures what a person waits for:
`python3 scripts/tests/browser_latency_check.py PACKAGE kanto-browser-latency OUTPUT --ffmpeg FFMPEG`.
It starts the packaged daemon with `KANTO_BROWSER_INPUT_TRACE` set. Then
`frontends/native/browser-latency`, a viewer built from the apps' own client code, sends
input over the live data channel and times each input until the first decoded picture
shows it. It covers every input kind, the same inputs under load with no waits between
them, sound and its sync with the picture, and Wikipedia, YouTube and CNN. Per-stage
times come from the daemon's trace file, the fixture page's own event and paint times, and
the capture, encode and relay times that travel with each picture. The trace file also
keeps every wheel event as the daemon received it, to compare what the web viewer and the
desktop app send for the same wheel or touchpad. Its budgets fail the
release. To run the tool against a running daemon directly, use
`kanto-browser-latency --out DIR [--trace FILE]`.
