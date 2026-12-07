#!/usr/bin/env python3
"""Exercise a freshly built web server with private state and an owned headless browser.

Use --agentfox for an owned Firefox session. The explicitly selected historical
Playwright driver remains for old evidence reproduction. No live providers.
Companion scripts are test automation, not shipped application behavior.
"""
import argparse
import errno
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile
import time

from dioxus_cli import resolve_dx
from owned_processes import OwnedProcesses

LISTENING = re.compile(rb"Kanto Bot runtime listening at (http://(?:127\.0\.0\.1|localhost):[0-9]+)")
DEVTOOLS = re.compile(rb"DevTools listening on (ws://(?:127\.0\.0\.1|\[::1\]):[0-9]+/devtools/browser/[-a-f0-9]+)")
LOG_CHUNK = 64 * 1024


def wait_for_startup(process, log_path, pattern, timeout, serve_target=False):
    deadline = time.monotonic() + timeout
    # Keep at most one incomplete line, and do not match a truncated suffix.
    pending = b""
    oversized = False
    with log_path.open("rb") as log:
        while time.monotonic() < deadline:
            if process.poll() is not None:
                raise RuntimeError(f"Process exited: {process.returncode}; inspect {log_path}")
            chunk = log.read(LOG_CHUNK)
            if not chunk:
                time.sleep(0.1)
                continue
            *lines, tail = chunk.split(b"\n")
            for line in lines:
                if not oversized and len(pending) + len(line) <= LOG_CHUNK:
                    line = pending + line
                    if serve_target and b"Build failed:" in line:
                        raise RuntimeError(f"Owned dx build failed; inspect {log_path}")
                    if match := pattern.search(line):
                        return match[1].decode("ascii")
                pending = b""
                oversized = False
            if not oversized:
                pending += tail
                if len(pending) > LOG_CHUNK:
                    pending = b""
                    oversized = True
    raise TimeoutError(f"Process did not become ready; inspect {log_path}")


def start_chromium(browser, out, env, owned):
    # Own Chromium's group separately from Node. Playwright's launch() creates
    # a detached group that the checker cannot stop if Node hangs.
    command = [
        str(browser), "--headless", "--no-sandbox", "--disable-dev-shm-usage",
        "--disable-background-networking", "--no-proxy-server",
        "--disable-breakpad", "--disable-crash-reporter", "--disable-crashpad-for-testing",
        "--force-color-profile=srgb", "--hide-scrollbars", "--mute-audio",
        "--no-first-run", "--no-default-browser-check", "--use-mock-keychain", "--password-store=basic",
        "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0",
        f"--user-data-dir={out / 'chromium-profile'}", "about:blank",
    ]
    log_path = out / "chromium.log"
    with log_path.open("w") as log:
        process = owned.start(command, cwd=out, env=env, stdout=log, stderr=log)
    return wait_for_startup(process, log_path, DEVTOOLS, timeout=30)


def start_agentfox(out, env, owned):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    command = ["agentfox", "daemon", "--host", "127.0.0.1", "--port", str(port),
               "--state-dir", str(out / "agentfox-state"),
               "--request-timeout", "45", "--idle-timeout", "300"]
    daemon_env = env.copy()
    for key in ("LD_LIBRARY_PATH", "DBUS_SESSION_BUS_ADDRESS"):
        daemon_env.pop(key, None)
    with (out / "agentfox-daemon.log").open("w") as log:
        daemon = owned.start(command, cwd=out, env=daemon_env, stdout=log, stderr=log)
    for _ in range(100):
        if daemon.poll() is not None:
            raise RuntimeError("Owned AgentFox daemon exited; inspect agentfox-daemon.log")
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.1):
                return port
        except OSError:
            time.sleep(0.05)
    raise TimeoutError("Owned AgentFox daemon did not start; inspect agentfox-daemon.log")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path, nargs="?")
    parser.add_argument("--serve-target", type=Path, help="Run dx serve using an explicitly owned Cargo target directory")
    parser.add_argument("--agentfox", action="store_true")
    parser.add_argument("--goals", action="store_true", help="Also exercise real goal commands with AgentFox")
    parser.add_argument("--managed", action="store_true", help="Run a packaged production managed daemon")
    parser.add_argument("--port", type=int, help="Explicit owned managed port (otherwise ephemeral)")
    parser.add_argument("--browser", type=Path)
    parser.add_argument("--playwright", type=Path)
    args = parser.parse_args()
    if args.managed and (not args.server or not args.agentfox):
        parser.error("--managed requires a packaged server and --agentfox")
    if args.port is not None and (not args.managed or not 1 <= args.port <= 65535):
        parser.error("--port requires --managed and a valid nonzero port")
    if args.goals and not args.agentfox:
        parser.error("--goals requires --agentfox")
    if bool(args.server) == bool(args.serve_target):
        parser.error("Supply a built server or --serve-target, not both")
    server = args.server.resolve(strict=True) if args.server else None
    if args.agentfox and (args.browser or args.playwright):
        parser.error("Choose AgentFox or the historical driver, not both")
    if not args.agentfox and not (args.browser and args.playwright):
        parser.error("Use --agentfox, or explicitly supply both historical driver paths")
    browser = args.browser.resolve(strict=True) if args.browser else None
    playwright = args.playwright.resolve(strict=True) if args.playwright else None
    out = Path(tempfile.mkdtemp(prefix="kanto-web-startup-"))
    print(f"Web startup artifacts: {out}", flush=True)
    env = {key: value for key, value in os.environ.items() if key in (
        "PATH", "LANG", "LC_ALL", "TZ", "LD_LIBRARY_PATH", "FONTCONFIG_FILE",
        "FONTCONFIG_PATH", "SSL_CERT_FILE", "NIX_SSL_CERT_FILE", "SYSTEMROOT")}
    if args.serve_target:
        for key in ("CARGO_HOME", "RUSTUP_HOME", "PKG_CONFIG_PATH", "LIBRARY_PATH", "ORT_LIB_PATH", "ORT_PREFER_DYNAMIC_LINK"):
            if key in os.environ:
                env[key] = os.environ[key]
        env["CARGO_TARGET_DIR"] = str(args.serve_target.resolve(strict=True))
    for key, directory in (("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
                           ("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"),
                           ("XDG_RUNTIME_DIR", "runtime")):
        path = out / directory
        path.mkdir(mode=0o700)
        env[key] = str(path)
    if os.name == "nt":
        env.update(USERPROFILE=env["HOME"], TEMP=env["XDG_RUNTIME_DIR"], TMP=env["XDG_RUNTIME_DIR"])
    env.update({"KANTO_DATA_DIR": str(out / "data"),
                "IP": "127.0.0.1", "PORT": "0",
                "DBUS_SESSION_BUS_ADDRESS": f"unix:path={out}/runtime/no-session-bus"})
    if args.managed:
        with socket.socket() as ipv4:
            ipv4.bind(("127.0.0.1", args.port or 0))
            managed_port = ipv4.getsockname()[1]
            try:
                with socket.socket(socket.AF_INET6) as ipv6:
                    ipv6.bind(("::1", managed_port))
            except OSError as error:
                if error.errno not in (errno.EADDRNOTAVAIL, errno.EAFNOSUPPORT, errno.EPROTONOSUPPORT):
                    raise
        env["KANTO_DAEMON_PORT"] = str(managed_port)
        env["KANTO_TEST_MANAGED"] = "1"
    if args.goals:
        env["KANTO_TEST_GOALS"] = "1"
    # Neither the server nor browser uses the user's proxy/profile configuration.
    for key in list(env):
        if key.lower().endswith("_proxy"):
            env.pop(key)
    if server:
        env["DIOXUS_PUBLIC_PATH"] = str(server.parent / "public")
        command = [str(server), "--managed-daemon" if args.managed else "--standalone"]
        cwd = out
        public_origin = None
    else:
        with socket.socket() as reserve:
            reserve.bind(("127.0.0.1", 0))
            port = reserve.getsockname()[1]
        public_origin = f"http://127.0.0.1:{port}"
        # Exercise dx's normal automatic origin selection, without a test-only
        # KANTO_PUBLIC_ORIGIN override masking the public/private port mismatch.
        command = [resolve_dx(), "serve", "--package", "kanto-web", "--frozen", "--addr", "127.0.0.1", "--port", str(port),
                   "--open", "false", "--interactive", "false", "--watch", "false", "--session-cache-dir", str(out / "dx-session")]
        cwd = Path(__file__).resolve().parents[1]
    log_path = out / "server.log"
    owned = OwnedProcesses()
    process = automation = None
    try:
        with log_path.open("w") as log:
            process = owned.start(command, cwd=cwd, env=env, stdout=log, stderr=log)
        private_origin = wait_for_startup(
            process, log_path, LISTENING, timeout=900 if args.serve_target else 90,
            serve_target=bool(args.serve_target),
        )
        origin = public_origin or private_origin
        (out / "origin.txt").write_text(origin + "\n")
        tests = Path(__file__).resolve().parent / "tests"
        if args.agentfox:
            port = start_agentfox(out, env, owned)
            driver = ["python3", str(tests / "web-startup-agentfox.py"), origin, str(out), str(port)]
        else:
            endpoint = start_chromium(browser, out, env, owned)
            driver = ["node", str(tests / "web-startup.mjs"), str(playwright), endpoint, origin, str(out)]
        automation = owned.start(driver, env=env, cwd=out)
        result = automation.wait(timeout=600 if args.goals else 300)
        if result != 0:
            raise RuntimeError(f"Browser acceptance failed: {result}; inspect {out}")
    finally:
        owned.ignore_interrupts()
        try:
            if os.name != "nt" and automation is not None and automation.poll() is None:
                # Give the driver a short chance to save failure artifacts
                # before stopping it, the browser daemon and the server.
                automation.terminate()
                try:
                    automation.wait(timeout=25)
                except subprocess.TimeoutExpired:
                    pass
        finally:
            stopped = owned.stop()
            if process is not None:
                (out / "cleanup.json").write_text(json.dumps({
                    "owned_server_pid": process.pid, "exit_code": process.returncode,
                    "owned_processes_stopped": stopped,
                }))
            if not stopped:
                raise RuntimeError("Some owned processes did not stop")


if __name__ == "__main__":
    main()
