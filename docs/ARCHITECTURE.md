# Architecture

This describes the code as it is today: which crate and folder owns what, and
how a request reaches them. Update it when a crate, an owner or a request path
changes. Rules for working in the code are in [AGENTS.md](../AGENTS.md).

## One backend, many frontends

Each installation runs one backend, the daemon. It owns the SQLite database, the
machine's local files, provider accounts, agent runs and tool execution.
Frontends never open the database. They make typed calls, and the backend
checks the caller before it acts.

A paired machine is another installation. A phone or desktop reaches it over
Iroh and uses the same operations.

## Request flow

```text
frontend (CLI, web, desktop, phone)
  |  kanto-client: one typed operation over the connection for this profile
  |    local.rs        Unix socket of this computer's daemon, same user only
  |    http.rs         HTTP for native apps
  |    iroh.rs         paired machine over Iroh, same method, path and JSON
  |    in_process.rs   server-side rendering inside the daemon
  |    browser-client  same-origin fetch from the web app
  v
kanto-api  (ingress)
  |  authenticate the caller, check the request, call one domain service
  v
kanto-runtime  (domain)
  |  runs/        prepare a run, execute the agent loop, save run events
  |  tools.rs     tool definitions, dispatch and results
  |  execution/   commands, git, terminal and browser helper, cancellation
  |  codemode.rs  model-written JavaScript on QuickJS; only the host callback does I/O
  |  providers/   provider adapters, model discovery, account routing, usage, inference, media
  v
storage/db (SQLite) and the machine's local files
```

The Unix socket is a second entrance to the same router, not an admin bypass.
The daemon opens storage, credentials and provider handles once, through
`RuntimeResources::open_exclusive`, and passes them to ingress. No frontend or
API module opens storage.

## Backend runtime (`backend/runtime`, `kanto-runtime`)

Domain rules. Frontends and transports call these owners. HTTP and screens do
not belong here.

- `runs/`: prepares and accepts an agent run, runs the agent loop in
  `coordinator`, manages workers and child agents, cancellation, saved run
  events, context compaction, and reports from background work back to the root agent.
- `tools.rs` and `tools/`: tool definitions, checks, dispatch and result
  formatting. `tools/namespaces.rs` maps the JavaScript names (`file.*`,
  `shell.*` and so on) onto tools. `tools/codemode.rs` decides which tools the
  model sees directly and which it calls from a script. `tools/project.rs` owns
  project tool dispatch and `tools/presentation.rs` formats tool results.
- `codemode.rs`: the QuickJS sandbox that runs model-written JavaScript.
  `tools/codemode/exec.rs` runs the `exec` tool and routes script tool calls
  through the ordinary tool executor, hooks and events.
- `providers/`: provider adapters (one folder per vendor, about 50 in all,
  registered in `adapters/mod.rs`), wire protocols in `protocols/`, accounts,
  pools, quota, usage reporting, model discovery and media operations.
- `execution/`: Linux commands, git, terminal and browser helper execution, and
  the cancellation rules for tool calls.
- `projects/`: registered project directories, access checks, project selection
  and protected file operations.
- `conversations/`: chat history, goals, drafts, forks, message editing and inspection views.
- `tasks/`: saved executable tasks, request validation, dispatch, limits and control.
- `schedules/`: saved timed prompts, timezone handling and a record of each occurrence.
- `workflows/`: versioned reusable scripts. Their runs use the task and run path.
- `memory/`: saved memories, their settings, embeddings and local vector search.
- `identity/`: sign-in, password hashing and saved sessions that can expire or be revoked.
- `machines/`: pairing invitations, registered devices and revoked-access checks.
- `credentials/`: protected provider credentials and named secrets.
- `configuration/`: saved machine settings, model and media preferences, and outbound HTTP settings.
- `policy/`: tool access settings and cancellation choices.
- `attachments/`: access checks, uploads, previews and files attached to runs.
- `skills/`: skills, which are folders with a `SKILL.md` file.
- `extensions/`: installed extension settings and bounded Wasm JSON calls.
- `hooks.rs`: saved event hooks, their validation, dispatch and recovery.
  `hooks_effects.rs`: what hooks do, through protected commands, managed
  formatting and connector notifications. Runs started by external connector
  senders skip optional hooks and cannot start if a required hook applies.
- `integrations/`: MCP servers, language servers and bot messaging connectors.
  `bots/` holds saved bots and the chats bound to them.
- `browser/`: one managed browser per owner and profile. The AgentFox engine
  runs on Linux daemons only; the web and desktop apps on every system show its
  live picture. Every page starts with ad blocking on (AgentFox Shields: Brave's
  filter engine with EasyList and EasyPrivacy); the agent's `adblock` operation
  reads it or changes it for a tab or a site.
- `installation_updates/`: authorized update checks, previews and update status.
- `instructions.rs` and `todos.rs`: project instruction files, and the
  `todo_write` list that each chat keeps.
- The harness MCP route: the per-run MCP tool route that the Claude Agent SDK
  adapter uses. Kanto is the only harness.
- `storage/`: `db/` (connection, migrations, domain query modules, transactions
  and the file lock), `installed.rs` and `maintenance.rs`.

## Backend ingress (`backend/api`, `kanto-api`)

Authenticated entry points. Each module checks the request and calls one
runtime domain. Business rules do not live here.

- `host.rs`: builds the HTTP router with authenticated routes, static assets and
  optional server-rendered pages (`router`, `ssr_frontend`, `headless_frontend`).
- `auth/`: sign-in and sign-out, session cookies, and caller checks for HTTP.
- `iroh_runtime.rs`: the Iroh listener and the bootstrap tickets for paired machines.
- `compatibility/`: OpenAI-, Anthropic- and Gemini-shaped HTTP routes. They
  translate requests and send them through the same provider client.
- Domain modules, one per area: `agent_runtime.rs`, `conversations`, `tasks`,
  `projects`, `provider_accounts`, `provider_client`, `provider_pools`,
  `schedules`, `context_memory`, `secrets`, `machines`, `skills` and others.
  They are thin wrappers.
- `background_jobs.rs` and `infrastructure.rs`: chat-owned background command
  controls and storage status with vector-search settings.

## Daemon (`backend/daemon`, `kanto-daemon`)

The daemon is a library that composes the installed backend.

- `lifecycle.rs`: standalone hosting, resource opening, the background
  dispatcher and shutdown.
- `installation/`: packaged Linux startup and local listeners. `private_socket.rs`
  serves only the computer's own user, so the peer uid must match. `local_sign_in.rs`
  signs that user in and issues one-time browser links.
- `presentation.rs`: connects the server-side renderer to the authenticated router in-process.

The shipped daemon is the `kanto-web` server built with its `server` feature.
`scripts/package-daemon.sh` packages it as `kanto-daemon` beside the `public/`
assets, its own libraries (`lib/`) and the browser (`browser/`).

## Shared crates

- `shared/contracts` (`kanto-contracts`): wire types grouped by domain:
  conversations, runs, providers, tasks, projects, tools, memory, configuration
  and more. It depends on nothing else in the workspace and holds no UI, transport,
  storage or execution code.
- `shared/platform` (`kanto-platform`): OS helpers used by more than one program,
  among them the newer-wins library picker of browser sessions and the desktop app
  and the software-GL fallback of browser sessions on a computer without GL.
  This covers installation paths, private files, descriptor-safe file reads,
  installation records and request identity.
- `shared/transport/iroh` (`kanto-iroh-transport`): Iroh framing and streaming.
  Authorization and pairing are kept out of it.

## Frontends

- `frontends/client` (`kanto-client`): the only path a frontend uses to reach the
  backend. `service.rs` holds the typed operations and the bounded stream framing
  that every transport shares. `connection.rs` keeps each connection explicit,
  with no global target. Features select transports: `local-client`,
  `native-client` (HTTP), `iroh-client`, `browser-client` and `in-process-client`.
- `frontends/shared` (`kanto-frontend-shared`): logic that the terminal and
  graphical clients share: shortcut bindings, command identities, conversation
  replay, diffs, and tool and todo projections. It has no visual framework and
  no network or database code.
- `frontends/cli` (`kanto-cli`): the `kanto` binary. `cli.rs` defines the
  commands, `app/` runs them, `tui/` is the Ratatui terminal UI, and `render/`
  formats output. `gui.rs` starts the installed GPUI desktop app.
- `frontends/graphical/shared` (`kanto-ui`): the Dioxus web UI. `app.rs` holds
  `KantoBotApp`. `features/` has one module per feature with its state and
  actions. `components/` and `primitives/` hold the screen parts, `routes/` the
  navigation, `mobile/` the phone layouts and `platform/` the browser services.
- `frontends/graphical/web` (`kanto-web`): the web app and its server. The
  `web` feature builds the browser bundle. The `server` feature runs the daemon
  lifecycle and serves server-rendered pages.
- `frontends/native/desktop` (`kanto-desktop-native`): the GPUI desktop app. It
  calls the installed backend through `kanto-client`.
- `frontends/native/mobile` (Flutter) and `frontends/native/mobile_bridge`
  (`kanto-mobile-bridge`): the Flutter app holds UI state. The Rust bridge maps
  `kanto-client` calls to plain functions, and flutter_rust_bridge generates the glue.

## Storage

- Each installation has one SQLite database and one set of local files. Blobs
  and attachments are files, and the database holds their records.
- The data directory is `KANTO_DATA_DIR`, else `$XDG_DATA_HOME/kanto`, else
  `~/.local/share/kanto`.
- SQL lives in one place: `backend/runtime/src/storage/db`. Named query modules
  for each domain do the reading and writing. Domain owners keep authorization
  and decisions, and a transaction can span query modules when facts must commit
  together. `scripts/check-db-boundary.py` fails if SQL appears anywhere else.
- Schema changes: `create table if not exists` leaves existing tables unchanged.
  A column, constraint or trigger removed from a schema statement needs an
  upgrade step in the same migration function and a case in
  `storage/db/migrations/upgrade_tests.rs`.

## Providers and tools

- A provider adapter owns what is specific to its provider: model metadata,
  logos, sign-in, protocol quirks and the tools it exports.
- A tool owns its schema, risk level, cancellation and result format.
- Registries only list and dispatch. They hold no provider or tool logic.
- A tool the model can call from JavaScript needs a row in `tools/namespaces.rs`.

## Builds, guards and packaging

- `scripts/builder` runs builds and tests on the VPS. Each git worktree gets its
  own warm workspace.
- `scripts/check-foundations.sh` runs the non-live guards: package layout, the
  database corner, frontend boundaries, the access protocol (exact API version
  and routes), the Rust-only UI gate (no authored JavaScript or `eval`), each
  shell's client boundary, the Python tests and a cargo check matrix.
- `scripts/package-daemon.sh` and `scripts/install-user-daemon.py` build and
  install a verified daemon package; `scripts/package-app.sh` makes the desktop
  app's folder. `scripts/tests/bundle_check.sh` proves a package needs only the OS
  and the GPU driver, in clean Debian, Ubuntu and Arch containers.
- `flake.nix` and `build.nix` define the pinned builder environments. The
  `linux-compat` shell and `agentfox/compat` build the Linux packages for glibc
  2.31; `scripts/package-browser.sh` lays out the daemon package's `browser/`
  folder (the AgentFox engine, its driver, cage and their libraries).

### Install or remove the Linux daemon

On the builder, run `scripts/package-daemon.sh` in the compat shell. Copy the
entire printed package folder to the destination Linux machine. Use only packages
from a trusted builder: the installer runs the packaged daemon to check its
inventory. Keep the package unchanged during installation. The package carries
everything but the OS and the GPU driver; the destination needs glibc 2.31 or
newer, the standard loader (on NixOS, `programs.nix-ld`) and a user systemd
session.

From a trusted copy of this checkout on the destination, as the intended user:

```sh
python3 -B scripts/install-user-daemon.py /absolute/package
systemctl --user enable --now kanto.service
```

`package-daemon.sh --local` makes a package for the builder itself: the daemon
keeps the build's loader and library paths and nothing is checked for other
systems.

To uninstall, use the same XDG directories as at installation. Stop and disable
the service before removing its program files. With the default XDG directories,
run:

```sh
systemctl --user disable --now kanto.service
rm -- "$HOME/.config/systemd/user/kanto.service" "$HOME/.local/bin/kanto-open" \
  "$HOME/.local/share/applications/kanto.desktop"
rm -r -- "$HOME/.local/share/kanto-app"
systemctl --user daemon-reload
```

For a custom absolute `XDG_CONFIG_HOME` or `XDG_DATA_HOME`, substitute it for
`$HOME/.config` or `$HOME/.local/share` respectively.
Leave the sibling `kanto` data directory intact: it holds the owner profile.
To reinstall with that profile, pass `--reuse-data` to the installer after
removing the old program files, then enable the service.

## Where to make a change

| Change | Start in |
| --- | --- |
| New model provider | a new folder under `backend/runtime/src/providers/adapters/`, registered in `adapters/mod.rs` |
| New tool | `backend/runtime/src/tools/`, plus a mapping in `tools/namespaces.rs` |
| New HTTP route | a thin module in `backend/api/src/`, with the logic in `kanto-runtime` |
| New request or response shape | `shared/contracts/src/` |
| New screen in web, desktop or Android | `frontends/graphical/shared/src/features/` and `components/` |
| New terminal command | `frontends/cli/src/cli.rs` and `app/` |
| New table or column | `backend/runtime/src/storage/db/`, with a migration and an upgrade test |

## Validation

- Run tests on the builder with `-p` package lists. Use disposable data
  directories and fake providers, never the real database.
- Run both foundation commands in the [README](../README.md#build-and-test).
- Browser and native checks have their own steps in the frontend READMEs.
