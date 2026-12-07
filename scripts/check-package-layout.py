#!/usr/bin/env python3
"""Verify relocated package paths resolve for workspace and tooling builds.

Structural source check only: manifests, path dependencies, Dioxus/Tailwind and
asset inputs, and relative Rust includes. Never compiles, generates CSS or starts
a runtime. Run from the workspace root or via scripts/check-foundations.sh.
"""
from collections import deque
import os
from pathlib import Path
import re
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
DEPENDENCY_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")
MACROS = {"include", "include_str", "include_bytes", "asset"}
DELIMITERS = {"(": ")", "[": "]", "{": "}"}
OUTPUT_DIRS = {"target", "node_modules", ".git"}
RUST_TOKEN = re.compile(
    r'(?P<skip>\s+|//[^\n]*)|(?P<comment>/\*)'
    r'|(?P<raw>(?:br|cr|r)(?P<hashes>#{0,255})")'
    r'|(?P<cooked>[bc]?"(?:\\[\s\S]|[^"\\])*")'
    r"|(?P<char>b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\\n])')"
    r'|(?P<ident>(?:r#)?[^\W\d]\w*)|(?P<other>.)'
)
BLOCK_DELIMITER = re.compile(r"/\*|\*/")
STRING_ESCAPE = re.compile(r'\\(x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|\n[ \t\n\r]*|.)')


def load(path):
    with path.open("rb") as stream:
        return tomllib.load(stream)


def path_entries(section):
    for name, value in section.items():
        if isinstance(value, dict) and "path" in value:
            yield name, value["path"]


def check_manifest(root, manifest, errors, counts):
    package = load(manifest)
    base = manifest.parent
    counts["manifests"] += 1
    build = package.get("package", {}).get("build")
    if build:
        if (base / build).is_file():
            counts["build_scripts"] += 1
        else:
            errors.append(f"{manifest.relative_to(root)}: build script {build} does not resolve")
    tables = [package.get(name, {}) for name in DEPENDENCY_TABLES]
    for target in package.get("target", {}).values():
        tables.extend(target.get(name, {}) for name in DEPENDENCY_TABLES)
    for table in tables:
        check_dependencies(root, manifest, table, errors, counts)


def check_dependencies(root, manifest, table, errors, counts):
    for name, path in path_entries(table):
        if (manifest.parent / path / "Cargo.toml").is_file():
            counts["path_dependencies"] += 1
        else:
            errors.append(f"{manifest.relative_to(root)}: dependency {name} path {path} has no Cargo.toml")


def check_dioxus(root, config, errors, counts):
    base = config.parent
    document = load(config)
    application = document.get("application", {})
    counts["dioxus_configs"] += 1
    input_path = application.get("tailwind_input")
    if input_path:
        if (base / input_path).is_file():
            counts["tailwind_inputs"] += 1
        else:
            errors.append(f"{config.relative_to(root)}: tailwind_input {input_path} does not resolve")
    output_path = application.get("tailwind_output")
    if output_path and not (base / output_path).parent.is_dir():
        errors.append(f"{config.relative_to(root)}: tailwind_output {output_path} directory does not exist")
    for icon in document.get("bundle", {}).get("icon", []):
        if not (base / icon).is_file():
            errors.append(f"{config.relative_to(root)}: bundle icon {icon} does not resolve")


def rust_tokens(source):
    """Yield tokens, keeping comments and literal contents out of macro matching."""
    position = 0
    while position < len(source):
        match = RUST_TOKEN.match(source, position)
        position = match.end()
        if match["skip"]:
            continue
        if match["comment"]:
            depth = 1
            for delimiter in BLOCK_DELIMITER.finditer(source, position):
                depth += 1 if delimiter[0] == "/*" else -1
                if depth == 0:
                    position = delimiter.end()
                    break
            else:
                return
            continue
        if match["raw"]:
            closing = '"' + match["hashes"]
            end = source.find(closing, position)
            if end == -1:
                return
            yield ("string", source[position:end]) if match["raw"].startswith("r") else ("literal", "")
            position = end + len(closing)
        elif match["cooked"] and match[0].startswith('"'):
            yield "string", STRING_ESCAPE.sub(decode_escape, match[0][1:-1])
        elif match["cooked"] or match["char"]:
            yield "literal", ""
        elif match["ident"]:
            yield "token", match["ident"].removeprefix("r#")
        else:
            yield "token", match[0]


def decode_escape(match):
    escape = match[1]
    if escape.startswith("x"):
        return chr(int(escape[1:], 16))
    if escape.startswith("u{"):
        return chr(int(escape[2:-1].replace("_", ""), 16))
    if escape.startswith("\n"):
        return ""
    return {"n": "\n", "r": "\r", "t": "\t", "0": "\0"}.get(escape, escape)


def static_paths(source):
    tokens = deque(maxlen=5)
    for token in rust_tokens(source):
        tokens.append(token)
        if len(tokens) != 5:
            continue
        macro, bang, opening, value, end = tokens
        if (macro[1] in MACROS and macro[0] == "token" and bang == ("token", "!")
                and opening[0] == "token" and opening[1] in DELIMITERS
                and value[0] == "string" and end in {("token", DELIMITERS[opening[1]]), ("token", ",")}):
            yield macro[1], value[1]


def check_source(root, package, source, errors, counts):
    for macro, value in static_paths(source.read_text()):
        if macro == "asset":
            target = source.parent / value if value.startswith(".") else package / value.lstrip("/")
            kind = "asset"
        else:
            if Path(value).is_absolute():
                continue
            target = source.parent / value
            kind = "include"
        counts[f"{kind}_inputs"] += 1
        exists = target.exists() if kind == "asset" else target.is_file()
        if not exists:
            errors.append(f"{source.relative_to(root)}: {kind} input {value} does not resolve")


def check(root):
    """Return every structural path failure below `root`; empty means coherent."""
    errors = []
    counts = {"manifests": 0, "build_scripts": 0, "path_dependencies": 0,
              "dioxus_configs": 0, "tailwind_inputs": 0, "include_inputs": 0, "asset_inputs": 0}
    manifest = root / "Cargo.toml"
    document = load(manifest)
    workspace = document["workspace"]
    check_dependencies(root, manifest, workspace.get("dependencies", {}), errors, counts)
    for table in document.get("patch", {}).values():
        check_dependencies(root, manifest, table, errors, counts)
    members = []
    for member in workspace["members"]:
        manifest = root / member / "Cargo.toml"
        if not manifest.is_file():
            errors.append(f"Cargo.toml: workspace member {member} has no Cargo.toml")
            continue
        members.append(manifest)
    member_roots = {manifest.parent for manifest in members}
    for manifest in members:
        check_manifest(root, manifest, errors, counts)
        for directory, children, files in os.walk(manifest.parent):
            directory = Path(directory)
            children[:] = sorted(name for name in children
                                 if name not in OUTPUT_DIRS and directory / name not in member_roots)
            for name in sorted(files):
                path = directory / name
                if path.suffix == ".rs":
                    check_source(root, manifest.parent, path, errors, counts)
                elif name == "Dioxus.toml":
                    check_dioxus(root, path, errors, counts)
    return errors, counts


def main():
    errors, counts = check(ROOT)
    for error in errors:
        print(error, file=sys.stderr)
    if errors:
        print(f"Package layout check FAILED with {len(errors)} unresolved path(s).", file=sys.stderr)
        return 1
    summary = ", ".join(f"{value} {key}" for key, value in counts.items())
    print(f"Package layout resolves: {summary}.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
