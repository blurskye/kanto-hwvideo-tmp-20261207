# Agent Browser vs. AgentFox — Agent Experience Report

## Executive summary

- **Choose Agent Browser** for broad, polished, general-purpose web automation.
- **Choose AgentFox** when Firefox-native behavior, trusted input, deep inspection, network forensics, or avoiding browser automation TCP ports matters.
- **Do not use `bunx` for a long command loop.** It is convenient for evaluation, but installing Agent Browser directly removes repeated package-resolution overhead.

Both tools completed the same ten browser tasks successfully. Agent Browser currently has the better documentation and wider ecosystem. AgentFox has the stronger specialized Firefox control plane and lower warm CLI overhead.

## What was tested

| Tool | Tested build |
|---|---|
| Agent Browser | `bunx agent-browser@latest`, version 0.34.0, Chromium/CDP |
| AgentFox | `dev-agent-ready`, Firefox 152.0.4, native BiDi |

Both were tested against the same local page with forms, buttons, API calls, navigation, tabs, a closed shadow root, and screenshots.

> Important: use `bunx agent-browser@latest` when evaluating the npm release so package resolution is explicit and reproducible.

## Ten-task result

| Task | Agent Browser | AgentFox |
|---|---:|---:|
| Open page and read title/URL | Pass | Pass |
| Produce interactive snapshot refs | Pass | Pass |
| Fill and verify an input | Pass | Pass |
| Select and check controls | Pass | Pass |
| Click and verify UI output | Pass | Pass |
| Inspect API request/response data | Pass | Pass |
| Navigate and verify destination | Pass | Pass |
| Create, list, switch, and close tabs | Pass | Pass |
| Inspect page/DOM state | Pass | Pass |
| Produce screenshot and JSON output | Pass | Pass |

## Experience comparison

### Agent Browser via `bunx`

**What felt good**

- Excellent built-in, version-matched agent instructions.
- Broad command surface: semantic locators, auth vault, video, annotated screenshots, accessibility audits, React tooling, Electron support, plugins, providers, and MCP profiles.
- Accessibility snapshots include useful structure and exposed the test page's closed-shadow button directly.
- Clear tab IDs and optional human-readable labels.
- Friendly default output and consistent structured JSON envelopes.
- Network request listing includes method, headers, body, status, and request IDs.

**What added friction**

- `bunx` performed package resolution on every invocation and printed resolver messages.
- Five warm `get title` calls took **1,108 ms** through `bunx` in this environment.
- Its own dogfood guide recommends the installed direct binary because Node/Bun launch paths are slower.
- Refs are intentionally stale after page changes, so agents must re-snapshot frequently.
- The documented workflow requires an explicit wait after page-changing actions.
- Invalid actions can report success without changing state. For example, filling a heading returned `✓ Done`; state verification was required to detect the no-op.

**Best fit**

General browsing, cross-project automation, Electron apps, QA evidence, auth workflows, accessibility testing, and teams that value mature documentation and integrations.

### AgentFox

**What felt good**

- Compact snapshots with simple `@e1`, `@e2`, … refs.
- Refs can rebound after DOM replacement and are invalidated safely after navigation.
- Trusted, humanized pointer and keyboard input is built in.
- Link clicks now settle navigation and return `"navigated": true`, allowing immediate destination checks.
- Request and response bodies are available directly in the network journal.
- Deep Firefox inspection covers shadow DOM, UA widgets, runtime state, streams, storage, debugging, and heap export.
- Six MCP tools provide a small everyday surface plus access to all 61 native commands.
- Explicit persistent profiles already separate accounts and retain cookies/local storage; profiles are private, symlink-safe, and exclusively locked.
- In the default pipe mode Firefox exposes **zero remote-debugging TCP listeners**. Explicit WebSocket interoperability mode is loopback-only. AgentFox's own control daemon still listens on its configured local API port.
- Five warm `get title` calls took **155 ms** with the direct development binary.

**What added friction**

- Advanced help uses the two-level `help FAMILY ACTION` form; `help network list` shows flags and examples, while `help network` intentionally lists actions.
- `agentfox version` reports the packaged build identity; daemon health reports the running build identity for comparison.
- Full network records are powerful but verbose. A compact summary mode would be easier for routine agent use.
- Profiles preserve an established login, but there is no credential vault/provider workflow for first login or re-authentication. AgentFox also lacks comparable annotated screenshots, video-first QA, Electron integration, and React-specific tooling.
- Invalid actions can also return success without a state change. Agents still need postcondition checks.
- Packaged CLI and daemon revisions must still be compared when diagnosing an existing long-running session.

**Best fit**

Firefox-specific automation, stealth-sensitive work, trusted interaction, browser-internal inspection, network and stream forensics, debugging, and environments where a browser automation TCP endpoint is unacceptable.

## Direct comparison

| Area | Better choice | Why |
|---|---|---|
| First-time usability | Agent Browser | Better help, skill docs, and examples |
| General feature breadth | Agent Browser | Auth, Electron, video, a11y, React, providers |
| Compact everyday output | AgentFox | Smaller snapshots and direct native results |
| Warm CLI speed in this test | AgentFox | Direct binary avoids `bunx` startup overhead |
| Navigation certainty | AgentFox | Click reports and settles link navigation |
| Firefox fidelity | AgentFox | Patched native Firefox/BiDi backend |
| Deep browser forensics | AgentFox | DOM, network, streams, runtime, heap, debugger |
| QA evidence workflow | Agent Browser | Annotated screenshots and video recording |
| Agent documentation | Agent Browser | Version-matched skills and detailed references |
| Browser debug exposure | AgentFox | No Firefox remote-debugging TCP listener |

## Shared agent rule

A successful command means the tool executed the action; it does **not** always prove the intended page state changed.

Always verify the postcondition:

```bash
# Act
<tool> fill '#email' 'agent@example.com'

# Verify
<tool> get value '#email'
```

Use the same pattern for clicks, checkboxes, selections, navigation, downloads, and API activity.

## Recommended usage

### Agent Browser

Use `bunx` only for evaluation:

```bash
bunx agent-browser@latest --session task open https://example.com
```

For repeated work, install it and use the direct binary:

```bash
npm install -g agent-browser
agent-browser install
agent-browser --session task open https://example.com
```

### AgentFox

Use the snapshot-act-verify loop:

```bash
agentfox --session task open https://example.com
agentfox --session task snapshot -i
agentfox --session task click @e1
agentfox --session task get url
```

## AgentFox improvements identified during testing

The evaluated development build now includes fixes for:

- Prompt-click cancellation causing later commands to time out.
- Link clicks returning before navigation settled.
- Direct CLI commands ignoring global `--json`.
- `--allow-unsafe-network` not reaching daemon configuration.
- NaN and infinite request/idle timeouts passing validation.

Next highest-value improvements:

1. Reject invalid action/element combinations instead of returning false success.
2. Keep detailed per-command help and `agentfox version` accurate.
3. Add compact network-summary output.
4. Add annotated screenshots and a first-class QA evidence workflow.

## Final recommendation

Use **Agent Browser as the default general automation tool**. Use **AgentFox as the specialized Firefox-native tool** when trusted input, deep inspection, forensic network access, stealth characteristics, or a no-automation-port architecture are requirements.
