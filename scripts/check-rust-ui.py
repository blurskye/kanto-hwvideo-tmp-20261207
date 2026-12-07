#!/usr/bin/env python3
"""Reject authored runtime JavaScript in graphical app sources and assets.

This structural release gate is not proof of working browser interactions. It has
no baseline exemptions: existing violations remain failures until replaced.
Build-time tooling and Dioxus-generated browser bootstrap are not app sources.
"""
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
DIRECTORIES = (
    "frontends/graphical/shared/src", "frontends/graphical/shared/assets",
    "frontends/graphical/web/src", "frontends/graphical/web/assets",
)
RUST_INTEROP = re.compile(r"\b(?:eval\s*\(|document\s*::\s*eval\b|(?:Script|script)\s*\{)")
HTML_INTEROP = re.compile(r"<script\b|\bon[a-z]+\s*=|javascript\s*:", re.IGNORECASE)
SCRIPT_SUFFIXES = {".js", ".mjs", ".cjs", ".jsx", ".ts", ".tsx"}


def violations(path):
    if path.suffix in SCRIPT_SUFFIXES:
        return [(1, "authored runtime script asset")]
    pattern = RUST_INTEROP if path.suffix == ".rs" else HTML_INTEROP
    if path.suffix not in {".rs", ".html", ".svg"}:
        return []
    text = path.read_text()
    return [(text.count("\n", 0, match.start()) + 1, "runtime script entry point")
            for match in pattern.finditer(text)]


def main():
    failed = False
    for directory in DIRECTORIES:
        for path in sorted((ROOT / directory).rglob("*")):
            if not path.is_file():
                continue
            for line, reason in violations(path):
                print(f"{path.relative_to(ROOT)}:{line}: {reason}", file=sys.stderr)
                failed = True
    if failed:
        print("Rust-only UI gate FAILED; replace these behaviors, do not silently disable them.",
              file=sys.stderr)
        return 1
    print("No authored runtime JavaScript entry points found; native behavior tests still required.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
