#!/usr/bin/env python3
"""Open real sites in a packaged Kanto browser and measure its picture stream.

Runs the package's browser/ the way Kanto does, with the programs and environment
the package's own daemon names (`kanto-daemon --browser-runtime RUN`): a private
headless cage display on the GPU render node when there is one, `agentfox embed`
inside it, and the picture socket Kanto relays. Input goes through the display's
own pointer and keyboard with kanto-browser-input (--input), as Kanto sends a
viewer's input, and the same tool sizes the display.
Measures pictures per second while scrolling, the time from a wheel notch to the
first picture whose page moved and from a key to the first picture after it (and
their arrival at the relay), and how far the page follows touchpad pixels. With --fingerprint it also opens the fingerprint
playgrounds, and with --stock the same pages in stock Firefox under the same
display, saving screenshots and page text for comparison. With --layers the engine
sends the page as layers (engine patch 0025) instead of video, and the same numbers
are taken from its layer frames.

usage: browser_package_probe.py PACKAGE OUTPUT --input KANTO_BROWSER_INPUT [--layers] [--fingerprint] [--stock FIREFOX_DIR] [--grim GRIM]
"""
import argparse
import http.server
import json
import os
import queue
import shutil
import socket
import socketserver
import struct
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

FRAME_HEADER = 22
# A version 2 picture's scroll block: flags, nine f32 values and the i32 source rectangle.
SCROLL_BLOCK = 53
# A layer frame: kind, u64 counter, u64 captured, i32 crop[4], then the same scroll block.
LAYER_HEADER = 33
LAYER_KINDS = b"WGDXT"
VIEWPORT = (1280, 800)
PLAYGROUNDS = [
    ("creepjs", "https://abrahamjuliot.github.io/creepjs/"),
    ("fingerprint-playground", "https://demo.fingerprint.com/playground"),
    ("browserscan", "https://www.browserscan.net/"),
    ("pixelscan", "https://pixelscan.net/"),
    ("sannysoft", "https://bot.sannysoft.com/"),
]
SETTLE_SECONDS = 25


def greeting(body):
    """The engine's greeting (AppendHello in dom/media/platforms/AgentFoxFrame.h):
    u8 version, u8 flags, the encoder's name, then how pictures reach it: the path,
    u8 GPU passes, u8 CPU copies, u8 copy flags. Names are a u8 length and bytes;
    the layers greeting ends after its name."""
    result = {
        "version": body[1] if len(body) > 1 else 0,
        "hardware": len(body) > 2 and bool(body[2] & 1),
    }
    at = 3
    fields = []
    for _ in range(2):
        if at >= len(body) or at + 1 + body[at] > len(body):
            break
        fields.append(body[at + 1 : at + 1 + body[at]].decode(errors="replace"))
        at += 1 + body[at]
    result["name"] = fields[0] if fields else None
    if len(fields) == 2 and at + 3 <= len(body):
        result["copies"] = {
            "path": fields[1],
            "gpu_passes": body[at],
            "cpu_copies": body[at + 1],
            "cpu_convert": bool(body[at + 2] & 1),
        }
    return result


def monotonic_us():
    return time.clock_gettime_ns(time.CLOCK_MONOTONIC) // 1000


def percentile(values, share):
    if not values:
        return None
    ordered = sorted(values)
    return round(ordered[min(len(ordered) - 1, int(len(ordered) * share))], 2)


class Relay:
    """Kanto's side of the picture socket: start, crop, count."""

    def __init__(self, path, layers=False):
        self.path = path
        # Layer mode: a frame counts as a picture, with the bytes of the tiles before it.
        self.layers = layers
        self.pending = 0
        self.layer_messages = {}
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(path)
        os.chmod(path, 0o600)
        self.server.listen(4)
        self.lock = threading.Lock()
        self.connection = None
        self.crop = None
        # (captured_us, received_us, key, width, height, bytes, encoded_us, scroll_y or None)
        self.frames = []
        # The engine's message version, from its greeting: from 2 a picture carries where
        # the page was scrolled in it.
        self.version = 0
        self.encoders = []
        self.errors = []
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            connection, _ = self.server.accept()
            with self.lock:
                self.connection = connection
                start = b""
                if self.crop:
                    start += b"C" + struct.pack("<iiii", *self.crop)
                start += b"R\x01" if self.layers else b"S" + struct.pack("<HI", 60, 12_000_000)
            connection.sendall(start)
            threading.Thread(target=self.read, args=(connection,), daemon=True).start()

    def send(self, command):
        with self.lock:
            connection = self.connection
        if connection:
            try:
                connection.sendall(command)
            except OSError:
                pass

    def set_crop(self, rect):
        # The page and the rows of it past its edges, as Kanto crops it.
        above, below = rect.get("overscanTop", 0), rect.get("overscanBottom", 0)
        crop = (rect["x"], rect["y"] - above, rect["width"], rect["height"] + above + below)
        with self.lock:
            changed = crop != self.crop
            self.crop = crop
        if changed:
            self.send(b"C" + struct.pack("<iiii", *crop))

    def read(self, connection):
        def exact(size):
            data = bytearray()
            while len(data) < size:
                chunk = connection.recv(size - len(data))
                if not chunk:
                    raise EOFError
                data += chunk
            return bytes(data)

        try:
            while True:
                (length,) = struct.unpack("<I", exact(4))
                body = exact(length)
                received = monotonic_us()
                kind = body[:1]
                with self.lock:
                    if kind == b"F" and len(body) > FRAME_HEADER:
                        width, height = struct.unpack_from("<HH", body, 2)
                        captured, encoded = struct.unpack_from("<QQ", body, 6)
                        start, scroll_y = FRAME_HEADER, None
                        if self.version >= 2 and len(body) >= FRAME_HEADER + 2:
                            (block,) = struct.unpack_from("<H", body, FRAME_HEADER)
                            start = FRAME_HEADER + 2 + block
                            # Flags, zoom, then x and y in CSS pixels (engine patch 0024).
                            if block >= SCROLL_BLOCK and body[FRAME_HEADER + 2] & 1:
                                (scroll_y,) = struct.unpack_from("<f", body, FRAME_HEADER + 2 + 9)
                        self.frames.append(
                            (captured, received, body[1] != 0, width, height, length - start,
                             encoded, scroll_y)
                        )
                    elif kind and kind in LAYER_KINDS:
                        self.pending += 4 + length
                        count, size = self.layer_messages.get(kind.decode(), (0, 0))
                        self.layer_messages[kind.decode()] = (count + 1, size + 4 + length)
                    elif kind == b"L" and len(body) >= LAYER_HEADER + 2:
                        (captured,) = struct.unpack_from("<Q", body, 9)
                        width, height = struct.unpack_from("<ii", body, 25)
                        (block,) = struct.unpack_from("<H", body, LAYER_HEADER)
                        scroll_y = None
                        if block >= SCROLL_BLOCK and body[LAYER_HEADER + 2] & 1:
                            (scroll_y,) = struct.unpack_from("<f", body, LAYER_HEADER + 2 + 9)
                        size = self.pending + 4 + length
                        self.pending = 0
                        count, total = self.layer_messages.get("L", (0, 0))
                        self.layer_messages["L"] = (count + 1, total + 4 + length)
                        self.frames.append(
                            (captured, received, False, width, height, size, 0, scroll_y)
                        )
                    elif kind == b"H":
                        hello = greeting(body)
                        self.version = hello["version"]
                        self.encoders.append(hello)
                    elif kind == b"E":
                        self.errors.append(body[1:].decode(errors="replace"))
        except (EOFError, OSError):
            pass

    def since(self, at_us):
        with self.lock:
            return [frame for frame in self.frames if frame[0] >= at_us]

    def scroll_y(self):
        """Where the page was scrolled in the latest picture that says so."""
        with self.lock:
            return next((frame[7] for frame in reversed(self.frames) if frame[7] is not None), None)


class Embed:
    """The JSON-lines helper protocol Kanto speaks to `agentfox embed`."""

    def __init__(self, command, env, log):
        self.process = subprocess.Popen(
            command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=log, cwd=env["HOME"],
        )
        self.next_id = 1
        # When the latest request was handed to the helper, CLOCK_MONOTONIC microseconds.
        self.sent_us = 0
        self.replies = {}
        self.events = queue.Queue()
        self.cond = threading.Condition()
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.process.stdout:
            try:
                message = json.loads(line)
            except ValueError:
                continue
            if "event" in message:
                self.events.put(message)
                continue
            with self.cond:
                self.replies[message.get("id")] = message
                self.cond.notify_all()

    def call(self, op, timeout=60, **arguments):
        with self.cond:
            identifier = self.next_id
            self.next_id += 1
        request = {"id": identifier, "op": op, **arguments}
        self.process.stdin.write((json.dumps(request) + "\n").encode())
        self.process.stdin.flush()
        self.sent_us = monotonic_us()
        deadline = time.monotonic() + timeout
        with self.cond:
            while identifier not in self.replies:
                left = deadline - time.monotonic()
                if left <= 0 or self.process.poll() is not None:
                    raise RuntimeError(f"{op}: no reply")
                self.cond.wait(left)
            reply = self.replies.pop(identifier)
        if not reply.get("ok"):
            raise RuntimeError(f"{op}: {reply.get('error')}")
        return reply.get("result") or {}

    def close(self):
        try:
            self.call("close", timeout=10)
        except Exception:
            pass
        try:
            self.process.stdin.close()
            self.process.wait(timeout=10)
        except Exception:
            self.process.kill()
            self.process.wait()


class Input:
    """The display's own pointer and keyboard, driven by kanto-browser-input."""

    def __init__(self, path, display_dir):
        self.process = subprocess.Popen(
            [path, str(display_dir)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
        )
        # When the latest line was handed over, CLOCK_MONOTONIC microseconds.
        self.sent_us = 0

    def line(self, value):
        self.sent_us = monotonic_us()
        self.process.stdin.write(json.dumps(value) + "\n")
        self.process.stdin.flush()
        answer = json.loads(self.process.stdout.readline() or "{}")
        if not answer.get("ok"):
            raise RuntimeError(f"input: {answer.get('error', 'no answer')}")
        return answer

    def area(self, page):
        keys = ("x", "y", "width", "height", "windowWidth", "windowHeight")
        self.line({"area": {key: page[key] for key in keys}})

    def event(self, **event):
        return self.line({"event": event})

    def resize(self, width, height, refresh=60):
        self.line({"resize": {"output": "HEADLESS-1", "width": width, "height": height,
                              "scale": 1, "refreshHz": refresh}})

    def wheel(self, dy, notch):
        return self.event(kind="wheel", x=0.5, y=0.5, dx=0, dy=dy, notch=notch)

    def close(self):
        try:
            self.line({"release": True})
            self.process.stdin.close()
            self.process.wait(timeout=5)
        except Exception:
            self.process.kill()
            self.process.wait()


def wayland_socket(directory, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        for entry in os.listdir(directory):
            if entry.startswith("wayland-") and entry[8:].isdigit():
                return entry
        time.sleep(0.05)
    raise RuntimeError("cage did not start")


def display_env(runtime):
    gpu = any(name.startswith("renderD") for name in os.listdir("/dev/dri")) if os.path.isdir("/dev/dri") else False
    return {
        "XDG_RUNTIME_DIR": str(runtime),
        "WLR_BACKENDS": "headless",
        "WLR_LIBINPUT_NO_DEVICES": "1",
        "WLR_RENDERER": "gles2" if gpu else "pixman",
    }


TYPE_FIXTURE = (
    "<!doctype html><title>Type fixture</title><body style='margin:0;font:16px sans-serif'>"
    "<input id=box autofocus style='caret-color:transparent;font:40px sans-serif;width:90%;margin:20px'"
    " oninput='typed.textContent=\"typed:\"+this.value'><p id=typed>typed:</p></body>"
).encode()
TYPED = "Kanto probe"


def fixture_server():
    body = ("<!doctype html><title>Scroll fixture</title><body style='margin:0;font:16px sans-serif'>"
            + "".join(f"<p style='margin:0;padding:8px;background:hsl({i*7%360},60%,85%)'>Row {i} "
                      + "lorem ipsum dolor sit amet " * 6 + "</p>" for i in range(1500))
            + "</body>").encode()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            page = TYPE_FIXTURE if self.path == "/type" else body
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(page)))
            self.end_headers()
            self.wfile.write(page)

        def log_message(self, *_):
            pass

    server = socketserver.ThreadingTCPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def page_rect(embed):
    return embed.call("tabs").get("page")


def wait_page(embed, width, height, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        page = page_rect(embed)
        if page and page["width"] == width and page["height"] == height:
            return page
        time.sleep(0.05)
    return page_rect(embed)


def wait_idle(relay, quiet_ms=250, timeout=3):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if not relay.since(monotonic_us() - quiet_ms * 1000):
            return True
        time.sleep(0.05)
    return False


def scroll_rate(input, relay, dy, notch, seconds=3.0, interval=1 / 60):
    """Wheel samples at 60 Hz for a few seconds; pictures captured per second and how far
    the page went for the pixels sent. A notch is a mouse wheel step the engine animates;
    otherwise a touchpad pan."""
    wait_idle(relay)
    before = relay.scroll_y()
    start = monotonic_us()
    end = time.monotonic() + seconds
    sent = 0
    while time.monotonic() < end:
        input.wheel(dy, notch)
        sent += 1
        time.sleep(interval)
    stop = monotonic_us()
    wait_idle(relay, quiet_ms=400)
    after = relay.scroll_y()
    frames = [frame for frame in relay.since(start) if frame[0] <= stop]
    gaps = [(b[0] - a[0]) / 1000 for a, b in zip(frames, frames[1:])]
    encode = [(f[6] - f[0]) / 1000 for f in frames if f[6] >= f[0] > 0]
    return {
        "samples_sent": sent,
        "pixels_sent": sent * dy,
        "page_moved_px": None if before is None or after is None else round(after - before, 1),
        "pictures": len(frames),
        "pictures_per_second": round(len(frames) / ((stop - start) / 1e6), 1),
        "picture_sizes": sorted({(f[3], f[4]) for f in frames}),
        "kilobytes_per_second": round(sum(f[5] for f in frames) / 1024 / ((stop - start) / 1e6), 1),
        "encode_ms_p50": percentile(encode, 0.5),
        "encode_ms_p95": percentile(encode, 0.95),
        "gap_ms_p50": percentile(gaps, 0.5),
        "gap_ms_p95": percentile(gaps, 0.95),
        "relay_ms_p50": percentile([(f[1] - f[0]) / 1000 for f in frames], 0.5),
        "relay_ms_p95": percentile([(f[1] - f[0]) / 1000 for f in frames], 0.95),
    }


def idle_rate(relay, seconds=3.0):
    """What the stream sends while nothing on the page moves."""
    start = monotonic_us()
    time.sleep(seconds)
    stop = monotonic_us()
    frames = [frame for frame in relay.since(start) if frame[0] <= stop]
    return {
        "pictures": len(frames),
        "kilobytes_per_second": round(sum(f[5] for f in frames) / 1024 / ((stop - start) / 1e6), 1),
    }


def input_latency(input, relay, trials=20, dy=57):
    """A wheel notch, timed from when it is handed to the input devices, to the first picture captured after
    it and to the first picture whose page has moved (by its scroll stamp), and to their
    arrival here. Only the moved picture shows the wheel; the first one may predate it."""
    capture, arrival, motion, motion_arrival = [], [], [], []
    direction = 1
    for _ in range(trials):
        wait_idle(relay)
        before = relay.scroll_y()
        input.wheel(dy * direction, True)
        sent = input.sent_us
        direction = -direction
        deadline = time.monotonic() + 1.5
        first = moved = None
        while time.monotonic() < deadline and moved is None:
            frames = relay.since(sent)
            first = first or (frames[0] if frames else None)
            moved = next((f for f in frames if f[7] is not None and before is not None
                          and abs(f[7] - before) > 0.5), None)
            if moved is None:
                time.sleep(0.002)
        if first:
            capture.append((first[0] - sent) / 1000)
            arrival.append((first[1] - sent) / 1000)
        if moved:
            motion.append((moved[0] - sent) / 1000)
            motion_arrival.append((moved[1] - sent) / 1000)
    return {
        "trials": trials,
        "answered": len(capture),
        "moved": len(motion),
        "to_capture_ms_p50": percentile(capture, 0.5),
        "to_capture_ms_p95": percentile(capture, 0.95),
        "to_relay_ms_p50": percentile(arrival, 0.5),
        "to_relay_ms_p95": percentile(arrival, 0.95),
        "to_moved_picture_ms_p50": percentile(motion, 0.5),
        "to_moved_picture_ms_p95": percentile(motion, 0.95),
        "to_moved_relay_ms_p50": percentile(motion_arrival, 0.5),
        "to_moved_relay_ms_p95": percentile(motion_arrival, 0.95),
    }


def key_latency(input, relay, embed, base):
    """Types TYPED into a text box, timing each key from when it is handed to the input
    devices to the first picture captured after it (the box shows no caret, so only the
    letter changes the page) and to its arrival here. Then checks the page got the text."""
    embed.call("navigate", url=f"{base}/type", timeout=30)
    time.sleep(1)
    input.area(page_rect(embed))
    input.event(kind="button", x=0.5, y=0.06, button=0, down=True)
    input.event(kind="button", x=0.5, y=0.06, button=0, down=False)
    capture, arrival = [], []
    for char in TYPED:
        if char == " ":
            code = "Space"
        else:
            code = "Key" + char.upper()
        shift = char.isupper()
        if shift:
            input.event(kind="key", code="ShiftLeft", key="Shift", down=True)
        wait_idle(relay)
        input.event(kind="key", code=code, key=char, down=True)
        sent = input.sent_us
        deadline = time.monotonic() + 1.5
        first = None
        while time.monotonic() < deadline and first is None:
            frames = relay.since(sent)
            first = frames[0] if frames else None
            if first is None:
                time.sleep(0.002)
        input.event(kind="key", code=code, key=char, down=False)
        if shift:
            input.event(kind="key", code="ShiftLeft", key="Shift", down=False)
        if first:
            capture.append((first[0] - sent) / 1000)
            arrival.append((first[1] - sent) / 1000)
    time.sleep(0.5)
    text = embed.call("snapshot", timeout=30).get("text", "")
    return {
        "keys": len(TYPED),
        "answered": len(capture),
        "typed_right": f"typed:{TYPED}" in text,
        "to_capture_ms_p50": percentile(capture, 0.5),
        "to_capture_ms_p95": percentile(capture, 0.95),
        "to_relay_ms_p50": percentile(arrival, 0.5),
        "to_relay_ms_p95": percentile(arrival, 0.95),
    }


def grim_shot(grim, runtime, path):
    env = {"XDG_RUNTIME_DIR": str(runtime), "WAYLAND_DISPLAY": wayland_socket(runtime)}
    subprocess.run([grim, str(path)], env=env, check=True, timeout=20)


def run_agentfox(browser, out, args, report):
    work = Path(tempfile.mkdtemp(prefix="kbp."))
    runtime = work / "run"
    runtime.mkdir(mode=0o700)
    home = work / "home"
    for directory in ("home", "profile", "downloads", "screenshots"):
        (work / directory).mkdir(mode=0o700)
    relay = Relay(str(runtime / "video.sock"), layers=args.layers)
    report["mode"] = "layers" if args.layers else "video"
    env = {
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(home),
        "LANG": "C.UTF-8",
        **browser["environment"],
        "AGENTFOX_ENGINE_BROWSER": browser["engine"],
        "AGENTFOX_AUDIO_SINK": "1",
        "AGENTFOX_VIDEO_SOCKET": str(runtime / "video.sock"),
        **display_env(runtime),
        **({"AGENTFOX_VIDEO_LAYERS": "1"} if args.layers else {}),
    }
    report["renderer"] = env["WLR_RENDERER"]
    log = open(out / "embed.log", "wb")
    embed = Embed([browser["cage"], "--", browser["agentfox"], "embed"], env, log)
    input = None
    failures = []
    try:
        started = embed.call(
            "start", timeout=90,
            profile_dir=str(work / "profile"), downloads_dir=str(work / "downloads"),
            screenshots_dir=str(work / "screenshots"),
        )
        page = started.get("page") or {}
        scale = page.get("scale", 1) or 1
        inset = (
            round((page.get("windowWidth", 0) - page.get("width", 0)) / scale),
            round((page.get("windowHeight", 0) - page.get("height", 0)) / scale),
        )
        report["window_chrome_css"] = inset
        input = Input(args.input, runtime)
        input.resize(VIEWPORT[0] + inset[0], VIEWPORT[1] + inset[1])
        embed.call("resize", width=VIEWPORT[0], height=VIEWPORT[1], scale=1)
        page = wait_page(embed, *VIEWPORT)
        report["page"] = page
        if page:
            relay.set_crop(page)
        input.area(page)
        live = embed.call("live", timeout=15, active=True, pictures=False)
        report["live_ready"] = live.get("ready")
        fixture = fixture_server()
        base = f"http://127.0.0.1:{fixture.server_address[1]}"
        embed.call("navigate", url=f"{base}/", timeout=30)
        time.sleep(1.5)
        relay.send(b"K")
        time.sleep(0.5)
        # The pointer goes to the page first, so the wheel scrolls it.
        input.event(kind="move", x=0.5, y=0.5)
        report["standing_still"] = idle_rate(relay)
        report["scroll_mouse_wheel"] = scroll_rate(input, relay, 57, True)
        report["scroll_touchpad_pan"] = scroll_rate(input, relay, 24, False)
        report["wheel_to_picture"] = input_latency(input, relay)
        moved = report["wheel_to_picture"]["moved"]
        if moved < report["wheel_to_picture"]["trials"]:
            failures.append(f"only {moved} of the wheel notches moved the page")
        # Whether the wheel's first moved picture waits on the display's refresh: the same
        # notches with the headless output at 120 Hz. If the wait is frames, it halves.
        try:
            input.resize(VIEWPORT[0] + inset[0], VIEWPORT[1] + inset[1], refresh=120)
            time.sleep(1)
            relay.send(b"K")
            time.sleep(0.5)
            report["wheel_to_picture_120hz"] = input_latency(input, relay, trials=15)
        except Exception as error:
            report["wheel_to_picture_120hz"] = {"error": str(error)}
        finally:
            input.resize(VIEWPORT[0] + inset[0], VIEWPORT[1] + inset[1])
            time.sleep(1)
            relay.send(b"K")
            time.sleep(0.5)
        # What the rows past the page's edges cost: the same wheel with them off. Layer
        # mode has none; the engine sizes what it draws past the edges itself.
        try:
            if args.layers:
                raise RuntimeError("no overscan in layer mode")
            embed.call("overscan", margin=0)
            time.sleep(0.5)
            # The page's picture rectangle changes with the rows around it.
            relay.set_crop(page_rect(embed) or page)
            relay.send(b"K")
            time.sleep(0.5)
            input.area(page_rect(embed) or page)
            report["scroll_mouse_wheel_no_overscan"] = scroll_rate(input, relay, 57, True)
            report["wheel_to_picture_no_overscan"] = input_latency(input, relay, trials=10)
        except Exception as error:
            report["scroll_mouse_wheel_no_overscan"] = {"error": str(error)}
        finally:
            embed.call("overscan", margin=96)
            time.sleep(0.5)
            relay.set_crop(page_rect(embed) or page)
            input.area(page_rect(embed) or page)
        report["key_to_picture"] = key_latency(input, relay, embed, base)
        if not report["key_to_picture"]["typed_right"]:
            failures.append(f"typing did not reach the page as {TYPED!r}")
        fixture.shutdown()
        sites = report.setdefault("real_sites", [])
        for name, url, expected in (
            ("example", "https://example.com/", "Example Domain"),
            ("wikipedia", "https://en.wikipedia.org/wiki/Firefox", "Firefox"),
        ):
            entry = {"url": url}
            try:
                embed.call("navigate", url=url, timeout=45)
                time.sleep(2)
                text = embed.call("snapshot", timeout=30).get("text", "")
                entry["found"] = expected in text
                shot = work / "screenshots" / f"{name}.png"
                embed.call("screenshot", path=str(shot), timeout=30)
                shutil.copy(shot, out / f"site-{name}.png")
            except Exception as error:
                entry["error"] = str(error)
                entry["found"] = False
            if not entry["found"]:
                failures.append(f"real site {url}")
            sites.append(entry)
        if args.fingerprint:
            prints = report.setdefault("fingerprint_agentfox", {})
            for name, url in PLAYGROUNDS:
                entry = {"url": url}
                try:
                    embed.call("navigate", url=url, timeout=60)
                    time.sleep(SETTLE_SECONDS)
                    entry["text"] = embed.call("snapshot", timeout=30).get("text", "")
                    shot = work / "screenshots" / f"fp-{name}.png"
                    embed.call("screenshot", path=str(shot), timeout=30)
                    shutil.copy(shot, out / f"agentfox-{name}.png")
                    if args.grim:
                        grim_shot(args.grim, runtime, out / f"agentfox-{name}-window.png")
                except Exception as error:
                    entry["error"] = str(error)
                prints[name] = entry
                (out / f"agentfox-{name}.json").write_text(json.dumps(entry, indent=1))
    except Exception as error:
        failures.append(str(error))
    finally:
        if input:
            input.close()
        embed.close()
        log.close()
        report["encoders"] = relay.encoders
        report["encoder_errors"] = relay.errors
        report["pictures_total"] = len(relay.frames)
        report["picture_sizes"] = sorted({(f[3], f[4]) for f in relay.frames})
        if args.layers:
            report["layer_messages"] = {kind: {"count": count, "kilobytes": round(size / 1024, 1)}
                                        for kind, (count, size) in sorted(relay.layer_messages.items())}
        subprocess.run(["chmod", "-R", "u+w", str(work)])
        shutil.rmtree(work, ignore_errors=True)
    if not relay.frames:
        failures.append("the engine sent no layer frames" if args.layers else "the engine sent no pictures")
    return failures


def run_stock(browser, stock, out, args, report):
    """Stock Firefox 152 headful in the same private display, for comparison, on the
    package's libraries."""
    work = Path(tempfile.mkdtemp(prefix="kbs."))
    binary = work / "firefox"
    shutil.copytree(stock, binary, symlinks=True)
    # The release build updates itself in place when its directory is writable, which
    # turned the reference into a newer Firefox mid-run. Policies are not page-visible.
    (binary / "distribution").mkdir(exist_ok=True)
    (binary / "distribution/policies.json").write_text(json.dumps(
        {"policies": {"DisableAppUpdate": True, "SkipTermsOfUse": True}}))
    prints = report.setdefault("fingerprint_stock", {})
    for name, url in PLAYGROUNDS:
        runtime = work / f"run-{name}"
        runtime.mkdir(mode=0o700)
        home = work / f"home-{name}"
        profile = home / "profile"
        profile.mkdir(parents=True, mode=0o700)
        # Only the reference profile skips the first-run pages, as docs/stealth.md does.
        (profile / "user.js").write_text(
            'user_pref("browser.aboutwelcome.enabled", false);\n'
            'user_pref("browser.shell.checkDefaultBrowser", false);\n'
            'user_pref("datareporting.policy.firstRunURL", "");\n'
            'user_pref("trailhead.firstrun.didSeeAboutWelcome", true);\n'
            'user_pref("browser.preonboarding.enabled", false);\n'
            'user_pref("app.update.auto", false);\n'
        )
        env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": str(home),
            "LANG": "C.UTF-8",
            **browser["environment"],
            "MOZ_ENABLE_WAYLAND": "1",
            **display_env(runtime),
        }
        entry = {"url": url}
        log = open(out / f"stock-{name}.log", "wb")
        process = subprocess.Popen(
            [browser["cage"], "--", str(binary / "firefox"), "--no-remote",
             "--profile", str(profile), url],
            env=env, stdout=log, stderr=log, cwd=str(home),
        )
        try:
            wayland_socket(runtime)
            report.setdefault("stock_window", report.get("page"))
            chrome = report.get("window_chrome_css", (0, 0))
            sizer = Input(args.input, runtime)
            try:
                sizer.resize(VIEWPORT[0] + chrome[0], VIEWPORT[1] + chrome[1])
            finally:
                sizer.close()
            time.sleep(SETTLE_SECONDS + 5)
            if args.grim:
                grim_shot(args.grim, runtime, out / f"stock-{name}-window.png")
            entry["shot"] = f"stock-{name}-window.png"
        except Exception as error:
            entry["error"] = str(error)
        finally:
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
            log.close()
        prints[name] = entry
    shutil.rmtree(work, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("package")
    parser.add_argument("output")
    parser.add_argument("--layers", action="store_true")
    parser.add_argument("--fingerprint", action="store_true")
    parser.add_argument("--stock")
    parser.add_argument("--grim")
    parser.add_argument("--input", required=True, help="the kanto-browser-input binary")
    args = parser.parse_args()
    # The package's own browser: no development override, no loader settings of this shell.
    clean = {key: value for key, value in os.environ.items()
             if not key.startswith(("KANTO_", "LD_"))}
    # A browser session's own directory: the libraries picked here and its settings files.
    session = Path(tempfile.mkdtemp(prefix="kanto-browser-"))
    try:
        return probe(args, clean, session)
    finally:
        shutil.rmtree(session, ignore_errors=True)


def probe(args, clean, session):
    browser = json.loads(subprocess.run(
        [str(Path(args.package).resolve() / "kanto-daemon"), "--browser-runtime", str(session)],
        env=clean, capture_output=True, text=True, check=True, timeout=30).stdout)
    if not browser.get("cage"):
        raise SystemExit("The package's browser has no cage.")
    out = Path(args.output)
    out.mkdir(parents=True, exist_ok=True)
    report = {"browser": browser}
    failures = run_agentfox(browser, out, args, report)
    if args.stock:
        try:
            run_stock(browser, Path(args.stock), out, args, report)
        except Exception as error:
            report["stock_error"] = str(error)
    report["failures"] = failures
    (out / "report.json").write_text(json.dumps(report, indent=1))
    summary = {key: value for key, value in report.items() if not key.startswith("fingerprint_")}
    print(json.dumps(summary, indent=1))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
