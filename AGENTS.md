# Kanto agent instructions

## Read first

1. [Product](../PRODUCT.md)
2. [Architecture](docs/ARCHITECTURE.md)
3. [Codebase style](docs/CODEBASE_STYLE.md)
4. [Design](../DESIGN.md) for graphical work

[The documentation index](docs/README.md) lists the active documents. Before
changing a provider, harness or other external protocol, read the source and the
current official documentation for that version.

## Scope and safety

- Platform scope is Linux and Android. Windows, macOS and iOS builds are deferred.
- Dioxus builds only the web app, which renders through the browser DOM. Blitz
  is not a renderer or fallback. Dioxus application behavior is written in Rust,
  not JavaScript or `eval`.
- The GPUI desktop app owns its Rust UI in `frontends/native/desktop`. The
  Flutter Android app owns its Dart UI in `frontends/native/mobile` and calls
  `kanto-client` through `frontends/native/mobile_bridge`. Validate GPUI on the
  Linux builder and Flutter in the Flutter builder environment, then check the
  actual desktop app or release APK. A build that compiles is not acceptance:
  keyboard, focus, clipboard, scroll and sign-in must work.
- Kanto is the only harness. Provider adapters may use official SDK machinery
  internally. Do not add a per-agent engine layer.
- Never validate against `~/.local/share/kanto/kanto.sqlite3`. Use disposable
  data, fake providers and owned processes. Live or paid requests need explicit permission.
- Do not commit or push without permission. Do not reset, stash or delete changes
  you did not make.
- Planning requests change documents only. Do not build or run anything for them.
- Kanto is unreleased. Replace old development code and formats instead of adding
  legacy parsers or compatibility wrappers. Update disposable fixtures with them.
- Existing user data is different. Keep drafts, credentials, pairing, saved
  items and device identity. Any column, constraint or trigger removed from a
  schema needs an upgrade step and a test (see Architecture, Storage).

## Architecture rules

- One backend per installation. The CLI, web, desktop and phone apps are
  frontends. Local and remote calls go through the same authorization-aware services.
- Frontends reach the backend only through `kanto-client`. SQL lives only in
  `backend/runtime/src/storage/db`.
- Machine, project and caller context is explicit. Never use a process-global
  selected machine, and never fall back silently to another runtime, model or account.
- A task is the requested work. Do not add forms, receipts or acceptance steps
  the user did not ask for. Durable state sits underneath simple launch, continue,
  inspect, redirect and stop actions. Background results must reach the root agent.
- `/goal` is optional user intent. While a goal is set, an agent that ends its
  turn with open todos is sent back to work. The `todo_write` list belongs to the
  chat and shows above the composer.
- Provider adapters own provider details. Tools own schemas, risk, cancellation
  and result meaning. Registries only list and dispatch.
- Features own UI state and actions. Settings and shell components compose
  screens and do not hold business logic. Compact and wide are layouts, not operating systems.
- Extract real boundaries. Avoid empty scaffolding and unneeded traits or factories.
- Secrets stay in protected backend or native storage. Keep exact model pins,
  independent agent roles and disabled profiles intact.

## Rust and Dioxus

- Use the pinned Rust and dependency versions. Check the manifests before you
  choose an API. Dioxus is the 0.7 family: use `#[component]`, `Element` and
  `rsx!`, and never the old `cx`, `Scope` or `use_state` patterns.
- Server-side and first client render must match. Load server-provided state on
  the server, and run browser-only behavior after the proper lifecycle point.
- Backend and native features must not leak into web builds. Do not copy a
  generic `default = [web, desktop, server]` feature set.
- Use semantic tokens and shared primitives. `main.rs` is an entry point, not a
  component file name.

## Validation and reporting

- Ship working software, not evidence. Do not create provenance or "verified"
  receipts, evidence manifests, or numbered report iterations. A change is done
  when it compiles, its tests pass on the builder and it is committed.
- Run the whole package set at coherent points, not only filtered slices. Never
  leave a test unexecuted. Delete a test only when the behavior it covers is gone.
- Stale browser bundles, old test counts, source-string assertions and responsive
  screenshots are not native validation.
- Reasoning a provider shows must stay inspectable through streaming,
  completion, reload and reconnect. Protected provider replay stays protected.
- Build and test on the builder only. All compilation, including test fixtures and CSS, runs there.
- Delivery: after a change passes its tests on the builder, the owner's standing
  instruction is to deploy the daemon, restart its service and reinstall the
  Android APK. Tests alone are not delivery. Do not interrupt active work or
  discard phone edits to finish a deployment. If delivery cannot proceed safely,
  report the blocker instead of claiming completion.
- Documentation-only changes: check local links, the order of document precedence
  and scope consistency, and report exactly which files changed.
