#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createNetServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser && existsSync(browser), "usage: native-forensic-debug-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(agent), `agentfox binary does not exist: ${agent}`);

const fixture = createServer((_request, response) => {
  response.writeHead(200, { "cache-control": "no-store", "content-type": "text/html; charset=utf-8" });
  response.end("<!doctype html><title>forensic daemon</title>");
});
await new Promise((resolve, reject) => {
  fixture.once("error", reject);
  fixture.listen(0, "127.0.0.1", resolve);
});
const fixtureUrl = `http://127.0.0.1:${fixture.address().port}/`;
const roots = new Set();
const daemons = new Set();

async function freePort() {
  const server = createNetServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const port = server.address().port;
  await new Promise(resolve => server.close(resolve));
  return port;
}

async function startDaemon(debugAccess, suffix) {
  const state = mkdtempSync(join(tmpdir(), `agentfox-forensic-${suffix}-`));
  roots.add(state);
  const port = await freePort();
  const child = spawn(agent, ["daemon"], {
    env: {
      ...process.env,
      AGENTFOX_BACKEND: "native-bidi-v2",
      AGENTFOX_DEBUG_ACCESS: debugAccess ? "1" : "0",
      AGENTFOX_ENGINE_BROWSER: browser,
      AGENTFOX_ENGINE_RENDER_MODE: "native-headless",
      AGENTFOX_HOST: "127.0.0.1",
      AGENTFOX_PERSIST: "0",
      AGENTFOX_PORT: String(port),
      AGENTFOX_STATE_DIR: state,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  daemons.add(child);
  let logs = "";
  child.stdout.on("data", chunk => (logs += chunk));
  child.stderr.on("data", chunk => (logs += chunk));
  const daemon = { base: `http://127.0.0.1:${port}`, child, logs: () => logs, state };
  for (let attempt = 0; attempt < 400; attempt++) {
    if (child.exitCode !== null) throw new Error(`daemon exited early\n${logs}`);
    try {
      if ((await fetch(`${daemon.base}/health`)).ok) return daemon;
    } catch {}
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  throw new Error(`daemon did not become healthy\n${logs}`);
}

async function request(daemon, path, options = {}, expectedStatus = 200) {
  let response;
  for (let attempt = 0; attempt < 50; attempt++) {
    try {
      response = await fetch(`${daemon.base}${path}`, options);
      break;
    } catch (error) {
      if (daemon.child.exitCode !== null || attempt === 49) throw error;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  }
  const value = await response.json();
  assert.equal(response.status, expectedStatus, JSON.stringify(value));
  return value;
}

function command(daemon, session, commandName, payload = {}, expectedStatus = 200, signal) {
  return request(
    daemon,
    "/command",
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ session, command: commandName, payload }),
      signal,
    },
    expectedStatus
  );
}

function descendants(pid) {
  const found = new Set();
  const pending = [pid];
  while (pending.length) {
    const parent = pending.pop();
    let text = "";
    try { text = readFileSync(`/proc/${parent}/task/${parent}/children`, "utf8"); } catch {}
    for (const value of text.trim().split(/\s+/).filter(Boolean)) {
      const child = Number(value);
      if (!found.has(child)) {
        found.add(child);
        pending.push(child);
      }
    }
  }
  return [...found];
}

async function waitGone(pids) {
  for (let attempt = 0; attempt < 400; attempt++) {
    if (pids.every(pid => !existsSync(`/proc/${pid}`))) return;
    await new Promise(resolve => setTimeout(resolve, 25));
  }
  assert.fail(`processes survived cleanup: ${pids.filter(pid => existsSync(`/proc/${pid}`)).join(", ")}`);
}

async function stopDaemon(daemon) {
  const pids = descendants(daemon.child.pid);
  daemon.child.kill("SIGTERM");
  const code = await new Promise(resolve => {
    const timer = setTimeout(() => daemon.child.kill("SIGKILL"), 20_000);
    daemon.child.once("close", value => {
      clearTimeout(timer);
      resolve(value);
    });
  });
  daemons.delete(daemon.child);
  assert([0, null].includes(code), daemon.logs());
  await waitGone(pids);
}

async function waitFor(callback, label) {
  for (let attempt = 0; attempt < 400; attempt++) {
    const value = await callback();
    if (value) return value;
    await new Promise(resolve => setTimeout(resolve, 10));
  }
  throw new Error(`timed out waiting for ${label}`);
}

async function disabledGate() {
  const daemon = await startDaemon(false, "disabled");
  try {
    await command(daemon, "disabled", "open", { url: fixtureUrl });
    const status = await command(daemon, "disabled", "debug", { action: "status" });
    assert.equal(status.enabled, false);
    assert.equal(status.debuggerAttached, false);
    const denied = await command(daemon, "disabled", "debug", { action: "start" }, 422);
    assert.match(denied.error.message, /AGENTFOX_DEBUG_ACCESS=1/);
  } finally {
    await stopDaemon(daemon);
  }
}

async function enabledForensics() {
  const daemon = await startDaemon(true, "enabled");
  const lostPids = new Set();
  try {
    await command(daemon, "debug", "open", { url: fixtureUrl });
    let measured = await command(daemon, "debug", "debuggee-status");
    assert.equal(measured.value.debuggerAttached, false, JSON.stringify(measured));
    assert.equal(measured.value.debuggerAttachedRealms, 0, JSON.stringify(measured));
    assert.equal(measured.value.debuggerAttachedWorkers, 0, JSON.stringify(measured));
    assert.equal(measured.value.coverage.unavailableProcesses, 0, JSON.stringify(measured));
    assert.equal(measured.value.diagnosticCreatesDebugger, false);
    let status = await command(daemon, "debug", "debug", { action: "status" });
    assert.equal(status.value.debuggerAttached, false);
    const started = await command(daemon, "debug", "debug", { action: "start" });
    assert.equal(started.value.debuggerAttached, true);
    measured = await command(daemon, "debug", "debuggee-status");
    assert.equal(measured.value.debuggerAttached, true, JSON.stringify(measured));
    assert(measured.value.debuggerAttachedRealms >= 1, JSON.stringify(measured));
    assert.equal(started.value.scope, "window-context");
    assert.equal(started.value.workerDebugging, false);

    await command(daemon, "debug", "eval", {
      expression: `eval("function nested(value){return value+1}\\nfunction trigger(){\\n let hidden=41;\\n hidden+=nested(1);\\n return hidden;\\n}\\n//# sourceURL=daemon-debug.js")`,
    });
    const sources = await command(daemon, "debug", "debug", {
      action: "sources", include_sensitive: true, limit: 1000,
    });
    const source = sources.value.sources.find(item => item.url === "daemon-debug.js");
    assert(source, JSON.stringify(sources));
    const watch = await command(daemon, "debug", "debug", {
      action: "watch", operation: "add", expression: "hidden", include_sensitive: true,
    });
    const breakpoint = await command(daemon, "debug", "debug", {
      action: "breakpoint-add", source: source.id, line: 4,
    });
    const listed = await command(daemon, "debug", "debug", { action: "breakpoints" });
    assert.equal(listed.value.total, 1);
    assert.equal(listed.value.bounds.maxBreakpoints, 1024);

    const execution = command(daemon, "debug", "debug", {
      action: "execute", expression: "trigger()", include_sensitive: true,
    });
    let paused = await waitFor(async () => {
      const value = await command(daemon, "debug", "debug", { action: "paused", include_sensitive: true });
      return value.value.paused ? value : null;
    }, "daemon breakpoint pause");
    const scope = paused.value.scopes.findIndex(item => item.variables.hidden);
    assert(scope >= 0, JSON.stringify(paused));
    assert(paused.value.watches.some(item => item.id === watch.value.watch));
    await command(daemon, "debug", "debug", {
      action: "set-variable", scope, name: "hidden", value: 99, include_sensitive: true,
    });
    const evaluated = await command(daemon, "debug", "debug", {
      action: "evaluate", expression: "hidden", include_sensitive: true,
    });
    assert.equal(evaluated.value.result.value, 99);
    await command(daemon, "debug", "debug", { action: "step-over" });
    paused = await waitFor(async () => {
      const value = await command(daemon, "debug", "debug", { action: "frames", include_sensitive: true });
      return value.value.paused && value.value.reason === "step-over" ? value : null;
    }, "daemon step-over pause");
    assert(paused.value.frames.length > 0);
    await command(daemon, "debug", "debug", { action: "resume" });
    const executionResult = await execution;
    assert.equal(executionResult.value.result.value, 101);

    const coverage = await command(daemon, "debug", "debug", {
      action: "coverage", source: source.id, limit: 1000, include_sensitive: true,
    });
    assert(coverage.value.coverage.some(point => point.count > 0), JSON.stringify(coverage));

    const controller = new AbortController();
    const cancelled = command(daemon, "debug", "debug", {
      action: "execute",
      expression: "new Promise(resolve => setTimeout(() => resolve(7), 400))",
      include_sensitive: true,
    }, 200, controller.signal);
    setTimeout(() => controller.abort(), 20);
    await assert.rejects(cancelled, error => error.name === "AbortError");
    await new Promise(resolve => setTimeout(resolve, 500));
    status = await command(daemon, "debug", "debug", { action: "status" });
    assert.equal(status.value.debuggerAttached, true, "HTTP cancellation must not desynchronize or detach the debugger");

    await command(daemon, "debug", "debug", {
      action: "breakpoint-remove", breakpoint: breakpoint.value.breakpoint,
    });
    await command(daemon, "debug", "debug", {
      action: "watch", operation: "remove", watch: watch.value.watch, include_sensitive: true,
    });
    const heap = await command(daemon, "debug", "debug", {
      action: "heap-snapshot", maxBytes: 64 * 1024 * 1024, include_sensitive: true,
    });
    assert.equal(heap.value.debuggerAttachedDuringCapture, true);
    assert.equal(heap.value.debuggerAttached, false);
    assert(heap.value.bytes > 0 && heap.value.bytes <= 64 * 1024 * 1024);
    status = await command(daemon, "debug", "debug", { action: "status" });
    assert.equal(status.value.debuggerAttached, false);
    measured = await command(daemon, "debug", "debuggee-status");
    assert.equal(measured.value.debuggerAttached, false, JSON.stringify(measured));
    assert.equal(measured.value.debuggerAttachedRealms, 0, JSON.stringify(measured));
    const census = await command(daemon, "debug", "debug", {
      action: "heap-census", heap: heap.value.heap, include_sensitive: true,
    });
    assert(census.value.census);
    const exported = join(daemon.state, "heap.fxsnapshot");
    const exportResult = await command(daemon, "debug", "debug", {
      action: "heap-export", heap: heap.value.heap, path: exported, include_sensitive: true,
    });
    assert.equal(exportResult.mode, "0600");
    assert.equal(statSync(exported).mode & 0o777, 0o600);
    assert.equal(statSync(exported).size, heap.value.bytes);
    await command(daemon, "debug", "debug", {
      action: "heap-delete", heap: heap.value.heap,
    });
    await command(daemon, "debug", "debug", { action: "stop" });
    await command(daemon, "debug", "debug", { action: "stop" });

    await command(daemon, "debug", "debug", { action: "start" });
    await command(daemon, "debug", "navigate", { url: `${fixtureUrl}?navigation=1` });
    status = await command(daemon, "debug", "debug", { action: "status" });
    assert.equal(status.value.debuggerAttached, false, "navigation must detach the old window debugger");
    measured = await command(daemon, "debug", "debuggee-status");
    assert.equal(measured.value.debuggerAttached, false, JSON.stringify(measured));
    assert.equal(measured.value.debuggerAttachedRealms, 0, JSON.stringify(measured));

    await command(daemon, "loss", "open", { url: fixtureUrl });
    await command(daemon, "loss", "debug", { action: "start" });
    const session = (await request(daemon, "/sessions")).sessions.find(item => item.id === "loss");
    const browserPid = session.diagnostics.browserPid;
    for (const pid of [browserPid, ...descendants(browserPid)]) lostPids.add(pid);
    const interrupted = command(daemon, "loss", "debug", {
      action: "execute",
      expression: "new Promise(resolve => setTimeout(() => resolve(1), 5000))",
      include_sensitive: true,
    }, 500);
    await new Promise(resolve => setTimeout(resolve, 50));
    process.kill(browserPid, "SIGKILL");
    const failure = await interrupted;
    assert.equal(failure.error.code, "internal_error");
    await request(daemon, "/sessions/loss", { method: "DELETE" }, 500);

    await command(daemon, "recovery", "open", { url: fixtureUrl });
    assert.equal((await command(daemon, "recovery", "get", { kind: "title" })).value, "forensic daemon");
    await command(daemon, "recovery", "debug", { action: "start" });
  } finally {
    await stopDaemon(daemon);
    await waitGone([...lostPids]);
  }
}

try {
  await disabledGate();
  await enabledForensics();
  console.log(JSON.stringify({
    cancellationRecovery: true,
    concurrentPauseControl: true,
    disabledGate: true,
    heapExport0600: true,
    navigationDetach: true,
    processLossCleanup: true,
    runtimeZeroDebuggees: true,
    sourceCoverage: true,
  }));
} finally {
  for (const daemon of daemons) daemon.kill("SIGKILL");
  await new Promise(resolve => fixture.close(resolve));
  for (const root of roots) rmSync(root, { recursive: true, force: true });
}
