#!/usr/bin/env node
// Firefox's machine-learning features stay off in AgentFox (engine patch 0033).
// Every ML and AI pref the patch sets holds its off value and is locked, the
// inference engine refuses to start, and a browser that opens a page, an
// address form and a PDF in several tabs and then runs its idle-time work never
// contacts a model host (model-hub.mozilla.org, Hugging Face and its CDNs) or
// asks for an ML Remote Settings collection or attachment.
//
// The remote agent's recommended prefs are off: they would turn browser.ml.enable
// off and point Remote Settings nowhere on their own. All traffic goes to a local
// recording proxy that serves the test pages and refuses everything else, so
// nothing leaves the machine, and a parent-process observer records every
// HTTP(S) request the browser opens, paths included, which the proxy cannot see
// inside a tunnel.
//
// Usage: node tests/ml-off-smoke.mjs /path/to/agentfox [--headed]

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const binary = resolve(process.argv[2] ?? "");
assert(process.argv[2], "usage: ml-off-smoke.mjs /path/to/agentfox [--headed]");
const headed = process.argv.includes("--headed");

// Patch 0033's prefs: each must hold this value and be locked.
const OFF = {
  "browser.ml.enable": false,
  "browser.ai.control.sidebarChatbot": "blocked",
  "browser.ai.control.pdfjsAltText": "blocked",
  "browser.ai.control.linkPreviewKeyPoints": "blocked",
  "browser.ai.control.smartTabGroups": "blocked",
  "browser.ai.control.smartWindow": "blocked",
  "browser.ml.chat.enabled": false,
  "browser.ml.chat.page": false,
  "browser.ml.chat.menu": false,
  "browser.ml.chat.shortcuts": false,
  "browser.ml.chat.sidebar": false,
  "browser.ml.linkPreview.enabled": false,
  "browser.ml.linkPreview.optin": false,
  "browser.ml.pageAssist.enabled": false,
  "browser.smartwindow.enabled": false,
  "browser.tabs.groups.smart.enabled": false,
  "browser.tabs.groups.smart.userEnabled": false,
  "browser.urlbar.quicksuggest.mlEnabled": false,
  "browser.urlbar.yelp.mlEnabled": false,
  "places.semanticHistory.featureGate": false,
  "pdfjs.enableAltText": false,
  "pdfjs.enableGuessAltText": false,
  "pdfjs.enableAltTextModelDownload": false,
  "extensions.ml.enabled": false,
  "extensions.formautofill.addresses.useml": false,
  "extensions.formautofill.addresses.telemetry.mlenabled": false,
};
// Where Firefox's models come from: Mozilla's model hub, and Hugging Face with its CDNs.
const MODEL_HOST = /^(?:model-hub\.mozilla\.org|(?:[a-z0-9-]+\.)*(?:huggingface\.co|hf\.co))$/i;
// The ML Remote Settings collections (ml-onnx-runtime, ml-inference-options,
// ml-model-allow-deny-list, ...) and the AI window's, as records or attachments.
const ML_COLLECTION = /\/(?:ml-[a-z0-9-]+|ai-window-prompts)(?:\/|$)/i;
const FIXTURE = "ml-off.test";

function pdf() {
  const text = "BT /F1 24 Tf 40 100 Td (AgentFox PDF) Tj ET";
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 4 0 R" +
      " /Resources << /Font << /F1 5 0 R >> >> >>",
    "<< /Length " + text.length + " >>\nstream\n" + text + "\nendstream",
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
  ];
  let body = "%PDF-1.4\n";
  const offsets = objects.map((object, index) => {
    const offset = body.length;
    body += (index + 1) + " 0 obj\n" + object + "\nendobj\n";
    return offset;
  });
  const xref = body.length;
  body += "xref\n0 " + (objects.length + 1) + "\n0000000000 65535 f \n";
  for (const offset of offsets) {
    body += String(offset).padStart(10, "0") + " 00000 n \n";
  }
  body += "trailer\n<< /Size " + (objects.length + 1) + " /Root 1 0 R >>\nstartxref\n" + xref + "\n%%EOF\n";
  return Buffer.from(body, "latin1");
}

const html = (title, body) =>
  "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>" + title + "</title>" + body;
const PAGES = {
  "/": ["text/html; charset=utf-8", html("Garden notes",
    "<h1>Garden notes</h1><p>Tomatoes want full sun, deep watering twice a week and a stake" +
    " before the first fruit sets. Basil grows well beside them.</p>" +
    "<p><a href=\"/form\">Send me seeds</a> <a href=\"/doc.pdf\">Planting guide</a></p>")],
  "/form": ["text/html; charset=utf-8", html("Send me seeds",
    "<form><input id=\"name\" name=\"name\" autocomplete=\"name\">" +
    "<input name=\"street\" autocomplete=\"street-address\">" +
    "<input name=\"city\" autocomplete=\"address-level2\">" +
    "<input name=\"postcode\" autocomplete=\"postal-code\">" +
    "<input name=\"country\" autocomplete=\"country\">" +
    "<input name=\"tel\" type=\"tel\" autocomplete=\"tel\">" +
    "<input name=\"email\" type=\"email\" autocomplete=\"email\">" +
    "<button>Send</button></form>")],
  "/doc.pdf": ["application/pdf", pdf()],
};

// What reached the proxy: plain HTTP URLs, and an https URL per tunnel asked for.
const requested = new Set();
const proxy = createServer((req, res) => {
  let url;
  try {
    url = new URL(req.url);
  } catch {
    res.writeHead(400, { "Content-Length": "0" }).end();
    return;
  }
  requested.add(url.href);
  const page = url.hostname === FIXTURE && PAGES[url.pathname];
  if (!page) {
    res.writeHead(404, { "Content-Length": "0" }).end();
    return;
  }
  res.writeHead(200, { "Content-Type": page[0], "Cache-Control": "no-store" }).end(page[1]);
});
proxy.on("connect", (req, socket) => {
  socket.on("error", () => {});
  requested.add("https://" + req.url.replace(/:443$/, "") + "/");
  socket.end("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
});
await new Promise((resolveListen, reject) => {
  proxy.on("error", reject);
  proxy.listen(0, "127.0.0.1", resolveListen);
});
const port = proxy.address().port;

const profile = await mkdtemp(join(tmpdir(), "agentfox-ml-off-"));
const userPrefs = {
  "remote.prefs.recommended": false,
  "browser.shell.checkDefaultBrowser": false,
  "browser.startup.page": 0,
  "network.proxy.type": 1,
  "network.proxy.http": "127.0.0.1",
  "network.proxy.http_port": port,
  "network.proxy.ssl": "127.0.0.1",
  "network.proxy.ssl_port": port,
  "network.proxy.share_proxy_settings": false,
  "network.proxy.socks": "",
  "network.proxy.no_proxies_on": "",
  "network.proxy.allow_hijacking_localhost": true,
  "network.proxy.failover_direct": false,
  "network.trr.mode": 5,
};
await writeFile(join(profile, "user.js"), Object.entries(userPrefs)
  .map(([name, value]) => "user_pref(" + JSON.stringify(name) + ", " + JSON.stringify(value) + ");\n").join(""));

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
child.stderr.on("data", bytes => { stderr = (stderr + bytes).slice(-16384); });
child.stdio[3].on("error", () => {});
child.stdio[4].on("data", bytes => {
  buffer = Buffer.concat([buffer, bytes]);
  for (;;) {
    const delimiter = buffer.indexOf(0);
    if (delimiter < 0) {
      return;
    }
    const message = JSON.parse(buffer.subarray(0, delimiter));
    buffer = buffer.subarray(delimiter + 1);
    if (message.type !== "event") {
      pending.get(message.id)?.(message);
    }
  }
});
function call(method, params = {}, ms = 20000) {
  const id = ++sequence;
  return new Promise((resolveCall, reject) => {
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(new Error(method + " timed out"));
    }, ms);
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
async function evaluate(context, expression) {
  const reply = await call("script.evaluate", {
    expression, target: { context }, awaitPromise: true, resultOwnership: "none",
  }, 30000);
  if (reply.type === "exception") {
    throw new Error("script.evaluate: " + JSON.stringify(reply.exceptionDetails));
  }
  return reply.result.value;
}
const wait = ms => new Promise(resolveWait => setTimeout(resolveWait, ms));

const failures = [];
try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const chrome = (await call("browsingContext.getTree", { "moz:scope": "chrome" })).contexts[0].context;
  const inChrome = lines => evaluate(chrome, lines.join("\n"));
  // Every HTTP(S) request from here on, paths included.
  await inChrome([
    "(() => {",
    "  const seen = globalThis.agentfoxMlOffSeen = [];",
    "  globalThis.agentfoxMlOffObserver = subject => {",
    "    try { seen.push(subject.QueryInterface(Ci.nsIChannel).URI.spec); } catch {}",
    "  };",
    "  Services.obs.addObserver(globalThis.agentfoxMlOffObserver, \"http-on-opening-request\");",
    "  return true;",
    "})()",
  ]);

  const defaults = JSON.parse(await inChrome([
    "JSON.stringify(" + JSON.stringify(Object.keys(OFF)) + ".map(name => {",
    "  const type = Services.prefs.getPrefType(name);",
    "  const value = type === Services.prefs.PREF_BOOL ? Services.prefs.getBoolPref(name)",
    "    : type === Services.prefs.PREF_STRING ? Services.prefs.getStringPref(name) : null;",
    "  return [name, value, Services.prefs.prefIsLocked(name)];",
    "}))",
  ]));
  for (const [name, value, locked] of defaults) {
    if (value !== OFF[name] || !locked) {
      failures.push(name + " is " + JSON.stringify(value) + (locked ? "" : " and not locked") +
        "; patch 0033 sets " + JSON.stringify(OFF[name]) + ", locked");
    }
  }
  const reenabled = await inChrome([
    "(() => {",
    "  Services.prefs.setBoolPref(\"browser.ml.enable\", true);",
    "  const value = Services.prefs.getBoolPref(\"browser.ml.enable\");",
    "  Services.prefs.clearUserPref(\"browser.ml.enable\");",
    "  return value;",
    "})()",
  ]);
  if (reenabled !== false) {
    failures.push("a user value turned browser.ml.enable on");
  }
  const engine = await inChrome([
    "(async () => {",
    "  const { EngineProcess } = ChromeUtils.importESModule(\"chrome://global/content/ml/EngineProcess.sys.mjs\");",
    "  try {",
    "    await EngineProcess.getMLEngineParent();",
    "    return \"started\";",
    "  } catch (error) {",
    "    return String(error?.message ?? error);",
    "  }",
    "})()",
  ]);
  if (!/MLEngine is disabled/.test(engine)) {
    failures.push("the ML engine did not refuse to start: " + engine);
  }

  // A page, an address form and a PDF, in several tabs.
  const tabs = {};
  for (const path of ["/", "/form", "/doc.pdf", "/", "/form"]) {
    const { context } = await call("browsingContext.create", { type: "tab" });
    await call("browsingContext.navigate", { context, url: "http://" + FIXTURE + path, wait: "complete" }, 30000);
    tabs[path] = context;
  }
  // Pages lose nothing: the form works, and its address field takes focus
  // (form autofill looks at the form then).
  await call("browsingContext.activate", { context: tabs["/form"] });
  const fields = await evaluate(tabs["/form"], [
    "(() => {",
    "  const field = document.getElementById(\"name\");",
    "  field.focus();",
    "  return document.activeElement === field ? document.forms[0].elements.length : -1;",
    "})()",
  ].join("\n"));
  assert.equal(fields, 8, "the form page");
  // The browser's idle-time work: what runs after startup, then the daily tasks.
  await wait(10000);
  await inChrome(["(() => { Services.obs.notifyObservers(null, \"idle-daily\"); return true; })()"]);
  await wait(15000);

  const seen = JSON.parse(await inChrome([
    "(() => {",
    "  Services.obs.removeObserver(globalThis.agentfoxMlOffObserver, \"http-on-opening-request\");",
    "  return JSON.stringify(globalThis.agentfoxMlOffSeen);",
    "})()",
  ]));
  const urls = new Set([...seen, ...requested]);
  const hosts = new Set();
  for (const spec of urls) {
    let url;
    try {
      url = new URL(spec);
    } catch {
      continue;
    }
    if (url.hostname === FIXTURE) {
      continue;
    }
    hosts.add(url.hostname);
    if (MODEL_HOST.test(url.hostname)) {
      failures.push("asked a model host: " + spec);
    } else if (ML_COLLECTION.test(url.pathname)) {
      failures.push("asked for ML Remote Settings data: " + spec);
    }
  }
  console.log("Requests: " + urls.size + "; hosts besides the test pages: " +
    ([...hosts].sort().join(", ") || "none"));
  await call("session.end").catch(() => {});
} catch (error) {
  console.error(stderr);
  throw error;
} finally {
  child.stdio[3].end();
  if (child.exitCode === null) {
    child.kill();
  }
  await exited;
  proxy.closeAllConnections();
  await new Promise(resolveClose => proxy.close(resolveClose));
  await rm(profile, { recursive: true, force: true });
}
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("ML-off smoke passed" + (headed ? " (headed)" : ""));
