#!/usr/bin/env python3
"""Capture an isolated Linux graphical window, not a functional acceptance test.

Requires Xvfb, xdotool, ImageMagick's import, and dbus-run-session on PATH.
No backend is started; HTTP proxies and the Dioxus dev endpoint are directed
at a closed local port. The fixture must never contact a user runtime.
"""
import argparse
import json
import os
from pathlib import Path
import select
import signal
import socket
import subprocess
import tempfile
import time

from capture_inputs import action_arguments, read_actions, write_private_bus_config


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=lambda value: Path(value).resolve())
    parser.add_argument("--vulkan-icd", type=lambda value: Path(value).resolve(),
                        help="Explicit Vulkan ICD (for example a software driver for Xvfb)")
    parser.add_argument("--settle-seconds", type=int, default=5,
                        help="Wait for first-frame work before capture (1–120 seconds)")
    parser.add_argument("--actions", type=Path,
                        help="JSON list of bounded click/type/key/resize/scroll actions on the isolated window")
    parser.add_argument("--app-arg", action="append", default=[],
                        help="Argument for a test-only launcher (at most four, 128 characters each)")
    parser.add_argument("--runtime-parent", type=Path, default=Path.home(),
                        help="Short, trusted owner-controlled parent for native configuration")
    parser.add_argument("--appearance-file", type=Path,
                        help="Seed only this capture's private device preferences (at most 4 KiB)")
    parser.add_argument("--appearance-read-only", action="store_true",
                        help="Make only the private appearance directory unwritable to test save failures")
    args = parser.parse_args()
    appearance = None
    if args.appearance_file:
        with args.appearance_file.open("rb") as source:
            appearance = source.read(4097)
        if len(appearance) > 4096:
            parser.error("--appearance-file must be at most 4 KiB")
    if args.appearance_read_only and os.geteuid() == 0:
        parser.error("--appearance-read-only requires an unprivileged runner")
    if len(args.app_arg) > 4 or any(not 0 < len(arg) <= 128 for arg in args.app_arg):
        parser.error("--app-arg accepts at most four nonempty arguments of at most 128 characters")
    actions, _ = read_actions(parser, args.actions, 32) if args.actions else ([], b"")
    arguments = {}
    for index, action in enumerate(actions):
        if not isinstance(action, dict) or action.get("kind") not in ("click", "type", "key", "resize", "scroll", "expect-fixture"):
            parser.error("Unknown action; supported kinds are click, type, key, resize, scroll and expect-fixture")
        if action["kind"] in ("click", "scroll"):
            if any(type(action.get(axis)) is not int or not 0 <= action[axis] < bound for axis, bound in (("x", 1280), ("y", 900))):
                parser.error("Pointer coordinates must be integers in the isolated display")
            if action["kind"] == "scroll" and (type(action.get("lines")) is not int or not 1 <= abs(action["lines"]) <= 12):
                parser.error("Scroll lines must be a nonzero integer between -12 and 12")
        elif action["kind"] == "resize":
            if any(type(action.get(axis)) is not int or not 240 <= action[axis] <= bound for axis, bound in (("width", 1280), ("height", 900))):
                parser.error("Resize dimensions must fit the isolated display (minimum 240)")
        elif action["kind"] == "expect-fixture":
            expected = action.get("state")
            bounds = {"draft_length": (0, 4096), "message_count": (0, 1000), "viewport_width": (240, 1280)}
            if (not isinstance(expected, dict) or not expected or any(
                key not in bounds or type(value) is not int or not bounds[key][0] <= value <= bounds[key][1]
                for key, value in expected.items()
            )):
                parser.error("expect-fixture requires bounded draft_length, message_count or viewport_width")
        else:
            arguments[index] = action_arguments(parser, action, 4096)
    if not 1 <= args.settle_seconds <= 120:
        parser.error("--settle-seconds must be between 1 and 120")
    if args.vulkan_icd is not None and not args.vulkan_icd.is_file():
        parser.error("--vulkan-icd must name an existing ICD file")
    out = Path(tempfile.mkdtemp(prefix="kanto-linux-window.", dir=args.runtime_parent)).resolve()
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("DIOXUS_", "DX_", "KANTO_"))}
    for key, directory in (
        ("HOME", "home"), ("XDG_RUNTIME_DIR", "run"),
        ("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache"),
        ("XDG_DATA_HOME", "data"),
    ):
        path = out / directory
        path.mkdir(mode=0o700)
        env[key] = str(path)
    (out / "cache" / "fontconfig").mkdir(mode=0o700)
    appearance_directory = out / "config" / "kanto"
    appearance_directory.mkdir(mode=0o700)
    if appearance is not None:
        (appearance_directory / "appearance.json").write_bytes(appearance)
        (appearance_directory / "appearance.json").chmod(0o600)
    if args.appearance_read_only:
        appearance_directory.chmod(0o500)
    for key in ("DBUS_SESSION_BUS_ADDRESS", "WAYLAND_DISPLAY"):
        env.pop(key, None)
    # Keep a bound, non-listening socket: no existing/user server can own this port.
    closed_endpoint = socket.socket()
    closed_endpoint.bind(("127.0.0.1", 0))
    port = closed_endpoint.getsockname()[1]
    proxy = f"http://127.0.0.1:{port}"
    env.update({
        "KANTO_DATA_DIR": str(out / "data"),
        "GDK_BACKEND": "x11",
        "LIBGL_ALWAYS_SOFTWARE": "1",
        "GTK_USE_PORTAL": "0", "GIO_USE_VFS": "local",
        "DIOXUS_DEVSERVER_IP": "127.0.0.1", "DIOXUS_DEVSERVER_PORT": str(port),
        "HTTP_PROXY": proxy, "HTTPS_PROXY": proxy,
        # Rust-only application behavior needs no loopback WebSocket; keep it closed.
        "ALL_PROXY": proxy, "NO_PROXY": "",
        "http_proxy": proxy, "https_proxy": proxy,
        "all_proxy": proxy, "no_proxy": "",
    })
    if args.vulkan_icd is not None:
        env["VK_DRIVER_FILES"] = str(args.vulkan_icd)
        env["VK_ICD_FILENAMES"] = str(args.vulkan_icd)
        env["WGPU_BACKEND"] = "vulkan"
    # No service directories: never auto-activate the user's keyring or portals.
    config = out / "bus.conf"
    write_private_bus_config(config, out / "run")
    processes = []
    read_fd, write_fd = os.pipe()
    print(f"Capture artifacts: {out}", flush=True)
    try:
        with (out / "xvfb.log").open("w") as log:
            processes.append(subprocess.Popen(
                ["Xvfb", "-displayfd", str(write_fd), "-screen", "0", "1280x900x24", "-nolisten", "tcp"],
                pass_fds=(write_fd,), stdout=log, stderr=log, start_new_session=True,
            ))
        os.close(write_fd)
        write_fd = None
        if not select.select([read_fd], [], [], 10)[0]:
            raise RuntimeError("Xvfb did not initialize")
        display = os.read(read_fd, 64).decode().strip()
        if not display.isdecimal():
            raise RuntimeError("Xvfb did not return a display number")
        env["DISPLAY"] = ":" + display
        with (out / "app.log").open("w") as log:
            app = subprocess.Popen(
                ["dbus-run-session", f"--config-file={config}", "--", str(args.binary), *args.app_arg],
                cwd=out, env=env, stdout=log, stderr=log, start_new_session=True,
            )
        processes.append(app)
        for _ in range(60):
            if app.poll() is not None:
                raise RuntimeError(f"Application exited: {app.returncode}")
            windows = subprocess.run(
                ["xdotool", "search", "--onlyvisible", "--name", "Kanto Bot"],
                env=env, capture_output=True, timeout=5,
            )
            if windows.returncode == 0:
                break
            time.sleep(.5)
        else:
            raise RuntimeError("No visible Kanto window")
        time.sleep(args.settle_seconds)
        if app.poll() is not None:
            raise RuntimeError(f"Application exited before capture: {app.returncode}")
        window = windows.stdout.decode().splitlines()[0]
        if not window.isdecimal():
            raise RuntimeError("Invalid isolated window ID")
        subprocess.run(["xdotool", "windowfocus", window], env=env, check=True, timeout=5)
        def capture(name):
            if app.poll() is not None:
                raise RuntimeError(f"Application exited during interactions: {app.returncode}")
            subprocess.run(["import", "-window", window, str(out / name)],
                           env=env, check=True, timeout=10)
            log = (out / "app.log").read_text(errors="replace")
            if "panicked at" in log or "Panic while rendering" in log:
                raise RuntimeError("Native renderer panicked; inspect app.log and the capture")
        geometry = subprocess.run(["xdotool", "getwindowgeometry", "--shell", window],
                                  env=env, check=True, capture_output=True, text=True, timeout=5)
        (out / "initial-geometry.txt").write_text(geometry.stdout)
        capture("window.png")
        for index, action in enumerate(actions):
            started = time.time()
            if action["kind"] == "expect-fixture":
                # Test-only synchronization with the cfg(test) launcher's Rust state
                # acknowledgments. Never mistake a queued X11 resize for a processed UI event.
                deadline = time.monotonic() + 30
                state = None
                while time.monotonic() < deadline:
                    if app.poll() is not None:
                        raise RuntimeError("Fixture exited before acknowledging state")
                    log = (out / "app.log").read_text(errors="replace")
                    if "KANTO_FIXTURE_STATE " in log:
                        try:
                            state = json.loads(log.rsplit("KANTO_FIXTURE_STATE ", 1)[1].splitlines()[0])
                        except (ValueError, IndexError):
                            state = None
                    if state and all(state.get(key) == value for key, value in action["state"].items()):
                        break
                    time.sleep(0.05)
                else:
                    raise RuntimeError(f"Fixture did not acknowledge {action['state']}; last state={state}")
                command = None
            elif action["kind"] == "click":
                command = ["xdotool", "mousemove", "--window", window,
                           str(action["x"]), str(action["y"]), "click", "1"]
            elif action["kind"] == "scroll":
                command = ["xdotool", "mousemove", "--window", window,
                           str(action["x"]), str(action["y"]), "click", "--repeat",
                           str(abs(action["lines"])), "--delay", "80",
                           "5" if action["lines"] > 0 else "4"]
            elif action["kind"] == "resize":
                command = ["xdotool", "windowsize", "--sync", window,
                           str(action["width"]), str(action["height"])]
            else:
                command = ["xdotool", action["kind"], "--window", window,
                           "--clearmodifiers", "--", *arguments[index]]
            if command is not None:
                subprocess.run(command, env=env, check=True, timeout=30)
            dispatched = time.time()
            time.sleep(1)
            capture(f"step-{index + 1:02d}.png")
            with (out / "actions.jsonl").open("a") as timeline:
                timeline.write(json.dumps({"step": index + 1, "kind": action["kind"],
                                           "started": started, "dispatched": dispatched,
                                           "captured": time.time()}) + "\n")
        print("Graphical window captured. Inspect the images; this does NOT prove backend/remote functionality.")
    finally:
        appearance_directory.chmod(0o700)
        closed_endpoint.close()
        os.close(read_fd)
        if write_fd is not None:
            os.close(write_fd)
        for process in reversed(processes):
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()


if __name__ == "__main__":
    main()
