#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createNetServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser && existsSync(browser), "usage: native-stream-control-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(agent), `agentfox binary does not exist: ${agent}`);

let eventResponse;
let eventSourceConnections = 0;
let webSocketConnections = 0;
const clientFrames = [];
const sockets = new Set();
const fixture = createServer((request, response) => {
  if (request.url === "/events") {
    eventSourceConnections++;
    eventResponse = response;
    response.writeHead(200, { "cache-control": "no-store", "content-type": "text/event-stream" });
    response.write("retry: 321\nid: remote-event\nevent: remote\ndata: remote-sse\n\n");
    return;
  }
  response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
  response.end(`<!doctype html><script>
    window.socketMessages=[];window.eventMessages=[];
    window.startStreams=()=>{
      window.socket=new WebSocket(location.origin.replace('http','ws')+'/socket');
      socket.binaryType='arraybuffer';
      socket.onmessage=event=>socketMessages.push(typeof event.data==='string'?{kind:'text',data:event.data,trusted:event.isTrusted}:{kind:'binary',data:Array.from(new Uint8Array(event.data)),trusted:event.isTrusted});
      window.source=new EventSource('/events');
      for(const name of ['remote','agentfox'])source.addEventListener(name,event=>eventMessages.push({event:event.type,data:event.data,id:event.lastEventId,trusted:event.isTrusted}));
      return true;
    };
  </script>`);
});
fixture.on("upgrade", (request, socket) => {
  sockets.add(socket);
  webSocketConnections++;
  const accept = createHash("sha1")
    .update(request.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
    .digest("base64");
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
  let pending = Buffer.alloc(0);
  socket.on("data", chunk => {
    pending = Buffer.concat([pending, chunk]);
    while (pending.length >= 2) {
      let length = pending[1] & 127;
      let offset = 2;
      if (length === 126) {
        if (pending.length < 4) return;
        length = pending.readUInt16BE(2);
        offset = 4;
      }
      if (length === 127) throw new Error("unexpected large WebSocket frame");
      const masked = Boolean(pending[1] & 128);
      if (pending.length < offset + (masked ? 4 : 0) + length) return;
      const mask = masked ? pending.subarray(offset, offset + 4) : null;
      offset += masked ? 4 : 0;
      const payload = Buffer.from(pending.subarray(offset, offset + length));
      if (mask) for (let index = 0; index < payload.length; index++) payload[index] ^= mask[index % 4];
      clientFrames.push({ opcode: pending[0] & 15, payload });
      pending = pending.subarray(offset + length);
    }
  });
  setTimeout(() => {
    const payload = Buffer.from("remote-ws");
    socket.write(Buffer.concat([Buffer.from([0x81, payload.length]), payload]));
  }, 20);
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

const state = mkdtempSync(join(tmpdir(), "agentfox-stream-control-"));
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
    body: JSON.stringify({ session: "stream-control", command, payload }),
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
  for (let attempt = 0; attempt < 200 && [...children].some(pid => existsSync(`/proc/${pid}`)); attempt++) {
    await new Promise(resolve => setTimeout(resolve, 25));
  }
  assert([...children].every(pid => !existsSync(`/proc/${pid}`)), "browser descendant leaked");
}

try {
  await waitFor(async () => {
    if (daemon.exitCode !== null) throw new Error(logs);
    try { return (await fetch(`${base}/health`)).ok; } catch { return false; }
  }, "daemon health");
  await command("open", { url: origin });
  await command("network", { action: "start", max_entries: 128 });
  await command("eval", { expression: "startStreams()" });
  const streams = await waitFor(async () => {
    const value = await command("network", { action: "list", include_sensitive: true, stream_limit: 128 });
    const opened = value.streams.records.find(record => record.kind === "websocket" && record.event === "opened");
    const remoteFrame = value.streams.records.find(record => record.kind === "websocket" && record.event === "frame-received");
    const remoteEvent = value.streams.records.find(record => record.kind === "server-sent-event" && record.event === "message");
    return opened && remoteFrame && remoteEvent ? { opened, remoteEvent, remoteFrame } : null;
  }, "native stream records");
  assert.match(streams.opened.socket, /^ws-/);
  assert.match(streams.remoteEvent.source, /^es-/);
  assert.equal(streams.remoteFrame.frame.payload, "remote-ws");
  assert.equal(streams.remoteFrame.provenance, "remote-server");
  assert.equal(streams.remoteEvent.message.data, "remote-sse");
  assert.equal(streams.remoteEvent.message.event, "remote");
  assert.equal(streams.remoteEvent.message.id, "remote-event");
  assert.equal(streams.remoteEvent.message.retry, 500);
  await command("network", { action: "websocket-send", socket: streams.opened.socket, text: "same-socket" });
  await command("network", { action: "websocket-send", socket: streams.opened.socket, base64: Buffer.from([1, 2, 3]).toString("base64") });
  await waitFor(() => clientFrames.length >= 2, "outbound WebSocket frames");
  assert.equal(clientFrames[0].opcode, 1);
  assert.equal(clientFrames[0].payload.toString(), "same-socket");
  assert.equal(clientFrames[1].opcode, 2);
  assert.deepEqual([...clientFrames[1].payload], [1, 2, 3]);
  const webSocketInjection = await command("network", { action: "websocket-inject", socket: streams.opened.socket, text: "synthetic-ws" });
  const eventSourceInjection = await command("network", { action: "eventsource-inject", source: streams.remoteEvent.source, event: "agentfox", id: "synthetic-event", data: "synthetic-sse" });
  assert.equal(webSocketInjection.synthetic, true);
  assert.equal(eventSourceInjection.synthetic, true);
  const page = await waitFor(async () => {
    const value = (await command("eval", { expression: "({socketMessages,eventMessages})" })).value;
    return value.socketMessages.some(entry => entry.data === "synthetic-ws") && value.eventMessages.some(entry => entry.data === "synthetic-sse") ? value : null;
  }, "page-side injected events");
  assert(page.socketMessages.find(entry => entry.data === "synthetic-ws").trusted);
  assert(page.eventMessages.find(entry => entry.data === "synthetic-sse").trusted);
  const classified = await command("network", { action: "list", include_sensitive: true, stream_limit: 128 });
  assert(classified.streams.records.some(record => record.event === "injected" && record.kind === "websocket" && record.synthetic && record.provenance === "agentfox-injected"));
  assert(classified.streams.records.some(record => record.event === "injected" && record.kind === "server-sent-event" && record.synthetic && record.provenance === "agentfox-injected"));
  const status = await command("network", { action: "status" });
  assert(status.streams.eventSource.bytes > 0);
  assert(status.streams.eventSource.bytes < status.bytes, "SSE bytes must not reuse whole-journal accounting");
  assert.equal(status.streams.eventSource.dropped, 0);
  assert(classified.streams.bytes < classified.journal.bytes, "stream bytes must exclude ordinary HTTP journal records");
  const redacted = await command("network", { action: "list", stream_limit: 128 });
  assert(!JSON.stringify(redacted).includes("remote-ws"));
  assert(!JSON.stringify(redacted).includes("remote-sse"));
  assert.equal(webSocketConnections, 1);
  assert.equal(eventSourceConnections, 1);
  await command("navigate", { url: `${origin}/next` });
  await command("network", { action: "websocket-send", socket: streams.opened.socket, text: "stale" }, 400);
  await command("network", { action: "eventsource-inject", source: streams.remoteEvent.source, data: "stale" }, 400);
  await command("network", { action: "stop" });
  console.log(JSON.stringify({ binary: true, eventSourceInjection: true, navigationSafe: true, sameConnection: true, syntheticProvenance: true, webSocketInjection: true }));
} finally {
  eventResponse?.end();
  for (const socket of sockets) socket.destroy();
  if (daemon.exitCode === null) await stop();
  rmSync(state, { force: true, recursive: true });
  await new Promise(resolve => fixture.close(resolve));
}
