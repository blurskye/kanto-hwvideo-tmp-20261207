#!/usr/bin/env python3
"""One bundle_check.sh run, inside a clean container: what a daemon package loads.

Starts the package's daemon and its browser the way a person's machine does, with
browser_launch_check.py (open, stream, input, sound), browser_latency_check.py
--phone-bridge (the live picture decoded by the phone's pipeline) and its typing check
("é ñ ж 日本 ü" through the tool's viewer and through the phone bridge's), and meanwhile reads
/proc/PID/maps of every process run from the package. Before that, ldd lists what each
ELF file of the package resolves to here. Every library is sorted:

    package     a file of the package
    os          the OS's (glibc, the C++ runtime, name lookups, ALSA), or the system's
                copy of a newer-wins library when the session picked it
    gpu         the GPU driver's: the GL, EGL, GBM and Vulkan front ends, Mesa's and
                NVIDIA's drivers, the VA-API drivers, and what they load
    UNEXPECTED  anything else: a library the package forgot, or the system's copy of
                one the package brings

The package's software GL (browser/lib/fallback/: libglvnd, Mesa's EGL and gbm,
llvmpipe) is for a computer without EGL, GLES or gbm. --software-gl yes says this is
one: the daemon must pick the fallback, cage must load it, and the engine's own GL
probe (glxtest --wayland, run under the package's cage with the loader listing what
it loads) must draw with llvmpipe from the package's files. --software-gl no says the
computer has its own: nothing of lib/fallback/ may load. A system copy of a library
lib/fallback/ brings is the system's, sorted like any other.

Writes report.txt and report.json to OUTPUT. Exit 0: everything ran and nothing was
unexpected; 1: something failed or was unexpected.

Usage: bundle_probe.py PACKAGE TOOL OUTPUT --label LABEL --software-gl yes|no
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from package_libraries import system_library  # noqa: E402

LIBRARY = re.compile(r"\.so(\.[0-9]+)*$")
TESTS = Path(__file__).resolve().parent
FALLBACK = "browser/lib/fallback"
# What the software GL must load from the package to draw: libglvnd's EGL, Mesa's EGL
# vendor library and gbm, and the DRI driver with llvmpipe.
SOFTWARE_GL = ("libEGL.so.1", "libEGL_mesa.so.0", "libgbm.so.1", "swrast_dri.so")


def elf(path):
    with open(path, "rb") as stream:
        return stream.read(4) == b"\x7fELF"


def ldd(path, env):
    """(name, path or None) for each library the loader resolves for PATH."""
    done = subprocess.run(["ldd", str(path)], env=env, capture_output=True, text=True)
    found = []
    for line in done.stdout.splitlines():
        line = line.strip()
        name, arrow, target = line.partition(" => ")
        if arrow and target.startswith("not found"):
            found.append((name, None))
        elif arrow:
            found.append((name, target.rpartition(" (0x")[0] or None))
        elif line.startswith("/"):
            found.append((Path(line.rpartition(" (0x")[0]).name, line.rpartition(" (0x")[0]))
    return found


def candidates(name):
    """NAME and the shorter names a versioned library file answers to: libz.so.1.2.13,
    libz.so.1.2, libz.so.1."""
    while True:
        yield name
        head, dot, tail = name.rpartition(".")
        if not dot or not tail.isdigit() or ".so" not in head:
            return
        name = head


class Sorter:
    """Sorts libraries into package, os, gpu and UNEXPECTED. What the OS's and the
    driver's own libraries load is theirs too, so those are followed first."""

    def __init__(self, package, env):
        self.package = package
        self.env = env
        self.brought = set()
        self.newer = set()
        self.fallback = set()
        for folder, _, files in os.walk(package):
            for name in files:
                if "/newer-wins/" in f"{folder}/":
                    self.newer.add(name)
                elif f"/{FALLBACK}/" in f"{folder}/":
                    self.fallback.add(name)
                else:
                    self.brought.add(name)
        self.brought -= self.newer | self.fallback
        self.closure = {}

    def by_name(self, name):
        for candidate in candidates(name):
            if candidate in self.brought:
                return "UNEXPECTED"
            if candidate in self.newer:
                return "os"
            if candidate in self.fallback:
                # The system's own GL stack, or what its driver loads.
                return system_library(candidate)
            kind = system_library(candidate)
            if kind:
                return kind
        return None

    def follow(self, path, kind):
        if path in self.closure:
            return
        self.closure[path] = kind
        for _, dependency in ldd(path, self.env):
            if dependency and not Path(dependency).resolve().is_relative_to(self.package):
                self.follow(str(Path(dependency).resolve()), kind)

    def sort_all(self, entries):
        """Gives each entry ({"library": soname or None, "path": path or None}) its class."""
        for entry in entries:
            if entry["path"] and not Path(entry["path"]).resolve().is_relative_to(self.package):
                kind = self.by_name(entry["library"] or Path(entry["path"]).name)
                if kind in ("os", "gpu"):
                    self.follow(str(Path(entry["path"]).resolve()), kind)
        for entry in entries:
            entry["class"] = self.sort(entry["library"], entry["path"])

    def sort(self, name, path):
        if path is None:
            return "UNEXPECTED"
        real = Path(path).resolve()
        if real.is_relative_to(self.package):
            return "package"
        return self.by_name(name or real.name) or self.closure.get(str(real), "UNEXPECTED")


def static_audit(package, browser_env, sorter):
    entries = []
    for folder, _, files in os.walk(package):
        for name in sorted(files):
            path = Path(folder) / name
            if not elf(path):
                continue
            under_browser = path.is_relative_to(package / "browser")
            env = browser_env if under_browser else clean_env()
            for library, resolved in ldd(path, env):
                entries.append({"file": str(path.relative_to(package)), "library": library,
                                "path": resolved})
    sorter.sort_all(entries)
    return entries


def clean_env():
    return {key: value for key, value in os.environ.items() if not key.startswith("LD_")}


class Maps(threading.Thread):
    """Every library mapped by a process run from the package, read once a second."""

    def __init__(self, package):
        super().__init__(daemon=True)
        self.package = package
        self.loaded = {}
        self.stopped = threading.Event()

    def run(self):
        while not self.stopped.wait(1):
            self.read()

    def read(self):
        for pid in filter(str.isdigit, os.listdir("/proc")):
            try:
                exe = Path(os.readlink(f"/proc/{pid}/exe"))
                if not exe.is_relative_to(self.package):
                    continue
                lines = Path(f"/proc/{pid}/maps").read_text().splitlines()
            except OSError:
                continue
            program = str(exe.relative_to(self.package))
            for line in lines:
                fields = line.split(maxsplit=5)
                if len(fields) < 6 or not fields[5].startswith("/"):
                    continue
                path = fields[5].removesuffix(" (deleted)")
                if "x" in fields[1] or LIBRARY.search(path):
                    self.loaded.setdefault(path, set()).add(program)


def harness(name, arguments, output, maps, limit, folder=None):
    folder = output / (folder or name)
    folder.mkdir(parents=True, exist_ok=True)
    with (folder / "harness.log").open("w") as log:
        try:
            done = subprocess.run([sys.executable, "-I", str(TESTS / f"{name}.py"), *arguments,
                                   str(folder)], stdout=log, stderr=subprocess.STDOUT,
                                  env=clean_env(), timeout=limit)
            code = done.returncode
        except subprocess.TimeoutExpired:
            code = "timeout"
    maps.read()
    return code


def typing_line(folder):
    """The typing check's line in the tool's report.txt, or None."""
    try:
        text = (folder / "report.txt").read_text(errors="replace")
    except OSError:
        return None
    return next((line for line in text.splitlines() if re.match(r"(pass|FAIL) typing ", line)),
                None)


def software_gl(package, browser, browser_env, output):
    """The engine's GL probe under the package's cage, as a session's engine runs it at
    its start, with the loader writing what each process loads to OUTPUT/software-gl/."""
    folder = output / "software-gl"
    folder.mkdir(parents=True, exist_ok=True)
    display = Path(tempfile.mkdtemp(prefix="kanto-display-"))
    env = {**browser_env, "XDG_RUNTIME_DIR": str(display), "WLR_BACKENDS": "headless",
           "WLR_LIBINPUT_NO_DEVICES": "1", "WLR_RENDERER": "pixman",
           "LD_DEBUG": "files", "LD_DEBUG_OUTPUT": str(folder / "ld")}
    glxtest = Path(browser["engine"]).parent / "glxtest"
    result = {"renderer": None, "loaded": []}
    try:
        done = subprocess.run([browser["cage"], "--", str(glxtest), "--wayland"], env=env,
                              capture_output=True, text=True, timeout=120)
        result["exit"] = done.returncode
        (folder / "glxtest.txt").write_text(done.stdout)
        (folder / "cage.log").write_text(done.stderr)
        lines = done.stdout.splitlines()
        if "RENDERER" in lines[:-1]:
            result["renderer"] = lines[lines.index("RENDERER") + 1]
    except (OSError, KeyError, subprocess.TimeoutExpired) as error:
        result["exit"] = str(error)
    finally:
        shutil.rmtree(display, ignore_errors=True)
    loaded = set()
    for log in folder.glob("ld.*"):
        for found in re.findall(r"calling init: (/\S+)", log.read_text(errors="replace")):
            real = Path(found).resolve()
            if real.is_relative_to(package / FALLBACK):
                loaded.add(str(real.relative_to(package)))
    result["loaded"] = sorted(loaded)
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("package", type=Path)
    parser.add_argument("tool", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--label", required=True)
    parser.add_argument("--software-gl", choices=["yes", "no"], required=True,
                        help="whether this computer lacks EGL, GLES or gbm of its own")
    args = parser.parse_args()
    package, output = args.package.resolve(), args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    report = {"label": args.label, "gpu": os.path.isdir("/dev/dri") and any(
        name.startswith("renderD") for name in os.listdir("/dev/dri"))}
    failures = []
    # A browser session's own directory: the libraries picked here and its settings files.
    session = Path(tempfile.mkdtemp(prefix="kanto-browser-"))
    try:
        return probe(package, args, output, report, failures, session)
    finally:
        shutil.rmtree(session, ignore_errors=True)


def probe(package, args, output, report, failures, session):
    described = subprocess.run([str(package / "kanto-daemon"), "--browser-runtime", str(session)],
                               env=clean_env(), capture_output=True, text=True)
    if described.returncode != 0:
        failures.append(f"the daemon did not start: {described.stderr.strip()}")
        browser = {"environment": {}}
    else:
        browser = json.loads(described.stdout)
    report["browser"] = browser
    browser_env = {**clean_env(), **browser["environment"]}
    expected = args.software_gl == "yes"
    if described.returncode == 0 and browser.get("software_gl") != expected:
        failures.append(f"the daemon {'did not pick' if expected else 'picked'} the package's "
                        "software GL")
    if expected and described.returncode == 0:
        report["software_gl"] = software_gl(package, browser, browser_env, output)
        drawn = report["software_gl"]
        if "llvmpipe" not in (drawn["renderer"] or ""):
            failures.append(f"the engine's GL probe did not draw with llvmpipe: "
                            f"{drawn['renderer'] or drawn['exit']}")
        names = {Path(path).name for path in drawn["loaded"]}
        lacking = [name for name in SOFTWARE_GL if name not in names]
        if lacking:
            failures.append(f"the GL probe did not load {', '.join(lacking)} from {FALLBACK}/")
    sorter = Sorter(package, browser_env)
    report["static"] = static_audit(package, browser_env, sorter)
    maps = Maps(package)
    maps.start()
    # The tool decodes like the phone: the package's video libraries, and libva and libdrm
    # as this session picked them.
    libraries = f"{session / 'newer-wins'}:{package / 'browser/lib'}"
    report["launch"] = harness("browser_launch_check", [
        str(package), str(args.tool), "--label", args.label, "--cycles", "1", "--rounds", "1",
        "--public-url", "none", "--time-limit", "20", "--tool-library-path", libraries,
    ], output, maps, 25 * 60)
    report["latency"] = harness("browser_latency_check", [
        str(package), str(args.tool), "--label", args.label, "--phone-bridge", "--no-sites",
        "--tool-library-path", libraries,
    ], output, maps, 45 * 60)
    # The typing check alone, with the tool's viewer and with the phone bridge's pipeline.
    report["typing"] = {}
    for folder, client in (("typing-viewer", []), ("typing-phone", ["--phone-bridge"])):
        code = harness("browser_latency_check", [
            str(package), str(args.tool), "--label", args.label, "--typing-only", *client,
            "--tool-library-path", libraries,
        ], output, maps, 20 * 60, folder=folder)
        report["typing"][folder] = {"exit": code, "line": typing_line(output / folder)}
    maps.stopped.set()
    report["loaded"] = [{"library": None, "path": path, "programs": sorted(programs)}
                        for path, programs in sorted(maps.loaded.items())]
    sorter.sort_all(report["loaded"])
    if report["launch"] != 0:
        failures.append(f"browser_launch_check: {report['launch']}")
    # 1 is a latency budget missed, which a container may well miss; 2 is no measurement.
    if report["latency"] not in (0, 1):
        failures.append(f"browser_latency_check: {report['latency']}")
    for folder, typed in report["typing"].items():
        if typed["exit"] != 0:
            failures.append(f"{folder}: {typed['line'] or typed['exit']}")
    if not report["loaded"]:
        failures.append("no process ran from the package")
    fallback_loaded = sorted({str(Path(entry["path"]).resolve().relative_to(package))
                              for entry in report["loaded"]
                              if Path(entry["path"]).resolve().is_relative_to(package / FALLBACK)})
    report["fallback_loaded"] = fallback_loaded
    if expected and not fallback_loaded:
        failures.append(f"no process of the package loaded {FALLBACK}/")
    if not expected and fallback_loaded:
        failures.append(f"{FALLBACK}/ loaded although the system has its own GL: "
                        + ", ".join(fallback_loaded))
    unexpected = sorted({f"{entry.get('file', ', '.join(entry.get('programs', [])))}: "
                         f"{entry.get('library') or entry['path']} ({entry['path'] or 'not found'})"
                         for entry in report["static"] + report["loaded"]
                         if entry["class"] == "UNEXPECTED"})
    report["unexpected"] = unexpected
    report["failures"] = failures
    (output / "report.json").write_text(json.dumps(report, indent=1))
    lines = [f"{args.label}: {'GPU' if report['gpu'] else 'no GPU'}",
             f"launch check: {report['launch']}, latency check: {report['latency']}"]
    lines += [f"{folder}: {typed['line'] or 'no typing line (exit ' + str(typed['exit']) + ')'}"
              for folder, typed in report["typing"].items()]
    counts = {}
    for entry in report["loaded"]:
        counts[entry["class"]] = counts.get(entry["class"], 0) + 1
    lines.append("loaded: " + ", ".join(f"{count} {kind}" for kind, count in sorted(counts.items())))
    if expected:
        drawn = report.get("software_gl", {})
        lines.append(f"software GL: {drawn.get('renderer') or 'none'}")
        lines.append("software GL files the GL probe loaded: "
                     + (", ".join(drawn.get("loaded", [])) or "none"))
    lines.append(f"{FALLBACK}/ files mapped by the package's processes: "
                 + (", ".join(fallback_loaded) or "none"))
    lines += [f"FAILED {failure}" for failure in failures]
    lines += [f"UNEXPECTED {entry}" for entry in unexpected]
    (output / "report.txt").write_text("\n".join(lines) + "\n")
    print("\n".join(lines), flush=True)
    return 1 if failures or unexpected else 0


if __name__ == "__main__":
    sys.exit(main())
