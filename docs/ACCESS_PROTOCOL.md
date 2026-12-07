# Access-aware admission compatibility

The managed daemon API version in `kanto_contracts::daemon` requires v3 composer
submission, retry and read-only observation. This is an execution boundary, not
a UI capability claim.

| Operation | Only supported admission path |
| --- | --- |
| Composer submission | `/api/v3/agent/composer/submit` |
| Composer submission status | `/api/v3/agent/composer/submission/status` |
| Run retry and status | `/api/v3/agent/run/retry`, `/api/v3/agent/run/retry/status` |
| Run snapshot and events | `/api/v3/agent/run/snapshot`, `/api/v3/agent/run/stream` |
| Direct chat run | `/api/v2/agent/run/start` |
| Independent executable task | `/api/v2/tasks/submit` |

The shared paths live in `kanto_contracts::daemon::admission`; Dioxus registration
uses guarded matching literals. HTTP, browser, private Unix, paired Iroh and
in-process clients use the same typed `ServiceConnection` operations. There is
no execution handler at the old `/api/agent/run/start` or `/api/tasks/submit`.
A missing versioned route reports incompatibility and never retries against an
old URL. HTTP/browser transports do not follow admission redirects. Iroh
application ingress dispatches only registered authenticated operations and
explicitly refuses the retired admission paths.

Every public `AgentChatIntent` must contain an explicit `access_scope`:
`read_only`, `workspace_write`, `auto_review` or `full_access`. Omitted, null or
unknown values fail decoding, including intents nested inside task submissions. Frontends
resolve new-chat defaults and saved choices **before** sending; failures to
load/save a captured choice must not start work. Selection is user intent,
not a grant: current principal/resource authorization and runtime enforcement
still decide what can happen. Build/Plan remains independent of access; the
existing task contract still rejects Plan task submissions.

Strict protected local attach and bundle validation require the exact shared
API version. This does not replace the versioned admission path: a daemon can
restart or downgrade after readiness. The retained connection still cannot
submit a new run/task to an old execution handler. Pairing tickets, Iroh
framing, read/list/inspect/cancel paths and terminal JSONL record versions are
unchanged.

No SQLite migration or historical snapshot is rewritten by this protocol.
Missing access provenance in a private historical admitted snapshot remains
unknown and denied by runtime policy; the required public field never repairs
it. Existing run/model/access snapshots, task operation IDs, continuation
custody, auth expectations, principal parsing and stream framing are retained.
Provider compatibility inference endpoints return model/tool-call data without
executing Kanto tools; title-only sidebar tasks are not executable admissions.
Workspace file/Git/terminal operations remain separate authority boundaries.

## Checks

`scripts/check-access-protocol.py` and its Python regression probes enforce
exact source routes and local version equality. `scripts/check-foundations.sh`
includes this guard. The packager verifies the generated bundle against the
built daemon before publishing it. These checks do **not** prove runtime or
native behavior.

Rust fixtures cover success-counting legacy handlers (zero legacy mutation
calls by new clients), rejected redirects, downgrade after protected attach,
explicit scope decoding, real registered admissions with disposable storage
and a loopback-only provider, paired-device verification/refusal, and captured
client reply generations. They run in the normal VPS workspace tests; no live
providers or real installation data are needed.
