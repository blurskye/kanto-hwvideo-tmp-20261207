#!/usr/bin/env python3
"""Release check for browser latency as a person meets it.

Starts the packaged daemon on a private data directory with input tracing on, makes the
sound-and-picture sync video, and runs kanto-browser-latency against it: input sent over
the live data channel, through the daemon and the display's pointer and keyboard into the
engine, back as video the tool decodes. The tool writes report.txt and report.json to the
output directory and fails when a budget fails.

With --app, the checks time the desktop app instead: it runs in a private headless cage
on this machine's GPU, signed in to a loopback provider so it opens at a chat, and the tool
puts its input into the app's display and times each answer to when the app drew it.

With --web, the checks time the Kanto web viewer the same way: a Chromium of the check's
own (never a person's browser) in a private headless cage, with a private debugging port,
signed in by a small Playwright driver that also passes the viewer's latency trace on to
the tool and says whether WebCodecs offers a hardware decoder.

With --phone-bridge, the tool's own viewer is the client: the same kanto-live pipeline the
phone bridge runs, on this machine, labelled as such.

Each run also reports what the daemon's tree (the engine's parent and content processes,
the input helper), the client and the tool used of the CPU while each load went.

The app's and the viewer's displays are sized with the input tool (--injector), the way the
daemon sizes the browser's.

Usage: browser_latency_check.py DAEMON-PACKAGE TOOL OUTPUT [--ffmpeg FFMPEG]
       [--label LABEL] [--no-sites]
       [--app APP --cage CAGE --injector INPUT-TOOL [--app-size WxH]
        [--app-library-path PATH] [--app-area X,Y,W,H,WW,WH]]
       [--web --chromium CHROMIUM --playwright PLAYWRIGHT-DIR --cage CAGE --injector INPUT-TOOL
        [--web-size WxH] [--web-software]]
       [--phone-bridge] [--tool-library-path PATH] [--typing-only]

--typing-only runs just the typing check: "é ñ ж 日本 ü" into the fixture's field through
live input and through the agent's type action. It needs no GPU and no --ffmpeg.
"""
import argparse
import http.cookiejar
import json
import os
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

# The browser's own engine and helpers, when the caller points the daemon at them.
KEEP = {"KANTO_BROWSER_AGENTFOX", "KANTO_BROWSER_ENGINE", "KANTO_BROWSER_LAYERS"}


def resize_display(injector, display_dir, width, height, log):
    """Sets a headless cage's output to WIDTH x HEIGHT at 60 Hz through the input tool, as the
    daemon sizes the browser's display. False when the display kept its size."""
    line = json.dumps({"resize": {"output": "HEADLESS-1", "width": int(width),
                                  "height": int(height), "scale": 1, "refreshHz": 60}})
    try:
        done = subprocess.run([str(injector), str(display_dir)], input=line + "\n", text=True,
                              capture_output=True, timeout=20)
    except subprocess.TimeoutExpired:
        return False
    log.write(done.stderr)
    answer = done.stdout.splitlines()[:1]
    try:
        return bool(answer and json.loads(answer[0]).get("ok"))
    except json.JSONDecodeError:
        return False


def free_port():
    with socket.socket(socket.AF_INET) as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def sync_video(ffmpeg, path):
    """Twelve seconds of black that flashes white with a 1 kHz beep for 0.1 s each second."""
    subprocess.run(
        [ffmpeg, "-hide_banner", "-loglevel", "error", "-y",
         "-f", "lavfi", "-i", "color=c=black:s=640x360:r=30:d=12",
         "-f", "lavfi", "-i", "aevalsrc='if(lt(mod(t,1),0.1),0.6*sin(2*PI*1000*t),0)':s=48000:d=12",
         "-vf", "drawbox=x=0:y=0:w=iw:h=ih:color=white:t=fill:enable='lt(mod(t,1),0.1)'",
         "-c:v", "libvpx", "-b:v", "1M", "-c:a", "libopus", "-shortest", str(path)],
        check=True, timeout=120,
    )


def loop_video(ffmpeg, path):
    """Ten seconds of a moving test picture for the long page's video, which loops it."""
    subprocess.run(
        [ffmpeg, "-hide_banner", "-loglevel", "error", "-y",
         "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=10",
         "-c:v", "libvpx", "-b:v", "2M", "-an", str(path)],
        check=True, timeout=120,
    )


def start_daemon(package, state, env, log, password=None):
    daemon = subprocess.Popen([str(package / "kanto-daemon"), "--managed-daemon"],
                              cwd=state, env=env, stdout=log, stderr=log, start_new_session=True)
    origin = f"http://localhost:{env['KANTO_DAEMON_PORT']}"
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
                                         urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
    headers = {"Content-Type": "application/json", "Origin": origin}

    def post(path, data):
        request = urllib.request.Request(origin + path, json.dumps(data).encode(), headers, method="POST")
        with opener.open(request, timeout=10) as response:
            return json.load(response)

    token = Path(env["KANTO_DATA_DIR"]) / "initialization-token"
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        if daemon.poll() is not None:
            raise RuntimeError("the daemon exited during startup")
        if token.is_file():
            try:
                post("/api/auth/status", {})
                break
            except (urllib.error.URLError, TimeoutError):
                pass
        time.sleep(0.2)
    else:
        raise RuntimeError("the daemon did not become ready")
    post("/api/provider/setup/complete", {"request": {
        "initialization_token": token.read_text().strip(),
        "username": "latency", "password": password or secrets.token_urlsafe(24)}})
    binding = post("/api/auth/status", {})["binding"]
    headers.update({"x-kanto-runtime": binding["runtime_id"],
                    "x-kanto-principal": binding["principal_id"],
                    "x-kanto-session": binding["session_id"]})
    return daemon, post


def start_app(args, package, state, env, output):
    """The desktop app in a headless cage of its own, sized so its browser panel is about
    as wide as the fixture page. Returns the cage, its display directory and the trace."""
    run = state / "app-run"
    run.mkdir(mode=0o700)
    (state / "config/kanto").mkdir(mode=0o700, parents=True, exist_ok=True)
    (state / "config/kanto/desktop-settings.json").write_text(json.dumps({"setup_seen": True}))
    trace = state / "app-trace.jsonl"
    app_env = {key: value for key, value in env.items()
               if key not in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS",
                              "KANTO_BROWSER_INPUT_TRACE")}
    app_env.update({
        "XDG_RUNTIME_DIR": str(run),
        "WLR_BACKENDS": "headless",
        "WLR_LIBINPUT_NO_DEVICES": "1",
        "WLR_RENDERER": "gles2",
        "KANTO_DAEMON_EXE": str(package / "kanto-daemon"),
        "KANTO_BROWSER_APP_TRACE": str(trace),
    })
    if args.app_library_path:
        app_env["LD_LIBRARY_PATH"] = args.app_library_path
    log = (output / "app.log").open("w")
    cage = subprocess.Popen([str(args.cage), "--", str(args.app)], env=app_env, stdout=log,
                            stderr=log, start_new_session=True)
    deadline = time.monotonic() + 30
    display = None
    while time.monotonic() < deadline and display is None:
        if cage.poll() is not None:
            raise RuntimeError("the app's cage exited during startup")
        display = next((path.name for path in run.glob("wayland-*")
                        if not path.name.endswith(".lock")), None)
        time.sleep(0.05)
    if display is None:
        raise RuntimeError("the app's cage made no display")
    if not resize_display(args.injector, run, *args.app_size.split("x"), log):
        print("The app's display kept its first size.", flush=True)
    # The app connects, lays out its window and opens its first chat.
    time.sleep(10)
    if cage.poll() is not None:
        raise RuntimeError("the app exited during startup")
    return cage, run, trace


# Drives the Kanto web viewer in the check's own Chromium: signs in, writes what WebCodecs
# offers, then passes the viewer's latency trace (globalThis.__kantoLiveTrace, wall-clock
# microseconds) and where the browser page shows on to the trace file until told "done".
WEB_DRIVER = r"""
import {createRequire} from 'node:module';
import {createInterface} from 'node:readline';
import {appendFileSync, writeFileSync} from 'node:fs';
const [modulePath, endpoint, origin, user, password, tracePath, out] = process.argv.slice(2);
const {chromium} = createRequire(import.meta.url)(modulePath);
const log = (...a) => console.error(...a);
const write = entry => appendFileSync(tracePath, JSON.stringify(entry) + '\n');
writeFileSync(tracePath, JSON.stringify({clock: 'wall'}) + '\n');
const browser = await chromium.connectOverCDP(endpoint);
const context = browser.contexts()[0];
// Before any of the viewer's own code runs: it notes its inputs and pictures here.
await context.addInitScript(() => { globalThis.__kantoLiveTrace = []; });
const page = context.pages()[0] ?? await context.newPage();
const shot = name => page.screenshot({path: out + '/web-' + name + '.png'}).catch(e => log('shot', e.message));
// WebCodecs does not say which decoder it runs; whether it offers one on the hardware
// for the stream's codecs is the best sign there is.
const webcodecs = () => page.evaluate(async () => {
  if (typeof VideoDecoder === 'undefined') {
    return {name: 'webcodecs', hardware: null, detail: 'VideoDecoder is missing'};
  }
  const ask = async (codec, hardwareAcceleration) => {
    try {
      const answer = await VideoDecoder.isConfigSupported(
        {codec, codedWidth: 1280, codedHeight: 800, hardwareAcceleration, optimizeForLatency: true});
      return answer.supported === true;
    } catch (e) {
      return null;
    }
  };
  const said = [];
  let hardware = false, known = true;
  for (const codec of ['avc1.42E01F', 'avc1.4D401F', 'avc1.64001F']) {
    const hw = await ask(codec, 'prefer-hardware');
    const sw = await ask(codec, 'prefer-software');
    said.push(codec + ' prefer-hardware ' + hw + ', prefer-software ' + sw);
    if (hw === null) known = false; else if (hw) hardware = true;
  }
  const likely = !known ? 'cannot tell' : hardware ? 'hardware likely' : 'hardware unlikely';
  return {name: 'webcodecs', hardware: null, detail: likely + ' (isConfigSupported: ' + said.join('; ') + ')'};
});
try {
  await page.goto(origin, {waitUntil: 'networkidle', timeout: 90000});
  await page.getByLabel('Username', {exact: true}).fill(user, {timeout: 60000});
  await page.getByLabel('Password', {exact: true}).fill(password);
  await page.getByRole('button', {name: 'Sign in', exact: true}).click();
  await page.getByRole('button', {name: 'Settings', exact: true}).waitFor({timeout: 60000});
  await page.waitForTimeout(1500);
  await shot('signed-in');
  write({decoder: await webcodecs()});
  console.log(JSON.stringify({ready: true}));
} catch (e) {
  log('driver failed:', e.message);
  await shot('failed');
  console.log(JSON.stringify({error: e.message}));
  process.exit(1);
}
let done = false;
const lines = createInterface({input: process.stdin});
lines.on('line', line => { if (line.trim() === 'done') done = true; });
lines.on('close', () => { done = true; });
let placed = '';
while (!done) {
  try {
    const got = await page.evaluate(() => {
      const trace = globalThis.__kantoLiveTrace;
      const entries = Array.isArray(trace) ? trace.splice(0) : [];
      const area = document.querySelector('[aria-label="Browser page"]');
      const box = area ? area.getBoundingClientRect() : null;
      return {
        entries,
        box: box && {x: box.x, y: box.y, width: box.width, height: box.height},
        view: {width: innerWidth, height: innerHeight, outerWidth, outerHeight, dpr: devicePixelRatio},
      };
    });
    for (const entry of got.entries) write(entry);
    if (got.box && got.box.width > 0 && got.box.height > 0) {
      // Device pixels of the window; the page sits under any browser bars there are.
      const v = got.view;
      const left = v.outerWidth - v.width, top = v.outerHeight - v.height;
      const area = {
        x: Math.round((got.box.x + left) * v.dpr), y: Math.round((got.box.y + top) * v.dpr),
        width: Math.round(got.box.width * v.dpr), height: Math.round(got.box.height * v.dpr),
        windowWidth: Math.round(v.outerWidth * v.dpr), windowHeight: Math.round(v.outerHeight * v.dpr),
      };
      if (JSON.stringify(area) !== placed) {
        placed = JSON.stringify(area);
        write({area});
      }
    }
  } catch (e) {
    log('poll', e.message);
  }
  await new Promise(resolve => setTimeout(resolve, 100));
}
await shot('after');
process.exit(0);
"""


def start_web(args, state, env, output, origin, password):
    """The Kanto web viewer in a Chromium of this check's own, in a headless cage of its own
    on a private debugging port, signed in. Returns the cage, its display directory, the
    trace the driver writes, and the driver."""
    run = state / "web-run"
    run.mkdir(mode=0o700)
    width, height = args.web_size.split("x")
    profile = state / "chromium-profile"
    # No password bubble over the page after signing in.
    (profile / "Default").mkdir(parents=True)
    (profile / "Default/Preferences").write_text(json.dumps({
        "credentials_enable_service": False, "profile": {"password_manager_enabled": False}}))
    web_env = {key: value for key, value in env.items()
               if key not in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS",
                              "KANTO_BROWSER_INPUT_TRACE")}
    web_env.update({
        "XDG_RUNTIME_DIR": str(run),
        "WLR_BACKENDS": "headless",
        "WLR_LIBINPUT_NO_DEVICES": "1",
        "WLR_RENDERER": "pixman" if args.web_software else "gles2",
    })
    cdp = free_port()
    flags = [
        "--ozone-platform=wayland", f"--user-data-dir={profile}", "--no-first-run",
        "--no-default-browser-check", "--disable-extensions", "--password-store=basic",
        "--disable-background-networking", "--disable-component-update",
        "--remote-debugging-address=127.0.0.1", f"--remote-debugging-port={cdp}", "--kiosk",
    ]
    if args.web_software:
        flags.append("--disable-gpu")
    else:
        # Decode on the video hardware where Chromium can (VA-API on Linux).
        flags += ["--ignore-gpu-blocklist",
                  "--enable-features=AcceleratedVideoDecodeLinuxGL,"
                  "AcceleratedVideoDecodeLinuxZeroCopyGL,VaapiIgnoreDriverChecks"]
    log = (output / "chromium.log").open("w")
    cage = subprocess.Popen([str(args.cage), "--", str(args.chromium), *flags, "about:blank"],
                            env=web_env, stdout=log, stderr=log, start_new_session=True)
    display = None
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline and display is None:
        if cage.poll() is not None:
            raise RuntimeError("Chromium's cage exited during startup")
        display = next((path.name for path in run.glob("wayland-*")
                        if not path.name.endswith(".lock")), None)
        time.sleep(0.05)
    if display is None:
        stop(cage)
        raise RuntimeError("Chromium's cage made no display")
    if not resize_display(args.injector, run, width, height, log):
        print("Chromium's display kept its first size.", flush=True)
    endpoint = f"http://127.0.0.1:{cdp}"
    deadline = time.monotonic() + 30
    while True:
        try:
            urllib.request.urlopen(endpoint + "/json/version", timeout=2).read()
            break
        except (urllib.error.URLError, OSError):
            if time.monotonic() > deadline:
                stop(cage)
                raise RuntimeError("Chromium's debugging port never answered")
            time.sleep(0.1)
    script = state / "web-driver.mjs"
    script.write_text(WEB_DRIVER)
    trace = state / "web-trace.jsonl"
    driver = subprocess.Popen(
        ["node", str(script), str(args.playwright), endpoint, origin, "latency", password,
         str(trace), str(output)],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=(output / "web-driver.log").open("w"),
        text=True, start_new_session=True)
    answer = json.loads(driver.stdout.readline() or "{}")
    if not answer.get("ready"):
        stop(driver)
        stop(cage)
        raise RuntimeError(f"the web viewer did not sign in: {answer.get('error', 'no answer')}")
    return cage, run, trace, driver


def finish_driver(driver):
    """Tells the web driver to stop passing the trace on, so it takes its last picture."""
    try:
        driver.stdin.write("done\n")
        driver.stdin.flush()
        driver.wait(timeout=30)
    except (OSError, ValueError, subprocess.TimeoutExpired):
        pass


def stop(process):
    if process.poll() is not None:
        return
    try:
        os.killpg(process.pid, signal.SIGTERM)
        process.wait(timeout=30)
    except (ProcessLookupError, subprocess.TimeoutExpired):
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("package", type=Path)
    parser.add_argument("tool", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--ffmpeg")
    parser.add_argument("--label", default="builder")
    parser.add_argument("--no-sites", action="store_true")
    parser.add_argument("--app", type=Path)
    parser.add_argument("--cage", type=Path)
    parser.add_argument("--injector", type=Path)
    parser.add_argument("--app-size", default="2700x960")
    parser.add_argument("--app-library-path")
    parser.add_argument("--app-area")
    parser.add_argument("--web", action="store_true")
    parser.add_argument("--chromium", type=Path)
    parser.add_argument("--playwright", type=Path)
    parser.add_argument("--web-size", default="2700x960")
    parser.add_argument("--web-software", action="store_true")
    parser.add_argument("--phone-bridge", action="store_true")
    parser.add_argument("--tool-library-path")
    parser.add_argument("--typing-only", action="store_true")
    args = parser.parse_args()
    if sum(map(bool, (args.app, args.web, args.phone_bridge))) > 1:
        parser.error("--app, --web and --phone-bridge are different clients; pick one")
    if args.app and not (args.cage and args.injector):
        parser.error("--app needs --cage and --injector")
    if args.web and not (args.chromium and args.playwright and args.cage and args.injector):
        parser.error("--web needs --chromium, --playwright, --cage and --injector")
    package, tool, output = args.package.resolve(), args.tool.resolve(), args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    # Short: the daemon's sockets live under it.
    state = Path(tempfile.mkdtemp(prefix="kl-", dir="/tmp"))
    try:
        for name in ("home", "config", "data-home", "state", "cache", "run"):
            (state / name).mkdir(mode=0o700)
        trace = state / "input-trace.jsonl"
        env = {key: value for key, value in os.environ.items()
               if not key.startswith("KANTO_") or key in KEEP}
        env.update({
            "HOME": str(state / "home"),
            "XDG_CONFIG_HOME": str(state / "config"),
            "XDG_DATA_HOME": str(state / "data-home"),
            "XDG_STATE_HOME": str(state / "state"),
            "XDG_CACHE_HOME": str(state / "cache"),
            "XDG_RUNTIME_DIR": str(state / "run"),
            "KANTO_DATA_DIR": str(state / "data"),
            "KANTO_DAEMON_PORT": str(free_port()),
            "KANTO_BROWSER_INPUT_TRACE": str(trace),
        })
        origin = f"http://localhost:{env['KANTO_DAEMON_PORT']}"
        if args.web:
            # The web viewer signs in at the daemon's own origin.
            env["KANTO_PUBLIC_ORIGIN"] = origin
        client = "app" if args.app else "web" if args.web else (
            "phone-bridge" if args.phone_bridge else "viewer")
        command = [str(tool), "--out", str(output), "--trace", str(trace), "--label", args.label,
                   "--client", client]
        if args.typing_only:
            command += ["--only", "typing"]
        if args.ffmpeg and not args.typing_only:
            video = state / "sync.webm"
            try:
                sync_video(args.ffmpeg, video)
                command += ["--sync-video", str(video)]
            except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
                print(f"The sync video could not be made: {error}", flush=True)
            # The long page's video, playing while the page scrolls.
            looping = state / "loop.webm"
            try:
                loop_video(args.ffmpeg, looping)
                command += ["--loop-video", str(looping)]
            except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
                print(f"The loop video could not be made: {error}", flush=True)
        if args.no_sites:
            command.append("--no-sites")
        owned = []
        app_trace = None
        driver = None
        password = secrets.token_urlsafe(24)
        try:
            with (output / "daemon.log").open("w") as log:
                daemon, post = start_daemon(package, state, env, log, password)
                owned.append(daemon)
                # The engine, its content processes and the input helper are the daemon's
                # children, so its tree covers them.
                command += ["--cpu", f"daemon={daemon.pid}"]
                if args.app or args.web:
                    # A signed-in account: without one the app opens its setup, not a chat.
                    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
                    from tests.native_app_fixture import LoopbackReasoningProvider
                    provider = LoopbackReasoningProvider(name="Latency fixture").start()
                    owned.append(provider)
                    post("/api/provider/accounts/connect", {"request": {
                        "operation_id": "latency-provider", "expected_revision": None, "id": "",
                        "provider_id": "custom", "label": "Latency fixture",
                        "credential": provider.credential()}})
                if args.app:
                    cage, display, app_trace = start_app(args, package, state, env, output)
                    owned.append(cage)
                    command += ["--app-display", str(display), "--app-trace", str(app_trace),
                                "--injector", str(args.injector.resolve()),
                                "--cpu", f"app={cage.pid}"]
                    if args.app_area:
                        command += ["--app-area", args.app_area]
                if args.web:
                    cage, display, app_trace, driver = start_web(args, state, env, output,
                                                                 origin, password)
                    owned += [cage, driver]
                    command += ["--app-display", str(display), "--app-trace", str(app_trace),
                                "--injector", str(args.injector.resolve()),
                                "--cpu", f"web={cage.pid}"]
                # The tool decodes too (its pipeline is the phone bridge's), so it may need
                # the video libraries the daemon does not.
                tool_env = dict(env)
                if args.tool_library_path:
                    tool_env["LD_LIBRARY_PATH"] = args.tool_library_path
                try:
                    result = subprocess.run(command, env=tool_env, timeout=40 * 60)
                    code = result.returncode
                except subprocess.TimeoutExpired:
                    print("The latency check ran out of time.", flush=True)
                    code = 2
                if driver is not None:
                    finish_driver(driver)
        finally:
            for process in reversed(owned):
                if isinstance(process, subprocess.Popen):
                    stop(process)
                else:
                    process.stop()
        if trace.is_file():
            shutil.copyfile(trace, output / "input-trace.jsonl")
        if app_trace is not None and app_trace.is_file():
            shutil.copyfile(app_trace, output / ("web-trace.jsonl" if args.web else "app-trace.jsonl"))
        return code
    finally:
        shutil.rmtree(state, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
