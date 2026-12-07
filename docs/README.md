# Kanto documentation

The active documents:

- [Architecture](ARCHITECTURE.md): what each crate and folder owns, and how a request flows through them.
- [Codebase style](CODEBASE_STYLE.md): coding and organization rules.
- [Access protocol](ACCESS_PROTOCOL.md): the managed daemon's API version and admission paths.
- [CLI and TUI interaction](CLI-UX-PARITY.md): terminal interaction design and what is still missing.
- [Product](../../PRODUCT.md): product scope and features.
- [Design](../../DESIGN.md): visual and interaction requirements.
- [Agent instructions](../AGENTS.md): rules for working on the code.

Skills, workflows, browser automation and phone supervision are part of the
product vision. Kanto is the only harness. Update the relevant document instead
of adding a new one beside it.

Database access goes through one corner, `backend/runtime/src/storage/db`, with
queries grouped by domain behind named functions. Application decisions stay
with their domain owners. See [storage in the architecture](ARCHITECTURE.md#storage).

## Scripted subagent workflows

Save `Definition { title, description, code }` through the workflow API/client or
`save_workflow`, then start an exact saved `{id, revision}` with a JSON object in
`args`. The script runs as JavaScript on QuickJS and its last expression is its
final result. JavaScript variables hold intermediate worker outputs; only the
consolidated result reports back to the caller through the ordinary background
report queue.

```javascript
await phase({ title: "Independent reviews" });
const reviews = await agents({
  specs: args.topics.map((topic) => ({ agent_id: "reviewer", prompt: topic, label: topic })),
});
await log({ message: "Reviews returned" });
const failures = reviews.filter((review) => !review.ok);
let result;
if (failures.length > 0) {
  result = { incomplete: true, workers: reviews };
} else {
  result = await agent({ agent_id: "writer", prompt: "Combine these reviews: " + JSON.stringify(reviews) });
}
result;
```

`agent({agent_id, prompt, schema, label, isolation: "worktree"})`
waits for one ordinary Kanto worker and returns a dictionary with `run_id`,
`agent_id`, `status`, `admitted`, `ok`, `result`, `output` and `error`. A refused
admission has no run ID; a schema failure retains the actual completed run ID and
status with `ok=False`. Optional `schema` requests a JSON
answer and validates it without retrying; otherwise `result` is the worker's text.
`output` retains any worktree note. `reports` contains settled descendant/command
reports (up to 64; `reports_omitted` marks overflow). Large output and result
previews may be null; the full results remain in the worker runs. These values
stay inside the script and are never forwarded separately to the lead. A worker
error is returned as data; a failed
settlement stops the script because its effects may be uncertain. `agents({specs})`
awaits a bounded batch in input order. Use ordinary JavaScript loops, conditions
and array methods; host calls return promises, so await them.
No imports, filesystem, shell, network, credentials or provider history are exposed
to the script. Workers use their own profiles and ordinary authorized tools.

`StartWorkflow { reference, args, task }` at `/api/workflows/runs/start` admits an
ordinary independent task using the authenticated session/device. Its `task` is a
`SubmitTask` with a stable operation ID, assignment/context and explicit
`TaskLimits`. Retry the exact operation after a lost reply; changing arguments or
script version requires a new ID. The root does not need a model and makes no
inference calls. Supply exact default model pins for inheritance, or select models
explicitly in worker profiles. The dispatcher runs it in the background. A
`start_workflow` tool call from an ordinary chat or existing task launches a
background child sharing its original accepted ledger, captured context and exact
default pins. No separate task form is required. Connector sender-scoped launches
and nested scripts are unsupported.

The original accepted chat/task ledger controls elapsed time, model attempts and
tool calls live for the whole tree. A task's accepted concurrency cap also applies;
ordinary chats currently have no configured worker-cap dimension. Phase/log callbacks and each worker launch spend tool calls; the script
root spends no model attempts. Resource ceilings are 64 workers per batch (also
within any accepted `parallel_workers` cap), 512 total worker calls and 512 host
callbacks, 128 KiB code/final output, 64 KiB arguments/print and 256 MiB interpreter
memory. The 1 MiB aggregate batch boundary can reject large returned results;
canonical child runs still retain their outputs.

Inspect `/api/workflows/runs/inspect` or `WorkflowsConnection::inspect_workflow_run`
for the captured version/arguments and final result. Existing run snapshots/events
and worker trees retain phases, logs, labels, prompts, usage and actual child links.

Pause with `/api/workflows/runs/pause` or `pause_workflow_run(run_id, paused)`. A
paused run admits no new host call; running workers finish and the deadline keeps
running. `paused: false` resumes it. Inspection reports `paused`.

Use `/api/workflows/runs/stop`, `stop_workflow_run`, task cancellation or
`subagent_stop`; the workflow stop endpoint waits for subtree cleanup and reports a
pending-cleanup error if its wait expires. Stop reaches canonical background jobs
started anywhere in the subtree, including jobs whose starting worker already
completed, and awaits their actual command owners. Successful worker callbacks
also settle their descendants and jobs before returning; the final script report
is published only after owned work settles. Every script worker uses ordinary
delegation tool policy, Bot approval and before/after hooks. Isolated checkout
creation follows transactional worker-capacity admission, and cleanup failures
retain the actual child/checkout identity. Closing the conversation does not stop
accepted work. Steering and automatic replay are unsupported. Restarted scripts
are interrupted with retained child results; inspect
uncertain effects before explicitly starting another operation. Scheduled
workflow starts reuse existing schedules with a pinned definition and arguments.
Event triggers and graphical/CLI authoring controls still need client integration
and matching application acceptance; their source is being integrated.

## Skills catalog access

Git and folder preview/installation remain available. The official
[skills.sh API](https://skills.sh/docs/api) requires a Vercel OIDC token. Its
search endpoint returns `401 authentication_required` without one. Kanto does not
currently have a supported native authentication route for that catalog, so
catalog browsing remains blocked; do not substitute scraping or imply that an
ordinary user sign-in enables it.
