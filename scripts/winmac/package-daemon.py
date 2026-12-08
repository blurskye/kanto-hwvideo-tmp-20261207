#!/usr/bin/env python3
"""The daemon package from a dx web bundle on Windows and macOS, in the layout of
scripts/package-daemon.sh (Linux) and ZC7:

  kanto-daemon[.exe]         the server
  public/                    web assets
  share/licenses/            quickjs, lobe-icons, onnxruntime (LICENSE + ThirdPartyNotices)
  providers/claude_agent_sdk/
  runtime-dependencies.txt   what each program loads, and from where (bundle-audit.py)
  browser/                   with --agentfox and --engine: agentfox[.exe] and, on Windows,
                             engine/ (the engine's own folder), on macOS AgentFox.app
  bundle.json                written last by the daemon, so it lists share/ and browser/

The daemon finds browser/ from its own path. Linux packages with scripts/package-daemon.sh.

Usage: package-daemon.py BUNDLE OUT [--agentfox FILE --engine FOLDER]   (OUT must not exist)
"""
import argparse
import hashlib
import importlib.util
import os
import re
import shutil
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXE = ".exe" if os.name == "nt" else ""
SDK = ROOT / "backend/runtime/src/providers/adapters/claude/agent_sdk"
SDK_FILES = ["bridge.py", "install.py", "release.txt", "requirements.txt", "requirements.lock",
             "README.md"]
# On Windows and macOS ort-sys links pyke's prebuilt ONNX Runtime into the daemon, so its
# notices ship like the Linux package's. ort-sys 2.0.0-rc.13 uses Microsoft's 1.28.0
# (build/download/dist.tsv: ms@1.28.0); a new ort-sys needs these pins moved with it.
ORT_SYS = "2.0.0-rc.13"
ORT_NOTICES = "https://raw.githubusercontent.com/microsoft/onnxruntime/v1.28.0/"
ORT_FILES = {
    "LICENSE": "2f07c72751aed99790b8a4869cf2311df85a860b22ded05fa22803587a48922c",
    "ThirdPartyNotices.txt": "0e07b95f3a8d6230037707c5c4a2b554d12c4cb67369669ac255635528ffcee2",
}


def ort_sys_version():
    lock = (ROOT / "Cargo.lock").read_text()
    found = re.findall(r'^name = "ort-sys"\nversion = "([^"]+)"', lock, re.M)
    return found[0] if len(found) == 1 else None


def ort_notices(target):
    version = ort_sys_version()
    if version is None:
        return
    if version != ORT_SYS:
        raise SystemExit(f"Cargo.lock has ort-sys {version}; move ORT_SYS and the ONNX Runtime "
                         f"notice pins in {Path(__file__).name} to the ONNX Runtime it downloads.")
    target.mkdir(parents=True)
    for name, sha256 in ORT_FILES.items():
        with urllib.request.urlopen(ORT_NOTICES + name, timeout=60) as response:
            data = response.read()
        if hashlib.sha256(data).hexdigest() != sha256:
            raise SystemExit(f"ONNX Runtime {name} does not match its pinned sha256.")
        (target / name).write_bytes(data)


def bundle_audit():
    spec = importlib.util.spec_from_file_location(
        "bundle_audit", Path(__file__).with_name("bundle-audit.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def redist(name):
    """name from the Visual Studio install's redistributable CRT folder (x64, newest)."""
    vswhere = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)"),
                   "Microsoft Visual Studio", "Installer", "vswhere.exe")
    found = subprocess.run([str(vswhere), "-latest", "-products", "*", "-find",
                            rf"VC\Redist\MSVC\**\x64\Microsoft.VC*.CRT\{name}"],
                           capture_output=True, text=True, check=True).stdout.splitlines()
    found = sorted(Path(f) for f in found
                   if f.strip() and not re.search(r"\\(onecore|debug_nonredist)\\", f, re.I))
    if not found:
        raise SystemExit(f"no redistributable {name} in the Visual Studio install")
    return found[-1]


def vc_runtime(out, program):
    """Windows: the Visual C++ runtime DLLs program needs, app-local beside it. The daemon
    links the C runtime as DLLs because ort-sys's prebuilt ONNX Runtime is built for them
    (/MD); ucrtbase and api-ms-win-crt-* are part of Windows 10 and later."""
    audit = bundle_audit()
    tool = audit.dumpbin()
    copied, queue = set(), [program]
    while queue:
        for name in audit.windows_imports(tool, queue.pop()):
            lower = name.lower()
            if audit.VC_RUNTIME.match(lower) and lower not in copied:
                copied.add(lower)
                target = out / lower
                shutil.copy2(redist(name), target)
                queue.append(target)
    if copied:
        print(f"Visual C++ runtime beside {program.name}: {', '.join(sorted(copied))}")


def browser(out, agentfox, engine):
    folder = out / "browser"
    folder.mkdir()
    shutil.copy2(agentfox, folder / f"agentfox{EXE}")
    if sys.platform == "darwin":
        shutil.copytree(engine, folder / "AgentFox.app", symlinks=True)
        program = folder / "AgentFox.app/Contents/MacOS/agentfox"
    else:
        shutil.copytree(engine, folder / "engine", symlinks=True)
        program = folder / f"engine/agentfox{EXE}"
    if not program.is_file():
        raise SystemExit(f"The engine has no {program.relative_to(out)}.")


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("bundle", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--agentfox", type=Path, help="agentfox, built for this system")
    parser.add_argument("--engine", type=Path,
                        help="the engine: its folder on Windows, AgentFox.app on macOS")
    args = parser.parse_args()
    if (args.agentfox is None) != (args.engine is None):
        parser.error("--agentfox and --engine go together")
    bundle, out = args.bundle, args.out
    server = bundle / f"server{EXE}"
    if not server.is_file() or not (bundle / "public").is_dir():
        raise SystemExit(f"{bundle} has no server{EXE} and public directory.")
    out.mkdir(parents=True)
    daemon = out / f"kanto-daemon{EXE}"
    shutil.copy2(server, daemon)
    if os.name == "nt":
        vc_runtime(out, daemon)
    shutil.copytree(bundle / "public", out / "public")
    licenses = out / "share/licenses"
    licenses.mkdir(parents=True)
    # QuickJS is linked into the daemon itself, so its notice ships with it.
    shutil.copy2(ROOT / "licenses/quickjs.txt", licenses / "quickjs.txt")
    # The provider icons embedded in the binary.
    shutil.copy2(ROOT / "backend/api/src/providers/LICENSE-Lobe-Icons", licenses / "lobe-icons.txt")
    ort_notices(licenses / "onnxruntime")
    sdk = out / "providers/claude_agent_sdk"
    sdk.mkdir(parents=True)
    for name in SDK_FILES:
        shutil.copy2(SDK / name, sdk / name)
    if args.agentfox is not None:
        browser(out, args.agentfox, args.engine)
    # What each program loads; anything from outside the package and the OS fails the
    # workflow's own audit step, not the packaging, so the launch check still runs.
    report = out / "runtime-dependencies.txt"
    audit = subprocess.run([sys.executable, "-I", str(Path(__file__).with_name("bundle-audit.py")),
                            str(out), "--report", str(report)])
    if audit.returncode != 0:
        print("::warning::the package loads something from outside it and the OS; "
              "see runtime-dependencies.txt", flush=True)
    if not report.is_file():
        raise SystemExit("bundle-audit.py wrote no runtime-dependencies.txt.")
    subprocess.run([str(daemon), "--write-package-manifest", str(out)], check=True)
    print(f"Packaged {sum(1 for p in out.rglob('*') if p.is_file())} files in {out}.")


if __name__ == "__main__":
    main()
