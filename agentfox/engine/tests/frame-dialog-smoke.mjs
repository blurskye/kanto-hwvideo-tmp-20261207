#!/usr/bin/env node

import assert from "node:assert/strict";
import { execFile as execFileCallback, spawn } from "node:child_process";
import { createServer } from "node:http";
import { existsSync, readFileSync } from "node:fs";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const execFile = promisify(execFileCallback);
const browser = process.argv[2];
assert(browser, "usage: node frame-dialog-smoke.mjs /path/to/agentfox-engine/agentfox");

const childPage = kind => `<!doctype html><title>${kind} frame</title>
<h1 id="heading">${kind}</h1><input id="input"><button id="click">click</button>
<button id="alert" onclick="alert('${kind} alert')">alert</button>
<script>window.events=[];for(const type of ['click','input','keydown','keyup'])addEventListener(type,event=>events.push({type,trusted:event.isTrusted,target:event.target?.id||''}),true)</script>`;

const crossServer = createServer((request, response) => {
  response.writeHead(200, { "cache-control": "no-store", "content-type": "text/html" });
  response.end(childPage(request.url?.startsWith("/nested") ? "nested" : "cross"));
});
await new Promise((resolve, reject) => {
  crossServer.once("error", reject);
  crossServer.listen(0, "127.0.0.1", resolve);
});
const crossOrigin = `http://127.0.0.1:${crossServer.address().port}`;

const topServer = createServer((request, response) => {
  response.writeHead(200, { "cache-control": "no-store", "content-type": "text/html" });
  if (request.url?.startsWith("/same")) {
    response.end(`${childPage("same")}<iframe id="nested" src="${crossOrigin}/nested"></iframe>`);
    return;
  }
  response.end(`<!doctype html><title>top frame</title>
    <iframe id="same" src="/same"></iframe><iframe id="cross" src="${crossOrigin}/cross"></iframe>
    <button id="confirm" onclick="window.confirmResult=confirm('top confirm')">confirm</button>
    <button id="prompt" onclick="window.promptResult=prompt('top prompt','seed')">prompt</button>`);
});
await new Promise((resolve, reject) => {
  topServer.once("error", reject);
  topServer.listen(0, "127.0.0.1", resolve);
});
const origin = `http://127.0.0.1:${topServer.address().port}`;

const profile = await mkdtemp(join(tmpdir(), "agentfox-frame-dialog-"));
await writeFile(join(profile, "user.js"), 'user_pref("browser.shell.checkDefaultBrowser", false);\nuser_pref("browser.startup.page", 0);\n');
const firefox = spawn(
  browser,
  ["--no-remote", "--headless", "--profile", profile, "--webdriver-bidi-pipe", "about:blank"],
  { env: { ...process.env, MOZ_CRASHREPORTER_DISABLE: "1" }, stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"] }
);
let stderr = "";
firefox.stderr.setEncoding("utf8");
firefox.stderr.on("data", chunk => (stderr += chunk));

let nextId = 0;
let pending = Buffer.alloc(0);
const calls = new Map();
const events = [];
const eventWaiters = [];
firefox.stdio[4].on("data", chunk => {
  pending = Buffer.concat([pending, chunk]);
  for (;;) {
    const end = pending.indexOf(0);
    if (end < 0) break;
    const packet = JSON.parse(pending.subarray(0, end).toString("utf8"));
    pending = pending.subarray(end + 1);
    if (packet.id !== undefined) {
      calls.get(packet.id)?.(packet);
      calls.delete(packet.id);
      continue;
    }
    const waiter = eventWaiters.find(entry => entry.method === packet.method);
    if (waiter) {
      eventWaiters.splice(eventWaiters.indexOf(waiter), 1);
      waiter.resolve(packet);
    } else {
      assert(events.length < 1024, "event queue overflow");
      events.push(packet);
    }
  }
});

function call(method, params = {}) {
  const id = ++nextId;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      calls.delete(id);
      reject(new Error(`timeout waiting for ${method}\n${stderr}`));
    }, 20_000);
    calls.set(id, packet => {
      clearTimeout(timer);
      if (packet.type === "error") reject(new Error(JSON.stringify(packet)));
      else resolve(packet.result);
    });
    firefox.stdio[3].write(`${JSON.stringify({ id, method, params })}\0`);
  });
}

function nextEvent(method) {
  const index = events.findIndex(event => event.method === method);
  if (index >= 0) return Promise.resolve(events.splice(index, 1)[0]);
  return new Promise((resolve, reject) => {
    const entry = { method, resolve: event => { clearTimeout(timer); resolve(event); } };
    const timer = setTimeout(() => {
      eventWaiters.splice(eventWaiters.indexOf(entry), 1);
      reject(new Error(`timeout waiting for ${method}\n${stderr}`));
    }, 10_000);
    eventWaiters.push(entry);
  });
}

function flatten(contexts, output = []) {
  for (const context of contexts) {
    output.push(context);
    flatten(context.children ?? [], output);
  }
  return output;
}

function remoteToJson(remote) {
  if (["undefined", "null"].includes(remote.type)) return null;
  if (["string", "boolean", "number", "bigint"].includes(remote.type)) return remote.value;
  if (["array", "set", "nodelist", "htmlcollection"].includes(remote.type)) return remote.value.map(remoteToJson);
  if (["object", "map"].includes(remote.type)) {
    return Object.fromEntries(remote.value.map(([key, value]) => [key, remoteToJson(value)]));
  }
  return remote.value;
}

async function evaluate(context, expression) {
  const result = await call("script.evaluate", {
    expression,
    target: { context },
    awaitPromise: true,
    resultOwnership: "none",
  });
  assert.equal(result.type, "success", JSON.stringify(result));
  return remoteToJson(result.result);
}

async function node(context, selector) {
  const result = await call("browsingContext.locateNodes", {
    context,
    locator: { type: "css", value: selector },
    maxNodeCount: 1,
  });
  assert(result.nodes[0]?.sharedId, `${selector} not found in ${context}`);
  return result.nodes[0].sharedId;
}

function click(context, sharedId) {
  return call("input.performActions", {
    context,
    actions: [{
      type: "pointer",
      id: "mouse",
      parameters: { pointerType: "mouse" },
      actions: [
        { type: "pointerMove", x: 0, y: 0, duration: 0, origin: { type: "element", element: { sharedId } } },
        { type: "pointerDown", button: 0 },
        { type: "pointerUp", button: 0 },
      ],
    }],
  });
}

async function modalClick(context, selector, expected, accept, userText) {
  const openedPromise = nextEvent("browsingContext.userPromptOpened");
  const action = click(context, await node(context, selector));
  const opened = await openedPromise;
  assert.equal(opened.params.context, context);
  assert.deepEqual(
    { type: opened.params.type, message: opened.params.message, defaultValue: opened.params.defaultValue },
    expected
  );
  const closedPromise = nextEvent("browsingContext.userPromptClosed");
  const params = { context, accept };
  if (userText !== undefined) params.userText = userText;
  await Promise.all([action, call("browsingContext.handleUserPrompt", params)]);
  const closed = await closedPromise;
  assert.equal(closed.params.context, context);
  assert.equal(closed.params.accepted, accept);
  await call("input.releaseActions", { context });
}

function descendants(pid) {
  const found = new Set();
  const pendingPids = [pid];
  while (pendingPids.length) {
    const parent = pendingPids.pop();
    let text = "";
    try { text = readFileSync(`/proc/${parent}/task/${parent}/children`, "utf8"); } catch {}
    for (const value of text.trim().split(/\s+/).filter(Boolean)) {
      const child = Number(value);
      if (!found.has(child)) { found.add(child); pendingPids.push(child); }
    }
  }
  return [...found];
}

let browserPids = [];
try {
  assert((await call("session.status")).ready);
  await call("session.new", { capabilities: { alwaysMatch: { unhandledPromptBehavior: { default: "ignore", beforeUnload: "accept" } } } });
  await call("session.subscribe", { events: ["browsingContext.userPromptOpened", "browsingContext.userPromptClosed"] });
  const initial = await call("browsingContext.getTree");
  const top = initial.contexts[0].context;
  await call("browsingContext.navigate", { context: top, url: origin, wait: "complete" });

  const tree = flatten((await call("browsingContext.getTree")).contexts);
  const same = tree.find(context => context.url.startsWith(`${origin}/same`))?.context;
  const cross = tree.find(context => context.url === `${crossOrigin}/cross`)?.context;
  const nested = tree.find(context => context.url === `${crossOrigin}/nested`)?.context;
  assert(same && cross && nested, JSON.stringify(tree));
  assert.equal(await evaluate(same, "document.querySelector('#heading').textContent"), "same");
  assert.equal(await evaluate(cross, "document.querySelector('#heading').textContent"), "cross");
  assert.equal(await evaluate(nested, "document.querySelector('#heading').textContent"), "nested");

  await click(cross, await node(cross, "#input"));
  await call("input.performActions", {
    context: cross,
    actions: [{ type: "key", id: "keyboard", actions: [
      { type: "keyDown", value: "x" }, { type: "keyUp", value: "x" },
    ] }],
  });
  await call("input.releaseActions", { context: cross });
  assert.equal(await evaluate(cross, "document.querySelector('#input').value"), "x");
  assert((await evaluate(cross, "events")).every(event => event.trusted));

  await modalClick(cross, "#alert", { type: "alert", message: "cross alert", defaultValue: undefined }, true);
  await modalClick(top, "#confirm", { type: "confirm", message: "top confirm", defaultValue: undefined }, false);
  assert.equal(await evaluate(top, "confirmResult"), false);
  await modalClick(top, "#prompt", { type: "prompt", message: "top prompt", defaultValue: "seed" }, true, "agentfox");
  assert.equal(await evaluate(top, "promptResult"), "agentfox");

  const { stdout: listeners } = await execFile("lsof", ["-nP", "-a", "-p", String(firefox.pid), "-iTCP", "-sTCP:LISTEN"]).catch(error => ({ stdout: error.stdout ?? "" }));
  assert.equal(listeners.trim(), "", `browser opened a TCP listener:\n${listeners}`);
  browserPids = [firefox.pid, ...descendants(firefox.pid)];
  const commands = browserPids.map(pid => {
    try { return readFileSync(`/proc/${pid}/cmdline`, "utf8").replaceAll("\0", " "); } catch { return ""; }
  }).join("\n").toLowerCase();
  for (const forbidden of ["node", "playwright", "juggler", "geckodriver", "marionette"]) {
    assert(!commands.includes(forbidden), `forbidden ${forbidden} descendant:\n${commands}`);
  }

  console.log(JSON.stringify({
    contexts: { sameOrigin: true, crossOrigin: true, nested: true },
    dialogs: { alert: true, confirm: true, prompt: true, concurrentCommands: true },
    forbiddenRuntimeDescendants: 0,
    tcpListeners: 0,
    trustedFrameInput: true,
  }));
  await call("browser.close");
} finally {
  firefox.stdio[3].end();
  await Promise.race([new Promise(resolve => firefox.once("exit", resolve)), new Promise(resolve => setTimeout(resolve, 5_000))]);
  if (firefox.exitCode === null) firefox.kill("SIGKILL");
  const deadline = Date.now() + 10_000;
  while (browserPids.some(pid => existsSync(`/proc/${pid}`)) && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  assert(!browserPids.some(pid => existsSync(`/proc/${pid}`)), "browser process leaked");
  await Promise.all([
    rm(profile, { recursive: true, force: true }),
    new Promise(resolve => topServer.close(resolve)),
    new Promise(resolve => crossServer.close(resolve)),
  ]);
}
