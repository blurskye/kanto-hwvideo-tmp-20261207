"""Linux daemon loader checks shared by packaging and installation."""
import os
from pathlib import Path
import subprocess

LOADER_VARIABLES = ("LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT", "LD_TRACE_LOADED_OBJECTS")
PT_INTERP = 3


def clean_loader_environment():
    return {key: value for key, value in os.environ.items() if key not in LOADER_VARIABLES}


def program_loader(executable):
    """The loader a 64-bit Linux program names, or None for a static one."""
    with open(executable, "rb") as stream:
        head = stream.read(64)
        if head[:4] != b"\x7fELF" or head[4] != 2 or head[5] != 1:
            raise ValueError(f"{executable} is not a 64-bit Linux program")
        table = int.from_bytes(head[32:40], "little")
        size = int.from_bytes(head[54:56], "little")
        for index in range(int.from_bytes(head[56:58], "little")):
            stream.seek(table + index * size)
            entry = stream.read(size)
            if int.from_bytes(entry[0:4], "little") == PT_INTERP:
                stream.seek(int.from_bytes(entry[8:16], "little"))
                return stream.read(int.from_bytes(entry[32:40], "little")).rstrip(b"\0").decode()
    return None


def check_loader(executable):
    loader = program_loader(executable)
    if loader and not os.path.exists(loader):
        hint = "; on NixOS, turn on programs.nix-ld" if os.path.exists("/etc/NIXOS") else ""
        raise ValueError(f"This system has no {loader}, the loader Kanto starts with{hint}.")


def check_dependencies(executable):
    """Asks this system's loader what EXECUTABLE loads: every library must be found, and
    each one the package brings in lib/ must come from there."""
    check_loader(executable)
    env = clean_loader_environment()
    env.update(LC_ALL="C", LD_TRACE_LOADED_OBJECTS="1")
    # The kernel starts the program's own loader, as at every start.
    listing = subprocess.check_output([executable], env=env, text=True)
    package = executable.parent / "lib"
    brought = {path.name for path in package.iterdir()} if package.is_dir() else set()
    found = 0
    for line in listing.splitlines():
        line = line.strip()
        if not line:
            continue
        name, arrow, target = line.partition(" => ")
        if arrow and target.startswith("not found"):
            raise ValueError(f"This system has no {name}, which Kanto needs.")
        path, address, _ = (target if arrow else name).rpartition(" (0x")
        if not address:
            raise ValueError(f"Unexpected loader line: {line}")
        if name in brought and Path(path).resolve() != (package / name).resolve():
            raise ValueError(f"{name} came from {path}, not the package's lib/.")
        found += 1
    if not found:
        raise ValueError(f"The loader listed no libraries for {executable}")
