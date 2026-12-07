#!/usr/bin/env python3
"""Processes per browser session while the round's checks run on a runner (linux.yml).

A browser session is one cage the package's daemon starts (PACKAGE/browser/cage) and
everything under it: agentfox, the engine and its content, RDD, socket and utility
processes. A cage with no agentfox under it (the desktop app's own) is not one. Reads /proc
every half second until the STOP file exists, then writes OUT (JSON) and prints each
session's most processes at once, by name.

usage: session-processes.py PACKAGE STOP OUT
"""
import json
import os
import statistics
import sys
import time
from collections import Counter
from pathlib import Path


def processes():
    table = {}
    for entry in os.scandir("/proc"):
        if not entry.name.isdigit():
            continue
        pid = int(entry.name)
        try:
            stat = Path(f"/proc/{pid}/stat").read_text()
        except OSError:
            continue
        try:
            exe = os.readlink(f"/proc/{pid}/exe")
        except OSError:
            exe = ""
        name = stat[stat.index("(") + 1:stat.rindex(")")]
        fields = stat[stat.rindex(")") + 2:].split()
        table[pid] = {"ppid": int(fields[1]), "name": name, "exe": exe,
                      "start": int(fields[19])}
    return table


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__.strip().splitlines()[-1])
    package, stop, out = map(Path, sys.argv[1:])
    cage = str((package / "browser" / "cage").resolve())
    sessions = {}
    samples = 0
    while not stop.exists():
        table = processes()
        children = {}
        for pid, info in table.items():
            children.setdefault(info["ppid"], []).append(pid)
        now = time.time()
        for pid, info in table.items():
            if info["exe"].removesuffix(" (deleted)") != cage:
                continue
            members, todo = [], [pid]
            while todo:
                member = todo.pop()
                members.append(member)
                todo += children.get(member, [])
            names = Counter(table[m]["name"] for m in members if m in table)
            if not any(name.startswith("agentfox") for name in names):
                continue
            session = sessions.setdefault(f"{pid}-{info['start']}", {
                "cage": pid, "first": now, "most": 0, "names": {}})
            session["last"] = now
            if len(members) > session["most"]:
                session["most"] = len(members)
                session["names"] = dict(names)
        samples += 1
        time.sleep(0.5)
    found = sorted(sessions.values(), key=lambda s: s["first"])
    out.write_text(json.dumps({"samples": samples, "sessions": found}, indent=1))
    if not found:
        print(f"No browser session seen in {samples} samples.")
        return
    most = [s["most"] for s in found]
    print(f"{len(found)} browser sessions in {samples} samples; processes at once per "
          f"session: fewest {min(most)}, median {statistics.median(most):g}, most {max(most)}")
    shapes = Counter(tuple(sorted(s["names"].items())) for s in found)
    for shape, count in shapes.most_common(8):
        total = sum(n for _, n in shape)
        listed = ", ".join(f"{name} {n}" for name, n in sorted(shape, key=lambda i: (-i[1], i[0])))
        print(f"  {count} session(s) with {total} processes: {listed}")


if __name__ == "__main__":
    main()
