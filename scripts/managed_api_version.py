"""Read the exact managed API version from the Rust contract."""
from pathlib import Path
import re


def managed_api_version(root=Path(__file__).resolve().parents[1]):
    source = (root / "shared/contracts/src/daemon.rs").read_text()
    versions = re.findall(r"^pub const API_VERSION: u32 = ([1-9]\d*);$", source, re.M)
    if len(versions) != 1:
        raise ValueError("Expected one managed API_VERSION in the daemon contract")
    return int(versions[0])


if __name__ == "__main__":
    print(managed_api_version())
