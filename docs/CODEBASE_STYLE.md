# Kanto — codebase style

These preferences apply to the code described in [Architecture](ARCHITECTURE.md). They
are maintenance rules, not a demand to generate every illustrated module or
rewrite working code. The boundary rules in [Architecture](ARCHITECTURE.md) and
[AGENTS.md](../AGENTS.md) are requirements with explicit owners and prohibitions,
not optional preferences. A moved file or new forwarding wrapper does not satisfy them.
[Product](../../PRODUCT.md) defines behavior;
[Design](../../DESIGN.md) defines graphical interaction.

## 1. Dedicated corners, clear owners

- Give each responsibility one recognizable home: database access, provider
  protocols, actual harnesses, physical execution, frontend calling, presentation,
  feature behavior and platform interaction are distinct corners.
- Nest by responsibility. Children narrow the parent; they do not become a
  collection of unrelated helpers. Small owners can stay single files.
- Keep domain behavior and its tests together. Graphical features keep their
  state/actions/components together. Shared mechanics belong in primitives;
  shared nonvisual behavior belongs in frontend shared.
- Technical persistence is the deliberate exception to physical colocation:
  SQLx/SQL/schema live together in `backend/runtime/storage/db`, with query modules
  named for the domains they serve. The domain still owns its product decisions.
- Avoid catch-alls such as broad `models`, `actions`, `utils`, `manager` or
  `services` modules. A name should tell a reader what the module is responsible for.
- Do not make a crate per folder or a mechanical
  Controller → Manager → Service → Repository chain. Do not add empty scaffolding.

## 2. Plain functions first

Prefer a direct named function with explicit inputs and a meaningful result.
Use a small struct when state/lifetime needs an owner. Use a trait, enum adapter
or generic abstraction when concrete implementations actually need a shared
contract—not because a feature might someday become a plugin.

Do not wrap one function in several objects that only forward the call. Do not
hide all dependency access in an unrestricted application context. Inject narrow
dependencies at real composition boundaries; avoid process-global mutable state.

Keep registries small: enumerate and dispatch. Implement behavior in its actual
owner. Avoid a universal `execute(kind, arbitrary_json)` interface for unrelated
provider, harness, tool, storage or platform operations.

## 3. Database calls are named functions, not inline SQLx

Production SQLx/query construction belongs only in `storage/db`. Callers import
query functions or a domain query module:

```rust
use crate::storage::db::queries::conversations as conversation_queries;

// Illustrative target call; scope was established by the domain operation.
let messages = conversation_queries::list_messages(&db, &scope, cursor).await?;
```

- Split query modules by domain, not one giant database file and not one generic
  CRUD repository. Use operation names that describe the actual read/write.
- Keep bindings, typed row decoding, SQLite driver details, query tests
  and safe operation-level error context inside that corner. SQLite is the only
  supported canonical database; do not add alternate backends or parity gates.
- Return typed data and explicit outcomes; do not expose raw SQLx rows, arbitrary
  query strings or a generic map for callers to interpret independently.
- Keep scope/revision/ownership predicates in the query. Visibility should not
  let ingress/frontends bypass the authorized public domain operation.
- The domain chooses what must commit atomically. Pass the same database-owned
  transaction to participating query functions; do not commit every write on
  its own. Never wait for providers, processes or humans inside a transaction.
- Use bound values and reviewed static SQL or tightly whitelisted builders.
  Never format untrusted table/column/order fragments into SQL. Do not bypass
  query safety checks to make compilation green.
- Preserve useful joins/batching/conditional updates. No per-row round trips or
  wrapper per SQLx method. Trace the operation, safe IDs and error/constraint code,
  not secrets, message bodies or bound values.

Schema/migration SQL belongs in `storage/db/migrations`. Isolated low-level
fixtures may exercise the driver directly when that is the test's purpose; that
is not permission to spread raw SQL through production modules.

## 4. Explicit context and typed boundaries

- Machine/runtime, verified principal, resource, expected revision, selection and
  cancellation context must be explicit where relevant. Never resolve them from
  a hidden selected-machine global or compile-time repository path.
- Contracts define shared requests/events/views once. They contain no SQL,
  framework objects, native handles or full provider secrets/private replay.
  Internal persistence/provider types remain internal unless genuinely shared.
- Public user intent and private admitted execution are different types. Only
  runtime admission constructs verified/frozen execution context; do not rely on
  each new endpoint remembering to overwrite caller-supplied backend fields.
- Types should distinguish real states: unknown versus zero, received versus
  applied, running versus waiting, execution completion versus achieved intent.
  Put units/freshness/provenance on measurements that need them.
- Use meaningful typed errors at boundaries and useful internal error context.
  Do not turn failures into empty defaults, fabricated success or silent no-ops.
- Validate raw input at the boundary that understands it. Authorization still
  belongs to the domain/effect owner; frontend validation is not enforcement.
- Never log secret-bearing structs through ordinary `Debug`, raw headers or
  upstream bodies. Safe diagnostics identify operations without leaking content.

## 5. Effects, durability and concurrency

Persist accepted intent before effects; persist actual settlement before
notifications. Make retries/idempotency part of the operation's contract, not a
blanket retry helper. Unknown external effects need reconciliation, not replay.

Recheck current authority, stop state and remaining limits before new effects.
Frozen provenance is not a frozen permission to ignore later revocation.
Workers share aggregate limits and keep their own role/history. Closing a view
is not cancellation; requesting cancellation is not proof of physical stop.

Use owned tasks/processes/sessions with explicit cleanup and recovery. Do not
hold locks or database transactions across unrelated network work. Define lock
order and atomic claim boundaries where races matter. Bounded streams/queues
must expose gaps or overflow honestly rather than silently drop canonical facts.

Only the actual engine owns its internal loop. Native root/workers share one
native loop; new adapters delegate or supervise, not duplicate it. Results and
root reports use the same canonical persistence/delivery path for every engine.

## 6. Frontend and platform behavior

Features own behavior; shell, routes and Settings compose it. Compact/wide is a
layout choice, not an OS-specific second implementation. Commands, replay, diff
core and semantic tool presentation are shared with terminal frontends.

Capture client context for asynchronous work and reject stale replies before
mutating a new machine/account/resource view. Preserve drafts, uploads, editor
buffers, reading position and user selection until a matching acknowledgement
or explicit discard. A save conflict never silently replaces an unsaved buffer.

Use actual Rust/Dioxus/platform APIs and the pinned manifest versions. No old
Dioxus API patterns copied from unrelated examples. Server-rendered initial
output and hydration must agree; browser-only effects run at the proper boundary.

Dioxus application behavior is Rust-owned: **no authored runtime JavaScript, `eval` or
scripts hidden in helpers/vendor/extensions**. Framework bridges and authorized
build/test automation are different boundaries. Explicitly user-authorized
provider-adapter TypeScript/Python glue is never graphical application code
or a replacement Kanto harness. The standalone engine layer and observer
plugins are deleted. Keep only necessary official-runtime/protocol/MCP
integration inside the provider adapter, using common run/tool owners; do not
add `runs/backends`.
Dioxus builds only the web app, which uses Dioxus web/DOM. Blitz is not a
fallback or a parity gate. The GPUI desktop app owns its Rust UI; the Flutter
shell owns its Dart UI and uses the Rust mobile bridge. Use each shell's [builder and native validation path](../README.md#build-and-test).

Primitives own focus/dismiss/restore, IME/input/Undo, drag/scroll and interruption
mechanics. Platform bridges own real clipboard, capture, playback, audio focus,
window and editor operations. Use semantic appearance tokens and one effective
reduced-motion preference. Keep one active owner for each media resource.

## 7. Readability without ceremony

Use concrete nouns and verbs. Functions should expose intent rather than make a
reader reconstruct it from generic flags. Keep public APIs small and state
transitions visible. Split by responsibility, not arbitrary file-length quotas.

Comments explain invariants, ownership, uncertainty, protocol requirements and
non-obvious decisions—not what the next line already says. Pseudocode and diagrams
should match actual ownership. No completion percentages from directory counts.

Use normal Rust nesting and formatting; `main.rs` is an executable entry point.
Prefer consistent existing patterns over a novel framework for a small feature.
Remove superseded pre-release implementations instead of permanent compatibility
layers, while separately migrating and protecting real user data.

User-facing operations stay straightforward: ask, launch, continue, receive,
inspect, redirect, stop, open, save and review. IDs, admission hashes, receipts
and delivery acknowledgement are internal correctness, not mandatory paperwork.
Do not invent unresolved permission, budget, council, memory or scheduling defaults.

## 8. Tests and change discipline

Test behavior at its owner and at the boundary where it becomes observable.
Query fixtures do not establish domain authorization; browser screenshots do not
establish native behavior; protocol fixtures do not establish live provider support.
Use real race/conflict/restart/stop probes where the contract depends on them.

Move one implementation with its tests and callers; do not keep parallel stacks.
Verify the owner's boundary before calling it complete: actual feature and
dependency builds, public and private type boundaries, shared-core parity, and
authorization, transaction and lifecycle behavior—not directory names alone.
Automate those checks as real implementations land; this guide does not claim
they already exist. Check manifests, installed paths and assets after moves.
Preserve dirty work, canonical data, credentials, pairing and unsaved state.
No unrequested commit/push, paid inference, global configuration changes or reset.

Application builds/tests/packages stay on the authorized VPS. Deployment follows
existing preservation and attachment-reader guards; do not weaken them to finish
a refactor. Documentation-only changes need link/consistency/preservation checks,
not an application build or deployment.
