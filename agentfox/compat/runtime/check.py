#!/usr/bin/env python3
"""Checks for what Kanto ships on Linux (ELF files built against glibc 2.31).

  check.py TREE --machine 62 --loader /lib64/ld-linux-x86-64.so.2 \
      [--search lib/newer-wins --search lib] [--external SONAME ...] [--rows]

Fails on: a /nix/store reference anywhere (file contents, symlinks, members of
.ja/.jar/.xpi/.zip archives), an ELF file for another machine, a wrong
interpreter, a GLIBC_ symbol version above 2.31 (GLIBCXX_ above 3.4.28 and
CXXABI_ above 1.3.12, GCC 10), GLIBC_PRIVATE or GLIBC_ABI_*, a symbol table or
debug section left in, DT_RPATH, a RUNPATH entry that does not start with
$ORIGIN or leaves TREE, a NEEDED library found nowhere (search directories,
RUNPATH, --external and the computer's own libraries below). --rows also fails
on a file without its row in TREE/runtime-dependencies.txt, a row without its
file, and any GPL licence.

check_tree(package=DIR, resolve=False) checks a part on its own: RUNPATH may
reach anywhere under DIR (the engine directory's RUNPATH reaches browser/lib),
and NEEDED is looked up later, once the part sits in the whole tree.

runtime/assemble.py, engine/scripts/check-package.py and scripts/package-browser.sh
use it.
"""
import argparse
import mmap
import os
import pathlib
import re
import struct
import sys
import zlib

STORE = b"/nix/store/"
STORE_REFERENCE = re.compile(re.escape(STORE) + rb"[A-Za-z0-9._+?=/~-]*")
LIMITS = {"GLIBC_": (2, 31), "GLIBCXX_": (3, 4, 28), "CXXABI_": (1, 3, 12)}
# The computer's own: glibc, and the GPU driver's EGL/GL/gbm (libglvnd, Mesa, NVIDIA),
# which the browser brings only in lib/fallback/, for a computer without any.
GLIBC = frozenset({
    "libc.so.6", "libm.so.6", "libpthread.so.0", "libdl.so.2", "librt.so.1",
    "libresolv.so.2", "libutil.so.1", "libanl.so.1",
    "ld-linux-x86-64.so.2", "ld-linux-aarch64.so.1",
})
GL = frozenset({
    "libEGL.so.1", "libGL.so.1", "libGLX.so.0", "libGLdispatch.so.0",
    "libGLESv2.so.2", "libOpenGL.so.0", "libgbm.so.1",
})
EXTERNAL = GLIBC | GL
ARCHIVES = (".ja", ".jar", ".xpi", ".zip")
ROWS = "runtime-dependencies.txt"
LICENSES = "share/licenses/"
# Runtime-library exceptions that keep a GPL licence from reaching the program.
GPL_EXCEPTIONS = {"GCC-exception-3.1", "GCC-exception-2.0"}

PT_INTERP = 3
SHT_SYMTAB, SHT_DYNAMIC, SHT_GNU_VERNEED = 2, 6, 0x6FFFFFFE
DT_NULL, DT_NEEDED, DT_SONAME, DT_RPATH, DT_RUNPATH = 0, 1, 14, 15, 29


def is_elf(path):
    try:
        with open(path, "rb") as handle:
            return handle.read(4) == b"\x7fELF"
    except OSError:
        return False


class Elf:
    """The parts of a 64-bit little-endian ELF file the checks read."""

    def __init__(self, path):
        self.path = path
        with open(path, "rb") as handle, mmap.mmap(handle.fileno(), 0, access=mmap.ACCESS_READ) as data:
            self._read(data)

    def _read(self, data):
        if data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
            raise ValueError(f"{self.path}: not a 64-bit little-endian ELF file")
        self.type, self.machine = struct.unpack_from("<HH", data, 16)
        phoff, shoff = struct.unpack_from("<QQ", data, 32)
        phentsize, phnum, shentsize, shnum, shstrndx = struct.unpack_from("<HHHHH", data, 54)
        self.interpreter = None
        for index in range(phnum):
            p_type, _, p_offset, _, _, p_filesz = struct.unpack_from("<IIQQQQ", data, phoff + index * phentsize)
            if p_type == PT_INTERP:
                self.interpreter = bytes(data[p_offset:p_offset + p_filesz]).split(b"\0")[0].decode()
        # sh_name, sh_type, sh_flags, sh_addr, sh_offset, sh_size, sh_link, sh_info, ...
        sections = [struct.unpack_from("<IIQQQQIIQQ", data, shoff + index * shentsize) for index in range(shnum)]

        def string(table, offset):
            start = sections[table][4] + offset
            return bytes(data[start:data.find(b"\0", start)]).decode("utf-8", "replace")

        names = [string(shstrndx, section[0]) for section in sections] if shnum else []
        self.needed, self.soname, self.runpath, self.rpath = [], None, None, None
        self.versions = []  # (library, version) pairs this file requires
        for section in sections:
            sh_type, sh_offset, sh_size, sh_link, sh_info = section[1], section[4], section[5], section[6], section[7]
            if sh_type == SHT_DYNAMIC:
                for offset in range(sh_offset, sh_offset + sh_size, 16):
                    tag, value = struct.unpack_from("<qQ", data, offset)
                    if tag == DT_NULL:
                        break
                    if tag == DT_NEEDED:
                        self.needed.append(string(sh_link, value))
                    elif tag == DT_SONAME:
                        self.soname = string(sh_link, value)
                    elif tag == DT_RUNPATH:
                        self.runpath = string(sh_link, value)
                    elif tag == DT_RPATH:
                        self.rpath = string(sh_link, value)
            elif sh_type == SHT_GNU_VERNEED:
                offset = sh_offset
                for _ in range(sh_info):
                    _, count, library, aux, following = struct.unpack_from("<HHIII", data, offset)
                    position = offset + aux
                    for _ in range(count):
                        _, _, _, name, step = struct.unpack_from("<IHHII", data, position)
                        self.versions.append((string(sh_link, library), string(sh_link, name)))
                        position += step
                    if not following:
                        break
                    offset += following
        self.stripped = not any(section[1] == SHT_SYMTAB for section in sections) and not any(
            name.startswith(".debug_") or name.startswith(".zdebug_") for name in names
        )


def version_problems(elf):
    problems = []
    for library, version in elf.versions:
        for prefix, limit in LIMITS.items():
            if not version.startswith(prefix):
                continue
            number = version[len(prefix):]
            if not re.fullmatch(r"[0-9]+(\.[0-9]+)*", number):
                # GLIBC_PRIVATE ties the file to one glibc build, GLIBC_ABI_DT_RELR
                # to glibc 2.36.
                problems.append(f"needs {version} ({library})")
            elif tuple(int(part) for part in number.split(".")) > limit:
                problems.append(f"needs {version} ({library}), above {prefix}{'.'.join(map(str, limit))}")
    return problems


def jar_members(path):
    """(name, contents) for every member of a zip file, Mozilla's optimised jars
    (central directory first, which Python's zipfile rejects) included."""
    data = pathlib.Path(path).read_bytes()
    end = data.rfind(b"PK\x05\x06", max(0, len(data) - 65557))
    if end < 0:
        raise ValueError(f"{path}: no zip end record")
    count, _, position = struct.unpack_from("<HII", data, end + 10)
    for _ in range(count):
        if data[position:position + 4] != b"PK\x01\x02":
            raise ValueError(f"{path}: bad central directory entry at {position}")
        (method,) = struct.unpack_from("<H", data, position + 10)
        (size,) = struct.unpack_from("<I", data, position + 20)
        name_length, extra_length, comment_length = struct.unpack_from("<HHH", data, position + 28)
        (local,) = struct.unpack_from("<I", data, position + 42)
        name = data[position + 46:position + 46 + name_length].decode("utf-8", "replace")
        position += 46 + name_length + extra_length + comment_length
        if data[local:local + 4] != b"PK\x03\x04":
            raise ValueError(f"{path}: {name}: bad local header")
        local_name, local_extra = struct.unpack_from("<HH", data, local + 26)
        start = local + 30 + local_name + local_extra
        raw = data[start:start + size]
        if method == 0:
            yield name, raw
        elif method == 8:
            yield name, zlib.decompress(raw, -15)
        else:
            raise ValueError(f"{path}: {name}: compression method {method}")


def store_problems(path):
    problems = []
    with open(path, "rb") as handle:
        if os.fstat(handle.fileno()).st_size:
            with mmap.mmap(handle.fileno(), 0, access=mmap.ACCESS_READ) as data:
                if data.find(STORE) >= 0:
                    problems.append("names /nix/store")
    if path.name.endswith(ARCHIVES):
        for name, contents in jar_members(path):
            for reference in sorted(set(STORE_REFERENCE.findall(contents))):
                problems.append(f"{name} names {reference.decode('ascii')}")
    return problems


def elf_problems(path, elf, root, machine, loader, search, external, package=None, resolve=True):
    package = package or root
    problems = []
    if elf.machine != machine:
        problems.append(f"machine {elf.machine}, not {machine}")
    if elf.interpreter is not None and elf.interpreter != loader:
        problems.append(f"interpreter {elf.interpreter}, not {loader}")
    problems.extend(version_problems(elf))
    if not elf.stripped:
        problems.append("not stripped (symbol table or debug sections)")
    if elf.rpath is not None:
        problems.append(f"DT_RPATH {elf.rpath} (only DT_RUNPATH)")
    directories = [root / entry for entry in search]
    for entry in filter(None, (elf.runpath or "").split(":")):
        if entry != "$ORIGIN" and not entry.startswith("$ORIGIN/"):
            problems.append(f"RUNPATH entry {entry} does not start with $ORIGIN")
            continue
        directory = pathlib.Path(os.path.normpath(path.parent / entry[len("$ORIGIN"):].lstrip("/")))
        if directory != package and package not in directory.parents:
            problems.append(f"RUNPATH entry {entry} leaves the package")
            continue
        directories.append(directory)
    for name in elf.needed:
        if "/" in name:
            problems.append(f"NEEDED {name} is a path")
        elif resolve and name not in external and not any((directory / name).is_file() for directory in directories):
            problems.append(f"NEEDED {name} is not in the package")
    return problems


def spdx_problems(expression):
    """A row's licence must offer at least one way out of the GPL: LGPL, a GPL
    alternative (A OR GPL) or a runtime exception (GPL WITH GCC-exception) is fine."""
    if "(" in expression or ")" in expression:
        return [f"licence {expression}: write it without parentheses"]
    for alternative in expression.split(" OR "):
        gpl = False
        for term in alternative.split(" AND "):
            licence, _, exception = term.strip().partition(" WITH ")
            if re.match(r"A?GPL-", licence) and exception not in GPL_EXCEPTIONS:
                gpl = True
        if not gpl:
            return []
    return [f"licence {expression} is GPL"]


def row_problems(root, files, allow_missing=()):
    problems = []
    table = root / ROWS
    if not table.is_file():
        return [f"{ROWS} is missing"]
    rows = {}
    for number, line in enumerate(table.read_text(encoding="utf-8").splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        fields = line.split("\t")
        if len(fields) != 5 or not all(fields):
            problems.append(f"{ROWS}:{number}: needs path, component, version, SPDX, source URL")
            continue
        path, component, _, spdx, _ = fields
        if path in rows:
            problems.append(f"{ROWS}:{number}: second row for {path}")
        rows[path] = component
        problems.extend(f"{path}: {problem}" for problem in spdx_problems(spdx))
    for path in sorted(files):
        if path != ROWS and not path.startswith(LICENSES) and path not in rows:
            problems.append(f"{path}: no row in {ROWS}")
    for path in sorted(rows.keys() - files - set(allow_missing)):
        problems.append(f"{path}: row in {ROWS} without a file")
    return problems


def check_tree(root, machine, loader, search=(), external=(), rows=False, allow_missing=(), package=None, resolve=True):
    """Every problem under root, as "path: problem" lines, and the file count."""
    root = pathlib.Path(root).resolve()
    package = pathlib.Path(package).resolve() if package else root
    external = EXTERNAL | set(external)
    problems, files = [], set()
    for directory, subdirectories, names in os.walk(root):
        for name in sorted(names + [entry for entry in subdirectories if os.path.islink(os.path.join(directory, entry))]):
            path = pathlib.Path(directory) / name
            relative = path.relative_to(root).as_posix()
            files.add(relative)
            found = []
            if path.is_symlink():
                target = os.readlink(path)
                resolved = pathlib.Path(os.path.realpath(path))
                if os.path.isabs(target) or (resolved != root and root not in resolved.parents):
                    found.append(f"symlink to {target} leaves the package")
            else:
                found.extend(store_problems(path))
                if is_elf(path):
                    try:
                        found.extend(
                            elf_problems(path, Elf(path), root, machine, loader, search, external, package, resolve)
                        )
                    except (ValueError, struct.error) as error:
                        found.append(str(error))
            problems.extend(f"{relative}: {problem}" for problem in found)
    if rows:
        problems.extend(row_problems(root, files, allow_missing))
    return problems, len(files)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("tree", type=pathlib.Path)
    parser.add_argument("--machine", type=int, required=True, help="e_machine: 62 x86_64, 183 aarch64")
    parser.add_argument("--loader", required=True, help="the only allowed interpreter")
    parser.add_argument("--search", action="append", default=[], help="directory (relative to TREE) on LD_LIBRARY_PATH")
    parser.add_argument("--external", action="append", default=[], help="another soname the computer provides")
    parser.add_argument("--rows", action="store_true", help=f"check {ROWS} and licences too")
    args = parser.parse_args()
    problems, count = check_tree(args.tree, args.machine, args.loader, args.search, args.external, args.rows)
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        sys.exit(f"{args.tree}: {len(problems)} problems")
    print(count)


if __name__ == "__main__":
    main()
