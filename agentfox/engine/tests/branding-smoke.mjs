import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

assert(process.argv[2], "usage: node branding-smoke.mjs /path/to/agentfox-engine/agentfox");
const engine = resolve(process.argv[2]);
const profile = await mkdtemp(join(tmpdir(), "agentfox-branding-"));
const args = ["--headless", "--no-remote", "--profile", profile];
const options = { encoding: "utf8", timeout: 30_000 };
const expectedUA = "Mozilla/5.0 (X11; Linux x86_64; rv:152.0) Gecko/20100101 Firefox/152.0";
let headerUA;
const fixture = createServer((req, res) => {
  if (req.url !== "/branding") {
    res.writeHead(404).end();
    return;
  }
  headerUA = req.headers["user-agent"];
  res.writeHead(200, { "Content-Type": "text/html" }).end("<title>AgentFox branding fixture</title>");
});

let child, closed, socket;
try {
  const version = execFileSync(engine, [...args, "--version"], options);
  assert.equal(version.trim(), "AgentFox 152.0.4");
  const help = execFileSync(engine, [...args, "--help"], options);
  assert.match(help, /AgentFox options/);
  assert.match(help, /Print AgentFox version/);
  assert.doesNotMatch(help, /\b(Firefox|Nightly)\b/);
  const ini = await readFile(join(dirname(engine), "application.ini"), "utf8");
  assert.match(ini, /^Name=AgentFox\r?$/m);
  assert.match(ini, /^Vendor=AgentFox\r?$/m);
  assert.match(ini, /^RemotingName=agentfox\r?$/m);

  fixture.listen(0, "127.0.0.1");
  await once(fixture, "listening");
  child = spawn(engine, [...args, "--remote-debugging-port", "0", "about:blank"], {
    stdio: ["ignore", "ignore", "pipe"],
  });
  closed = once(child, "close");
  // Keep spawn failures observable during startup and during cleanup.
  void closed.catch(() => {});
  let stderr = "";
  const endpoint = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`BiDi startup timeout\n${stderr}`)), 90_000);
    closed.then(([code]) => {
      clearTimeout(timer);
      reject(new Error(`AgentFox exited: ${code}\n${stderr}`));
    }, error => {
      clearTimeout(timer);
      reject(error);
    });
    child.stderr.setEncoding("utf8").on("data", chunk => {
      stderr = (stderr + chunk).slice(-65_536);
      const match = stderr.match(/WebDriver BiDi listening on ws:\/\/127\.0\.0\.1:(\d+)/);
      if (match) {
        clearTimeout(timer);
        resolve(`ws://127.0.0.1:${match[1]}/session`);
      }
    });
  });
  socket = new WebSocket(endpoint);
  await once(socket, "open", { signal: AbortSignal.timeout(30_000) });

  let id = 0;
  async function call(method, params) {
    const command = ++id;
    const pending = new Promise((resolve, reject) => {
      function cleanup() {
        clearTimeout(timer);
        socket.removeEventListener("message", receive);
        socket.removeEventListener("close", onClose);
      }
      function onClose() {
        cleanup();
        reject(new Error(`BiDi closed during ${method}`));
      }
      function receive({ data }) {
        const packet = JSON.parse(data);
        if (packet.id !== command) return;
        cleanup();
        if (packet.type === "success") resolve(packet.result);
        else reject(new Error(`${method}: ${data}`));
      }
      const timer = setTimeout(() => {
        cleanup();
        reject(new Error(`BiDi timeout: ${method}`));
      }, 30_000);
      socket.addEventListener("message", receive);
      socket.addEventListener("close", onClose);
    });
    socket.send(JSON.stringify({ id: command, method, params }));
    return pending;
  }

  await call("session.new", { capabilities: {} });
  const { contexts } = await call("browsingContext.getTree", { maxDepth: 0 });
  const context = contexts[0].context;
  await call("browsingContext.navigate", {
    context, url: `http://127.0.0.1:${fixture.address().port}/branding`, wait: "complete",
  });
  const identity = await call("script.evaluate", {
    expression: `JSON.stringify({
      ua: navigator.userAgent, appName: navigator.appName, product: navigator.product,
      oscpu: navigator.oscpu, buildID: navigator.buildID,
    })`,
    target: { context },
    awaitPromise: false,
  });
  assert.equal(identity.type, "success");
  assert.deepEqual(JSON.parse(identity.result.value), {
    ua: expectedUA, appName: "Netscape", product: "Gecko",
    oscpu: "Linux x86_64", buildID: "20181001000000",
  });
  assert.equal(headerUA, expectedUA);
  console.log(`${version.trim()}: product branding and Linux UA compatibility passed`);
} finally {
  socket?.close();
  if (child && child.exitCode === null && child.signalCode === null) {
    child.kill("SIGTERM");
    const force = setTimeout(() => child.kill("SIGKILL"), 5_000);
    try {
      await closed.catch(() => {});
    } finally {
      clearTimeout(force);
    }
  }
  fixture.closeAllConnections();
  fixture.close();
  await rm(profile, { recursive: true, force: true });
}
