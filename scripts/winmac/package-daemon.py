#!/usr/bin/env python3
"""The daemon package from a dx web bundle, on any system: the server as kanto-daemon (.exe
on Windows) with its public assets, the notices and the agent SDK helper it ships, then the
bundle manifest its managed start checks. The Linux release packages with
scripts/package-daemon.sh, which also pins the Nix runtime; GitHub's Windows and macOS
runners use this.

Usage: package-daemon.py BUNDLE OUT   (OUT must not exist yet)
"""
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXE = ".exe" if os.name == "nt" else ""
SDK = ROOT / "backend/runtime/src/providers/adapters/claude/agent_sdk"
SDK_FILES = ["bridge.py", "install.py", "release.txt", "requirements.txt", "requirements.lock",
             "README.md"]


def main():
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    bundle, out = Path(sys.argv[1]), Path(sys.argv[2])
    server = bundle / f"server{EXE}"
    if not server.is_file() or not (bundle / "public").is_dir():
        raise SystemExit(f"{bundle} has no server{EXE} and public directory.")
    out.mkdir(parents=True)
    daemon = out / f"kanto-daemon{EXE}"
    shutil.copy2(server, daemon)
    shutil.copytree(bundle / "public", out / "public")
    shutil.copy2(ROOT / "licenses/quickjs.txt", out / "quickjs-LICENSE.txt")
    shutil.copy2(ROOT / "backend/api/src/providers/LICENSE-Lobe-Icons", out / "lobe-icons-LICENSE.txt")
    sdk = out / "providers/claude_agent_sdk"
    sdk.mkdir(parents=True)
    for name in SDK_FILES:
        shutil.copy2(SDK / name, sdk / name)
    subprocess.run([str(daemon), "--write-package-manifest"], check=True)
    print(out)


if __name__ == "__main__":
    main()
