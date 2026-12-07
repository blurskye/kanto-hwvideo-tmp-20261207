#!/usr/bin/env python3
"""Resolve and check the workspace's pinned Dioxus CLI."""
import os
from pathlib import Path
import shutil
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]


def resolve_dx():
    with (ROOT / "Cargo.toml").open("rb") as manifest:
        required = tomllib.load(manifest)["workspace"]["dependencies"]["dioxus"]["version"].removeprefix("=")
    command = os.environ.get("KANTO_DX") or "dx"
    found = shutil.which(command)
    if not found:
        raise SystemExit(f"Use Dioxus CLI {required}; set KANTO_DX to its executable ({command} not found).")
    dx = os.path.abspath(found)
    version = subprocess.check_output([dx, "--version"], text=True).split()
    installed = version[1] if len(version) > 1 else "unknown"
    if installed != required:
        raise SystemExit(f"Use Dioxus CLI {required} (found {installed}); set KANTO_DX to its executable.")
    return dx


if __name__ == "__main__":
    print(resolve_dx())
