"""Read the managed API version from the workspace contract."""
from pathlib import Path
import re


def api_version():
    contract = Path(__file__).resolve().parents[1] / "shared/contracts/src/daemon.rs"
    match = re.search(
        r"(?m)^pub\s+const\s+API_VERSION\s*:\s*u32\s*=\s*([0-9]+)\s*;",
        contract.read_text(),
    )
    if not match:
        raise SystemExit(f"Cannot read API_VERSION from {contract}")
    return int(match[1])
