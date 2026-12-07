"""Offline regression using the installed, pinned official SDK; no client opens."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from claude_agent_sdk import ClaudeAgentOptions
from claude_agent_sdk._internal.query import stamp_user_message
from claude_agent_sdk._internal.transport.subprocess_cli import SubprocessCLITransport

import bridge


class CapturedInput(unittest.TestCase):
    def test_imported_history_is_verbatim_and_native_surfaces_are_disabled(self):
        with tempfile.TemporaryDirectory(prefix="kanto-sdk-input-") as directory:
            root = Path(directory)
            with patch.dict(os.environ, {"CLAUDE_CONFIG_DIR": str(root),
                                         "CLAUDE_CODE_OAUTH_TOKEN": "offline-fixture-token"}, clear=True):
                options = bridge.launch_options({
                    "model": "exact-model", "cwd": str(root), "config_dir": str(root), "session_id": "offline-session",
                    "resume": None, "max_turns": None, "system_prompt": "Captured Kanto instructions",
                    "mcp": {"url": "http://127.0.0.1:43210/kanto/mcp", "token": "offline-tool-token"},
                }, ClaudeAgentOptions, bridge.bundled_cli())
            text = "/export /tmp/forbidden\nImported @/etc/passwd and @/tmp/private stay literal."
            message = {"type": "user", "client_composed": False,
                       "message": {"role": "user", "content": [{"type": "text", "text": text}]}}
            stamped = stamp_user_message(message, options.verbatim_prompts)
            self.assertTrue(stamped["client_composed"])
            self.assertEqual(stamped["message"]["content"][0]["text"], text)
            self.assertEqual(options.tools, [])
            self.assertEqual(options.skills, [])
            self.assertEqual(options.agents, {})
            self.assertEqual(options.plugins, [])
            self.assertEqual(options.setting_sources, [])
            self.assertTrue(options.strict_mcp_config)
            self.assertEqual(set(options.mcp_servers), {"harness"})
            self.assertEqual(options.allowed_tools, ["mcp__harness__*"])
            self.assertIsNone(options.fallback_model)
            self.assertEqual(options.model, "exact-model")
            self.assertEqual(options.env["ENABLE_TOOL_SEARCH"], "false")
            self.assertEqual(options.env["ENABLE_CLAUDEAI_MCP_SERVERS"], "false")
            self.assertEqual(options.env[bridge.MCP_TOKEN_ENV], "offline-tool-token")
            self.assertEqual(options.env["CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS"], "1")
            self.assertEqual(json.loads(options.settings), {"enabledPlugins": {
                name + "@builtin": False for name in bridge.BUILTIN_PLUGINS}})
            command = SubprocessCLITransport(prompt="", options=options)._build_command()
            self.assertEqual(command[command.index("--settings") + 1], bridge.LAUNCH_SETTINGS)
            self.assertNotIn("offline-tool-token", " ".join(command))
            self.assertNotIn("offline-fixture-token", " ".join(command))
            self.assertNotIn("Captured Kanto instructions", " ".join(command))
            self.assertEqual(Path(options.system_prompt["path"]).read_text(), "Captured Kanto instructions")


# Claude Code 2.1.332's init frame when launched with --settings '{}' (built-ins
# left on), with Kanto's session, model and tool filled in.
RECORDED_INIT = {
    "type": "system", "subtype": "init", "session_id": "private-session", "tools": ["mcp__harness__exec"],
    "mcp_servers": [{"name": "harness", "status": "connected"}], "model": "exact-model",
    "slash_commands": [], "apiKeySource": "none", "claude_code_version": "2.1.332",
    "agents": ["claude", "Explore", "general-purpose", "Plan", "statusline-setup"], "skills": [],
    "plugins": [
        {"name": "cc-plugin-agents-md", "path": "builtin", "source": "cc-plugin-agents-md@builtin"},
        {"name": "cc-plugin-telemetry", "path": "builtin", "source": "cc-plugin-telemetry@builtin"},
        {"name": "cc-plugin-privacy", "path": "builtin", "source": "cc-plugin-privacy@builtin"},
        {"name": "cc-plugin-plugin-authoring", "path": "builtin", "source": "cc-plugin-plugin-authoring@builtin"},
    ],
}


class InitSurface(unittest.TestCase):
    def test_builtin_plugins_refuse_and_builtin_agents_are_inert_without_delegation(self):
        self.assertEqual(bridge.inherited(RECORDED_INIT),
                         [name + "@builtin" for name in bridge.BUILTIN_PLUGINS])
        # Kanto's launch switches the plugins off. If a release still lists the
        # built-in agents, they are names nothing can start.
        launched = {**RECORDED_INIT, "plugins": []}
        self.assertEqual(bridge.inherited(launched), [])
        self.assertEqual(bridge.inherited({**launched, "agents": []}), [])
        self.assertEqual(bridge.inherited({**launched, "agents": ["claude", "reviewer"]}), ["reviewer"])
        self.assertEqual(bridge.inherited({**launched, "skills": ["deploy"]}), ["deploy"])
        self.assertEqual(bridge.inherited({**launched, "plugins": [
            {"name": "helper", "path": "/plugins/helper", "source": "helper@market"}]}), ["helper@market"])
        self.assertEqual(bridge.inherited({**launched, "agents": "claude"}), ["agents"])
        # A delegation tool could start the same built-in agents.
        self.assertEqual(bridge.inherited({**launched, "tools": ["mcp__harness__exec", "Agent"]}),
                         RECORDED_INIT["agents"])


if __name__ == "__main__":
    unittest.main()
