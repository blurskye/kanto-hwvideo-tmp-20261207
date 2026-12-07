#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:net";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser, "usage: tests/websocket-transport-smoke.mjs /path/to/agentfox-engine/agentfox");

async function freePort() {
  const server = createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const port = server.address().port;
  await new Promise(resolve => server.close(resolve));
  return port;
}

function run(env, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(agent, args, { env, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", chunk => { stdout += chunk; });
    child.stderr.on("data", chunk => { stderr += chunk; });
    child.once("error", reject);
    child.once("exit", code => {
      if (code !== 0) reject(new Error(`${args.join(" ")} failed (${code}): ${stderr || stdout}`));
      else resolve(stdout);
    });
  });
}

function websocketCommand(endpoint, command) {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(endpoint);
    const timer = setTimeout(() => {
      socket.close();
      reject(new Error("external BiDi WebSocket command timed out"));
    }, 5_000);
    socket.onerror = () => {
      clearTimeout(timer);
      reject(new Error("external BiDi WebSocket connection failed"));
    };
    socket.onopen = () => socket.send(JSON.stringify(command));
    socket.onmessage = event => {
      const packet = JSON.parse(event.data);
      if (packet.id !== command.id) return;
      clearTimeout(timer);
      socket.close();
      resolve(packet);
    };
  });
}

const state = mkdtempSync(join(tmpdir(), "agentfox-websocket-smoke-"));
const daemonPort = await freePort();
const bidiPort = await freePort();
const env = {
  ...process.env,
  AGENTFOX_BACKEND: "native-bidi-v2",
  AGENTFOX_BUILD_ID: "websocket-transport-smoke",
  AGENTFOX_ENGINE_BROWSER: browser,
  AGENTFOX_HOST: "127.0.0.1",
  AGENTFOX_PORT: String(daemonPort),
  AGENTFOX_STATE_DIR: state,
};
const daemon = spawn(agent, ["daemon"], { env, stdio: ["ignore", "pipe", "pipe"] });

try {
  for (let attempt = 0; attempt < 100; attempt++) {
    try {
      const health = await fetch(`http://127.0.0.1:${daemonPort}/health`);
      if (health.ok) break;
    } catch {}
    if (attempt === 99) throw new Error("AgentFox daemon did not become ready");
    await new Promise(resolve => setTimeout(resolve, 25));
  }

  const opened = JSON.parse(await run(env, [
    "--json", "--session", "websocket-smoke",
    "--engine-transport", "websocket", "--bidi-port", String(bidiPort),
    "open", "about:blank",
  ]));
  assert.equal(opened.success, true);

  const title = JSON.parse(await run(env, ["--json", "--session", "websocket-smoke", "get", "title"]));
  assert.equal(title.success, true);

  const info = JSON.parse(await run(env, ["--json", "--session", "websocket-smoke", "session", "info"]));
  const diagnostics = info.session.diagnostics;
  assert.equal(diagnostics.engineTransport, "websocket");
  assert.equal(diagnostics.pipe, false);
  assert.equal(diagnostics.bidiEndpoint, `ws://127.0.0.1:${bidiPort}/session`);
  assert(diagnostics.tcpListeners >= 1);

  const status = await websocketCommand(diagnostics.bidiEndpoint, {
    id: 7,
    method: "session.status",
    params: {},
  });
  assert.equal(status.type, "success");
  assert.equal(status.result.ready, false, "AgentFox must retain the active WebDriver session");

  console.log(JSON.stringify({
    agentfoxControl: true,
    externalWebSocket: true,
    host: "127.0.0.1",
    pipeDefaultCoveredElsewhere: true,
    port: bidiPort,
  }));
} finally {
  await run(env, ["close", "--all"]).catch(() => {});
  if (daemon.exitCode === null) {
    daemon.kill("SIGKILL");
    await new Promise(resolve => daemon.once("exit", resolve));
  }
  rmSync(state, { recursive: true, force: true });
}
