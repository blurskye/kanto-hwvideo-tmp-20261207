#!/usr/bin/env python3
"""Release check that the browser starts every time, on Linux, Windows and macOS.

Starts the packaged daemon on a private data directory and runs
"kanto-browser-latency launch" against it. The tool opens and closes the browser through the
daemon the way the apps do, many times and under trouble: one after another, four at once
(and a fifth that must be told the browser is busy), one profile opened twice at once, the
engine (and on Linux its compositor) killed, a second browser started while one streams,
and the daemon itself killed with two browsers open. When the tool asks, this script starts
the daemon again on the same data directory. Then the tool types, clicks and scrolls on a
local page and one public page over the live input channel, and plays a page's sound (an
audio element and Web Audio) and listens for each tone at its pitch on the live stream.

The tool writes report.json and report.txt to OUTPUT; this script adds daemon.log and
tool.log. Exit 0: every launch worked and nothing was left behind. 1: something failed.
2: the check could not run.

Usage: browser_launch_check.py DAEMON-PACKAGE TOOL OUTPUT [--label LABEL] [--cycles N]
       [--rounds N] [--public-url URL|none] [--picture-p95-ms MS] [--time-limit MINUTES]
       [--summary FILE] [--tool-library-path PATH]
--summary appends one Markdown table row per run to FILE (a CI job summary).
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
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
# The browser's own engine and helpers, when the caller points the daemon at them.
KEEP = {"KANTO_BROWSER_AGENTFOX", "KANTO_BROWSER_ENGINE", "KANTO_BROWSER_LIBRARIES",
        "KANTO_BROWSER_LAYERS"}
# What the tool prints when it has killed the daemon and wants a new one.
RESTART = "@kanto-browser-latency restart-daemon "
# A slow machine starting a daemon on a data directory that is already set up.
READY_LIMIT = 120


def free_port():
    with socket.socket(socket.AF_INET) as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def spawn_daemon(package, state, env, log):
    """The daemon in a process group of its own, so stopping it takes its whole tree."""
    extra = ({"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if WINDOWS
             else {"start_new_session": True})
    return subprocess.Popen([str(package / f"kanto-daemon{EXE}"), "--managed-daemon"],
                            cwd=state, env=env, stdout=log, stderr=log, **extra)


def client(env):
    origin = f"http://localhost:{env['KANTO_DAEMON_PORT']}"
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
                                         urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
    headers = {"Content-Type": "application/json", "Origin": origin}

    def post(path, data):
        request = urllib.request.Request(origin + path, json.dumps(data).encode(), headers, method="POST")
        with opener.open(request, timeout=10) as response:
            return json.load(response)

    return post


def wait_ready(daemon, post, limit, token=None):
    """Until the daemon answers (and, on first start, has written its setup token)."""
    deadline = time.monotonic() + limit
    while time.monotonic() < deadline:
        if daemon.poll() is not None:
            raise RuntimeError(f"the daemon exited during startup (status {daemon.returncode})")
        if token is None or token.is_file():
            try:
                post("/api/auth/status", {})
                return
            except (urllib.error.URLError, TimeoutError, ConnectionError):
                pass
        time.sleep(0.2)
    raise RuntimeError("the daemon did not become ready")


def start_daemon(package, state, env, log):
    """Starts the daemon on a fresh data directory and finishes its setup."""
    daemon = spawn_daemon(package, state, env, log)
    post = client(env)
    token = Path(env["KANTO_DATA_DIR"]) / "initialization-token"
    wait_ready(daemon, post, 90, token)
    post("/api/provider/setup/complete", {"request": {
        "initialization_token": token.read_text().strip(),
        "username": "launch", "password": secrets.token_urlsafe(24)}})
    return daemon


def restart_daemon(old, package, state, env, log):
    """A new daemon on the same data directory once the old one is gone; None if it failed."""
    try:
        old.wait(timeout=30)
    except subprocess.TimeoutExpired:
        print("The old daemon is still running after the tool killed it.", flush=True)
        return None
    try:
        daemon = spawn_daemon(package, state, env, log)
    except OSError as error:
        print(f"The daemon could not start again: {error}", flush=True)
        return None
    try:
        wait_ready(daemon, client(env), READY_LIMIT)
    except RuntimeError as error:
        print(f"The daemon did not start again: {error}", flush=True)
        stop(daemon)
        return None
    return daemon


def stop(process):
    """Stops a process and everything it started."""
    if process.poll() is not None:
        return
    if WINDOWS:
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(process.pid)],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
        try:
            process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=10)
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


def sweep(pids):
    """After the check: whatever a killed daemon's group left is ended (the report already
    counted it), so a failed run does not leave browsers on the machine."""
    for pid in pids:
        if WINDOWS:
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(pid)],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
        else:
            try:
                os.killpg(pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass


def private_env(state):
    """The environment with every home, config and data directory inside state."""
    env = {key: value for key, value in os.environ.items()
           if not key.startswith("KANTO_") or key in KEEP}
    names = ["home", "config", "data-home", "state", "cache", "run"]
    if WINDOWS:
        names += ["appdata", "localappdata"]
    for name in names:
        (state / name).mkdir(mode=0o700)
    env.update({
        "HOME": str(state / "home"),
        "XDG_CONFIG_HOME": str(state / "config"),
        "XDG_DATA_HOME": str(state / "data-home"),
        "XDG_STATE_HOME": str(state / "state"),
        "XDG_CACHE_HOME": str(state / "cache"),
        "XDG_RUNTIME_DIR": str(state / "run"),
        "KANTO_DATA_DIR": str(state / "data"),
        "KANTO_DAEMON_PORT": str(free_port()),
    })
    if WINDOWS:
        env.update({"APPDATA": str(state / "appdata"),
                    "LOCALAPPDATA": str(state / "localappdata")})
    return env


def summary_row(report, label):
    """One Markdown row: launches, open and first-picture times, input, sound, encoder."""
    summary = report.get("summary") or {}
    encoder = report.get("encoder") or {}

    def ms(name):
        value = summary.get(name)
        return "-" if value is None else f"{value:.0f}"

    hardware = encoder.get("hardware")
    encode = "-" if hardware is None else ("yes" if hardware else "no")
    return (f"| {report.get('os', '?')} ({label}) | "
            f"{summary.get('launches_succeeded', 0)}/{summary.get('launches_attempted', 0)} | "
            f"{ms('open_p50_ms')} / {ms('open_p95_ms')} | "
            f"{ms('first_picture_p50_ms')} / {ms('first_picture_p95_ms')} | "
            f"{'yes' if summary.get('input_ok') else 'no'} | "
            f"{'yes' if summary.get('audio_ok') else 'no'} | "
            f"{encode} ({encoder.get('name', 'unknown')}) | "
            f"{'passed' if report.get('passed') else 'FAILED'} |")


SUMMARY_HEAD = ("| System | Launches worked | Open p50 / p95 ms | First picture p50 / p95 ms "
                "| Input works | Sound works | Hardware encode | Result |\n"
                "|---|---|---|---|---|---|---|---|\n")


def write_summary(path, output, label, code):
    report_path = output / "report.json"
    try:
        row = summary_row(json.loads(report_path.read_text()), label)
    except (OSError, ValueError):
        row = f"| {sys.platform} ({label}) | could not run (exit {code}) | | | | | | FAILED |"
    head = "" if path.is_file() and "| System |" in path.read_text(errors="replace") else SUMMARY_HEAD
    with path.open("a") as out:
        out.write(head + row + "\n")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("package", type=Path)
    parser.add_argument("tool", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--label", default="builder")
    parser.add_argument("--cycles", type=int, default=50)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--public-url")
    parser.add_argument("--picture-p95-ms", type=float)
    parser.add_argument("--time-limit", type=float, default=40, help="minutes")
    parser.add_argument("--summary", type=Path)
    parser.add_argument("--tool-library-path")
    args = parser.parse_args()
    package, tool, output = args.package.resolve(), args.tool.resolve(), args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    code = run(args, package, tool, output)
    if args.summary:
        write_summary(args.summary, output, args.label, code)
    return code


def run(args, package, tool, output):
    # Short on Linux and macOS: the daemon's sockets live under it.
    state = Path(tempfile.mkdtemp(prefix="kl-", dir=None if WINDOWS else "/tmp"))
    daemons = []
    log = None
    try:
        env = private_env(state)
        log = (output / "daemon.log").open("a")
        try:
            daemons.append(start_daemon(package, state, env, log))
        except (RuntimeError, OSError, urllib.error.URLError) as error:
            print(f"The daemon did not start: {error}", flush=True)
            return 2
        command = [str(tool), "launch", "--out", str(output),
                   "--daemon-pid", str(daemons[-1].pid),
                   "--daemon-log", str(output / "daemon.log"),
                   "--data-dir", env["KANTO_DATA_DIR"],
                   "--label", args.label, "--cycles", str(args.cycles),
                   "--rounds", str(args.rounds), "--restartable"]
        if args.public_url:
            command += ["--public-url", args.public_url]
        if args.picture_p95_ms:
            command += ["--picture-p95-ms", str(args.picture_p95_ms)]
        # The tool decodes too, so it may need video libraries the daemon does not.
        tool_env = dict(env)
        if args.tool_library_path:
            name = "PATH" if WINDOWS else (
                "DYLD_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH")
            tool_env[name] = os.pathsep.join(filter(None, [args.tool_library_path,
                                                            tool_env.get(name)]))
        process = subprocess.Popen(command, env=tool_env, stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                   text=True, bufsize=1, encoding="utf-8", errors="replace")
        timed_out = threading.Event()

        def out_of_time():
            timed_out.set()
            process.kill()

        watchdog = threading.Timer(args.time_limit * 60, out_of_time)
        watchdog.start()
        try:
            with (output / "tool.log").open("w", encoding="utf-8") as tool_log:
                for line in process.stdout:
                    print(line, end="", flush=True)
                    tool_log.write(line)
                    tool_log.flush()
                    if not line.startswith(RESTART):
                        continue
                    daemon = restart_daemon(daemons[-1], package, state, env, log)
                    if daemon is not None:
                        daemons.append(daemon)
                    try:
                        process.stdin.write(f"{daemon.pid if daemon else 0}\n")
                        process.stdin.flush()
                    except (BrokenPipeError, OSError):
                        pass
            code = process.wait()
        finally:
            watchdog.cancel()
            if process.poll() is None:
                process.kill()
                process.wait()
        if timed_out.is_set():
            print(f"The launch check ran out of time ({args.time_limit:g} min).", flush=True)
            return 2
        if code not in (0, 1, 2):
            print(f"The launch tool stopped with status {code}.", flush=True)
            return 2
        if code != 2 and not (output / "report.json").is_file():
            print("The launch tool wrote no report.", flush=True)
            return 2
        return code
    finally:
        for daemon in reversed(daemons):
            stop(daemon)
        sweep(daemon.pid for daemon in daemons)
        if log is not None:
            log.close()
        shutil.rmtree(state, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
