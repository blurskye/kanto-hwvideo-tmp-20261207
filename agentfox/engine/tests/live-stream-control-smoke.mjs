import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2];
assert(browser);
let wsConnections = 0;
const clientFrames = [];
let sseConnections = 0;
let sseResponse;
const sockets = new Set();
const server = createServer((request, response) => {
  if (request.url === "/events") {
    sseConnections++;
    sseResponse = response;
    response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store" });
    response.write("retry: 777\nid: remote-1\nevent: remote\ndata: remote-sse\n\n");
    return;
  }
  response.writeHead(200, { "content-type": "text/html" });
  response.end(`<!doctype html><script>
    window.wsMessages=[];window.sseMessages=[];
    window.startStreams=()=>{
      ws=new WebSocket(location.origin.replace('http','ws')+'/socket');
      ws.binaryType='arraybuffer';
      ws.onmessage=e=>wsMessages.push(typeof e.data==='string'?{kind:'text',data:e.data,trusted:e.isTrusted}:{kind:'binary',data:Array.from(new Uint8Array(e.data)),trusted:e.isTrusted});
      es=new EventSource('/events');
      es.addEventListener('remote',e=>sseMessages.push({event:e.type,data:e.data,id:e.lastEventId,trusted:e.isTrusted}));
      es.addEventListener('agentfox',e=>sseMessages.push({event:e.type,data:e.data,id:e.lastEventId,trusted:e.isTrusted}));
      return true;
    };
  </script>`);
});
server.on("upgrade", (request, socket) => {
  sockets.add(socket);
  wsConnections++;
  const accept = createHash("sha1").update(request.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64");
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
  let pending = Buffer.alloc(0);
  socket.on("data", chunk => {
    pending = Buffer.concat([pending, chunk]);
    while (pending.length >= 2) {
      let length = pending[1] & 127, offset = 2;
      if (length === 126) { if (pending.length < 4) return; length = pending.readUInt16BE(2); offset = 4; }
      if (length === 127) throw new Error("unexpected large frame");
      const masked = Boolean(pending[1] & 128);
      if (pending.length < offset + (masked ? 4 : 0) + length) return;
      const mask = masked ? pending.subarray(offset, offset + 4) : null;
      offset += masked ? 4 : 0;
      const payload = Buffer.from(pending.subarray(offset, offset + length));
      if (mask) for (let i = 0; i < payload.length; i++) payload[i] ^= mask[i % 4];
      clientFrames.push({ opcode: pending[0] & 15, payload });
      pending = pending.subarray(offset + length);
    }
  });
  setTimeout(() => socket.write(Buffer.concat([Buffer.from([0x81, 9]), Buffer.from("remote-ws")])), 20);
});
await new Promise((resolve, reject) => { server.once("error", reject); server.listen(0, "127.0.0.1", resolve); });
const origin = `http://127.0.0.1:${server.address().port}`;
const profile = await mkdtemp(join(tmpdir(), "agentfox-stream-v2-"));
const child = spawn(browser, ["--no-remote", "--headless", "--profile", profile, "--webdriver-bidi-pipe", "about:blank"], {
  env: { ...process.env, MOZ_CRASHREPORTER_DISABLE: "1" },
  stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"],
});
let pending = Buffer.alloc(0), id = 0, stderr = "";
const waiters = new Map(), events = [];
child.stderr.on("data", chunk => stderr += chunk);
child.stdio[4].on("data", chunk => {
  pending = Buffer.concat([pending, chunk]);
  for (;;) {
    const nul = pending.indexOf(0); if (nul < 0) break;
    const packet = JSON.parse(pending.subarray(0, nul)); pending = pending.subarray(nul + 1);
    if (packet.id && waiters.has(packet.id)) {
      const [resolve, reject, timer] = waiters.get(packet.id); waiters.delete(packet.id); clearTimeout(timer);
      packet.type === "error" ? reject(Error(JSON.stringify(packet))) : resolve(packet.result);
    } else if (packet.method) events.push(packet);
  }
});
function call(method, params = {}) {
  const requestId = ++id;
  child.stdio[3].write(JSON.stringify({ id: requestId, method, params }) + "\0");
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error(`timeout ${method}: ${stderr}`)), 20000);
    waiters.set(requestId, [resolve, reject, timer]);
  });
}
async function waitFor(predicate, label) {
  for (let i = 0; i < 400; i++) { const found = await predicate(); if (found) return found; await new Promise(resolve => setTimeout(resolve, 10)); }
  throw Error(`timeout ${label}: ${JSON.stringify(events)} ${stderr}`);
}
try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const context = (await call("browsingContext.getTree")).contexts[0].context;
  await call("session.subscribe", { events: ["agentfox:browser.webSocketEvent", "agentfox:browser.eventSourceEvent"], contexts: [context] });
  await call("browsingContext.navigate", { context, url: origin, wait: "complete" });
  await call("script.evaluate", { target: { context }, expression: "startStreams()", awaitPromise: false, resultOwnership: "none" });
  const opened = await waitFor(() => events.find(packet => packet.method === "agentfox:browser.webSocketEvent" && packet.params.event === "opened"), "websocket opened");
  const remoteWs = await waitFor(() => events.find(packet => packet.method === "agentfox:browser.webSocketEvent" && packet.params.event === "frame-received"), "websocket frame");
  const remoteSse = await waitFor(() => events.find(packet => packet.method === "agentfox:browser.eventSourceEvent" && packet.params.event === "message"), "sse message");
  assert.match(opened.params.socket, /^ws-/);
  assert.equal(remoteWs.params.frame.payload, "remote-ws");
  assert.equal(remoteWs.params.provenance, "remote-server");
  assert.equal(remoteSse.params.message.data, "remote-sse");
  assert.equal(remoteSse.params.provenance, "remote-server");
  await call("agentfox:browser.webSocketControl", { context, socket: opened.params.socket, action: "send", text: "same-socket" });
  await call("agentfox:browser.webSocketControl", { context, socket: opened.params.socket, action: "send", base64: Buffer.from([1, 2, 3]).toString("base64") });
  await waitFor(() => clientFrames.length >= 2, "client frames");
  assert.equal(clientFrames[0].opcode, 1); assert.equal(clientFrames[0].payload.toString(), "same-socket");
  assert.equal(clientFrames[1].opcode, 2); assert.deepEqual([...clientFrames[1].payload], [1, 2, 3]);
  const injectedWs = await call("agentfox:browser.webSocketControl", { context, socket: opened.params.socket, action: "inject", text: "synthetic-ws" });
  assert.equal(injectedWs.synthetic, true);
  const sseChannel = remoteSse.params.channel, sseSource = remoteSse.params.source;
  assert.match(sseSource, /^es-/);
  const injectedSse = await call("agentfox:browser.eventSourceInject", { context, source: sseSource, event: "agentfox", id: "synthetic-1", data: "synthetic-sse" });
  assert.equal(injectedSse.synthetic, true);
  const page = await waitFor(async () => {
    const result = await call("script.evaluate", { target: { context }, expression: "JSON.stringify({wsMessages,sseMessages})", awaitPromise: true, resultOwnership: "none" });
    const value = JSON.parse(result.result?.value || "{}");
    return value.wsMessages?.some(entry => entry.data === "synthetic-ws") && value.sseMessages?.some(entry => entry.data === "synthetic-sse") ? value : null;
  }, "page injection");
  assert(page.wsMessages.find(entry => entry.data === "synthetic-ws").trusted);
  assert(page.sseMessages.find(entry => entry.data === "synthetic-sse").trusted);
  const wsInjectedEvent = await waitFor(() => events.find(packet => packet.method === "agentfox:browser.webSocketEvent" && packet.params.event === "injected"), "ws injected provenance");
  const sseInjectedEvent = await waitFor(() => events.find(packet => packet.method === "agentfox:browser.eventSourceEvent" && packet.params.event === "injected"), "sse injected provenance");
  assert.equal(wsInjectedEvent.params.provenance, "agentfox-injected");
  assert.equal(sseInjectedEvent.params.provenance, "agentfox-injected");
  assert.equal(wsConnections, 1); assert.equal(sseConnections, 1);
  await call("browsingContext.navigate", { context, url: `${origin}/next`, wait: "complete" });
  await assert.rejects(call("agentfox:browser.webSocketControl", { context, socket: opened.params.socket, action: "send", text: "stale" }));
  await assert.rejects(call("agentfox:browser.eventSourceInject", { context, source: sseSource, event: "agentfox", data: "stale" }));
  console.log(JSON.stringify({ binary: true, eventSourceInjection: true, navigationSafe: true, sameConnection: true, syntheticProvenance: true, webSocketInjection: true }));
} finally {
  sseResponse?.end(); for (const socket of sockets) socket.destroy();
  child.kill("SIGTERM"); if (child.exitCode === null) await new Promise(resolve => child.once("close", resolve));
  await rm(profile, { recursive: true, force: true }); await new Promise(resolve => server.close(resolve));
}
