#!/usr/bin/env python3
"""Verify bundled libraries and record Nix ELF runtime references."""
import ast
import os
from pathlib import Path
import re
import subprocess
import sys

BUNDLED_CONFIG = {
    "MOZ_SYSTEM_AV1", "MOZ_SYSTEM_DAV1D", "MOZ_SYSTEM_FFI", "MOZ_SYSTEM_ICU",
    "MOZ_SYSTEM_JPEG", "MOZ_SYSTEM_LIBEVENT", "MOZ_SYSTEM_LIBVPX",
    "MOZ_SYSTEM_NSPR", "MOZ_SYSTEM_NSS", "MOZ_SYSTEM_PIXMAN", "MOZ_SYSTEM_PNG",
    "MOZ_SYSTEM_WEBP", "MOZ_SYSTEM_ZLIB", "MOZ_USE_SYSTEM_PIXMAN", "MOZ_NATIVE_ZLIB",
}
REQUIRED_ELF = {"agentfox", "libxul.so", "libnss3.so", "libmozavcodec.so", "libmozavutil.so", "libagentfox_adblock.so"}
SEPARATE_NSPR = {"libnspr4.so", "libplc4.so", "libplds4.so"}
STORE_PATH = re.compile(r"/nix/store/[0-9a-z]{32}-[0-9A-Za-z+._?=-]+")
SYSTEM_PACKAGE = re.compile(
    r"^(?:nss|nspr|icu(?:4c)?|aom|dav1d|libaom|libdav1d|libevent|libwebp|"
    r"libvpx|libjpeg(?:-turbo)?|libpng|zlib|pixman|libffi)(?:-|$)"
)
BUNDLED_SONAME = re.compile(
    r"^lib(?:nss(?:3|util3)|nspr4|plc4|plds4|smime3|ssl3|softokn3|"
    r"icu(?:uc|i18n|data)|aom|dav1d|vpx|webp(?:demux|mux)?|jpeg|png(?:16)?)\.so(?:\.|$)"
)
DYNAMIC = re.compile(r"\((NEEDED|RPATH|RUNPATH)\)[^\n]*\[([^\]]+)\]")
INTERPRETER = re.compile(r"\[Requesting program interpreter: ([^\]]+)\]")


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


def audit_elf(stage, folded):
    store_paths, top_level_elf, errors = set(), set(), []
    for path in sorted(stage.rglob("*")):
        if path.is_symlink() or not path.is_file():
            continue
        with path.open("rb") as handle:
            if handle.read(4) != b"\x7fELF":
                continue
        if path.parent == stage:
            top_level_elf.add(path.name)
        result = subprocess.run(
            ["readelf", "--wide", "--dynamic", "--program-headers", "--", str(path)],
            check=True, stdout=subprocess.PIPE, text=True, encoding="utf-8",
            errors="replace", env={**os.environ, "LC_ALL": "C"},
        )
        store_paths.update(STORE_PATH.findall(" ".join(INTERPRETER.findall(result.stdout))))
        dynamic = DYNAMIC.findall(result.stdout)
        needed = [value for tag, value in dynamic if tag == "NEEDED"]
        for tag, value in dynamic:
            references = STORE_PATH.findall(value)
            store_paths.update(references)
            for reference in references:
                package = Path(reference).name.split("-", 1)[1]
                if not SYSTEM_PACKAGE.match(package):
                    continue
                # The Nix linker wrapper keeps every linked buildInput directory
                # in RUNPATH. Only a directory that resolves one of this ELF's
                # NEEDED libraries actually selects a system copy.
                supplied = [
                    name for name in needed
                    if "/" not in name and any(
                        (Path(reference) / sub / name).exists() for sub in ("lib", "lib64")
                    )
                ]
                if tag == "NEEDED" or supplied:
                    detail = f" ({', '.join(supplied)})" if supplied else ""
                    errors.append(
                        f"{path.name}: {tag} selects system library {reference}{detail}"
                    )
            if tag == "NEEDED" and BUNDLED_SONAME.match(Path(value).name):
                if "/" in value or not (stage / value).is_file():
                    errors.append(f"{path.name}: {tag} {value} is not bundled")
    # MOZ_FOLD_LIBS combines NSPR with NSS instead of shipping three DSOs.
    expected = REQUIRED_ELF if folded else REQUIRED_ELF | SEPARATE_NSPR
    missing = expected - top_level_elf
    if missing:
        errors.append(f"Missing packaged ELF files: {', '.join(sorted(missing))}")
    if not store_paths:
        errors.append("No runtime Nix store paths found in the packaged ELF files")
    return store_paths, errors


def main():
    if len(sys.argv) != 3:
        sys.exit(f"usage: {sys.argv[0]} CONFIG_STATUS PACKAGE_DIRECTORY")
    config_status, stage = map(Path, sys.argv[1:])
    folded, errors = audit_config(config_status)
    paths, elf_errors = audit_elf(stage, folded)
    errors.extend(elf_errors)
    if errors:
        sys.exit("\n".join(sorted(set(errors))))
    (stage / "closure.txt").write_text("\n".join(sorted(paths)) + "\n", encoding="utf-8")
    print(f"Bundled-library audit passed; recorded {len(paths)} Nix runtime roots")


if __name__ == "__main__":
    main()
