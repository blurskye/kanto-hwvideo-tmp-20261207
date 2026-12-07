#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

if (process.argv[2] === "--unit") {
  const { effectiveLevel, ShieldsJournal, HISTORY_LIMIT } = await import(pathToFileURL(resolve(process.argv[3])));
  assert.equal(effectiveLevel(), "off");
  assert.equal(effectiveLevel(null, null, null, "aggressive"), "aggressive");
  assert.equal(effectiveLevel(null, null, "standard", "aggressive"), "standard");
  assert.equal(effectiveLevel(null, "off", "standard", "aggressive"), "off");
  assert.equal(effectiveLevel("aggressive", "off", "standard", "off"), "aggressive");
  const history = new ShieldsJournal();
  for (let i = 0; i < HISTORY_LIMIT + 12; i++) {
    history.record("example.com", "script", i % 2 === 0, false);
  }
  assert.equal(history.counters().total, HISTORY_LIMIT + 12);
  const result = history.page(0, 2);
  assert.deepEqual(result.requests.map(request => request.cursor), [13, 14]);
  assert.equal(result.nextCursor, 14);
  assert.equal(result.evicted, 12);
  assert.equal(result.gap, true);
  assert.equal(result.hasMore, true);
  assert.equal(history.recent(4)[0].cursor, HISTORY_LIMIT + 12);
  assert.equal(history.page(result.nextCursor, 4).requests[0].cursor, 15);
  history.cosmetic = 2;
  history.resetPage();
  assert.deepEqual(history.counters(), { ads: 0, trackers: 0, cosmeticHides: 0, total: 0 });
  assert.deepEqual(history.recent(4), []);
  assert.equal(history.record("example.com", "script", false, false).cursor, HISTORY_LIMIT + 13);
  console.log("Shields precedence and ring unit tests passed");
  process.exit(0);
}

const binary = resolve(process.argv[2] ?? "");
assert(process.argv[2], "usage: adblock-smoke.mjs /path/to/agentfox [--headed]");
const headed = process.argv.includes("--headed");
// Beside the program, under the name ctypes.libraryName gives on this system.
const library = { win32: "agentfox_adblock.dll", darwin: "libagentfox_adblock.dylib" }[process.platform] ??
  "libagentfox_adblock.so";
await readFile(join(dirname(binary), library));
const seen = [];
const fixture = createServer((req, res) => {
  const { pathname } = new URL(req.url, "http://localhost");
  seen.push(pathname);
  res.setHeader("Cache-Control", "no-store");
  res.setHeader("Access-Control-Allow-Origin", "*");
  if (pathname === "/hop") {
    res.writeHead(302, { Location: "/af-redirect-target" }).end();
  } else if (pathname === "/af-ad.js" || pathname === "/af-surrogate.js") {
    res.setHeader("Content-Type", "application/javascript");
    res.end("globalThis.adRuns = (globalThis.adRuns || 0) + 1");
  } else if (pathname === "/af-worker.js") {
    res.setHeader("Content-Type", "application/javascript");
    res.end("postMessage('loaded')");
  } else if (pathname === "/") {
    res.setHeader("Content-Type", "text/html; charset=utf-8");
    res.end("<!doctype html><script src='/af-ad.js'></script><script src='/af-surrogate.js' onload='globalThis.replacementLoaded = true'></script><p class='af-sponsored'>sponsor</p><p class='af-generic'>generic</p><p class='af-exception'>allowed</p>");
  } else {
    res.end("ok");
  }
});
fixture.on("upgrade", (req, socket) => {
  seen.push(new URL(req.url, "http://localhost").pathname);
  socket.end("HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
});
await new Promise((resolveListen, reject) => {
  fixture.on("error", reject);
  fixture.listen(0, "127.0.0.1", resolveListen);
});
const url = "http://127.0.0.1:" + fixture.address().port;
// Two hosts, same local fixture: PSL/hostname third-party decision rather than port-based.
const foreign = "http://localhost:" + fixture.address().port;
const profile = await mkdtemp(join(tmpdir(), "agentfox-shields-"));
const child = spawn(binary, [
  "--no-remote", ...(headed ? [] : ["--headless"]), "--profile", profile,
  "--webdriver-bidi-pipe", "--remote-allow-system-access", "about:blank",
], {
  env: { ...process.env, MOZ_CRASHREPORTER_DISABLE: "1" },
  stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"],
});
const exited = new Promise(resolveExit => child.on("close", resolveExit));
let buffer = Buffer.alloc(0), sequence = 0, stderr = "";
const pending = new Map();
const events = [];
child.stderr.on("data", bytes => { stderr = (stderr + bytes).slice(-16384); });
child.stdio[4].on("data", bytes => {
  buffer = Buffer.concat([buffer, bytes]);
  for (;;) {
    const delimiter = buffer.indexOf(0);
    if (delimiter < 0) {
      return;
    }
    const message = JSON.parse(buffer.subarray(0, delimiter));
    buffer = buffer.subarray(delimiter + 1);
    if (message.type === "event") {
      events.push(message);
    } else {
      pending.get(message.id)?.(message);
    }
  }
});
function call(method, params = {}) {
  const id = ++sequence;
  return new Promise((resolveCall, reject) => {
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(new Error(method + " timed out: " + stderr));
    }, 12000);
    pending.set(id, message => {
      clearTimeout(timer);
      pending.delete(id);
      if (message.type === "error") {
        reject(new Error(method + ": " + JSON.stringify(message)));
      } else {
        resolveCall(message.result);
      }
    });
    child.stdio[3].write(JSON.stringify({ id, method, params }) + "\0");
  });
}
const shields = (method, params) => call("agentfox:adblock." + method, params);
// A browser-initiated initial load can supersede a fresh context's first
// navigation; retry that case and say so, any other failure is fatal.
async function navigateSettled(context, target, label) {
  for (let attempt = 1; ; attempt++) {
    try {
      return await call("browsingContext.navigate", { context, url: target, wait: "complete" });
    } catch (error) {
      if (attempt >= 4 || !String(error.message).includes("NS_BINDING_ABORTED")) {
        throw new Error(label + ": " + error.message);
      }
      console.error(`${label}: navigation aborted by a concurrent load, retry ${attempt}`);
      await new Promise(resolveWait => setTimeout(resolveWait, 200));
    }
  }
}
const goto = (context, query) => call("browsingContext.navigate", {
  context, url: url + "/?" + query, wait: "complete",
});
async function evaluate(context, expression) {
  const result = await call("script.evaluate", {
    expression, target: { context }, awaitPromise: true,
  });
  assert.equal(result.type, "success", JSON.stringify(result));
  return result.result.value;
}
async function until(fn, message) {
  for (let attempt = 0; attempt < 150; attempt++) {
    const value = await fn();
    if (value) {
      return value;
    }
    await new Promise(resolveWait => setTimeout(resolveWait, 30));
  }
  throw new Error(message + "\n" + stderr);
}

try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const context = (await call("browsingContext.getTree")).contexts[0].context;
  assert.equal((await shields("status", { context })).level, "off");
  assert.match((await shields("engineFormat")).format, /^adblock-[0-9.]+\/afab-2$/);
  const corrupt = Buffer.from("not an AFAB engine");
  const corruptPath = join(profile, "corrupt-engine.bin");
  await writeFile(corruptPath, corrupt, { mode: 0o600 });
  await assert.rejects(shields("loadEngine", { path: corruptPath, sha256: "0".repeat(64) }), /integrity check failed/);
  await assert.rejects(shields("loadEngine", {
    path: corruptPath, sha256: createHash("sha256").update(corrupt).digest("hex"),
  }), /Incompatible serialized engine/);
  await shields("addCustomRules", { rules: [
    "/af-ad.js$script", "/af-surrogate.js$script,redirect=noop.js",
    "/af-redirect-target$xmlhttprequest", "/af-worker.js$script",
    "/af-beacon$ping", "/af-socket$websocket",
    "/af-third$xmlhttprequest,third-party", "/af-exempt$xmlhttprequest",
    "@@/af-exempt$xmlhttprequest", "/af-exempt-important$xmlhttprequest,important",
    "/af-internal-$xmlhttprequest,third-party",
    "127.0.0.1##.af-sponsored", "##.af-generic", "##.af-exception",
    "127.0.0.1#@#.af-exception",
  ] });
  await goto(context, "default-off");
  assert.equal(await evaluate(context, "adRuns"), 2);
  assert.equal(await evaluate(context, "getComputedStyle(document.querySelector('.af-sponsored')).display"), "block");
  assert.equal((await shields("status", { context })).total, 0);

  await shields("setPolicy", { scope: "context", context, level: "standard" });
  await call("session.subscribe", { events: ["agentfox:adblock.requestBlocked"] });
  await shields("setEvents", { enabled: true });
  await goto(context, "context-on");
  assert.equal(await evaluate(context, "globalThis.adRuns === undefined"), true);
  // Gecko may reject data: replacements for some channel types; JS redirects
  // are expected to load an inert resource when supported.
  assert.equal(await evaluate(context, "globalThis.replacementLoaded === true"), true);
  await until(() => evaluate(context, "getComputedStyle(document.querySelector('.af-sponsored')).display === 'none' && getComputedStyle(document.querySelector('.af-generic')).display === 'none'"), "user sheet did not hide both elements");
  assert.equal(await evaluate(context, "getComputedStyle(document.querySelector('.af-exception')).display"), "block");
  assert.equal(await evaluate(context, "document.styleSheets.length + document.querySelectorAll('style').length"), 0);
  assert.equal(await evaluate(context, "fetch('/hop').then(() => false, () => true)"), true);
  assert.equal(await evaluate(context, "fetch('/af-third').then(r => r.ok)"), true);
  assert.equal(await evaluate(context, `fetch(${JSON.stringify(foreign + "/af-third")}).then(() => false, () => true)`), true);
  assert.equal(seen.filter(path => path === "/af-third").length, 1);
  assert.equal(await evaluate(context, "fetch('/af-exempt').then(r => r.ok)"), true);
  assert.equal(await evaluate(context, "fetch('/af-exempt-important').then(() => false, () => true)"), true);
  assert(!seen.includes("/af-exempt-important"));
  for (const prefix of ["chrome://agentfoxshields/content/", "chrome://browser/content/agentfox-shields/"]) {
    for (const [asset, tag, property] of [["shield.svg", "img", "src"], ["shields.css", "link", "href"]]) {
      assert.equal(await evaluate(context, `new Promise(resolve => {
        const element = document.createElement(${JSON.stringify(tag)});
        element.onload = () => resolve(false);
        element.onerror = () => resolve(true);
        element.rel = "stylesheet";
        element[${JSON.stringify(property)}] = ${JSON.stringify(prefix + asset)};
        document.head.append(element);
      })`), true, prefix + asset + " was web-accessible");
    }
  }
  await evaluate(context, "new Promise(resolve => {const worker = new Worker('/af-worker.js'); worker.onerror = worker.onmessage = () => {worker.terminate(); resolve(true)}})");
  await evaluate(context, "navigator.sendBeacon('/af-beacon', 'x')");
  await evaluate(context, "new Promise(resolve => {const ws = new WebSocket(location.origin.replace('http', 'ws')+'/af-socket'); ws.onerror = () => resolve(true)})");
  for (const path of ["/af-redirect-target", "/af-worker.js", "/af-beacon", "/af-socket"]) {
    assert(!seen.includes(path), path + " escaped the observer");
  }
  const blocked = await shields("blockedRequests", { context, limit: 1 });
  assert.equal(blocked.requests.length, 1);
  assert.equal(blocked.hasMore, true);
  assert((await shields("blockedRequests", { context, cursor: blocked.nextCursor })).requests.length > 0);
  const counts = await shields("status", { context });
  assert(counts.ads >= 8);
  assert(counts.cosmeticHides >= 2);
  assert.equal(counts.scriptlets, false);
  assert(events.some(event => event.method === "agentfox:adblock.requestBlocked" && event.params.context === context));

  const other = (await call("browsingContext.create", { type: "tab" })).context;
  await goto(other, "second-tab-off");
  assert.equal(await evaluate(other, "adRuns"), 2);
  await shields("setPolicy", { scope: "session", level: "aggressive" });
  await shields("setPolicy", { scope: "site", context: other, level: "off" });
  await goto(other, "site-down");
  assert.equal(await evaluate(other, "adRuns"), 2);
  assert.equal((await shields("status", { context })).level, "standard");
  assert.equal((await shields("status", { context: other })).level, "off");

  const extension = join(profile, "smoke-extension");
  await mkdir(extension);
  await writeFile(join(extension, "manifest.json"), JSON.stringify({
    manifest_version: 2, name: "Shields smoke fixture", version: "1",
    permissions: ["http://127.0.0.1/*"],
    background: { scripts: ["background.js"] },
  }));
  await writeFile(join(extension, "background.js"), `fetch(${JSON.stringify(url + "/af-internal-extension")});`);
  const installed = await call("webExtension.install", { extensionData: { type: "path", path: extension } });
  await until(() => seen.includes("/af-internal-extension"), "moz-extension request was blocked");
  await call("webExtension.uninstall", installed);

  if (headed) {
    const chrome = (await call("browsingContext.getTree", { "moz:scope": "chrome" })).contexts[0].context;
    const ui = expression => evaluate(chrome, expression);
    await ui(`fetch(${JSON.stringify(url + "/af-internal-system")}).then(r => r.ok)`);
    assert(seen.includes("/af-internal-system"), "system principal request was blocked");

    const internal = (await call("browsingContext.create", { type: "tab" })).context;
    await navigateSettled(internal, "about:newtab", "new tab navigation");
    await call("browsingContext.activate", { context: internal });
    // New Tab's CSP can forbid a page fetch to the HTTP fixture. Open a channel
    // with the active New Tab document's real Gecko principal using NetUtil.
    assert.equal(await ui(`(async () => {
      const principal = gBrowser.selectedBrowser.browsingContext.currentWindowGlobal.documentPrincipal;
      if (gBrowser.selectedBrowser.currentURI.spec !== "about:newtab") return false;
      const { NetUtil } = ChromeUtils.importESModule("resource://gre/modules/NetUtil.sys.mjs");
      const channel = NetUtil.newChannel({uri: ${JSON.stringify(url + "/af-internal-newtab")},
        loadingPrincipal: principal, triggeringPrincipal: principal,
        securityFlags: Ci.nsILoadInfo.SEC_ALLOW_CROSS_ORIGIN_SEC_CONTEXT_IS_NULL,
        contentPolicyType: Ci.nsIContentPolicy.TYPE_XMLHTTPREQUEST});
      return new Promise(resolve => NetUtil.asyncFetch(channel, (_stream, status) => resolve(Components.isSuccessCode(status))));
    })()`), true);
    assert(seen.includes("/af-internal-newtab"), "about:newtab principal request was blocked");
    assert.equal((await shields("status", { context: internal })).total, 0);
    await call("browsingContext.close", { context: internal });

    await call("browsingContext.activate", { context });
    await until(() => ui(`(() => {
      const node = document.getElementById("agentfox-shields-button");
      return node?.getAttribute("badged") === "true" &&
        node.getAttribute("badge") === ${JSON.stringify(String(counts.total))} &&
        node.badgeLabel?.textContent === node.getAttribute("badge");
    })()`), "toolbar badge did not render the current page count");
    await call("browsingContext.activate", { context: other });
    await until(() => ui("!!document.getElementById('agentfox-shields-button')"), "toolbar button missing");
    await ui("document.getElementById('agentfox-shields-panel').openPopup(document.getElementById('agentfox-shields-button'), 'bottomright topright')");
    await until(() => ui("document.getElementById('agentfox-shields-panel').state === 'open'"), "panel failed to open");
    await shields("setPolicy", { scope: "site", context: other, level: "standard" });
    await until(() => ui("document.getElementById('agentfox-shields-toggle').checked"), "BiDi did not update panel");
    await ui("document.getElementById('agentfox-shields-toggle').click()");
    assert.equal((await shields("getPolicy", { context: other })).siteLevel, "off");
    assert.equal(await ui("document.getElementById('agentfox-shields-level').disabled"), true);
    await shields("setPolicy", { scope: "context", context: other, level: "standard" });
    await until(() => ui("document.getElementById('agentfox-shields-toggle').checked"), "override did not reach panel");
    await ui("document.getElementById('agentfox-shields-toggle').click()");
    assert.equal((await shields("getPolicy", { context: other })).contextLevel, "off");
    await ui("document.getElementById('agentfox-shields-panel').hidePopup()");

    const existing = new Set((await call("browsingContext.getTree")).contexts.map(entry => entry.context));
    assert.equal(await ui("!!OpenBrowserWindow({private:true})"), true);
    const privateContext = await until(async () => (await call("browsingContext.getTree")).contexts.find(entry => !existing.has(entry.context))?.context, "private window missing");
    // The window shows up in the tree before its own about:privatebrowsing load
    // starts; navigating earlier gets aborted by that load (NS_BINDING_ABORTED).
    await until(async () => {
      const entry = (await call("browsingContext.getTree", { root: privateContext })).contexts[0];
      if (!entry || entry.url === "about:blank") return false;
      const ready = await call("script.evaluate", {
        expression: "document.readyState", target: { context: privateContext }, awaitPromise: false,
      }).catch(() => null);
      return ready?.type === "success" && ready.result.value === "complete";
    }, "private window initial page did not finish loading").catch(() =>
      console.error("private window: initial page not observed, relying on navigation retry"));
    await navigateSettled(privateContext, url + "/?private-policy", "private window navigation");
    assert.equal((await shields("getPolicy", { context: privateContext })).siteLevel, null);
    assert.equal(await evaluate(privateContext, "globalThis.adRuns === undefined"), true);
    await call("browsingContext.close", { context: privateContext });

  }
  const lastCursor = (await shields("blockedRequests", { context })).nextCursor;
  await evaluate(context, "history.pushState({}, '', '#same-document'); true");
  assert.equal((await shields("status", { context })).total, counts.total);
  await shields("setPolicy", { scope: "context", context, level: "off" });
  await goto(context, "new-page-counts");
  assert.equal((await shields("status", { context })).total, 0);
  assert.equal((await shields("status", { context })).cosmeticHides, 0);
  await shields("setPolicy", { scope: "context", context, level: "standard" });
  await goto(context, "new-page-cursor");
  const newEvents = await shields("blockedRequests", { context, cursor: lastCursor });
  assert(newEvents.requests.length > 0 && newEvents.requests[0].cursor > lastCursor);
  await call("session.end");
  console.log("Shields smoke passed" + (headed ? " (including chrome panel)" : " (network and cosmetics)"));
} finally {
  child.stdio[3].end();
  if (child.exitCode === null) {
    child.kill();
  }
  await exited;
  fixture.closeAllConnections();
  await new Promise(resolveClose => fixture.close(resolveClose));
  await rm(profile, { recursive: true, force: true });
}
