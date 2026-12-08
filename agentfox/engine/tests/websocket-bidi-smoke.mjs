import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2];
if (!browser) {
  throw new Error("usage: node websocket-bidi-smoke.mjs /path/to/agentfox-engine/agentfox");
}

const profile = await mkdtemp(join(tmpdir(), "agentfox-websocket-"));
const child = spawn(
  browser,
  ["--no-remote", "--headless", "--profile", profile, "--remote-debugging-port", "0", "about:blank"],
  { env: { ...process.env, MOZ_CRASHREPORTER_DISABLE: "1" }, stdio: ["ignore", "ignore", "pipe"] }
);

let stderr = "";
try {
  child.stderr.setEncoding("utf8");
  const endpoint = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`endpoint timeout\n${stderr}`)), 120_000);
    child.stderr.on("data", chunk => {
      stderr += chunk;
      const match = stderr.match(/WebDriver BiDi listening on (ws:\/\/\S+)/);
      if (match) {
        clearTimeout(timer);
        resolve(`${match[1].replace(/\/$/, "")}/session`);
      }
    });
    child.once("exit", code => {
      clearTimeout(timer);
      reject(new Error(`Firefox exited ${code}\n${stderr}`));
    });
  });

  const socket = new WebSocket(endpoint);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
  });
  let id = 0;
  const call = (method, params) => new Promise((resolve, reject) => {
    const request = ++id;
    const timer = setTimeout(() => reject(new Error(method + " timeout")), 30_000);
    socket.onmessage = event => {
      const value = JSON.parse(event.data);
      if (value.id === request) {
        clearTimeout(timer);
        resolve(value);
      }
    };
    socket.send(JSON.stringify({ id: request, method, params }));
  });
  const packet = await call("session.new", { capabilities: {} });
  assert.equal(packet.type, "success", JSON.stringify(packet));
  const tree = await call("browsingContext.getTree", {});
  assert.equal(tree.type, "success", JSON.stringify(tree));
  for (const device of ["mouse", "touchpad"]) {
    const result = await call("input.performActions", {
      context: tree.result.contexts[0].context,
      actions: [{ type: "wheel", id: "wheel", actions: [{
        type: "scroll", x: 20, y: 25, deltaX: 0, deltaY: 1, "agentfox:device": device,
      }] }],
    });
    assert.equal(result.error, "invalid argument", JSON.stringify(result));
  }
  socket.close();
  console.log(JSON.stringify({ endpoint, session: packet.result.sessionId }));
} finally {
  if (child.exitCode === null) {
    child.kill("SIGTERM");
    await new Promise(resolve => child.once("exit", resolve));
  }
  await rm(profile, { recursive: true, force: true });
}
