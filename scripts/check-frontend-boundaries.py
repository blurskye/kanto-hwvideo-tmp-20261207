#!/usr/bin/env python3
"""R4 dependency guard: frontend packages must not depend on backend owners.

`frontends/client`, `frontends/shared`, the CLI/TUI, the shared platform leaf
and `frontends/graphical/shared` call typed client operations and public
contracts only. Platform entry points may compose the daemon for hosting, never
import its implementation types, and browser/remote graphs must never see
backend API/runtime/daemon or SQL. Server rendering is injected by the daemon
composition; there is no residual API bridge left in the UI.

Run on the VPS beside the cargo boundaries.
"""

from __future__ import annotations

import importlib.util
import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[1]
BACKEND = {"kanto-api", "kanto-runtime", "kanto-daemon"}
DATABASE = {"sqlx", "rusqlite"}
FRONTEND = {
    "kanto-client", "kanto-frontend-shared", "kanto-ui", "kanto-cli", "kanto-desktop-native",
}
# Reuse the existing test-item scanner rather than exempting an API source just
# because a later fixture imports the real client.
_spec = importlib.util.spec_from_file_location("db_boundary", ROOT / "scripts/check-db-boundary.py")
_db_guard = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_db_guard)

CLEAN = {
    "frontends/client/Cargo.toml",
    "frontends/shared/Cargo.toml",
    "frontends/cli/Cargo.toml",
    "frontends/graphical/shared/Cargo.toml",
    "frontends/native/desktop/Cargo.toml",
    "frontends/native/mobile_bridge/Cargo.toml",
    "shared/platform/Cargo.toml",
    "shared/transport/iroh/Cargo.toml",
}

# Platform entry points may compose the daemon for hosting, never import its
# implementation types; wasm/browser graphs must not see it at all.
ENTRY = {
    "frontends/graphical/web/Cargo.toml",
}

# Source scans close the hole a manifest-only check leaves: a crate can reach a
# backend owner without naming it in its own manifest.
SOURCE_SCAN = {
    "frontends/shared/src": BACKEND,
    "frontends/cli/src": BACKEND,
    "frontends/graphical/shared/src": BACKEND,
    "shared/platform/src": BACKEND | FRONTEND,
    "shared/transport/iroh/src": BACKEND | FRONTEND,
    "frontends/graphical/web/src": {"kanto-api", "kanto-runtime"},
    "frontends/native/desktop/src": BACKEND,
    "frontends/native/mobile_bridge/src": BACKEND,
}
SOURCE_SUFFIXES = {".rs", ".toml"}
RUST_CRATE_NAMES = {name.replace("-", "_"): name for name in BACKEND}


def direct_dependencies(manifest: dict, *, production_only: bool = False) -> set[str]:
    names: set[str] = set()
    workspace_dependencies = None
    sections = ("dependencies", "build-dependencies") if production_only else (
        "dependencies", "dev-dependencies", "build-dependencies"
    )
    for owner in (manifest, *manifest.get("target", {}).values()):
        for section in sections:
            for name, value in owner.get(section, {}).items():
                if isinstance(value, dict) and value.get("workspace"):
                    if workspace_dependencies is None:
                        workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())
                        workspace_dependencies = workspace["workspace"]["dependencies"]
                    value = workspace_dependencies[name]
                names.add(value.get("package", name) if isinstance(value, dict) else name)
    return names


def scan_manifest(relative: str, forbidden: set[str] = BACKEND) -> list[str]:
    failures: list[str] = []
    path = ROOT / relative
    if not path.exists():
        return [f"{relative}: missing manifest"]
    manifest = tomllib.loads(path.read_text())
    found = direct_dependencies(manifest) & forbidden
    if found:
        failures.append(f"{relative}: forbidden owner dependency {sorted(found)}")
    features = manifest.get("features", {})
    package_name = manifest.get("package", {}).get("name")
    if "server" in features and package_name in ("kanto-desktop-native", "kanto-mobile-bridge"):
        failures.append(f"{relative}: client-only launcher must not declare a server feature")
    for name, entries in features.items():
        for entry in entries:
            if isinstance(entry, str) and entry.removeprefix("dep:").split("/")[0].rstrip("?") in forbidden:
                failures.append(f"{relative}: feature {name} pulls {entry}")
    return failures


def scan_sources(relative: str, forbidden: set[str], *, production_only: bool = False) -> list[str]:
    failures: list[str] = []
    root = ROOT / relative
    if not root.exists():
        return [f"{relative}: missing source directory"]
    patterns = []
    for crate in forbidden:
        ident = crate.replace("-", "_")
        patterns.append((crate, re.compile(
            rf"(?:\buse\s+{ident}\b|\b{ident}::|\bextern\s+crate\s+{ident}\b|"
            rf'"{crate}/|\b{crate}\s*=)'
        )))
    for path in sorted(root.rglob("*")):
        if path.suffix not in SOURCE_SUFFIXES or not path.is_file():
            continue
        if production_only and _db_guard.is_test_path(path):
            continue
        text = "\n".join(line for _, line in _db_guard.production_lines(path)) if production_only else path.read_text(errors="replace")
        for crate, pattern in patterns:
            if pattern.search(text):
                failures.append(
                    f"{path.relative_to(ROOT)}: forbidden backend reference {crate}"
                )
    return failures


def scan_ingress_manifest() -> list[str]:
    relative = "backend/api/Cargo.toml"
    manifest = tomllib.loads((ROOT / relative).read_text())
    forbidden = direct_dependencies(manifest, production_only=True) & FRONTEND
    failures = [f"{relative}: forbidden production frontend dependency {name}" for name in sorted(forbidden)]
    for name, entries in manifest.get("features", {}).items():
        for entry in entries:
            dependency = entry.removeprefix("dep:").split("/")[0].rstrip("?")
            if dependency in FRONTEND:
                failures.append(f"{relative}: feature {name} pulls frontend calling machinery {entry}")
    return failures


def main() -> int:
    failures: list[str] = []
    for relative in sorted(CLEAN):
        forbidden = BACKEND
        if relative.startswith("shared/"):
            forbidden = forbidden | FRONTEND
        if relative == "frontends/client/Cargo.toml":
            forbidden = forbidden | DATABASE
        failures.extend(scan_manifest(relative, forbidden))

    for relative in sorted(ENTRY):
        # check-client-boundary.sh browser owns the resolved wasm graph,
        # including the daemon that only the server build may compose.
        failures.extend(scan_manifest(relative, {"kanto-api", "kanto-runtime"}))

    for relative, forbidden in sorted(SOURCE_SCAN.items()):
        failures.extend(scan_sources(relative, forbidden))
    failures.extend(scan_ingress_manifest())
    failures.extend(scan_sources("backend/api/src", FRONTEND, production_only=True))
    # SSR presentation is the valid daemon composition exception; canonical
    # installation/lifecycle must use the neutral primitives, not client calling.
    for relative in ("backend/daemon/src/installation.rs", "backend/daemon/src/lifecycle.rs"):
        path = ROOT / relative
        text = "\n".join(line for _, line in _db_guard.production_lines(path))
        if re.search(r"\bkanto_client::", text):
            failures.append(f"{relative}: production installation/lifecycle imports frontend client")

    if failures:
        for failure in failures:
            print(f"FAIL {failure}", file=sys.stderr)
        return 1
    print("frontend dependency boundaries hold")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
