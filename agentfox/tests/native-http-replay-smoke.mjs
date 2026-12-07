#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { createServer as createNetServer } from "node:net";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser && existsSync(browser), "usage: native-http-replay-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(agent), `agentfox binary does not exist: ${agent}`);

const requests = [];
const fixture = createServer((request, response) => {
  const chunks = [];
  request.on("data", chunk => chunks.push(chunk));
  request.on("end", () => {
    const body = Buffer.concat(chunks);
    requests.push({ body, headers: request.headers, method: request.method, url: request.url });
    if (request.url?.startsWith("/echo")) {
      response.writeHead(200, { "content-type": "application/json", "x-response-secret": "secret-value" });
      response.end(JSON.stringify({ body: body.toString(), method: request.method, requestHeader: request.headers["x-client"] ?? null }));
    } else if (request.url === "/raw") {
      response.writeHead(200, { "content-type": "application/octet-stream" });
      response.end(Buffer.from([0, 255, 1, 2]));
    } else if (request.url === "/grpc") {
      response.writeHead(200, { "content-type": "application/grpc-web+proto" });
      response.end(Buffer.from([0, 0, 0, 0, 3, 8, 150, 1]));
    } else if (request.url === "/large") {
      response.writeHead(200, { "content-type": "application/octet-stream" });
      response.end(Buffer.alloc(64 * 1024, 7));
    } else {
      response.writeHead(200, { "content-type": "text/html; charset=utf-8", "set-cookie": "fixture=browser-context; SameSite=Lax" });
      response.end("<!doctype html><title>AgentFox HTTP replay</title>");
    }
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
  const port = server.address().port;
  await new Promise(resolve => server.close(resolve));
  return port;
}

const state = mkdtempSync(join(tmpdir(), "agentfox-http-replay-"));
const port = await freePort();
const daemon = spawn(agent, ["daemon"], {
  env: {
    ...process.env,
    AGENTFOX_BACKEND: "native-bidi-v2",
    AGENTFOX_ENGINE_BROWSER: browser,
    AGENTFOX_ENGINE_RENDER_MODE: "native-headless",
    AGENTFOX_HOST: "127.0.0.1",
    AGENTFOX_PERSIST: "0",
    AGENTFOX_PORT: String(port),
    AGENTFOX_STATE_DIR: state,
  },
  stdio: ["ignore", "pipe", "pipe"],
});
let logs = "";
daemon.stdout.on("data", chunk => (logs += chunk));
daemon.stderr.on("data", chunk => (logs += chunk));
const base = `http://127.0.0.1:${port}`;

async function command(command, payload = {}, expectedStatus = 200) {
  const response = await fetch(`${base}/command`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ session: "http-replay", command, payload }),
  });
  const value = await response.json();
  assert.equal(response.status, expectedStatus, JSON.stringify(value));
  return value;
}

async function waitFor(callback, label) {
  for (let attempt = 0; attempt < 400; attempt++) {
    const value = await callback();
    if (value) return value;
    await new Promise(resolve => setTimeout(resolve, 10));
  }
  throw new Error(`timed out waiting for ${label}`);
}

async function stop() {
  const children = new Set();
  const pending = [daemon.pid];
  while (pending.length) {
    const pid = pending.pop();
    let text = "";
    try { text = readFileSync(`/proc/${pid}/task/${pid}/children`, "utf8"); } catch {}
    for (const child of text.trim().split(/\s+/).filter(Boolean).map(Number)) {
      if (!children.has(child)) { children.add(child); pending.push(child); }
    }
  }
  daemon.kill("SIGTERM");
  const code = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => { daemon.kill("SIGKILL"); reject(new Error(logs)); }, 20_000);
    daemon.once("close", value => { clearTimeout(timer); resolve(value); });
  });
  assert.equal(code, 0, logs);
  for (let attempt = 0; attempt < 200 && [...children].some(pid => existsSync(`/proc/${pid}`)); attempt++) await new Promise(resolve => setTimeout(resolve, 25));
  assert([...children].every(pid => !existsSync(`/proc/${pid}`)), "browser descendant leaked");
}

try {
  await waitFor(async () => {
    if (daemon.exitCode !== null) throw new Error(logs);
    try { return (await fetch(`${base}/health`)).ok; } catch { return false; }
  }, "daemon health");
  await command("open", { url: origin });
  await command("network", { action: "start", capture_bodies: true, max_entries: 128 });

  const jsonRpcBody = { jsonrpc: "2.0", id: 1, method: "ping", params: { secret: "request-body" } };
  const sent = await command("network", {
    action: "http-send",
    url: `${origin}/echo?token=send-secret`,
    method: "POST",
    kind: "json-rpc",
    json: jsonRpcBody,
    headers: { "x-client": "agentfox" },
    include_sensitive: true,
    decode_response: true,
  });
  assert.equal(sent.success, true);
  assert.equal(sent.classification, "json-rpc");
  assert.equal(sent.synthetic, false);
  assert.equal(sent.provenance, "agentfox-http-send");
  const sentResponse = JSON.parse(sent.response.body.text);
  assert.equal(sentResponse.method, "POST");
  assert.equal(sentResponse.requestHeader, "agentfox");
  assert.deepEqual(JSON.parse(sentResponse.body), jsonRpcBody);

  const hidden = await command("network", { action: "http-send", url: `${origin}/echo?token=hidden-secret` });
  assert.equal(hidden.response.body.base64, "<redacted>");
  assert(hidden.response.headers.every(header => header.value === "<redacted>"));
  assert(!JSON.stringify(hidden).includes("hidden-secret"));

  const raw = await command("network", { action: "http-send", url: `${origin}/raw`, kind: "raw", include_sensitive: true });
  assert.deepEqual([...Buffer.from(raw.response.body.base64, "base64")], [0, 255, 1, 2]);

  const grpcRequest = Buffer.from([0, 0, 0, 0, 2, 8, 1]);
  const grpc = await command("network", {
    action: "http-send",
    url: `${origin}/grpc`,
    method: "POST",
    kind: "grpc-web",
    base64: grpcRequest.toString("base64"),
    include_sensitive: true,
  });
  assert.equal(grpc.classification, "grpc-web");
  assert.equal(grpc.grpcWebSemanticDecoding, false);
  assert.deepEqual([...Buffer.from(grpc.response.body.base64, "base64")], [0, 0, 0, 0, 3, 8, 150, 1]);
  const grpcSeen = requests.find(request => request.url === "/grpc");
  assert.deepEqual([...grpcSeen.body], [...grpcRequest]);
  assert.match(grpcSeen.headers["content-type"], /application\/grpc-web\+proto/);

  const bounded = await command("network", { action: "http-send", url: `${origin}/large`, kind: "raw", include_sensitive: true, max_response_bytes: 1024 });
  assert.equal(bounded.response.body.capturedBytes, 1024);
  assert.equal(bounded.response.body.truncated, true);

  const replayRecord = await waitFor(async () => {
    const journal = await command("network", { action: "list", include_sensitive: true, limit: 128 });
    return journal.records.find(record => record.requestData?.url?.includes("send-secret"));
  }, "request journal record");
  await command("network", { action: "get", request: replayRecord.request, include_bodies: true, include_sensitive: true });
  const beforeReplay = requests.filter(request => request.url?.includes("send-secret")).length;
  const replay = await command("network", {
    action: "http-replay",
    request: replayRecord.request,
    replay_body: true,
    replay_headers: true,
    include_sensitive: true,
    decode_response: true,
  });
  assert.equal(replay.replayedFrom, replayRecord.request);
  assert.equal(replay.provenance, "agentfox-http-replay");
  assert.equal(replay.synthetic, false);
  await waitFor(() => requests.filter(request => request.url?.includes("send-secret")).length > beforeReplay, "replayed request");
  const replayed = requests.filter(request => request.url?.includes("send-secret")).at(-1);
  assert.equal(replayed.method, "POST");
  assert.deepEqual(JSON.parse(replayed.body.toString()), jsonRpcBody);

  const shape = await command("network", {
    action: "shape", mode: "start", latency_ms: 60, jitter_ms: 0,
    throughput_bytes_per_second: 16 * 1024, loss_percent: 0, seed: 7,
  });
  assert.equal(shape.active, true);
  assert.equal(shape.packetLevel, false);
  assert.equal(shape.appliesTo.pageTraffic, false);
  const shaped = await command("network", { action: "http-send", url: `${origin}/large`, kind: "raw", include_sensitive: true, max_response_bytes: 8192 });
  assert.equal(shaped.shaping.active, true);
  assert(shaped.response.durationMs >= 500, JSON.stringify(shaped));
  await command("network", { action: "shape", mode: "stop" });
  const requestsBeforeLoss = requests.length;
  await command("network", { action: "shape", mode: "start", loss_percent: 100, seed: 9 });
  const lost = await command("network", { action: "http-send", url: `${origin}/echo?loss=deterministic` });
  assert.equal(lost.success, false);
  assert.equal(lost.response.fetchError.name, "AgentFoxDeterministicLoss");
  assert.equal(requests.length, requestsBeforeLoss);
  await command("network", { action: "shape", mode: "stop" });
  await command("network", { action: "packet-shape" }, 400);
  await command("network", { action: "http-send", url: "file:///etc/passwd" }, 400);
  await command("network", { action: "http-send", url: `${origin}/echo`, body: "x", base64: "eA==" }, 400);
  await command("network", { action: "stop" });
  console.log(JSON.stringify({ browserContextHTTP: true, channelShaping: true, grpcWebRaw: true, replay: true, responseBounds: true, sensitiveRedaction: true }));
} finally {
  if (daemon.exitCode === null) await stop();
  rmSync(state, { force: true, recursive: true });
  await new Promise(resolve => fixture.close(resolve));
}
