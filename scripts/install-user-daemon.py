#!/usr/bin/env python3
"""Install a trusted Linux builder package without starting the service."""
import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import stat
import subprocess

from package_dependencies import (
    LOADER_VARIABLES, check_dependencies, check_loader, clean_loader_environment,
)

from managed_api_version import managed_api_version


def command(name):
    executable = shutil.which(name)
    if executable is None:
        raise ValueError(f"Required command is not available: {name}")
    return os.path.abspath(executable)


def xdg_home(variable, fallback):
    configured = Path(os.environ.get(variable, ""))
    return configured if configured.is_absolute() else fallback


def check_destination(path, *, reuse=False):
    if not path.is_absolute() or ".." in path.parts or not re.fullmatch(r"/[A-Za-z0-9_./-]+", str(path)):
        raise ValueError(f"Unsupported installation path: {path}")
    if reuse:
        info = path.lstat()
        if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise ValueError(f"Retained data must be a private directory owned by this user: {path}")
    elif os.path.lexists(path):
        raise ValueError(f"Refusing to replace {path}")
    for parent in reversed(path.parents):
        try:
            info = parent.lstat()
        except FileNotFoundError:
            continue
        if not stat.S_ISDIR(info.st_mode) or info.st_uid not in (0, os.getuid()) or info.st_mode & 0o022:
            raise ValueError(f"Untrusted installation ancestor: {parent}")


def copy_package_files(package, release, files):
    # These descriptors only resolve known paths; they never list directories.
    directory_flags = os.O_PATH | os.O_DIRECTORY | os.O_NOFOLLOW
    with ExitStack() as package_fds:
        root = os.open(package, directory_flags)
        package_fds.callback(os.close, root)
        for name, expected in files.items():
            relative = Path(name)
            if relative.is_absolute() or not relative.parts or ".." in relative.parts:
                raise ValueError(f"Invalid package path: {name}")
            destination = release / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            with ExitStack() as opened:
                parent = root
                for part in relative.parts[:-1]:
                    parent = os.open(part, directory_flags, dir_fd=parent)
                    opened.callback(os.close, parent)
                fd = os.open(relative.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                             dir_fd=parent)
                opened.callback(os.close, fd)
                info = os.fstat(fd)
                remaining = expected["size"]
                if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size != remaining:
                    raise ValueError(f"Package file changed: {name}")
                digest = hashlib.sha256()
                with os.fdopen(fd, "rb", closefd=False) as source, destination.open("xb") as target:
                    while chunk := source.read(min(65536, remaining + 1)):
                        remaining -= len(chunk)
                        if remaining < 0:
                            raise ValueError(f"Package file grew: {name}")
                        digest.update(chunk)
                        target.write(chunk)
                    if remaining != 0 or digest.hexdigest() != expected["sha256"]:
                        raise ValueError(f"Package file changed: {name}")
                    # The browser's and the libraries' programs keep their execute bit.
                    if expected.get("executable"):
                        os.fchmod(target.fileno(), 0o700)


def write_new_file(path, text, cleanup, mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("x") as stream:
        cleanup.callback(path.unlink)
        os.fchmod(stream.fileno(), mode)
        stream.write(text)


def launcher_text(systemctl, xdg_open, curl, timeout, data):
    quote = shlex.quote
    wait = f"""set -e
{quote(systemctl)} --user start kanto.service
until {quote(curl)} --max-time 1 --noproxy '*' --unix-socket {quote(str(data / "daemon.sock"))} -fsS -X POST http://localhost:8192/api/daemon/ready >/dev/null 2>&1; do
    {quote(systemctl)} --user is-active --quiet kanto.service || exit 1
    sleep 0.25
done"""
    return f"""#!/bin/sh
if ! {quote(timeout)} --kill-after=1s 30s /bin/sh -c {quote(wait)}; then
    echo 'Kanto did not become ready; inspect journalctl --user -u kanto.service' >&2
    exit 1
fi
exec {quote(xdg_open)} http://localhost:8192
"""


def data_paths():
    # Same data root precedence as kanto_platform::paths::default_data_dir.
    home = Path.home().resolve(strict=True)
    xdg = os.environ.get("XDG_DATA_HOME", "")
    share = Path(xdg) if os.path.isabs(xdg) else home / ".local/share"
    override = os.environ.get("KANTO_DATA_DIR")
    if override is None:
        return home, share, share / "kanto"
    parts = [part for part in override.split("/") if part]
    if not override.startswith("/") or not parts or any(part in (".", "..") for part in parts):
        raise SystemExit("KANTO_DATA_DIR must name an absolute folder without dot or parent components.")
    return home, share, Path("/").joinpath(*parts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--reuse-data", action="store_true", help="Keep an existing Kanto data directory")
    args = parser.parse_args()
    package = args.package.resolve(strict=True)
    home, share, data = data_paths()
    if home.is_relative_to("/tmp"):
        raise ValueError("Use the real user's HOME, not a preview home.")
    config = xdg_home("XDG_CONFIG_HOME", home / ".config")
    app = share / "kanto-app"
    unit = config / "systemd/user/kanto.service"
    launcher = home / ".local/bin/kanto-open"
    desktop = share / "applications/kanto.desktop"
    for path in (app, unit, launcher, desktop):
        if path.is_relative_to(data) or data.is_relative_to(path):
            raise SystemExit("The data folder must not overlap another installation path.")
    for path in (data, app, unit, launcher, desktop):
        check_destination(path, reuse=path == data and args.reuse_data)
    systemctl, xdg_open, curl, timeout = map(command, ("systemctl", "xdg-open", "curl", "timeout"))
    executable = package / "kanto-daemon"
    info = executable.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise ValueError(f"Expected an unlinked executable: {executable}")
    # This runs the trusted builder executable without starting the daemon.
    # The inventory checks consistency, not the origin of the package itself.
    check_loader(executable)
    inventory = json.loads(subprocess.check_output(
        [executable, "--check-install-package", data], env=clean_loader_environment(), text=True))
    os.umask(0o077)
    with ExitStack() as cleanup:
        app.mkdir(parents=True, mode=0o700)
        cleanup.callback(shutil.rmtree, app)
        release = app / "releases" / inventory["release"]
        release.mkdir(parents=True, mode=0o700)
        files = inventory["files"]
        copy_package_files(package, release, files)
        staged = release / "kanto-daemon"
        staged.chmod(0o700)
        check_dependencies(staged)
        if not args.reuse_data:
            data.mkdir(mode=0o700)
            cleanup.callback(data.rmdir)
        write_new_file(unit, f"""[Unit]
Description=Kanto local AI runtime

[Service]
Type=simple
ExecStart={staged} --managed-daemon
WorkingDirectory={home}
Environment=KANTO_DATA_DIR={data}
Environment=KANTO_PUBLIC_ORIGIN=http://localhost:8192
Environment=KANTO_DAEMON_PORT=8192
UnsetEnvironment={' '.join(LOADER_VARIABLES)} DATABASE_URL
UMask=0077
Restart=on-failure
RestartSec=5
TimeoutStopSec=45

[Install]
WantedBy=default.target
""", cleanup)
        write_new_file(launcher, launcher_text(systemctl, xdg_open, curl, timeout, data), cleanup, mode=0o700)
        write_new_file(desktop, f"""[Desktop Entry]
Type=Application
Name=Kanto Bot
Comment=Local AI conversations and coding tools
Exec={launcher}
Icon=utilities-terminal
Terminal=false
Categories=Development;
""", cleanup)
        subprocess.run([systemctl, "--user", "daemon-reload"], check=True)
        cleanup.pop_all()
    print(json.dumps({"package": str(release), "data": str(data), "unit": str(unit),
                      "launcher": str(launcher), "desktop": str(desktop), "started": False}, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"Could not install Kanto: {error}") from None
