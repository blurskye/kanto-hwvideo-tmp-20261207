import assert from "node:assert/strict";
import { execFile as execFileCallback, spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const execFile = promisify(execFileCallback);

const agent = process.env.AGENTFOX_BIN || join(process.cwd(), "target/debug/agentfox");
const engine = process.argv[2];
if (!engine) throw new Error("usage: node tests/event-stream-smoke.mjs /path/to/agentfox-engine/agentfox");

const fixture = createServer((request, response) => {
  if (request.url === "/api") {
    response.writeHead(200, { "content-type": "application/json" });
    response.end('{"ok":true}');
    return;
  }
  response.writeHead(200, { "content-type": "text/html" });
  response.end("<!doctype html><title>events</title><main id=root></main>");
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
const state = mkdtempSync(join(tmpdir(), "agentfox-event-stream-"));
const token = "event-smoke-token";
const env = {
  ...process.env,
  AGENTFOX_BACKEND: "native-bidi-v2",
  AGENTFOX_BUILD_ID: "event-stream-smoke",
  AGENTFOX_ENGINE_BROWSER: engine,
  AGENTFOX_HOST: "127.0.0.1",
  AGENTFOX_PORT: String(port),
  AGENTFOX_STATE_DIR: state,
  AGENTFOX_TOKEN: token,
};
const daemon = spawn(agent, ["daemon"], { env, stdio: ["ignore", "ignore", "pipe"] });
let daemonError = "";
daemon.stderr.setEncoding("utf8");
daemon.stderr.on("data", chunk => daemonError += chunk);
const base = `http://127.0.0.1:${port}`;
for (let attempt = 0; attempt < 150; attempt++) {
  try {
    if ((await fetch(`${base}/health`)).ok) break;
  } catch {}
  if (attempt === 149) throw new Error(`daemon did not start: ${daemonError}`);
  await new Promise(resolve => setTimeout(resolve, 50));
}
async function command(args) {
  const { stdout } = await execFile(agent, args, { env, encoding: "utf8", timeout: 90_000 });
  return JSON.parse(stdout);
}
async function firstSseEvent(response) {
  const reader = response.body.getReader();
  let text = "";
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline && !text.includes("\n\n")) {
    const part = await reader.read();
    if (part.done) break;
    text += new TextDecoder().decode(part.value);
  }
  await reader.cancel();
  const data = text.split("\n").find(line => line.startsWith("data: "));
  assert(data, text);
  return JSON.parse(data.slice(6));
}
const lines = [];
const filteredLines = [];
let followerError = "", filteredError = "", buffered = "", filteredBuffered = "";
let follower, filteredFollower;
try {
  await command(["--session", "trader-x", "--json", "open", origin]);
  await command(["--session", "trader-x", "--json", "eval", "document.querySelector('#root').append(document.createElement('i'));true"]);
  await new Promise(resolve => setTimeout(resolve, 200));
  follower = spawn(agent, ["events", "follow", "--session", "trader-x", "--format", "ndjson"], {
    env,
    stdio: ["ignore", "pipe", "pipe"],
  });
  follower.stdout.setEncoding("utf8");
  follower.stdout.on("data", chunk => {
    buffered += chunk;
    for (;;) {
      const end = buffered.indexOf("\n");
      if (end < 0) break;
      const line = buffered.slice(0, end).trim();
      buffered = buffered.slice(end + 1);
      if (line) lines.push(JSON.parse(line));
    }
  });
  follower.stderr.setEncoding("utf8");
  follower.stderr.on("data", chunk => followerError += chunk);
  filteredFollower = spawn(agent, [
    "events", "follow", "--session", "trader-x", "--format", "ndjson",
    "--kind", "browser.notification", "--origin", origin, "--after", "0",
  ], { env, stdio: ["ignore", "pipe", "pipe"] });
  filteredFollower.stdout.setEncoding("utf8");
  filteredFollower.stdout.on("data", chunk => {
    filteredBuffered += chunk;
    for (;;) {
      const end = filteredBuffered.indexOf("\n");
      if (end < 0) break;
      const line = filteredBuffered.slice(0, end).trim();
      filteredBuffered = filteredBuffered.slice(end + 1);
      if (line) filteredLines.push(JSON.parse(line));
    }
  });
  filteredFollower.stderr.setEncoding("utf8");
  filteredFollower.stderr.on("data", chunk => filteredError += chunk);

  await new Promise(resolve => setTimeout(resolve, 200));
  assert.deepEqual(lines, [], `default follower replayed retained history: ${JSON.stringify(lines)}`);
  await command(["--session", "trader-x", "--json", "eval", "document.querySelector('#root').append(Object.assign(document.createElement('a'),{href:'/priority/status/123456789',textContent:'status'}));true"]);
  await command(["--session", "trader-x", "--json", "eval", "fetch('/api').then(()=>true)"]);
  await command(["--session", "trader-x", "--json", "permissions", "set", "notifications", "granted", origin]);
  await command(["--session", "trader-x", "--json", "eval", "new Notification('market-alert',{body:'body',tag:'priority'});true"]);

  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline && ![
    "browser.notification",
    "browser.dom-mutation",
    "network.response",
  ].every(kind => lines.some(event => event.kind === kind))) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  for (const kind of ["browser.notification", "browser.dom-mutation", "network.response"]) {
    assert(lines.some(event => event.kind === kind), `${kind}: ${JSON.stringify(lines)} ${followerError}`);
  }
  const notification = lines.find(event => event.kind === "browser.notification" && event.title === "market-alert");
  assert(notification, JSON.stringify(lines));
  assert.equal(notification.origin, origin);
  assert.equal(notification.body, "body");
  assert.equal(notification.redelivered, false);
  assert.match(notification.timestamp, /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$/);
  const mutation = lines.find(event => event.kind === "browser.dom-mutation" && event.statusUrls?.length);
  assert(mutation.statusUrls.includes(`${origin}/priority/status/123456789`), JSON.stringify(mutation));
  assert(!("text" in mutation));
  const network = lines.find(event => event.kind === "network.response" && event.url === `${origin}/api`);
  assert(network, JSON.stringify(lines));
  assert(!("headers" in network) && !("body" in network));
  assert(!JSON.stringify(network).toLowerCase().includes("authorization"));
  const filteredDeadline = Date.now() + 5_000;
  while (Date.now() < filteredDeadline && !filteredLines.some(event => event.kind === "browser.notification")) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  const filteredNotification = filteredLines.find(event => event.kind === "browser.notification");
  assert(filteredNotification, `${JSON.stringify(filteredLines)} ${filteredError}`);
  assert.equal(filteredNotification.redelivered, false);
  assert(filteredLines.every(event => ["browser.notification", "stream.gap", "stream.replay-gap"].includes(event.kind)), JSON.stringify(filteredLines));
  const filteredReplay = await fetch(`${base}/v1/events?session=trader-x&kind=browser.notification&origin=${encodeURIComponent(origin)}`, {
    headers: {
      authorization: `Bearer ${token}`,
      "last-event-id": String(Number(filteredNotification.id) - 1),
    },
  });
  assert.equal(filteredReplay.status, 200);
  const replayedNotification = await firstSseEvent(filteredReplay);
  assert.equal(replayedNotification.id, filteredNotification.id);
  assert.equal(replayedNotification.kind, "browser.notification");
  assert.equal(replayedNotification.redelivered, true);

  const unauthorized = await fetch(`${base}/v1/events?session=trader-x`, { headers: { accept: "text/event-stream" } });
  assert.equal(unauthorized.status, 401);
  const futureCursor = await fetch(`${base}/v1/events?session=trader-x`, {
    headers: { authorization: `Bearer ${token}`, "last-event-id": "18446744073709551615" },
  });
  assert.equal(futureCursor.status, 400);
  const cursor = Number(lines[0].id);
  const replay = await fetch(`${base}/v1/events?session=trader-x`, {
    headers: {
      accept: "text/event-stream",
      authorization: `Bearer ${token}`,
      "last-event-id": String(cursor),
    },
  });
  assert.equal(replay.status, 200);
  assert.equal(replay.headers.get("access-control-allow-origin"), null);
  assert.match(replay.headers.get("content-type"), /^text\/event-stream/);
  const replayed = await firstSseEvent(replay);
  assert(Number(replayed.id) > cursor, JSON.stringify(replayed));
  assert.equal(replayed.redelivered, true);

  await command(["--session", "trader-x", "--json", "close"]);
  const closeDeadline = Date.now() + 10_000;
  while (Date.now() < closeDeadline && !lines.some(event => event.kind === "browser.session-disconnected")) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  assert(lines.some(event => event.kind === "browser.session-disconnected"), JSON.stringify(lines));
  const filteredCloseDeadline = Date.now() + 5_000;
  while (Date.now() < filteredCloseDeadline && !filteredLines.some(event => event.kind === "browser.session-disconnected")) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  assert(filteredLines.some(event => event.kind === "browser.session-disconnected"), JSON.stringify(filteredLines));
  assert(filteredLines.every(event => ["browser.notification", "browser.session-disconnected", "stream.gap", "stream.replay-gap"].includes(event.kind)), JSON.stringify(filteredLines));
  const code = follower.exitCode ?? await Promise.race([
    new Promise(resolve => follower.once("exit", resolve)),
    new Promise(resolve => setTimeout(() => resolve("timeout"), 5_000)),
  ]);
  assert.equal(code, 0, followerError);
  const filteredCode = filteredFollower.exitCode ?? await Promise.race([
    new Promise(resolve => filteredFollower.once("exit", resolve)),
    new Promise(resolve => setTimeout(() => resolve("timeout"), 5_000)),
  ]);
  assert.equal(filteredCode, 0, filteredError);
  console.log(JSON.stringify({ authenticatedSse: true, cliNdjson: true, disconnect: true, domMutation: true, filteredNotificationLane: true, freshDefault: true, notification: true, replay: true, responseMetadata: true }));
} finally {
  if (follower?.exitCode === null) follower.kill("SIGTERM");
  if (filteredFollower?.exitCode === null) filteredFollower.kill("SIGTERM");
  if (daemon.exitCode === null) daemon.kill("SIGTERM");
  await Promise.race([new Promise(resolve => daemon.once("exit", resolve)), new Promise(resolve => setTimeout(resolve, 5_000))]);
  fixture.close();
  rmSync(state, { recursive: true, force: true });
  if (daemonError) console.error(daemonError);
}
