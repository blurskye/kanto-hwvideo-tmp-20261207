# Trusted installed language servers

Language operations use the existing backend registry (`LspServerConfig`), live
caller checks and descriptor-pinned project roots. Nothing here installs a server,
searches a project executable/PATH, registers a configuration automatically, or
runs parsing/LSP on a frontend. Only an administrator may deliberately register
an already-installed, trusted **absolute executable path**. These processes have
the daemon's OS rights; their project cwd is **not a sandbox**.

Suggested registrations (substitute independently verified absolute paths):

| id | language_id | executable basename | args | file_extensions |
| --- | --- | --- | --- | --- |
| rust-analyzer | rust | rust-analyzer | `[]` | rs |
| typescript | typescript | typescript-language-server | `["--stdio"]` | ts, tsx, mts, cts, js, jsx, mjs, cjs |
| pyright | python | pyright-langserver | `["--stdio"]` | py, pyi |
| gopls | go | gopls | `["serve"]` | go |
| clangd | cpp | clangd | `[]` | c, C, h, cc, cpp, cxx, hh, hpp, hxx |

For each entry, `env` defaults to `{}`. The server starts in the authorized project root.
The administrator is responsible for any trusted runtime/toolchain environment
needed by their installation; no inherited credentials or home configuration are
injected by Kanto. Generic registrations remain available with an exact language
ID and optional extension allowlist.

Empty request `server_id` selects **exactly one** compatible registration.
Explicit IDs are checked for compatibility too. Multi-language JS/TS and C/C++
registrations require explicit matching extensions; no implicit first match.
JSX/TSX are sent as `javascriptreact` / `typescriptreact` in `didOpen`.
Changing a config under an existing ID retires the cached process before reuse.

## Bounded protocol scope

- Existing hover, completion, symbols and formatting remain capability-gated.
  Edit proposals never save files or automatically apply server workspace edits.
  Item-level insertion defaults and plain text are supported; completion lists
  with `itemDefaults` are not supported. Long lists return the first 512 items
  and are marked incomplete.
  Unsupported snippet/command/additional-edit items remain visible but read-only;
  they do not hide valid sibling completions. Plain `${name}`/`$0` text stays literal.
- Document changes follow the server's full or incremental sync mode.
- Definitions support `Location`, `Location[]`, `LocationLink[]` and `null`.
  Only the process's synchronized, retained document has a grounded revision.
  Cross-document targets, including other separately retained buffers, return
  explicit Unavailable rather than disk-derived byte guesses.
- Pull diagnostics require a full response for the current request revision.
  Related documents are ignored. A full report with no items clears diagnostics.
  Servers without pull support, and rust-analyzer, use versioned push reports.
- Push diagnostics require the exact tracked LSP version and document URI.
  Unversioned publications cannot establish a current revision. Reports clear
  on edit, close and process replacement. One coalesced full-replacement report
  is retained per session; foreign/stale publications cannot replace it.
- Notifications are consumed during operations; there is no new background
  subscriber. Missing push support/report reaches the existing bounded request
  deadline and returns Unavailable while the borrowed stream enters retirement.
- UTF-8/16/32 positions convert to exact UTF-8 bytes, including CR/LF/CRLF.
  Columns past line end clamp to the end of that line. Invalid lines and
  offsets that split a scalar are rejected for synchronized text.
- `workspace/configuration` returns one empty structured config per requested
  item, not project files or global settings. `workspace/applyEdit` is refused.

The disposable protocol tests do not certify a particular installed server
version. Servers that publish only unversioned diagnostics, require dynamic
registration, snippets/commands/additional completion edits, or cross-file
revision grounding retain explicit limitations. No installed-server execution
or live registration was performed for this change.

## Primary references

- [LSP 3.17 completion semantics](https://raw.githubusercontent.com/microsoft/language-server-protocol/gh-pages/_specifications/lsp/3.17/language/completion.md)
- [rust-analyzer installation](https://rust-analyzer.github.io/book/installation.html)
- [TypeScript language server](https://github.com/typescript-language-server/typescript-language-server)
- [Pyright executable names](https://github.com/microsoft/pyright/blob/main/packages/pyright/package.json)
- [gopls](https://go.dev/gopls/)
- [clangd setup](https://clangd.llvm.org/installation.html)

