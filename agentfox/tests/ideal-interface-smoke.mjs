#!/usr/bin/env node

import assert from "node:assert/strict";
import { execFile as execFileCallback, spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const execFile = promisify(execFileCallback);
const agent = process.env.AGENTFOX_BIN ?? join(process.cwd(), "target/debug/agentfox");
const engine = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
assert(engine, "usage: tests/ideal-interface-smoke.mjs /path/to/agentfox-engine/agentfox");

const fixture = createServer((request, response) => {
  if (request.url === "/api.json") {
    response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
    response.end(JSON.stringify({ ok: true, items: [1, 2], source: "agentfox" }));
    return;
  }
  if (request.url === "/boot.json") {
    response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
    response.end('{"boot":true}');
    return;
  }
  if (request.url === "/frame") {
    response.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" });
    response.end(`<!doctype html><label for=frame-code>Frame code</label><input id=frame-code><button onclick="document.body.dataset.frameClicked='yes'">Frame action</button>`);
    return;
  }
  response.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" });
  response.end(`<!doctype html><title>Ideal interface</title>
    <label for=email>Email address</label><input id=email data-testid=email-field>
    <button data-testid=save-button onclick="document.body.dataset.saved='yes'">Save profile</button>
    <button>Duplicate</button><button>Duplicate</button>
    <iframe src=/frame></iframe>
    <script>fetch('/boot.json').then(r=>r.json()).then(value=>window.boot=value);</script>`);
});
await new Promise((resolve, reject) => {
  fixture.once("error", reject);
  fixture.listen(0, "127.0.0.1", resolve);
});
const origin = `http://127.0.0.1:${fixture.address().port}`;

const reserve = createServer();
await new Promise((resolve, reject) => {
  reserve.once("error", reject);
  reserve.listen(0, "127.0.0.1", resolve);
});
const port = reserve.address().port;
await new Promise(resolve => reserve.close(resolve));
const state = mkdtempSync(join(tmpdir(), "agentfox-ideal-interface-"));
const env = {
  ...process.env,
  AGENTFOX_BACKEND: "native-bidi-v2",
  AGENTFOX_BUILD_ID: "ideal-interface-smoke",
  AGENTFOX_ENGINE_BROWSER: engine,
  AGENTFOX_HOST: "127.0.0.1",
  AGENTFOX_PORT: String(port),
  AGENTFOX_STATE_DIR: state,
};
const daemon = spawn(agent, ["daemon"], { env, stdio: ["ignore", "ignore", "pipe"] });
let daemonError = "";
daemon.stderr.setEncoding("utf8");
daemon.stderr.on("data", chunk => daemonError += chunk);
const base = `http://127.0.0.1:${port}`;
for (let attempt = 0; attempt < 150; attempt++) {
  try {
    const health = await fetch(`${base}/health`).then(response => response.json());
    if (health.surfaceGeneration === "native-contract-v3") break;
  } catch {}
  if (attempt === 149) throw new Error(`daemon did not start: ${daemonError}`);
  await new Promise(resolve => setTimeout(resolve, 50));
}

async function cli(args) {
  const { stdout } = await execFile(agent, ["--json", ...args], { env, encoding: "utf8", timeout: 90_000 });
  return JSON.parse(stdout);
}

async function http(session, command, payload) {
  const response = await fetch(`${base}/sessions/${session}/commands/${command}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(payload),
  });
  const value = await response.json();
  if (!response.ok) throw new Error(JSON.stringify(value));
  return value;
}

async function mcp(tool, arguments_, expectError = false) {
  const child = spawn(agent, ["mcp"], { env, stdio: ["pipe", "pipe", "pipe"] });
  let buffered = "", answer, stderr = "";
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", chunk => {
    buffered += chunk;
    for (;;) {
      const end = buffered.indexOf("\n");
      if (end < 0) break;
      const line = buffered.slice(0, end).trim();
      buffered = buffered.slice(end + 1);
      if (!line) continue;
      const value = JSON.parse(line);
      if (value.id === 2) answer = value;
    }
  });
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", chunk => stderr += chunk);
  child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2026-07-28", capabilities: {}, clientInfo: { name: "ideal-interface-smoke", version: "1" } } }) + "\n");
  child.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}\n');
  child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: tool, arguments: arguments_ } }) + "\n");
  for (let attempt = 0; attempt < 900 && !answer; attempt++) await new Promise(resolve => setTimeout(resolve, 20));
  child.stdin.end();
  const code = await new Promise(resolve => child.once("close", resolve));
  assert.equal(code, 0, stderr);
  assert(answer?.result, `${JSON.stringify(answer)} ${stderr}`);
  assert.equal(Boolean(answer.result.isError), expectError, JSON.stringify(answer));
  return answer.result.structuredContent;
}

try {
  const opened = await cli([
    "--session", "ideal", "open", origin,
    "--observe", "network,console,errors",
    "--return-snapshot", "interactive",
  ]);
  assert.equal(opened.session, "ideal");
  assert.equal(opened.observers.network.recording, true, JSON.stringify(opened));
  assert.equal(opened.observers.console.recording, true);
  assert.equal(opened.observation.title, "Ideal interface");
  assert(opened.observation.elements.some(element => element.label === "Email address" && element.testId === "email-field"));

  const network = await cli(["--session", "ideal", "network", "list", "--filter-url", "/boot.json"]);
  assert(network.records.some(record => record.requestData?.url === `${origin}/boot.json`), JSON.stringify(network));

  const filled = await mcp("browser.act", {
    session: "ideal",
    action: "fill",
    target: { label: "Email address" },
    text: "fox@example.com",
  });
  assert.equal(filled.value, "fox@example.com");
  assert.equal(filled.matchedContext, opened.observation.context);

  const clicked = await mcp("browser.act", {
    session: "ideal",
    action: "click",
    target: { testId: "save-button" },
  });
  assert.equal(clicked.success, true);
  assert.equal((await cli(["--session", "ideal", "eval", "document.body.dataset.saved"])).value, "yes");

  const frame = await mcp("browser.act", {
    session: "ideal",
    action: "click",
    target: { role: "button", name: "Frame action", exact: true },
  });
  assert(frame.matchedContext && frame.matchedContext !== opened.observation.context, JSON.stringify(frame));
  await http("ideal", "frame", { target: frame.matchedContext });
  const frameState = await http("ideal", "eval", { expression: "document.body.dataset.frameClicked" });
  await http("ideal", "frame", { target: "top" });
  assert.equal(frame.success, true);
  assert.equal(frameState.value, "yes");

  const capability = await mcp("browser.state", { op: "capabilities", topic: "open" });
  assert.equal(capability.surfaceGeneration, "native-contract-v3");
  assert.match(capability.help, /--observe/);
  const fullSkill = await mcp("browser.state", { op: "skill", action: "full" });
  assert.equal(fullSkill.section, "full");
  assert.match(fullSkill.text, /native-contract-v3/);

  const ambiguous = await mcp("browser.act", {
    session: "ideal",
    action: "click",
    target: { role: "button", name: "Duplicate", exact: true },
  }, true);
  assert.equal(ambiguous.error.code, "target_ambiguous");
  assert.equal(ambiguous.error.details.candidates.length, 2);

  const apiOpen = await http("api", "open", { url: `${origin}/api.json` });
  assert.equal(apiOpen.session, "api");
  const content = await http("api", "get", { kind: "content" });
  assert.equal(content.format, "json");
  assert.deepEqual(content.value, { ok: true, items: [1, 2], source: "agentfox" });
  const htmlFallback = await http("api", "get", { kind: "html", selector: "body" });
  assert.equal(htmlFallback.format, "json");
  assert.deepEqual(htmlFallback.value, content.value);
  assert.match(htmlFallback.warning, /not HTML; returned normalized json content/);

  const directFind = await http("ideal", "find", {
    kind: "label",
    query: "Email address",
    action: "fill",
    value: "http@example.com",
    all_frames: true,
    exact: true,
  });
  assert.equal(directFind.value, "http@example.com");

  const explicitProfile = join(state, "explicit-profile");
  await cli(["--session", "account-session", "--account", "work", "open", origin]);
  await cli(["--session", "profile-session", "--profile", explicitProfile, "open", origin]);
  const activeIdentities = await cli(["identity", "list", "--active"]);
  assert(activeIdentities.identities.some(identity => identity.kind === "session" && identity.name === "ideal"));
  assert(activeIdentities.identities.some(identity => identity.kind === "account" && identity.name === "work"));
  assert(activeIdentities.identities.some(identity => identity.kind === "profile" && identity.profile === explicitProfile));
  await cli(["--session", "account-session", "close"]);
  await cli(["--session", "profile-session", "close"]);
  const inactiveIdentities = await cli(["identity", "list", "--inactive"]);
  assert(inactiveIdentities.identities.some(identity => identity.kind === "account" && identity.name === "work"));
  assert(inactiveIdentities.identities.some(identity => identity.kind === "profile" && identity.profile === explicitProfile));

  console.log(JSON.stringify({
    ambiguity: true,
    atomicOpen: true,
    capabilities: true,
    cli: true,
    firstNavigationNetwork: true,
    frames: true,
    http: true,
    identities: true,
    jsonContent: true,
    mcp: true,
    semanticTargets: true,
    skillFull: true,
  }));
} finally {
  for (const session of ["ideal", "api", "account-session", "profile-session"]) {
    try { await fetch(`${base}/sessions/${session}`, { method: "DELETE" }); } catch {}
  }
  if (daemon.exitCode === null) daemon.kill("SIGTERM");
  await Promise.race([
    new Promise(resolve => daemon.once("exit", resolve)),
    new Promise(resolve => setTimeout(resolve, 5_000)),
  ]);
  fixture.close();
  rmSync(state, { recursive: true, force: true });
  if (daemonError) console.error(daemonError);
}
