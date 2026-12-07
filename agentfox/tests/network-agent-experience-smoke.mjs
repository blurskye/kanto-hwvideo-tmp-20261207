#!/usr/bin/env node

import assert from "node:assert/strict";
import {spawn} from "node:child_process";
import {createServer} from "node:http";
import {createServer as createNetServer} from "node:net";
import {chmodSync, existsSync, mkdtempSync, readFileSync, rmSync} from "node:fs";
import {tmpdir} from "node:os";
import {join} from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser && existsSync(browser), "usage: tests/network-agent-experience-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(agent), `agent does not exist: ${agent}`);

const observedBodies = new Map();
const fixture = createServer((request, response) => {
  const chunks = [];
  request.on("data", chunk => chunks.push(chunk));
  request.on("end", () => {
    const body = Buffer.concat(chunks);
    if (["/post", "/form", "/binary"].includes(request.url)) {
      observedBodies.set(request.url, body);
      if (request.url === "/binary") {
        response.writeHead(201, {"content-type": "application/octet-stream"});
        response.end(Buffer.from([9, 8, 7]));
      } else {
        response.writeHead(201, {"content-type": "text/plain"});
        response.end(`received:${body.toString()}`);
      }
      return;
    }
    response.writeHead(200, {"content-type": "text/html; charset=utf-8"});
    response.end("<!doctype html><title>Network agent experience</title>");
  });
});
await new Promise((resolve, reject) => {
  fixture.once("error", reject);
  fixture.listen(0, "127.0.0.1", resolve);
});
const origin = `http://127.0.0.1:${fixture.address().port}`;

async function freePort() {
  const server = createNetServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const {port} = server.address();
  await new Promise(resolve => server.close(resolve));
  return port;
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
    for (const child of children.trim().split(/\s+/).filter(Boolean).map(Number)) {
      if (!found.has(child)) {
        found.add(child);
        pending.push(child);
      }
    }
  }
  return [...found];
}

async function runCli(environment, args) {
  const child = spawn(agent, ["--session", "network-agent", ...args], {
    env: environment,
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", chunk => (stdout += chunk));
  child.stderr.on("data", chunk => (stderr += chunk));
  const code = await new Promise(resolve => child.once("close", resolve));
  assert.equal(code, 0, `${args.join(" ")}\n${stderr}`);
  return stdout.trim();
}

async function mcpCall(environment, tool, arguments_) {
  const child = spawn(agent, ["mcp"], {env: environment, stdio: ["pipe", "pipe", "pipe"]});
  let pending = "";
  let answer;
  let stderr = "";
  child.stdout.on("data", chunk => {
    pending += chunk;
    for (;;) {
      const newline = pending.indexOf("\n");
      if (newline < 0) break;
      const line = pending.slice(0, newline).trim();
      pending = pending.slice(newline + 1);
      if (!line) continue;
      const message = JSON.parse(line);
      if (message.id === 2) answer = message;
    }
  });
  child.stderr.on("data", chunk => (stderr += chunk));
  child.stdin.write(JSON.stringify({jsonrpc: "2.0", id: 1, method: "initialize", params: {protocolVersion: "2026-07-28", capabilities: {}, clientInfo: {name: "network-test", version: "1"}}}) + "\n");
  child.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}\n');
  child.stdin.write(JSON.stringify({jsonrpc: "2.0", id: 2, method: "tools/call", params: {name: tool, arguments: arguments_}}) + "\n");
  for (let index = 0; index < 500 && !answer; index++) {
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  child.stdin.end();
  const code = await new Promise(resolve => child.once("close", resolve));
  assert.equal(code, 0, stderr);
  assert(answer?.result && !answer.result.isError, JSON.stringify(answer));
  const content = answer.result.content[0].text;
  if (content.startsWith("{")) assert.deepEqual(answer.result.structuredContent, JSON.parse(content));
  else assert.match(content, /^AgentFox result \(\d+ bytes\); read structuredContent\.$/);
  return answer.result.structuredContent;
}

const state = mkdtempSync(join(tmpdir(), "agentfox-network-agent-"));
chmodSync(state, 0o700);
const port = await freePort();
const environment = {
  ...process.env,
  AGENTFOX_BACKEND: "native-bidi-v2",
  AGENTFOX_ENGINE_BROWSER: browser,
  AGENTFOX_ENGINE_RENDER_MODE: "native-headless",
  AGENTFOX_HOST: "127.0.0.1",
  AGENTFOX_PORT: String(port),
  AGENTFOX_STATE_DIR: state,
  AGENTFOX_PERSIST: "0",
};
const daemon = spawn(agent, ["daemon"], {env: environment, stdio: ["ignore", "pipe", "pipe"]});
let daemonLog = "";
daemon.stdout.on("data", chunk => (daemonLog += chunk));
daemon.stderr.on("data", chunk => (daemonLog += chunk));

try {
  const base = `http://127.0.0.1:${port}`;
  for (let index = 0; index < 600; index++) {
    if (daemon.exitCode !== null) throw new Error(daemonLog);
    try {
      if ((await fetch(`${base}/health`)).ok) break;
    } catch {}
    if (index === 599) throw new Error(`daemon startup timed out\n${daemonLog}`);
    await new Promise(resolve => setTimeout(resolve, 50));
  }

  assert.equal(await runCli(environment, ["open", origin]), origin);
  const started = JSON.parse(await runCli(environment, ["network", "start"]));
  assert.equal(started.captureBodies, true, JSON.stringify(started));

  const expression = `(async()=>{
    const json=await fetch('/post',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({agent:'body'})});
    const form=await fetch('/form',{method:'POST',body:new URLSearchParams({alpha:'one',beta:'two'})});
    const binary=await fetch('/binary',{method:'POST',headers:{'content-type':'application/octet-stream'},body:new Uint8Array([0,1,2,253,254,255])});
    return {json:await json.text(),form:await form.text(),binary:[...new Uint8Array(await binary.arrayBuffer())]};
  })()`;
  const evaluated = JSON.parse(await runCli(environment, ["--json", "eval", expression]));
  assert.deepEqual(evaluated.value, {json: 'received:{"agent":"body"}', form: "received:alpha=one&beta=two", binary: [9, 8, 7]});
  assert.equal(observedBodies.get("/post").toString(), '{"agent":"body"}');
  assert.equal(observedBodies.get("/form").toString(), "alpha=one&beta=two");
  assert.deepEqual([...observedBodies.get("/binary")], [0, 1, 2, 253, 254, 255]);

  const cliReport = JSON.parse(await runCli(environment, ["network", "list", "--filter-method", "POST", "--include-bodies", "--include-sensitive"]));
  assert.equal(cliReport.records.length, 3, JSON.stringify(cliReport));
  const record = (path, report = cliReport) => report.records.find(item => item.requestData.url.endsWith(path));
  assert.equal(record("/post").bodies.request, '{"agent":"body"}');
  assert.equal(record("/post").bodies.response, 'received:{"agent":"body"}');
  assert.equal(record("/form").bodies.request, "alpha=one&beta=two");
  assert.equal(record("/binary").bodies.request, "AAEC/f7/");
  assert.equal(record("/binary").bodies.response, "CQgH");
  assert.equal(record("/binary").bodyMetadata.request.encoding, "base64");
  assert.equal(cliReport.bodyCapture.requested, true);
  assert.equal(cliReport.bodyCapture.enabled, true);
  const requestId = record("/post").request;
  const cliGet = JSON.parse(await runCli(environment, ["network", "get", requestId, "--include-sensitive"]));
  assert.equal(cliGet.records[0].bodies.request, '{"agent":"body"}');

  for (const report of [
    await mcpCall(environment, "browser.state", {session: "network-agent", op: "network", action: "list", filter_method: "POST", include_bodies: true, include_sensitive: true}),
    await mcpCall(environment, "browser.command", {session: "network-agent", command: "network", payload: {action: "list", filter_method: "POST", include_bodies: true, include_sensitive: true}}),
  ]) {
    assert.equal(record("/post", report).bodies.request, '{"agent":"body"}', JSON.stringify(report));
    assert.equal(record("/form", report).bodies.request, "alpha=one&beta=two", JSON.stringify(report));
    assert.equal(record("/binary", report).bodies.request, "AAEC/f7/", JSON.stringify(report));
  }
  for (const report of [
    await mcpCall(environment, "browser.state", {session: "network-agent", op: "network", action: "get", request: requestId, include_sensitive: true}),
    await mcpCall(environment, "browser.command", {session: "network-agent", command: "network", payload: {action: "get", request: requestId, include_sensitive: true}}),
  ]) {
    assert.equal(report.records[0].bodies.request, '{"agent":"body"}', JSON.stringify(report));
  }

  const help = await runCli(environment, ["help", "network", "start"]);
  assert(help.includes("captures request and response bodies by default"), help);

  await runCli(environment, ["network", "stop"]);
  console.log(JSON.stringify({cli: true, mcpState: true, mcpCommand: true, bodies: {json: record("/post").bodies, form: record("/form").bodies, binary: record("/binary").bodies}}));
} finally {
  const childPids = descendants(daemon.pid);
  daemon.kill("SIGTERM");
  await new Promise(resolve => {
    const timer = setTimeout(() => {
      daemon.kill("SIGKILL");
      resolve();
    }, 20_000);
    daemon.once("close", () => {
      clearTimeout(timer);
      resolve();
    });
  });
  for (let index = 0; index < 200 && childPids.some(pid => existsSync(`/proc/${pid}`)); index++) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  assert(childPids.every(pid => !existsSync(`/proc/${pid}`)), `leaked browser processes: ${childPids}`);
  rmSync(state, {recursive: true, force: true});
  await new Promise(resolve => fixture.close(resolve));
}
