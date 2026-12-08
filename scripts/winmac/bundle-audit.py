#!/usr/bin/env python3
"""What the programs and libraries in an app folder load from outside it.

Usage: bundle-audit.py DIR... [--report FILE]

Each DIR is one app (the daemon's package, the engine). Every executable and library
in it is read: on Windows with dumpbin /dependents (imports and delay-loaded imports),
on macOS with otool -L. A dependency is fine when the app has it or it is part of the
operating system; anything else is listed and fails the check, because the package may
need nothing beyond the OS and the GPU driver (which loads at run time, not as an import).
With --report, what each file loads goes to FILE (the package's runtime-dependencies.txt).
"""
import argparse
import os
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

# Visual C++ runtime files: a runner has them in System32 because Visual Studio put them
# there, but a user's machine may not, so they count as outside the OS.
VC_RUNTIME = re.compile(r"^(vcruntime|msvcp|concrt|vccorlib|vcomp|vcamp|mfc\d|atl\d|ucrtbased)", re.I)
MACHO_MAGIC = {b"\xfe\xed\xfa\xce", b"\xfe\xed\xfa\xcf", b"\xce\xfa\xed\xfe",
               b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xbe\xba\xfe\xca"}


def files(root):
    for path in sorted(root.rglob("*")):
        if path.is_file() and not path.is_symlink():
            yield path


def dumpbin():
    vswhere = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)"),
                   "Microsoft Visual Studio", "Installer", "vswhere.exe")
    found = subprocess.run([str(vswhere), "-latest", "-products", "*", "-find",
                            r"VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe"],
                           capture_output=True, text=True, check=True).stdout.splitlines()
    if not found:
        raise SystemExit("no dumpbin.exe in the Visual Studio install")
    return found[0]


def windows_imports(tool, path):
    out = subprocess.run([tool, "/nologo", "/dependents", str(path)],
                         capture_output=True, text=True, check=True).stdout
    return re.findall(r"^\s+(\S+\.(?:dll|exe|drv|sys|ocx|cpl))\s*$", out, re.I | re.M)


def windows_os(name, system32):
    lower = name.lower()
    if lower.startswith(("api-ms-win-", "ext-ms-")):
        return True
    return not VC_RUNTIME.match(lower) and (system32 / name).is_file()


def macos_imports(path):
    out = subprocess.run(["otool", "-L", str(path)], capture_output=True, text=True,
                         check=True).stdout
    return re.findall(r"^\s+(\S.*?) \(compatibility version", out, re.M)


def dependencies(root):
    """Each executable and library of root, with what it loads: [(file, [(kind, name)])],
    kind being "app", "os" or "outside"."""
    inside = {p.name.lower() for p in files(root)}
    found = []
    if sys.platform == "win32":
        tool = dumpbin()
        system32 = Path(os.environ.get("SystemRoot", r"C:\Windows"), "System32")
        for path in files(root):
            if path.suffix.lower() not in (".exe", ".dll"):
                continue
            loads = []
            for name in windows_imports(tool, path):
                if name.lower() in inside:
                    kind = "app"
                else:
                    kind = "os" if windows_os(name, system32) else "outside"
                loads.append((kind, name.lower()))
            found.append((path, loads))
    elif sys.platform == "darwin":
        for path in files(root):
            with open(path, "rb") as f:
                if f.read(4) not in MACHO_MAGIC:
                    continue
            loads = []
            for name in macos_imports(path):
                if name.startswith("@"):
                    # @rpath, @loader_path, @executable_path: the app has to carry it.
                    kind = "app" if Path(name).name.lower() in inside else "outside"
                elif name.startswith(("/System/Library/", "/usr/lib/")):
                    kind = "os"
                else:
                    kind = "outside"
                loads.append((kind, name))
            found.append((path, loads))
    else:
        raise SystemExit("bundle-audit.py reads Windows and macOS apps")
    return found


def report(root, found):
    """runtime-dependencies.txt: what each program and library loads, and from where."""
    system = "Windows" if sys.platform == "win32" else "macOS"
    lines = [
        f"Kanto package for {system}. Every program and library below loads only files of",
        "this package and of the operating system; the GPU driver comes in at run time",
        "through the OS's graphics and media frameworks (Direct3D and Media Foundation on",
        "Windows, Metal and VideoToolbox on macOS). Notices are in share/licenses/; the",
        "engine carries its own (about:license).",
        "",
    ]
    titles = (("app", "from the package"), ("os", "from the OS"),
              ("outside", "NOT in the package and NOT the OS"))
    for path, loads in found:
        lines.append(path.relative_to(root).as_posix())
        for kind, title in titles:
            names = sorted({name for k, name in loads if k == kind})
            if names:
                lines.append(f"  {title}: {', '.join(names)}")
    return "\n".join(lines) + "\n"


def audit(root, report_path=None):
    found = dependencies(root)
    if report_path is not None:
        report_path.write_text(report(root, found), encoding="utf-8")
    users = defaultdict(set)  # (kind, dependency) -> files of the app that load it
    for path, loads in found:
        for kind, name in loads:
            if kind != "app":
                users[(kind, name)].add(path.relative_to(root).as_posix())
    print(f"== {root}: {len(found)} executables and libraries")
    for kind, title in (("os", "From the OS"), ("outside", "NOT in the app and NOT the OS")):
        names = sorted(name for k, name in users if k == kind)
        print(f"{title}: {len(names)}")
        for name in names:
            who = sorted(users[(kind, name)])
            more = f" (+{len(who) - 3} more)" if len(who) > 3 else ""
            print(f"  {name}  <- {', '.join(who[:3])}{more}")
    if not found:
        print(f"::error::{root} has no executables or libraries")
        return False
    outside = sorted(name for k, name in users if k == "outside")
    for name in outside:
        print(f"::error::{root.name}: {name} is loaded from outside the app")
    return not outside


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("dirs", nargs="+", type=Path)
    parser.add_argument("--report", type=Path,
                        help="write runtime-dependencies.txt for the one DIR here")
    args = parser.parse_args()
    if args.report is not None and len(args.dirs) != 1:
        parser.error("--report takes one DIR")
    results = [audit(d, args.report) for d in args.dirs]
    sys.exit(0 if all(results) else 1)


if __name__ == "__main__":
    main()
