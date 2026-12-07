# CLI / MCP surface audit

Scope: the repository's engine vendor methods, 61 canonical commands, CLI
adapters, and MCP bindings. This is not an exhaustive upstream BiDi compliance
review. The identity/lifecycle follow-up added two shared canonical commands.

## Former gaps — now typed

| Capability | Baseline CLI | Baseline MCP | Implemented |
| --- | --- | --- | --- |
| Native tab resource controls | Raw BiDi only | `browser.command` raw BiDi only in trusted-local mode; unavailable to OAuth users | `tab-resource` / `browser.state op=tab-resource`: typed policy/status, freeze/thaw, discard/restore, and outstanding handle recovery. |
| Browser events and notifications | `events follow` with filtering/replay | No event read/follow tool or resource; separate authenticated HTTP SSE endpoint exists | `events read|wait` / `browser.state op=events`: owner-scoped pages, filtering, cursor, stream generation and replay-gap metadata. |

The engine's `agentfox:resource` module exposes eight methods: `setPolicy`,
`getPolicy`, `clearPolicy`, `freeze`, `thaw`, `discard`, `restore`, and `status`.
The typed adapter retains discard handles and labels in the owning session.
Restore selects the tab. The tested engine preserves the BiDi ID while
replacing the document; old snapshot refs and captures are not reused.
Use [the MCP/CLI audit](mcp-cli-audit.md) for the baseline tradeoffs.

The other public methods in the patched root `agentfox:browser`, `agentfox:dom`,
and `agentfox:debug` modules have Rust call sites. Notification capture is
started internally; the typed read/wait command works over the same ledger as SSE.
Process-tree cgroup limits already exist; they are not the missing per-tab
resource surface.

## Resolved identity/lifecycle gaps

- `launch_options.account` selects the same managed account in CLI and local MCP;
  OAuth uses a separate account namespace per authenticated owner. Existing local
  accounts remain under `state_dir/restore` without migration.
- `identity` is a shared daemon inventory, including inactive identities and
  trusted-local explicit profiles. MCP uses `browser.state op=identity`.
- `session` supports open/list/info/close in CLI, generic commands, and MCP
  `browser.state op=session`. Closing one session retains its profile.
- Reopening a live session with a different requested account/profile or launch
  setting fails before navigation. Opening the same profile in another session
  fails explicitly; filesystem locks remain the final cross-process boundary.
- CLI account/profile/restore selectors are mutually exclusive and cannot be
  silently ignored on non-opening commands. Open results report effective identity.
- `default` remains deliberately shared for compatibility, not per-client or
  ephemeral. Parallel workflows must select explicit sessions. Tabs share state.
- `op=tab-close` is explicit; legacy `op=close` retains its tab-close semantics.

Verified by Rust regressions and the live HTTP OAuth/stdio/CLI smoke suite,
including CLI-created accounts inspected and closed through stdio MCP.

## Convenience gaps, not missing capabilities

`browser.command` exposes all 61 canonical commands, as does CLI
`agentfox command NAME JSON_OBJECT`. The curated MCP tools omit direct bindings
for `dblclick`, `drag`, `scrollintoview`, `keydown`, `keyup`, `keyboard`, `mouse`,
`debug`, and `debuggee-status`. These operations are usable through
`browser.command`, but cannot be selected directly as `browser.run` steps,
which normalize only act/see/state bindings.

The remaining unbound canonical names are aliases (`goto`, `navigate`, `key`,
`downloads`) and the deliberately privileged `raw-bidi` escape hatch. Curated
`goto`, `key`, and `download` already cover the corresponding semantics.
OAuth's rejection of raw BiDi is an intentional security boundary, not a
parity bug to remove.

Tab resources and event reads now expose engine functionality without adding
top-level MCP tools or requiring a second connection.

## Evidence

- `engine/patches/0003-native-tab-resources.patch`: engine resource methods and
  restoration and old-document invalidation semantics.
- `src/capabilities/contract/registry.rs`: canonical commands and payloads.
- `src/capabilities/contract/surface.rs`: `MCP_BINDINGS`, `browser.command`, and
  `browser.run` normalization.
- `src/browser/context.rs`: current tab lifecycle adapters.
- `src/browser/session.rs`: notification subscription at session startup.
- `src/events.rs`, `src/server.rs`, `src/cli.rs`: retained event ledger and
  HTTP/CLI feed, independent of the MCP tool surface.
- `src/browser/identity.rs`, `src/cli/session.rs`, `src/mcp.rs`: shared retained
  identity inventory and session lifecycle.
- `src/browser/identity/tests.rs`, `tests/mcp-streamable-http-smoke.mjs`:
  identity mismatch, exclusive reuse, inventory bounds, and owner isolation.
- `src/browser.rs`: remote-owner admission denies raw BiDi.
