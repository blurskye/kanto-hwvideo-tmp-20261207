#!/usr/bin/env python3
"""Private JSON-lines transport to the pinned, unmodified Claude Agent SDK.

Kanto owns tools and authorization. This process only controls the official SDK;
it never reads a project file or implements a tool. Credentials arrive in the
process environment, not the command line or this protocol's responses.
"""
import asyncio
import dataclasses
import importlib.metadata
import json
import os
from pathlib import Path
import sys
import subprocess
from urllib.parse import urlsplit

PROTOCOL = 1
SDK_VERSION, CLI_VERSION = Path(__file__).with_name("release.txt").read_text(encoding="ascii").split()
FRAME_LIMIT = 16 * 1024 * 1024
MCP_TOKEN_ENV = "KANTO_SDK_MCP_TOKEN"
# The MCP server Kanto registers, and the prefix the SDK gives its tools.
SERVER = "harness"
TOOL_PREFIX = "mcp__" + SERVER + "__"
# Claude Code's built-in plugins and subagents (2.1.332). The launch switches
# them all off; cc-plugin-agents-md would add AGENTS.md text to Kanto's prompt.
BUILTIN_PLUGINS = ("cc-plugin-agents-md", "cc-plugin-telemetry", "cc-plugin-privacy",
                   "cc-plugin-plugin-authoring")
BUILTIN_AGENTS = frozenset(("claude", "Explore", "general-purpose", "Plan", "statusline-setup"))
# Claude Code's own tools that start a subagent.
DELEGATION_TOOLS = frozenset(("Agent", "Task"))
LAUNCH_SETTINGS = json.dumps({"enabledPlugins": {name + "@builtin": False for name in BUILTIN_PLUGINS}})
LAUNCH_ENV = {"CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS": "1"}


def inherited(init):
    """What an init frame says Claude Code loaded beyond Kanto's tools.

    Built-in subagents are accepted by name only while no delegation tool is
    offered: without one they can't run. Every skill, every plugin (the launch
    switches the built-in ones off) and any other agent counts.
    """
    tools = init.get("tools")
    delegation = isinstance(tools, list) and any(
        isinstance(tool, str) and tool in DELEGATION_TOOLS for tool in tools)
    found = []
    for field in ("skills", "plugins", "agents"):
        items = init.get(field)
        if items is None:
            continue
        if not isinstance(items, list):
            found.append(field)
            continue
        for item in items:
            if field == "agents" and not delegation and isinstance(item, str) and item in BUILTIN_AGENTS:
                continue
            name = item
            if isinstance(item, dict):
                name = item.get("source") or item.get("name")
            found.append(name if isinstance(name, str) else field)
    return found


def version_at_least(found, minimum):
    """Dotted numeric versions compare part by part; a missing part counts as zero."""
    def parse(text):
        try:
            return [int(part) for part in str(text).split(".")]
        except ValueError:
            return None
    found, minimum = parse(found), parse(minimum)
    if found is None or minimum is None:
        return False
    width = max(len(found), len(minimum))
    return found + [0] * (width - len(found)) >= minimum + [0] * (width - len(minimum))


def emit(kind, **fields):
    line = json.dumps({"type": kind, **fields}, ensure_ascii=False, separators=(",", ":"))
    if len(line.encode("utf-8")) > FRAME_LIMIT:
        raise ValueError("SDK response exceeds the private transport limit")
    sys.stdout.write(line + "\n")
    sys.stdout.flush()


def sdk_version():
    version = importlib.metadata.version("claude-agent-sdk")
    if version != SDK_VERSION:
        raise ValueError("The installed Claude Agent SDK does not match Kanto's pinned version")
    return version


def bundled_cli():
    import claude_agent_sdk
    from claude_agent_sdk._cli_version import __cli_version__
    cli = Path(claude_agent_sdk.__file__).parent / "_bundled" / "claude"
    if __cli_version__ != CLI_VERSION or not cli.is_file() or not os.access(cli, os.X_OK):
        raise ValueError("The matching official SDK wheel with bundled CLI is required")
    result = subprocess.run([str(cli), "--version"], capture_output=True, timeout=10,
                            check=True, env={"PATH": "/usr/bin:/bin"})
    if result.stdout.decode("utf-8").split()[0] != CLI_VERSION:
        raise ValueError("The official bundled CLI version does not match")
    return cli


def launch_options(request, option_type, cli):
    endpoint = request["mcp"]
    parsed = urlsplit(endpoint["url"])
    if (parsed.scheme != "http" or parsed.hostname not in ("127.0.0.1", "::1")
            or parsed.username is not None or parsed.password is not None
            or parsed.fragment or not parsed.port):
        raise ValueError("Kanto tools require the runtime-owned loopback MCP endpoint")
    cwd = Path(request["cwd"])
    config = Path(request["config_dir"])
    if not cwd.is_absolute() or not cwd.is_dir() or not config.is_absolute() or not config.is_dir():
        raise ValueError("The admitted working directory and private SDK configuration must exist")
    turns = request["max_turns"]
    if turns is not None and (isinstance(turns, bool) or not isinstance(turns, int) or turns < 1):
        raise ValueError("The admitted SDK turn limit must be positive")
    model = request["model"]
    if not isinstance(model, str) or not model.strip():
        raise ValueError("The admitted Claude model is required")
    # The official transport serializes a literal system prompt and MCP headers
    # into argv. Its pinned SystemPromptFile option and documented MCP environment
    # expansion keep instruction text and capability credentials out of argv.
    system_file = config / "kanto-system-prompt.txt"
    descriptor = os.open(system_file, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    with os.fdopen(descriptor, "w", encoding="utf-8", newline="") as stream:
        os.fchmod(stream.fileno(), 0o600)
        stream.write(request["system_prompt"])
    return option_type(
        cli_path=cli,
        session_id=None if request.get("resume") else request["session_id"],
        tools=[],
        skills=[],
        agents={},
        plugins=[],
        setting_sources=[],
        settings=LAUNCH_SETTINGS,
        strict_mcp_config=True,
        system_prompt={"type": "file", "path": str(system_file)},
        model=model,
        fallback_model=None,
        cwd=str(cwd),
        resume=request.get("resume"),
        max_turns=turns,
        include_partial_messages=True,
        verbatim_prompts=True,
        permission_mode="dontAsk",
        allowed_tools=[TOOL_PREFIX + "*"],
        mcp_servers={SERVER: {"type": "http", "url": endpoint["url"], "alwaysLoad": True,
                              "headers": {"Authorization": "Bearer ${" + MCP_TOKEN_ENV + "}"}}},
        env={"CLAUDE_AGENT_SDK_CLIENT_APP": "kanto", 
             MCP_TOKEN_ENV: endpoint["token"], "ENABLE_TOOL_SEARCH": "false",
             "ENABLE_CLAUDEAI_MCP_SERVERS": "false", **LAUNCH_ENV},
    )


async def read_command(reader):
    line = await reader.readline()
    if not line:
        return None
    if len(line) > FRAME_LIMIT or not line.endswith(b"\n"):
        raise ValueError("Invalid private SDK command frame")
    value = json.loads(line)
    if not isinstance(value, dict):
        raise ValueError("Invalid private SDK command")
    return value


async def receive(client, initialized):
    async for message in client.receive_messages():
        # Raw SDK envelopes remain inside the protected adapter transport. The
        # Rust adapter projects public deltas and metadata, and never executes
        # SDK tool observations or records a second MCP result.
        if not dataclasses.is_dataclass(message):
            raise ValueError("Unsupported SDK message shape")
        data = dataclasses.asdict(message)
        if type(message).__name__ == "SystemMessage" and data.get("subtype") == "init":
            init = data["data"]
            expected = {TOOL_PREFIX + name for name in initialized["tools"]}
            servers = init.get("mcp_servers", [])
            if (set(init.get("tools", [])) != expected
                    or init.get("model") != initialized["model"]
                    or init.get("session_id") != initialized["session_id"]
                    or init.get("apiKeySource") != "none"
                    or not version_at_least(init.get("claude_code_version"), CLI_VERSION)
                    or inherited(init)
                    or len(servers) != 1 or servers[0].get("name") != SERVER
                    or servers[0].get("status") != "connected"):
                raise ValueError("Official SDK initialized an incompatible surface")
            initialized["ready"] = True
        emit("message", kind=type(message).__name__, data=data)


async def run():
    version = sdk_version()
    from claude_agent_sdk import ClaudeAgentOptions, ClaudeSDKClient, HookMatcher, get_session_info
    initialized = {"ready": False}

    async def require_kanto_tool(event, _tool_id, _context):
        name = event.get("tool_name", "")
        # Only the tools this run offered on its MCP route; each call is checked again there.
        permitted = initialized["ready"] and name in {TOOL_PREFIX + tool for tool in initialized["tools"]}
        if not permitted:
            return {"hookSpecificOutput": {
                "hookEventName": "PreToolUse", "permissionDecision": "deny",
                "permissionDecisionReason": "Only tools admitted by Kanto are available"}}
        return {}

    cli = bundled_cli()
    if not os.environ.get("CLAUDE_CODE_OAUTH_TOKEN"):
        raise ValueError("Kanto's Claude sign-in is required")
    emit("ready", protocol=PROTOCOL, sdk_version=version, cli_version=CLI_VERSION)
    commands = asyncio.StreamReader(limit=FRAME_LIMIT)
    pipe, _ = await asyncio.get_running_loop().connect_read_pipe(
        lambda: asyncio.StreamReaderProtocol(commands), sys.stdin.buffer)
    request = await read_command(commands)
    if request is None or request.get("type") != "open":
        raise ValueError("The first SDK command must open the admitted session")
    tools = request.get("tools")
    if not isinstance(tools, list) or not all(isinstance(name, str) for name in tools):
        raise ValueError("The admitted SDK tool list is required")
    initialized.update(model=request["model"], session_id=request["session_id"], tools=tools)
    if request.get("resume") and get_session_info(request["resume"], directory=request["cwd"]) is None:
        raise ValueError("Retained SDK session is missing; refusing a silent fresh session")
    options = launch_options(request, ClaudeAgentOptions, cli)
    options.hooks = {"PreToolUse": [HookMatcher(hooks=[require_kanto_tool])]}
    async with ClaudeSDKClient(options=options) as client:
        # MCP initialization is local and must succeed before a prompt can
        # produce inference. The init message later verifies the exact surface.
        status = await client.get_mcp_status()
        servers = status.get("mcpServers", [])
        if len(servers) != 1 or servers[0].get("name") != SERVER or servers[0].get("status") != "connected":
            raise ValueError("The sole Kanto MCP server is unavailable")
        emit("opened")
        reader = asyncio.create_task(receive(client, initialized))
        command = asyncio.create_task(read_command(commands))
        try:
            while True:
                done, _ = await asyncio.wait((reader, command), return_when=asyncio.FIRST_COMPLETED)
                if reader in done:
                    await reader  # Propagate transport failure; EOF is not success.
                    raise EOFError("The official SDK message stream ended")
                request = command.result()
                if request is None or request.get("type") == "close":
                    await client.interrupt()
                    break
                kind = request.get("type")
                if kind == "send":
                    content = request["content"]
                    if not isinstance(content, list) or not content or not all(
                            isinstance(block, dict) for block in content):
                        raise ValueError("SDK input must be admitted content blocks")

                    async def prompt(blocks):
                        yield {"type": "user", "message": {"role": "user", "content": blocks}}

                    await client.query(prompt(content))
                elif kind == "interrupt":
                    await client.interrupt()
                    emit("interrupted", request_id=request.get("request_id"))
                else:
                    raise ValueError("Unsupported SDK control command")
                command = asyncio.create_task(read_command(commands))
        finally:
            command.cancel()
            reader.cancel()
            await asyncio.gather(command, reader, return_exceptions=True)
            pipe.close()
    emit("closed")


async def catalog(cli):
    from claude_agent_sdk import ClaudeAgentOptions, ClaudeSDKClient

    if not os.environ.get("CLAUDE_CODE_OAUTH_TOKEN"):
        raise ValueError("Kanto's Claude sign-in is required")
    options = ClaudeAgentOptions(
        cli_path=cli, cwd=os.getcwd(), tools=[], skills=[], agents={}, plugins=[],
        setting_sources=[], settings=LAUNCH_SETTINGS, strict_mcp_config=True,
        env={"ENABLE_CLAUDEAI_MCP_SERVERS": "false", "ENABLE_TOOL_SEARCH": "false", **LAUNCH_ENV},
    )
    async with ClaudeSDKClient(options=options) as client:
        info = await client.get_server_info()
    models = info.get("models") if isinstance(info, dict) else None
    if not isinstance(models, list):
        raise ValueError("The pinned Claude SDK did not provide its model list")
    emit("catalog", models=models)


def main():
    try:
        if sys.argv[1:] == ["--probe"]:
            version = sdk_version()
            bundled_cli()
            emit("ready", protocol=PROTOCOL, sdk_version=version, cli_version=CLI_VERSION)
        elif sys.argv[1:] == ["--catalog"]:
            sdk_version()
            asyncio.run(catalog(bundled_cli()))
        elif sys.argv[1:]:
            raise ValueError("Unsupported SDK bridge argument")
        else:
            asyncio.run(run())
    except KeyboardInterrupt:
        raise SystemExit(130)
    except Exception as error:
        # Upstream exceptions can contain credentials, headers or prompt text.
        # Only the error class crosses this boundary; details stay unavailable.
        emit("error", code=type(error).__name__, message="Claude SDK transport failed; check provider readiness and session compatibility")
        raise SystemExit(1) from None


if __name__ == "__main__":
    main()
