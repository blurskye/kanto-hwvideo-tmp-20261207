#!/usr/bin/env python3.11
"""Install the exact official SDK wheels into a separate, protected helper.

Run on the build/installation host, never during daemon startup. No account,
claude.ai login, project settings or system-wide Claude runtime is consulted.
"""
import argparse
import ctypes
import errno
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import venv

from bridge import CLI_VERSION, PROTOCOL, SDK_VERSION

AT_FDCWD = -100
RENAME_NOREPLACE = 1
RENAME_EXCHANGE = 2


def rename(source, destination, mode):
    libc = ctypes.CDLL(None, use_errno=True)
    renameat2 = getattr(libc, "renameat2", None)
    args = (ctypes.c_int(AT_FDCWD), ctypes.c_char_p(os.fsencode(source)),
            ctypes.c_int(AT_FDCWD), ctypes.c_char_p(os.fsencode(destination)),
            ctypes.c_uint(mode))
    if renameat2 is None:
        # glibc before 2.28 lacks the wrapper. Use the Linux syscall numbers
        # for the 64-bit x86 and ARM ABIs shipped by the pinned SDK.
        number = {"x86_64": 316, "aarch64": 276}.get(os.uname().machine)
        if number is None or ctypes.sizeof(ctypes.c_long) != 8:
            raise OSError(errno.ENOSYS, os.strerror(errno.ENOSYS), str(destination))
        syscall = libc.syscall
        syscall.argtypes = [ctypes.c_long]
        syscall.restype = ctypes.c_long
        result = syscall(number, *args)
    else:
        renameat2.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int,
                              ctypes.c_char_p, ctypes.c_uint]
        renameat2.restype = ctypes.c_int
        result = renameat2(*args)
    if result:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error), str(destination))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data-dir", required=True, type=Path)
    parser.add_argument("--wheelhouse", type=Path,
                        help="Use an existing offline wheelhouse instead of PyPI")
    parser.add_argument("--replace", action="store_true",
                        help="Replace the helper, retaining the previous directory; stop SDK runs first")
    args = parser.parse_args()
    if sys.version_info[:2] != (3, 11) or sys.platform != "linux":
        parser.error("This helper package requires CPython 3.11 on Linux; install python3.11 and its venv support")
    if not args.data_dir.is_absolute():
        parser.error("--data-dir must be an explicit absolute runtime data directory")
    source = Path(__file__).resolve().parent
    destination = args.data_dir / "providers" / "claude-agent-sdk" / SDK_VERSION
    if destination.exists() and not args.replace:
        parser.error("Helper exists. Stop active SDK runs and pass --replace to retain/replace it explicitly")
    destination.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    lock = source / "requirements.lock"
    if not any(line.split()[:1] == ["claude-agent-sdk==" + SDK_VERSION]
               for line in lock.read_text(encoding="utf-8").splitlines()):
        parser.error("The wheel lock does not match the pinned SDK release")
    # The displaced installation already has a unique retention path when the
    # exchange commits, even if this process is interrupted immediately after.
    staging = Path(tempfile.mkdtemp(prefix=destination.name + ".previous-",
                                   dir=destination.parent))
    staged_stat = staging.lstat()
    environment = {"PATH": "/usr/bin:/bin", "HOME": str(staging),
                   "PYTHONNOUSERSITE": "1", "PYTHONDONTWRITEBYTECODE": "1",
                   "PIP_CONFIG_FILE": os.devnull, "PIP_DISABLE_PIP_VERSION_CHECK": "1"}
    try:
        try:
            venv.EnvBuilder(with_pip=True).create(staging / "venv")
        except Exception:
            raise RuntimeError("CPython 3.11 venv/ensurepip is unavailable; install the host's python3.11-venv package") from None
        python = staging / "venv" / "bin" / "python"
        command = [str(python), "-m", "pip", "--isolated", "install", "--no-compile",
                   "--require-hashes", "--only-binary=:all:", "-r", str(lock)]
        if args.wheelhouse:
            command += ["--no-index", "--find-links", str(args.wheelhouse.resolve())]
        else:
            command += ["--index-url", "https://pypi.org/simple"]
        subprocess.run(command, check=True, env=environment)
        for name in ("bridge.py", "release.txt"):
            shutil.copyfile(source / name, staging / name)
        probe = subprocess.run([str(python), str(staging / "bridge.py"), "--probe"],
                               check=True, env=environment, capture_output=True, timeout=20)
        ready = json.loads(probe.stdout)
        if ready != {"type": "ready", "protocol": PROTOCOL, "sdk_version": SDK_VERSION, "cli_version": CLI_VERSION}:
            raise RuntimeError("Installed helper did not validate the exact official SDK and bundled runtime")
        try:
            rename(staging, destination, RENAME_NOREPLACE)
        except FileExistsError:
            if not args.replace:
                parser.error("Another installer published the helper. Pass --replace to replace it explicitly")
            rename(staging, destination, RENAME_EXCHANGE)
        print("Installed and offline-probed official Claude SDK " + SDK_VERSION + " / bundled CLI " + CLI_VERSION)
        print("Helper: " + str(destination))
        print("No provider credentials were read and no inference request was sent.")
    finally:
        try:
            remaining = staging.lstat()
        except FileNotFoundError:
            pass
        else:
            # Only remove our own staging directory, never the previous helper.
            if os.path.samestat(remaining, staged_stat):
                shutil.rmtree(staging)


if __name__ == "__main__":
    main()
