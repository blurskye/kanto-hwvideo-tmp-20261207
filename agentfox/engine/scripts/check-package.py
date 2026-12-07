#!/usr/bin/env python3
"""Check the packaged engine (builder-engine.sh, after ./mach package):

  check-package.py CONFIG_STATUS PACKAGE_DIRECTORY ARCH      (ARCH: x86_64 or aarch64)

Firefox's bundled libraries stay its own (no system NSS, NSPR, ICU, codecs...),
the updater's files, the ML runtime (libmozinference, ONNX Runtime) and
closure.txt are gone, and every file passes the compat
checks (agentfox/compat/runtime/check.py): no /nix/store, glibc 2.31, the
standard interpreter, stripped, RUNPATH inside the browser folder. NEEDED is
resolved later, by scripts/package-browser.sh, once browser/lib is beside it.
"""
import ast
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "compat" / "runtime"))
import check  # noqa: E402

BUNDLED_CONFIG = {
    "MOZ_SYSTEM_AV1", "MOZ_SYSTEM_DAV1D", "MOZ_SYSTEM_FFI", "MOZ_SYSTEM_ICU",
    "MOZ_SYSTEM_JPEG", "MOZ_SYSTEM_LIBEVENT", "MOZ_SYSTEM_LIBVPX",
    "MOZ_SYSTEM_NSPR", "MOZ_SYSTEM_NSS", "MOZ_SYSTEM_PIXMAN", "MOZ_SYSTEM_PNG",
    "MOZ_SYSTEM_WEBP", "MOZ_SYSTEM_ZLIB", "MOZ_USE_SYSTEM_PIXMAN", "MOZ_NATIVE_ZLIB",
}
REQUIRED_ELF = {"agentfox", "libxul.so", "libnss3.so", "libmozavcodec.so", "libmozavutil.so"}
SEPARATE_NSPR = {"libnspr4.so", "libplc4.so", "libplds4.so"}
BUNDLED_SONAME = re.compile(
    r"^lib(?:nss(?:3|util3)|nspr4|plc4|plds4|smime3|ssl3|softokn3|"
    r"icu(?:uc|i18n|data)|aom|dav1d|vpx|webp(?:demux|mux)?|jpeg|png(?:16)?)\.so(?:\.|$)"
)
ARCHES = {
    "x86_64": (62, "/lib64/ld-linux-x86-64.so.2"),
    "aarch64": (183, "/lib/ld-linux-aarch64.so.1"),
}
# No updater (pingsender sends its pings; precomplete and removed-files are its
# manifests), no ML runtime (the ML features are off, patch 0033, and mozconfig
# builds without ONNX Runtime), and no Nix closure list.
REMOVED = ("pingsender", "precomplete", "removed-files", "libmozinference.so",
           "libonnxruntime.so", "closure.txt")


def audit_config(config_status):
    # Firefox 152 writes defines and substs as Python dictionaries. Do not run
    # config.status (which imports mozbuild and can regenerate the objdir).
    assignments = {}
    for node in ast.parse(config_status.read_text(encoding="utf-8")).body:
        if not isinstance(node, ast.Assign) or len(node.targets) != 1:
            continue
        target = node.targets[0]
        if isinstance(target, ast.Name) and target.id in {"substs", "defines"}:
            if not isinstance(node.value, ast.Dict):
                raise ValueError(f"{target.id} is not a dictionary in {config_status}")
            # Unrelated entries can use named constants from mozbuild.
            assignments[target.id] = {
                key.value: ast.literal_eval(value)
                for key, value in zip(node.value.keys, node.value.values)
                if isinstance(key, ast.Constant)
                and key.value in BUNDLED_CONFIG | {"MOZ_FOLD_LIBS"}
            }
    if assignments.keys() != {"substs", "defines"}:
        raise ValueError(f"Missing Firefox configuration records in {config_status}")
    errors = [
        f"{section}.{key}={value!r} requests a system library"
        for section, entries in assignments.items()
        for key, value in entries.items()
        if key in BUNDLED_CONFIG and value not in (None, "", False, "0")
    ]
    folded = assignments["substs"].get("MOZ_FOLD_LIBS") not in (None, "", False, "0")
    return folded, errors


def audit_bundled(stage, folded):
    top_level_elf, errors = set(), []
    for path in sorted(stage.rglob("*")):
        if path.is_symlink() or not path.is_file() or not check.is_elf(path):
            continue
        if path.parent == stage:
            top_level_elf.add(path.name)
        for name in check.Elf(path).needed:
            if BUNDLED_SONAME.match(name) and not (stage / name).is_file():
                errors.append(f"{path.relative_to(stage)}: NEEDED {name} is not bundled")
    # MOZ_FOLD_LIBS combines NSPR with NSS instead of shipping three DSOs.
    expected = REQUIRED_ELF if folded else REQUIRED_ELF | SEPARATE_NSPR
    missing = expected - top_level_elf
    if missing:
        errors.append(f"Missing packaged ELF files: {', '.join(sorted(missing))}")
    return errors


def main():
    if len(sys.argv) != 4 or sys.argv[3] not in ARCHES:
        sys.exit(f"usage: {sys.argv[0]} CONFIG_STATUS PACKAGE_DIRECTORY {'|'.join(ARCHES)}")
    config_status, stage = Path(sys.argv[1]), Path(sys.argv[2]).resolve()
    machine, loader = ARCHES[sys.argv[3]]
    folded, errors = audit_config(config_status)
    errors += audit_bundled(stage, folded)
    errors += [f"{name}: still packaged" for name in REMOVED if (stage / name).exists()]
    # The engine is browser/engine in Kanto's package: its RUNPATH reaches browser/lib.
    problems, count = check.check_tree(stage, machine, loader, package=stage.parent, resolve=False)
    errors += problems
    if errors:
        sys.exit("\n".join(sorted(set(errors))))
    print(f"Package audit passed: {count} files")


if __name__ == "__main__":
    main()
