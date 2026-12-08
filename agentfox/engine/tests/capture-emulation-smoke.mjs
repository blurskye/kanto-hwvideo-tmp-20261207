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
assert(browser, "usage: node capture-emulation-smoke.mjs /path/to/agentfox-engine/agentfox");

const requests = [];
const crossServer = createServer((request, response) => {
  response.writeHead(200, { "cache-control": "no-store", "content-type": "text/html" });
  response.end("<!doctype html><title>cross capture</title><style>body{margin:0}section{height:300px;background:#acf}</style><h1>cross</h1><section></section><section></section>");
});
await new Promise((resolve, reject) => {
  crossServer.once("error", reject);
  crossServer.listen(0, "127.0.0.1", resolve);
});
const crossOrigin = `http://127.0.0.1:${crossServer.address().port}`;

const server = createServer((request, response) => {
  requests.push(request.headers);
  response.writeHead(200, { "cache-control": "no-store", "content-type": "text/html" });
  response.end(`<!doctype html><title>capture</title><style>body{margin:0}iframe{width:320px;height:180px;border:0}section{height:500px;background:#fea}</style><iframe id="cross" src="${crossOrigin}/"></iframe><section></section>`);
});
await new Promise((resolve, reject) => {
  server.once("error", reject);
  server.listen(0, "127.0.0.1", resolve);
});
const origin = `http://127.0.0.1:${server.address().port}`;

const profile = await mkdtemp(join(tmpdir(), "agentfox-capture-emulation-"));
await writeFile(join(profile, "user.js"), 'user_pref("browser.shell.checkDefaultBrowser", false);\nuser_pref("browser.startup.page", 0);\n');
const firefox = spawn(browser, ["--no-remote", "--headless", "--profile", profile, "--webdriver-bidi-pipe", "about:blank"], {
  env: { ...process.env, MOZ_CRASHREPORTER_DISABLE: "1" },
  stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"],
});
let stderr = "";
firefox.stderr.setEncoding("utf8");
firefox.stderr.on("data", chunk => (stderr += chunk));
let nextId = 0;
let pending = Buffer.alloc(0);
const calls = new Map();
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
    }
  }
});
function call(method, params = {}, timeout = 30_000) {
  const id = ++nextId;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => { calls.delete(id); reject(new Error(`timeout waiting for ${method}\n${stderr}`)); }, timeout);
    calls.set(id, packet => {
      clearTimeout(timer);
      if (packet.type === "error") reject(new Error(JSON.stringify(packet)));
      else resolve(packet.result);
    });
    firefox.stdio[3].write(`${JSON.stringify({ id, method, params })}\0`);
  });
}
function remoteToJson(remote) {
  if (["undefined", "null"].includes(remote.type)) return null;
  if (["string", "boolean", "number", "bigint"].includes(remote.type)) return remote.value;
  if (["array", "set", "nodelist", "htmlcollection"].includes(remote.type)) return remote.value.map(remoteToJson);
  if (["object", "map"].includes(remote.type)) return Object.fromEntries(remote.value.map(([key, value]) => [key, remoteToJson(value)]));
  return remote.value;
}
async function evaluate(context, expression) {
  const result = await call("script.evaluate", { expression, target: { context }, awaitPromise: true, resultOwnership: "none" });
  assert.equal(result.type, "success", JSON.stringify(result));
  return remoteToJson(result.result);
}
function flatten(contexts, output = []) {
  for (const context of contexts) { output.push(context); flatten(context.children ?? [], output); }
  return output;
}
function descendants(pid) {
  const found = new Set(), queue = [pid];
  while (queue.length) {
    const parent = queue.pop();
    let text = "";
    try { text = readFileSync(`/proc/${parent}/task/${parent}/children`, "utf8"); } catch {}
    for (const value of text.trim().split(/\s+/).filter(Boolean)) {
      const child = Number(value);
      if (!found.has(child)) { found.add(child); queue.push(child); }
    }
  }
  return [...found];
}

let browserPids = [];
try {
  assert((await call("session.status")).ready);
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const top = (await call("browsingContext.getTree")).contexts[0].context;
  await call("browsingContext.setViewport", { context: top, viewport: { width: 720, height: 480 }, devicePixelRatio: 1.25 });
  await call("browsingContext.navigate", { context: top, url: origin, wait: "complete" });
  assert.deepEqual(await evaluate(top, "({width:innerWidth,height:innerHeight,dpr:devicePixelRatio})"), { width: 720, height: 480, dpr: 1.25 });

  const contexts = flatten((await call("browsingContext.getTree")).contexts);
  const cross = contexts.find(context => context.url === `${crossOrigin}/`)?.context;
  assert(cross, JSON.stringify(contexts));
  for (const [context, type, magic, screenshotOrigin] of [[top, "image/png", "89504e47", "document"], [cross, "image/jpeg", "ffd8ffe0", "viewport"]]) {
    const format = type === "image/jpeg" ? { type, quality: 0.8 } : { type };
    const shot = Buffer.from((await call("browsingContext.captureScreenshot", { context, origin: screenshotOrigin, format })).data, "base64");
    assert.equal(shot.subarray(0, 4).toString("hex"), magic);
  }
  for (const context of [top, cross]) {
    const pdf = Buffer.from((await call("browsingContext.print", { context, background: true })).data, "base64");
    assert.equal(pdf.subarray(0, 5).toString(), "%PDF-");
  }
  assert.equal(await evaluate(top, "new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve('ready'))))"), "ready");

  await call("emulation.setGeolocationOverride", { contexts: [top], coordinates: { latitude: 12.5, longitude: 34.75 } });
  await call("permissions.setPermission", { descriptor: { name: "geolocation" }, state: "granted", origin });
  assert.deepEqual(await evaluate(top, "new Promise((resolve,reject)=>navigator.geolocation.getCurrentPosition(p=>resolve({lat:p.coords.latitude,lng:p.coords.longitude}),e=>reject(Error(e.message))))"), { lat: 12.5, lng: 34.75 });

  await call("network.setExtraHeaders", { contexts: [top], headers: [{ name: "x-agentfox-test", value: { type: "string", value: "direct" } }] });
  await call("browsingContext.navigate", { context: top, url: `${origin}/headers`, wait: "complete" });
  assert.equal(requests.at(-1)["x-agentfox-test"], "direct");
  await call("emulation.setNetworkConditions", { contexts: [top], networkConditions: { type: "offline" } });
  await assert.rejects(call("browsingContext.navigate", { context: top, url: `${origin}/offline`, wait: "complete" }));
  await call("emulation.setNetworkConditions", { contexts: [top], networkConditions: null });
  await call("browsingContext.navigate", { context: top, url: origin, wait: "complete" });

  const { stdout: listeners } = await execFile("lsof", ["-nP", "-a", "-p", String(firefox.pid), "-iTCP", "-sTCP:LISTEN"]).catch(error => ({ stdout: error.stdout ?? "" }));
  assert.equal(listeners.trim(), "", `browser opened a TCP listener:\n${listeners}`);
  browserPids = [firefox.pid, ...descendants(firefox.pid)];
  const commands = browserPids.map(pid => { try { return readFileSync(`/proc/${pid}/cmdline`, "utf8").replaceAll("\0", " "); } catch { return ""; } }).join("\n").toLowerCase();
  for (const forbidden of ["node", "playwright", "juggler", "geckodriver", "marionette"]) assert(!commands.includes(forbidden), `forbidden ${forbidden} descendant`);
  console.log(JSON.stringify({ capture: { png: true, jpeg: true, crossOriginFrame: true }, pdf: { top: true, crossOriginFrame: true }, emulation: { viewport: true, devicePixelRatio: true, geolocation: true, headers: true, offline: true }, tcpListeners: 0 }));
  await call("browser.close");
} finally {
  firefox.stdio[3].end();
  await Promise.race([new Promise(resolve => firefox.once("exit", resolve)), new Promise(resolve => setTimeout(resolve, 5_000))]);
  if (firefox.exitCode === null) firefox.kill("SIGKILL");
  const deadline = Date.now() + 10_000;
  while (browserPids.some(pid => existsSync(`/proc/${pid}`)) && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 50));
  assert(!browserPids.some(pid => existsSync(`/proc/${pid}`)), "browser process leaked");
  await Promise.all([rm(profile, { recursive: true, force: true }), new Promise(resolve => server.close(resolve)), new Promise(resolve => crossServer.close(resolve))]);
}
