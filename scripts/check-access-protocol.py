#!/usr/bin/env python3
"""Source-only admission compatibility guard; NOT runtime/build acceptance."""
from pathlib import Path
import re
import sys

from managed_api_version import managed_api_version

ROOT = Path(__file__).resolve().parents[1]
# Route strings come from the same contract as the exact package version.
ROUTES = {
    "START_RUN": ("backend/api/src/agent_runtime.rs", "start_agent_run", "frontends/client/src/runs.rs"),
    "SUBMIT_TASK": ("backend/api/src/tasks.rs", "submit_task", "frontends/client/src/tasks/mod.rs"),
    "SUBMIT_COMPOSER": ("backend/api/src/agent_runtime/submissions.rs", "submit_original_composer", "frontends/client/src/runs/submissions.rs"),
    "COMPOSER_STATUS": ("backend/api/src/agent_runtime/submissions.rs", "original_composer_status", "frontends/client/src/runs/submissions.rs"),
    "RETRY_RUN": ("backend/api/src/agent_runtime/submissions.rs", "retry_run", "frontends/client/src/runs.rs"),
    "RETRY_STATUS": ("backend/api/src/agent_runtime/submissions.rs", "retry_status", "frontends/client/src/runs.rs"),
    "RUN_SNAPSHOT": ("backend/api/src/agent_runtime.rs", "exact_run_snapshot", "frontends/client/src/service.rs"),
    "RUN_EVENTS": ("backend/api/src/agent_runtime.rs", "stream_agent_run", "frontends/client/src/service.rs"),
}
LEGACY = ("/api/agent/run/start", "/api/tasks/submit")


def check_sources(root=ROOT):
    failures = []
    contracts = (root / "shared/contracts/src/daemon.rs").read_text()
    try:
        managed_api_version(root)
    except ValueError as error:
        failures.append(str(error))
    for name, (api, function, client) in ROUTES.items():
        paths = re.findall(rf'pub const {name}: &str = "([^"]+)";', contracts)
        if len(paths) != 1:
            failures.append(f"missing exact route constant {name}")
            continue
        path = paths[0]
        source = (root / api).read_text()
        routes = re.findall(r'#\[post\("([^"]+)"[^\]]*\)\]\s*pub async fn (\w+)\(', source)
        registered = [route for route, handler in routes if handler == function]
        if name == "SUBMIT_COMPOSER":
            host = (root / "backend/api/src/host.rs").read_text()
            manual = re.findall(
                rf'\.route\(\s*kanto_contracts::daemon::admission::(\w+),\s*'
                rf'post\(crate::agent_runtime::submissions::{function}\)\s*,?\s*\)',
                host,
            )
            registered += [path if route == name else route for route in manual]
        if registered != [path]:
            failures.append(f"{api}: {function} must register only {path}")
        client_source = (root / client).read_text()
        if name in ("START_RUN", "SUBMIT_TASK"):
            client_use = rf"\.json\(\s*kanto_contracts::daemon::admission::{name}\s*,"
        else:
            client_use = rf"\b(?:admission|observation)::{name}\b"
        if not re.search(client_use, client_source):
            failures.append(f"{client}: must use shared {name}")
        if any(f'"{legacy}"' in client_source for legacy in LEGACY):
            failures.append(f"{client}: legacy mutation URL/fallback present")
        if name in ("START_RUN", "SUBMIT_TASK", "SUBMIT_COMPOSER", "COMPOSER_STATUS") and (
            "ClientError::Rejected(404) => ClientError::Incompatible" not in client_source
        ):
            failures.append(f"{client}: missing versioned route must report incompatibility")
    for source in (root / "backend/api/src").rglob("*.rs"):
        text = source.read_text()
        for legacy in LEGACY:
            if re.search(rf'#\[post\(\s*"{re.escape(legacy)}"', text):
                failures.append(f"{source.relative_to(root)}: legacy admission execution registration")
    intent = (root / "shared/contracts/src/runs.rs").read_text().split("pub struct AgentChatIntent {", 1)[1].split("\n}", 1)[0]
    field = "pub access_scope: access::AccessScope,"
    if field not in intent:
        failures.append("public admission must require typed nonoptional access_scope")
    else:
        attributes = intent.split(field, 1)[0].rsplit("pub bot_id:", 1)[1]
        if re.search(r"#\[serde\([^\]]*\bdefault", attributes):
            failures.append("public access_scope cannot have a wire default")
    local = (root / "frontends/client/src/local.rs").read_text()
    if "ready.api_version == API_VERSION" not in local:
        failures.append("private local attach must check exact API version")
    rpc = (root / "backend/api/src/application_rpc.rs").read_text()
    host = (root / "backend/api/src/host.rs").read_text()
    # Device RPC goes through the same registered router as HTTP. Its API-only
    # fallback rejects the retired paths before they can reach the SSR shell.
    if "self.router.clone().oneshot(request)" not in rpc or not re.search(
        r'\.route\(\s*"/api/\{\*unregistered\}",\s*'
        r'any\(\|\| async \{ StatusCode::NOT_FOUND \}\)\s*,?\s*\)',
        host,
    ):
        failures.append("device RPC must reject retired admission paths through the API router")
    for legacy in LEGACY:
        if re.search(rf'\.route\(\s*"{re.escape(legacy)}"', host):
            failures.append(f"host registers retired admission path {legacy}")
    package = (root / "backend/daemon/src/installation/package.rs").read_text()
    if "api_version: kanto_contracts::daemon::API_VERSION" not in package:
        failures.append("package API version must come from contracts")
    for cli in ("frontends/cli/src/app.rs", "frontends/cli/src/tui.rs"):
        if f'"{LEGACY[0]}"' in (root / cli).read_text():
            failures.append(f"{cli}: live loopback admission fixture still targets legacy path")
    return failures


def main():
    failures = check_sources()
    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    print("access admission source boundary holds (behavioral tests still required)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
