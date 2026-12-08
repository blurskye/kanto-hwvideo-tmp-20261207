#!/usr/bin/env python3
"""How many processes one browser session runs, sampled while the launch check works.

Usage: session-processes.py DRIVER STOP OUT

A session is a process started from DRIVER (the package's browser/agentfox) and everything
under it: the engine's parent process and its children. Every two seconds the process
table is read; per session the most processes seen at once are kept, by kind (the
engine's children say theirs on the command line: tab, gpu, rdd, socket, utility...).
Stops when the file STOP exists, writes OUT (JSON) and prints a summary.
"""
import json
import os
import statistics
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

WINDOWS = os.name == "nt"


def table():
    """(pid, ppid, executable, command line) of every process."""
    if WINDOWS:
        script = ("Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, "
                  "ExecutablePath, CommandLine | ConvertTo-Json -Compress")
        out = subprocess.run(["powershell", "-NoProfile", "-Command", script],
                             capture_output=True, text=True, timeout=60).stdout
        rows = json.loads(out or "[]")
        return [(r["ProcessId"], r["ParentProcessId"], r.get("ExecutablePath") or "",
                 r.get("CommandLine") or "") for r in rows]
    def ps(field):
        out = subprocess.run(["ps", "-A", "-o", f"pid=,ppid=,{field}="], capture_output=True,
                             text=True, timeout=60).stdout
        rows = {}
        for line in out.splitlines():
            parts = line.split(None, 2)
            if len(parts) == 3:
                rows[int(parts[0])] = (int(parts[1]), parts[2])
        return rows

    # macOS's comm is the executable's full path; args is the command line.
    executables, commands = ps("comm"), ps("args")
    return [(pid, ppid, executable, commands.get(pid, (0, ""))[1])
            for pid, (ppid, executable) in executables.items()]


def same(path, driver):
    if not path:
        return False
    if WINDOWS:
        return os.path.normcase(os.path.normpath(path)) == driver
    return os.path.realpath(path) == driver


def kind(command, executable, root):
    if root:
        return "agentfox (driver)"
    words = command.split()
    if "-contentproc" in words and words:
        return words[-1].strip('"')
    return f"{Path(executable).name or '?'} (engine parent)" if "agentfox" in executable.lower() \
        else Path(executable).name or "?"


def sample(driver, sessions):
    rows = table()
    children = {}
    for pid, ppid, executable, command in rows:
        children.setdefault(ppid, []).append((pid, executable, command))
    for pid, _ppid, executable, command in rows:
        if not same(executable, driver):
            continue
        kinds = Counter({kind(command, executable, True): 1})
        todo = [pid]
        while todo:
            for child, child_exe, child_command in children.get(todo.pop(), []):
                kinds[kind(child_command, child_exe, False)] += 1
                todo.append(child)
        best = sessions.get(pid)
        if best is None or sum(kinds.values()) > sum(best.values()):
            sessions[pid] = kinds


def main():
    if len(sys.argv) != 4:
        raise SystemExit(__doc__)
    driver, stop, out = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
    driver = (os.path.normcase(os.path.normpath(os.path.abspath(driver))) if WINDOWS
              else os.path.realpath(driver))
    sessions = {}
    while not stop.exists():
        try:
            sample(driver, sessions)
        except (OSError, ValueError, subprocess.SubprocessError) as error:
            print(f"sample failed: {error}", flush=True)
        time.sleep(2)
    counts = [sum(kinds.values()) for kinds in sessions.values()]
    result = {"sessions": len(sessions),
              "processes_per_session": {
                  "min": min(counts, default=0),
                  "median": statistics.median(counts) if counts else 0,
                  "max": max(counts, default=0)},
              "largest": dict(max(sessions.values(), key=lambda k: sum(k.values()),
                                  default=Counter()))}
    out.write_text(json.dumps(result, indent=2))
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
