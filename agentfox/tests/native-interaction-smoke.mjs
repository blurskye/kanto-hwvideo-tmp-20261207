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
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser, "usage: tests/native-interaction-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(browser), `browser does not exist: ${browser}`);
assert(existsSync(agent), `agent does not exist: ${agent}`);

function framePage(kind, nested = "") {
  return `<!doctype html><title>${kind} frame</title>
    <h2 id="frame-heading">${kind}</h2>
    <input id="frame-input">
    <button id="frame-click" onclick="this.dataset.clicked='yes'">Frame click</button>
    <a id="frame-nav" href="/same-frame?navigation=1">Frame navigation</a>
    <button id="frame-reload" onclick="location.reload()">Frame reload</button>
    <button id="frame-alert" onclick="alert('${kind} alert')">Frame alert</button>
    <button id="frame-prompt" onclick="window.promptResult=prompt('${kind} prompt','seed')">Frame prompt</button>
    ${nested}
    <script>window.frameTrusted=[]; for (const type of ['click','input','change','keydown','keyup']) addEventListener(type, event => frameTrusted.push({type, trusted:event.isTrusted, target:event.target?.id||''}), true);</script>`;
}

const crossFixture = createServer((request, response) => {
  response.writeHead(200, { "cache-control": "no-store", "content-type": "text/html; charset=utf-8" });
  response.end(framePage(request.url?.startsWith("/nested") ? "nested" : "cross"));
});
await new Promise((resolve, reject) => {
  crossFixture.once("error", reject);
  crossFixture.listen(0, "127.0.0.1", resolve);
});
const crossOrigin = `http://127.0.0.1:${crossFixture.address().port}`;

const page = `<!doctype html>
<title>AgentFox trusted input fixture</title>
<style>
  body { min-height: 2600px; font: 16px sans-serif; }
  .row { display: block; margin: 26px; }
  #action { margin-left: 360px; }
  #hover { width: 120px; height: 50px; background: #ddd; margin: 40px; }
  #drag { width: 70px; height: 45px; background: #e66; margin: 30px; }
  #drop { width: 110px; height: 70px; background: #66e; margin: 30px 0 0 310px; }
  #bottom { margin-top: 1600px; }
</style>
<button id="action" class="row">Action</button>
<input id="text" class="row" placeholder="Name">
<input id="check" type="checkbox" class="row">
<select id="select" class="row"><option value="alpha">Alpha</option><option value="beta">Beta</option></select>
<input id="upload" type="file" class="row">
<div id="hover">Hover</div>
<div id="drag" draggable="true">Drag</div><div id="drop">Drop</div>
<a id="newtab" href="/new" target="_blank">New tab</a>
<a id="nav" href="/second">Second</a>
<button id="late-button" hidden>Late</button>
<iframe id="same-frame" name="same-frame" src="/same-frame"></iframe>
<iframe id="cross-frame" name="cross-frame" src="${crossOrigin}/cross"></iframe>
<button id="dialog-alert" onclick="alert('top alert')">Alert</button>
<button id="dialog-confirm" onclick="window.confirmResult=confirm('top confirm')">Confirm</button>
<button id="dialog-prompt" onclick="window.promptResult=prompt('top prompt','seed')">Prompt</button>
<button id="change" onclick="changeStatus.textContent='changed'">Change state</button><output id="changeStatus">idle</output>
<div id="open-shadow"></div><div id="closed-shadow"></div><output id="shadowStatus">shadow idle</output>
<div id="bottom">Bottom</div>
<script>
  window.events = [];
  window.actionCount = 0;
  window.doubleCount = 0;
  window.hoverCount = 0;
  window.dropCount = 0;
  window.dropPayload = null;
  const types = ['mousemove','mousedown','mouseup','click','dblclick','mouseover','mouseenter','focus','keydown','keyup','input','change','dragstart','dragenter','dragover','drop','dragend','wheel'];
  for (const type of types) addEventListener(type, event => events.push({
    type, trusted: event.isTrusted, target: event.target?.id || '',
    x: Number.isFinite(event.clientX) ? event.clientX : null,
    y: Number.isFinite(event.clientY) ? event.clientY : null,
    key: event.key || null,
    data: event.dataTransfer?.getData('text/plain') || null,
    dataTypes: event.dataTransfer ? [...event.dataTransfer.types] : [],
  }), true);
  addEventListener('click', event => { if (event.target.id === 'action') actionCount++; });
  addEventListener('dblclick', event => { if (event.target.id === 'action') doubleCount++; });
  hover.addEventListener('mouseenter', () => hoverCount++);
  drag.addEventListener('dragstart', event => event.dataTransfer.setData('text/plain', 'agentfox'));
  drop.addEventListener('dragenter', event => event.preventDefault());
  drop.addEventListener('dragover', event => event.preventDefault());
  drop.addEventListener('drop', event => {
    event.preventDefault();
    dropCount++;
    dropPayload = event.dataTransfer.getData('text/plain');
  });
  const openRoot = document.querySelector('#open-shadow').attachShadow({mode:'open'});
  openRoot.innerHTML = '<button id="open-shadow-action">Open shadow action</button>';
  openRoot.querySelector('button').onclick = () => shadowStatus.textContent = 'open clicked';
  const closedRoot = document.querySelector('#closed-shadow').attachShadow({mode:'closed'});
  closedRoot.innerHTML = '<button id="closed-shadow-action">Closed shadow action</button>';
  closedRoot.querySelector('button').onclick = () => shadowStatus.textContent = 'closed clicked';
  setTimeout(() => { const late = document.querySelector('#late-button'); late.hidden = false; late.textContent = 'Ready'; }, 250);
</script>`;

const fixture = createServer((request, response) => {
  response.writeHead(200, { "cache-control": "no-store", "content-type": "text/html; charset=utf-8" });
  if (request.url?.startsWith("/same-frame")) {
    response.end(framePage("same", `<iframe id="nested-frame" name="nested-frame" src="${crossOrigin}/nested"></iframe>`));
  } else if (request.url?.startsWith("/second")) {
    response.end(`<!doctype html><title>Second page</title><h1 id="second">Second</h1><a id="back-main" href="/">Main</a>`);
  } else if (request.url?.startsWith("/new")) {
    response.end(`<!doctype html><title>New tab</title><h1>New tab</h1>`);
  } else {
    response.end(page);
  }
});
await new Promise((resolve, reject) => {
  fixture.once("error", reject);
  fixture.listen(0, "127.0.0.1", resolve);
});
const origin = `http://127.0.0.1:${fixture.address().port}`;
const roots = new Set();
const daemons = new Set();
const cgroupRoot =
  process.env.AGENTFOX_CGROUP_ROOT ??
  `/sys/fs/cgroup/user.slice/user-${process.getuid()}.slice/user@${process.getuid()}.service/app.slice`;

function cgroups() {
  try {
    return readdirSync(cgroupRoot).filter(name => name.startsWith("agentfox-") && name.endsWith(".scope")).sort();
  } catch {
    return [];
  }
}
const baselineCgroups = cgroups();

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

async function startDaemon(mode, humanize, name) {
  const state = mkdtempSync(join(tmpdir(), `agentfox-native-interaction-${name}-`));
  chmodSync(state, 0o700);
  roots.add(state);
  const port = await freePort();
  const env = {
    ...process.env,
    AGENTFOX_BACKEND: "native-bidi-v2",
    AGENTFOX_ENGINE_BROWSER: browser,
    AGENTFOX_ENGINE_RENDER_MODE: mode,
    AGENTFOX_HOST: "127.0.0.1",
    AGENTFOX_PORT: String(port),
    AGENTFOX_STATE_DIR: state,
    AGENTFOX_TIMEOUT: "15",
  };
  if (humanize === undefined) delete env.AGENTFOX_HUMANIZE;
  else env.AGENTFOX_HUMANIZE = humanize;
  const child = spawn(agent, ["daemon"], { env, stdio: ["ignore", "pipe", "pipe"] });
  daemons.add(child);
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", chunk => (stdout += chunk));
  child.stderr.on("data", chunk => (stderr += chunk));
  const daemon = {
    base: `http://127.0.0.1:${port}`,
    child,
    env,
    state,
    logs: () => ({ stdout, stderr }),
  };
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) throw new Error(`daemon exited: ${JSON.stringify(daemon.logs())}`);
    try {
      const response = await fetch(`${daemon.base}/health`);
      if (response.ok && (await response.json()).backend === "native-bidi-v2") return daemon;
    } catch {}
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  throw new Error(`daemon startup timed out: ${JSON.stringify(daemon.logs())}`);
}

async function request(daemon, method, path, body, status = 200, signal) {
  const response = await fetch(`${daemon.base}${path}`, {
    method,
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal,
  });
  const value = await response.json();
  assert.equal(response.status, status, JSON.stringify(value));
  return value;
}

function command(daemon, session, name, payload = {}, status = 200, signal) {
  return request(daemon, "POST", "/command", { session, command: name, payload }, status, signal);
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
      if (!found.has(child)) { found.add(child); pending.push(child); }
    }
  }
  return [...found];
}

function assertNativeTree(daemon) {
  const commands = descendants(daemon.child.pid)
    .map(pid => {
      try { return readFileSync(`/proc/${pid}/cmdline`, "utf8").replaceAll("\0", " "); } catch { return ""; }
    })
    .join("\n")
    .toLowerCase();
  for (const forbidden of ["node", "playwright", "juggler", "geckodriver", "marionette"]) {
    assert(!commands.includes(forbidden), `forbidden ${forbidden} descendant:\n${commands}`);
  }
}

async function waitGone(pids) {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    if (pids.every(pid => !existsSync(`/proc/${pid}`))) return;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  assert.fail(`processes survived: ${pids.filter(pid => existsSync(`/proc/${pid}`))}`);
}

async function stopDaemon(daemon) {
  const pids = descendants(daemon.child.pid);
  daemon.child.kill("SIGTERM");
  const code = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      daemon.child.kill("SIGKILL");
      reject(new Error(`SIGTERM timeout: ${JSON.stringify(daemon.logs())}`));
    }, 20_000);
    daemon.child.once("close", value => { clearTimeout(timer); resolve(value); });
  });
  daemons.delete(daemon.child);
  assert.equal(code, 0, JSON.stringify(daemon.logs()));
  await waitGone(pids);
}

function isNonLinear(points) {
  if (points.length < 4) return false;
  const first = points[0];
  const last = points.at(-1);
  return points.slice(1, -1).some(point =>
    Math.abs((point.x - first.x) * (last.y - first.y) - (point.y - first.y) * (last.x - first.x)) > 1
  );
}

function runCli(daemon, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(agent, args, { env: daemon.env, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", chunk => (stdout += chunk));
    child.stderr.on("data", chunk => (stderr += chunk));
    child.once("error", reject);
    child.once("close", code => {
      if (code === 0) resolve(stdout);
      else reject(new Error(stderr || `CLI exited ${code}`));
    });
  });
}

async function mcpCalls(daemon, ref) {
  const child = spawn(agent, ["mcp"], { env: daemon.env, stdio: ["pipe", "pipe", "pipe"] });
  let stderr = "";
  let pending = "";
  const responses = [];
  child.stderr.on("data", chunk => (stderr += chunk));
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
  const send = value => child.stdin.write(`${JSON.stringify(value)}\n`);
  send({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "interaction-smoke", version: "1" } } });
  send({ jsonrpc: "2.0", method: "notifications/initialized", params: {} });
  send({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "browser.see", arguments: { session: "core", view: "snapshot", interactive: true } } });
  send({ jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "browser.act", arguments: { session: "core", action: "click", selector: ref } } });
  send({ jsonrpc: "2.0", id: 4, method: "tools/call", params: { name: "browser.run", arguments: { session: "core", steps: [
    { view: "snapshot", interactive: true, all_frames: true },
    { action: "fill", selector: "#text", text: "mcp" },
    { action: "type", selector: "#text", text: "-run" },
    { action: "press", key: "Enter" },
  ] } } });
  send({ jsonrpc: "2.0", id: 5, method: "tools/call", params: { name: "browser.act", arguments: { session: "core", action: "frame", selector: "top" } } });
  send({ jsonrpc: "2.0", id: 6, method: "tools/call", params: { name: "browser.state", arguments: { session: "core", op: "dialog", action: "status" } } });
  const deadline = Date.now() + 20_000;
  while (responses.filter(value => value.id !== undefined).length < 6 && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  child.stdin.end();
  const code = await new Promise(resolve => child.once("close", resolve));
  assert.equal(code, 0, stderr);
  assert.equal(responses.find(value => value.id === 1)?.result.protocolVersion, "2025-03-26");
  for (const id of [2, 3, 4, 5, 6]) {
    const result = responses.find(value => value.id === id)?.result;
    assert(result && !result.isError, JSON.stringify(result));
  }
}

async function runCore() {
  const daemon = await startDaemon("native-headless", undefined, "core");
  const upload = join(daemon.state, "upload.txt");
  writeFileSync(upload, "trusted upload\n", { mode: 0o600 });
  const browserPids = new Set();
  try {
    await command(daemon, "core", "open", { url: `${origin}/` });
    const first = await command(daemon, "core", "snapshot", { interactive: true, urls: true });
    assert(first.elements.length >= 7);
    const action = first.elements.find(element => element.selector === "#action");
    assert(action?.ref.startsWith("@e"));
    const ref = action.ref;
    const allContexts = await command(daemon, "core", "snapshot", { interactive: true, all_frames: true, deep: true });
    assert(allContexts.frames.some(frame => frame.title === "cross frame" && frame.elements.some(element => element.name === "Frame click")), JSON.stringify(allContexts.frames));
    const closedShadow = allContexts.shadowElements.find(element => element.name === "Closed shadow action");
    assert(closedShadow?.ref, JSON.stringify(allContexts.shadowElements));
    assert.equal((await command(daemon, "core", "get", { kind: "text", selector: ref })).value, "Action");
    await command(daemon, "core", "click", { selector: closedShadow.ref });
    assert.equal((await command(daemon, "core", "get", { kind: "text", selector: "#shadowStatus" })).value, "closed clicked");
    await command(daemon, "core", "fill", { selector: "#hover", text: "invalid" }, 400);
    const changed = await command(daemon, "core", "click", { selector: "#change" });
    assert(changed.changes.some(change => change.selector === "#changeStatus" && change.text === "changed"), JSON.stringify(changed));
    const cliSnapshot = await runCli(daemon, ["--session", "core", "snapshot", "-i"]);
    assert.match(cliSnapshot, /@e\d+ \[button\]/);
    assert.equal((await runCli(daemon, ["--session", "core", "get", "title"])).trim(), "AgentFox trusted input fixture");
    await command(daemon, "core", "eval", {
      expression: "(() => { const old=document.querySelector('#action'); const next=old.cloneNode(true); next.textContent='Replaced'; old.replaceWith(next); })()",
    });
    const rebound = await command(daemon, "core", "snapshot", { interactive: true });
    assert.equal(rebound.elements.find(element => element.selector === "#action").ref, ref);
    assert(rebound.rebound.includes(ref));

    assert.match(await runCli(daemon, ["--session", "core", "frame", "#same-frame"]), /Frame set to #same-frame/);
    assert.equal((await command(daemon, "core", "get", { kind: "title" })).value, "same frame");
    assert.equal((await command(daemon, "core", "read")).text.includes("same"), true);
    const sameSnapshot = await command(daemon, "core", "snapshot", { interactive: true });
    const frameRef = sameSnapshot.elements.find(element => element.selector === "#frame-click").ref;
    assert(Number(frameRef.slice(2)) > Number(ref.slice(2)), "frame refs must remain monotonic within the tab");
    await command(daemon, "core", "click", { selector: ref }, 400);
    await command(daemon, "core", "fill", { selector: "#frame-input", text: "same-value" });
    await command(daemon, "core", "click", { selector: frameRef });
    assert.equal((await command(daemon, "core", "get", { kind: "value", selector: "#frame-input" })).value, "same-value");
    const sameEvents = (await command(daemon, "core", "eval", { expression: "frameTrusted" })).value;
    assert(sameEvents.some(event => event.target === "frame-click" && event.type === "click" && event.trusted));
    await command(daemon, "core", "eval", {
      expression: "(() => { const old=document.querySelector('#frame-click'); const next=old.cloneNode(true); old.replaceWith(next); })()",
    });
    const sameRebound = await command(daemon, "core", "snapshot", { interactive: true });
    assert.equal(sameRebound.elements.find(element => element.selector === "#frame-click").ref, frameRef);
    assert(sameRebound.rebound.includes(frameRef));

    await command(daemon, "core", "frame", { target: "#nested-frame" });
    assert.equal((await command(daemon, "core", "get", { kind: "text", selector: "#frame-heading" })).value, "nested");
    await command(daemon, "core", "frame", { target: "parent" });
    assert.equal((await command(daemon, "core", "get", { kind: "title" })).value, "same frame");
    await command(daemon, "core", "frame", { target: "top" });
    await command(daemon, "core", "frame", { target: "cross-frame" });
    assert.equal((await command(daemon, "core", "get", { kind: "title" })).value, "cross frame");
    await command(daemon, "core", "fill", { selector: "#frame-input", text: "cross-value" });
    assert.equal((await command(daemon, "core", "get", { kind: "value", selector: "#frame-input" })).value, "cross-value");
    await command(daemon, "core", "click", { selector: "#frame-alert" });
    const frameAlert = await command(daemon, "core", "dialog", { action: "status" });
    assert.deepEqual({ open: frameAlert.open, type: frameAlert.type, message: frameAlert.message }, { open: true, type: "alert", message: "cross alert" });
    await command(daemon, "core", "dialog", { action: "accept" });
    assert.equal((await command(daemon, "core", "dialog", { action: "status" })).open, false);

    await command(daemon, "core", "frame", { target: "top" });
    const jsonClick = JSON.parse(await runCli(daemon, ["--session", "core", "--json", "click", "#action"]));
    assert.equal(jsonClick.success, true);
    assert(jsonClick.humanizedPoints >= 9);
    await command(daemon, "core", "click", { selector: "#dialog-alert" });
    assert.deepEqual(
      (({ open, type, message }) => ({ open, type, message }))(await command(daemon, "core", "dialog", { action: "status" })),
      { open: true, type: "alert", message: "top alert" }
    );
    await command(daemon, "core", "dialog", { action: "accept" });
    await command(daemon, "core", "click", { selector: "#dialog-confirm" });
    await command(daemon, "core", "dialog", { action: "dismiss" });
    assert.equal((await command(daemon, "core", "eval", { expression: "confirmResult" })).value, false);
    await command(daemon, "core", "click", { selector: "#dialog-prompt" });
    const prompt = await command(daemon, "core", "dialog", { action: "status" });
    assert.deepEqual({ type: prompt.type, message: prompt.message, defaultValue: prompt.defaultValue }, { type: "prompt", message: "top prompt", defaultValue: "seed" });
    await command(daemon, "core", "dialog", { action: "accept", text: "agentfox" });
    assert.equal((await command(daemon, "core", "eval", { expression: "promptResult" })).value, "agentfox");

    const evalPrompt = await command(daemon, "core", "eval", { expression: "alert('eval alert')" }, 409);
    assert.equal(evalPrompt.error.code, "user_prompt_open");
    assert.equal((await command(daemon, "core", "dialog", { action: "status" })).message, "eval alert");
    await command(daemon, "core", "dialog", { action: "dismiss" });
    assert.equal((await command(daemon, "core", "eval", { expression: "42" })).value, 42);
    assert.equal((await command(daemon, "core", "eval", { expression: "setTimeout(() => alert('async alert'), 50); 'scheduled'" })).value, "scheduled");
    let asyncDialog;
    for (let attempt = 0; attempt < 100; attempt++) {
      asyncDialog = await command(daemon, "core", "dialog", { action: "status" });
      if (asyncDialog.message === "async alert") break;
      await new Promise(resolve => setTimeout(resolve, 10));
    }
    assert.equal(asyncDialog.message, "async alert");
    await command(daemon, "core", "dialog", { action: "dismiss" });

    const promptController = new AbortController();
    const canceledPrompt = command(daemon, "core", "click", { selector: "#dialog-prompt" }, 200, promptController.signal);
    setTimeout(() => promptController.abort(), 50);
    await assert.rejects(canceledPrompt, error => error.name === "AbortError");
    await new Promise(resolve => setTimeout(resolve, 700));
    assert.equal((await command(daemon, "core", "dialog", { action: "status" })).type, "prompt");
    await command(daemon, "core", "dialog", { action: "dismiss" });
    assert.equal((await command(daemon, "core", "eval", { expression: "43" })).value, 43);

    await command(daemon, "core", "frame", { target: "#same-frame" });
    const beforeFrameNavigation = await command(daemon, "core", "snapshot", { interactive: true });
    const staleFrameRef = beforeFrameNavigation.elements.find(element => element.selector === "#frame-click").ref;
    const frameNavigation = await command(daemon, "core", "click", { selector: "#frame-nav" });
    assert.equal(frameNavigation.navigated, true);
    assert.equal((await command(daemon, "core", "get", { kind: "title" })).value, "same frame");
    await command(daemon, "core", "wait", { load: "load" });
    await command(daemon, "core", "click", { selector: staleFrameRef }, 400);
    assert.equal((await command(daemon, "core", "get", { kind: "title" })).value, "same frame");
    const beforeFrameReload = await command(daemon, "core", "snapshot", { interactive: true });
    const sameUrlStaleRef = beforeFrameReload.elements.find(element => element.selector === "#frame-click").ref;
    await command(daemon, "core", "click", { selector: "#frame-reload" });
    await command(daemon, "core", "wait", { load: "load" });
    await command(daemon, "core", "click", { selector: sameUrlStaleRef }, 400);
    await command(daemon, "core", "frame", { target: "top" });
    await command(daemon, "core", "eval", { expression: "setTimeout(() => document.querySelector('#same-frame').remove(), 500)" });
    await command(daemon, "core", "frame", { target: "#same-frame" });
    await command(daemon, "core", "wait", { ms: 700 });
    await command(daemon, "core", "get", { kind: "title" }, 404);
    assert.equal((await command(daemon, "core", "get", { kind: "title" })).value, "AgentFox trusted input fixture");

    await command(daemon, "core", "eval", { expression: "events.length=0" });
    const clicked = await command(daemon, "core", "click", { selector: ref });
    assert(clicked.humanizedPoints >= 9);
    const pointerEvents = (await command(daemon, "core", "eval", { expression: "events.filter(e => e.type==='mousemove')" })).value;
    assert(pointerEvents.length >= 4);
    assert(pointerEvents.every(event => event.trusted === true));
    assert(isNonLinear(pointerEvents.filter(event => event.x !== null && event.y !== null)));

    const controller = new AbortController();
    const abandoned = command(daemon, "core", "hover", { selector: "#hover" }, 200, controller.signal);
    setTimeout(() => controller.abort(), 20);
    await assert.rejects(abandoned, error => error.name === "AbortError");
    await command(daemon, "core", "click", { selector: ref });

    await command(daemon, "core", "dblclick", { selector: ref });
    await command(daemon, "core", "fill", { selector: "#text", text: "hello" });
    await command(daemon, "core", "type", { selector: "#text", text: " world", delay_ms: 2 });
    await command(daemon, "core", "press", { selector: "#text", key: "End" });
    await command(daemon, "core", "keydown", { key: "Shift" });
    await command(daemon, "core", "keyup", { key: "Shift" });
    await command(daemon, "core", "keyboard", { action: "type", text: "!" });
    await command(daemon, "core", "check", { selector: "#check" });
    await command(daemon, "core", "uncheck", { selector: "#check" });
    await command(daemon, "core", "select", { selector: "#select", values: ["beta"] });
    await command(daemon, "core", "upload", { selector: "#upload", files: [upload] });
    await command(daemon, "core", "hover", { selector: "#hover" });
    await command(daemon, "core", "drag", { source: "#drag", target: "#drop" });
    const scroll = await command(daemon, "core", "scroll", { direction: "down", amount: 500 });
    assert(scroll.notches > 0 && scroll.notches <= 64 && scroll.delta.y > 0, JSON.stringify(scroll));
    assert.equal(scroll.scroll.y, (await command(daemon, "core", "get", { kind: "scroll" })).value.y);
    await command(daemon, "core", "scrollintoview", { selector: "#bottom" });
    await command(daemon, "core", "wait", { selector: "#late-button", state: "visible" });
    await command(daemon, "core", "wait", { text: "Ready" });
    await command(daemon, "core", "wait", { fn: "() => window.actionCount >= 1" });
    const state = (await command(daemon, "core", "eval", {
      expression: "({text:document.querySelector('#text').value,checked:check.checked,selected:select.value,file:upload.files[0]?.name,actionCount,doubleCount,hoverCount,dropCount,dropPayload,scrollY,events})",
    })).value;
    assert.equal(state.text, "hello world!");
    assert.equal(state.checked, false);
    assert.equal(state.selected, "beta");
    assert.equal(state.file, "upload.txt");
    assert(state.actionCount >= 3);
    assert(state.doubleCount >= 1);
    assert(state.hoverCount >= 1);
    assert.equal(
      state.dropCount,
      1,
      JSON.stringify({
        dragEvents: state.events.filter(event => /^(drag|drop)/.test(event.type)),
        logs: daemon.logs(),
      })
    );
    assert.equal(state.dropPayload, "agentfox");
    const dropEvent = state.events.find(event => event.type === "drop" && event.target === "drop");
    assert(dropEvent?.trusted && dropEvent.data === "agentfox");
    assert(dropEvent.dataTypes.includes("text/plain"));
    assert(state.events.some(event => event.type === "dragend" && event.target === "drag" && event.trusted));
    assert(state.scrollY > 0);
    for (const type of ["click", "keydown", "keyup", "input", "change", "dragstart", "dragover", "drop", "dragend"]) {
      assert(state.events.some(event => event.type === type && event.trusted), `missing trusted ${type}`);
    }

    const read = await command(daemon, "core", "read");
    assert(read.text.includes("Replaced"));
    const found = await command(daemon, "core", "find", { kind: "button", query: "Replaced", action: "text" });
    assert.equal(found.value, "Replaced");
    assert.equal(
      (await command(daemon, "core", "find", { kind: "role", query: "button", name: "Replaced", action: "text" })).value,
      "Replaced"
    );
    await command(daemon, "core", "find", { kind: "button", query: "Replaced", action: "click" });

    const removalSnapshot = await command(daemon, "core", "snapshot", { interactive: true });
    const removalRef = removalSnapshot.elements.find(element => element.selector === "#action").ref;
    await command(daemon, "core", "eval", { expression: "document.querySelector('#action').remove()" });
    await command(daemon, "core", "click", { selector: removalRef }, 404);
    assert.equal((await command(daemon, "core", "get", { kind: "title" })).value, "AgentFox trusted input fixture");

    await command(daemon, "core", "eval", { expression: "addEventListener('beforeunload', event => { event.preventDefault(); event.returnValue=''; }, {once:true})" });
    await command(daemon, "core", "navigate", { url: `${origin}/second` });
    assert.equal((await command(daemon, "core", "dialog", { action: "status" })).open, false);
    await command(daemon, "core", "click", { selector: ref }, 400);
    await command(daemon, "core", "back");
    await command(daemon, "core", "wait", { url: `${origin}/` });
    await command(daemon, "core", "forward");
    await command(daemon, "core", "wait", { url: `${origin}/second` });
    await command(daemon, "core", "reload");
    assert.equal((await command(daemon, "core", "get", { kind: "title" })).value, "Second page");
    await command(daemon, "core", "navigate", { url: `${origin}/` });
    const postNavigationSnapshot = await command(daemon, "core", "snapshot", { interactive: true });
    assert.notEqual(
      postNavigationSnapshot.elements.find(element => element.selector === "#action").ref,
      ref,
      "navigation reused a stale ref id"
    );

    const mainContext = (await command(daemon, "core", "tab-list")).tabs.find(tab => tab.active).id;
    const opened = await command(daemon, "core", "click", { selector: "#newtab", new_tab: true });
    assert.notEqual(opened.tab.id, mainContext);
    assert.equal((await command(daemon, "core", "tab-list")).tabs.length, 2);
    await command(daemon, "core", "tab-close", { target: opened.tab.id });
    await command(daemon, "core", "tab-switch", { target: mainContext });

    await command(daemon, "core", "eval", { expression: "document.querySelectorAll('iframe').forEach(frame => frame.remove())" });
    await command(daemon, "core", "focus", { selector: "#text" });
    const focusState = (await command(daemon, "core", "eval", { expression: "({active:document.activeElement?.id,tabs:events.filter(e=>e.type==='keydown'&&e.key==='Tab')})" })).value;
    assert.equal(focusState.active, "text");
    assert(focusState.tabs.some(event => event.trusted), JSON.stringify(focusState));
    for (let index = 0; index < 105; index++) {
      if (index % 3 === 0) await command(daemon, "core", "press", { key: "x" });
      else if (index % 3 === 1) await command(daemon, "core", "get", { kind: "title" });
      else await command(daemon, "core", "wait", { fn: "true", timeout_ms: 1000 });
    }

    const freshSnapshot = await command(daemon, "core", "snapshot", { interactive: true });
    const mcpRef = freshSnapshot.elements.find(element => element.selector === "#action").ref;
    await mcpCalls(daemon, mcpRef);
    assert.equal((await command(daemon, "core", "get", { kind: "value", selector: "#text" })).value, "mcp-run");

    await Promise.all([
      command(daemon, "parallel-a", "open", { url: `${origin}/` }),
      command(daemon, "parallel-b", "open", { url: `${origin}/` }),
    ]);
    await Promise.all([
      command(daemon, "parallel-a", "fill", { selector: "#text", text: "A" }),
      command(daemon, "parallel-b", "fill", { selector: "#text", text: "B" }),
    ]);
    assert.equal((await command(daemon, "parallel-a", "get", { kind: "value", selector: "#text" })).value, "A");
    assert.equal((await command(daemon, "parallel-b", "get", { kind: "value", selector: "#text" })).value, "B");

    await command(daemon, "loss", "open", { url: `${origin}/` });
    const sessionsBeforeLoss = (await request(daemon, "GET", "/sessions")).sessions;
    const loss = sessionsBeforeLoss.find(session => session.id === "loss");
    browserPids.add(loss.diagnostics.browserPid);
    const interrupted = command(daemon, "loss", "wait", { selector: "#never", timeout_ms: 10_000 }, 500);
    await new Promise(resolve => setTimeout(resolve, 120));
    process.kill(loss.diagnostics.browserPid, "SIGKILL");
    assert.equal((await interrupted).error.code, "internal_error");
    assert.equal((await command(daemon, "core", "get", { kind: "title" })).success, true);
    await request(daemon, "DELETE", "/sessions/loss", undefined, 500);

    const sessions = (await request(daemon, "GET", "/sessions")).sessions;
    for (const session of sessions) {
      assert.equal(session.diagnostics.tcpListeners, 0);
      browserPids.add(session.diagnostics.browserPid);
    }
    assertNativeTree(daemon);
  } finally {
    await stopDaemon(daemon);
    await waitGone([...browserPids]);
  }
}

async function runHumanizeDisabled() {
  const daemon = await startDaemon("native-headless", "0", "no-humanize");
  try {
    await command(daemon, "plain", "open", { url: `${origin}/` });
    await command(daemon, "plain", "eval", { expression: "events.length=0" });
    const result = await command(daemon, "plain", "click", { selector: "#action" });
    assert.equal(result.humanizedPoints, 1);
    const moves = (await command(daemon, "plain", "eval", { expression: "events.filter(e=>e.type==='mousemove').length" })).value;
    assert(moves <= 2);
    for (let cycle = 0; cycle < 70; cycle++) {
      const opened = await command(daemon, "plain", "eval", { expression: `alert('cycle-${cycle}')` }, 409);
      assert.equal(opened.error.code, "user_prompt_open");
      if (cycle % 10 === 0) {
        assert.equal((await command(daemon, "plain", "dialog", { action: "status" })).message, `cycle-${cycle}`);
      }
      await command(daemon, "plain", "dialog", { action: "accept" });
    }
    assert.equal((await command(daemon, "plain", "eval", { expression: "70" })).value, 70);
  } finally {
    await stopDaemon(daemon);
  }
}

async function runCapsule() {
  assert(process.env.AGENTFOX_WESTON && process.env.AGENTFOX_GL_LIBRARY_PATH, "capsule paths are required");
  const before = new Set(readdirSync(tmpdir()).filter(name => name.startsWith("agentfox-wayland-")));
  const daemon = await startDaemon("capsule", "0.1", "capsule");
  let browserPid;
  let capsulePid;
  try {
    await command(daemon, "capsule", "open", { url: `${origin}/` });
    await command(daemon, "capsule", "frame", { target: "#cross-frame" });
    await command(daemon, "capsule", "fill", { selector: "#frame-input", text: "capsule-frame" });
    await command(daemon, "capsule", "click", { selector: "#frame-alert" });
    assert.equal((await command(daemon, "capsule", "dialog", { action: "status" })).message, "cross alert");
    await command(daemon, "capsule", "dialog", { action: "accept" });
    assert.equal((await command(daemon, "capsule", "get", { kind: "value", selector: "#frame-input" })).value, "capsule-frame");
    await command(daemon, "capsule", "frame", { target: "top" });
    const snapshot = await command(daemon, "capsule", "snapshot", { interactive: true });
    await command(daemon, "capsule", "click", { selector: snapshot.elements.find(element => element.selector === "#action").ref });
    await command(daemon, "capsule", "fill", { selector: "#text", text: "capsule" });
    await command(daemon, "capsule", "drag", { source: "#drag", target: "#drop" });
    const dropState = (await command(daemon, "capsule", "eval", {
      expression: "({dropCount,dropPayload,drop:events.find(event=>event.type==='drop')})",
    })).value;
    assert.equal(dropState.dropCount, 1);
    assert.equal(dropState.dropPayload, "agentfox");
    assert(dropState.drop?.trusted);
    const mouseScroll = await command(daemon, "capsule", "scroll", { direction: "down", notches: 2 });
    assert(mouseScroll.device === "mouse" && mouseScroll.notches === 2 && mouseScroll.delta.y > 0, JSON.stringify(mouseScroll));
    const touchpadScroll = await command(daemon, "capsule", "scroll", { direction: "down", device: "touchpad", amount: 80 });
    assert(touchpadScroll.device === "touchpad" && touchpadScroll.delta.y > 0, JSON.stringify(touchpadScroll));
    const [session] = (await request(daemon, "GET", "/sessions")).sessions;
    browserPid = session.diagnostics.browserPid;
    capsulePid = session.diagnostics.capsulePid;
    assert.equal(session.diagnostics.renderMode, "capsule");
    assert.equal(session.diagnostics.tcpListeners, 0);
    assert.equal(session.diagnostics.capsuleTcpListeners, 0);
    assertNativeTree(daemon);
  } finally {
    await stopDaemon(daemon);
    await waitGone([browserPid, capsulePid].filter(Boolean));
  }
  const after = new Set(readdirSync(tmpdir()).filter(name => name.startsWith("agentfox-wayland-")));
  assert.deepEqual(after, before);
}

try {
  await runCore();
  await runHumanizeDisabled();
  await runCapsule();
  assert.deepEqual(cgroups(), baselineCgroups, "interaction cgroup leaked");
  console.log(JSON.stringify({
    backend: "native-bidi-v2",
    capsule: true,
    humanization: { default: true, disabled: true, nonlinear: true },
    interactions: "100+",
    mcp: ["browser.see", "browser.act", "browser.state", "browser.run"],
    refs: { rebound: true, staleAfterNavigation: true },
    frames: { sameOrigin: true, crossOrigin: true, nested: true, refs: "frame-local" },
    dialogs: { alert: true, confirm: true, prompt: true, beforeUnloadAccepted: true, cancellationRecovery: true, stressCycles: 70 },
    html5Drop: { capsule: true, dataTransfer: true, nativeHeadless: true },
    tcpListeners: 0,
    trustedEvents: true,
  }));
} finally {
  for (const daemon of daemons) daemon.kill("SIGKILL");
  await Promise.all([
    new Promise(resolve => fixture.close(resolve)),
    new Promise(resolve => crossFixture.close(resolve)),
  ]);
  for (const root of roots) rmSync(root, { recursive: true, force: true });
}
