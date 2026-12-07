#!/usr/bin/env python3
"""Pin the Debian bullseye packages of the compat sysroot.

Reads roots.txt, resolves every root's Depends/Pre-Depends closure in one
snapshot.debian.org timestamp (bullseye, bullseye-updates and bullseye-security;
the newest version of each package wins), and writes <arch>.json: one entry per
.deb with its version, source package, download URLs and SHA-256. sysroot.nix
fetches exactly those files, so the sysroot is the same on every run. A root
written =package is data the runtime ships (fonts, XKB files, schemas): it is
pinned as it is, without its dependencies and even when SKIP lists it. A root
written +package is for the runtime only (the browser's no-GPU fallback: Mesa's
EGL, gbm and software rasterizer): it follows the packages in MESA too, and what
it adds is marked "sysroot": false, so nothing is built against it.

  python3 pin.py amd64 arm64            # rewrite amd64.json and arm64.json
  python3 pin.py --download DIR amd64   # also fetch the .debs into DIR (checked)

Run it again (with a newer SNAPSHOT) only to move the pin; commit the JSON.
"""
import argparse
import hashlib
import json
import lzma
import pathlib
import re
import sys
import urllib.request

SNAPSHOT = "20261201T000000Z"
HERE = pathlib.Path(__file__).resolve().parent
# (archive, suite) pairs. The newest version of a package across them wins.
SUITES = [
    ("debian", "bullseye"),
    ("debian", "bullseye-updates"),
    ("debian-security", "bullseye-security"),
]
# Mirrors that keep bullseye's pool, tried in this order by fetchurl.
MIRRORS = [
    "https://snapshot.debian.org/archive/{archive}/" + SNAPSHOT + "/",
    "https://archive.debian.org/{archive}/",
]
# Never followed: maintainer-script machinery, daemons, themes and data that a
# sysroot has no use for. sysroot.nix keeps only /lib, /usr/lib, /usr/include and
# /usr/share/pkgconfig, so these would only add downloads. shared-mime-info is not
# among them: gdk-pixbuf-2.0.pc requires its shared-mime-info.pc.
SKIP = {
    "adduser", "alsa-topology-conf", "alsa-ucm-conf", "bash", "coreutils", "dbus",
    "dbus-session-bus", "dbus-user-session", "dbus-x11", "dconf-service", "debconf",
    "debconf-2.0", "default-dbus-session-bus", "dmsetup", "dpkg", "fontconfig",
    "fontconfig-config", "fonts-dejavu-core", "fonts-freefont-ttf", "fonts-liberation",
    "gcc-10-base", "gsfonts-x11", "gtk-update-icon-cache", "hicolor-icon-theme",
    "adwaita-icon-theme", "init-system-helpers", "install-info", "jackd", "jackd2",
    "libc-bin", "libc-dev-bin", "libglib2.0-data", "libgtk-3-bin", "libgtk-3-common",
    "libpam-modules", "libpam-modules-bin", "libpam-runtime", "libpam-systemd",
    "librsvg2-common", "libsndio7.0-common", "login", "lsb-base", "mount", "netbase",
    "passwd", "perl", "perl-base", "procps", "pulseaudio", "python3", "python3-minimal",
    "qjackctl", "readline-common", "sensible-utils", "systemd",
    "systemd-sysv", "ttf-bitstream-vera", "tzdata", "ucf", "udev", "util-linux",
    "x11-common", "xdg-user-dirs", "xkb-data",
    # GLX and lm-sensors' configuration file: the fallback needs neither.
    "libglx-mesa0", "libsensors-config",
}
# Mesa itself: the GPU driver stack is the computer's own (libglvnd's dispatch
# libraries stay, for linking). Its LLVM, z3, DRM helpers and the Vulkan loader its
# DRI drivers link come with it. Only the +roots follow these, for the fallback the
# browser uses on a computer without any.
MESA = {
    "libegl-mesa0", "libgbm1", "libgl1-mesa-dri", "libglapi-mesa", "libllvm11", "libz3-4",
    "libsensors5", "libelf1", "libdrm-amdgpu1", "libdrm-intel1", "libdrm-nouveau2",
    "libdrm-radeon1", "libpciaccess0", "libvulkan1",
}


def fetch(url):
    with urllib.request.urlopen(url, timeout=300) as response:
        return response.read()


def stanzas(text):
    for block in text.split("\n\n"):
        fields, key = {}, None
        for line in block.splitlines():
            if line.startswith((" ", "\t")) and key:
                fields[key] += "\n" + line.strip()
            elif ":" in line:
                key, _, value = line.partition(":")
                fields[key] = value.strip()
        if "Package" in fields:
            yield fields


def version_key(version):
    """dpkg's version ordering as a sortable key."""
    epoch, rest = version.split(":", 1) if ":" in version else ("0", version)
    upstream, revision = rest.rsplit("-", 1) if "-" in rest else (rest, "0")

    def order(char):
        if char == "~":
            return -1
        return ord(char) if char.isalpha() else ord(char) + 256

    def part(text):
        out = []
        while text:
            alpha = re.match(r"[^0-9]*", text).group(0)
            text = text[len(alpha):]
            out.append(tuple(order(char) for char in alpha) + (0,))
            digits = re.match(r"[0-9]*", text).group(0)
            text = text[len(digits):]
            out.append((int(digits or 0),))
        return out

    return (int(epoch), part(upstream), part(revision))


def load(arch, cache):
    packages = {}
    for archive, suite in SUITES:
        name = cache / f"{suite}-{arch}-Packages"
        if not name.exists():
            base = MIRRORS[0].format(archive=archive)
            name.write_bytes(lzma.decompress(fetch(f"{base}dists/{suite}/main/binary-{arch}/Packages.xz")))
        for fields in stanzas(name.read_text()):
            fields["_archive"] = archive
            current = packages.get(fields["Package"])
            if current is None or version_key(fields["Version"]) > version_key(current["Version"]):
                packages[fields["Package"]] = fields
    provides = {}
    for fields in packages.values():
        for item in fields.get("Provides", "").split(","):
            virtual = item.strip().split(" ")[0]
            if virtual:
                provides.setdefault(virtual, []).append(fields["Package"])
    return packages, provides


def resolve(roots, packages, provides, skip, chosen=None):
    """ROOTS and their closure, added to CHOSEN (whose packages count as there)."""
    chosen, queue = dict(chosen or {}), list(reversed(roots))
    while queue:
        name = queue.pop()
        if name in chosen or name in skip:
            continue
        if name not in packages:
            real = sorted(provides.get(name, []))
            if not real:
                raise SystemExit(f"Unknown package: {name}")
            if any(candidate in chosen for candidate in real):
                continue
            name = real[0]
            if name in chosen or name in skip:
                continue
        fields = packages[name]
        chosen[name] = fields
        for key in ("Pre-Depends", "Depends"):
            for clause in fields.get(key, "").split(","):
                options = [re.sub(r"[\s(].*", "", option.strip()).split(":")[0] for option in clause.split("|")]
                options = [option for option in options if option]
                if not options or any(option in chosen for option in options):
                    continue
                queue.append(next((option for option in options if option in packages), options[0]))
    return chosen


def entry(fields, sysroot=True):
    source_name, _, source_version = fields.get("Source", fields["Package"]).partition(" ")
    return ({} if sysroot else {"sysroot": False}) | {
        "package": fields["Package"],
        "version": fields["Version"],
        "architecture": fields["Architecture"],
        "source": source_name,
        "source_version": source_version.strip("()") or fields["Version"],
        "urls": [mirror.format(archive=fields["_archive"]) + fields["Filename"] for mirror in MIRRORS],
        "sha256": fields["SHA256"],
        "size": int(fields["Size"]),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--download", type=pathlib.Path, help="also fetch and check the .debs here")
    parser.add_argument("--cache", type=pathlib.Path, help="keep the Packages indexes here")
    parser.add_argument("arches", nargs="+", choices=["amd64", "arm64"])
    args = parser.parse_args()
    roots = [line.split("#")[0].strip() for line in (HERE / "roots.txt").read_text().splitlines()]
    data = [root[1:] for root in roots if root.startswith("=")]
    runtime = [root[1:] for root in roots if root.startswith("+")]
    roots = [root for root in roots if root and not root.startswith(("=", "+"))]
    cache = args.cache or pathlib.Path(".")
    cache.mkdir(parents=True, exist_ok=True)
    for arch in args.arches:
        packages, provides = load(arch, cache)
        chosen = resolve(roots, packages, provides, SKIP | MESA)
        for name in data:
            if name not in packages:
                raise SystemExit(f"Unknown package: {name}")
            chosen.setdefault(name, packages[name])
        everything = resolve(runtime, packages, provides, SKIP, chosen)
        entries = [entry(everything[name], name in chosen) for name in sorted(everything)]
        document = {"snapshot": SNAPSHOT, "packages": entries}
        (HERE / f"{arch}.json").write_text(json.dumps(document, indent=1) + "\n")
        print(f"{arch}: {len(entries)} packages, {sum(e['size'] for e in entries) // 1048576} MiB", file=sys.stderr)
        if args.download:
            target = args.download / arch
            target.mkdir(parents=True, exist_ok=True)
            for item in entries:
                path = target / item["urls"][0].rsplit("/", 1)[1]
                for url in item["urls"]:
                    if path.exists():
                        break
                    try:
                        path.write_bytes(fetch(url))
                    except OSError as error:
                        print(f"{url}: {error}", file=sys.stderr)
                if hashlib.sha256(path.read_bytes()).hexdigest() != item["sha256"]:
                    raise SystemExit(f"SHA-256 mismatch: {path}")


if __name__ == "__main__":
    main()
