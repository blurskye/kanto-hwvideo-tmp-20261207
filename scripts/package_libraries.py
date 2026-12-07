"""What a Linux package may load: its own files, the OS's and the GPU driver's.

The package scripts check every ELF file of a daemon package or the desktop app's folder
before it ships, and bundle_check.sh's probe sorts what a running daemon and browser
loaded with the same names. Reads the files with binutils' readelf (READELF picks another).

    package_libraries.py check ROOT [--report FILE]   problems, or the machine; FILE gets
                                                      what each ELF file needs
    package_libraries.py loader FILE                  the standard loader for FILE's machine

A library both the package and the GPU driver load sits in a lib/newer-wins/ folder,
named by its soname. No search path may lead there: each start links the newer of it
and the system's copy into a folder of its own and puts that on LD_LIBRARY_PATH
(kanto-platform's newer_wins), so a program needing it finds it either way.
"""
import argparse
import mmap
import os
from pathlib import Path
import re
import subprocess
import sys

MACHINES = {62: "x86_64", 183: "aarch64"}
# The loader every glibc system has at this path (NixOS with nix-ld).
INTERPRETERS = {"x86_64": "/lib64/ld-linux-x86-64.so.2", "aarch64": "/lib/ld-linux-aarch64.so.1"}
# Debian 11 and Ubuntu 20.04: glibc 2.31, and GCC 10's C++ runtime.
FLOORS = {"GLIBC": (2, 31), "GLIBCXX": (3, 4, 28), "CXXABI": (1, 3, 12)}
# The C++ runtime's floors hold only for a file that cannot reach the package's own.
CPP_RUNTIME = "libstdc++.so.6"
# The OS: glibc's libraries, its name-service modules (loaded by name lookups), the C and
# C++ runtimes every glibc desktop has, and ALSA's client library, which goes with the
# system's sound configuration.
OS = {
    "libc.so.6", "libm.so.6", "libmvec.so.1", "libpthread.so.0", "libdl.so.2", "librt.so.1",
    "libresolv.so.2", "libutil.so.1", "libanl.so.1", "libnsl.so.1", "libthread_db.so.1",
    "libBrokenLocale.so.1", "libc_malloc_debug.so.0", "ld-linux-x86-64.so.2",
    "ld-linux-aarch64.so.1", "libgcc_s.so.1", "libstdc++.so.6", "libasound.so.2",
}
OS_PATTERN = re.compile(r"libnss_[A-Za-z0-9_]+\.so\.2|libnss[0-9]*\.so.*|libcrypt\.so\.[12]")
# The GPU driver's front ends a program links against; the driver itself comes with them.
GPU_FRONT_ENDS = {
    "libEGL.so.1", "libGL.so.1", "libGLX.so.0", "libGLESv1_CM.so.1", "libGLESv2.so.2",
    "libOpenGL.so.0", "libGLdispatch.so.0", "libgbm.so.1", "libvulkan.so.1",
}
# The driver: Mesa's and NVIDIA's libraries and the VA-API drivers libva loads by name.
GPU_DRIVER = re.compile(
    r"lib(EGL|GLX)_[^/]+|libgallium[^/]*|libglapi\.so[.0-9]*|[^/]+_dri\.so|[^/]+_drv_video\.so"
    r"|libvulkan_[^/]+\.so|libnvidia[^/]*|libcuda\.so[.0-9]*|libdrm_[a-z0-9]+\.so[.0-9]*"
)
STORE = b"/nix/store/"
NEWER_WINS = "newer-wins"


def system_library(name):
    """'os', 'gpu' or None for a library name the package may take from the system."""
    if name in OS or OS_PATTERN.fullmatch(name):
        return "os"
    if name in GPU_FRONT_ENDS or GPU_DRIVER.fullmatch(name):
        return "gpu"
    return None


def version(text):
    return tuple(int(part) for part in text.split(".") if part.isdigit())


def readelf_environment():
    env = {key: value for key, value in os.environ.items() if not key.startswith("LD_")}
    env["LC_ALL"] = "C"
    return env


def elf_facts(path, readelf="readelf"):
    """The machine, loader, soname, needed libraries, search path and needed version tags of
    an ELF file, or None for any other file."""
    with open(path, "rb") as stream:
        head = stream.read(20)
    if head[:4] != b"\x7fELF":
        return None
    if head[4] != 2 or head[5] != 1:
        raise ValueError(f"{path}: only 64-bit little-endian ELF files are packaged")
    listing = subprocess.run([readelf, "-W", "-l", "-d", "-V", str(path)], env=readelf_environment(),
                             capture_output=True, text=True, check=True).stdout
    interpreter = re.search(r"\[Requesting program interpreter: ([^\]]+)\]", listing)
    needs = {}
    library = None
    in_needs = False
    for line in listing.splitlines():
        if "section '" in line:
            in_needs = "Version needs section" in line
            library = None
            continue
        if not in_needs:
            continue
        found = re.search(r"File: (\S+)", line)
        if found:
            library = found[1]
            continue
        found = re.search(r"Name: (\S+)", line)
        if found and library:
            needs.setdefault(library, set()).add(found[1])
    search = []
    for entry in re.findall(r"\((?:RUNPATH|RPATH)\)\s+Library r(?:un)?path: \[([^\]]*)\]", listing):
        search += [part for part in entry.split(":") if part]
    soname = re.search(r"\(SONAME\)\s+Library soname: \[([^\]]+)\]", listing)
    return {
        "machine": MACHINES.get(int.from_bytes(head[18:20], "little"), "unknown"),
        "interpreter": interpreter[1] if interpreter else None,
        "soname": soname[1] if soname else None,
        "needed": re.findall(r"\(NEEDED\)\s+Shared library: \[([^\]]+)\]", listing),
        "search": search,
        "versions": needs,
    }


def mentions_store(path):
    with open(path, "rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        return data.find(STORE) != -1


def newest(tags, family):
    found = [version(tag[len(family) + 1:]) for tag in tags if tag.startswith(family + "_")
             and re.fullmatch(r"[0-9.]+", tag[len(family) + 1:])]
    return max(found, default=None)


def newer_wins_folder(path, root):
    """The lib/newer-wins/ folder a start of the program at PATH links from: the one
    nearest above it in the package, or None."""
    for folder in path.parents:
        if (folder / "lib" / NEWER_WINS).is_dir():
            return folder / "lib" / NEWER_WINS
        if folder == root:
            return None
    return None


def check(root, readelf="readelf"):
    """Problems that keep the folder at ROOT from running on another Linux, what each ELF
    file needs (for runtime-dependencies.txt), and the machine they are built for. Each
    needed library must be on the file's own search path, in the newer-wins folder its
    start links from, or the OS's or the GPU driver's."""
    root = Path(root).resolve()
    problems, lines, files = [], [], []
    for folder, directories, entries in os.walk(root):
        for name in directories + entries:
            path = Path(folder) / name
            info = path.lstat()
            relative = path.relative_to(root)
            if path.is_symlink():
                problems.append(f"{relative}: a link; the package holds only plain files")
            elif name in entries:
                if not path.is_file():
                    problems.append(f"{relative}: not a regular file")
                elif info.st_nlink != 1:
                    problems.append(f"{relative}: has more than one name")
                else:
                    files.append(path)
    machines = set()
    mentions = []
    for path in sorted(files):
        relative = path.relative_to(root)
        facts = elf_facts(path, readelf)
        if facts is None:
            continue
        machines.add(facts["machine"])
        if mentions_store(path):
            mentions.append(str(relative))
        interpreter = facts["interpreter"]
        if interpreter and interpreter != INTERPRETERS.get(facts["machine"]):
            problems.append(f"{relative}: loader {interpreter}, not {INTERPRETERS.get(facts['machine'])}")
        in_newer_wins = path.parent.name == NEWER_WINS
        if NEWER_WINS in relative.parts[:-1] and not in_newer_wins:
            problems.append(f"{relative}: newer-wins/ holds only libraries, no folders")
        if in_newer_wins and facts["soname"] != path.name:
            problems.append(f"{relative}: a newer-wins library must be named by its soname "
                            f"({facts['soname'] or 'none'})")
        folders = []
        for entry in facts["search"]:
            inside = (path.parent / entry.replace("${ORIGIN}", ".").replace("$ORIGIN", ".")).resolve()
            if not entry.startswith(("$ORIGIN", "${ORIGIN}")) or not inside.is_relative_to(root):
                problems.append(f"{relative}: searches {entry}, outside the package")
            elif inside.name == NEWER_WINS and not in_newer_wins:
                problems.append(f"{relative}: searches {entry}; only a start's own links may "
                                "lead to newer-wins/")
            else:
                folders.append(inside)
        newer = newer_wins_folder(path, root)
        if newer:
            folders.append(newer)
        for name in facts["needed"]:
            if "/" in name:
                problems.append(f"{relative}: needs {name} by path")
            elif system_library(name) is None and not any((folder / name).is_file()
                                                          for folder in folders):
                problems.append(f"{relative}: needs {name}, which is neither on its search path "
                                "nor the OS's or the GPU driver's")
        tags = set().union(*facts["versions"].values()) if facts["versions"] else set()
        brings_cpp = any((folder / CPP_RUNTIME).is_file() for folder in folders)
        for family, floor in FLOORS.items():
            if family != "GLIBC" and brings_cpp:
                continue
            found = newest(tags, family)
            if found and found > floor:
                problems.append(f"{relative}: needs {family}_{'.'.join(map(str, found))}; "
                                f"the floor is {'.'.join(map(str, floor))}")
        glibc = newest(tags, "GLIBC")
        lines.append(f"{relative}: {facts['machine']}; needs {', '.join(facts['needed']) or 'nothing'}"
                     + (f"; glibc {'.'.join(map(str, glibc))}" if glibc else ""))
    if len(machines) > 1:
        problems.append(f"ELF files for more than one machine: {', '.join(sorted(machines))}")
    if mentions:
        lines.append("Files that mention /nix/store (build paths, never loaded): "
                     + ", ".join(mentions))
    return problems, lines, next(iter(machines), None)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=["check", "loader"])
    parser.add_argument("paths", type=Path, nargs="+")
    parser.add_argument("--report", type=Path, help="append what each ELF file needs")
    args = parser.parse_args()
    readelf = os.environ.get("READELF", "readelf")
    if args.command == "loader" and len(args.paths) == 1:
        facts = elf_facts(args.paths[0], readelf)
        if facts is None or facts["machine"] not in INTERPRETERS:
            print(f"{args.paths[0]}: not a program for {' or '.join(INTERPRETERS)}", file=sys.stderr)
            return 1
        print(INTERPRETERS[facts["machine"]])
        return 0
    if args.command != "check" or len(args.paths) != 1:
        parser.error(f"{args.command} takes one path")
    problems, lines, machine = check(args.paths[0], readelf)
    if args.report:
        with args.report.open("a") as report:
            report.write("\n".join(lines) + "\n")
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        return 1
    print(machine or "none")
    return 0


if __name__ == "__main__":
    sys.exit(main())