#!/usr/bin/env python3
"""Require executed Rust tests in a successful Cargo log (not native acceptance)."""
from __future__ import annotations

import argparse
from collections.abc import Iterable
from pathlib import Path
import re
import sys

RESULT = re.compile(
    r"test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; \d+ ignored;"
    r" \d+ measured; \d+ filtered out(?:; finished in \d+\.\d+s)?"
)
PASSED_TEST = re.compile(r"test (\S+) \.\.\. ok")


def check(lines: Iterable[str], required: Iterable[str] = ()) -> int:
    passed = 0
    missing = set(required)
    for line in lines:
        line = line.rstrip("\r\n")
        if result := RESULT.fullmatch(line):
            status, count, failed = result.groups()
            if status != "ok" or int(failed):
                raise ValueError("Unsuccessful Rust test results.")
            passed += int(count)
        elif missing and (test := PASSED_TEST.fullmatch(line)):
            missing.discard(test[1])
    if not passed:
        raise ValueError("No tests executed successfully; check the test filter and fixture features.")
    if missing:
        raise ValueError("Required tests did not pass: " + ", ".join(sorted(missing)))
    return passed


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cargo_log", type=Path)
    parser.add_argument("--require", action="append", default=[], metavar="TEST_NAME")
    args = parser.parse_args()
    try:
        with args.cargo_log.open() as log:
            passed = check(log, args.require)
    except (OSError, ValueError) as error:
        print(f"FAIL {error}", file=sys.stderr)
        return 1
    print(f"Verified {passed} executed Rust tests in this command's log.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
