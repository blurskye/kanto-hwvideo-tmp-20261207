#!/usr/bin/env python3
"""Capture the real web app on the builder, with private data and an offline provider.

Run from the worktree root: python3 scripts/capture-web-screens.py
One screen: python3 scripts/capture-web-screens.py --only p10-tool-subagents
Names: python3 scripts/capture-web-screens.py --list
Failures are listed in target/web-screens/failures.txt; other screens continue.
Use --output DIR for an independent gallery.
--only replaces only the requested PNGs, retaining other captures.
Outputs target/web-screens/{desktop,phone}/NAME.png. Packages the production
web server, not a live daemon, and looks at it with the test-only browser in
packaging/web-capture.nix.
"""
import argparse
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile
import time


# The driver uses this status for timeouts or failed scene teardown.
DISCARD_GROUP_EXIT = 2

# PNG stems are the public selection names. Each entry is an independent recipe,
# not a checkpoint in a long regression scenario.
SCREENS = []
THEME_PAIRS = {}


def screen(name, view, layout="desktop", **options):
    SCREENS.append(dict(name=name, view=view, layout=layout, **options))


def theme_pair(dark, light, view, layout="desktop", *, light_options=None, **options):
    screen(dark, view, layout, **options)
    screen(light, view, layout, **(options | {"light": True} | (light_options or {})))
    THEME_PAIRS.update({dark: light, light: dark})


theme_pair("d01-empty-chat", "d01-empty-chat-light", "empty")
theme_pair("d01-empty-chat-dark-resized", "d01-empty-chat-light-resized", "empty", resized=True)
screen("d01-empty-chat-plain", "empty", background="plain")
screen("d01-empty-chat-custom", "empty", background="custom")
screen("d01-plus-menu", "empty", plusMenu=True)
screen("d01-runtime-menu", "empty", runtimeMenu=True)
screen("d01-empty-typed", "empty", draft="Check the holdout split")
for name, phase in (
    ("19-mention-menu", "files"), ("20-mention-lines", "lines"),
    ("21-mention-agent", "agent"), ("22-chips-in-draft", "chips"),
    ("23-mention-shortcuts", "shortcuts"),
):
    screen(name, "mention", phase=phase)
for name, phase in (
    ("23-paste-chip", "paste"), ("24-paste-peek", "peek"),
    ("25-backspace-chip", "backspace"), ("26-recall-up", "recall"),
):
    screen(name, "paste", phase=phase)
for suffix, scroll in (("", 1), ("-middle", 0.5)):
    screen(f"24-paste-peek-short{suffix}", "paste", phase="peek", short=True, scroll=scroll)
    screen(f"20-mention-lines-short{suffix}", "mention", phase="short", short=True, scroll=scroll)
screen("29-sent-with-chips", "sent-chips")
screen("p-sent-with-chips", "sent-chips", "phone")
for name, phase in (
    ("27-quote-button", "quote"),
    ("28-quote-chip-note", "quote-note"),
    ("30-terminal-add-to-chat", "terminal"),
    ("31-terminal-chip-in-composer", "terminal-chip"),
    ("32-editor-add-to-chat-below", "editor"),
    ("33-editor-chip-in-composer", "editor-chip"),
    ("34-sent-editor-terminal-chips", "sent"),
):
    screen(name, "selection", phase=phase)
for layout, prefix in (("desktop", "d"), ("phone", "p")):
    screen(f"{prefix}-schedule-list", "schedule-history", layout, listOnly=True)
    screen(f"{prefix}-schedule-history", "schedule-history", layout)
    screen(f"{prefix}-schedule-run-detail", "schedule-history", layout, detail=True)
    for tab in ("Task", "When", "Limits"):
        screen(f"{prefix}-schedule-editor-{tab.lower()}", "schedule-history", layout, editorTab=tab)
screen("s05-add-to-chat", "settings", section="shortcuts", title="Shortcuts", action="add-to-chat")
screen("d-320-skills-global", "settings", section="skills", title="Skills", globalSkill=True)
screen("p-320-skills-global", "settings", "phone", section="skills", title="Skills", globalSkill=True)
screen("access-menu", "access")
screen("d02-chat-tools", "chat")
for layout, prefix in (("desktop", "d"), ("phone", "p")):
    screen(f"{prefix}-314-spawned-agent", "chat", layout, spawnedAgent=True)
    screen(f"{prefix}-314-dashboard-agent", "dashboard", layout, agentQuestion=True)
screen("d-314-subagents", "subagents")
screen("d-322-bar-working", "subagent-bar")
screen("d-322-bar-mixed", "subagent-bar", mixed=True)
theme_pair("d-322-bar-open", "d-322-bar-open-light", "subagent-bar",
           openSwitcher=True, switches=True, light_options={"switches": False})
screen("d-322-bar-1024", "subagent-bar", width=1024, queueMessage=True)
screen("p-323-bar-working", "subagent-bar", "phone")
screen("p-323-bar-open", "subagent-bar", "phone", openSwitcher=True, tapSwitch=True)
for prefix, layout in (("d", "desktop"), ("p", "phone")):
    screen(f"{prefix}-agent-parent", "subagent-bar", layout, openSwitcher=True, agentParent=True)
    screen(f"{prefix}-agent-previous", "subagent-bar", layout, openSwitcher=True, mixed=True, previousAgent=True)
for name, step in (
    ("d02-question-1", "first"), ("d02-question-2", "second"),
    ("d02-question-other", "other"), ("d02-transcript-answered", "answered"),
    ("d02-question-header", "header"), ("d02-question-dismissed", "dismissed"),
    ("d02-question-folded", "folded"),
):
    screen(name, "question", question=step)
for name, step in (
    ("p02-question-1", "first"), ("p02-question-other", "other"),
    ("p02-question-answered", "answered"), ("p02-question-stopped", "stopped"),
    ("p02-question-compact", "compact"), ("p02-question-dismissed", "dismissed"),
    ("p02-question-folded", "folded"),
):
    screen(name, "question", "phone", question=step)
for prefix, layout in (("d", "desktop"), ("p", "phone")):
    theme_pair(f"{prefix}02-activity-open", f"{prefix}02-activity-light", "chat", layout, activity="open")
    screen(f"{prefix}02-activity-live", "chat", layout, activity="live")
for prefix, layout in (("d", "desktop"), ("p", "phone")):
    screen(f"{prefix}02-run-failed", "chat", layout, notice="failed")
    for suffix, notice in (("retry", "retry"), ("limit-menu", "limit")):
        name = f"{prefix}02-run-{suffix}"
        if layout == "phone":
            theme_pair(f"{name}-dark", name, "chat", layout, notice=notice)
        else:
            screen(name, "chat", layout, notice=notice)
screen("d05-model-picker", "model-picker")
screen("d06-dropdown", "project-picker")
screen("d06b-branch-picker", "branch-picker")
screen("d10-panel-empty", "surface")
screen("d09-panel-open", "browser")
screen("d09-panel-scroll", "browser", scrollSequence=True)
for name, title, options in (
    ("d11-sidebar-bots", "Bots", {}), ("d12-sidebar-projects", "Projects", {}),
    ("d13-sidebar-project-open", "Projects", dict(open=True, dropTargets=True)),
    ("d14-sidebar-chats", "Chats", {}), ("d15-sidebar-hover-gaze", "Bots", dict(hover=True)),
):
    screen(name, "sidebar", title=title, **options)
screen("d14b-chat-rename-failure", "sidebar", title="Chats", renameFailure=True)
for view in ("bots", "chats", "paused", "marked", "edit"):
    name = f"p-321-bot-{view}"
    if view in ("bots", "chats"):
        theme_pair(name, f"{name}-light", "bot-page", "phone", step=view)
    else:
        screen(name, "bot-page", "phone", step=view)
screen("p-316-chat-statuses", "sidebar", "phone", title="Chats", rowStatus=True, phoneStatus=True)
screen("p-316-bot-statuses", "sidebar", "phone", title="Bots", rowStatus=True, phoneStatus=True)
theme_pair("p-317-all-chats", "p-317-all-chats-light", "sidebar", "phone", title="Chats", allChats=True)
theme_pair("d-315-chat-statuses", "d-315-chat-statuses-light", "sidebar", title="Chats", rowStatus=True)
screen("d-315-bot-statuses", "sidebar", title="Bots", rowStatus=True)
screen("d-315-chat-statuses-1024", "sidebar", title="Chats", width=1024, rowStatus=True)
screen("d-315-tab-statuses", "sidebar", title="Chats", rowStatus=True, tabStatus=True)
screen("d16-dashboard", "dashboard", completedTimeline=True, background="plain")
screen("d16b-dashboard-empty", "dashboard", emptyTimeline=True, background="plain")
screen("d16f-dashboard-stop-failure", "dashboard", stopFailure=True, background="plain")
screen("d16f-dashboard-completed", "dashboard", completedTimeline=True)
screen("d16c-dashboard-yesterday", "dashboard", yesterday=True)
for name, section, title in (
    ("s01-general", "general", "General"), ("s02-chat", "chat", "Chat"),
    ("s03-appearance", "appearance", "Appearance"), ("s04-notifications", "notifications", "Notifications"),
    ("s05-shortcuts", "shortcuts", "Shortcuts"), ("s06-providers", "providers", "Providers"),
    ("s07-models", "models", "Models"), ("s08-agents", "agents", "Agents"),
    ("s09-bots", "bots", "Bots"), ("s10-memory", "memory", "Memory"),
    ("s11-media", "media", "Media & voice"), ("s12-usage", "usage", "Usage"),
    ("s13-tools", "tools", "Tools & permissions"), ("s14-extensions", "extensions", "Extensions & MCP"),
    ("s14b-skills", "skills", "Skills"), ("s14c-connectors", "connectors", "Connectors"),
    ("s15-hooks", "hooks", "Hooks"),
    ("s16-editor-terminal", "editor-terminal", "Editor & terminal"), ("s17-browser", "browser", "Browser"),
    ("s18-machines", "machines", "Machines"), ("s19-projects", "projects", "Projects"),
    ("s20-secrets", "secrets", "Secrets"),
    ("s22-data", "data", "Data & updates"),
):
    screen(name, "settings", section=section, title=title)
# The App pages also in light and at 1280 wide.
for name, section, title in (
    ("s01-general", "general", "General"), ("s02-chat", "chat", "Chat"),
    ("s03-appearance", "appearance", "Appearance"), ("s04-notifications", "notifications", "Notifications"),
    ("s05-shortcuts", "shortcuts", "Shortcuts"),
):
    screen(f"{name}-light", "settings", section=section, title=title, light=True)
    screen(f"{name}-1280", "settings", section=section, title=title, width=1280)
# Phone settings: the index, then the App pages.
for name, section, title in (
    ("p20-settings-index", "", "Settings"), ("p20-settings-general", "app", "General"),
    ("p20-settings-appearance", "appearance", "Appearance"),
    ("p20-settings-notifications", "notifications", "Notifications"),
    ("p20-settings-machines", "machines", "Machines"),
):
    theme_pair(name, f"{name}-light", "settings", "phone", section=section, title=title)
for name, options in (("s03-background", {}), ("s03-background-fuji", {"picture": "Red Fuji"})):
    theme_pair(f"{name}-dark", f"{name}-light", "settings",
               section="appearance", title="Appearance", action="background", **options)
screen("s05-shortcut-save", "settings", section="shortcuts", title="Shortcuts", action="shortcut-save")
screen("s22-data-import", "settings", section="data", title="Data & updates", action="open-import")
screen("s22-data-imported", "settings", section="data", title="Data & updates", action="import")
for layout, prefix in (("desktop", "s22"), ("phone", "p22")):
    for phase in ("pending", "refused"):
        screen(f"{prefix}-data-import-{phase}", "settings", layout,
               section="backup-import" if layout == "phone" else "data",
               title="Import & export" if layout == "phone" else "Data & updates",
               action="import", importPhase=phase)
screen("s08-agent-save", "settings", section="agents", title="Agents", action="agent-save")
screen("p08-agent-save", "settings", "phone", section="agents", title="Agents", action="agent-save")
for layout, prefix in (("desktop", "s08"), ("phone", "p08")):
    for phase in ("pending", "refused"):
        screen(f"{prefix}-agent-save-{phase}", "settings", layout, section="agents", title="Agents",
               action="agent-save", agentPhase=phase)
screen("s06b-provider-save-refused", "detail", section="providers", title="Custom Provider", action="provider-save")
screen("p06-provider-refresh-refused", "settings", "phone", section="providers", title="Providers", action="provider-refresh")
screen("s22-data-too-large", "settings", section="data", title="Data & updates", action="too-large")
for name, section, title in (
    ("s08b-agent-detail", "agents", "Sisyphus"),
    ("s06b-provider-detail", "providers", "Local account"),
    ("s07b-pool-detail", "models", "Local models"),
    ("s09b-bot-detail", "bots", "Helper"),
    ("s19b-project-detail", "projects", "Chat screens"),
):
    if section == "bots":
        theme_pair(name, f"{name}-light", "detail", section=section, title=title)
    else:
        screen(name, "detail", section=section, title=title)
screen("s06c-add-connection", "add-provider", section="providers", title="Providers")
screen("s06d-add-connection-method", "add-provider", section="providers", title="Providers", method=True)
screen("p01-chat", "chat", "phone")
theme_pair("p18-bot-new", "p18-bot-new-light", "new-bot", "phone")
screen("p01-empty-chat", "empty", "phone")
screen("03-unread-new-divider-folded", "new-divider")
screen("09-back-new-divider-worked-for", "new-divider", reopen=True)
screen("30-1024-unread-folded", "new-divider", resized=True)
screen("p-new-divider", "new-divider", "phone")
for name, phase in (("44-phone-quote-pill", "quote"), ("45-phone-quote-chip-note", "quote-note"),
                    ("46-phone-quote-in-draft", "quote-draft")):
    screen(name, "selection", "phone", phase=phase)
for name, title in (("p03-nav-bots", "Bots"), ("p04-nav-projects", "Projects"), ("p05-nav-chats", "Chats")):
    screen(name, "sidebar", "phone", title=title)
screen("p11-new-tab", "surface", "phone")
# The side panel and its Editor, after the design mock (port9 web-panel).
theme_pair("d-p9-panel-empty", "d-p9-panel-empty-light", "surface")
theme_pair("d-p9-panel-menu", "d-p9-panel-menu-light", "surface", menu=True)
screen("d-p9-panel-empty-1280", "surface", width=1280, height=800)
for suffix, phase in (("", None), ("-history", "history"), ("-markdown", "markdown"),
                      ("-assist", "assist"), ("-below", "below")):
    theme_pair(f"d-p9-editor{suffix}", f"d-p9-editor{suffix}-light", "editor", editorPhase=phase)
screen("d-p9-editor-1280", "editor", width=1280, height=800)
screen("d-p9-editor-1280-light", "editor", width=1280, height=800, light=True)
screen("p09-tool-editor-light", "editor", "phone", light=True)
screen("p09-tool-editor-files", "editor", "phone", filesSheet=True)
for name, view, options in (
    ("p06-tools-sheet", "tools", {}), ("p06b-tool-menu", "more", {}),
    ("p07-tool-browser", "browser", {}),
    ("p07-tool-browser-recent", "browser", dict(recent=True)),
    ("p08-tool-terminal", "terminal", {}),
    ("p09-tool-editor", "editor", {}),
    ("p10-tool-subagents", "subagents", {}), ("p10-tool-subagents-existing-empty", "subagents", dict(empty=True)),
    ("p12-dashboard", "dashboard", dict(completedTimeline=True)),
    ("p13-dashboard-sheet", "dashboard", dict(runSheet=True)),
    ("p14-dashboard-timeline-pinch", "dashboard", dict(pinch=True)),
    ("p16-chat-codemode-script", "chat", dict(codemodeScript=True)),
    ("p17-bot-open", "bot", {}),
    ("p19-bot-menu", "bot", dict(menu=True)),
    ("p-access-menu", "access", {}),
    ("p-model-picker", "model-picker", {}),
    ("p15-settings-appearance", "settings", dict(section="appearance", title="Appearance")),
):
    if view in ("more", "browser"):
        theme_pair(name, f"{name}-light", view, "phone", **options)
    else:
        screen(name, view, "phone", **options)
# Both layouts list a saved reset under Upkeep; Use reset lives on the Usage page.
theme_pair("p12-dashboard-reset-dark", "p12-dashboard-reset-light", "dashboard", "phone", reset=True)
theme_pair("d16-upkeep-dark", "d16-upkeep-light", "dashboard", reset=True)
# The desktop Dashboard at both window sizes the mock is drawn at.
for width, height in ((1440, 900), (1280, 800)):
    name = f"d16-dashboard-{width}"
    theme_pair(f"{name}-dark", f"{name}-light", "dashboard", completedTimeline=True, schedules=True,
               width=width, height=height, background="plain")

for layout, prefix in (("desktop", "d"), ("phone", "p")):
    for phase in ("failed", "pending", "refused", "accepted"):
        name = f"{prefix}-uf-retry-{phase}"
        theme_pair(f"{name}-dark", f"{name}-light", "retry-turn", layout, phase=phase)

for layout, prefix in (("desktop", "d"), ("phone", "p")):
    for phase in ("row", "edit", "refused", "saved", "menu"):
        name = f"{prefix}-uf-leader-{phase}"
        theme_pair(f"{name}-dark", f"{name}-light", "leader-key", layout,
                   phase=phase, action="leader-save-refused" if phase == "refused" else None)

for layout, prefix in (("desktop", "d"), ("phone", "p")):
    for phase in ("roster", "add-dialog", "add-pending", "add-refused", "added", "default-dialog",
                  "default-pending", "default-refused", "default", "agent-picker", "agent-pending", "agent-refused", "agent",
                  "grant-pending", "grant-refused"):
        name = f"{prefix}-uf-browser-{phase}"
        theme_pair(f"{name}-dark", f"{name}-light", "browser-profiles", layout, phase=phase)


SCREENS_BY_NAME = {item["name"]: item for item in SCREENS}


def select_screens(names):
    if names is None:
        return SCREENS
    return [SCREENS_BY_NAME[name] for name in dict.fromkeys(names)]


def stop_owned_browser(pid_file):
    # The driver already had its chance to close Chromium. A pidfd keeps the
    # signal tied to one process; the start time rejects reused PIDs.
    try:
        pid, started = pid_file.read_text().split()
        pid = int(pid)
        if pid <= 1:
            raise ValueError("Invalid owned browser PID.")
        fd = os.pidfd_open(pid)
        try:
            stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
            if stat[19] == started and stat[0] != "Z":
                signal.pidfd_send_signal(fd, signal.SIGKILL)
                print(f"Capture cleanup: sent SIGKILL to Chromium PID {pid} after the driver exited.", flush=True)
        finally:
            os.close(fd)
    except (FileNotFoundError, ProcessLookupError):
        pass
    finally:
        pid_file.unlink(missing_ok=True)


class CaptureInterrupted(Exception):
    pass


def check_cancelled(cancelled):
    if cancelled():
        raise CaptureInterrupted("Capture interrupted")


def wait_for_child(process, cancelled, timeout=None):
    deadline = None if timeout is None else time.monotonic() + timeout
    while True:
        check_cancelled(cancelled)
        remaining = 0.2 if deadline is None else min(0.2, deadline - time.monotonic())
        if remaining <= 0:
            raise subprocess.TimeoutExpired(process.args, timeout)
        try:
            return process.wait(timeout=remaining)
        except subprocess.TimeoutExpired:
            pass


def stop_process_group(process):
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        process.wait(timeout=20)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait(timeout=5)


def stop_capture(process, browser_pid_file, grace=20):
    try:
        if process.poll() is None:
            # Let the driver's signal handler close Playwright and Chromium.
            process.terminate()
        try:
            process.wait(timeout=grace)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)
    finally:
        if browser_pid_file.exists():
            stop_owned_browser(browser_pid_file)


def groups_for(screens):
    """Give state-changing scenes their own daemon and bound shared batches."""
    shared = []
    isolated = []
    mutating = {
        "mention", "paste", "sent-chips", "selection", "new-divider", "question",
        "new-bot", "bot", "bot-page", "browser", "tools",
        "more", "terminal", "retry-turn", "leader-key", "browser-profiles", "subagent-bar", "branch-picker",
    }
    seeded_sections = {"tools", "extensions", "skills", "hooks"}
    for item in screens:
        if (item["view"] in mutating or item.get("activity") == "live"
                or (item["view"] == "subagents" and item.get("empty"))
                or (item["view"] == "sidebar" and item.get("dropTargets"))
                or item.get("section") in seeded_sections
                or item.get("background") == "custom"
                or any(item.get(key) for key in (
                    "action", "emptyTimeline", "agentQuestion", "stopFailure",
                    "codemodeScript", "notice", "rowStatus", "renameFailure",
                ))):
            isolated.append([item])
        else:
            shared.append(item)
    return [shared[i:i + 32] for i in range(0, len(shared), 32)] + isolated


def run_group(group, root, output, server, driver, toolchain, cancelled):
    check_cancelled(cancelled)
    with tempfile.TemporaryDirectory(prefix="kanto-web-capture-") as directory:
        state = Path(directory)
        # Same isolation as check-web-startup.py: no credentials, proxy, profile,
        # inherited data directory, session bus or fixed listening port.
        env = {key: value for key, value in os.environ.items() if key in (
            "PATH", "LANG", "LC_ALL", "TZ", "LD_LIBRARY_PATH", "FONTCONFIG_FILE",
            "FONTCONFIG_PATH", "SSL_CERT_FILE", "NIX_SSL_CERT_FILE")}
        # The one Kanto setting a capture may choose: the browser streams layers, not video.
        if os.environ.get("KANTO_BROWSER_LAYERS") == "1":
            env["KANTO_BROWSER_LAYERS"] = "1"
        for key, name in (("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
                          ("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"),
                          ("XDG_RUNTIME_DIR", "runtime")):
            path = state / name
            path.mkdir(mode=0o700)
            env[key] = str(path)
        env.update(KANTO_DATA_DIR=str(state / "data"), IP="127.0.0.1", PORT="0",
                   DIOXUS_PUBLIC_PATH=str(server.parent / "public"), RUST_BACKTRACE="1",
                   DBUS_SESSION_BUS_ADDRESS=f"unix:path={state}/runtime/no-session-bus")
        first = group[0]
        if first["view"] == "browser":
            # The kept daemon log then shows each step of the live picture.
            env["RUST_LOG"] = "info,kanto_runtime::browser=trace,kanto_runtime::execution::browser=debug"
        # Terminals and the editor's Git history run supervised commands.
        supervised = any(
            (item["view"] == "selection" and item.get("phase") in ("terminal", "terminal-chip", "sent"))
            or (item["view"] == "editor" and item.get("editorPhase") == "history")
            for item in group)
        driver_env = dict(env)
        if supervised:
            # The runtime checks the real UID's user manager, not the
            # deliberately empty session bus used by the capture daemon.
            probe_env = env | {
                "XDG_RUNTIME_DIR": f"/run/user/{os.getuid()}",
                "DBUS_SESSION_BUS_ADDRESS": f"unix:path=/run/user/{os.getuid()}/bus",
            }
            try:
                probe = subprocess.run(
                    ["systemctl", "--user", "show", "--property=Version", "--value"],
                    env=probe_env, cwd=state, capture_output=True, timeout=3, text=True)
                said = (probe.stderr or probe.stdout).strip()
                print(f"Terminal supervisor ({first['name']}): systemctl exit {probe.returncode}: {said}", flush=True)
                unavailable = (said.splitlines() or ["no reply"])[0] if probe.returncode else None
            except (OSError, subprocess.TimeoutExpired) as error:
                print(f"Terminal supervisor ({first['name']}): {error}", flush=True)
                unavailable = str(error)
            if unavailable:
                # The driver skips these screens with this reason, and only if the
                # daemon then refuses the terminal. It never fakes one.
                driver_env["KANTO_CAPTURE_NO_SUPERVISION"] = f"no user systemd manager: {unavailable[:160]}"
        log_path = state / "server.log"
        cleanup_errors = []
        with log_path.open("w") as log:
            process = subprocess.Popen([str(server), "--standalone"], cwd=state, env=env,
                                       stdout=log, stderr=log, start_new_session=True)
            try:
                origin = None
                for _ in range(900):
                    check_cancelled(cancelled)
                    if process.poll() is not None:
                        raise RuntimeError(f"Owned server exited: {process.returncode}")
                    match = re.search(r"Kanto Bot runtime listening at (http://(?:127\.0\.0\.1|localhost):[0-9]+)",
                                      log_path.read_text())
                    if match:
                        origin = match[1]
                        if int(origin.rsplit(":", 1)[1]) in (8192, 9333):
                            raise RuntimeError("Owned server selected a forbidden port")
                        break
                    time.sleep(0.1)
                if origin is None:
                    raise RuntimeError("Owned server did not become ready")
                check_cancelled(cancelled)
                automation = subprocess.Popen(
                    [str(driver / "node"), str(root / "scripts/fixtures/capture-web-screens.mjs"),
                     str(driver / "package"), str(toolchain / "bin/chromium"),
                     origin, str(state), str(output), json.dumps(group)], cwd=state, env=driver_env, start_new_session=True)
                try:
                    result = wait_for_child(automation, cancelled, timeout=120 + 90 * len(group))
                except CaptureInterrupted:
                    result = None
                finally:
                    # Allow a bounded Chromium launch to establish ownership
                    # before the driver handles a stop received during startup.
                    grace = 50 if cancelled() else 20
                    try:
                        stop_capture(automation, state / "capture-browser.pid", grace=grace)
                    except Exception as error:
                        cleanup_errors.append(f"driver: {error}")
            except CaptureInterrupted:
                raise
            except Exception:
                print(log_path.read_text(errors="replace")[-6000:], flush=True)
                raise
            finally:
                try:
                    stop_process_group(process)
                except Exception as error:
                    cleanup_errors.append(f"server: {error}")
                for error in cleanup_errors:
                    print(f"Capture group cleanup ({group[0]['name']}): {error}", flush=True)
        if first["view"] == "browser" or supervised:
            # Keep the owned daemon's diagnostics even if the UI recovered.
            logs = output / "daemon-logs"
            logs.mkdir(exist_ok=True)
            (logs / f"{first['name']}.log").write_bytes(log_path.read_bytes())
        report = state / "failures.txt"
        if not report.is_file():
            if result is None:
                check_cancelled(cancelled)
            raise RuntimeError(f"Capture driver exited without a report ({result})")
        screenshots = report.read_text()
        if result == DISCARD_GROUP_EXIT:
            for item in group:
                screen_png(output, item).unlink(missing_ok=True)
        if result is not None and (result not in (0, 1) or (result and not screenshots)):
            error = f"capture driver exited with status {result}"
            print(f"Capture group cleanup ({group[0]['name']}): {error}", flush=True)
            cleanup_errors.append(error)
        screenshots += "".join(f"group cleanup ({group[0]['name']}): {error}\n"
                               for error in cleanup_errors)
        return result or int(bool(cleanup_errors)), screenshots


def screen_png(output, item):
    return output / item["layout"] / f"{item['name']}.png"


def screen_skip(output, item):
    # Written by the driver for a screen this machine can't show for real.
    return output / item["layout"] / f"{item['name']}.skipped"


def tally(output, requested):
    """Captured count, skipped screens and missing count. A skipped screen has
    no PNG and its reason on disk; it doesn't fail the run."""
    captured = sum(screen_png(output, item).is_file() for item in requested)
    skipped = [item for item in requested
               if not screen_png(output, item).is_file() and screen_skip(output, item).is_file()]
    return captured, skipped, len(requested) - captured - len(skipped)


def capture_group(group, root, output, server, driver, toolchain, cancelled):
    try:
        return run_group(group, root, output, server, driver, toolchain, cancelled)
    except Exception as error:
        # Only the driver can publish a finished PNG, even if it exits before
        # writing its final failure report.
        unfinished = [item for item in group if not screen_png(output, item).is_file()]
        if isinstance(error, CaptureInterrupted):
            return 1, interrupted(unfinished)
        message = f"Couldn't complete the capture group. Try again. ({error})"
        report = "".join(f"{item['name']}: {message}\n" for item in unfinished)
        if not unfinished:
            report = f"group ({group[0]['name']}): {message}\n"
        print(report, end="", flush=True)
        return 1, report
    finally:
        for item in group:
            screen_png(output, item).with_suffix(".png.tmp").unlink(missing_ok=True)


def selected_screens(only, both_themes, layout):
    requested = [item for item in select_screens(only) if layout is None or item["layout"] == layout]
    if both_themes:
        scenes = {item["name"]: item for item in requested}
        for item in requested:
            name = item["name"]
            other = THEME_PAIRS.get(name)
            if other is not None:
                scenes.setdefault(other, SCREENS_BY_NAME[other])
            else:
                other = f"{name}-light"
                scenes.setdefault(other, dict(item, name=other, light=True))
        requested = list(scenes.values())
    return requested


def write_report(path, reports):
    pending = path.with_suffix(".tmp")
    pending.write_text("".join(reports))
    pending.replace(path)


def interrupted(group):
    return "".join(f'{item["name"]}: Couldn\'t finish the capture. Try again.\n' for item in group)


def run_setup(command, root, cancelled, stdout=None):
    check_cancelled(cancelled)
    process = subprocess.Popen(command, cwd=root, stdout=stdout, start_new_session=True)
    try:
        status = wait_for_child(process, cancelled)
    except BaseException:
        stop_process_group(process)
        raise
    if status:
        raise subprocess.CalledProcessError(status, command)


def capture_gallery(args, requested, root, output, cancelled):
    import fcntl

    # Do not erase unrelated captures during a one-screen check.
    for layout in ("desktop", "phone"):
        (output / layout).mkdir(exist_ok=True)
    for item in requested:
        png = screen_png(output, item)
        png.unlink(missing_ok=True)
        png.with_suffix(".png.tmp").unlink(missing_ok=True)
        screen_skip(output, item).unlink(missing_ok=True)
    failures = output / (f"failures-{args.layout}.txt" if args.layout else "failures.txt")
    groups = groups_for(requested)
    reports = [interrupted(group) for group in groups]
    write_report(failures, reports)
    try:
        # Private galleries can run concurrently, but packaging still uses the
        # workspace's shared DX build and session paths.
        lock_path = root / "target/.web-capture-build.lock"
        lock_path.parent.mkdir(exist_ok=True)
        with lock_path.open("a") as build_lock, tempfile.TemporaryFile() as package:
            while True:
                check_cancelled(cancelled)
                try:
                    fcntl.flock(build_lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except BlockingIOError:
                    time.sleep(0.2)
            run_setup(["bash", "scripts/package-daemon.sh", "--local"], root, cancelled, stdout=package)
            package.seek(0)
            server = Path(package.read().decode().strip()) / "kanto-daemon"
        # A test-only browser to look at the web app with; packages ship none.
        toolchain = Path(subprocess.run(
            ["nix", "build", "--no-link", "--print-out-paths", "--file", str(root / "packaging/web-capture.nix")],
            cwd=root, check=True, capture_output=True, text=True).stdout.strip())
        driver = toolchain / "driver"
        run_setup([str(driver / "node"), str(root / "scripts/fixtures/capture-web-screens.test.mjs")],
                  root, cancelled)
    except CaptureInterrupted:
        print("Web capture interrupted.", flush=True)
        return 1
    except Exception as error:
        message = f"capture setup: {error}"
        write_report(failures, (f"{item['name']}: {message}\n" for item in requested))
        print(message, flush=True)
        return 1

    result = 0
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        jobs = {pool.submit(capture_group, group, root, output, server, driver, toolchain, cancelled):
                index for index, group in enumerate(groups)}
        while jobs:
            if cancelled():
                for job in list(jobs):
                    if job.cancel():
                        del jobs[job]
                if not jobs:
                    break
            done, _ = wait(jobs, timeout=0.2, return_when=FIRST_COMPLETED)
            for job in done:
                status, report = job.result()
                result |= status
                reports[jobs.pop(job)] = report
            if done:
                write_report(failures, reports)
    captured, skipped, missing = tally(output, requested)
    for item in skipped:
        print(f"Skipped {item['layout']}/{item['name']}: {screen_skip(output, item).read_text().strip()}", flush=True)
    print(f"Web captures: {captured} captured, {len(skipped)} skipped, {missing} missing.", flush=True)
    if cancelled():
        print("Web capture interrupted.", flush=True)
    return 1 if cancelled() or result or missing else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--only", nargs="+", choices=[item["name"] for item in SCREENS], metavar="NAME")
    parser.add_argument("--both-themes", action="store_true",
                        help="Capture each requested scene in dark and light")
    parser.add_argument("--layout", choices=("desktop", "phone"), help="Run one layout as an independent shard")
    parser.add_argument("--output", type=Path, help="Use a separate gallery directory")
    parser.add_argument("--jobs", type=int, choices=range(1, 5), default=3,
                        help="Number of independent capture groups to run at once (default: 3)")
    parser.add_argument("--list", action="store_true", help="Print PNG stems without building or starting anything")
    args = parser.parse_args()
    requested = selected_screens(args.only, args.both_themes, args.layout)
    if not requested:
        parser.error("No screens match the requested layout.")
    if args.list:
        print("\n".join(item["name"] for item in requested))
        return 0

    import fcntl

    root = Path(__file__).resolve().parents[1]
    output = (args.output or root / "target/web-screens").resolve()
    output.mkdir(parents=True, exist_ok=True)
    stopping = False

    def cancelled():
        return stopping

    def cancel(_signum, _frame):
        nonlocal stopping
        stopping = True

    previous = {sig: signal.signal(sig, cancel) for sig in (signal.SIGINT, signal.SIGTERM)}
    try:
        with (output / ".capture.lock").open("a") as gallery_lock:
            try:
                fcntl.flock(gallery_lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                print(f"Gallery is in use: {output}. Choose another --output directory.", flush=True)
                return 1
            if cancelled():
                return 1
            return capture_gallery(args, requested, root, output, cancelled)
    finally:
        for sig, handler in previous.items():
            signal.signal(sig, handler)


if __name__ == "__main__":
    raise SystemExit(main())
