#!/usr/bin/env python3
"""Install the desktop entry for an extracted AgentFox engine."""
import os
from pathlib import Path
import shutil
import sys
import tempfile

if len(sys.argv) != 2:
    sys.exit(f"usage: {sys.argv[0]} ENGINE_DIRECTORY")

root = Path(sys.argv[1]).resolve(strict=True)
engine = root / "agentfox"
if not engine.is_file() or not os.access(engine, os.X_OK):
    sys.exit(f"Not an executable AgentFox engine: {engine}")

# Exec has its own double-quoted argument syntax on top of desktop-entry string
# escaping. Percent codes and control characters are not allowed in this path.
name = str(engine)
if "%" in name or not name.isprintable():
    sys.exit("The engine path must not contain percent signs or control characters")
argument = '"' + "".join(
    "\\" + char if char in '\\"$`' else char for char in name
) + '"'
argument = argument.replace("\\", "\\\\")

share = root / "share"
template = (share / "agentfox/agentfox.desktop.in").read_text(encoding="utf-8")
if template.count("@AGENTFOX_ENGINE_EXEC@") != 1:
    sys.exit("Invalid AgentFox desktop template")
entry = template.replace("@AGENTFOX_ENGINE_EXEC@", argument)

data_home = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
icon = Path("icons/hicolor/128x128/apps/agentfox.png")
(data_home / icon).parent.mkdir(parents=True, exist_ok=True)
shutil.copyfile(share / icon, data_home / icon)
applications = data_home / "applications"
applications.mkdir(parents=True, exist_ok=True)
with tempfile.NamedTemporaryFile(
    mode="w", encoding="utf-8", dir=applications, delete=False
) as handle:
    pending = Path(handle.name)
    try:
        handle.write(entry)
        handle.flush()
        pending.chmod(0o644)
        pending.replace(applications / "agentfox.desktop")
    finally:
        pending.unlink(missing_ok=True)
print(applications / "agentfox.desktop")
