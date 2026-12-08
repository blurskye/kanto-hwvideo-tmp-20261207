#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { createServer as createNetServer } from "node:net";
import {
  chmodSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser, "usage: tests/native-daemon-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(browser), `browser does not exist: ${browser}`);
assert(existsSync(agent), `agent does not exist: ${agent}`);

const fixture = createServer((request, response) => {
  response.writeHead(200, {
    "Cache-Control": "no-store",
    "Content-Type": "text/html; charset=utf-8",
  });
  response.end(`<!doctype html>
    <title>AgentFox native daemon fixture</title>
    <h1 id="heading">Native daemon</h1>
    <div id="markup"><b>direct BiDi</b></div>
    <script>window.fixturePath = ${JSON.stringify(request.url)};</script>`);
});
await new Promise((resolve, reject) => {
  fixture.once("error", reject);
  fixture.listen(0, "127.0.0.1", resolve);
});
const fixtureUrl = `http://127.0.0.1:${fixture.address().port}/page`;
const roots = new Set();
const daemons = new Set();
const limitsRequested = [
  "AGENTFOX_CGROUP_CPU_PERCENT",
  "AGENTFOX_CGROUP_MEMORY_HIGH",
  "AGENTFOX_CGROUP_MEMORY_MAX",
  "AGENTFOX_CGROUP_PIDS_MAX",
].some(name => process.env[name] !== undefined);
const cgroupRoot =
  process.env.AGENTFOX_CGROUP_ROOT ??
  `/sys/fs/cgroup/user.slice/user-${process.getuid()}.slice/user@${process.getuid()}.service/app.slice`;

function cgroupScopes() {
  try {
    return readdirSync(cgroupRoot).filter(name => name.startsWith("agentfox-") && name.endsWith(".scope")).sort();
  } catch {
    return [];
  }
}

const baselineCgroups = cgroupScopes();

function privateRoot(prefix) {
  const root = mkdtempSync(join(tmpdir(), prefix));
  chmodSync(root, 0o700);
  roots.add(root);
  return root;
}

async function freePort() {
  const server = createNetServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const { port } = server.address();
  await new Promise(resolve => server.close(resolve));
  return port;
}

async function startDaemon(mode, suffix) {
  const state = privateRoot(`agentfox-native-daemon-${suffix}-`);
  const port = await freePort();
  const environment = {
    ...process.env,
    AGENTFOX_BACKEND: "native-bidi-v2",
    AGENTFOX_ENGINE_BROWSER: browser,
    AGENTFOX_ENGINE_RENDER_MODE: mode,
    AGENTFOX_HOST: "127.0.0.1",
    AGENTFOX_PORT: String(port),
    AGENTFOX_STATE_DIR: state,
    AGENTFOX_TIMEOUT: "10",
  };
  const child = spawn(agent, ["daemon"], {
    env: environment,
    stdio: ["ignore", "pipe", "pipe"],
  });
  daemons.add(child);
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", chunk => (stdout += chunk));
  child.stderr.on("data", chunk => (stderr += chunk));
  const base = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(`native daemon exited early (${child.exitCode})\n${stdout}\n${stderr}`);
    }
    try {
      const response = await fetch(`${base}/health`);
      if (response.ok) {
        const health = await response.json();
        assert.equal(health.backend, "native-bidi-v2");
        return { base, child, environment, state, logs: () => ({ stdout, stderr }) };
      }
    } catch {}
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  throw new Error(`native daemon did not become healthy\n${stdout}\n${stderr}`);
}

async function request(daemon, method, path, body, expectedStatus = 200, signal) {
  const response = await fetch(`${daemon.base}${path}`, {
    method,
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal,
  });
  const value = await response.json();
  assert.equal(response.status, expectedStatus, JSON.stringify(value));
  return value;
}

function command(daemon, session, name, payload = {}, expectedStatus = 200, signal) {
  return request(
    daemon,
    "POST",
    "/command",
    { session, command: name, payload },
    expectedStatus,
    signal
  );
}

function descendants(pid) {
  const found = new Set();
  const pending = [pid];
  while (pending.length) {
    const parent = pending.pop();
    let children = "";
    try {
      children = readFileSync(`/proc/${parent}/task/${parent}/children`, "utf8");
    } catch {}
    for (const text of children.trim().split(/\s+/).filter(Boolean)) {
      const child = Number(text);
      if (!found.has(child)) {
        found.add(child);
        pending.push(child);
      }
    }
  }
  return [...found];
}

function processCommand(pid) {
  try {
    return readFileSync(`/proc/${pid}/cmdline`, "utf8").replaceAll("\0", " ");
  } catch {
    return "";
  }
}

function assertNativeTree(daemon) {
  const commands = descendants(daemon.child.pid).map(processCommand).join("\n").toLowerCase();
  for (const forbidden of ["node", "playwright", "juggler", "geckodriver", "marionette"]) {
    assert(!commands.includes(forbidden), `native daemon spawned forbidden runtime ${forbidden}:\n${commands}`);
  }
}

async function waitGone(pids) {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    if (pids.every(pid => !existsSync(`/proc/${pid}`))) return;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  assert.fail(`processes survived cleanup: ${pids.filter(pid => existsSync(`/proc/${pid}`)).join(", ")}`);
}

async function stopDaemon(daemon) {
  const pids = descendants(daemon.child.pid);
  daemon.child.kill("SIGTERM");
  const code = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      daemon.child.kill("SIGKILL");
      reject(new Error(`daemon SIGTERM timed out: ${JSON.stringify(daemon.logs())}`));
    }, 20_000);
    daemon.child.once("close", value => {
      clearTimeout(timer);
      resolve(value);
    });
  });
  daemons.delete(daemon.child);
  assert.equal(code, 0, JSON.stringify(daemon.logs()));
  await waitGone(pids);
  assert(!existsSync(join(daemon.state, "daemon.pid")), "daemon pid file leaked");
}

async function mcpCheck(daemon) {
  const child = spawn(agent, ["mcp"], {
    env: daemon.environment,
    stdio: ["pipe", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr.on("data", chunk => (stderr += chunk));
  const responses = [];
  let pending = "";
  child.stdout.on("data", chunk => {
    pending += chunk;
    for (;;) {
      const newline = pending.indexOf("\n");
      if (newline < 0) break;
      const line = pending.slice(0, newline).trim();
      pending = pending.slice(newline + 1);
      if (line) responses.push(JSON.parse(line));
    }
  });
  child.stdin.write(`${JSON.stringify({
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "smoke", version: "1" } },
  })}\n`);
  child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized", params: {} })}\n`);
  child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/list", params: {} })}\n`);
  child.stdin.write(`${JSON.stringify({
    jsonrpc: "2.0",
    id: 3,
    method: "tools/call",
    params: { name: "browser.see", arguments: { session: "persist", view: "get", kind: "title" } },
  })}\n`);
  const deadline = Date.now() + 10_000;
  while (responses.filter(value => value.id !== undefined).length < 3 && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  child.stdin.end();
  const code = await new Promise(resolve => child.once("close", resolve));
  assert.equal(code, 0, stderr);
  assert.equal(responses.find(value => value.id === 1)?.result.protocolVersion, "2025-03-26");
  assert.equal(responses.find(value => value.id === 2)?.result.tools.length, 6);
  assert(responses.find(value => value.id === 2)?.result.tools.some(tool => tool.name === "browser.command"));
  const call = responses.find(value => value.id === 3)?.result;
  assert(call && !call.isError, JSON.stringify(call));
  assert(JSON.stringify(call).includes("AgentFox native daemon fixture"));
}

async function runHeadless() {
  const daemon = await startDaemon("native-headless", "headless");
  const browserPids = new Set();
  try {
    const opened = await command(daemon, "persist", "open", { url: fixtureUrl });
    assert.equal(opened.url, fixtureUrl);
    assert.equal((await command(daemon, "persist", "get", { kind: "title" })).value, "AgentFox native daemon fixture");
    assert.equal((await command(daemon, "persist", "get", { kind: "text", selector: "#heading" })).value, "Native daemon");
    assert.equal((await command(daemon, "persist", "get", { kind: "html", selector: "#markup" })).value, "<b>direct BiDi</b>");
    const webgl = (await command(daemon, "persist", "eval", {
      expression: `(() => {
        const probe = (kind, color) => {
          const canvas = document.createElement("canvas");
          canvas.width = canvas.height = 1;
          const gl = canvas.getContext(kind);
          if (!gl) return { available: false };
          gl.clearColor(...color, 1);
          gl.clear(gl.COLOR_BUFFER_BIT);
          gl.finish();
          const pixel = new Uint8Array(4);
          gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
          return { available: true, error: gl.getError(), pixel: [...pixel] };
        };
        return { webgl1: probe("webgl", [1, 0, 0]), webgl2: probe("webgl2", [0, 1, 0]) };
      })()`,
    })).value;
    assert.deepEqual(webgl.webgl1, { available: true, error: 0, pixel: [255, 0, 0, 255] });
    assert.deepEqual(webgl.webgl2, { available: true, error: 0, pixel: [0, 255, 0, 255] });

    for (let index = 0; index < 55; index++) {
      const result = index % 2
        ? await command(daemon, "persist", "get", { kind: "title" })
        : await command(daemon, "persist", "eval", { expression: `${index} + 1` });
      assert.equal(result.success, true);
    }
    assert.deepEqual(
      (await command(daemon, "persist", "eval", {
        expression: "Promise.resolve({answer: 42, values: ['a', null]})",
      })).value,
      { answer: 42, values: ["a", null] }
    );
    const rejected = await command(
      daemon,
      "persist",
      "eval",
      { expression: "Promise.reject(new Error('EXPECTED_NATIVE_REJECTION'))" },
      422
    );
    assert.equal(rejected.error.code, "javascript_error");
    assert(rejected.error.message.includes("EXPECTED_NATIVE_REJECTION"));
    assert.equal((await command(daemon, "persist", "get", { kind: "title" })).success, true);

    await command(daemon, "persist", "storage", {
      area: "local",
      action: "set",
      key: "persist-key",
      value: "persist-value",
    });
    assert.equal(
      (await command(daemon, "persist", "storage", {
        area: "local",
        action: "get",
        key: "persist-key",
        include_sensitive: true,
      })).value,
      "persist-value"
    );
    await command(daemon, "persist", "storage", {
      area: "session",
      action: "set",
      key: "session-key",
      value: "session-value",
    });
    await command(daemon, "persist", "cookies", {
      action: "set",
      name: "agentfox-native-cookie",
      value: "cookie-value",
      expiry: Math.floor(Date.now() / 1000) + 3600,
    });
    const cookies = await command(daemon, "persist", "cookies", { action: "list", include_sensitive: true });
    assert.equal(cookies.cookies.find(cookie => cookie.name === "agentfox-native-cookie").value, "cookie-value");

    const screenshot = join(daemon.state, "native.png");
    await command(daemon, "persist", "screenshot", { path: screenshot });
    assert.equal(statSync(screenshot).mode & 0o777, 0o600);
    assert.equal(readFileSync(screenshot).subarray(0, 8).toString("hex"), "89504e470d0a1a0a");

    const initial = (await command(daemon, "persist", "tab-list")).tabs[0].id;
    const second = (await command(daemon, "persist", "tab-new", {
      label: "second",
      url: `${fixtureUrl}?tab=2`,
    })).tab.id;
    assert.notEqual(initial, second);
    const orderedTabs = (await command(daemon, "persist", "tab-list")).tabs;
    assert.equal(orderedTabs.length, 2);
    const clientWindows = (await command(daemon, "persist", "raw-bidi", {
      method: "browser.getClientWindows",
      params: {},
    })).result.clientWindows;
    assert.equal(clientWindows.length, 1, JSON.stringify(clientWindows));
    assert.equal(new Set(clientWindows.map(window => window.clientWindow)).size, 1);
    assert.equal((await command(daemon, "persist", "tab-switch", { target: "0" })).tab.id, orderedTabs[0].id);
    assert.equal((await command(daemon, "persist", "tab-switch", { target: initial })).tab.id, initial);
    await command(daemon, "persist", "tab-close", { target: "second" });
    assert.equal((await command(daemon, "persist", "tab-list")).tabs.length, 1);

    const standardRaw = await command(daemon, "persist", "raw-bidi", {
      method: "browsingContext.getTree",
      params: {},
    });
    assert.equal(standardRaw.pipe, true);
    const vendorRaw = await command(daemon, "persist", "raw-bidi", {
      method: "agentfox:resource.getPolicy",
      params: { context: "$context" },
    });
    assert.equal(vendorRaw.result.context, initial);
    const badRaw = await command(
      daemon,
      "persist",
      "raw-bidi",
      { method: "browsingContext.getTree", params: { value: "x$context" } },
      400
    );
    assert.equal(badRaw.error.code, "bad_request");

    await request(daemon, "DELETE", "/sessions/persist");
    await command(daemon, "persist", "open", { url: fixtureUrl });
    assert.equal(
      (await command(daemon, "persist", "storage", { area: "local", action: "get", key: "persist-key", include_sensitive: true })).value,
      "persist-value"
    );
    assert.equal(
      (await command(daemon, "persist", "cookies", { action: "list", include_sensitive: true })).cookies.find(
        cookie => cookie.name === "agentfox-native-cookie"
      ).value,
      "cookie-value"
    );

    await Promise.all([
      command(daemon, "one", "open", { url: fixtureUrl }),
      command(daemon, "two", "open", { url: fixtureUrl }),
    ]);
    await Promise.all([
      command(daemon, "race", "open", { url: fixtureUrl }),
      command(daemon, "race", "open", { url: fixtureUrl }),
    ]);
    const sessionsAfterRace = (await request(daemon, "GET", "/sessions")).sessions;
    assert.equal(sessionsAfterRace.filter(session => session.id === "race").length, 1);

    const shared = join(daemon.state, "shared-profile");
    await command(daemon, "shared-a", "open", {
      url: fixtureUrl,
      launch_options: { user_data_dir: shared },
    });
    const contested = await command(
      daemon,
      "shared-b",
      "open",
      { url: fixtureUrl, launch_options: { user_data_dir: shared } },
      409
    );
    assert(contested.error.message.includes("profile in use"));
    await request(daemon, "DELETE", "/sessions/shared-a");
    await command(daemon, "shared-b", "open", {
      url: fixtureUrl,
      launch_options: { user_data_dir: shared },
    });

    const controller = new AbortController();
    const abandoned = command(
      daemon,
      "persist",
      "eval",
      { expression: "new Promise(resolve => setTimeout(() => resolve(99), 600))" },
      200,
      controller.signal
    );
    setTimeout(() => controller.abort(), 30);
    await assert.rejects(abandoned, error => error.name === "AbortError");
    assert.equal((await command(daemon, "persist", "get", { kind: "title" })).value, "AgentFox native daemon fixture");

    assert.equal((await command(daemon, "persist", "snapshot", { interactive: true })).success, true);
    assert.equal((await command(daemon, "persist", "frame", { target: "main" })).success, true);
    assert.equal((await command(daemon, "persist", "dialog", { action: "status" })).open, false);

    await command(daemon, "process-loss", "open", { url: fixtureUrl });
    const processLossSession = (await request(daemon, "GET", "/sessions")).sessions.find(
      session => session.id === "process-loss"
    );
    const processLossPid = processLossSession.diagnostics.browserPid;
    browserPids.add(processLossPid);
    const interrupted = command(
      daemon,
      "process-loss",
      "eval",
      { expression: "new Promise(resolve => setTimeout(() => resolve(1), 5000))" },
      500
    );
    await new Promise(resolve => setTimeout(resolve, 50));
    const queued = command(daemon, "process-loss", "get", { kind: "title" }, 500);
    await new Promise(resolve => setTimeout(resolve, 50));
    process.kill(processLossPid, "SIGKILL");
    const failures = await Promise.all([interrupted, queued]);
    assert(failures.every(result => result.error.code === "internal_error"));
    assert.equal((await command(daemon, "persist", "get", { kind: "title" })).success, true);
    await request(daemon, "DELETE", "/sessions/process-loss", undefined, 500);

    const sessions = (await request(daemon, "GET", "/sessions")).sessions;
    assert(sessions.length >= 5);
    for (const session of sessions) {
      const diagnostics = session.diagnostics;
      assert.equal(diagnostics.pipe, true);
      assert.equal(diagnostics.renderMode, "native-headless");
      assert.equal(diagnostics.tcpListeners, 0);
      browserPids.add(diagnostics.browserPid);
      assert.equal(diagnostics.resources.limited, limitsRequested);
      if (limitsRequested) {
        assert.equal(diagnostics.resources.browserMember, true);
        assert.equal(diagnostics.resources.brokerOutside, true);
      }
    }
    assertNativeTree(daemon);
    await mcpCheck(daemon);
  } finally {
    await stopDaemon(daemon);
    await waitGone([...browserPids]);
  }
}

async function runCapsule() {
  if (!process.env.AGENTFOX_WESTON || !process.env.AGENTFOX_GL_LIBRARY_PATH) {
    throw new Error("AGENTFOX_WESTON and AGENTFOX_GL_LIBRARY_PATH are required for capsule smoke");
  }
  const beforeRuntimes = new Set(
    readdirSync(tmpdir()).filter(name => name.startsWith("agentfox-wayland-"))
  );
  const daemon = await startDaemon("capsule", "capsule");
  let browserPid;
  let capsulePid;
  let overrideBrowserPid;
  try {
    await command(daemon, "capsule", "open", { url: fixtureUrl });
    await command(daemon, "override-headless", "open", {
      url: fixtureUrl,
      launch_options: { headless: true },
    });
    const sessions = (await request(daemon, "GET", "/sessions")).sessions;
    const diagnostics = sessions.find(session => session.id === "capsule").diagnostics;
    const override = sessions.find(session => session.id === "override-headless").diagnostics;
    assert.equal(diagnostics.renderMode, "capsule");
    assert.equal(diagnostics.tcpListeners, 0);
    assert.equal(diagnostics.capsuleTcpListeners, 0);
    assert(diagnostics.browserPid);
    assert(diagnostics.capsulePid);
    browserPid = diagnostics.browserPid;
    capsulePid = diagnostics.capsulePid;
    overrideBrowserPid = override.browserPid;
    assert.equal(override.renderMode, "native-headless");
    assert.equal(override.capsulePid, null);
    assert.equal(override.tcpListeners, 0);
    assert.equal(diagnostics.resources.limited, limitsRequested);
    if (limitsRequested) {
      assert.equal(diagnostics.resources.browserMember, true);
      assert.equal(diagnostics.resources.capsuleMember, true);
      assert.equal(diagnostics.resources.brokerOutside, true);
    }
    assertNativeTree(daemon);
  } finally {
    await stopDaemon(daemon);
    await waitGone([browserPid, capsulePid, overrideBrowserPid].filter(Boolean));
  }
  const afterRuntimes = new Set(
    readdirSync(tmpdir()).filter(name => name.startsWith("agentfox-wayland-"))
  );
  assert.deepEqual(afterRuntimes, beforeRuntimes, "capsule runtime/socket leaked");
}

try {
  await runHeadless();
  await runCapsule();
  assert.deepEqual(cgroupScopes(), baselineCgroups, "native daemon cgroup leaked");
  console.log(JSON.stringify({
    backend: "native-bidi-v2",
    capsule: true,
    cancellationRecovery: true,
    commands: "55+",
    mcp: true,
    persistence: true,
    tcpListeners: 0,
  }));
} finally {
  for (const daemon of daemons) daemon.kill("SIGKILL");
  await new Promise(resolve => fixture.close(resolve));
  for (const root of roots) rmSync(root, { recursive: true, force: true });
}
