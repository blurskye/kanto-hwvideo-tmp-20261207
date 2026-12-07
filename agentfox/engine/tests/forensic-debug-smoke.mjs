#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2];
assert(browser, "usage: forensic-debug-smoke.mjs /path/to/agentfox-engine/agentfox");
const profile = await mkdtemp(join(tmpdir(), "agentfox-forensic-"));
const browserTemp = await mkdtemp(join(tmpdir(), "agentfox-forensic-tmp-"));
const child = spawn(browser, ["--no-remote", "--headless", "--profile", profile, "--webdriver-bidi-pipe", "about:blank"], {
  env: {
    ...process.env,
    AGENTFOX_DEBUG_ACCESS: "1",
    MOZ_CRASHREPORTER_DISABLE: "1",
    TMPDIR: browserTemp,
  },
  stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"],
});
let pending = Buffer.alloc(0), sequence = 0, stderr = "";
const waiters = new Map();
child.stderr.on("data", chunk => (stderr += chunk));
child.stdio[4].on("data", chunk => {
  pending = Buffer.concat([pending, chunk]);
  for (;;) {
    const nul = pending.indexOf(0);
    if (nul < 0) break;
    const packet = JSON.parse(pending.subarray(0, nul));
    pending = pending.subarray(nul + 1);
    const waiter = waiters.get(packet.id);
    if (!waiter) continue;
    waiters.delete(packet.id);
    clearTimeout(waiter.timer);
    packet.type === "error" ? waiter.reject(Error(JSON.stringify(packet))) : waiter.resolve(packet.result);
  }
});
function call(method, params = {}) {
  const id = ++sequence;
  child.stdio[3].write(JSON.stringify({ id, method, params }) + "\0");
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error(`timeout ${method}: ${stderr}`)), 30_000);
    waiters.set(id, { reject, resolve, timer });
  });
}
async function waitFor(callback, label) {
  for (let attempt = 0; attempt < 300; attempt++) {
    const value = await callback();
    if (value) return value;
    await new Promise(resolve => setTimeout(resolve, 10));
  }
  throw Error(`timeout waiting for ${label}`);
}

try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const context = (await call("browsingContext.getTree")).contexts[0].context;
  await call("browsingContext.navigate", { context, url: "data:text/html,<title>forensic</title><iframe srcdoc='<title>frame</title>'></iframe><script>globalThis.dedicated=new Worker('data:text/javascript,setInterval(()=>{},1000)');globalThis.shared=new SharedWorker('data:text/javascript,onconnect=e=>e.ports[0].start()');navigator.serviceWorker?.register('data:text/javascript,self.addEventListener(%22fetch%22,()=>{})').catch(()=>{});</script>", wait: "complete" });
  await new Promise(resolve => setTimeout(resolve, 200));
  let measured = await call("agentfox:debug.run", { context, action: "debuggee-status" });
  assert.equal(measured.debuggerAttached, false, JSON.stringify(measured));
  assert.equal(measured.debuggerAttachedRealms, 0, JSON.stringify(measured));
  assert.equal(measured.debuggerAttachedWorkers, 0, JSON.stringify(measured));
  assert(measured.processes.flatMap(process => process.workers || []).length >= 1, JSON.stringify(measured));
  assert.equal(measured.coverage.unavailableProcesses, 0, JSON.stringify(measured));
  assert.equal(measured.diagnosticCreatesDebugger, false);
  let status = await call("agentfox:debug.run", { context, action: "status" });
  assert.equal(status.debuggerAttached, false);
  const started = await call("agentfox:debug.run", { context, action: "start" });
  assert.equal(started.debuggerAttached, true);
  measured = await call("agentfox:debug.run", { context, action: "debuggee-status" });
  assert.equal(measured.debuggerAttached, true, JSON.stringify(measured));
  assert(measured.debuggerAttachedRealms >= 1, JSON.stringify(measured));
  assert.equal(started.devToolsOpened, false);
  assert.equal(started.scope, "window-context");
  assert.equal(started.workerDebugging, false);

  await call("script.evaluate", {
    target: { context }, awaitPromise: true, resultOwnership: "none",
    expression: `eval("function nested(value){ return value + 1 }\\nfunction trigger(){\\n let hidden=41;\\n hidden += nested(1);\\n return hidden;\\n}\\n//# sourceURL=agentfox-debug.js"); import('data:text/javascript,export const moduleValue=7').then(()=>true)`,
  });
  const sources = await call("agentfox:debug.run", { context, action: "sources", limit: 1000 });
  const source = sources.sources.find(item => item.url === "agentfox-debug.js");
  assert(source, JSON.stringify(sources));
  assert.equal(source.category, "eval");
  assert(sources.sources.some(item => ["data", "module"].includes(item.category)), JSON.stringify(sources));
  const text = await call("agentfox:debug.run", { context, action: "source", source: source.id });
  assert.match(text.text, /hidden/);
  const search = await call("agentfox:debug.run", { context, action: "search", query: "hidden", limit: 20 });
  assert(search.matches.some(match => match.source === source.id));

  const watch = await call("agentfox:debug.run", { context, action: "watch", operation: "add", expression: "hidden" });
  assert.match(watch.watch, /^watch-/);
  const breakpoint = await call("agentfox:debug.run", { context, action: "breakpoint-add", source: source.id, line: 4 });
  const evaluation = call("script.evaluate", { target: { context }, expression: "trigger()", awaitPromise: true, resultOwnership: "none" });
  const paused = await waitFor(async () => {
    const value = await call("agentfox:debug.run", { context, action: "paused" });
    return value.paused ? value : null;
  }, "breakpoint pause");
  const scope = paused.scopes.findIndex(item => item.variables.hidden);
  assert(scope >= 0, JSON.stringify(paused));
  assert(paused.watches.some(item => item.id === watch.watch));
  await call("agentfox:debug.run", { context, action: "set-variable", scope, name: "hidden", value: 99 });
  await call("agentfox:debug.run", { context, action: "step-over" });
  await waitFor(async () => {
    const value = await call("agentfox:debug.run", { context, action: "paused" });
    return value.paused && value.reason === "step-over" ? value : null;
  }, "step-over pause");
  await call("agentfox:debug.run", { context, action: "resume" });
  const result = await evaluation;
  assert.equal(result.result.value, 101);
  await call("agentfox:debug.run", { context, action: "breakpoint-remove", breakpoint: breakpoint.breakpoint });
  const coverage = await call("agentfox:debug.run", { context, action: "coverage", source: source.id, limit: 1000 });
  assert(coverage.coverage.some(point => point.count > 0), JSON.stringify(coverage));
  await call("agentfox:debug.run", { context, action: "watch", operation: "remove", watch: watch.watch });

  const heap = await call("agentfox:debug.run", { context, action: "heap-snapshot", maxBytes: 64 * 1024 * 1024 });
  assert.match(heap.heap, /^heap-[0-9a-f-]{36}$/);
  assert.equal(heap.debuggerAttachedDuringCapture, true);
  assert.equal(heap.debuggerAttached, false);
  assert(heap.bytes > 0 && heap.bytes <= 64 * 1024 * 1024);
  const other = (await call("browsingContext.create", { type: "tab" })).context;
  await assert.rejects(
    call("agentfox:debug.run", { context: other, action: "heap-read", heap: heap.heap, maxBytes: 16 }),
    /unknown heap ID for this window context/
  );
  await call("browsingContext.close", { context: other });
  const census = await call("agentfox:debug.run", { context, action: "heap-census", heap: heap.heap });
  assert(census.census);
  const dominator = await call("agentfox:debug.run", { context, action: "heap-dominator", heap: heap.heap, limit: 16 });
  assert(dominator.retainedSize > 0);
  if (dominator.children.length) {
    const node = dominator.children[0].id;
    const object = await call("agentfox:debug.run", { context, action: "heap-object", heap: heap.heap, node });
    assert(object.object);
    const retaining = await call("agentfox:debug.run", { context, action: "heap-retaining-paths", heap: heap.heap, node, limit: 2 });
    assert(Array.isArray(retaining.paths));
    assert(retaining.paths.length <= 2);
  }
  const chunk = await call("agentfox:debug.run", { context, action: "heap-read", heap: heap.heap, maxBytes: 1024 });
  assert(chunk.bytes && chunk.capturedBytes <= 1024);
  await call("agentfox:debug.run", { context, action: "stop" });
  status = await call("agentfox:debug.run", { context, action: "status" });
  assert.equal(status.debuggerAttached, false);
  measured = await call("agentfox:debug.run", { context, action: "debuggee-status" });
  assert.equal(measured.debuggerAttached, false, JSON.stringify(measured));
  assert.equal(measured.debuggerAttachedRealms, 0, JSON.stringify(measured));

  await call("agentfox:debug.run", { context, action: "start" });
  await call("browsingContext.navigate", { context, url: "data:text/html,<title>new-global</title>", wait: "complete" });
  status = await call("agentfox:debug.run", { context, action: "status" });
  assert.equal(status.debuggerAttached, false, "navigation must destroy and detach the old debug module");
  measured = await call("agentfox:debug.run", { context, action: "debuggee-status" });
  assert.equal(measured.debuggerAttached, false, JSON.stringify(measured));
  assert.equal(measured.debuggerAttachedRealms, 0, JSON.stringify(measured));
  assert((await call("agentfox:debug.run", { context, action: "heap-census", heap: heap.heap })).census);
  await call("agentfox:debug.run", { context, action: "heap-delete", heap: heap.heap });
  await call("agentfox:debug.run", { context, action: "start" });
  assert.doesNotMatch(stderr, /exited on signal|MOZ_CRASH/, stderr);

  console.log(JSON.stringify({ coverage: true, explicitAttach: true, heap: true, navigationDetach: true, retainingPaths: true, runtimeZeroDebuggees: true, scopes: true, sources: true, stepping: true, watches: true }));
} finally {
  child.kill("SIGTERM");
  if (child.exitCode === null) await new Promise(resolve => child.once("close", resolve));
  await rm(profile, { force: true, recursive: true });
  await rm(browserTemp, { force: true, recursive: true });
}
