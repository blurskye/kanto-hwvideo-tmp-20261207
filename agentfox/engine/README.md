# AgentFox Engine

AgentFox Engine is an ordered patch series over the official Mozilla Firefox
152.0.4 source release. The repository does not vendor Firefox source, object
files, or browser archives.

The resulting browser defaults to WebDriver BiDi over inherited file
descriptors 3 and 4 and adds narrowly scoped bounded browser capabilities. Pipe
mode opens no WebDriver, Marionette, DevTools, or AgentFox TCP listener. The
standard Firefox loopback WebDriver BiDi listener remains available explicitly
with `--remote-debugging-port` for interoperable automation clients.

## Replay the patches

```bash
make prepare
make check-patches
```

`make prepare` performs four steps:

1. verify the archive against the pinned SHA-512 from `source.mk`, downloading
   once if absent or replacing a corrupt cached copy;
2. preflight the patch series against an existing same-version Git baseline;
3. extract a candidate tree and replay every `patches/*.patch` in basename order;
4. replace the previous source and objdir only after the candidate passes.

Patch application requires the complete series to pass in a temporary Git
index before it modifies the candidate. `make source` is the explicit reset to
an unpatched baseline; use `make prepare` to preserve an existing tree on a
patch replay failure.

`make check-patches` is non-destructive. It replays the complete series against
the source baseline in a temporary index and requires the exact tree recorded
in `source.mk`:

```text
29 patches -> d12d06fa8c97c4fdfedf8e5a9324d49c095f6df6
```

This makes reviewing, rebasing, and bisecting AgentFox changes independent of a
prebuilt browser archive.

## Build

Use Mozilla's conventional host toolchain bootstrap, then build normally:

```bash
scripts/build.sh bootstrap
make build
```

For incremental checks and selected targets:

```bash
scripts/build.sh configure
scripts/build.sh check
scripts/build.sh build remote/pipe
```

For the pinned Nix toolchain, submit a complete build from the repository root:

```bash
scripts/builder.sh engine --commit-cache \
  --artifact engine/dist/agentfox-engine-linux-x86_64.tar.zst \
  -- engine/scripts/builder-engine.sh
```

The job verifies source and patch replay, builds, and tests both the object-dir
binary and packaged runtime. It also runs the one-file launcher fixture.
On the builder the source tree, objdir, and downloads are stored under
`target/agentfox-engine`, outside the server-side rsync. Matching source inputs
and a configured objdir permit reuse; changes to the Nix toolchain or configure
flags force reconfiguration without replacing the source. Packaging audits
`config.status` and the packaged ELFs for bundled NSS, NSPR, ICU, and codecs.
GTK and platform libraries still come from Nix. The audit does not establish
binary or network equivalence to Mozilla's release builds.

Fetch and extract the development artifact on a compatible NixOS host:

```bash
out="$HOME/dev/agentfox-artifacts/engine"
mkdir -p "$out"
builder fetch JOB_ID "$out"
tar --zstd -xf "$out/engine/dist/agentfox-engine-linux-x86_64.tar.zst" -C "$out"
mapfile -t runtime_roots < "$out/agentfox/closure.txt"
nix-store --realise "${runtime_roots[@]}"
"$out/agentfox/agentfox" --version
```

This is a **headless-first NixOS development artifact**, not a portable runtime.
`closure.txt` lists the store roots referenced by the packaged ELF search paths,
interpreter, and absolute dependencies; Nix realizes their transitive closures
using the configured substituters. If a root is unavailable, use the matching
`nix develop .#engine` environment. Headed GL, audio, and VA-API also need the
host's graphics drivers, audio services, and driver paths; those dynamically
loaded components are not described by `closure.txt`.

The final executable is normally available at:

```text
source/objdir/dist/bin/agentfox
```

The executable and GTK remoting name are `agentfox`; application, vendor, and
UI names are `AgentFox`. After extracting the engine to its final location,
install the launcher and icon with:

```bash
python3 "$out/agentfox/share/agentfox/install-desktop.py" "$out/agentfox"
```

This fills the desktop template with the absolute engine path, independent of
`PATH` or the Rust CLI. Rerun it if you move the extracted engine. Mozilla
attribution and separately branded Mozilla services retain their names. The
Linux web user-agent keeps its Firefox compatibility token.

Changing the vendor changes Firefox's implicit profile location. For existing
profiles, continue to pass their directories with `--profile`; the browser
does not move or rewrite profile files. Reconfigure and rebuild older object
directories after applying branding changes.

Public Linux releases use Mozilla's conventional Ubuntu build environment and
Mozilla's Linux compatibility sysroot, not a Nix runtime closure. `mach package`
creates the AgentFox runtime directory and
`scripts/package-onefile.sh` appends that directory to a static
`x86_64-unknown-linux-musl` launcher. Users receive one executable; on first
launch it atomically expands the versioned runtime under
`$XDG_CACHE_HOME/agentfox-engine` (or `~/.cache/agentfox-engine`) and then
forwards every argument and exit status to the embedded `agentfox/agentfox`. The outer launcher is
static; Firefox itself remains dynamically linked and expects the usual Linux
Firefox runtime libraries (glibc, GTK 3, D-Bus GLib, ALSA, and X11-XCB). Nix
remains an optional local development toolchain only.

## Test

```bash
scripts/build.sh check
scripts/build.sh smoke
node tests/branding-smoke.mjs source/objdir/dist/bin/agentfox
node tests/capture-emulation-smoke.mjs source/objdir/dist/bin/agentfox
node tests/frame-dialog-smoke.mjs source/objdir/dist/bin/agentfox
node tests/html5-drop-smoke.mjs source/objdir/dist/bin/agentfox
node tests/resource-control-smoke.mjs source/objdir/dist/bin/agentfox
node tests/native-realm-parity-smoke.mjs source/objdir/dist/bin/agentfox
node tests/stealth-tells-smoke.mjs source/objdir/dist/bin/agentfox
node tests/native-worker-parity-smoke.mjs source/objdir/dist/bin/agentfox
node tests/live-stream-control-smoke.mjs source/objdir/dist/bin/agentfox
node tests/notification-events-smoke.mjs source/objdir/dist/bin/agentfox
AGENTFOX_DEBUG_ACCESS=1 \
  node tests/forensic-debug-smoke.mjs source/objdir/dist/bin/agentfox
AGENTFOX_STRESS_TABS=128 AGENTFOX_STRESS_ROUNDS=3 \
  node tests/tab-workload-stress.mjs source/objdir/dist/bin/agentfox
```

The direct tests speak NUL-delimited JSON through inherited FD 3/4. They do not
need AgentFox's Rust daemon or a browser debugging port. External WebDriver BiDi
clients may instead launch the engine with `--remote-debugging-port 0`; Firefox
prints the selected loopback endpoint and accepts WebSocket connections at its
`/session` path.

## Windows and macOS runners

`.github/workflows/agentfox-engine.yml` builds this same engine on GitHub's
Windows and macOS runners: the pinned source, every patch checked against
`AGENTFOX_PATCH_TREE`, Mozilla's own bootstrap in place of the builder's Nix
toolchain, then `scripts/runner-layer-smoke.sh` (the layer stream of patch
0025 to a stand-in relay) and the headless stealth smoke. Patch 0025 is the same
code on every OS: it hooks WebRender's software compositor, which wraps the
platform compositor everywhere. The Linux builder runs the same layer smoke inside
`tests/streaming-smokes.sh` first. The workflow runs by hand only until its first
runs pass.

Configure with `MOZCONFIG` set to the absolute path of `mozconfig.windows` or
`mozconfig.macos`. Each one reads the shared `mozconfig` and adds
`--enable-bootstrap` and `--with-ccache=sccache`; Windows also adds
`--disable-launcher-process`, so the browser the host starts is the one that
holds its pipes and picture socket. macOS needs the MacOSX 26.4 SDK or newer:
from Xcode, or fetched by the bootstrap.

`scripts/build.sh` serves all three systems: `build` and `package` also build
the adblock library with the engine's own cargo and Rust target and put it
beside the program, where patch 0015 loads it from `GreBinD`
(`agentfox_adblock.dll` on Windows, `libagentfox_adblock.dylib` in the app
bundle's `Contents/MacOS` on macOS). Only the staged package
(`objdir/dist/agentfox`) has it, so ship that tree, not `mach package`'s zip or
dmg.

Known before the first run:

- The X11 input half of the stealth smoke and the cage display are Linux-only;
  runners use the OS's own desktop session.
- A full Firefox build may not fit a standard runner's 6 hours or disk; larger
  runners are the fallback.

## Patch policy

Patches are numbered and concern-sized. Standard Firefox BiDi is used wherever
it already exposes the required behavior; vendor methods are reserved for
missing browser-level capabilities.

| Patch | Concern |
| --- | --- |
| `0001` | inherited-FD BiDi transport |
| `0002` | native no-debugger window evaluation |
| `0003` | tab freeze, thaw, discard, and restore |
| `0004` | dedicated, nested, shared, and service-worker realms |
| `0005` | trusted standard-WebDriver HTML5 drop completion |
| `0006` | opt-in UA-widget shadow serialization |
| `0007` | bounded clipboard, permission, data, and download access |
| `0008` | deep worker, accessibility, and stream metadata |
| `0009` | existing WebSocket and EventSource controls |
| `0010` | explicit environment-gated forensic debugging |
| `0011` | page and service-worker notification lifecycle events |
| `0012` | explicit Web Push connection opt-in for automated sessions |
| `0013` | AgentFox executable, application identity, and UI brand strings |
| `0014` | AgentFox desktop artwork, vendor, and product labels |
| `0015` | opt-in native AgentFox Shields |
| `0016` | allowlisted unattended-chrome and control preferences over the pipe |
| `0017` | public listener status independent of private pipes |
| `0018` | zero click count on WebDriver pointer movement |
| `0019` | native content focus on explicit pipe activation |
| `0020` | parent input dispatch, 125 Hz mouse samples and native wheel/pan in pipe mode |
| `0021` | pipe `browser.close` answers before any window closes |
| `0022` | tab view state, tab mute, and single native wheel/pan samples |
| `0023` | live H.264 picture of the window on a local socket |
| `0024` | scroll state with every picture and wheel answers |
| `0025` | WebRender tiles and layers for a host compositor |
| `0026` | picture socket and encoders on Windows and macOS |
| `0027` | embedded, never-seen window on Windows and macOS |
| `0028` | host input dispatched as widget events of the embedded window |
| `0029` | a sound sink that sends the page's sound to the host |

See [`patches/README.md`](patches/README.md) and
[`docs/architecture.md`](docs/architecture.md) for the protocol boundaries.

## Non-goals

AgentFox Engine does not patch page APIs to spoof another operating system. It
does not include Playwright, Juggler, Node.js, geckodriver, or Marionette. It
does not claim anonymity, CAPTCHA bypass, universal bot-detection avoidance,
packet-level shaping without privileges, arbitrary lexical-closure recovery,
worker forensic debugging, or WebGPU support.

## Updating Firefox

1. update `FIREFOX_VERSION`, URL, and SHA-512 in `source.mk`;
2. run `make source`;
3. rebase each patch in order, keeping concerns separate;
4. update `AGENTFOX_PATCH_TREE` only after reviewing the complete diff;
5. run `make check-patches`, build checks, and all direct smoke suites.

Never weaken `apply-patches.sh` to accept fuzzy or partially applied patches.
A failed replay is an upgrade task, not a condition to hide.

## License

AgentFox Engine patches are MPL-2.0. Patched Firefox files retain their upstream
licenses. No Mozilla trademark rights are granted.
