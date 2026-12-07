#!/usr/bin/env python3
"""R1 workspace guard: one dedicated production SQL/query corner.

Structural source and manifest check only; it never compiles, connects or
starts anything.

Production SQLx, driver pools, row decoding and the domain-named query modules
live only in ``backend/runtime/src/storage/db``. Everywhere else in the
application workspace (``backend``, ``frontends``, ``shared``):

* production sources contain no ``sqlx::``, ``Database::Sqlite``,
  ``Database::Postgres`` or raw pool constructor;
* production sources do not reach ``storage::db::queries`` or
  ``storage::db::test_support``.

Test-only sources (``*tests.rs`` paths, ``tests/`` paths, ``#[cfg(test)]``
items and files carrying a leading inner ``#![cfg(test)]`` file header) may
use disposable driver fixtures. The runtime only widens the query modules to
``pub`` when the ``test-support`` feature is enabled, so production builds
cannot reach them.
That gate is checked here as well: no non-dev dependency may enable
``kanto-runtime/test-support``.

Run from the workspace root or via ``scripts/check-foundations.sh``.
"""
from __future__ import annotations

import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCAN_ROOTS = ("backend", "frontends", "shared")
DB_CORNER = Path("backend/runtime/src/storage/db")
RUNTIME_MANIFEST = ROOT / "backend/runtime/Cargo.toml"
RUNTIME_DB_MODULE = ROOT / DB_CORNER / "mod.rs"

FORBIDDEN_DRIVER = (
    re.compile(r"\bsqlx::"),
    re.compile(r"Database::Sqlite"),
    re.compile(r"Database::Postgres"),
    re.compile(r"Database::(from_sqlite_pool|from_postgres_pool|sqlite_pool|postgres_pool)"),
)
# Domain modules inside `kanto-runtime` use the crate-private query modules;
# no other crate production code may reach them.
FORBIDDEN_QUERY = (
    re.compile(r"storage::db::queries"),
    re.compile(r"storage::db::test_support"),
    # Only the runtime storage owner opens canonical storage or constructs it
    # from a raw handle. Ingress receives a request-scoped store.
    re.compile(r"DurableStore::connect(_at)?\b"),
    re.compile(r"DurableStore::from_(test_)?database\b"),
)


def is_test_only_cfg(line: str) -> bool:
    """Whether a whole-line ``#[cfg(...)]`` attribute is provably test-only.

    Only exact ``test`` or ``all(test, ...)`` with ``test`` as the first direct
    argument qualifies. ``not(test)``, ``any(test, ...)``, ``cfg_attr`` and
    ``feature = "test"``/``"test-support"`` stay reachable in production, so
    driver access behind them must remain visible to this scan.
    """
    text = line.strip()
    for prefix in ("#[cfg(", "#![cfg("):
        if not text.startswith(prefix) or not text.endswith(")]"):
            continue
        inner = text[len(prefix) : -len(")]")].strip()
        if inner == "test":
            return True
        if inner.startswith("all(") and inner.endswith(")"):
            first = inner[len("all(") : -1].split(",", 1)[0].strip()
            return first == "test"
        return False
    return False


def is_inner_test_only_cfg(line: str) -> bool:
    """Whether a whole-line inner ``#![cfg(...)]`` attribute is test-only.

    This is the attribute predicate; the file-level exemption additionally
    requires the attribute to be a genuine file-level inner attribute rather
    than one nested inside a module.
    """
    return line.strip().startswith("#![") and is_test_only_cfg(line)


def is_file_level_inner_test_cfg(lines: list[str]) -> bool:
    """Whether the file itself, not a nested module, carries an inner test cfg.

    A genuine file-level inner attribute can only appear in the leading header,
    before the first item. Comments and other inner attributes may precede it,
    but the first syntax that is not a comment or inner attribute ends the
    header: an outer ``#[cfg(test)]`` (or any other item) gates only what
    follows it, never the whole file, so the file stays scanned. Strings, doc
    comments and (nested) block comments never contribute an attribute, and
    anything ambiguous -- multiline attributes, unterminated block comments,
    unknown tokens -- conservatively keeps the file's production lines visible.
    """
    block_depth = 0
    for line in lines:
        index = 0
        while index < len(line):
            if block_depth > 0:
                open_at = line.find("/*", index)
                close_at = line.find("*/", index)
                if open_at != -1 and (close_at == -1 or open_at < close_at):
                    block_depth += 1
                    index = open_at + 2
                    continue
                if close_at != -1:
                    block_depth -= 1
                    index = close_at + 2
                    continue
                index = len(line)
                continue
            if line.startswith("//", index):
                break
            if line.startswith("/*", index):
                block_depth += 1
                index += 2
                continue
            if line[index].isspace():
                index += 1
                continue
            rest = line[index:].rstrip()
            if rest.startswith("#!["):
                if is_inner_test_only_cfg(rest):
                    return True
                if not rest.endswith("]"):
                    # Multiline or otherwise not provably a whole leading
                    # attribute: keep the file scanned rather than misparse it.
                    return False
                index = len(line)
                continue
            # First non-comment, non-inner-attribute syntax (outer attribute,
            # item, string or unknown token) ends the leading header.
            return False
    return False


def is_test_path(path: Path) -> bool:
    parts = path.relative_to(ROOT).parts
    return any(
        part in ("tests", "test_support")
        or part == "tests.rs"
        or part.endswith("_tests")
        or part.endswith("_tests.rs")
        or part.endswith("_fixture.rs")
        for part in parts
    )


def is_db_corner(path: Path) -> bool:
    try:
        path.relative_to(ROOT / DB_CORNER)
    except ValueError:
        return False
    return True


# Match only the start of a comment or literal. A lifetime such as 'a is not
# a character literal; a character literal must include its closing quote.
RUST_TOKEN = re.compile(
    r"""//|/\*|\b(?:br|cr|r)(?P<hashes>\#*)"|"|"""
    r"""'(?:[^'\\\n]|\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|[^\n]))'"""
)
BLOCK_COMMENT = re.compile(r"/\*|\*/")
STRING_END = re.compile(r'\\.|"', re.DOTALL)
TEST_ITEM = re.compile(
    r"(?:(?:pub(?:\([^)]*\))?|async|unsafe|const(?=\s+fn))\s+)*"
    r"(?P<kind>fn|mod|impl|use|struct|enum|trait|type|const|static)\b"
    r"|(?P<macro>macro_rules)\b"
)
MACRO_HEADER = re.compile(r"\s*macro_rules\s*!\s*(?:r#)?[^\W\d]\w*")


def rust_syntax_lines(source: str) -> list[str] | None:
    """Mask comments and literals without changing line or column numbers."""
    pieces = []
    index = 0
    while match := RUST_TOKEN.search(source, index):
        start, end = match.span()
        token = match[0]
        pieces.append(source[index:start])
        replacement = " "
        if token == "//":
            end = source.find("\n", end)
            if end == -1:
                end = len(source)
        elif token == "/*":
            depth = 1
            for delimiter in BLOCK_COMMENT.finditer(source, end):
                depth += 1 if delimiter[0] == "/*" else -1
                if depth == 0:
                    end = delimiter.end()
                    break
            else:
                return None
        else:
            # A literal is not whitespace: it can't be discarded after a
            # closing delimiter when deciding whether to skip a whole line.
            replacement = "_"
            if match["hashes"] is not None:
                closing = '"' + match["hashes"]
                end = source.find(closing, end)
                if end == -1:
                    return None
                end += len(closing)
            elif token == '"':
                for delimiter in STRING_END.finditer(source, end):
                    if delimiter[0] == '"':
                        end = delimiter.end()
                        break
                else:
                    return None
        pieces.append(re.sub(r"[^\n]", replacement, source[start:end]))
        index = end
    pieces.append(source[index:])
    return "".join(pieces).removesuffix("\n").split("\n")


def production_lines(path: Path):
    """Yield (line_number, text) outside provably test-only items."""
    source = path.read_text()
    lines = source.removesuffix("\n").split("\n")
    if is_file_level_inner_test_cfg(lines):
        return
    syntax = rust_syntax_lines(source)
    index = 0
    while index < len(lines):
        if syntax is not None and syntax[index].lstrip().startswith("#[") and is_test_only_cfg(lines[index]):
            end = skip_attributed_item(syntax, index)
            if end is not None:
                index = end
                continue
        yield index + 1, lines[index]
        index += 1


def skip_attributed_item(lines: list[str], index: int) -> int | None:
    """Return the next line only if the attributed item's end is recognizable."""
    if not re.fullmatch(r"#\[[^\[\]]*\]", lines[index].strip()):
        return None
    while index < len(lines):
        line = lines[index].strip()
        if line and not re.fullmatch(r"#\[[^\[\]]*\]", line):
            break
        index += 1
    if index == len(lines) or not (item := TEST_ITEM.match(lines[index].lstrip())):
        return None
    macro = item["macro"] is not None
    body_start = 0
    if macro:
        header = "\n".join(lines[index:])
        if not (name := MACRO_HEADER.match(header)):
            return None
        prefix = header[:name.end()]
        index += prefix.count("\n")
        body_start = len(prefix.rsplit("\n", 1)[-1])
    braced = item["kind"] not in {"use", "type", "const", "static"}
    stack = []
    pairs = {")": "(", "]": "[", "}": "{"}
    for row in range(index, len(lines)):
        line = lines[row][body_start:] if row == index else lines[row]
        for column, char in enumerate(line):
            if char in "([{":
                stack.append(char)
            elif char in pairs:
                if not stack or stack.pop() != pairs[char]:
                    return None
                if not stack and char == "}" and braced:
                    return row + 1 if not line[column + 1:].strip() else None
                if not stack and macro:
                    tail = line[column + 1:].strip()
                    while not tail and row + 1 < len(lines):
                        row += 1
                        tail = lines[row].strip()
                    return row + 1 if tail == ";" else None
            elif macro and not stack and not char.isspace():
                return None
            elif char == ";" and not stack:
                return row + 1 if not line[column + 1:].strip() else None
    return None


def check_sources(errors: list[str]) -> int:
    scanned = 0
    runtime_src = (ROOT / "backend/runtime/src").resolve()
    for root_name in SCAN_ROOTS:
        for path in sorted((ROOT / root_name).rglob("*.rs")):
            if "target" in path.relative_to(ROOT).parts:
                continue
            if is_test_path(path) or is_db_corner(path):
                continue
            scanned += 1
            in_runtime = path.resolve().is_relative_to(runtime_src)
            for number, line in production_lines(path):
                patterns = FORBIDDEN_DRIVER if in_runtime else FORBIDDEN_DRIVER + FORBIDDEN_QUERY
                for pattern in patterns:
                    if pattern.search(line):
                        errors.append(
                            f"{path.relative_to(ROOT)}:{number}: production code uses "
                            f"{pattern.pattern!r}"
                        )
    return scanned


def check_query_visibility(errors: list[str]) -> None:
    """The query modules are only ``pub`` when `test-support` is on."""
    source = RUNTIME_DB_MODULE.read_text()
    declarations = [
        (index, line)
        for index, line in enumerate(source.splitlines())
        if re.match(r"\s*pub mod queries;", line)
    ]
    if not declarations:
        errors.append(
            f"{RUNTIME_DB_MODULE.relative_to(ROOT)}: query modules are not declared"
        )
    for index, _line in declarations:
        window = source.splitlines()[max(0, index - 3) : index]
        if not any(
            '#[cfg(any(test, feature = "test-support"))]' in candidate for candidate in window
        ):
            errors.append(
                f"{RUNTIME_DB_MODULE.relative_to(ROOT)}:{index + 1}: `pub mod queries` "
                "must stay gated behind cfg(test)/test-support"
            )


def workspace_manifests() -> list[Path]:
    manifests = []
    for root_name in SCAN_ROOTS:
        manifests.extend(sorted((ROOT / root_name).rglob("Cargo.toml")))
    return [path for path in manifests if "target" not in path.relative_to(ROOT).parts]


def dependency_entries(manifest: dict, *, production_only: bool = False):
    sections = ("dependencies", "build-dependencies") if production_only else (
        "dependencies", "dev-dependencies", "build-dependencies"
    )
    for owner in (manifest, *manifest.get("target", {}).values()):
        for section in sections:
            yield from owner.get(section, {}).items()


def check_test_support_feature(errors: list[str]) -> None:
    runtime = tomllib.loads(RUNTIME_MANIFEST.read_text())
    if "test-support" not in runtime.get("features", {}):
        errors.append(
            "backend/runtime/Cargo.toml: the runtime must declare an empty "
            "`test-support` feature for disposable fixtures"
        )
    default = runtime.get("features", {}).get("default", [])
    if any("test-support" in entry for entry in default):
        errors.append(
            "backend/runtime/Cargo.toml: `test-support` must never be a default feature"
        )
    workspace_path = ROOT / "Cargo.toml"
    workspace = tomllib.loads(workspace_path.read_text()) if workspace_path.exists() else {}
    inherited = workspace.get("workspace", {}).get("dependencies", {})
    for manifest_path in workspace_manifests():
        if manifest_path == RUNTIME_MANIFEST:
            continue
        manifest = tomllib.loads(manifest_path.read_text())
        runtime_names = set()
        for name, dependency in dependency_entries(manifest, production_only=True):
            local = dependency if isinstance(dependency, dict) else {}
            shared = inherited.get(name, {}) if local.get("workspace") else {}
            shared = shared if isinstance(shared, dict) else {}
            if local.get("package", shared.get("package", name)) != "kanto-runtime":
                continue
            runtime_names.add(name)
            if any("test-support" in spec.get("features", []) for spec in (local, shared)):
                errors.append(
                    f"{manifest_path.relative_to(ROOT)}: a production dependency enables "
                    "kanto-runtime/test-support"
                )
        runtime_features = {
            f"{name}{optional}/test-support"
            for name in runtime_names
            for optional in ("", "?")
        }
        for feature, entries in manifest.get("features", {}).items():
            if isinstance(entries, list) and any(entry in runtime_features for entry in entries):
                errors.append(
                    f"{manifest_path.relative_to(ROOT)}: feature {feature!r} forwards "
                    "test-support into a production build"
                )


def check_api_manifest(errors: list[str]) -> None:
    manifest_path = ROOT / "backend/api/Cargo.toml"
    manifest = tomllib.loads(manifest_path.read_text())
    if any(
        (value.get("package", name) if isinstance(value, dict) else name) == "sqlx"
        for name, value in dependency_entries(manifest, production_only=True)
    ):
        errors.append(
            "backend/api/Cargo.toml: sqlx must live under [dev-dependencies], not a production dependency table"
        )
    server = manifest.get("features", {}).get("server", [])
    if any(entry.endswith("dep:sqlx") for entry in server):
        errors.append(
            "backend/api/Cargo.toml: the server feature must not enable dep:sqlx"
        )
    dev = manifest.get("dev-dependencies", {})
    if "sqlx" not in dev:
        errors.append(
            "backend/api/Cargo.toml: disposable test fixtures need sqlx in [dev-dependencies]"
        )
    runtime_dev = dev.get("kanto-runtime")
    if not isinstance(runtime_dev, dict) or "test-support" not in runtime_dev.get(
        "features", []
    ):
        errors.append(
            "backend/api/Cargo.toml: API fixtures need kanto-runtime/test-support in "
            "[dev-dependencies]"
        )


def main() -> int:
    errors: list[str] = []
    scanned = check_sources(errors)
    check_query_visibility(errors)
    check_test_support_feature(errors)
    check_api_manifest(errors)
    if errors:
        print("R1 database-boundary guard failed:", file=sys.stderr)
        for error in errors:
            print(f"  {error}", file=sys.stderr)
        return 1
    print(
        f"R1 guard: {scanned} production sources keep SQLx/query access in "
        f"{DB_CORNER}; fixtures and raw handles are test-support only."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
